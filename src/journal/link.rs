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

/// The JSON objects of a note: one, or two when git joined an amended commit's note with the
/// note post-commit had already written on the new commit.
fn note_objects(note: &str) -> Vec<Value> {
    serde_json::Deserializer::from_str(note).into_iter::<Value>().map_while(|v| v.ok()).filter(|v| v.is_object()).collect()
}

/// A note `merge` wrote for a commit made on the server.
pub(super) fn is_merge_note(note: &str) -> bool {
    note_objects(note).iter().any(|n| n["merged"] == true)
}

/// Every session a note ties its commit to, with its spans: each entry of a merge note's
/// `sessions`, else the note's own session; all of them in a note git joined.
pub(super) fn note_entries(note: &str) -> Vec<(String, Vec<Span>)> {
    let mut out: Vec<(String, Vec<Span>)> = vec![];
    for v in note_objects(note) {
        let list = v["sessions"].as_array().cloned().unwrap_or_else(|| vec![v.clone()]);
        for e in &list {
            let spans = Span::all(e);
            let Some(s) = e["session"].as_str().filter(|_| !spans.is_empty()) else { continue };
            match out.iter_mut().find(|(x, _)| x == s) {
                Some((_, mine)) => spans.into_iter().for_each(|sp| Span::add_to(mine, sp)),
                None => out.push((s.to_string(), spans)),
            }
        }
    }
    out
}

/// One note object for `entries` (never empty): the first session on top, and the `sessions`
/// list when there are several or `merge` made it.
pub(super) fn note_of(entries: &[(String, Vec<Span>)], merged: bool) -> Value {
    let entry = |s: &str, r: &[Span]| {
        let mut v = Span::json(r);
        v["session"] = Value::from(s);
        v
    };
    let (first, fs) = &entries[0];
    let mut note = entry(first, fs);
    note["kyb_journal"] = json!(1);
    if merged || entries.len() > 1 {
        note["sessions"] = entries.iter().map(|(s, r)| entry(s, r)).collect();
    }
    if merged {
        note["merged"] = json!(true);
    }
    note
}

