/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The second agent's reproductions: branches inside one worktree, a single squash candidate,
//! amend, a killed writer, rebuild during search, and the search budget.

use super::git::Repo;
use super::tests::{git, out, setup, T};
use super::{capture, commands, index, link, merge, search, turns};
use serde_json::{json, Value};
use std::collections::BTreeSet;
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

fn seen(dir: &Path, q: &str) -> BTreeSet<String> {
    let db = index::open(&Repo::find(dir).unwrap()).unwrap();
    search::search(&db, q, 20, None).unwrap().into_iter().map(|h| h.session).collect()
}

#[test]
fn a_commit_on_main_takes_nothing_from_another_branch_of_the_same_worktree() {
    let t = setup();
    prompt(&t.dir, "s", "s lanterns on main");
    git(&t.dir, &["switch", "-q", "-c", "side"]);
    prompt(&t.dir, "s", "s orchids on side");
    write(&t.dir, "s", "side.txt", "side work\n");
    git(&t.dir, &["switch", "-q", "main"]);
    write(&t.dir, "s", "app.py", "def a():\n    return 2\n");
    git(&t.dir, &["commit", "-q", "-am", "two"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    assert!(seen(&t.dir, "lanterns").contains("s"));
    assert!(seen(&t.dir, "orchids").is_empty(), "the side prompt stays out of main");
    let w = commands::why(&t.repo, "app.py", 2);
    assert!(!w.to_string().contains("orchids"), "{w}");
}

#[test]
fn an_edit_on_another_branch_claims_no_commit_and_why_ignores_it() {
    let t = setup();
    git(&t.dir, &["switch", "-q", "-c", "side"]);
    prompt(&t.dir, "hid", "hid orchids private plan");
    write(&t.dir, "hid", "app.py", "def a():\n    return 1\n# a long enough shared line\n");
    git(&t.dir, &["switch", "-q", "-f", "main"]);
    // main writes the same line by hand
    std::fs::write(t.dir.join("app.py"), "def a():\n    return 1\n# a long enough shared line\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "by hand"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none(), "an edit on side claims nothing on main");
    assert_eq!(commands::why(&t.repo, "app.py", 3)["session"], Value::Null);
}

#[test]
fn one_session_committing_in_two_worktrees_links_both() {
    let t = setup();
    let (a, b) = (t.tmp.path().join("a"), t.tmp.path().join("b"));
    git(&t.dir, &["worktree", "add", "-q", "-b", "fa", a.to_str().unwrap()]);
    git(&t.dir, &["worktree", "add", "-q", "-b", "fb", b.to_str().unwrap()]);
    prompt(&a, "s", "s both");
    write(&a, "s", "a.txt", "a\n");
    write(&b, "s", "b.txt", "b\n");
    git(&a, &["add", "a.txt"]);
    git(&a, &["commit", "-q", "-m", "a"]);
    assert!(link::link_commit(&Repo::find(&a).unwrap()).unwrap().is_some());
    git(&b, &["add", "b.txt"]);
    git(&b, &["commit", "-q", "-m", "b"]);
    assert!(link::link_commit(&Repo::find(&b).unwrap()).unwrap().is_some(), "b's edit is b's, before a's commit or not");
}

#[test]
fn a_single_local_candidate_is_tied_only_when_the_squash_carries_it() {
    let t = setup();
    let wt = t.tmp.path().join("wt");
    git(&t.dir, &["worktree", "add", "-q", "-b", "local", wt.to_str().unwrap()]);
    prompt(&wt, "loc", "loc orchids unmerged");
    write(&wt, "loc", "app.py", "def a():\n    return 'local'\n");
    git(&wt, &["commit", "-q", "-am", "fix value"]);
    link::link_commit(&Repo::find(&wt).unwrap()).unwrap();
    // the server squashed someone else's change with the same subject and file
    let before = out(&t.dir, &["rev-parse", "HEAD"]);
    std::fs::write(t.dir.join("app.py"), "def a():\n    return 'remote'\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "squash\n\n* fix value"]);
    merge::map_merged(&t.repo, &before, "HEAD", "main").unwrap();
    assert!(seen(&t.dir, "orchids").is_empty());
}

#[test]
fn an_amended_commit_keeps_its_session_where_it_lands() {
    let t = setup();
    git(&t.dir, &["config", "notes.rewriteRef", super::git::NOTES_REF]);
    let wt = t.tmp.path().join("wt");
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    prompt(&wt, "am", "am lanterns amended");
    write(&wt, "am", "app.py", "def a():\n    return 3\n");
    git(&wt, &["commit", "-q", "-am", "first subject"]);
    link::link_commit(&Repo::find(&wt).unwrap()).unwrap();
    git(&wt, &["commit", "-q", "--amend", "-m", "corrected subject"]);
    // what post-rewrite runs after an amend
    link::link_commit(&Repo::find(&wt).unwrap()).unwrap();
    git(&t.dir, &["merge", "-q", "--ff-only", "feat"]);
    assert!(seen(&t.dir, "lanterns").contains("am"));
}

#[test]
fn an_amend_found_later_by_merged_is_restored_too() {
    let t = setup();
    git(&t.dir, &["config", "notes.rewriteRef", super::git::NOTES_REF]);
    prompt(&t.dir, "am", "am lanterns");
    write(&t.dir, "am", "app.py", "def a():\n    return 4\n");
    git(&t.dir, &["commit", "-q", "-am", "first"]);
    link::link_commit(&t.repo).unwrap();
    let base = out(&t.dir, &["rev-parse", "HEAD^"]);
    git(&t.dir, &["commit", "-q", "--amend", "-m", "corrected"]);
    merge::map_merged(&t.repo, &base, "HEAD", "main").unwrap();
    let head = out(&t.dir, &["rev-parse", "HEAD"]);
    let db = index::open(&t.repo).unwrap();
    let n: i64 = db.query_row("SELECT COUNT(*) FROM events WHERE type = 'commit' AND head = ?1", [&head], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

#[test]
fn an_event_whose_writer_died_before_indexing_is_found_without_a_mark() {
    let t = setup();
    capture::import(&t.repo, &json!({"session": "k", "type": "reply", "data": {"reply": "first"}})).unwrap();
    let mut ev = json!({"v": 1, "type": "reply", "session": "k", "seq": 0, "agent": "x", "at": 1, "data": {"reply": "killed heron"}});
    t.repo.append("k", &mut ev).unwrap(); // the writer died here
    capture::import(&t.repo, &json!({"session": "k", "type": "reply", "data": {"reply": "third"}})).unwrap();
    let db = index::open(&t.repo).unwrap();
    assert_eq!(search::search(&db, "heron", 5, None).unwrap().len(), 1);
}

/// A turn of work: the request, tool calls with long output, what the agent said meanwhile and
/// at the end.
fn work(t: &T) {
    let event = |kind: &str, data: Value| capture::import(&t.repo, &json!({"session": "w", "type": kind, "data": data})).unwrap();
    event("prompt", json!({"prompt": "the quokka pump leaks"}));
    for i in 0..6 {
        event("tool", json!({"tool": "shell", "input": format!("cat log-{i}"), "output": format!("start {} end of log {i}", "noise ".repeat(800))}));
    }
    event("edit", json!({"tool": "patch", "input": "quokka valve turned round", "files": ["pump.rs"]}));
    event("reply", json!({"reply": "Looked through the logs first."}));
    event("tool", json!({"tool": "shell", "input": "make test", "output": "passed"}));
    event("reply", json!({"reply": "It holds now: one part was the wrong way round."}));
}

#[test]
fn a_turn_tells_what_was_said_and_not_every_tool_call() {
    let t = setup();
    work(&t);
    let db = index::open(&t.repo).unwrap();
    let found = turns::search_turns(&db, "quokka valve", 5, None).unwrap();
    let kinds: Vec<(i64, &str)> = found[0]["events"].as_array().unwrap().iter().map(|e| (e["seq"].as_i64().unwrap(), e["type"].as_str().unwrap())).collect();
    assert_eq!(kinds, [(8, "edit"), (9, "reply"), (11, "reply")], "the match, and the replies of its turn");
    assert_eq!((&found[0]["events_left_out"], &found[0]["turn_events"]), (&json!(7), &json!([1, 11])));
    for empty in ["commits", "files_left_out"] {
        assert_eq!(found[0].get(empty), None, "nothing is said of what is not there");
    }
}

#[test]
fn a_range_is_told_as_a_whole_and_one_event_in_full() {
    let t = setup();
    work(&t);
    let show = |start, end, full| commands::show(&t.repo, "w", (start, end), None, full, &[]);
    let size = |events: &[Value]| Value::from(events.to_vec()).to_string().chars().count();
    let range = show(1, None, false);
    assert_eq!(range.iter().map(|e| e["seq"].as_i64().unwrap()).collect::<Vec<_>>(), (1..=11).collect::<Vec<_>>(), "all of it, the last word too");
    assert!(size(&range) < 8000 && range[1]["clipped"] == true, "{}", size(&range));
    assert_eq!(range[10]["data"]["reply"], "It holds now: one part was the wrong way round.");
    assert!(range[1]["data"]["output"].as_str().unwrap().ends_with("end of log 0"));
    // alone, or when asked for so, an event is whole
    let whole = format!("start {} end of log 0", "noise ".repeat(800));
    assert_eq!(show(2, Some(2), false)[0]["data"]["output"], whole);
    let full = show(1, None, true);
    assert_eq!((&full[1]["data"]["output"], full.len()), (&json!(whole), 11));
}

#[test]
fn the_search_answer_stays_within_its_budget() {
    let t = setup();
    for i in 0..8 {
        let s = format!("b{i}");
        capture::import(&t.repo, &json!({"session": s, "type": "prompt", "data": {"prompt": format!("bigquery run {i}")}})).unwrap();
        for _ in 0..4 {
            let reply = format!("bigquery {}", "x".repeat(4000));
            capture::import(&t.repo, &json!({"session": s, "type": "reply", "data": {"reply": reply}})).unwrap();
        }
    }
    let db = index::open(&t.repo).unwrap();
    let got = turns::search_turns(&db, "bigquery", 8, None).unwrap();
    let size = Value::from(got.clone()).to_string().chars().count();
    assert!(size <= turns::search_chars(), "{size}");
    assert!(!got.is_empty());
}
