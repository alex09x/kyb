/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use crate::api_tests::call;
use crate::{auth, build_app, build_state_with, config};
use axum::http::StatusCode;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn test_app() -> (tempfile::TempDir, PathBuf, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let cfg = config::Config {
        data_dir: data_dir.clone(),
        index_dir: dir.path().join("index"),
        audit_path: dir.path().join("audit.jsonl"),
        model_dir: dir.path().join("no-model"),
        multilingual_dir: None,
        addr: "127.0.0.1:0".into(),
    };
    let state = build_state_with(&cfg, auth::Auth::off()).unwrap();
    (dir, data_dir, build_app(state))
}

#[tokio::test]
async fn external_markdown_edit_survives_reindex_and_blocks_stale_or_unbased_writes() {
    let (_dir, data_dir, app) = test_app();

    // 1. Save Amber via API -> revision S.
    let (st, created) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "garden-note",
            "title": "Garden note",
            "body": "Amber",
            "tags": ["pilot"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{created}");
    let sha_s = created["sha"].as_str().unwrap().to_string();

    // 2. External editor modifies knowledge/garden-note.md directly to Jasmine.
    let md_path = data_dir.join("knowledge/garden-note.md");
    let orig_disk = fs::read_to_string(&md_path).unwrap();
    assert!(orig_disk.contains("Amber"));
    fs::write(&md_path, orig_disk.replace("Amber", "Jasmine")).unwrap();

    // 3. GET /knowledge/garden-note agrees with Git HEAD (Amber @ S) and flags dirty=true.
    let (st, got) = call(&app, "GET", "/knowledge/garden-note", None).await;
    assert_eq!(st, StatusCode::OK, "{got}");
    assert_eq!(got["sha"], sha_s);
    assert_eq!(got["body"], "Amber");
    assert_eq!(got["dirty"], json!(true));
    assert_eq!(got["working_tree_conflict"], json!("uncommitted_external_edit"));

    let (st, at_s) = call(&app, "GET", &format!("/knowledge/garden-note?at={sha_s}"), None).await;
    assert_eq!(st, StatusCode::OK, "{at_s}");
    assert_eq!(at_s["body"], "Amber");

    // 4. Reindex indexes committed HEAD only — Jasmine is NOT indexed under S.
    let (st, reidx) = call(&app, "POST", "/reindex", None).await;
    assert_eq!(st, StatusCode::OK, "{reidx}");
    let (st, s_jasmine) = call(&app, "GET", "/search?q=Jasmine", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s_jasmine["hits"].as_array().unwrap().len(), 0, "uncommitted edit must not index under old sha: {s_jasmine}");
    let (st, s_amber) = call(&app, "GET", "/search?q=Amber", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s_amber["hits"][0]["key"], "garden-note");

    // 5. API write Azure with base=S must return 409 Conflict, preserve Jasmine on disk,
    //    and return proposed=Azure for explicit recovery.
    let (st, conflict) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "garden-note",
            "title": "Garden note",
            "body": "Azure",
            "tags": ["pilot"],
            "base": sha_s
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "must refuse overwrite of dirty file: {conflict}");
    assert_eq!(conflict["conflict"], json!("uncommitted_external_edit"));
    assert_eq!(conflict["dirty"], json!(true));
    assert_eq!(conflict["committed"]["body"], json!("Amber"));
    assert_eq!(conflict["working_tree"]["body"], json!("Jasmine"));
    assert_eq!(conflict["proposed"]["body"], json!("Azure"));

    // Verify Jasmine is still intact on disk and Git HEAD is still Amber (no auto-commit).
    assert!(fs::read_to_string(&md_path).unwrap().contains("Jasmine"));
    let (st, hist) = call(&app, "GET", "/knowledge/garden-note/history", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hist["versions"].as_array().unwrap().len(), 1);

    // 6. API write WITHOUT base and DELETE must ALSO return 409 Conflict and preserve Jasmine.
    let (st, no_base_conflict) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "garden-note",
            "title": "Garden note",
            "body": "Azure without base",
            "tags": ["pilot"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{no_base_conflict}");
    assert_eq!(no_base_conflict["proposed"]["body"], json!("Azure without base"));
    assert!(fs::read_to_string(&md_path).unwrap().contains("Jasmine"));

    let (st, del_conflict) = call(&app, "DELETE", "/knowledge/garden-note", None).await;
    assert_eq!(st, StatusCode::CONFLICT, "{del_conflict}");
    assert!(fs::read_to_string(&md_path).unwrap().contains("Jasmine"));

    // 7. Once working tree is reconciled back to clean HEAD, API update succeeds cleanly.
    fs::write(&md_path, &orig_disk).unwrap();
    let (st, ok_write) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "garden-note",
            "title": "Garden note",
            "body": "Merged Jasmine + Azure",
            "tags": ["pilot"],
            "base": sha_s
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ok_write}");
    assert!(fs::read_to_string(&md_path).unwrap().contains("Merged Jasmine + Azure"));
}

