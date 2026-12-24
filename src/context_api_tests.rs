/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::*;
use crate::api_tests::call;
use crate::{auth, build_app, build_state_with, config};
use axum::http::StatusCode;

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

#[test]
fn normalize_workspace_handles_paths_and_rejects_traversal() {
    assert_eq!(normalize_workspace(Some("/Users/dev/work/orders-api/")), Some("orders-api".into()));
    assert_eq!(normalize_workspace(Some("  Billing-Svc ")), Some("billing-svc".into()));
    assert_eq!(normalize_workspace(Some("")), None);
    assert_eq!(normalize_workspace(Some("/")), None);
    assert_eq!(normalize_workspace(Some("..")), None);
    assert_eq!(normalize_workspace(None), None);
}

#[tokio::test]
async fn context_isolates_workspaces_respects_undefined_and_reports_verification() {
    let (_dir, app) = test_app();
    let (st, v) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "alpha-db-port",
            "title": "Alpha database port",
            "body": "Alpha Postgres runs on port 5544 with TLS required.",
            "tags": ["proj-alpha", "db"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = call(
        &app,
        "POST",
        "/verify",
        Some(json!({"key": "alpha-db-port", "how": "checked pg_isready -p 5544"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "beta-cache-host",
            "title": "Beta Redis host",
            "body": "Beta Redis runs on host-beta-01 port 6380.",
            "tags": ["proj-beta", "redis"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "lesson-global-rule",
            "title": "Never deploy prod without asking",
            "body": "Always confirm before prod deploy.",
            "tags": ["lesson", "all"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, body) = call(&app, "GET", "/context?workspace=/tmp/work/proj-alpha&topic=postgres%20port", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["workspace"], "proj-alpha");
    let facts = body["facts"].as_array().unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0]["key"], "alpha-db-port");
    assert_eq!(facts[0]["verification"], "verified");
    assert!(!body["text"].as_str().unwrap().contains("beta-cache-host"));

    let (st, undef) = call(&app, "GET", "/context?workspace=", None).await;
    assert_eq!(st, StatusCode::OK, "{undef}");
    assert_eq!(undef["workspace"], "");
    assert_eq!(undef["facts"].as_array().unwrap().len(), 0);
    assert_eq!(undef["lessons"].as_array().unwrap().len(), 1);
    assert!(!undef["text"].as_str().unwrap().contains("alpha-db-port"));
    assert!(!undef["text"].as_str().unwrap().contains("beta-cache-host"));

    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "alpha-db-port",
            "title": "Alpha database port",
            "body": "Alpha Postgres moved to port 5545.",
            "tags": ["proj-alpha", "db"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, after) = call(&app, "GET", "/context?workspace=proj-alpha", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(after["facts"][0]["verification"], "stale");
}

#[tokio::test]
async fn many_global_lessons_never_starve_project_facts() {
    let (_dir, app) = test_app();
    for i in 0..30 {
        let (st, _) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": format!("lesson-global-rule-{i:02}"),
                "title": format!("Global standing guidance rule number {i:02} covering fleet release discipline and safety"),
                "body": "Standing rule body for every workspace.",
                "tags": ["lesson", "all"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }
    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "lesson-proj-alpha-only",
            "title": "Proj-alpha specific rule",
            "body": "Applies only to proj-alpha.",
            "tags": ["lesson", "proj-alpha"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "proj-alpha-radar",
            "title": "Proj-alpha radar scanner",
            "body": "Radar scanner runs hourly and writes digest reports to the queue.",
            "tags": ["proj-alpha", "radar"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(json!({
            "key": "proj-beta-radar",
            "title": "Proj-beta radar scanner",
            "body": "Unrelated project beta entry.",
            "tags": ["proj-beta", "radar"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, body) = call(
        &app,
        "GET",
        "/context?workspace=proj-alpha&topic=radar%20scanner&limit=6&max_chars=2400",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let facts = body["facts"].as_array().unwrap();
    assert_eq!(facts.len(), 1, "project fact must not be starved by global lessons: {body}");
    assert_eq!(facts[0]["key"], "proj-alpha-radar");
    let lessons = body["lessons"].as_array().unwrap();
    assert!(lessons.iter().any(|l| l["key"] == "lesson-proj-alpha-only"), "{lessons:?}");
    let text = body["text"].as_str().unwrap();
    assert!(text.len() <= 2400, "text exceeded max_chars: {}", text.len());
    assert!(text.contains("proj-alpha-radar"));
    assert!(!text.contains("proj-beta-radar"), "cross-project leak");
    assert_eq!(body["truncated"], json!(true));
}

#[tokio::test]
async fn retired_withdrawn_and_superseded_entries_excluded_from_context_but_searchable_in_history() {
    let (_dir, app) = test_app();

    // Active replacement fact and active lesson.
    for payload in [
        json!({
            "key": "proj-alpha-issue-policy",
            "title": "Active issue triage policy",
            "body": "Close duplicate issues with canonical link.",
            "tags": ["proj-alpha", "triage"]
        }),
        json!({
            "key": "lesson-proj-alpha-active",
            "title": "Keep active triage rule",
            "body": "Active workspace rule for triage.",
            "tags": ["lesson", "proj-alpha"]
        }),
        // Lesson that will be withdrawn via POST /confident/retire.
        json!({
            "key": "lesson-proj-alpha-old-controls",
            "title": "Old secondary controls rule",
            "body": "Outdated rule about duplicate issue statuses.",
            "tags": ["lesson", "proj-alpha"]
        }),
        // Lesson that will be merged into active lesson via POST /confident/retire.
        json!({
            "key": "lesson-proj-alpha-merged-old",
            "title": "Duplicate triage guidance",
            "body": "Folded into active triage rule.",
            "tags": ["lesson", "proj-alpha"]
        }),
        // Mis-tagged retired lesson keeping both `lesson` and `lesson-retired`.
        json!({
            "key": "lesson-proj-alpha-mistagged",
            "title": "Mistagged retired rule",
            "body": "Still carries lesson tag alongside lesson-retired.",
            "tags": ["lesson", "lesson-retired", "proj-alpha"]
        }),
        // Fact marked superseded by title prefix.
        json!({
            "key": "proj-alpha-old-runbook",
            "title": "[superseded] Old triage runbook",
            "body": "Replaced by proj-alpha-issue-policy.",
            "tags": ["proj-alpha", "triage"]
        }),
    ] {
        let (st, v) = call(&app, "POST", "/knowledge", Some(payload)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    // Retire via /confident/retire (withdrawn_by and into).
    let (st, v) = call(
        &app,
        "POST",
        "/confident/retire",
        Some(json!({
            "key": "lesson-proj-alpha-old-controls",
            "withdrawn_by": "proj-alpha-issue-policy",
            "why": "Replaced by canonical policy."
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    let (st, v) = call(
        &app,
        "POST",
        "/confident/retire",
        Some(json!({
            "key": "lesson-proj-alpha-merged-old",
            "into": "lesson-proj-alpha-active",
            "why": "Merged into active rule."
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // Operational GET /context must exclude all retired/withdrawn/merged/superseded entries.
    let (st, ctx) = call(
        &app,
        "GET",
        "/context?workspace=proj-alpha&topic=duplicate%20issue%20statuses%20triage&limit=10&max_chars=4000",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ctx}");
    let sources: Vec<&str> = ctx["sources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(sources.contains(&"proj-alpha-issue-policy"), "{sources:?}");
    assert!(sources.contains(&"lesson-proj-alpha-active"), "{sources:?}");
    for banned in [
        "lesson-proj-alpha-old-controls",
        "lesson-proj-alpha-merged-old",
        "lesson-proj-alpha-mistagged",
        "proj-alpha-old-runbook",
    ] {
        assert!(!sources.contains(&banned), "retired entry leaked into /context: {banned} in {ctx}");
        assert!(!ctx["text"].as_str().unwrap().contains(banned));
    }

    // History search must still find the withdrawn lesson.
    let (st, hist) = call(
        &app,
        "GET",
        "/search?q=Old%20secondary%20controls%20rule&history=true",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{hist}");
    let hits = hist["hits"].as_array().unwrap();
    assert!(
        hits.iter().any(|h| h["key"] == "lesson-proj-alpha-old-controls"),
        "withdrawn lesson must remain searchable in history: {hist}"
    );
}

#[tokio::test]
async fn cues_rank_lessons_and_facts_report_matched_reasons_revisions_and_enforce_caps() {
    let (_dir, app) = test_app();

    for payload in [
        // Matching workspace fact (auth + rust + ECONNREFUSED failure).
        json!({
            "key": "proj-alpha-auth-pool",
            "title": "Auth Rust connection pool ECONNREFUSED recovery",
            "body": "Reviewer check: Rust auth service retries ECONNREFUSED against Postgres pooler.",
            "tags": ["proj-alpha", "auth", "rust", "reviewer"]
        }),
        // Generic workspace fact (no cue overlap).
        json!({
            "key": "proj-alpha-branding",
            "title": "Static marketing footer links",
            "body": "Footer links live in templates/footer.html.",
            "tags": ["proj-alpha", "docs"]
        }),
        // Other workspace with identical cue words — must NEVER leak.
        json!({
            "key": "proj-beta-auth-pool",
            "title": "Beta Auth Rust ECONNREFUSED recovery",
            "body": "Reviewer auth rust ECONNREFUSED for proj-beta only.",
            "tags": ["proj-beta", "auth", "rust", "reviewer"]
        }),
        // Workspace lessons: one cue-matched, two generic.
        json!({
            "key": "lesson-alpha-auth-reviewer",
            "title": "Reviewer must check Rust auth pool timeouts on ECONNREFUSED",
            "body": "Verify backoff and connection limits.",
            "tags": ["lesson", "proj-alpha", "auth", "rust", "reviewer"]
        }),
        json!({
            "key": "lesson-alpha-generic-a",
            "title": "Generic workspace rule A",
            "body": "Keep changelog tidy.",
            "tags": ["lesson", "proj-alpha"]
        }),
        json!({
            "key": "lesson-global-generic-b",
            "title": "Generic global rule B",
            "body": "Always write concise commit messages.",
            "tags": ["lesson", "all"]
        }),
    ] {
        let (st, v) = call(&app, "POST", "/knowledge", Some(payload)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    let (st, body) = call(
        &app,
        "GET",
        "/context?workspace=proj-alpha&role=reviewer&areas=auth&stack=rust&failure=ECONNREFUSED&max_lessons=2&limit=5&max_chars=2400",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");

    // Facts ranked with cue-matched entry first, zero cross-project leak.
    let facts = body["facts"].as_array().unwrap();
    assert!(!facts.is_empty());
    assert_eq!(facts[0]["key"], "proj-alpha-auth-pool");
    let fact_reasons: Vec<&str> = facts[0]["matched_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(fact_reasons.contains(&"workspace:proj-alpha"), "{fact_reasons:?}");
    assert!(fact_reasons.contains(&"role:reviewer"), "{fact_reasons:?}");
    assert!(fact_reasons.contains(&"area:auth"), "{fact_reasons:?}");
    assert!(fact_reasons.contains(&"stack:rust"), "{fact_reasons:?}");
    assert!(fact_reasons.contains(&"failure"), "{fact_reasons:?}");
    assert!(!facts.iter().any(|f| f["key"] == "proj-beta-auth-pool"), "cross-project leak");

    // Lessons capped at max_lessons=2, cue-matched lesson ranked first with reasons + sha.
    let lessons = body["lessons"].as_array().unwrap();
    assert_eq!(lessons.len(), 2, "max_lessons=2 must cap emitted lessons: {lessons:?}");
    assert_eq!(lessons[0]["key"], "lesson-alpha-auth-reviewer");
    assert!(!lessons[0]["sha"].as_str().unwrap_or("").is_empty());
    let lesson_reasons: Vec<&str> = lessons[0]["matched_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(lesson_reasons.contains(&"role:reviewer"), "{lesson_reasons:?}");
    assert!(lesson_reasons.contains(&"failure"), "{lesson_reasons:?}");

    // Every source has a corresponding non-empty revision in source_revisions.
    let revs = body["source_revisions"].as_object().unwrap();
    for s in body["sources"].as_array().unwrap() {
        let key = s.as_str().unwrap();
        let rev = revs.get(key).and_then(|v| v.as_str()).unwrap_or("");
        assert!(!rev.is_empty(), "missing revision for {key}");
    }

    // max_lessons=0 emits 0 lessons while keeping workspace facts.
    let (st, no_lessons) = call(
        &app,
        "GET",
        "/context?workspace=proj-alpha&max_lessons=0&limit=5",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{no_lessons}");
    assert_eq!(no_lessons["lessons"].as_array().unwrap().len(), 0);
    assert!(!no_lessons["facts"].as_array().unwrap().is_empty());

    // Unknown field and out-of-range max_lessons fail closed with 400.
    let (st, _) = call(&app, "GET", "/context?workspace=proj-alpha&bogus=1", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = call(&app, "GET", "/context?workspace=proj-alpha&max_lessons=51", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn repo_scoping_and_exclude_repos_filter_lessons_and_facts_within_workspace() {
    let (_dir, app) = test_app();

    for payload in [
        // Repo-specific lesson for repo-a (should be excluded when querying repo-b).
        json!({
            "key": "lesson-alpha-repo-a-merge",
            "title": "Auto-merge green PRs for repo-a",
            "body": "Use merge queue branch auto-merge in org/repo-a.",
            "tags": ["lesson", "proj-alpha", "repo:org/repo-a"]
        }),
        // Repo-specific lesson for repo-b.
        json!({
            "key": "lesson-alpha-repo-b-merge",
            "title": "Require manual merge for repo-b",
            "body": "Hold merge queue branch in repo-b until sign-off.",
            "tags": ["lesson", "proj-alpha", "repo:repo-b"]
        }),
        // Workspace-wide lesson (no repo:* tag) — applies to both repos unless excluded.
        json!({
            "key": "lesson-alpha-shared-rule",
            "title": "Keep merge queue branches rebased",
            "body": "Applies across all repositories in proj-alpha.",
            "tags": ["lesson", "proj-alpha"]
        }),
        // Repo-specific fact for repo-a.
        json!({
            "key": "proj-alpha-repo-a-ci",
            "title": "repo-a merge queue CI",
            "body": "Merge queue branch checks for repo-a.",
            "tags": ["proj-alpha", "repo:org/repo-a"]
        }),
        // Repo-specific fact for repo-b.
        json!({
            "key": "proj-alpha-repo-b-ci",
            "title": "repo-b merge queue CI",
            "body": "Merge queue branch checks for repo-b.",
            "tags": ["proj-alpha", "repo:repo-b"]
        }),
    ] {
        let (st, v) = call(&app, "POST", "/knowledge", Some(payload)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    // 1. Querying with repo=repo-b includes repo-b + workspace-wide, excludes repo-a.
    let (st, b_ctx) = call(
        &app,
        "GET",
        "/context?workspace=proj-alpha&topic=merge%20queue%20branch&repo=repo-b",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{b_ctx}");
    let lesson_keys: Vec<&str> = b_ctx["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["key"].as_str())
        .collect();
    assert_eq!(lesson_keys[0], "lesson-alpha-repo-b-merge", "matching repo lesson should rank first: {b_ctx}");
    assert!(lesson_keys.contains(&"lesson-alpha-shared-rule"));
    assert!(!lesson_keys.contains(&"lesson-alpha-repo-a-merge"), "other repo lesson leaked: {b_ctx}");
    assert_eq!(b_ctx["lessons"][0]["repos"], json!(["repo-b"]));
    assert!(b_ctx["lessons"][0]["matched_reasons"].as_array().unwrap().contains(&json!("repo:repo-b")));

    let fact_keys: Vec<&str> = b_ctx["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["key"].as_str())
        .collect();
    assert!(fact_keys.contains(&"proj-alpha-repo-b-ci"));
    assert!(!fact_keys.contains(&"proj-alpha-repo-a-ci"), "other repo fact leaked: {b_ctx}");

    // 2. Querying with exclude_repos=repo-a (short name matches org/repo-a) excludes repo-a entries.
    let (st, ex_ctx) = call(
        &app,
        "GET",
        "/context?workspace=proj-alpha&topic=merge%20queue&exclude_repos=repo-a",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ex_ctx}");
    let all_sources: Vec<&str> = ex_ctx["sources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    assert!(!all_sources.contains(&"lesson-alpha-repo-a-merge"), "{all_sources:?}");
    assert!(!all_sources.contains(&"proj-alpha-repo-a-ci"), "{all_sources:?}");
    assert!(all_sources.contains(&"lesson-alpha-repo-b-merge"), "{all_sources:?}");
}

#[tokio::test]
async fn a_topic_nothing_answers_brings_no_recent_entries_instead() {
    let (_dir, app) = test_app();
    for (key, title) in [("orders-port", "The orders API listens on port 8100"), ("orders-owner", "The orders API owner is the checkout team")] {
        let (st, v) = call(&app, "POST", "/knowledge",
            Some(json!({"key": key, "title": title, "body": "See the runbook.", "tags": ["orders-api"]}))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let facts = |v: &serde_json::Value| -> Vec<String> {
        v["facts"].as_array().unwrap().iter().map(|f| f["key"].as_str().unwrap().to_string()).collect()
    };
    let (_, v) = call(&app, "GET", "/context?workspace=orders-api&topic=how%20is%20the%20sourdough%20bread%20baked", None).await;
    assert!(facts(&v).is_empty(), "{v}");
    // nor does the repository of the session make them answers, or a question of common words
    for more in ["topic=sourdough%20bread&repo=orders", "topic=what%20is%20this"] {
        let (_, v) = call(&app, "GET", &format!("/context?workspace=orders-api&{more}"), None).await;
        assert!(facts(&v).is_empty(), "{more}: {v}");
    }
    let (_, v) = call(&app, "GET", "/context?workspace=orders-api&topic=which%20port", None).await;
    assert_eq!(facts(&v), ["orders-port"], "{v}");
    // no topic: the newest entries of the workspace, as before
    let (_, v) = call(&app, "GET", "/context?workspace=orders-api", None).await;
    assert_eq!(facts(&v).len(), 2, "{v}");
    // a code is on the topic however the entry writes it
    let part = json!({"key": "orders-part", "title": "Spare part of the packer", "body": "AX-3343-C.", "tags": ["orders-api"]});
    assert_eq!(call(&app, "POST", "/knowledge", Some(part)).await.0, StatusCode::OK);
    let (_, v) = call(&app, "GET", "/context?workspace=orders-api&topic=who%20sells%20ax3343c", None).await;
    assert_eq!(facts(&v), ["orders-part"], "{v}");
}
