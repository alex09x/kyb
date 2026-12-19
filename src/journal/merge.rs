/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! After a pull (git post-merge, post-rewrite): a squash or rebase merge on the server made
//! new commits that no post-commit hook saw. Each one without a link is tied to the sessions
//! of the commits it replaced:
//! - a squash titled `... (#N)`: pull request N's commits, asked of `gh` (when installed);
//!   when that answers, nothing else is guessed;
//! - a rebased commit: a linked commit with the same subject and either the same patch or
//!   the same author, author time and removed and added lines on a shared file (a rebase over
//!   nearby changes alters the patch id, not these);
//! - a squash body listing `* subject` lines: linked commits with those subjects that
//!   changed one of the same files.
//!
//! Every such session gets a commit event for the new commit, so the branch scope counts it
//! as merged, and the new commit gets a note naming all of them, so `why` answers from it.

use super::git::Repo;
use super::{index, link};
use anyhow::{bail, Result};
use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GH_TIMEOUT: Duration = Duration::from_secs(15);
const LOCK_STALE: Duration = Duration::from_secs(30 * 60);

/// Commit shas of pull request `n`, from `gh`; None when it is missing, slow or fails.
fn pr_commits(repo: &Repo, n: &str) -> Option<Vec<String>> {
    let Ok(mut child) = Command::new("gh")
        .args(["pr", "view", n, "--json", "commits", "--jq", ".commits[].oid"])
        .current_dir(&repo.top)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return None;
    };
    // read while waiting: a long answer must not fill the pipe and stall gh until the timeout
    let reader = child.stdout.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut out = String::new();
            let _ = std::io::Read::read_to_string(&mut s, &mut out);
            out
        })
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => break,
            Ok(None) if start.elapsed() < GH_TIMEOUT => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = reader.and_then(|r| r.join().ok())?;
    let shas: Vec<String> = out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    (!shas.is_empty()).then_some(shas)
}

fn patch_id(repo: &Repo, commit: &str) -> String {
    let diff = repo.git(&["diff-tree", "-p", "--root", commit]);
    repo.git_input(&["patch-id", "--stable"], &diff).split_whitespace().next().unwrap_or("").to_string()
}

