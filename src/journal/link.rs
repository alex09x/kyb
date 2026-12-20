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
pub(super) use super::notes::{is_merge_note, note_entries, note_of};
use super::notes::{note_objects, NoteList};
use super::{carry, index, language, redact};
use anyhow::{bail, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) const LINK_WINDOW_S: i64 = 6 * 3600;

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

    /// Add `s`, joining a span of its worktree and branch that it overlaps or touches: spans
    /// with a gap between stay apart, so none opens the events of other work in between.
    pub(super) fn add_to(spans: &mut Vec<Span>, s: Span) {
        // every span it touches joins it, so `[1,2]`, `[5,6]` and then `[3,4]` make one
        let mut s = s;
        let near = |x: &Span, s: &Span| x.worktree == s.worktree && x.branch == s.branch && s.first <= x.last + 1 && x.first <= s.last + 1;
        while let Some(i) = spans.iter().position(|x| near(x, &s)) {
            let x = spans.remove(i);
            s.first = s.first.min(x.first);
            s.last = s.last.max(x.last);
        }
        spans.push(s);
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
    language::clean_value(&mut data);
    language::clean_value(&mut br);
    json!({"v": 1, "type": "commit", "session": session, "seq": 0, "agent": "git",
           "at": chrono::Utc::now().timestamp(), "head": head, "branch": br,
           "worktree": repo.worktree_id(), "data": data, "redacted": masked})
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
    let commit = repo.append_indexed(session, &mut ev, Some(db))?;
    if let Err(e) = index::add_live(db, &commit, &ev) {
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
    at: i64,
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
        let mut ev = commit_event(repo, session, head, branch, changed, spans);
        ev["at"] = Value::from(at);
        last = Some(write(repo, db, session, ev)?);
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
    /// the journal commit that holds the event
    sha: String,
}

/// Whether commit `head` carries the edit held in journal commit `sha` (see `carry`): Some
/// answer when the recorded input says something checkable, None when it does not (a tool
/// that records only the path, an input cut at the limit).
fn kept(repo: &Repo, head: &str, sha: &str, files: &BTreeSet<String>, changed: &BTreeSet<String>) -> Option<bool> {
    let ev: Value = serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default();
    let parts = carry::pieces(ev["data"]["input"].as_str().unwrap_or(""));
    carry::verdict(repo, head, &parts, files, changed)
}

pub fn link_commit(repo: &Repo) -> Result<Option<String>> {
    let (head, branch) = repo.head();
    if head.is_empty() {
        return Ok(None);
    }
    // attribution writes a permanent note: it needs the index caught up, not a best effort
    let db = index::connect(repo)?;
    index::catch_up(repo, &db)?;
    link_at(repo, &db, &head, &branch, chrono::Utc::now().timestamp())
}

/// Tie commit `head` on `branch`, made at `now`, to the sessions whose edits it holds: only
/// edits made before it and within the window count. post-commit links HEAD as it is made;
/// an import of past sessions links the commits they made afterwards, oldest first. `db` is
/// caught up already.
pub(super) fn link_at(repo: &Repo, db: &Connection, head: &str, branch: &str, now: i64) -> Result<Option<String>> {
    let (head, branch) = (head.to_string(), branch.to_string());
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
    let existing = repo.read_note(&head);
    if !existing.is_empty() {
        // already attributed: never overwrite, but finish a link whose commit event is missing
        return recover(repo, db, &head, &branch, &changed, &existing, now);
    }
    let since_at = now - LINK_WINDOW_S;
    // evidence from this line of work only: this worktree, on this branch or made at the
    // commit's parent (changes left uncommitted travel along on `switch -c`). One session can
    // work in several worktrees and switch branches, and an event elsewhere neither claims
    // this commit nor becomes part of it. A detached HEAD is no line of work: only its parent.
    let worktree = repo.worktree_id();
    let parent = repo.git(&["rev-parse", "--verify", "-q", &format!("{head}^")]).trim().to_string();
    let born: Option<i64> = super::scope::born(repo).map(|(at, _)| at);
    // ("?": imported work whose branch its transcript does not say, which claims nothing)
    const OURS: &str = "worktree = ?1 AND type != 'commit' AND COALESCE(branch, '') != '?' \
                        AND ((COALESCE(branch, '') = ?2 AND ?2 != '') OR (?3 != '' AND head = ?3))";
    let candidates: Vec<String> = {
        let mut st = db.prepare(&format!(
            "SELECT session FROM events WHERE {OURS} AND at >= ?4 AND at <= ?5 GROUP BY session ORDER BY MAX(at) DESC"
        ))?;
        let rows = st.query_map(params![worktree, branch, parent, since_at, now], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // listed once for every candidate, and only when there is one
    let list = if candidates.is_empty() { return Ok(None) } else { repo.note_list() };
    // every session whose work the commit holds: two agents may each have changed a file of it
    let mut entries: Vec<(String, Vec<Span>)> = vec![];
    for session in candidates {
        let linked = Linked::read(repo, db, &list, &session, &worktree)?;
        let rows: Vec<Ev> = {
            let mut st = db.prepare(&format!(
                "SELECT seq, type, files, at, COALESCE(branch, ''), COALESCE(head, ''), commit_sha FROM events
                 WHERE session = ?4 AND {OURS} AND at <= ?5 ORDER BY at, seq"
            ))?;
            let r = st.query_map(params![worktree, branch, parent, session, now], |r| {
                Ok(Ev {
                    seq: r.get(0)?,
                    kind: r.get(1)?,
                    files: index::files_of(&r.get::<_, String>(2)?).into_iter().collect(),
                    at: r.get(3)?,
                    branch: r.get(4)?,
                    head: r.get(5)?,
                    sha: r.get(6)?,
                })
            })?;
            r.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let at_parent = |r: &Ev| !parent.is_empty() && r.head == parent;
        let own = |r: &Ev| if branch.is_empty() { r.branch.is_empty() && at_parent(r) } else { r.branch == branch };
        // an edit that claims this commit: recent (an old unlinked edit does not claim a later
        // commit), of one of its files, and not already tied to a commit of those files
        // and not contradicted by it: an edit dropped or left unstaged claims nothing. On this
        // branch an edit recorded without its text still counts; from another branch it must
        // be shown carried
        // (judged by the files not tied yet alone)
        let verdict = |r: &Ev| -> Option<Option<bool>> {
            if r.kind != "edit" || r.at < since_at {
                return None;
            }
            let fresh = linked.fresh(r, &worktree, &changed, |h, f| kept(repo, h, &r.sha, &r.files, f));
            (!fresh.is_empty()).then(|| kept(repo, &head, &r.sha, &r.files, &fresh))
        };
        let claims = |r: &Ev| verdict(r).is_some_and(|v| v != Some(false));
        // from another branch only such an edit made at this commit's parent before this
        // branch existed (`switch -c` took it along), with the request that led to it:
        // anything else there, or work a switch dropped, is that branch's business
        let carried = |r: &Ev| !own(r) && at_parent(r) && born.is_some_and(|b| r.at <= b) && verdict(r).is_some_and(|v| v == Some(true));
        // the commit takes whole turns (a prompt and what followed it up to the next prompt)
        // whose edits it holds; a turn whose edits went elsewhere, or none, stays open
        let mut turns: Vec<Vec<&Ev>> = vec![];
        for r in rows.iter().filter(|r| own(r)) {
            match turns.last_mut() {
                Some(t) if r.kind != "prompt" => t.push(r),
                _ => turns.push(vec![r]),
            }
        }
        let mut spans: Vec<Span> = vec![];
        for t in turns.iter().filter(|t| t.iter().any(|r| claims(r))) {
            // a run of events broken by one left out (another branch, another detached HEAD)
            // is a span of its own, so no span covers that event
            for r in t {
                Span::add_to(&mut spans, Span { first: r.seq, last: r.seq, worktree: worktree.clone(), branch: Some(r.branch.clone()) });
            }
        }
        for r in rows.iter().filter(|r| carried(r)) {
            // the request on the edit's own branch, wherever HEAD was then
            let asked: Option<i64> = db
                .query_row(
                    "SELECT MAX(seq) FROM events WHERE session = ?1 AND type = 'prompt' AND seq < ?2 AND worktree = ?3
                     AND COALESCE(branch, '') = ?4",
                    params![session, r.seq, worktree, r.branch],
                    |x| x.get(0),
                )
                .ok()
                .flatten();
            // the prompt and the edit alone: what lies between on that branch stays its own
            for seq in asked.into_iter().chain([r.seq]) {
                spans.push(Span { first: seq, last: seq, worktree: worktree.clone(), branch: Some(r.branch.clone()) });
            }
        }
        if spans.is_empty() {
            continue; // only a session that edited one of this commit's files can claim it
        }
        entries.push((session, spans));
    }
    if entries.is_empty() {
        return Ok(None);
    }
    // the note first: if it fails, no commit event marks these events as linked
    repo.note(&head, &note_of(&entries, false).to_string(), false)?;
    let mut last = None;
    for (session, spans) in &entries {
        let mut ev = commit_event(repo, session, &head, &branch, &changed, spans);
        ev["at"] = Value::from(now); // a past commit's event stands at its own time
        last = Some(write(repo, db, session, ev)?);
    }
    Ok(last)
}

/// What of a session's work in one worktree is linked already, from the notes of the commits
/// it made (a failed note leaves no link). The note's spans, not where its commit event sits:
/// an event restored later for an amended commit lands after newer edits.
struct Linked {
    /// every span linked (a merge's too), with its commit and the files that commit changed
    spans: Vec<(Span, String, BTreeSet<String>)>,
}

impl Linked {
    fn read(repo: &Repo, db: &Connection, list: &NoteList, session: &str, worktree: &str) -> Result<Linked> {
        let mut st =
            db.prepare("SELECT head, files FROM events WHERE session = ?1 AND type = 'commit' AND worktree = ?2 AND head IS NOT NULL")?;
        let made: Vec<(String, String)> =
            st.query_map(params![session, worktree], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let notes = repo.read_notes(list, &made.iter().map(|m| m.0.clone()).collect::<Vec<_>>());
        let mut out = Linked { spans: vec![] };
        for (h, files) in &made {
            let Some(note) = notes.get(h) else { continue };
            let files: BTreeSet<String> = index::files_of(files).into_iter().collect();
            for (s, spans) in note_entries(note) {
                for sp in spans.into_iter().filter(|sp| s == session && (sp.worktree.is_empty() || sp.worktree == worktree)) {
                    out.spans.push((sp, h.clone(), files.clone()));
                }
            }
        }
        Ok(out)
    }

    /// The files of `changed` an edit made that no commit it is tied to took yet: an edit of
    /// two files whose commit took one still claims the commit of the other, by that file
    /// alone, and never the first again. A commit that took the edit's turn but shows it did
    /// not carry the edit in a file (`judge` says Some(false): its hunk was left unstaged)
    /// has not taken that file from it.
    fn fresh(
        &self,
        r: &Ev,
        worktree: &str,
        changed: &BTreeSet<String>,
        judge: impl Fn(&str, &BTreeSet<String>) -> Option<bool>,
    ) -> BTreeSet<String> {
        let mut took = BTreeSet::new();
        for (s, head, files) in &self.spans {
            if s.covers(r.seq, worktree, &r.branch) {
                for f in files.iter().filter(|f| r.files.contains(*f) && changed.contains(*f)) {
                    if judge(head, &BTreeSet::from([f.clone()])) != Some(false) {
                        took.insert(f.clone());
                    }
                }
            }
        }
        r.files.iter().filter(|f| changed.contains(*f) && !took.contains(*f)).cloned().collect()
    }
}
