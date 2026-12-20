/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! git post-commit: tie HEAD to the session that made it, or leave it unlinked. The session
//! must have worked in this same checkout recently, have events since its last linked commit,
//! and have edited at least one of the files this commit changes.

use super::git::Repo;
use super::{index, redact};
use anyhow::{bail, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const LINK_WINDOW_S: i64 = 6 * 3600;

/// The events of one session a commit is tied to: first and last event number, the worktree
/// they were made in ("" when unknown or several) and their branch (None when unknown, as
/// in links made before branches were recorded; "" for a detached HEAD).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Span {
    pub first: i64,
    pub last: i64,
    pub worktree: String,
    pub branch: Option<String>,
}

impl Span {
    /// From a note or a commit event's data: `events: [first, last]`, `worktree`, `branch`.
    pub(super) fn of(v: &Value) -> Option<Span> {
        Some(Span {
            first: v["events"][0].as_i64()?,
            last: v["events"][1].as_i64()?,
            worktree: v["worktree"].as_str().unwrap_or("").to_string(),
            branch: v["branch"].as_str().map(String::from),
        })
    }

    /// Whether event `seq`, made in `worktree` on `branch`, is one of the span's.
    pub(super) fn covers(&self, seq: i64, worktree: &str, branch: &str) -> bool {
        seq >= self.first
            && seq <= self.last
            && (self.worktree.is_empty() || self.worktree == worktree)
            && self.branch.as_deref().is_none_or(|b| b == branch)
    }

    /// Every span of a note entry or commit event: its `spans` list (a squash of one session's
    /// work from several worktrees), else its one span.
    pub(super) fn all(v: &Value) -> Vec<Span> {
        match v["spans"].as_array() {
            Some(a) => a.iter().filter_map(Span::of).collect(),
            None => Span::of(v).into_iter().collect(),
        }
    }

    /// Add `s`, widening the span of its worktree and branch if there is one: other spans
    /// stay apart, so none opens the events of another line of work in between.
    pub(super) fn add_to(spans: &mut Vec<Span>, s: Span) {
        match spans.iter_mut().find(|x| x.worktree == s.worktree && x.branch == s.branch) {
            Some(x) => {
                x.first = x.first.min(s.first);
                x.last = x.last.max(s.last);
            }
            None => spans.push(s),
        }
    }

    /// The JSON of `spans` in a note entry or a commit event: `events` (the outer bounds) and
    /// `worktree` for one span, plus the `spans` list for several.
    pub(super) fn json(spans: &[Span]) -> Value {
        let one = |s: &Span| {
            let mut v = json!({"events": [s.first, s.last]});
            if !s.worktree.is_empty() {
                // the span's events were made there; events of the session in between from
                // another worktree are not part of this commit
                v["worktree"] = Value::from(s.worktree.as_str());
            }
            if let Some(b) = &s.branch {
                v["branch"] = Value::from(b.as_str());
            }
            v
        };
        match spans {
            [s] => one(s),
            _ => {
                let first = spans.iter().map(|s| s.first).min().unwrap_or(0);
                let last = spans.iter().map(|s| s.last).max().unwrap_or(0);
                json!({"events": [first, last], "spans": spans.iter().map(one).collect::<Vec<_>>()})
            }
        }
    }
}

pub(super) fn commit_event(repo: &Repo, session: &str, head: &str, branch: &str, changed: &BTreeSet<String>, spans: &[Span]) -> Value {
    let summary = repo.git(&["log", "-1", "--format=%s", head]).trim().to_string();
    let mut data = Span::json(spans);
    for (k, v) in [("commit", json!(head)), ("files", json!(changed)), ("summary", json!(summary))] {
        data[k] = v;
    }
    let mut br = Value::from(branch);
    let mut masked = 0;
    if redact::enabled() {
        masked += redact::redact_value(&mut data);
        masked += redact::redact_value(&mut br);
    }
    json!({"v": 1, "type": "commit", "session": session, "seq": 0, "agent": "git",
           "at": chrono::Utc::now().timestamp(), "head": head, "branch": br,
           "worktree": repo.worktree_id(), "data": data, "redacted": masked})
}

/// A note `merge` wrote for a commit made on the server.
pub(super) fn is_merge_note(note: &str) -> bool {
    serde_json::from_str::<Value>(note).is_ok_and(|n| n["merged"] == true)
}

pub(super) fn write(repo: &Repo, db: &Connection, session: &str, mut ev: Value) -> Result<String> {
    let commit = repo.append(session, &mut ev)?;
    if let Err(e) = index::add(db, &commit, &ev) {
        // marked for the next catch-up, and still a failure: `merged` goes on reading this
        // index, so it stops here, and its next run finishes the tie from the note
        let short = &commit[..12.min(commit.len())];
        if let Err(m) = index::mark_behind(repo) {
            bail!("event {short} recorded, but neither indexed ({e:#}) nor marked ({m:#})");
        }
        return Err(e.context(format!("event {short} recorded, its index write failed")));
    }
    Ok(commit)
}

