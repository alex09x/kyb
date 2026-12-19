/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! After a pull (git post-merge): a squash or rebase merge on the server made new commits
//! that no post-commit hook saw. Each one without a link is tied to the sessions of the
//! commits it replaced, found in this order:
//! - a squash titled `... (#N)`: pull request N's commits, asked of `gh` (when installed);
//! - a rebased commit: a linked commit with the same subject and the same patch;
//! - a squash body listing `* subject` lines: linked commits with those subjects.
//!
//! Every such session gets a commit event for the new commit, so the branch scope counts it
//! as merged, and the new commit gets a note, so `why` answers from it directly.

use super::git::Repo;
use super::{index, link};
use anyhow::Result;
use regex::Regex;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// At most this many new commits are looked at per pull.
const MAX_COMMITS: usize = 200;
const GH_TIMEOUT: Duration = Duration::from_secs(15);

/// Commit shas of pull request `n`, from `gh`; nothing when it is missing, slow or fails.
fn pr_commits(repo: &Repo, n: &str) -> Vec<String> {
    let Ok(mut child) = Command::new("gh")
        .args(["pr", "view", n, "--json", "commits", "--jq", ".commits[].oid"])
        .current_dir(&repo.top)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return vec![];
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => break,
            Ok(None) if start.elapsed() < GH_TIMEOUT => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                return vec![];
            }
        }
    }
    let mut out = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut s, &mut out);
    }
    out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

fn patch_id(repo: &Repo, commit: &str) -> String {
    let diff = repo.git(&["diff-tree", "-p", "--root", commit]);
    repo.git_input(&["patch-id", "--stable"], &diff).split_whitespace().next().unwrap_or("").to_string()
}

/// Linked commits (commit events) whose subject is `subject`.
fn linked_with_subject(repo: &Repo, db: &Connection, subject: &str) -> Vec<String> {
    let Ok(mut st) = db.prepare("SELECT commit_sha, head FROM events WHERE type = 'commit' AND instr(text, ?1) > 0") else { return vec![] };
    let rows: Vec<(String, String)> =
        st.query_map([subject], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default();
    rows.into_iter()
        .filter(|(sha, _)| {
            let ev: Value = serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default();
            ev["data"]["summary"].as_str() == Some(subject)
        })
        .map(|(_, head)| head)
        .collect()
}

/// The commits `c` replaced, by the three ways in the module comment.
fn sources_of(repo: &Repo, db: &Connection, c: &str) -> BTreeSet<String> {
    let subject = repo.git(&["log", "-1", "--format=%s", c]).trim().to_string();
    let body = repo.git(&["log", "-1", "--format=%b", c]);
    let mut out = BTreeSet::new();
    let pr = Regex::new(r"\(#(\d+)\)\s*$").expect("pr pattern");
    if let Some(n) = pr.captures(&subject).map(|m| m[1].to_string()) {
        out.extend(pr_commits(repo, &n));
    }
    let same = linked_with_subject(repo, db, &subject);
    if !same.is_empty() {
        let pid = patch_id(repo, c);
        out.extend(same.into_iter().filter(|s| s != c && !pid.is_empty() && patch_id(repo, s) == pid));
    }
    for line in body.lines().filter_map(|l| l.trim().strip_prefix("* ")) {
        out.extend(linked_with_subject(repo, db, line.trim()));
    }
    out.remove(c);
    out
}

/// (session, first event, last event) of a linked commit: its note, else its commit event.
fn session_of(repo: &Repo, db: &Connection, commit: &str) -> Option<(String, i64, i64)> {
    let n: Value = serde_json::from_str(&repo.read_note(commit)).unwrap_or_default();
    if let (Some(s), Some(a), Some(b)) = (n["session"].as_str(), n["events"][0].as_i64(), n["events"][1].as_i64()) {
        return Some((s.to_string(), a, b));
    }
    db.query_row("SELECT session, seq FROM events WHERE type = 'commit' AND head = ?1 LIMIT 1", [commit], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })
    .ok()
    .map(|(s, seq)| (s, 1, seq))
}

/// Tie the new commits in `from..to` to their sessions; returns one line per tied commit.
pub fn map_merged(repo: &Repo, from: &str, to: &str) -> Result<Vec<String>> {
    let range = if from.is_empty() { to.to_string() } else { format!("{from}..{to}") };
    let new: Vec<String> = repo.git(&["rev-list", &range]).lines().take(MAX_COMMITS).map(String::from).collect();
    let db = index::connect(repo)?;
    index::catch_up(repo, &db)?;
    let branch = repo.head().1;
    let mut done = vec![];
    for c in new {
        if !repo.read_note(&c).is_empty() {
            continue; // made here, or tied already
        }
        let mut sessions: Vec<(String, i64, i64)> = vec![];
        for s in sources_of(repo, &db, &c) {
            if let Some(x) = session_of(repo, &db, &s) {
                if !sessions.iter().any(|y| y.0 == x.0) {
                    sessions.push(x);
                }
            }
        }
        let Some(first) = sessions.first().cloned() else { continue };
        let changed: BTreeSet<String> = repo
            .git(&["diff-tree", "-z", "--root", "--no-commit-id", "--name-only", "-r", "-m", "--first-parent", &c])
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        // the note first, as in link: a commit event never marks events as linked without it
        let all: Vec<Value> = sessions.iter().map(|(s, a, b)| json!({"session": s, "events": [a, b]})).collect();
        let note = json!({"kyb_journal": 1, "session": first.0, "events": [first.1, first.2], "sessions": all, "merged": true});
        repo.note(&c, &note.to_string(), false)?;
        for (s, a, b) in &sessions {
            let ev = link::commit_event(repo, s, &c, &branch, &changed, *a, *b);
            link::write(repo, &db, s, ev)?;
        }
        done.push(format!("{} <- {}", &c[..12.min(c.len())], sessions.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join(", ")));
    }
    Ok(done)
}
