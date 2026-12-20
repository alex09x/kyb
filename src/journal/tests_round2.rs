/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The second agent's reproductions on cf6fbb7: a branch that puts an old line back, a
//! partial commit, a dropped multi-line edit matched by one brace, and English-only storage.

use super::git::Repo;
use super::tests::{git, out, setup};
use super::{capture, commands, index, link, search};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

fn prompt(dir: &Path, session: &str, text: &str) {
    capture::record("claude", "UserPromptSubmit", &json!({"session_id": session, "cwd": dir.to_string_lossy(), "prompt": text})).unwrap();
}

fn tool(dir: &Path, session: &str, name: &str, input: Value) {
    let p = json!({"session_id": session, "cwd": dir.to_string_lossy(), "tool_name": name, "tool_input": input});
    capture::record("claude", "PostToolUse", &p).unwrap();
}

fn write(dir: &Path, session: &str, file: &str, content: &str) {
    std::fs::write(dir.join(file), content).unwrap();
    tool(dir, session, "Write", json!({"file_path": dir.join(file).to_string_lossy(), "content": content}));
}

fn seen(dir: &Path, q: &str) -> BTreeSet<String> {
    let db = index::open(&Repo::find(dir).unwrap()).unwrap();
    search::search(&db, q, 20, None).unwrap().into_iter().map(|h| h.session).collect()
}

#[test]
fn a_branch_that_puts_an_old_line_back_does_not_explain_it_on_main() {
    let t = setup();
    std::fs::write(t.dir.join("one.txt"), "default original line\n").unwrap();
    git(&t.dir, &["add", "one.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "a"]);
    git(&t.dir, &["switch", "-q", "-c", "side"]);
    std::fs::write(t.dir.join("one.txt"), "side variant\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "b"]);
    prompt(&t.dir, "hid", "hiddenjuniperplan restore it");
    write(&t.dir, "hid", "one.txt", "default original line\n");
    git(&t.dir, &["commit", "-q", "-am", "c"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    git(&t.dir, &["switch", "-q", "main"]);
    let w = commands::why(&t.repo, "one.txt", 1);
    assert_eq!(w["session"], Value::Null, "{w}");
    assert!(!w.to_string().contains("hiddenjuniperplan"), "{w}");
}

#[test]
fn a_partial_commit_takes_only_the_turn_whose_edit_it_holds() {
    let t = setup();
    git(&t.dir, &["switch", "-q", "-c", "feature"]);
    prompt(&t.dir, "s", "s alphamarker request");
    write(&t.dir, "s", "alpha.txt", "alpha line\n");
    prompt(&t.dir, "s", "s betamarker request");
    write(&t.dir, "s", "beta.txt", "beta line\n");
    git(&t.dir, &["add", "alpha.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "alpha"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    let a = out(&t.dir, &["rev-parse", "HEAD"]);
    git(&t.dir, &["add", "beta.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "beta"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some(), "beta's turn is still open");
    git(&t.dir, &["switch", "-q", "main"]);
    git(&t.dir, &["merge", "-q", "--ff-only", &a]);
    assert!(seen(&t.dir, "alphamarker").contains("s"));
    assert!(seen(&t.dir, "betamarker").is_empty(), "beta's request stays with beta's commit");
}

#[test]
fn a_dropped_multi_line_edit_is_not_matched_by_one_brace() {
    let t = setup();
    std::fs::write(t.dir.join("lib.rs"), "fn base() {\n    return 0;\n}\n").unwrap();
    git(&t.dir, &["add", "lib.rs"]);
    git(&t.dir, &["commit", "-q", "-m", "base"]);
    prompt(&t.dir, "s", "s work in progress");
    let wip = "fn base() {\n    return 0;\n}\nfn work_in_progress() {\n    return 1;\n}\n";
    std::fs::write(t.dir.join("lib.rs"), wip).unwrap();
    tool(
        &t.dir,
        "s",
        "Edit",
        json!({"file_path": t.dir.join("lib.rs").to_string_lossy(),
        "old_string": "}\n", "new_string": "}\nfn work_in_progress() {\n    return 1;\n}\n"}),
    );
    git(&t.dir, &["switch", "-q", "-f", "-c", "newbranch"]);
    std::fs::write(t.dir.join("lib.rs"), "fn base() {\n    return 0;\n}\nfn unrelated() {\n    return 2;\n}\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "by hand"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none());
}

#[test]
fn text_in_another_script_is_stored_as_written_and_found_by_its_words() {
    let t = setup();
    // Greek stands for any script other than Latin
    prompt(&t.dir, "g", "διόρθωσε το σφάλμα τώρα");
    prompt(&t.dir, "g", "fix the parser, παρακαλώ");
    let ev: Vec<String> = t.repo.events(&Repo::ref_for("g")).into_iter().map(|(_, e)| e.to_string()).collect();
    assert!(ev.iter().any(|x| x.contains("διόρθωσε το σφάλμα τώρα")), "{ev:?}");
    assert!(ev.iter().any(|x| x.contains("fix the parser, παρακαλώ")), "{ev:?}");
    let db = index::open(&t.repo).unwrap();
    let hits = search::search(&db, "σφάλμα", 5, None).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].session, "g");
    assert_eq!(search::search(&db, "parser παρακαλώ", 5, None).unwrap().len(), 1);
}

#[test]
fn a_close_match_goes_to_the_newer_fact_and_a_clearly_better_old_one_still_wins() {
    let t = setup();
    let now = chrono::Utc::now().timestamp();
    let day = 86_400;
    for (session, at, text) in [
        ("old", now - 200 * day, "the staging gateway listens on port 7101"),
        ("new", now - day, "the staging gateway listens on port 7202"),
        ("exact", now - 365 * day, "quokka zephyr marmalade rotation schedule"),
        ("loose", now, "zephyr notes for later"),
    ] {
        capture::import(&t.repo, &json!({"session": session, "type": "prompt", "at": at, "data": {"prompt": text}})).unwrap();
    }
    let db = index::open(&t.repo).unwrap();
    let first = |q: &str| search::search(&db, q, 5, None).unwrap()[0].session.clone();
    assert_eq!(first("staging gateway port"), "new", "two equal matches: the newer one");
    assert_eq!(first("quokka zephyr marmalade rotation"), "exact", "an old exact match beats a loose new one");
    // an explicit date filter still decides by itself, a date or an age
    let since = chrono::DateTime::from_timestamp(now - 100 * day, 0).unwrap().format("%Y-%m-%d").to_string();
    let hits = search::search(&db, &format!("staging gateway after:{since}"), 5, None).unwrap();
    assert_eq!(hits.iter().map(|h| h.session.as_str()).collect::<Vec<_>>(), vec!["new"]);
    assert_eq!(search::search(&db, "staging gateway after:400d", 5, None).unwrap().len(), 2);
}
