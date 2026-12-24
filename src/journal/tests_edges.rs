/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Edge cases found in review: ref names, paths from a subdirectory, odd imports, old edits,
//! query parsing, the gc claim, and an inherited git location.

use super::git::{Repo, NOTES_REF};
use super::tests::{git, out, setup};
use super::{capture, index, install, link, maintain, search};
use serde_json::json;

#[test]
fn session_ids_that_clean_up_alike_get_their_own_refs() {
    let (long, longer) = ("s".repeat(100), format!("{}t", "s".repeat(100)));
    let refs = ["a/b", "a-b", "a?b", "release.", "x.lock", long.as_str(), longer.as_str()].map(Repo::ref_for);
    let mut uniq = refs.to_vec();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), refs.len(), "{refs:?}");
    assert_eq!(Repo::ref_for("0b9c2f1e-uuid-like"), "refs/kyb/journal/0b9c2f1e-uuid-like", "a clean id is kept as it is");
    for r in refs {
        assert!(!r.ends_with('.') && !r.ends_with(".lock"), "{r}");
    }
    let t = setup();
    for s in ["release.", "a/b"] {
        capture::import(&t.repo, &json!({"session": s, "type": "reply", "data": {"reply": "x"}})).unwrap();
    }
}

#[test]
fn a_relative_path_from_a_subdirectory_is_taken_from_the_repository_root() {
    let t = setup();
    let sub = t.dir.join("src");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("lib.rs"), "fn a() {}\n").unwrap();
    git(&t.dir, &["add", "src/lib.rs"]);
    git(&t.dir, &["commit", "-q", "-m", "lib"]);
    std::fs::write(sub.join("lib.rs"), "fn a() { 1; }\n").unwrap();
    let p = json!({"session_id": "c-sub", "cwd": sub.to_string_lossy(), "tool_name": "apply_patch",
                   "tool_input": {"input": "*** Begin Patch\n*** Update File: lib.rs\n*** End Patch"}});
    capture::record("codex", "PostToolUse", &p).unwrap();
    git(&t.dir, &["commit", "-q", "-am", "edit lib"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some(), "the edit made from src/ claims the commit of src/lib.rs");
}

