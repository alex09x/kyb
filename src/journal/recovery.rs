/*
 * KYB (Know Your Business) — checked reads of the journal during index recovery
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{
    fast,
    git::{Repo, JOURNAL_PREFIX},
    index,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

/// No rows from an older journal or session may be reused as a new one.
pub(super) fn check_new(repo: &Repo) -> Result<()> {
    let path = repo.common.join("kyb/index.sqlite");
    if !path.try_exists()? {
        return Ok(());
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let indexed: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM events)", [], |r| r.get(0))?;
    ensure!(!indexed, "refusing to recreate missing journal history over an existing index");
    Ok(())
}

/// Read the cached tip before resolving the Git ref. Concurrent writers can
/// only advance the latter. A lagging or missing cache is not a write barrier.
pub(super) fn cached_tip(db: Option<&Connection>, id: &str) -> Option<(i64, String)> {
    db?.query_row("SELECT seq,commit_sha FROM events WHERE session=?1 ORDER BY seq DESC LIMIT 1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .ok()
        .flatten()
}

/// The cached tip must be on the chain the new event extends: the very parent, or that many
/// first parents back (`back(parent, k)` gives the commit k steps behind). A chain rewound and
/// grown again past the cache (a restored old index) has other commits at those numbers.
pub(super) fn check_parent(
    cached: Option<&(i64, String)>,
    parent: &str,
    seq: i64,
    back: impl Fn(&str, i64) -> Option<String>,
) -> Result<()> {
    if let Some((n, sha)) = cached {
        let k = seq - 1 - n;
        let on_chain = k >= 0 && (if k == 0 { parent == sha } else { back(parent, k).as_deref() == Some(sha.as_str()) });
        ensure!(on_chain, "refusing to append to a missing or rewound journal session");
    }
    Ok(())
}

pub(super) fn seq_after(repo: &Repo, commit: &str, name: &str) -> Result<i64> {
    if commit.is_empty() {
        return Ok(1);
    }
    let raw = repo.jgit(&["cat-file", "blob", &format!("{commit}:event.json")], None)?;
    next_seq(&serde_json::from_str(&raw)?, name)
}

pub(super) fn next_seq(event: &Value, name: &str) -> Result<i64> {
    ensure!(
        event["session"].as_str().is_some_and(|id| Repo::ref_for(id) == name)
            && event["type"].as_str().is_some_and(|s| !s.is_empty())
            && event["data"].is_object(),
        "invalid journal event in {name}"
    );
    event["seq"].as_i64().filter(|n| *n > 0).and_then(|n| n.checked_add(1)).context("invalid journal sequence")
}

pub(super) fn journal_refs(repo: &Repo) -> Result<String> {
    // Git can omit a broken ref while still exiting successfully. Keep trace
    // output separate from diagnostics and never create a store for this read.
    let mut env = vec![("GIT_DIR", repo.journal_dir().to_string_lossy().to_string()), ("LC_ALL", "C".into())];
    for key in
        ["GIT_TRACE", "GIT_TRACE2", "GIT_TRACE2_EVENT", "GIT_TRACE2_PERF", "GIT_TRACE_SETUP", "GIT_TRACE_REFS", "GIT_TRACE_PERFORMANCE"]
    {
        env.push((key, "0".into()));
    }
    let (ok, refs, err) = repo.run(&["for-each-ref", "--format=%(objectname) %(refname)", JOURNAL_PREFIX], &env, None)?;
    ensure!(
        ok && !err.lines().any(|s| s.starts_with("warning:") || s.starts_with("error:") || s.starts_with("fatal:")),
        "cannot enumerate journal refs: {}",
        err.trim()
    );
    Ok(refs)
}

/// A new checkout may have neither a journal nor any indexed rows. Never let
/// a read initialize a replacement for an unavailable store with indexed data.
pub(super) fn refs(repo: &Repo, db: &Connection) -> Result<String> {
    if !repo.journal_dir().join("HEAD").try_exists()? {
        let indexed: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM events)", [], |row| row.get(0))?;
        ensure!(!indexed && !repo.journal_dir().try_exists()?, "journal is missing or incomplete, preserving the existing index");
        return Ok(String::new());
    }
    journal_refs(repo)
}

/// Rebuild from the exact tips read inside BEGIN IMMEDIATE. Unlike the
/// best-effort display path, every missing object must abort the transaction.
pub(super) fn refill(repo: &Repo, db: &Connection) -> Result<usize> {
    let refs = refs(repo, db)?;
    let reader = fast::open(&repo.journal_dir());
    db.execute_batch(
        "CREATE TEMP TABLE previous_events AS SELECT commit_sha, cold FROM events;
         DELETE FROM vectors; DELETE FROM chunks; DELETE FROM chunks_fts; DELETE FROM events; DELETE FROM meta;",
    )?;
    let mut total = 0;
    for line in refs.lines() {
        let (tip, name) = line.split_once(' ').context("invalid journal ref")?;
        let mut seq = 0;
        let mut add = |sha: &str, ev: Value| -> Result<()> {
            seq += 1;
            ensure!(next_seq(&ev, name)? == seq + 1, "invalid journal sequence at {sha}");
            index::add(db, sha, &ev)?;
            total += 1;
            Ok(())
        };
        if let Some(r) = &reader {
            let mut oid = git2::Oid::from_str(tip)?;
            let mut chain = Vec::new();
            loop {
                let commit = r.find_commit(oid)?;
                chain.push(oid);
                if commit.parent_count() == 0 {
                    break;
                }
                oid = commit.parent_id(0)?;
            }
            for id in chain.into_iter().rev() {
                let ev = fast::event(r, id).with_context(|| format!("cannot read journal event {id}"))?;
                add(&id.to_string(), ev)?;
            }
        } else {
            for sha in repo.jgit(&["rev-list", "--first-parent", "--reverse", tip], None)?.lines() {
                let raw = repo.jgit(&["cat-file", "blob", &format!("{sha}:event.json")], None)?;
                add(sha, serde_json::from_str(&raw)?)?;
            }
        }
    }
    // Git can skip a broken ref while still returning a successful status.
    let missing: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM previous_events p WHERE NOT EXISTS
           (SELECT 1 FROM events e WHERE e.commit_sha=p.commit_sha))",
        [],
        |row| row.get(0),
    )?;
    ensure!(!missing, "journal history is incomplete, preserving the existing index");
    db.execute("UPDATE events SET cold=1 WHERE commit_sha IN (SELECT commit_sha FROM previous_events WHERE cold=1)", [])?;
    Ok(total)
}