#[tokio::test]
async fn externally_deleted_moved_and_corrupt_files_return_conflict() {
    let (_dir, data_dir, app) = test_app();

    let (st, created) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "fragile-note",
            "title": "Fragile note",
            "body": "Original text",
            "tags": ["pilot"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{created}");
    let md_path = data_dir.join("knowledge/fragile-note.md");
    let orig_disk = fs::read_to_string(&md_path).unwrap();

    // 1. Externally deleted / renamed away.
    fs::remove_file(&md_path).unwrap();
    let (st, c_del) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "fragile-note",
            "title": "Fragile note",
            "body": "Overwrite attempt",
            "tags": ["pilot"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{c_del}");
    assert_eq!(c_del["conflict"], json!("externally_deleted"));
    assert!(!md_path.exists(), "must not recreate externally deleted file");

    // 2. Externally moved to another candidate dir (e.g. confident/lessons/).
    fs::create_dir_all(data_dir.join("confident/lessons")).unwrap();
    let moved_path = data_dir.join("confident/lessons/fragile-note.md");
    fs::write(&moved_path, &orig_disk).unwrap();
    let (st, c_move) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "fragile-note",
            "title": "Fragile note",
            "body": "Overwrite attempt after move",
            "tags": ["pilot"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{c_move}");
    assert_eq!(c_move["conflict"], json!("externally_moved"));
    fs::remove_file(&moved_path).unwrap();

    // 3. Interrupted / corrupt save (broken frontmatter + invalid UTF-8).
    fs::write(&md_path, b"---\nkey: fragile-note\n\xff\xfeTRUNCATED").unwrap();
    let (st, c_corrupt) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "fragile-note",
            "title": "Fragile note",
            "body": "Overwrite corrupt attempt",
            "tags": ["pilot"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{c_corrupt}");
    assert_eq!(c_corrupt["conflict"], json!("uncommitted_external_edit"));
    assert!(c_corrupt["working_tree"]["parse_error"].is_string());
    assert!(c_corrupt["working_tree"]["raw"].as_str().unwrap().contains("TRUNCATED"));
    assert_eq!(c_corrupt["proposed"]["body"], json!("Overwrite corrupt attempt"));
}

#[tokio::test]
async fn concurrent_api_writers_with_same_base_never_silently_overwrite() {
    let (_dir, _data_dir, app) = test_app();

    let (st, created) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "race-note",
            "title": "Race note",
            "body": "v1",
            "tags": ["pilot"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{created}");
    let base_sha = created["sha"].as_str().unwrap().to_string();

    let req1 = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "race-note",
            "title": "Race note",
            "body": "writer-one",
            "tags": ["pilot"],
            "base": base_sha
        })),
    );
    let req2 = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "race-note",
            "title": "Race note",
            "body": "writer-two",
            "tags": ["pilot"],
            "base": base_sha
        })),
    );
    let ((st1, b1), (st2, b2)) = tokio::join!(req1, req2);
    let statuses = [st1, st2];
    assert!(
        statuses.contains(&StatusCode::OK) && statuses.contains(&StatusCode::CONFLICT),
        "expected one 200 and one 409, got ({st1}, {b1}) and ({st2}, {b2})"
    );
}
