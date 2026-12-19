/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The journal branches and merges with the code: two worktrees from main, one merged, one not.

use super::git::Repo;
use super::tests::{git, out, setup};
use super::{capture, commands, index, link, merge, search};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

fn prompt(dir: &Path, session: &str, text: &str) {
    capture::record("claude", "UserPromptSubmit", &json!({"session_id": session, "cwd": dir.to_string_lossy(), "prompt": text})).unwrap();
}

/// A session that writes `file` in `dir` and commits it with `subject`.
fn work(dir: &Path, session: &str, file: &str, subject: &str) {
    prompt(dir, session, &format!("{session} lanterns idea"));
    let text = format!("{session} wrote this line of code\n");
    std::fs::write(dir.join(file), &text).unwrap();
    let p = json!({"session_id": session, "cwd": dir.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": dir.join(file).to_string_lossy(), "content": text}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", subject]);
    link::link_commit(&Repo::find(dir).unwrap()).unwrap();
}

fn seen(dir: &Path, q: &str) -> BTreeSet<String> {
    let db = index::open(&Repo::find(dir).unwrap()).unwrap();
    search::search(&db, q, 20, None).unwrap().into_iter().map(|h| h.session).collect()
}

fn set(xs: &[&str]) -> BTreeSet<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

#[test]
fn worktrees_see_main_up_to_their_fork_and_main_sees_only_what_was_merged() {
    let t = setup();
    prompt(&t.dir, "m1", "m1 lanterns decision on main");
    let (a, b) = (t.tmp.path().join("a"), t.tmp.path().join("b"));
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat-a", a.to_str().unwrap()]);
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat-b", b.to_str().unwrap()]);
    work(&a, "sa", "a.txt", "alpha");
    work(&b, "sb", "b.txt", "beta");
    assert_eq!(seen(&a, "lanterns"), set(&["m1", "sa"]), "A: main's memory and its own");
    assert_eq!(seen(&b, "lanterns"), set(&["m1", "sb"]), "B: never A's");
    assert_eq!(seen(&t.dir, "lanterns"), set(&["m1"]), "main: nothing unmerged");
    git(&t.dir, &["merge", "-q", "--no-ff", "-m", "merge a", "feat-a"]);
    assert_eq!(seen(&t.dir, "lanterns"), set(&["m1", "sa"]), "A merged, B not");
    // main moves on; a worktree started before does not see it
    std::fs::write(t.dir.join("later.txt"), "x\n").unwrap();
    git(&t.dir, &["add", "later.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "later"]);
    prompt(&t.dir, "m2", "m2 lanterns after the fork");
    assert!(!seen(&b, "lanterns").contains("m2"));
    assert!(seen(&t.dir, "lanterns").contains("m2"));
    assert_eq!(seen(&t.dir, "lanterns scope:all"), set(&["m1", "m2", "sa", "sb"]));
    let recent: BTreeSet<String> =
        commands::recent(&index::open(&t.repo).unwrap(), 10).unwrap().iter().map(|s| s["session"].as_str().unwrap().to_string()).collect();
    assert!(!recent.contains("sb"), "{recent:?}");
}

#[test]
fn a_squash_or_a_rebase_on_the_server_is_tied_to_its_sessions_after_the_pull() {
    let t = setup();
    let wt = t.tmp.path().join("wt");
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    work(&wt, "sq", "s.txt", "add helper");
    let helper = out(&wt, &["rev-parse", "HEAD"]);
    work(&wt, "rb", "r.txt", "add retry");
    let retry = out(&wt, &["rev-parse", "HEAD"]);
    // main moved on meanwhile (and a pick onto the same parent in the same second would
    // reproduce the very same commit)
    std::fs::write(t.dir.join("base.txt"), "base\n").unwrap();
    git(&t.dir, &["add", "base.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "base moves"]);
    // what the server does, made here where no post-commit hook links it
    let before = out(&t.dir, &["rev-parse", "HEAD"]);
    git(&t.dir, &["cherry-pick", &helper]);
    // a squash of the rest, its body listing the subject
    git(&t.dir, &["cherry-pick", "-n", &retry]);
    git(&t.dir, &["commit", "-q", "-m", "retries (#7)\n\n* add retry"]);
    let squash = out(&t.dir, &["rev-parse", "HEAD"]);
    assert_eq!(seen(&t.dir, "lanterns"), set(&[]), "nothing tied yet");
    let tied = merge::map_merged(&t.repo, &before, "HEAD", "main").unwrap();
    assert_eq!(tied.len(), 2, "{tied:?}");
    assert_eq!(seen(&t.dir, "lanterns"), set(&["sq", "rb"]));
    let note: serde_json::Value = serde_json::from_str(&t.repo.read_note(&squash)).unwrap();
    assert_eq!(note["session"], "rb");
    assert_eq!(commands::why(&t.repo, "s.txt", 1)["session"], "sq", "the rebased commit by its patch");
    assert!(merge::map_merged(&t.repo, &before, "HEAD", "main").unwrap().is_empty(), "tied once");
}

#[test]
fn a_squash_of_two_sessions_names_each_for_its_own_lines_and_a_common_subject_claims_nothing() {
    let t = setup();
    let wt = t.tmp.path().join("wt");
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    work(&wt, "one", "one.txt", "add one");
    work(&wt, "two", "two.txt", "add two");
    // elsewhere, an unrelated commit with a subject the squash body also lists
    let other = t.tmp.path().join("other");
    git(&t.dir, &["worktree", "add", "-q", "-b", "other", other.to_str().unwrap()]);
    work(&other, "far", "far.txt", "add two");
    // session two goes on working, not yet committed, while the squash lands
    prompt(&wt, "two", "two more lanterns");
    std::fs::write(wt.join("two.txt"), "two wrote this line of code\nand one more\n").unwrap();
    let p = json!({"session_id": "two", "cwd": wt.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": wt.join("two.txt").to_string_lossy(), "content": "and one more\n"}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    let before = out(&t.dir, &["rev-parse", "HEAD"]);
    git(&t.dir, &["merge", "-q", "--squash", "feat"]);
    git(&t.dir, &["commit", "-q", "-m", "both (#8)\n\n* add one\n* add two"]);
    merge::map_merged(&t.repo, &before, "HEAD", "main").unwrap();
    assert_eq!(seen(&t.dir, "lanterns"), set(&["one", "two"]), "far changed none of the squash's files");
    let w = commands::why(&t.repo, "two.txt", 1);
    assert_eq!(w["session"], "two", "{w}");
    assert_eq!(commands::why(&t.repo, "one.txt", 1)["session"], "one");
    // the work done before the tie is still the session's to link
    git(&wt, &["commit", "-q", "-am", "more"]);
    assert!(link::link_commit(&Repo::find(&wt).unwrap()).unwrap().is_some(), "the merge did not move its link boundary");
}

#[test]
fn a_detached_head_sees_its_own_events_only_in_its_history() {
    let t = setup();
    let first = out(&t.dir, &["rev-parse", "HEAD"]);
    std::fs::write(t.dir.join("x.txt"), "x\n").unwrap();
    git(&t.dir, &["add", "x.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "x"]);
    git(&t.dir, &["checkout", "-q", "--detach", "HEAD"]);
    prompt(&t.dir, "late", "late lanterns on a detached head");
    git(&t.dir, &["checkout", "-q", "--detach", &first]);
    assert!(!seen(&t.dir, "lanterns").contains("late"), "a commit before it does not see it");
    git(&t.dir, &["switch", "-q", "--orphan", "fresh"]);
    assert!(seen(&t.dir, "lanterns").is_empty(), "an orphan branch sees nothing of the rest");
}

#[test]
fn a_rebase_over_a_nearby_change_is_still_its_sessions() {
    let t = setup();
    let lines = |third: &str, extra: &str| format!("one\ntwo\n{third}\nfour\nfive\n{extra}");
    std::fs::write(t.dir.join("list.txt"), lines("three", "")).unwrap();
    git(&t.dir, &["add", "list.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "list"]);
    let wt = t.tmp.path().join("wt");
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    prompt(&wt, "rb", "rb lanterns: append six");
    let text = lines("three", "six appended by the agent\n");
    std::fs::write(wt.join("list.txt"), &text).unwrap();
    let p = json!({"session_id": "rb", "cwd": wt.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": wt.join("list.txt").to_string_lossy(), "content": text}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    let when = "2026-03-01T12:00:00Z";
    git(&wt, &["commit", "-q", "-am", "append six", "--date", when]);
    link::link_commit(&Repo::find(&wt).unwrap()).unwrap();
    let source = out(&wt, &["rev-parse", "HEAD"]);
    // another session's commit with the same subject on the same file, in the same second
    let far = t.tmp.path().join("far");
    git(&t.dir, &["worktree", "add", "-q", "-b", "far", far.to_str().unwrap()]);
    prompt(&far, "imp", "imp lanterns: a different six");
    let other = lines("three", "a different six\n");
    std::fs::write(far.join("list.txt"), &other).unwrap();
    let p = json!({"session_id": "imp", "cwd": far.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": far.join("list.txt").to_string_lossy(), "content": other}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    git(&far, &["commit", "-q", "-am", "append six", "--date", when]);
    link::link_commit(&Repo::find(&far).unwrap()).unwrap();
    let authored = |d: &Path| out(d, &["log", "-1", "--format=%an %ae %at"]);
    assert_eq!(authored(&wt), authored(&far), "same author, same second");
    // main changes a line inside the patch's context, then the server rebases onto it
    std::fs::write(t.dir.join("list.txt"), lines("THREE", "")).unwrap();
    git(&t.dir, &["commit", "-q", "-am", "shout three"]);
    let before = out(&t.dir, &["rev-parse", "HEAD"]);
    assert!(git(&t.dir, &["cherry-pick", &source]).status.success());
    let pid = |c: &str| {
        let id = t.repo.git_input(&["patch-id", "--stable"], &out(&t.dir, &["show", c]));
        id.split_whitespace().next().unwrap_or_default().to_string()
    };
    assert_ne!(pid(&source), pid("HEAD"), "the context moved, so the patch did too");
    merge::map_merged(&t.repo, &before, "HEAD", "main").unwrap();
    assert_eq!(seen(&t.dir, "lanterns"), set(&["rb"]), "tied by author, time and lines; not imp");
    assert_eq!(commands::why(&t.repo, "list.txt", 6)["session"], "rb");
}
