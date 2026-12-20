/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Links across a branch switch, an amend whose note git joined with a fresh one, and a
//! restored commit event that lands after newer edits.

use super::git::{Repo, NOTES_REF};
use super::tests::{git, out, setup};
use super::{capture, commands, index, link, merge};
use serde_json::{json, Value};
use std::path::Path;

fn prompt(dir: &Path, session: &str, text: &str) {
    capture::record("claude", "UserPromptSubmit", &json!({"session_id": session, "cwd": dir.to_string_lossy(), "prompt": text})).unwrap();
}

fn write(dir: &Path, session: &str, file: &str, content: &str) {
    std::fs::write(dir.join(file), content).unwrap();
    let p = json!({"session_id": session, "cwd": dir.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": dir.join(file).to_string_lossy(), "content": content}});
    capture::record("claude", "PostToolUse", &p).unwrap();
}

fn commit_events(repo: &Repo, head: &str) -> Vec<String> {
    let db = index::open(repo).unwrap();
    let mut st = db.prepare("SELECT session FROM events WHERE type = 'commit' AND head = ?1 ORDER BY session").unwrap();
    st.query_map([head], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
}

#[test]
fn an_edit_taken_along_by_switch_c_links_the_commit_on_the_new_branch() {
    let t = setup();
    prompt(&t.dir, "s", "s make it return five");
    write(&t.dir, "s", "app.py", "def a():\n    return 5  # five for the new branch\n");
    git(&t.dir, &["switch", "-q", "-c", "feat"]);
    git(&t.dir, &["commit", "-q", "-am", "five"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    let w = commands::why(&t.repo, "app.py", 2);
    assert_eq!(w["session"], "s", "{w}");
    assert!(w.to_string().contains("return five"), "{w}");
}

#[test]
fn an_amend_whose_note_git_joined_keeps_both_sessions() {
    let t = setup();
    prompt(&t.dir, "a", "a first change");
    write(&t.dir, "a", "app.py", "def a():\n    return 6\n");
    git(&t.dir, &["commit", "-q", "-am", "six"]);
    link::link_commit(&t.repo).unwrap();
    let old = out(&t.dir, &["notes", "--ref", NOTES_REF, "show", "HEAD"]);
    prompt(&t.dir, "b", "b second change");
    write(&t.dir, "b", "app.py", "def a():\n    return 7\n");
    git(&t.dir, &["commit", "-q", "-a", "--amend", "-m", "seven"]);
    // post-commit links the new edits, then git appends the old commit's note to it
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    git(&t.dir, &["notes", "--ref", NOTES_REF, "append", "-m", &old, "HEAD"]);
    // post-rewrite
    link::link_commit(&t.repo).unwrap();
    let head = out(&t.dir, &["rev-parse", "HEAD"]);
    let note: Value = serde_json::from_str(&out(&t.dir, &["notes", "--ref", NOTES_REF, "show", "HEAD"])).expect("one object again");
    let sessions: Vec<&str> = note["sessions"].as_array().unwrap().iter().filter_map(|s| s["session"].as_str()).collect();
    assert_eq!(sessions.len(), 2, "{note}");
    assert_eq!(commit_events(&t.repo, &head), vec!["a".to_string(), "b".to_string()]);
}

#[test]
fn a_commit_event_restored_after_newer_edits_does_not_swallow_them() {
    let t = setup();
    git(&t.dir, &["config", "notes.rewriteRef", NOTES_REF]);
    prompt(&t.dir, "s", "s first");
    write(&t.dir, "s", "app.py", "def a():\n    return 8\n");
    git(&t.dir, &["commit", "-q", "-am", "eight"]);
    link::link_commit(&t.repo).unwrap();
    let base = out(&t.dir, &["rev-parse", "HEAD^"]);
    git(&t.dir, &["commit", "-q", "--amend", "-m", "eight, renamed"]);
    // newer work before the background mapping restores the amended commit's event
    prompt(&t.dir, "s", "s second");
    write(&t.dir, "s", "other.py", "x = 9\n");
    merge::map_merged(&t.repo, &base, "HEAD", "main").unwrap();
    git(&t.dir, &["add", "other.py"]);
    git(&t.dir, &["commit", "-q", "-m", "nine"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some(), "the newer edit still claims its commit");
}

#[test]
fn work_left_behind_by_switch_c_still_claims_its_own_commit() {
    let t = setup();
    prompt(&t.dir, "s", "s two files");
    write(&t.dir, "s", "alpha.txt", "alpha line stays on main\n");
    write(&t.dir, "s", "beta.txt", "beta line goes to feat\n");
    git(&t.dir, &["switch", "-q", "-c", "feat"]);
    git(&t.dir, &["add", "beta.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "beta"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    git(&t.dir, &["switch", "-q", "main"]);
    git(&t.dir, &["add", "alpha.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "alpha"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some(), "alpha's edit is still open");
}

#[test]
fn work_dropped_by_a_forced_switch_claims_nothing_redone_by_hand() {
    let t = setup();
    prompt(&t.dir, "s", "s agent version");
    write(&t.dir, "s", "app.py", "def a():\n    return 'agent version'\n");
    git(&t.dir, &["switch", "-q", "-f", "-c", "feat"]);
    std::fs::write(t.dir.join("app.py"), "def a():\n    return 'by hand'\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "by hand"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none());
}

#[test]
fn an_edit_whose_line_was_already_there_carries_nothing() {
    let t = setup();
    std::fs::write(t.dir.join("app.py"), "def a():\n    return 1\n\ndef b():\n    return 1\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "base"]);
    prompt(&t.dir, "s", "s dropped edit");
    write(&t.dir, "s", "app.py", "def a():\n    return 1\n");
    git(&t.dir, &["checkout", "-q", "--", "app.py"]);
    git(&t.dir, &["switch", "-q", "-c", "feat"]);
    std::fs::write(t.dir.join("app.py"), "def a():\n    return 1\n\ndef b():\n    return 2\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "unrelated"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none());
}

#[test]
fn a_short_carried_line_and_one_starting_with_signs_still_link() {
    let t = setup();
    prompt(&t.dir, "s", "s bump");
    write(&t.dir, "s", "app.c", "++counter;\nx=1\n");
    git(&t.dir, &["switch", "-q", "-c", "feat"]);
    git(&t.dir, &["add", "app.c"]);
    git(&t.dir, &["commit", "-q", "-m", "bump"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
}

fn edit(dir: &Path, session: &str, file: &str, old: &str, new: &str) {
    let text = std::fs::read_to_string(dir.join(file)).unwrap().replace(old, new);
    std::fs::write(dir.join(file), text).unwrap();
    let p = json!({"session_id": session, "cwd": dir.to_string_lossy(), "tool_name": "Edit",
                   "tool_input": {"file_path": dir.join(file).to_string_lossy(), "old_string": old, "new_string": new}});
    capture::record("claude", "PostToolUse", &p).unwrap();
}

#[test]
fn two_sessions_in_one_commit_are_both_linked() {
    let t = setup();
    prompt(&t.dir, "one", "one adds the first file");
    write(&t.dir, "one", "first.txt", "first session line\n");
    prompt(&t.dir, "two", "two adds the second file");
    write(&t.dir, "two", "second.txt", "second session line\n");
    git(&t.dir, &["add", "first.txt", "second.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "both"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    let head = out(&t.dir, &["rev-parse", "HEAD"]);
    assert_eq!(commit_events(&t.repo, &head), vec!["one".to_string(), "two".to_string()]);
    let note = out(&t.dir, &["notes", "--ref", NOTES_REF, "show", "HEAD"]);
    assert!(note.contains("one") && note.contains("two"), "{note}");
}

#[test]
fn the_rest_of_a_turn_staged_later_links_its_own_commit() {
    let t = setup();
    std::fs::write(t.dir.join("list.txt"), "alpha\nb\nc\nd\ne\nf\nomega\n").unwrap();
    git(&t.dir, &["add", "list.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "base list"]);
    prompt(&t.dir, "p", "p rename both ends of the list");
    edit(&t.dir, "p", "list.txt", "alpha\n", "alpha renamed first\n");
    edit(&t.dir, "p", "list.txt", "omega\n", "omega renamed last\n");
    // only the first hunk is staged and committed
    let full = std::fs::read_to_string(t.dir.join("list.txt")).unwrap();
    std::fs::write(t.dir.join("list.txt"), full.replace("omega renamed last\n", "omega\n")).unwrap();
    git(&t.dir, &["add", "list.txt"]);
    std::fs::write(t.dir.join("list.txt"), &full).unwrap();
    git(&t.dir, &["commit", "-q", "-m", "first end"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    git(&t.dir, &["commit", "-q", "-am", "last end"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some(), "the second hunk's commit is the turn's too");
    let head = out(&t.dir, &["rev-parse", "HEAD"]);
    assert_eq!(commit_events(&t.repo, &head), vec!["p".to_string()]);
}

#[test]
fn why_does_not_give_a_hand_made_file_to_the_commits_session() {
    let t = setup();
    prompt(&t.dir, "agent", "agent writes the first file");
    write(&t.dir, "agent", "made.txt", "made by the agent session\n");
    std::fs::write(t.dir.join("hand.txt"), "typed by a person by hand\n").unwrap();
    git(&t.dir, &["add", "made.txt", "hand.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "both files"]);
    link::link_commit(&t.repo).unwrap();
    assert_eq!(commands::why(&t.repo, "made.txt", 1)["session"], "agent");
    let w = commands::why(&t.repo, "hand.txt", 1);
    assert!(w["session"].is_null() && w["commit_session"] == "agent", "{w}");
}
