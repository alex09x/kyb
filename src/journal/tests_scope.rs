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

#[test]
fn two_worktrees_with_the_same_subject_are_told_apart_by_the_lines_the_squash_carries() {
    let t = setup();
    std::fs::write(t.dir.join("one.txt"), "base line\n").unwrap();
    git(&t.dir, &["add", "one.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "one"]);
    let (a, b) = (t.tmp.path().join("a"), t.tmp.path().join("b"));
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat-a", a.to_str().unwrap()]);
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat-b", b.to_str().unwrap()]);
    work(&a, "sa", "one.txt", "fix retries");
    work(&b, "sb", "one.txt", "fix retries");
    let before = out(&t.dir, &["rev-parse", "HEAD"]);
    git(&t.dir, &["merge", "-q", "--squash", "feat-a"]);
    git(&t.dir, &["commit", "-q", "-m", "squash a\n\n* fix retries"]);
    merge::map_merged(&t.repo, &before, "HEAD", "main").unwrap();
    assert_eq!(seen(&t.dir, "lanterns"), set(&["sa"]), "sb's change is not in the squash");
}

#[test]
fn work_a_session_does_after_its_merged_commit_on_an_unmerged_branch_stays_hidden() {
    let t = setup();
    let tool = |dir: &Path, session: &str, output: &str| {
        let p = json!({"session_id": session, "cwd": dir.to_string_lossy(), "tool_name": "Bash",
                       "tool_input": {"command": "true"}, "tool_response": output});
        capture::record("claude", "PostToolUse", &p).unwrap();
    };
    // one turn: asked on main, answered on a branch that is never merged
    prompt(&t.dir, "s1", "s1 lanterns question");
    git(&t.dir, &["switch", "-q", "-c", "unmerged"]);
    tool(&t.dir, "s1", "orchids hidden answer");
    git(&t.dir, &["switch", "-q", "main"]);
    // a merged commit, then more of the same session on an unmerged branch
    let wt = t.tmp.path().join("wt");
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    work(&wt, "s2", "a.txt", "alpha");
    git(&wt, &["switch", "-q", "-c", "later"]);
    prompt(&wt, "s2", "s2 orchids plan after the merge");
    git(&t.dir, &["merge", "-q", "--no-ff", "-m", "merge feat", "feat"]);
    assert_eq!(seen(&t.dir, "lanterns"), set(&["s1", "s2"]));
    assert!(seen(&t.dir, "orchids").is_empty(), "{:?}", seen(&t.dir, "orchids"));
    let db = index::open(&t.repo).unwrap();
    let turns = super::turns::search_turns(&db, "lanterns", 5, None).unwrap();
    assert!(!serde_json::Value::from(turns).to_string().contains("orchids"), "a turn shows no hidden neighbour");
    for s in ["s1", "s2"] {
        let shown = commands::show(&t.repo, s, (1, None), Some(&commands::seen(&db, s).unwrap()), false, &[]);
        assert!(!serde_json::Value::from(shown).to_string().contains("orchids"), "show {s}");
        assert!(!commands::digest(&db, s, false).unwrap().to_string().contains("orchids"), "digest {s}");
    }
    assert!(seen(&t.dir, "orchids scope:all").len() == 2);
}

#[test]
fn a_commit_event_whose_index_write_fails_is_caught_up() {
    let t = setup();
    index::connect(&t.repo)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_commit BEFORE INSERT ON events WHEN new.type = 'commit' BEGIN SELECT RAISE(FAIL, 'refused'); END;",
        )
        .unwrap();
    prompt(&t.dir, "c1", "c1 asks");
    std::fs::write(t.dir.join("c.txt"), "c\n").unwrap();
    let p = json!({"session_id": "c1", "cwd": t.dir.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": t.dir.join("c.txt").to_string_lossy(), "content": "c\n"}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    git(&t.dir, &["add", "c.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "kingfisher subject"]);
    assert!(link::link_commit(&t.repo).is_err(), "the failure is reported, the event kept and marked");
    index::connect(&t.repo).unwrap().execute_batch("DROP TRIGGER no_commit;").unwrap();
    prompt(&t.dir, "c1", "c1 after the refusal");
    let db = index::open(&t.repo).unwrap();
    let n: i64 = db.query_row("SELECT COUNT(*) FROM events WHERE session = 'c1'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 4, "prompt, edit, commit, prompt");
    assert_eq!(search::search(&db, "kingfisher", 5, None).unwrap().len(), 1);
}

#[test]
fn a_session_working_in_two_worktrees_shows_only_the_merged_worktrees_events() {
    let t = setup();
    let (a, b) = (t.tmp.path().join("a"), t.tmp.path().join("b"));
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat-a", a.to_str().unwrap()]);
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat-b", b.to_str().unwrap()]);
    prompt(&a, "s", "s lanterns in a");
    prompt(&b, "s", "s orchids in b, never merged");
    std::fs::write(a.join("a.txt"), "a line\n").unwrap();
    let p = json!({"session_id": "s", "cwd": a.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": a.join("a.txt").to_string_lossy(), "content": "a line\n"}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    git(&a, &["add", "a.txt"]);
    git(&a, &["commit", "-q", "-m", "a"]);
    link::link_commit(&Repo::find(&a).unwrap()).unwrap();
    git(&t.dir, &["merge", "-q", "--no-ff", "-m", "merge a", "feat-a"]);
    assert_eq!(seen(&t.dir, "lanterns"), set(&["s"]));
    assert!(seen(&t.dir, "orchids").is_empty(), "b's event between a's is not a's");
}

#[test]
fn a_detached_sibling_is_not_the_main_line_when_the_project_has_no_main() {
    let t = setup();
    git(&t.dir, &["branch", "-m", "trunk"]);
    let d = t.tmp.path().join("d");
    git(&t.dir, &["worktree", "add", "-q", "--detach", d.to_str().unwrap()]);
    prompt(&d, "sd", "sd lanterns detached idea");
    prompt(&t.dir, "st", "st lanterns on trunk");
    assert_eq!(seen(&t.dir, "lanterns"), set(&["st"]), "trunk never sees a detached sibling's work");
    assert!(seen(&d, "lanterns").contains("sd"));
}

#[test]
fn main_work_after_a_fork_stays_out_even_before_main_commits_again() {
    let t = setup();
    prompt(&t.dir, "m1", "m1 lanterns before the fork");
    let a = t.tmp.path().join("a");
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat-a", a.to_str().unwrap()]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    prompt(&t.dir, "m2", "m2 lanterns after the fork, same main commit");
    assert_eq!(seen(&a, "lanterns"), set(&["m1"]), "the fork inherits main up to its start only");
    assert!(seen(&t.dir, "lanterns").contains("m2"));
}
