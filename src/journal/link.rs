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
    /// the journal commit that holds the event
    sha: String,
}

/// Whether commit `head` makes the change the edit in journal commit `sha` made: a line the
/// edit wrote, indentation and all, is among the lines the commit adds to one of its files;
/// for an edit that wrote nothing, a line it replaced is among the lines the commit removes.
/// An edit a switch dropped and a hand redid differently is not carried. An input cut at the
/// journal's limit proves nothing, nor does a line the journal masked.
fn kept(repo: &Repo, head: &str, sha: &str, files: &BTreeSet<String>) -> bool {
    let ev: Value = serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default();
    let Ok(input) = serde_json::from_str::<Value>(ev["data"]["input"].as_str().unwrap_or("")) else { return false };
    let wrote = super::why::written(&input.to_string());
    let replaced = input["old_string"].as_str().unwrap_or("");
    let usable = |text: &str| -> BTreeSet<String> {
        text.lines()
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .filter(|l| !l.trim().is_empty() && !l.contains(redact::MASK))
            .map(String::from)
            .collect()
    };
    let (added, removed) = (usable(&wrote), usable(replaced));
    files.iter().any(|f| {
        let diff = repo.git(&[
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--text",
            "--no-textconv",
            "-U0",
            &format!("{head}^"),
            head,
            "--",
            &format!(":(literal){f}"),
        ]);
        // hunk lines only: a header ("+++ b/x") comes before the first "@@"
        let hunks: Vec<&str> = diff.lines().skip_while(|l| !l.starts_with("@@")).collect();
        let has = |sign: char, want: &BTreeSet<String>| {
            hunks.iter().filter_map(|l| l.strip_prefix(sign)).any(|l| want.contains(l.strip_suffix('\r').unwrap_or(l)))
        };
        // removed lines are evidence only for an edit that wrote nothing at all
        if wrote.trim().is_empty() {
            !removed.is_empty() && has('-', &removed)
        } else {
            has('+', &added)
        }
    })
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
    // when this branch was created off another one (`switch -c`, `checkout -b`), by its
    // reflog; a first commit's branch or one without a reflog is never taken as new
    let born: Option<i64> = (!branch.is_empty())
        .then(|| repo.git(&["reflog", "show", "--date=unix", "--format=%gd %gs", &format!("refs/heads/{branch}")]))
        .and_then(|l| {
            // refs/heads/feat@{1766000000} branch: Created from HEAD
            let (at, how) = l.lines().last()?.trim().split_once(' ')?;
            how.starts_with("branch: Created from").then_some(())?;
            at.rsplit_once("@{")?.1.strip_suffix('}')?.parse().ok()
        });
    const OURS: &str = "worktree = ?1 AND type != 'commit' AND ((COALESCE(branch, '') = ?2 AND ?2 != '') OR (?3 != '' AND head = ?3))";
    let candidates: Vec<String> = {
        let mut st = db.prepare(&format!("SELECT session FROM events WHERE {OURS} AND at >= ?4 GROUP BY session ORDER BY MAX(at) DESC"))?;
        let rows = st.query_map(params![worktree, branch, parent, since_at], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // listed once for every candidate, and only when there is one
    let list = if candidates.is_empty() { return Ok(None) } else { repo.note_list() };
    for session in candidates {
        let linked = Linked::read(repo, &db, &list, &session, &worktree)?;
        let rows: Vec<Ev> = {
            let mut st = db.prepare(&format!(
                "SELECT seq, type, files, at, COALESCE(branch, ''), COALESCE(head, ''), commit_sha FROM events
                 WHERE session = ?4 AND {OURS} ORDER BY seq"
            ))?;
            let r = st.query_map(params![worktree, branch, parent, session], |r| {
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
            r.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().filter(|r| linked.open(r.seq, &worktree, &r.branch)).collect()
        };
        let at_parent = |r: &Ev| !parent.is_empty() && r.head == parent;
        let own = |r: &Ev| if branch.is_empty() { r.branch.is_empty() && at_parent(r) } else { r.branch == branch };
        // from another branch only an edit of this commit's files, made at its parent before
        // this branch existed (`switch -c` took it along) and whose text the commit holds, with
        // the request that led to it: a prompt or a file left there, or work a switch dropped,
        // is that branch's business
        let carried = |r: &Ev| {
            !own(r)
                && r.kind == "edit"
                && at_parent(r)
                && born.is_some_and(|b| r.at <= b)
                && !r.files.is_disjoint(&changed)
                && kept(repo, &head, &r.sha, &r.files)
        };
        // the edit itself must be recent: an old unlinked edit does not claim a later commit
        let edited: BTreeSet<&String> =
            rows.iter().filter(|r| r.kind == "edit" && r.at >= since_at && (own(r) || carried(r))).flat_map(|r| &r.files).collect();
        if !edited.iter().any(|f| changed.contains(*f)) {
            continue; // only a session that edited one of this commit's files can claim it
        }
        // a run of events broken by one left out (another branch, another detached HEAD,
        // linked already) is a span of its own, so no span covers that event
        let mut spans: Vec<Span> = vec![];
        for r in rows.iter().filter(|r| own(r)) {
            Span::add_to(&mut spans, Span { first: r.seq, last: r.seq, worktree: worktree.clone(), branch: Some(r.branch.clone()) });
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
                .flatten()
                .filter(|p| linked.open(*p, &worktree, &r.branch));
            // the prompt and the edit alone: what lies between on that branch stays its own
            for seq in asked.into_iter().chain([r.seq]) {
                spans.push(Span { first: seq, last: seq, worktree: worktree.clone(), branch: Some(r.branch.clone()) });
            }
        }
        // the note first: if it fails, no commit event marks these events as linked
        let entries = [(session.clone(), spans.clone())];
        repo.note(&head, &note_of(&entries, false).to_string(), false)?;
        let ev = commit_event(repo, &session, &head, &branch, &changed, &spans);
        return write(repo, &db, &session, ev).map(Some);
    }
    Ok(None)
}

/// What of a session's work in one worktree is linked already, from the notes of the commits
/// it made (a failed note leaves no link). The note's spans, not where its commit event sits:
/// an event restored later for an amended commit lands after newer edits.
struct Linked {
    /// per branch, where the commits made on it end their own branch's spans: what came
    /// before on that branch was asked and answered then
    ends: Vec<(Option<String>, i64)>,
    /// every span linked (a merge's too): none of its events claims a commit again
    spans: Vec<Span>,
}

impl Linked {
    fn read(repo: &Repo, db: &Connection, list: &NoteList, session: &str, worktree: &str) -> Result<Linked> {
        let mut st = db.prepare(
            "SELECT head, COALESCE(branch, '') FROM events WHERE session = ?1 AND type = 'commit' AND worktree = ?2 AND head IS NOT NULL",
        )?;
        let made: Vec<(String, String)> =
            st.query_map(params![session, worktree], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let notes = repo.read_notes(list, &made.iter().map(|m| m.0.clone()).collect::<Vec<_>>());
        let mut out = Linked { ends: vec![], spans: vec![] };
        for (h, on) in &made {
            let Some(note) = notes.get(h) else { continue };
            // a merge mapped after a pull ties old work to a new commit and moves no boundary
            let merged = is_merge_note(note);
            for (s, spans) in note_entries(note) {
                for sp in spans.into_iter().filter(|sp| s == session && (sp.worktree.is_empty() || sp.worktree == worktree)) {
                    // only a commit's own branch moves: an edit `switch -c` carried away leaves
                    // the rest of its old branch's work open; a detached HEAD has no line of work
                    if !merged && !on.is_empty() && sp.branch.as_deref().is_none_or(|b| b == on) {
                        out.ends.push((sp.branch.clone(), sp.last));
                    }
                    out.spans.push(sp);
                }
            }
        }
        Ok(out)
    }

    /// Whether event `seq` on `branch` is still open to claim a commit.
    fn open(&self, seq: i64, worktree: &str, branch: &str) -> bool {
        // a span from before branches were recorded bounds every branch
        let end = self.ends.iter().filter(|(x, _)| x.as_deref().is_none_or(|x| x == branch)).map(|e| e.1).max().unwrap_or(0);
        seq > end && !self.spans.iter().any(|s| s.covers(seq, worktree, branch))
    }
}
