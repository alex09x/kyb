/*
 * KYB (Know Your Business) — journal index recovery tests
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{capture, git::Repo, index, tests::setup};
use rusqlite::Connection;
use serde_json::json;
use std::fs;

fn counts(db: &Connection) -> (i64, i64, i64) {
    db.query_row("SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM chunks_fts), (SELECT count(*) FROM vectors)", [], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })
    .unwrap()
}

#[test]
fn failed_rebuild_preserves_the_published_index_and_vectors() {
    let t = setup();
    t.session("recover");
    let db = index::connect(&t.repo).unwrap();
    db.execute("INSERT INTO vectors SELECT id, x'01' FROM chunks", []).unwrap();
    let baseline = counts(&db);
    assert_eq!(baseline, (3, 3, 3));
    let journal = t.repo.journal_dir();
    let held = t.tmp.path().join("held");
    let sha = t.repo.jgit(&["rev-parse", "refs/kyb/journal/recover^:event.json"], None).unwrap();
    let sha = sha.trim();
    let blob = journal.join("objects").join(&sha[..2]).join(&sha[2..]);
    fs::rename(&blob, &held).unwrap();
    assert!(index::rebuild(&t.repo).is_err());
    assert_eq!(counts(&db), baseline);
    fs::rename(&held, &blob).unwrap();
    fs::rename(&journal, &held).unwrap();
    assert!(index::rebuild(&t.repo).is_err());
    assert!(index::open(&t.repo).is_err());
    assert!(capture::import(&t.repo, &json!({"session":"another","type":"prompt","data":{"prompt":"new"}})).is_err());
    assert!(!journal.exists());
    assert_eq!(counts(&db), baseline);
    fs::rename(&held, &journal).unwrap();
    assert_eq!(index::rebuild(&t.repo).unwrap(), 3);
    assert_eq!(counts(&db), (3, 3, 0));
}

#[test]
fn unreadable_parent_never_resets_a_session_sequence() {
    let t = setup();
    let previous = t.session("record");
    let sha = t.repo.jgit(&["rev-parse", "refs/kyb/journal/record:event.json"], None).unwrap();
    let sha = sha.trim();
    let path = t.repo.journal_dir().join("objects").join(&sha[..2]).join(&sha[2..]);
    let saved = t.tmp.path().join("held");
    fs::rename(&path, &saved).unwrap();
    let ev = json!({"session":"record","type":"prompt","data":{"prompt":"continue the conversation"}});
    assert!(capture::import(&t.repo, &ev).is_err());
    assert_eq!(t.repo.tip(&Repo::ref_for("record")), previous);
    fs::rename(saved, path).unwrap();
    capture::import(&t.repo, &ev).unwrap();
    assert_eq!(t.events("record")[3]["seq"], 4);
}

#[test]
fn persistent_catch_up_error_is_not_a_successful_empty_search() {
    let t = setup();
    let db = index::connect(&t.repo).unwrap();
    db.execute_batch("CREATE TRIGGER fail_insert BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fixture failure'); END;").unwrap();
    capture::import(&t.repo, &json!({"session":"gap","type":"prompt","data":{"prompt":"fill the missing entry"}})).unwrap();
    assert!(index::open(&t.repo).is_err());
    db.execute_batch("DROP TRIGGER fail_insert").unwrap();
    assert_eq!(counts(&index::open(&t.repo).unwrap()), (1, 1, 0));
    assert_eq!(counts(&index::open(&t.repo).unwrap()), (1, 1, 0));
}

#[test]
fn fresh_empty_journal_is_valid() {
    let t = setup();
    assert_eq!(index::rebuild(&t.repo).unwrap(), 0);
    assert_eq!(counts(&index::open(&t.repo).unwrap()), (0, 0, 0));
}

#[test]
fn sha256_repository_rebuild_uses_the_checked_git_fallback() {
    let t = setup();
    let root = t.tmp.path().join("sha256");
    fs::create_dir(&root).unwrap();
    if !super::tests::git(&root, &["init", "-q", "-b", "main", "--object-format=sha256"]).status.success() {
        return;
    }
    let repo = Repo::find(&root).unwrap();
    let ev = json!({"session":"sha","type":"prompt","data":{"prompt":"search journal"}});
    for _ in 0..2 {
        capture::import(&repo, &ev).unwrap();
    }
    assert_eq!(index::rebuild(&repo).unwrap(), 2);
    let tip = repo.tip(&Repo::ref_for("sha"));
    assert_eq!(tip.len(), 64);
    let blob = repo.jgit(&["rev-parse", &format!("{tip}:event.json")], None).unwrap();
    let oid = blob.trim();
    fs::rename(repo.journal_dir().join("objects").join(&oid[..2]).join(&oid[2..]), t.tmp.path().join("blob")).unwrap();
    assert!(index::rebuild(&repo).is_err());
    assert!(capture::import(&repo, &ev).is_err());
    assert_eq!(counts(&index::connect(&repo).unwrap()), (2, 2, 0));
}

#[test]
fn a_single_missing_or_rewound_ref_blocks_incomplete_recovery() {
    let t = setup();
    let tip = t.session("first");
    t.session("second");
    let name = Repo::ref_for("first");
    let cmd = |args: &[&str]| t.repo.jgit(args, None).unwrap();
    let earlier = cmd(&["rev-parse", &format!("{tip}^")]);
    cmd(&["update-ref", &name, earlier.trim()]);
    assert!(index::open(&t.repo).is_err());
    assert!(index::rebuild(&t.repo).is_err());
    assert!(capture::import(&t.repo, &json!({"session":"first","type":"prompt","data":{"prompt":"retry"}})).is_err());
    assert_eq!(t.repo.tip(&name), earlier.trim());
    cmd(&["update-ref", "-d", &name]);
    assert!(index::open(&t.repo).is_err());
    assert!(index::rebuild(&t.repo).is_err());
    assert!(capture::import(&t.repo, &json!({"session":"first","type":"prompt","data":{"prompt":"retry"}})).is_err());
    cmd(&["update-ref", &name, &tip]);
    assert_eq!(counts(&index::open(&t.repo).unwrap()), (6, 6, 0));
}

#[test]
fn an_invalid_tip_is_neither_an_event_nor_a_parent() {
    let t = setup();
    let tip = t.session("test");
    let name = Repo::ref_for("test");
    let blob = t.repo.jgit(&["hash-object", "-w", "--stdin"], Some(br#"{"seq":4}"#)).unwrap();
    let tree = t.repo.jgit(&["mktree"], Some(format!("100644 blob {}\tevent.json\n", blob.trim()).as_bytes())).unwrap();
    let bad = t.repo.jgit(&["commit-tree", tree.trim(), "-p", &tip, "-m", "invalid event"], None).unwrap();
    t.repo.jgit(&["update-ref", &name, bad.trim()], None).unwrap();
    assert!(index::open(&t.repo).is_err());
    assert!(index::rebuild(&t.repo).is_err());
    assert!(capture::import(&t.repo, &json!({"session":"test","type":"prompt","data":{"prompt":"append"}})).is_err());
    assert_eq!(counts(&index::connect(&t.repo).unwrap()), (3, 3, 0));
    t.repo.jgit(&["update-ref", &name, &tip], None).unwrap();
    assert_eq!(counts(&index::open(&t.repo).unwrap()), (3, 3, 0));
}

#[test]
fn a_cache_from_another_chain_never_lets_an_event_in() {
    use super::recovery::check_parent;
    // the chain the new event extends: #3 is c3, #2 c2b, #1 c1
    let back = |p: &str, k: i64| match (p, k) {
        ("c3", 1) => Some("c2b".to_string()),
        ("c3", 2) => Some("c1".to_string()),
        _ => None,
    };
    assert!(check_parent(Some(&(3, "c3".into())), "c3", 4, back).is_ok(), "the very parent");
    assert!(check_parent(Some(&(2, "c2b".into())), "c3", 4, back).is_ok(), "a lagging cache on this chain");
    assert!(check_parent(Some(&(2, "c2a".into())), "c3", 4, back).is_err(), "a restored cache of a rewound chain");
    assert!(check_parent(Some(&(5, "c5".into())), "c3", 4, back).is_err(), "a cache ahead of the chain");
    assert!(check_parent(None, "c3", 4, back).is_ok());
}

#[test]
fn show_says_when_the_start_of_a_session_cannot_be_read() {
    let t = setup();
    t.session("gap");
    t.session("gap");
    let tip = t.repo.jgit(&["rev-parse", "refs/kyb/journal/gap~2"], None).unwrap();
    // the oldest kept event's object goes missing: the walk reads only what is after it
    let obj = t.repo.journal_dir().join("objects").join(&tip.trim()[..2]).join(&tip.trim()[2..]);
    if obj.exists() {
        fs::remove_file(&obj).unwrap();
        let out = super::commands::show(&t.repo, "gap", (1, None), None, false, &[]);
        assert_eq!(out[0]["incomplete"], true, "{out:?}");
    }
}