/// A note written before a crash kept its commit event from being written: finish it once.
fn recover(repo: &Repo, db: &Connection, head: &str, branch: &str, changed: &BTreeSet<String>, note: &str) -> Result<Option<String>> {
    let Ok(n) = serde_json::from_str::<Value>(note) else { return Ok(None) };
    let spans = Span::all(&n);
    let Some(session) = n["session"].as_str().filter(|_| !spans.is_empty()) else {
        return Ok(None);
    };
    let done: Option<i64> = db
        .query_row("SELECT 1 FROM events WHERE session = ?1 AND type = 'commit' AND head = ?2", params![session, head], |r| r.get(0))
        .ok();
    if done.is_some() {
        return Ok(None);
    }
    let ev = commit_event(repo, session, head, branch, changed, &spans);
    write(repo, db, session, ev).map(Some)
}

pub fn link_commit(repo: &Repo) -> Result<Option<String>> {
    let (head, branch) = repo.head();
    if head.is_empty() {
        return Ok(None);
    }
    // -z: paths with spaces, tabs or non-ASCII characters come through unquoted
    let changed: BTreeSet<String> = repo
        .git(&["diff-tree", "-z", "--root", "--no-commit-id", "--name-only", "-r", "-m", "--first-parent", &head])
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if changed.is_empty() {
        return Ok(None); // an empty commit is attributed to nobody
    }
    // attribution writes a permanent note: it needs the index caught up, not a best effort
    let db = index::connect(repo)?;
    index::catch_up(repo, &db)?;
    let existing = repo.read_note(&head);
    if !existing.is_empty() {
        // already attributed: never overwrite, but finish a link whose commit event is missing
        return recover(repo, &db, &head, &branch, &changed, &existing);
    }
    let since_at = chrono::Utc::now().timestamp() - LINK_WINDOW_S;
    // evidence from this line of work only, this worktree on this branch: one session can
    // work in several worktrees and switch branches, and an event elsewhere neither claims
    // this commit nor becomes part of it
    let worktree = repo.worktree_id();
    let candidates: Vec<String> = {
        let mut st = db.prepare(
            "SELECT session FROM events WHERE worktree = ?1 AND COALESCE(branch, '') = ?3 AND type != 'commit' AND at >= ?2
             GROUP BY session ORDER BY MAX(at) DESC",
        )?;
        let rows = st.query_map(params![worktree, since_at, branch], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for session in candidates {
        // the last commit this session made here and is linked to, by its note (a failed note
        // leaves no link); a merge mapped after a pull ties old work to a new commit and moves
        // nothing
        let mut since = 0;
        {
            let mut st = db.prepare(
                "SELECT seq, head FROM events WHERE session = ?1 AND type = 'commit' AND worktree = ?2 AND COALESCE(branch, '') = ?3
                 ORDER BY seq DESC",
            )?;
            let rows: Vec<(i64, Option<String>)> =
                st.query_map(params![session, worktree, branch], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            for (seq, h) in rows {
                let note = h.map(|h| repo.read_note(&h)).unwrap_or_default();
                if !note.is_empty() && !is_merge_note(&note) {
                    since = seq;
                    break;
                }
            }
        }
        let rows: Vec<(i64, String, String, i64)> = {
            let mut st = db.prepare(
                "SELECT seq, type, files, at FROM events
                 WHERE session = ?1 AND seq > ?2 AND type != 'commit' AND worktree = ?3 AND COALESCE(branch, '') = ?4",
            )?;
            let r = st.query_map(params![session, since, worktree, branch], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            r.collect::<rusqlite::Result<_>>()?
        };
        // the edit itself must be recent: an old unlinked edit does not claim a later commit
        let edited: BTreeSet<String> =
            rows.iter().filter(|r| r.1 == "edit" && r.3 >= since_at).flat_map(|r| index::files_of(&r.2)).collect();
        if rows.is_empty() || edited.is_disjoint(&changed) {
            continue; // only a session that edited one of this commit's files can claim it
        }
        let span = Span {
            first: rows.iter().map(|r| r.0).min().unwrap_or(0),
            last: rows.iter().map(|r| r.0).max().unwrap_or(0),
            worktree: worktree.clone(),
            branch: Some(branch.clone()),
        };
        // the note first: if it fails, no commit event marks these events as linked
        let mut note = Span::json(std::slice::from_ref(&span));
        note["kyb_journal"] = json!(1);
        note["session"] = Value::from(session.as_str());
        repo.note(&head, &note.to_string(), false)?;
        let ev = commit_event(repo, &session, &head, &branch, &changed, std::slice::from_ref(&span));
        return write(repo, &db, &session, ev).map(Some);
    }
    Ok(None)
}
