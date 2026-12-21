/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The journal branches and merges with the code. One store holds every worktree's events;
//! what a checkout sees follows its git history:
//! - its own events (this worktree, this branch);
//! - every session one of whose commits its HEAD's history holds (merged into it, by a merge
//!   commit, or mapped from a squash or rebase on the server by `merge`);
//! - events made on the main branch while HEAD there was in its history: a worktree started
//!   from main at M inherits main's journal up to M and nothing main did later.
//!
//! A sibling worktree's work stays out of view until it is merged, and work that is never
//! merged stays out of view for good; `scope:all` shows everything.

use super::git::Repo;
use super::link::Span;
use anyhow::Result;
use rusqlite::{params, Connection};
use std::collections::HashSet;
use std::sync::Mutex;

const DATE_SLACK_S: i64 = 30 * 86400;

/// What stands for the main branch when a project has none known: no branch name can hold
/// a `:`, so it matches no recorded branch, and a detached HEAD (recorded as "") is never
/// taken for the main line.
const NO_MAIN: &str = ":none";

/// The branch the project's work is merged into: origin's HEAD, else main or master, else
/// `NO_MAIN` (a `develop` or `trunk` with no origin: nothing is inherited from a main line).
pub fn default_branch(repo: &Repo) -> String {
    let remote = repo.git(&["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"]);
    if let Some((_, b)) = remote.trim().split_once('/') {
        return b.to_string();
    }
    for b in ["main", "master"] {
        if !repo
            .git(&["rev-parse", "--verify", "-q", &format!("refs/heads/{b}")])
            .trim()
            .is_empty()
        {
            return b.to_string();
        }
    }
    NO_MAIN.to_string()
}

/// When the current branch was created off another one (`switch -c`, `checkout -b`,
/// `worktree add -b`) and at which commit, by its reflog: a branch whose oldest entry says
/// otherwise (a first commit, a clone, a rename) or one without a reflog is never taken as new.
/// The branch's real ref: the journal's branch is an id of it.
pub(super) fn born(repo: &Repo) -> Option<(i64, String)> {
    let real = repo.git(&["symbolic-ref", "-q", "HEAD"]).trim().to_string();
    if real.is_empty() {
        return None;
    }
    let log = repo.git(&["reflog", "show", "--date=unix", "--format=%gd %H %gs", &real]);
    // refs/heads/feat@{1766000000} <sha> branch: Created from HEAD
    let mut parts = log.lines().last()?.trim().splitn(3, ' ');
    let (at, sha, how) = (parts.next()?, parts.next()?, parts.next()?);
    how.starts_with("branch: Created from").then_some(())?;
    Some((at.rsplit_once("@{")?.1.strip_suffix('}')?.parse().ok()?, sha.to_string()))
}

// Only retain immutable ancestry, never the session visibility decision. The
// default branch, fork time and linked spans are read afresh on every open.
#[derive(PartialEq)]
struct Walk {
    common: std::path::PathBuf,
    head: String,
    candidates: Vec<String>,
}

static LAST_WALK: Mutex<Option<(Walk, HashSet<String>)>> = Mutex::new(None);

fn cacheable(repo: &Repo) -> bool {
    // In these repositories ancestry can change without HEAD moving.
    if ["shallow", "info/grafts"]
        .iter()
        .any(|f| repo.common.join(f).try_exists().unwrap_or(true))
        || ["GIT_SHALLOW_FILE", "GIT_GRAFT_FILE", "GIT_REPLACE_REF_BASE"]
            .iter()
            .any(|k| std::env::var_os(k).is_some())
    {
        return false;
    }
    repo.git_checked(&["for-each-ref", "--count=1", "--format=%(refname)", "refs/replace/"])
        .is_ok_and(|s| s.trim().is_empty())
}