#[test]
fn a_codex_patch_sent_as_command_names_its_file_claims_the_commit_and_answers_why() {
    // the shape codex-cli 0.179 sends: the patch in tool_input.command, the result as text
    let t = setup();
    let text = "def greet(name):\n    return 'hi ' + name\n\n\ndef whisper(name):\n    return greet(name).lower()\n";
    std::fs::write(t.dir.join("app.py"), text).unwrap();
    let patch = "*** Begin Patch\n*** Update File: app.py\n@@\n     return 'hi ' + name\n+\n+\n+def whisper(name):\n+    return greet(name).lower()\n*** End Patch\n";
    let p = json!({"session_id": "cx-1", "cwd": t.dir.to_string_lossy(), "hook_event_name": "PostToolUse",
                   "tool_name": "apply_patch", "tool_input": {"command": patch},
                   "tool_response": "Exit code: 0\nOutput:\nSuccess. Updated the following files:\nM app.py\n"});
    capture::record("codex", "PostToolUse", &p).unwrap();
    let shell = json!({"session_id": "cx-1", "cwd": t.dir.to_string_lossy(), "tool_name": "Bash",
                       "tool_input": {"command": "git diff -- app.py"}, "tool_response": "ok"});
    capture::record("codex", "PostToolUse", &shell).unwrap();
    let ev = t.events("cx-1");
    assert_eq!(ev[0]["type"], "edit");
    assert_eq!(ev[0]["data"]["files"], json!(["app.py"]));
    assert_eq!(ev[1]["data"]["files"], json!([]), "a shell command is no patch");
    git(&t.dir, &["commit", "-q", "-am", "add whisper"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some(), "the patch claims its commit");
    let w = super::commands::why(&t.repo, "app.py", 6);
    assert_eq!(w["session"], "cx-1", "{w}");
}

#[test]
fn an_import_with_non_object_data_is_an_error_not_a_panic() {
    let t = setup();
    for data in [json!("text"), json!(3), json!([1])] {
        assert!(capture::import(&t.repo, &json!({"session": "i", "type": "tool", "data": data})).is_err());
    }
}

#[test]
fn an_old_edit_does_not_claim_a_later_commit() {
    let t = setup();
    let old = chrono::Utc::now().timestamp() - 10 * 86400;
    capture::import(&t.repo, &json!({"session": "o", "type": "edit", "at": old, "data": {"files": ["app.py"]}})).unwrap();
    capture::import(&t.repo, &json!({"session": "o", "type": "prompt", "data": {"prompt": "unrelated"}})).unwrap();
    std::fs::write(t.dir.join("app.py"), "def a():\n    return 5\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "by hand"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none());
}

#[test]
fn qualifiers_are_literal_and_odd_values_do_not_panic() {
    let t = setup();
    for f in ["my_file.rs", "myXfile.rs"] {
        capture::import(&t.repo, &json!({"session": f, "type": "edit", "data": {"files": [f], "tool": "Edit"}})).unwrap();
    }
    let db = index::connect(&t.repo).unwrap();
    let hits = search::search(&db, "file:my_file.rs", 10, None).unwrap();
    assert_eq!(hits.iter().map(|h| h.session.as_str()).collect::<Vec<_>>(), ["my_file.rs"]);
    assert!(search::search(&db, "file:%", 10, None).unwrap().is_empty());
    for q in ["after:é", "after:99999999999999999w", "after:", "after:d"] {
        let _ = search::search(&db, q, 5, None).unwrap();
    }
}

#[test]
fn gc_is_claimed_once_and_not_on_the_first_reply() {
    let t = setup();
    let db = index::connect(&t.repo).unwrap();
    let now = chrono::Utc::now().timestamp();
    assert!(!maintain::claim(&db, now).unwrap(), "the first call starts the clock");
    assert!(!maintain::claim(&db, now + 3600).unwrap());
    let later = now + 8 * 86400;
    assert!(maintain::claim(&db, later).unwrap());
    assert!(!maintain::claim(&db, later).unwrap(), "a second hook at the same moment does not start another");
    // a run that never stamped success is tried again a day later, not a week
    assert!(maintain::claim(&db, later + 86400).unwrap());
    maintain::gc(&t.repo).unwrap();
    assert!(!maintain::claim(&db, chrono::Utc::now().timestamp() + 2 * 86400).unwrap());
}

#[test]
fn a_test_never_starts_its_own_binary_in_the_background() {
    // "journal embed-pending" names tests to a test binary, not a command
    assert!(install::own_exe().is_err());
}

#[test]
fn an_inherited_git_location_never_receives_journal_refs() {
    let t = setup();
    // what a hook process may inherit; set only in a child process, never in this one, where
    // other tests run git in parallel
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "journal::tests_edges::import_under_an_inherited_git_location", "--test-threads=1"])
        .env("GIT_COMMON_DIR", t.dir.join(".git"))
        .env("KYB_TEST_PROJECT", &t.dir)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(out(&t.dir, &["for-each-ref", "refs/kyb"]), "");
    assert!(!t.repo.tip(&Repo::ref_for("env")).is_empty());
}

#[test]
#[ignore = "run by an_inherited_git_location_never_receives_journal_refs in a child process"]
fn import_under_an_inherited_git_location() {
    let dir = std::env::var("KYB_TEST_PROJECT").expect("started by the parent test");
    let repo = Repo::find(std::path::Path::new(&dir)).unwrap();
    capture::import(&repo, &json!({"session": "env", "type": "reply", "data": {"reply": "x"}})).unwrap();
}

