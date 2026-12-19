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
use super::{capture, index, link, maintain, search};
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