fn changed_files(repo: &Repo, c: &str) -> BTreeSet<String> {
    repo.git(&["diff-tree", "-z", "--root", "--no-commit-id", "--name-only", "-r", "-m", "--first-parent", c])
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// What a rebase keeps of a commit even when its context moved: author, author time and the
/// lines it removed and added, in order. Empty when the commit is gone or changed no text
/// line (binary data): nothing to compare, so no match.
fn rebase_key(repo: &Repo, c: &str) -> String {
    let author = repo.git(&["log", "-1", "--format=%an <%ae> %at", c]);
    if author.trim().is_empty() {
        return String::new();
    }
    let (removed, added) = hunk_lines(repo, c);
    if removed.is_empty() && added.is_empty() {
        return String::new();
    }
    format!("{}\n{}\n{}", author.trim(), removed.join("\n"), added.join("\n"))
}

/// The lines a commit removed and added, in order, apart: how git interleaves them depends
/// on the context.
fn hunk_lines(repo: &Repo, c: &str) -> (Vec<String>, Vec<String>) {
    let diff = repo.git(&["diff-tree", "-p", "--root", "--no-commit-id", c]);
    let (mut removed, mut added) = (vec![], vec![]);
    let mut in_hunk = false;
    for l in diff.lines() {
        if l.starts_with("diff --git ") {
            in_hunk = false; // a file header: its ---/+++ lines are not content
        } else if l.starts_with("@@") {
            in_hunk = true;
        } else if in_hunk && l.starts_with('-') {
            removed.push(l.to_string());
        } else if in_hunk && l.starts_with('+') {
            added.push(l.to_string());
        }
    }
    (removed, added)
}

/// Whether the squash `c` carries the change of `source`: every line it removed and added is
/// among c's. Used when several commits share a subject, where the subject decides nothing.
fn carried(repo: &Repo, c_lines: &(BTreeSet<String>, BTreeSet<String>), source: &str) -> bool {
    let (removed, added) = hunk_lines(repo, source);
    (!removed.is_empty() || !added.is_empty())
        && removed.iter().all(|l| c_lines.0.contains(l))
        && added.iter().all(|l| c_lines.1.contains(l))
}

/// A linked commit: its sha and the files it changed.
struct Linked {
    head: String,
    files: BTreeSet<String>,
}

/// Linked commits (commit events) whose subject is `subject`.
fn linked_with_subject(repo: &Repo, db: &Connection, subject: &str) -> Vec<Linked> {
    let Ok(mut st) = db.prepare("SELECT commit_sha, head, files FROM events WHERE type = 'commit' AND instr(text, ?1) > 0") else {
        return vec![];
    };
    let rows: Vec<(String, String, String)> =
        st.query_map([subject], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default();
    rows.into_iter()
        .filter_map(|(sha, head, files)| {
            let ev: Value = serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default();
            if ev["data"]["summary"].as_str() != Some(subject) {
                return None;
            }
            Some(Linked { files: index::files_of(&files).into_iter().collect(), head })
        })
        .collect()
}

/// The commits `c` replaced, by the ways in the module comment.
fn sources_of(repo: &Repo, db: &Connection, c: &str, changed: &BTreeSet<String>) -> BTreeSet<String> {
    let subject = repo.git(&["log", "-1", "--format=%s", c]).trim().to_string();
    let pr = Regex::new(r"\(#(\d+)\)\s*$").expect("pr pattern");
    if let Some(n) = pr.captures(&subject).map(|m| m[1].to_string()) {
        if let Some(shas) = pr_commits(repo, &n) {
            // the server's own answer, even when it names only `c` itself: nothing is guessed
            let mut out: BTreeSet<String> = shas.into_iter().collect();
            out.remove(c);
            return out;
        }
    }
    let mut out = BTreeSet::new();
    let same = linked_with_subject(repo, db, &subject);
    if !same.is_empty() {
        // a rebase keeps the subject, the author and the changed lines; the patch id changes
        // when the context moved, so either the same patch or the same author, time and lines
        let pid = patch_id(repo, c);
        let key = rebase_key(repo, c);
        out.extend(
            same.into_iter()
                .filter(|l| {
                    l.head != c
                        && ((!pid.is_empty() && patch_id(repo, &l.head) == pid && changed_files(repo, &l.head) == *changed)
                            || (!key.is_empty() && !l.files.is_disjoint(changed) && rebase_key(repo, &l.head) == key))
                })
                .map(|l| l.head),
        );
    }
    // a subject alone is weak ("fix tests"): the commit must also have changed one of c's
    // files, and when several such commits share the subject (two worktrees, the same fix
    // message), only those whose lines the squash carries
    let body = repo.git(&["log", "-1", "--format=%b", c]);
    let mut c_lines: Option<(BTreeSet<String>, BTreeSet<String>)> = None;
    for line in body.lines().filter_map(|l| l.trim().strip_prefix("* ")) {
        let heads: BTreeSet<String> = linked_with_subject(repo, db, line.trim())
            .into_iter()
            .filter(|l| l.head != c && !l.files.is_disjoint(changed))
            .map(|l| l.head)
            .collect();
        if heads.len() <= 1 {
            out.extend(heads);
            continue;
        }
        let lines = c_lines.get_or_insert_with(|| {
            let (r, a) = hunk_lines(repo, c);
            (r.into_iter().collect(), a.into_iter().collect())
        });
        out.extend(heads.into_iter().filter(|h| carried(repo, lines, h)));
    }
    out.remove(c);
    out
}

/// (session, first event, last event) for each session a linked commit is tied to: its note
/// (every session of a merge note), else its commit events.
fn sessions_of(repo: &Repo, db: &Connection, commit: &str) -> Vec<(String, i64, i64)> {
    let n: Value = serde_json::from_str(&repo.read_note(commit)).unwrap_or_default();
    let range = |v: &Value| match (v["session"].as_str(), v["events"][0].as_i64(), v["events"][1].as_i64()) {
        (Some(s), Some(a), Some(b)) => Some((s.to_string(), a, b)),
        _ => None,
    };
    if let Some(all) = n["sessions"].as_array() {
        return all.iter().filter_map(range).collect();
    }
    if let Some(one) = range(&n) {
        return vec![one];
    }
    let Ok(mut st) = db.prepare("SELECT session, MAX(seq) FROM events WHERE type = 'commit' AND head = ?1 GROUP BY session") else {
        return vec![];
    };
    st.query_map([commit], |r| Ok((r.get::<_, String>(0)?, 1, r.get::<_, i64>(1)?)))
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default()
}

fn has_commit_event(db: &Connection, session: &str, c: &str) -> bool {
    db.query_row("SELECT 1 FROM events WHERE session = ?1 AND type = 'commit' AND head = ?2", params![session, c], |r| r.get::<_, i64>(0))
        .is_ok()
}

/// Tie the new commits in `from..to` to their sessions; returns one line per tied commit.
/// `branch` is where the pull landed, given by the hook: the checkout may have moved since.
pub fn map_merged(repo: &Repo, from: &str, to: &str, branch: &str) -> Result<Vec<String>> {
    if from.is_empty() {
        bail!("no range: give FROM (the commit before the pull, ORIG_HEAD)");
    }
    let range = format!("{from}..{to}");
    // every commit of the range, parents first: the run is in the background, and a part
    // left over would never be tied
    let all: Vec<String> = repo.git_checked(&["rev-list", "--reverse", "--topo-order", &range])?.lines().map(String::from).collect();
    // two pulls in a row start two runs: one at a time, so a tie is never written twice
    let _lock = Lock::take(repo)?;
    let db = index::connect(repo)?;
    index::catch_up(repo, &db)?;
    let mut done = vec![];
    for c in &all {
        let changed = changed_files(repo, c);
        let existing = repo.read_note(c);
        if !existing.is_empty() {
            // made here, or tied already; a tie cut short before all its commit events were
            // written is finished
            if link::is_merge_note(&existing) {
                for (s, a, b) in sessions_of(repo, &db, c) {
                    if !has_commit_event(&db, &s, c) {
                        link::write(repo, &db, &s, link::commit_event(repo, &s, c, branch, &changed, a, b))?;
                    }
                }
            }
            continue;
        }
        // one entry per session, its ranges joined
        let mut sessions: BTreeMap<String, (i64, i64)> = BTreeMap::new();
        for s in sources_of(repo, &db, c, &changed) {
            for (sid, a, b) in sessions_of(repo, &db, &s) {
                let r = sessions.entry(sid).or_insert((a, b));
                *r = (r.0.min(a), r.1.max(b));
            }
        }
        let Some((first, (fa, fb))) = sessions.iter().next().map(|(s, r)| (s.clone(), *r)) else { continue };
        // the note first, as in link: a commit event never marks events as linked without it
        let list: Vec<Value> = sessions.iter().map(|(s, (a, b))| json!({"session": s, "events": [a, b]})).collect();
        let note = json!({"kyb_journal": 1, "session": first, "events": [fa, fb], "sessions": list, "merged": true});
        repo.note(c, &note.to_string(), false)?;
        for (s, (a, b)) in &sessions {
            link::write(repo, &db, s, link::commit_event(repo, s, c, branch, &changed, *a, *b))?;
        }
        done.push(format!("{} <- {}", &c[..12.min(c.len())], sessions.keys().cloned().collect::<Vec<_>>().join(", ")));
    }
    Ok(done)
}

/// A lock file in the private kyb directory, removed on drop; a lock older than LOCK_STALE
/// was left by a run that died and is taken over.
struct Lock(PathBuf);

impl Lock {
    fn take(repo: &Repo) -> Result<Lock> {
        let path = repo.kyb_dir()?.join("merged.lock");
        let start = Instant::now();
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Lock(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                    if age.is_some_and(|a| a > LOCK_STALE) {
                        let _ = std::fs::remove_file(&path);
                    } else if start.elapsed() > LOCK_STALE {
                        bail!("{} is held by another run", path.display());
                    } else {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