/// The commits among `shas` that `head`'s history holds. The walk goes back only to a month
/// before the oldest of them, so a long project history is not read whole; the month is
/// slack for commit dates that go backwards (skewed clocks, rewritten history).
pub fn reachable(repo: &Repo, head: &str, shas: &[String]) -> HashSet<String> {
    if shas.is_empty() {
        return HashSet::new();
    }
    if shas.len() == 1 && shas[0] == head {
        return HashSet::from([head.to_owned()]);
    }
    let key = cacheable(repo).then(|| Walk {
        common: repo.common.clone(),
        head: head.to_owned(),
        candidates: shas.to_vec(),
    });
    if let Some(key) = &key {
        if let Some((_, reach)) = LAST_WALK.lock().unwrap().as_ref().filter(|(old, _)| old == key) {
            return reach.clone();
        }
    }
    // gc removes the commits of a deleted, unmerged branch: those are not in any history
    let check = repo.git_input(
        &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        &(shas.join("\n") + "\n"),
    );
    let existing: Vec<&str> = check.lines().filter_map(|l| l.strip_suffix(" commit")).collect();
    if existing.is_empty() {
        return HashSet::new();
    }
    let dates = repo.git_input(&["log", "--no-walk", "--stdin", "--format=%ct"], &(existing.join("\n") + "\n"));
    let Some(oldest) = dates.lines().filter_map(|l| l.trim().parse::<i64>().ok()).min() else {
        return HashSet::new();
    };
    let wanted: HashSet<&str> = existing.iter().copied().collect();
    // `--since-as-filter` walks past an old commit to newer ones behind it (a skewed clock);
    // plain `--since` stops there, and is only the fallback for a git older than 2.37
    let since = oldest - DATE_SLACK_S;
    let Ok(list) = repo.git_checked(&["rev-list", &format!("--since-as-filter={since}"), head]) else {
        return repo
            .git(&["rev-list", &format!("--since={since}"), head])
            .lines()
            .filter(|c| wanted.contains(c))
            .map(String::from)
            .collect();
    };
    let reach: HashSet<_> = list.lines().filter(|c| wanted.contains(c)).map(String::from).collect();
    if let Some(key) = key.filter(|_| existing.len() == shas.len() && dates.lines().count() == shas.len()) {
        *LAST_WALK.lock().unwrap() = Some((key, reach.clone()));
    }
    reach
}

/// Fill this connection's scope tables for the current checkout. A branch with no commit yet
/// (a new repository, `switch --orphan`) sees only its own events; a detached HEAD sees its
/// own events only where they were made in its history.
pub fn prepare(repo: &Repo, db: &Connection) -> Result<()> {
    db.execute_batch("DELETE FROM temp.journal_scope; DELETE FROM temp.journal_merged; DELETE FROM temp.journal_reach;")?;
    let (head, branch) = repo.head();
    // compared with recorded branches, which are kept by their id (`Repo::head`)
    let main = match default_branch(repo) {
        b if b == NO_MAIN => b,
        b => super::redact::ident(&b),
    };
    let worktree = repo.worktree_id();
    let candidates: Vec<String> = if head.is_empty() {
        vec![]
    } else {
        let mut st = db.prepare(
            "SELECT DISTINCT head FROM journal_heads
               WHERE linked=1 OR branch=?1 OR (worktree=?2 AND branch='') ORDER BY head",
        )?;
        let rows = st.query_map(params![main, worktree], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let reach = reachable(repo, &head, &candidates);
    let tx = db.unchecked_transaction()?;
    // main-line work at the commit this branch started from, but made after it started, is
    // main's later work, not this branch's inheritance
    let (born_at, fork) = born(repo).map_or((None, None), |(at, sha)| (Some(at), Some(sha)));
    tx.execute(
        "INSERT INTO temp.journal_scope(worktree, branch, main, fork, born) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![worktree, branch, main, fork, born_at],
    )?;
    for sha in &reach {
        tx.execute("INSERT OR IGNORE INTO temp.journal_reach(sha) VALUES (?1)", [sha])?;
    }
    for (session, s) in merged_spans(repo, &tx)? {
        tx.execute(
            "INSERT INTO temp.journal_merged(session, first, last, worktree, branch) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session, s.first, s.last, s.worktree, s.branch],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// The event spans of the commits HEAD's history holds: each commit event names the events
/// it ties to its commit and the worktree they were made in. A session is seen as far as it
/// was merged, not whole: its work after that commit, or from another worktree in between,
/// on a branch never merged, stays out of view.
fn merged_spans(repo: &Repo, db: &Connection) -> Result<Vec<(String, Span)>> {
    let mut st =
        db.prepare("SELECT commit_sha, session FROM events WHERE type = 'commit' AND head IN (SELECT sha FROM temp.journal_reach)")?;
    let rows: Vec<(String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let journal = super::fast::open(&repo.journal_dir());
    Ok(rows
        .into_iter()
        .flat_map(|(sha, session)| {
            let fast = journal
                .as_ref()
                .and_then(|j| git2::Oid::from_str(&sha).ok().and_then(|o| super::fast::event(j, o)));
            // a store libgit2 cannot read (sha256) through git itself
            let ev: Option<serde_json::Value> =
                fast.or_else(|| serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).ok());
            // an event nobody can read shows nothing of its session but the commit event itself
            ev.map(|e| Span::all(&e["data"]))
                .unwrap_or_default()
                .into_iter()
                .map(move |s| (session.clone(), s))
        })
        .collect())
}
