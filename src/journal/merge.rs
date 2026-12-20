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
use super::link::Span;
use super::{index, link};
use anyhow::{bail, Result};
use regex::Regex;
use rusqlite::Connection;
use serde_json::Value;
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
    // --verbatim keeps whitespace: indentation can be the whole change (Python). A git without
    // it (before 2.39) gives no id, and only the line-by-line key can match
    repo.git_input(&["patch-id", "--verbatim"], &diff).split_whitespace().next().unwrap_or("").to_string()
}

fn changed_files(repo: &Repo, c: &str) -> BTreeSet<String> {
    repo.git(&["diff-tree", "-z", "--root", "--no-commit-id", "--name-only", "-r", "-m", "--first-parent", c])
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// What a rebase keeps of a commit even when its context moved: author, author time and the
/// lines it removed and added, in order, each under its file: the same lines in other files
/// are another change. Empty when the commit is gone or changed no text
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

/// The lines a commit removed and added, in order, apart (how git interleaves them depends
/// on the context), each prefixed by its file's name.
fn hunk_lines(repo: &Repo, c: &str) -> (Vec<String>, Vec<String>) {
    let (mut removed, mut added) = (vec![], vec![]);
    for (f, l) in file_lines(repo, c) {
        let keyed = format!("{f}\0{l}");
        if l.starts_with('-') {
            removed.push(keyed);
        } else {
            added.push(keyed);
        }
    }
    (removed, added)
}

/// (file, `-line` or `+line`) for every removed and added line of a commit, by path, each
/// file's lines in diff order. The names come from `changed_files` (NUL-separated): one diff
/// for the commit, each header looked up among the known names; a name git quotes in the
/// header gets a diff of its own.
fn file_lines(repo: &Repo, c: &str) -> Vec<(String, String)> {
    let files = changed_files(repo, c);
    let headers: BTreeMap<String, &String> = files.iter().map(|f| (format!("a/{f} b/{f}"), f)).collect();
    let parse = |diff: &str, fixed: Option<&str>, out: &mut Vec<(String, String)>, seen: &mut BTreeSet<String>| {
        let mut file: Option<String> = None;
        let mut in_hunk = false;
        for l in diff.lines() {
            if let Some(rest) = l.strip_prefix("diff --git ") {
                in_hunk = false; // a file header: its ---/+++ lines are not content
                file = fixed.map(String::from).or_else(|| headers.get(rest).map(|f| f.to_string()));
                if let Some(f) = &file {
                    seen.insert(f.clone());
                }
            } else if l.starts_with("@@") {
                in_hunk = true;
            } else if in_hunk && (l.starts_with('-') || l.starts_with('+')) {
                if let Some(f) = &file {
                    out.push((f.clone(), l.to_string()));
                }
            }
        }
    };
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    let all = repo.git(&["-c", "core.quotePath=false", "diff-tree", "-p", "--root", "--no-commit-id", c]);
    parse(&all, None, &mut out, &mut seen);
    for f in files.iter().filter(|f| !seen.contains(*f)) {
        let one = repo.git(&["diff-tree", "-p", "--root", "--no-commit-id", c, "--", &format!(":(literal){f}")]);
        parse(&one, Some(f), &mut out, &mut BTreeSet::new());
    }
    // by path, whichever diff a file came from: stable, so each file keeps its line order
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Every entry of a commit's tree, path to "mode type object"; None when it cannot be read.
fn tree_entries(repo: &Repo, commit: &str) -> Option<BTreeMap<String, String>> {
    let listing = repo.git_checked(&["ls-tree", "-r", "-z", "--full-tree", commit]).ok()?;
    Some(listing.split('\0').filter_map(|x| x.split_once('\t')).map(|(e, p)| (p.to_string(), e.to_string())).collect())
}

/// Each (file, line) of a commit's change with how many times it occurs.
type LineCounts = BTreeMap<(String, String), usize>;

fn line_counts(repo: &Repo, c: &str) -> LineCounts {
    let mut m = LineCounts::new();
    for k in file_lines(repo, c) {
        *m.entry(k).or_default() += 1;
    }
    m
}

/// Whether commit `c` carries the change of `source` (see carried).
pub(super) fn carries(repo: &Repo, c: &str, source: &str) -> bool {
    !made_after(repo, c, source) && tree_entries(repo, c).is_some_and(|tree| carried(repo, &tree, &line_counts(repo, c), source))
}

/// Whether `source` was made on top of `c` (c is its ancestor): a commit after `c`, even
/// one that puts an old line back, cannot be where `c`'s content came from.
fn made_after(repo: &Repo, c: &str, source: &str) -> bool {
    repo.git_checked(&["merge-base", "--is-ancestor", c, source]).is_ok()
}

/// Whether the squash `c` carries the change of `source`, file by file: the file ends as
/// `source` left it (tree entry: mode, type and object), or it has the same mode there and
/// each line `source` removed and added is among c's changes to that file, as often. The
/// subject of a squash body decides nothing alone; a tree that cannot be read carries nothing.
fn carried(repo: &Repo, c_tree: &BTreeMap<String, String>, c_lines: &LineCounts, source: &str) -> bool {
    let Some(s_tree) = tree_entries(repo, source) else { return false };
    let files = changed_files(repo, source);
    let lines = line_counts(repo, source);
    let mode = |e: Option<&String>| e.and_then(|e| e.split_whitespace().next().map(String::from));
    !files.is_empty()
        && files.iter().all(|f| {
            let (se, ce) = (s_tree.get(f), c_tree.get(f));
            let mut own = lines.iter().filter(|((lf, _), _)| lf == f).peekable();
            se == ce || (mode(se) == mode(ce) && own.peek().is_some() && own.all(|(k, n)| c_lines.get(k).is_some_and(|m| m >= n)))
        })
}

/// A linked commit: its sha and the files it changed.
struct Linked {
    head: String,
    files: BTreeSet<String>,
}

/// Linked commits (commit events) whose subject is `subject`.
fn linked_with_subject(repo: &Repo, db: &Connection, subject: &str) -> Vec<Linked> {
    // stored the way `link::commit_event` stores it: masked unless masking was off when it was
    // written, and before 0.10.3 also with words in another script replaced. Those forms can
    // be lossy: the commit a candidate names must carry the very same subject in git
    let original = subject;
    let mut forms = BTreeSet::new();
    for (mask, english) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut stored = Value::from(subject);
        if mask {
            super::redact::redact_value(&mut stored);
        }
        if english {
            super::language::clean_value(&mut stored);
        }
        forms.insert(stored.as_str().unwrap_or_default().to_string());
    }
    let Ok(mut st) = db.prepare("SELECT commit_sha, head, files FROM events WHERE type = 'commit' AND instr(text, ?1) > 0") else {
        return vec![];
    };
    let mut rows: BTreeSet<(String, String, String)> = BTreeSet::new();
    for form in &forms {
        if let Ok(r) = st.query_map([form], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) {
            rows.extend(r.filter_map(|x| x.ok()));
        }
    }
    rows.into_iter()
        .filter_map(|(sha, head, files)| {
            let ev: Value = serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default();
            if !ev["data"]["summary"].as_str().is_some_and(|s| forms.contains(s)) {
                return None;
            }
            let theirs = repo.git(&["log", "-1", "--format=%s", &head]);
            if !theirs.is_empty() && theirs.trim() != original {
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
            let mut out: BTreeSet<String> = shas.into_iter().filter(|h| !made_after(repo, c, h)).collect();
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
    // files, and the squash must carry its change (see carried)
    let body = repo.git(&["log", "-1", "--format=%b", c]);
    // (two commits of one squash with the same subject, the second rewriting the first's
    // lines, then tie neither: no tie without evidence)
    let mut c_state: Option<Option<(BTreeMap<String, String>, LineCounts)>> = None;
    for line in body.lines().filter_map(|l| l.trim().strip_prefix("* ")) {
        let heads: BTreeSet<String> = linked_with_subject(repo, db, line.trim())
            .into_iter()
            .filter(|l| l.head != c && !l.files.is_disjoint(changed))
            .map(|l| l.head)
            .collect();
        if heads.is_empty() {
            continue;
        }
        // even one candidate: the real author may have worked in another clone, and the one
        // found here is a local, unmerged commit with the same subject and file
        let state = c_state.get_or_insert_with(|| tree_entries(repo, c).map(|t| (t, line_counts(repo, c))));
        if let Some((tree, lines)) = state {
            out.extend(heads.into_iter().filter(|h| !made_after(repo, c, h) && carried(repo, tree, lines, h)));
        }
    }
    out.remove(c);
    // no path may take a commit made on top of `c` for its source
    out.retain(|h| !made_after(repo, c, h));
    out
}

/// Each session a linked commit is tied to with its spans: its note (every session of a merge
/// note), else its commit events' own spans.
fn sessions_of(repo: &Repo, db: &Connection, commit: &str) -> Vec<(String, Vec<Span>)> {
    let entries = link::note_entries(&repo.read_note(commit));
    if !entries.is_empty() {
        return entries;
    }
    let Ok(mut st) = db.prepare("SELECT session, commit_sha FROM events WHERE type = 'commit' AND head = ?1") else {
        return vec![];
    };
    let rows: Vec<(String, String)> =
        st.query_map([commit], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default();
    rows.into_iter()
        .filter_map(|(session, sha)| {
            let ev: Value = serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).ok()?;
            Some((session, Some(Span::all(&ev["data"])).filter(|s| !s.is_empty())?))
        })
        .collect()
}

/// Tie the new commits in `from..to` to their sessions; returns one line per tied commit.
/// `branch` is where the pull landed, given by the hook: the checkout may have moved since.
pub fn map_merged(repo: &Repo, from: &str, to: &str, branch: &str) -> Result<Vec<String>> {
    if from.is_empty() {
        bail!("no range: give FROM (the commit before the pull, ORIG_HEAD)");
    }
    // the journal keeps a branch by its id, as `Repo::head` gives it
    let branch = &super::redact::ident(branch);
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
            // made here, tied already, or a note git copied onto a rebased or amended commit:
            // each of its sessions gets the commit event the copy lacks, so the commit is seen
            // where it landed (a tie cut short is finished the same way)
            link::recover(repo, &db, c, branch, &changed, &existing, chrono::Utc::now().timestamp())?;
            continue;
        }
        // one entry per session, its spans joined per worktree
        let mut sessions: BTreeMap<String, Vec<Span>> = BTreeMap::new();
        for s in sources_of(repo, &db, c, &changed) {
            for (sid, found) in sessions_of(repo, &db, &s) {
                let mine = sessions.entry(sid).or_default();
                for one in found {
                    Span::add_to(mine, one);
                }
            }
        }
        if sessions.is_empty() {
            continue;
        }
        // the note first, as in link: a commit event never marks events as linked without it
        let entries: Vec<(String, Vec<Span>)> = sessions.iter().map(|(s, r)| (s.clone(), r.clone())).collect();
        repo.note(c, &link::note_of(&entries, true).to_string(), false)?;
        for (s, span) in &sessions {
            link::write(repo, &db, s, link::commit_event(repo, s, c, branch, &changed, span))?;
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