#[test]
fn install_lets_links_follow_rebase_and_amend() {
    let t = setup();
    super::install::install(&t.repo, "/usr/bin/true", &[]).unwrap();
    assert_eq!(out(&t.dir, &["config", "--get-all", "notes.rewriteRef"]), NOTES_REF);
    super::install::install(&t.repo, "/usr/bin/true", &[]).unwrap();
    assert_eq!(out(&t.dir, &["config", "--get-all", "notes.rewriteRef"]), NOTES_REF, "added once");
}

#[test]
fn a_new_worktree_gets_the_agent_hooks_and_writes_the_shared_journal() {
    let t = setup();
    super::install::install(&t.repo, "/opt/kyb/kyb-server", &["claude".to_string()]).unwrap();
    let wt = t.tmp.path().join("wt");
    git(&t.dir, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    // what the post-checkout hook runs in the new worktree
    let wrepo = Repo::find(&wt).unwrap();
    super::install::worktree(&wrepo, "/opt/kyb/kyb-server").unwrap();
    let cfg = std::fs::read_to_string(wt.join(".claude/settings.local.json")).unwrap();
    assert!(cfg.contains("journal hook claude PostToolUse"), "{cfg}");
    assert_eq!(out(&wt, &["status", "--porcelain"]), "", "excluded in every worktree");
    let p = json!({"session_id": "w-1", "cwd": wt.to_string_lossy(), "prompt": "worktree request about caching"});
    capture::record("claude", "UserPromptSubmit", &p).unwrap();
    let db = index::connect(&t.repo).unwrap();
    assert_eq!(search::search(&db, "caching", 5, None).unwrap()[0].session, "w-1", "the main checkout sees it");
}

#[test]
fn why_finds_the_session_of_a_squashed_line_by_its_text() {
    let t = setup();
    git(&t.dir, &["checkout", "-q", "-b", "feat"]);
    let line = "    return compute_backoff(attempt, jitter=True)";
    std::fs::write(t.dir.join("app.py"), format!("def a():\n{line}\n")).unwrap();
    let file = t.dir.join("app.py").to_string_lossy().to_string();
    let p = json!({"session_id": "sq-1", "cwd": t.dir.to_string_lossy(), "tool_name": "Edit",
                   "tool_input": {"file_path": file, "old_string": "    return 1", "new_string": line}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    git(&t.dir, &["commit", "-q", "-am", "backoff"]);
    link::link_commit(&t.repo).unwrap();
    // the server squashes: a new commit on main, never seen by post-commit
    git(&t.dir, &["checkout", "-q", "main"]);
    git(&t.dir, &["merge", "-q", "--squash", "feat"]);
    git(&t.dir, &["commit", "-q", "-m", "backoff (#12)"]);
    let w = super::commands::why(&t.repo, "app.py", 2);
    assert_eq!(w["session"], "sq-1", "{w}");
    assert_eq!(w["matched_by"], "line text");
    assert_eq!(w["edits"][0]["tool"], "Edit");
    // a short common line names nobody
    assert_eq!(super::commands::why(&t.repo, "app.py", 1)["session"], serde_json::Value::Null);
}

#[test]
fn a_command_array_is_redacted_as_one_line() {
    let t = setup();
    let p = json!({"session_id": "arr", "cwd": t.dir.to_string_lossy(), "tool_name": "Bash",
                   "tool_input": {"command": ["curl", "--password", "hunter2-array", "https://x"]}});
    capture::record("codex", "PostToolUse", &p).unwrap();
    let ev = t.repo.events(&Repo::ref_for("arr")).pop().unwrap().1;
    assert!(!ev.to_string().contains("hunter2-array"), "{ev}");
}

#[test]
fn a_credential_under_a_key_in_another_language_is_masked() {
    let t = setup();
    // the key names are test data: the same credential key in Russian, German and Spanish
    let p = json!({"session_id": "loc", "cwd": t.dir.to_string_lossy(), "tool_name": "Write",
                   "tool_input": {"file_path": "conf.json",
                                  "content": "{\"пароль\": \"orbit-one\", \"Passwort\": \"orbit-two\"}\nСекрет: orbit-three\ncontraseña=orbit-four\nучётный_пароль: orbit-five\n"},
                   "tool_response": "ok"});
    capture::record("claude", "PostToolUse", &p).unwrap();
    let ev = t.repo.events(&Repo::ref_for("loc")).pop().unwrap().1.to_string();
    assert!(!ev.contains("orbit-"), "{ev}");
    assert!(ev.contains("пароль"), "the key itself stays: {ev}");
}

#[test]
fn a_structured_credential_key_in_another_language_is_masked() {
    let t = setup();
    // test data: a compound credential key in Russian, under the tool input
    let p = json!({"session_id": "loc2", "cwd": t.dir.to_string_lossy(), "tool_name": "Bash",
                   "tool_input": {"command": "true", "учётный_пароль": "orbit-seven"},
                   "tool_response": "ok"});
    capture::record("claude", "PostToolUse", &p).unwrap();
    let ev = t.repo.events(&Repo::ref_for("loc2")).pop().unwrap().1.to_string();
    assert!(!ev.contains("orbit-seven"), "{ev}");
    // and the CJK labels, in text: test data for Chinese and Korean
    let p = json!({"session_id": "loc3", "cwd": t.dir.to_string_lossy(), "tool_name": "Bash",
                   "tool_input": {"command": "echo hi"}, "tool_response": "密码: orbit-eight\n비밀번호=orbit-nine\n密碼: orbit-ten\n密码确认: orbit-eleven\nпароль_базы: orbit-twelve"});
    capture::record("claude", "PostToolUse", &p).unwrap();
    let ev = t.repo.events(&Repo::ref_for("loc3")).pop().unwrap().1.to_string();
    assert!(!ev.contains("orbit-"), "{ev}");
}

#[test]
fn why_by_text_ignores_a_line_that_was_only_replaced_or_read() {
    let t = setup();
    let line = "    return compute_backoff(attempt, jitter=True)";
    let file = t.dir.join("app.py").to_string_lossy().to_string();
    std::fs::write(t.dir.join("app.py"), format!("def a():\n{line}\n")).unwrap();
    git(&t.dir, &["commit", "-q", "-am", "by hand"]);
    // a later session renames the function: the line rides along as context in both strings
    let p = json!({"session_id": "later", "cwd": t.dir.to_string_lossy(), "tool_name": "Edit",
                   "tool_input": {"file_path": file, "old_string": format!("def a():\n{line}"), "new_string": format!("def b():\n{line}")}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    assert_eq!(super::commands::why(&t.repo, "app.py", 2)["session"], serde_json::Value::Null);
}

#[test]
fn the_index_catches_up_with_events_it_missed() {
    let t = setup();
    capture::import(&t.repo, &json!({"session": "m", "type": "reply", "data": {"reply": "first answer about lanterns"}})).unwrap();
    // an event appended to git whose index write never happened
    let mut ev = json!({"v": 1, "type": "reply", "session": "m", "seq": 0, "agent": "x", "at": 1, "data": {"reply": "missed answer about lanterns"}});
    t.repo.append("m", &mut ev).unwrap();
    let db = index::open(&t.repo).unwrap();
    assert_eq!(search::search(&db, "missed lanterns", 5, None).unwrap()[0].seq, 2);
}

#[test]
fn one_long_event_does_not_hide_the_others() {
    let t = setup();
    let long = "kestrel migration note\n".repeat(2000);
    capture::import(&t.repo, &json!({"session": "long", "type": "reply", "data": {"reply": long}})).unwrap();
    for i in 0..3 {
        capture::import(&t.repo, &json!({"session": format!("s{i}"), "type": "reply", "data": {"reply": "kestrel once"}})).unwrap();
    }
    let db = index::connect(&t.repo).unwrap();
    assert_eq!(search::search(&db, "kestrel", 4, None).unwrap().len(), 4);
    assert_ne!(Repo::ref_for("refs/kyb/journal/foo"), Repo::ref_for("foo"));
}

#[test]
fn a_gap_under_an_indexed_tip_is_filled_after_a_failed_index_write() {
    let t = setup();
    let mut ev =
        json!({"v": 1, "type": "reply", "session": "g", "seq": 0, "agent": "x", "at": 1, "data": {"reply": "gap answer about herons"}});
    t.repo.append("g", &mut ev).unwrap(); // its index write "failed"
    index::mark_behind(&t.repo).unwrap();
    capture::import(&t.repo, &json!({"session": "g", "type": "reply", "data": {"reply": "tip answer"}})).unwrap();
    let db = index::open(&t.repo).unwrap();
    assert_eq!(search::search(&db, "herons", 5, None).unwrap().len(), 1);
}

#[test]
fn reinstalling_from_another_path_replaces_only_the_journal_command() {
    let t = setup();
    let rel = t.dir.join(".claude/settings.local.json");
    std::fs::create_dir_all(rel.parent().unwrap()).unwrap();
    let mine = json!({"hooks": {"Stop": [{"hooks": [
        {"type": "command", "command": "'/old/bin/kyb-server' journal hook claude Stop"},
        {"type": "command", "command": "notify-me journal hook claude Stop"}]}]}});
    std::fs::write(&rel, mine.to_string()).unwrap();
    super::install::install(&t.repo, "/new/bin/kyb-server", &["claude".to_string()]).unwrap();
    let cfg = std::fs::read_to_string(&rel).unwrap();
    assert!(!cfg.contains("/old/bin/kyb-server") && cfg.contains("notify-me journal hook claude Stop"), "{cfg}");
    assert!(cfg.contains("'/new/bin/kyb-server' journal hook claude Stop"));
}

#[test]
fn a_duplicated_or_reindented_line_counts_as_written() {
    let t = setup();
    let line = "    value = compute_backoff(attempt)";
    let file = t.dir.join("app.py").to_string_lossy().to_string();
    let p = json!({"session_id": "dup", "cwd": t.dir.to_string_lossy(), "tool_name": "Edit",
                   "tool_input": {"file_path": file, "old_string": line, "new_string": format!("{line}\n{line}")}});
    capture::record("claude", "PostToolUse", &p).unwrap();
    std::fs::write(t.dir.join("app.py"), format!("def a():\n{line}\n{line}\n")).unwrap();
    git(&t.dir, &["commit", "-q", "-am", "dup by hand"]);
    assert_eq!(super::commands::why(&t.repo, "app.py", 3)["session"], "dup");
}

#[test]
fn writers_starting_together_lose_no_event_and_share_no_number() {
    let t = setup();
    let writers: Vec<_> = (0..8)
        .map(|w| {
            let repo = Repo::find(&t.dir).unwrap();
            std::thread::spawn(move || {
                let lines = (0..30).map(move |i| Ok(json!({"session": "same", "type": "reply", "data": {"reply": format!("w{w} n{i}")}})));
                capture::import_all(&repo, lines).unwrap()
            })
        })
        .collect();
    assert_eq!(writers.into_iter().map(|h| h.join().unwrap()).sum::<usize>(), 240);
    let seqs: std::collections::BTreeSet<i64> = t.events("same").iter().map(|e| e["seq"].as_i64().unwrap()).collect();
    assert_eq!(seqs.len(), 240, "every event in git, each with its own number");
    let db = index::open(&t.repo).unwrap();
    let indexed: i64 = db.query_row("SELECT COUNT(*) FROM events WHERE session = 'same'", [], |r| r.get(0)).unwrap();
    assert_eq!(indexed, 240, "and in the index, caught up where a write failed");
}

#[test]
fn an_empty_session_id_still_names_a_ref() {
    let r = Repo::ref_for("");
    assert!(r.len() > "refs/kyb/journal/".len(), "{r}");
}
