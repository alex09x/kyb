/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The journal store through libgit2, in process: an event costs no git process. The same
//! objects, the same ref compare-and-swap and the same lock files as the git CLI path in
//! `git.rs`, which stays the fallback for a store libgit2 cannot open (a sha256 store).
//! Opened by path, so no inherited GIT_DIR or GIT_OBJECT_DIRECTORY can redirect it; the
//! store's objects/info/alternates still lets it name the project's commits.

use anyhow::{bail, Context, Result};
use git2::{Oid, Repository, Signature};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) fn open(dir: &Path) -> Option<Repository> {
    Repository::open_bare(dir).ok()
}

pub(super) fn tip(r: &Repository, refname: &str) -> Option<Oid> {
    r.refname_to_id(refname).ok()
}

/// The event a journal commit holds; None when it holds none.
pub(super) fn event(r: &Repository, commit: Oid) -> Option<Value> {
    let tree = r.find_commit(commit).ok()?.tree().ok()?;
    let blob = r.find_blob(tree.get_name("event.json")?.id()).ok()?;
    serde_json::from_slice(blob.content()).ok()
}

/// Write the event commit on `parent` and move `refname` to it only if it still points at
/// `parent` (or, without one, does not exist yet). Ok(None) when another writer moved it.
pub(super) fn append(
    r: &Repository,
    refname: &str,
    parent: Option<Oid>,
    body: &[u8],
    title: &str,
    who: (&str, &str),
) -> Result<Option<Oid>> {
    let blob = r.blob(body)?;
    let mut tb = r.treebuilder(None)?;
    tb.insert("event.json", blob, 0o100644)?;
    let tree = r.find_tree(tb.write()?)?;
    let sig = Signature::now(who.0, who.1)?;
    let parents = match parent {
        Some(p) => vec![r.find_commit(p)?],
        None => vec![],
    };
    let refs: Vec<&git2::Commit> = parents.iter().collect();
    let commit = r.commit(None, &sig, &sig, &format!("{title}\n"), &tree, &refs)?;
    let moved = match parent {
        Some(p) => r.reference_matching(refname, commit, true, p, title),
        None => r.reference(refname, commit, false, title),
    };
    match moved {
        Ok(_) => Ok(Some(commit)),
        Err(e) if matches!(e.code(), git2::ErrorCode::Modified | git2::ErrorCode::Exists | git2::ErrorCode::Locked) => Ok(None),
        Err(e) => bail!("update {refname}: {e}"),
    }
}

/// How long a writer keeps trying when others move the same ref under it.
pub(super) const APPEND_DEADLINE: Duration = Duration::from_secs(10);

/// A random pause before retry `attempt`, growing to 64 ms, so writers fall out of step.
pub(super) fn pause(attempt: u32) {
    let cap = 1u64 << attempt.min(6);
    std::thread::sleep(Duration::from_millis(1 + jitter() % cap));
}

/// Append `event` to `refname`, numbered after the event it lands on; returns its commit.
/// Writers that lose the compare-and-swap retry after a random pause, growing to 64 ms, so
/// they fall out of step instead of colliding again; they give up only at the deadline.
pub(super) fn append_event(
    r: &Repository,
    refname: &str,
    event: &mut Value,
    who: (&str, &str),
    cached: Option<&(i64, String)>,
) -> Result<String> {
    let started = Instant::now();
    for attempt in 0u32.. {
        let prev = match r.refname_to_id(refname) {
            Ok(oid) => Some(oid),
            Err(e) if e.code() == git2::ErrorCode::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let seq = match prev {
            Some(oid) => super::recovery::next_seq(&super::fast::event(r, oid).context("cannot read previous journal event")?, refname)?,
            None => 1,
        };
        super::recovery::check_parent(cached, &prev.map(|oid| oid.to_string()).unwrap_or_default(), seq, |_, k| {
            let mut at = prev?;
            for _ in 0..k {
                at = r.find_commit(at).ok()?.parent_id(0).ok()?;
            }
            Some(at.to_string())
        })?;
        event["seq"] = Value::from(seq);
        let body = serde_json::to_string_pretty(event)?;
        let title = format!("{} #{} {}", event["type"].as_str().unwrap_or(""), event["seq"], event["agent"].as_str().unwrap_or(""));
        if let Some(c) = append(r, refname, prev, body.as_bytes(), title.trim(), who)? {
            return Ok(c.to_string());
        }
        if started.elapsed() > APPEND_DEADLINE {
            break;
        }
        pause(attempt);
    }
    bail!("could not update {refname}: other writers kept moving it for {}s", APPEND_DEADLINE.as_secs())
}

/// A cheap random number: the clock's nanoseconds mixed with the process and thread.
fn jitter() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (std::time::SystemTime::now(), std::process::id(), std::thread::current().id()).hash(&mut h);
    h.finish()
}

/// (commit, event) oldest first along first parents, stopping at the first commit that is
/// not a journal event.
pub(super) fn events(r: &Repository, refname: &str) -> Vec<(String, Value)> {
    let mut out = vec![];
    let mut at = tip(r, refname);
    while let Some(oid) = at {
        let Some(ev) = event(r, oid) else { break };
        out.push((oid.to_string(), ev));
        at = r.find_commit(oid).ok().and_then(|c| c.parent_id(0).ok());
    }
    out.reverse();
    out
}
