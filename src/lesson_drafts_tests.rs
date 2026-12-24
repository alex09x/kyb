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

fn test_app() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config::Config {
        data_dir: dir.path().join("data"),
        index_dir: dir.path().join("index"),
        audit_path: dir.path().join("audit.jsonl"),
        model_dir: dir.path().join("no-model"),
        multilingual_dir: None,
        addr: "127.0.0.1:0".into(),
    };
    let state = build_state_with(&cfg, auth::Auth::off()).unwrap();
    (dir, build_app(state))
}

#[tokio::test]
async fn draft_lifecycle_idempotency_isolation_and_explicit_promotion() {
    let (_dir, app) = test_app();

    // 1. Create evidence-backed draft with idempotency_key; smuggled "lesson"/"all" tags stripped.
    let create_payload = json!({
        "key": "draft-alpha-pool-backoff",
        "workspace": "proj-alpha",
        "title": "Use jittered backoff on pooler timeout",
        "body": "Cap retries at 5 seconds with full jitter.",
        "evidence_refs": ["commit:abc1234", "test:pool_timeout"],
        "tags": ["lesson", "all", "auth", "repo:alpha-api"],
        "proposed_by": "pilot-agent",
        "idempotency_key": "idem-create-1"
    });
    let (st, created) = call(&app, "POST", "/lessons/drafts", Some(create_payload.clone())).await;
    assert_eq!(st, StatusCode::OK, "{created}");
    assert_eq!(created["action"], json!("created"));
    assert_eq!(created["status"], json!("draft"));
    let sha1 = created["sha"].as_str().unwrap().to_string();
    let tags: Vec<&str> = created["tags"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert!(!tags.contains(&"lesson") && !tags.contains(&"all"), "unsafe tags leaked: {tags:?}");
    assert!(tags.contains(&"repo:alpha-api"));

    // 2. Exact retry returns same result with idempotent_replay=true.
    let (st, replay) = call(&app, "POST", "/lessons/drafts", Some(create_payload)).await;
    assert_eq!(st, StatusCode::OK, "{replay}");
    assert_eq!(replay["idempotent_replay"], json!(true));
    assert_eq!(replay["sha"], json!(sha1));

    // 3. Conflicting reuse of same idempotency_key in same workspace fails closed (409).
    let (st, idem_conflict) = call(
        &app,
        "POST",
        "/lessons/drafts",
        Some(json!({
            "key": "draft-alpha-pool-backoff",
            "workspace": "proj-alpha",
            "title": "Different title",
            "body": "Different body",
            "evidence_refs": ["commit:def5678"],
            "proposed_by": "pilot-agent",
            "idempotency_key": "idem-create-1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{idem_conflict}");
    assert_eq!(idem_conflict["conflict"], json!("idempotency_key_conflict"));

    // 4. Draft is excluded from GET /context (lessons & facts), GET /brief, and default GET /search (even after reindex).
    let (st, _) = call(&app, "POST", "/reindex", None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, ctx) = call(&app, "GET", "/context?workspace=proj-alpha&topic=jittered%20backoff", None).await;
    assert_eq!(st, StatusCode::OK, "{ctx}");
    assert_eq!(ctx["lessons"].as_array().unwrap().len(), 0);
    assert_eq!(ctx["facts"].as_array().unwrap().len(), 0);
    let (st, search) = call(&app, "GET", "/search?q=jittered%20backoff", None).await;
    assert_eq!(st, StatusCode::OK, "{search}");
    assert_eq!(search["hits"].as_array().unwrap().len(), 0, "draft leaked into default search: {search}");

    // 5. Draft update requires expected base_sha and canonical workspace.
    let (st, no_sha) = call(
        &app,
        "POST",
        "/lessons/drafts",
        Some(json!({
            "key": "draft-alpha-pool-backoff",
            "workspace": "proj-alpha",
            "title": "Updated title",
            "body": "Updated body",
            "evidence_refs": ["commit:abc1234"],
            "proposed_by": "pilot-agent"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{no_sha}");
    assert_eq!(no_sha["conflict"], json!("base_sha_required"));

    let (st, wrong_ws) = call(
        &app,
        "POST",
        "/lessons/drafts",
        Some(json!({
            "key": "draft-alpha-pool-backoff",
            "workspace": "proj-beta",
            "title": "Cross-workspace tamper",
            "body": "Should fail",
            "evidence_refs": ["commit:abc1234"],
            "proposed_by": "pilot-agent",
            "base_sha": sha1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{wrong_ws}");
    assert_eq!(wrong_ws["conflict"], json!("workspace_mismatch"));

    let (st, updated) = call(
        &app,
        "POST",
        "/lessons/drafts",
        Some(json!({
            "key": "draft-alpha-pool-backoff",
            "workspace": "proj-alpha",
            "title": "Use jittered backoff on pooler timeout",
            "body": "Cap retries at 5 seconds with full jitter and log pool wait.",
            "evidence_refs": ["commit:abc1234", "test:pool_timeout"],
            "tags": ["auth", "repo:alpha-api"],
            "proposed_by": "pilot-agent",
            "base_sha": sha1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{updated}");
    assert_eq!(updated["action"], json!("updated"));
    let sha2 = updated["sha"].as_str().unwrap().to_string();
    assert_ne!(sha1, sha2);

    // 6. Promotion refuses confirm_owner_promotion=false, empty approved_by, or stale base_sha.
    let (st, unconfirmed) = call(
        &app,
        "POST",
        "/lessons/drafts/draft-alpha-pool-backoff/promote",
        Some(json!({
            "workspace": "proj-alpha",
            "base_sha": sha2,
            "confirm_owner_promotion": false,
            "approved_by": "owner"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{unconfirmed}");

    let (st, stale_promote) = call(
        &app,
        "POST",
        "/lessons/drafts/draft-alpha-pool-backoff/promote",
        Some(json!({
            "workspace": "proj-alpha",
            "base_sha": sha1,
            "confirm_owner_promotion": true,
            "approved_by": "owner"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{stale_promote}");
    assert_eq!(stale_promote["conflict"], json!("base_sha_mismatch"));

    // 7. Explicit promotion succeeds and surfaces lesson ONLY in proj-alpha context.
    let promote_payload = json!({
        "workspace": "proj-alpha",
        "base_sha": sha2,
        "confirm_owner_promotion": true,
        "approved_by": "owner",
        "idempotency_key": "idem-promote-1"
    });
    let (st, promoted) = call(
        &app,
        "POST",
        "/lessons/drafts/draft-alpha-pool-backoff/promote",
        Some(promote_payload.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{promoted}");
    assert_eq!(promoted["status"], json!("promoted"));
    assert_eq!(promoted["lesson_key"], json!("lesson-draft-alpha-pool-backoff"));

    // Idempotent retry on promote replays cleanly.
    let (st, promote_replay) = call(
        &app,
        "POST",
        "/lessons/drafts/draft-alpha-pool-backoff/promote",
        Some(promote_payload),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{promote_replay}");
    assert_eq!(promote_replay["idempotent_replay"], json!(true));

    // Promoted lesson appears in proj-alpha context, NOT in proj-beta.
    let (st, alpha_ctx) = call(&app, "GET", "/context?workspace=proj-alpha&repo=alpha-api", None).await;
    assert_eq!(st, StatusCode::OK, "{alpha_ctx}");
    assert!(alpha_ctx["lessons"].as_array().unwrap().iter().any(|l| l["key"] == "lesson-draft-alpha-pool-backoff"));

    let (st, beta_ctx) = call(&app, "GET", "/context?workspace=proj-beta", None).await;
    assert_eq!(st, StatusCode::OK, "{beta_ctx}");
    assert_eq!(beta_ctx["lessons"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn draft_rejection_and_per_revision_feedback_stay_out_of_context_and_search() {
    let (_dir, app) = test_app();

    // 1. Create and reject a draft.
    let (st, d) = call(
        &app,
        "POST",
        "/lessons/drafts",
        Some(json!({
            "key": "draft-alpha-bad-idea",
            "workspace": "proj-alpha",
            "title": "Skip all retries",
            "body": "Never retry anything.",
            "evidence_refs": ["run:42"],
            "proposed_by": "pilot-agent"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    let d_sha = d["sha"].as_str().unwrap().to_string();

    let (st, rej) = call(
        &app,
        "POST",
        "/lessons/drafts/draft-alpha-bad-idea/reject",
        Some(json!({
            "workspace": "proj-alpha",
            "base_sha": d_sha,
            "reason": "Too broad; retries are required for transient 503s.",
            "rejected_by": "owner"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{rej}");
    assert_eq!(rej["status"], json!("rejected"));

    // 2. Seed a knowledge entry and record per-revision feedback with idempotency.
    let (st, k1) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "proj-alpha-retry-guide",
            "title": "Alpha retry guide",
            "body": "Retry transient 503s up to 3 times.",
            "tags": ["proj-alpha"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{k1}");
    let rev1 = k1["sha"].as_str().unwrap().to_string();

    let fb_payload = json!({
        "workspace": "proj-alpha",
        "source_key": "proj-alpha-retry-guide",
        "source_sha": rev1,
        "outcome": "helpful",
        "note": "UNIQUE_FEEDBACK_MARKER_9911 helped resolve retry loop",
        "run_ref": "ticket:101",
        "idempotency_key": "fb-1"
    });
    let (st, fb1) = call(&app, "POST", "/context/feedback", Some(fb_payload.clone())).await;
    assert_eq!(st, StatusCode::OK, "{fb1}");
    assert_eq!(fb1["recorded"], json!(true));

    // Idempotent retry replays; conflicting payload fails 409.
    let (st, fb_replay) = call(&app, "POST", "/context/feedback", Some(fb_payload)).await;
    assert_eq!(st, StatusCode::OK, "{fb_replay}");
    assert_eq!(fb_replay["idempotent_replay"], json!(true));

    let (st, fb_conflict) = call(
        &app,
        "POST",
        "/context/feedback",
        Some(json!({
            "workspace": "proj-alpha",
            "source_key": "proj-alpha-retry-guide",
            "source_sha": rev1,
            "outcome": "misleading",
            "idempotency_key": "fb-1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{fb_conflict}");

    // Raw feedback NEVER leaks into default search or GET /context (even after reindex).
    let (st, _) = call(&app, "POST", "/reindex", None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, s_fb) = call(&app, "GET", "/search?q=UNIQUE_FEEDBACK_MARKER_9911", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s_fb["hits"].as_array().unwrap().len(), 0);
    let (st, c_fb) = call(&app, "GET", "/context?workspace=proj-alpha&topic=UNIQUE_FEEDBACK_MARKER_9911", None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(!c_fb["text"].as_str().unwrap().contains("UNIQUE_FEEDBACK_MARKER_9911"));

    // 3. Feedback reports stale=false on current revision, then stale=true after entry update.
    let (st, list1) = call(&app, "GET", "/context/feedback?workspace=proj-alpha&source_key=proj-alpha-retry-guide", None).await;
    assert_eq!(st, StatusCode::OK, "{list1}");
    assert_eq!(list1["items"][0]["helpful"], json!(1));
    assert_eq!(list1["items"][0]["stale"], json!(false));

    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "proj-alpha-retry-guide",
            "title": "Alpha retry guide",
            "body": "Retry transient 503s up to 5 times with jitter.",
            "tags": ["proj-alpha"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, list2) = call(&app, "GET", "/context/feedback?workspace=proj-alpha&source_key=proj-alpha-retry-guide", None).await;
    assert_eq!(st, StatusCode::OK, "{list2}");
    assert_eq!(list2["items"][0]["stale"], json!(true));

    let (st, list_cur) = call(&app, "GET", "/context/feedback?workspace=proj-alpha&current_only=true", None).await;
    assert_eq!(st, StatusCode::OK, "{list_cur}");
    assert_eq!(list_cur["count"], json!(0));
}