/// The spans the commit events of `session` already give `head`.
fn linked_spans(repo: &Repo, db: &Connection, session: &str, head: &str) -> Result<Vec<Span>> {
    let mut st = db.prepare("SELECT commit_sha FROM events WHERE session = ?1 AND type = 'commit' AND head = ?2")?;
    let shas: Vec<String> = st.query_map(params![session, head], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(shas
        .iter()
        .flat_map(|sha| {
            let ev: Value = serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default();
            Span::all(&ev["data"])
        })
        .collect())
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

/// A note whose commit events are missing: written before a crash, or copied by git onto an
/// amended commit (every session of it, also a squash's several). Each session gets one
/// commit event for the spans its events do not give yet. A note git joined with the one
/// post-commit wrote first becomes one object again, so every reader can parse it.
pub(super) fn recover(
    repo: &Repo,
    db: &Connection,
    head: &str,
    branch: &str,
    changed: &BTreeSet<String>,
    note: &str,
) -> Result<Option<String>> {
    let entries = note_entries(note);
    if entries.is_empty() {
        return Ok(None);
    }
    if note_objects(note).len() > 1 {
        repo.note(head, &note_of(&entries, is_merge_note(note)).to_string(), true)?;
    }
    let mut last = None;
    for (session, spans) in &entries {
        let have = linked_spans(repo, db, session, head)?;
        let inside =
            |s: &Span| have.iter().any(|h| h.worktree == s.worktree && h.branch == s.branch && h.first <= s.first && s.last <= h.last);
        if spans.iter().all(inside) {
            continue;
        }
        last = Some(write(repo, db, session, commit_event(repo, session, head, branch, changed, spans))?);
    }
    Ok(last)
}

/// An event of a session in this worktree, as `link_commit` weighs it.
struct Ev {
    seq: i64,
    kind: String,
    files: BTreeSet<String>,
    at: i64,
    branch: String,
    head: String,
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
    // evidence from this line of work only: this worktree, on this branch or made at the
    // commit's parent (changes left uncommitted travel along on `switch -c`). One session can
    // work in several worktrees and switch branches, and an event elsewhere neither claims
    // this commit nor becomes part of it. A detached HEAD is no line of work: only its parent.
    let worktree = repo.worktree_id();
    let parent = repo.git(&["rev-parse", "--verify", "-q", &format!("{head}^")]).trim().to_string();
    // when this branch was created, by its reflog (none: never taken as new)
    let born: Option<i64> = (!branch.is_empty())
        .then(|| repo.git(&["reflog", "show", "--date=unix", "--format=%gd", &format!("refs/heads/{branch}")]))
        .and_then(|l| {
            let oldest = l.lines().last()?.trim().to_string(); // refs/heads/feat@{1766000000}
            oldest.rsplit_once("@{")?.1.strip_suffix('}')?.parse().ok()
        });
    const OURS: &str = "worktree = ?1 AND type != 'commit' AND ((COALESCE(branch, '') = ?2 AND ?2 != '') OR (?3 != '' AND head = ?3))";
    let candidates: Vec<String> = {
        let mut st = db.prepare(&format!("SELECT session FROM events WHERE {OURS} AND at >= ?4 GROUP BY session ORDER BY MAX(at) DESC"))?;
        let rows = st.query_map(params![worktree, branch, parent, since_at], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for session in candidates {
        let since = linked_up_to(repo, &db, &session, &worktree)?;
        let rows: Vec<Ev> = {
            let mut st = db.prepare(&format!(
                "SELECT seq, type, files, at, COALESCE(branch, ''), COALESCE(head, '') FROM events WHERE session = ?4 AND {OURS} ORDER BY seq"
            ))?;
            let r = st.query_map(params![worktree, branch, parent, session], |r| {
                Ok(Ev {
                    seq: r.get(0)?,
                    kind: r.get(1)?,
                    files: index::files_of(&r.get::<_, String>(2)?).into_iter().collect(),
                    at: r.get(3)?,
                    branch: r.get(4)?,
                    head: r.get(5)?,
                })
            })?;
            r.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().filter(|r| r.seq > since(&r.branch)).collect()
        };
        let at_parent = |r: &Ev| !parent.is_empty() && r.head == parent;
        let own = |r: &Ev| if branch.is_empty() { r.branch.is_empty() && at_parent(r) } else { r.branch == branch };
        // from another branch only an edit of this commit's files, made at its parent before
        // this branch existed (`switch -c` took it along), with the request that led to it: a
        // prompt or a file left there, or work dropped by a switch, is that branch's business
        let carried =
            |r: &Ev| !own(r) && r.kind == "edit" && at_parent(r) && born.is_some_and(|b| r.at <= b) && !r.files.is_disjoint(&changed);
        // the edit itself must be recent: an old unlinked edit does not claim a later commit
        let edited: BTreeSet<&String> =
            rows.iter().filter(|r| r.kind == "edit" && r.at >= since_at && (own(r) || carried(r))).flat_map(|r| &r.files).collect();
        if !edited.iter().any(|f| changed.contains(*f)) {
            continue; // only a session that edited one of this commit's files can claim it
        }
        let mut spans = vec![];
        for r in rows.iter().filter(|r| own(r)) {
            Span::add_to(&mut spans, Span { first: r.seq, last: r.seq, worktree: worktree.clone(), branch: Some(r.branch.clone()) });
        }
        for r in rows.iter().filter(|r| carried(r)) {
            let asked = rows.iter().filter(|p| p.kind == "prompt" && p.branch == r.branch && p.seq < r.seq).map(|p| p.seq).max();
            spans.push(Span { first: asked.unwrap_or(r.seq), last: r.seq, worktree: worktree.clone(), branch: Some(r.branch.clone()) });
        }
        // the note first: if it fails, no commit event marks these events as linked
        let entries = [(session.clone(), spans.clone())];
        repo.note(&head, &note_of(&entries, false).to_string(), false)?;
        let ev = commit_event(repo, &session, &head, &branch, &changed, &spans);
        return write(repo, &db, &session, ev).map(Some);
    }
    Ok(None)
}

/// Where `session`'s work in `worktree` is already linked, per branch: the end of the spans
/// in the notes of the commits it made (a failed note leaves no link). The note's spans, not
/// where its commit event sits: an event restored later for an amended commit lands after
/// newer edits. A merge mapped after a pull ties old work to a new commit and moves nothing.
fn linked_up_to(repo: &Repo, db: &Connection, session: &str, worktree: &str) -> Result<impl Fn(&str) -> i64> {
    let mut st =
        db.prepare("SELECT DISTINCT head FROM events WHERE session = ?1 AND type = 'commit' AND worktree = ?2 AND head IS NOT NULL")?;
    let heads: Vec<String> = st.query_map(params![session, worktree], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut ends: Vec<(Option<String>, i64)> = vec![];
    for h in heads {
        let note = repo.read_note(&h);
        if note.is_empty() || is_merge_note(&note) {
            continue;
        }
        for (s, spans) in note_entries(&note) {
            for sp in spans.into_iter().filter(|sp| s == session && (sp.worktree.is_empty() || sp.worktree == worktree)) {
                ends.push((sp.branch, sp.last));
            }
        }
    }
    // a span from before branches were recorded bounds every branch
    Ok(move |b: &str| ends.iter().filter(|(x, _)| x.as_deref().is_none_or(|x| x == b)).map(|e| e.1).max().unwrap_or(0))
}
