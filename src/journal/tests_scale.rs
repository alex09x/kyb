/*
 * KYB (Know Your Business) — local journal search indexes
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{index, tests::setup};
use rusqlite::Connection;
use serde_json::json;

fn pending(db: &Connection) -> Vec<i64> {
    db.prepare("SELECT chunk FROM journal_pending ORDER BY chunk")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn pending_tracks_missing_vectors_across_writers_gc_and_rollback() {
    let t = setup();
    let db = index::connect(&t.repo).unwrap();
    let writer = Connection::open(t.repo.common.join("kyb/index.sqlite")).unwrap();
    let event = json!({"type":"prompt","session":"test","seq":1,"data":{"prompt":"hello"}});
    index::add(&writer, "first", &event).unwrap();
    assert_eq!(pending(&db), [1]);
    writer.execute_batch("BEGIN; INSERT INTO vectors VALUES(1,X''); ROLLBACK;").unwrap();
    assert_eq!(pending(&db), [1]);
    writer.execute_batch("INSERT INTO vectors VALUES(1,X'');").unwrap();
    assert!(pending(&db).is_empty());
    writer.execute_batch("DELETE FROM vectors;").unwrap();
    assert_eq!(pending(&db), [1]);
    writer.execute_batch("UPDATE events SET cold=1;").unwrap();
    assert!(pending(&db).is_empty());
    writer
        .execute_batch("INSERT INTO vectors VALUES(1,X'01'); DELETE FROM vectors;")
        .unwrap();
    assert!(pending(&db).is_empty());
}

#[test]
fn first_read_backfills_an_existing_database_without_changing_vectors() {
    let t = setup();
    let path = t.repo.kyb_dir().unwrap().join("index.sqlite");
    let db = Connection::open(path).unwrap();
    db.execute_batch(index::SCHEMA).unwrap();
    for i in 1..=3 {
        let event = json!({"type":"prompt","session":"s","seq":i,"data":{"prompt":"old entry"}});
        index::add(&db, &format!("e{i}"), &event).unwrap();
    }
    db.execute_batch("INSERT INTO vectors VALUES(1,X'7F');UPDATE events SET cold=1 WHERE seq=2;")
        .unwrap();
    drop(db);
    let db = index::connect(&t.repo).unwrap();
    assert_eq!(pending(&db), [3]);
    assert_eq!(
        db.query_row("SELECT hex(vec) FROM vectors WHERE chunk=1", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "7F"
    );
    assert_eq!(
        db.query_row("SELECT n FROM journal_sessions WHERE session='s'", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    drop(db);
    assert_eq!(pending(&index::connect(&t.repo).unwrap()), [3]);
}

#[test]
fn an_unindexed_middle_event_is_repaired_even_with_a_current_tip() {
    let t = setup();
    let db = index::connect(&t.repo).unwrap();
    for seq in 1..=3 {
        let mut e = json!({"v":1,"session":"partial","type":"prompt","agent":"test","at":seq,
                           "head":t.repo.head().0,"branch":"main","data":{"prompt":format!("sample {seq}")}});
        let sha = t.repo.append("partial", &mut e).unwrap();
        if seq != 2 {
            index::add(&db, &sha, &e).unwrap();
        }
    }
    let summary = || {
        db.query_row(super::derived::TIPS, [], |r| Ok((r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))
            .unwrap()
    };
    assert_eq!(summary(), (3, 2));
    index::catch_up(&t.repo, &db).unwrap();
    assert_eq!(summary(), (3, 3));
    assert_eq!(pending(&db).len(), 3);
    assert_eq!(index::rebuild(&t.repo).unwrap(), 3);
    assert_eq!(summary(), (3, 3));
    assert_eq!(pending(&db).len(), 3);
    assert_eq!(db.query_row("SELECT n FROM journal_heads", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
}

#[test]
fn branch_walk_does_not_reuse_a_previous_head_or_list_of_candidates() {
    use super::{scope::reachable, tests::git};
    let t = setup();
    let base = t.repo.head().0;
    git(&t.dir, &["switch", "-c", "side"]);
    git(&t.dir, &["commit", "--allow-empty", "-m", "side"]);
    let side = t.repo.head().0;
    git(&t.dir, &["switch", "main"]);
    git(&t.dir, &["commit", "--allow-empty", "-m", "main"]);
    let head = t.repo.head().0;
    let inputs = [base.clone(), side.clone()];
    assert_eq!(reachable(&t.repo, &side, &inputs).len(), 2);
    assert_eq!(reachable(&t.repo, &head, &inputs), std::collections::HashSet::from([base.clone()]));
    assert_eq!(reachable(&t.repo, &head, &[base.clone(), side.clone(), head.clone()]).len(), 2);
    git(&t.dir, &["replace", "--graft", &head, &side]);
    assert!(reachable(&t.repo, &head, &inputs).contains(&side));
    git(&t.dir, &["replace", "-d", &head]);
    assert_eq!(reachable(&t.repo, &head, &inputs).len(), 1);
}

#[test]
fn concurrent_first_reads_publish_one_complete_queue() {
    let t = setup();
    let db = index::connect_within(&t.repo, std::time::Duration::from_secs(1)).unwrap();
    index::add(
        &db,
        "first",
        &json!({"session":"s","seq":1,"type":"prompt","data":{"prompt":"first"}}),
    )
    .unwrap();
    let gate = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                gate.wait();
                assert_eq!(pending(&index::connect(&t.repo).unwrap()), [1]);
            });
        }
    });
    db.execute_batch("INSERT INTO vectors VALUES(1,X'12')").unwrap();
    assert!(pending(&db).is_empty());
}
