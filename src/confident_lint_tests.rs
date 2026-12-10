/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! `GET /confident/lint` over a fixture base, through the real router.

use super::project_of;
use crate::api_tests::{app_with_tmp, call};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::util::ServiceExt;

/// A lesson written from `workspace`, which lands in its commit trailer.
async fn learn(app: &Router, workspace: &str, key: &str, tags: &[&str]) {
    let body = json!({"key": key, "title": format!("Lesson {key}"), "body": "work this way", "tags": tags});
    let req = Request::builder()
        .method("POST")
        .uri("/knowledge")
        .header("content-type", "application/json")
        .header("x-kyb-workspace", workspace)
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "{key}");
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|f| f["key"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn lint_names_the_hidden_and_the_retired_still_shown() {
    let (app, _data, _idx) = app_with_tmp();
    learn(
        &app,
        "orders-api/web",
        "lesson-everywhere",
        &["lesson", "all"],
    )
    .await;
    learn(
        &app,
        "billing-ui",
        "lesson-orders",
        &["lesson", "orders-api"],
    )
    .await;
    // scoped to a project nobody works in: no brief shows it
    learn(
        &app,
        "billing-ui",
        "lesson-old-name",
        &["lesson", "orders-service"],
    )
    .await;
    // retired, but the lesson tag stayed: every brief still shows it
    learn(
        &app,
        "billing-ui",
        "lesson-folded",
        &["lesson", "lesson-retired", "all"],
    )
    .await;
    // retired properly: not a lesson any more, so not counted
    learn(&app, "billing-ui", "lesson-gone", &["lesson-retired"]).await;

    let (st, v) = call(&app, "GET", "/confident/lint", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["workspaces"], json!(["billing-ui", "orders-api"]));
    assert_eq!(v["lessons"], 4);
    assert_eq!(keys(&v["unreachable"]), ["lesson-old-name"]);
    assert_eq!(keys(&v["retired_visible"]), ["lesson-folded"]);
    assert_eq!(v["ok"], false);

    // what the lint claims is what a brief does
    let (_, brief) = call(&app, "GET", "/brief?workspace=orders-api", None).await;
    let shown = keys(&brief["lessons"]["items"]);
    assert!(shown.contains(&"lesson-folded"), "{shown:?}");
    assert!(
        !shown.contains(&"lesson-old-name") && !shown.contains(&"lesson-gone"),
        "{shown:?}"
    );
}

#[tokio::test]
async fn a_clean_base_lints_ok() {
    let (app, _data, _idx) = app_with_tmp();
    learn(
        &app,
        "orders-api",
        "lesson-orders",
        &["lesson", "orders-api", "deploys"],
    )
    .await;
    let (_, v) = call(&app, "GET", "/confident/lint", None).await;
    assert_eq!(
        (v["lessons"].clone(), v["ok"].clone()),
        (json!(1), json!(true)),
        "{v}"
    );
}

/// A lesson names what enforces it; brief says which lessons are enforced, a
/// rewording keeps the enforcement, and the lint finds one whose hook is gone.
#[tokio::test]
async fn brief_and_lint_tell_enforced_lessons_from_advice() {
    let (app, _data, _idx) = app_with_tmp();
    let add = |body: Value| call(&app, "POST", "/knowledge", Some(body));
    let hook = json!({"key": "hook-no-web-merge", "title": "A hook refuses gh pr merge",
                      "body": "Installed in the agents' settings; blocks the command.", "tags": ["hooks"]});
    assert_eq!(add(hook).await.0, StatusCode::OK);
    let lesson = |body: &str, enforced: Option<Value>| {
        let mut v = json!({"key": "lesson-merge-locally", "title": "Merge pull requests locally",
                           "body": body, "tags": ["lesson", "all"]});
        if let Some(e) = enforced {
            v["enforced_by"] = e;
        }
        v
    };
    let enforced = json!(["hook-no-web-merge", "check-merge-author"]);
    let (st, v) = add(lesson("Never with the web button.", Some(enforced.clone()))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    learn(&app, "orders-api", "lesson-advice", &["lesson", "all"]).await;

    let (_, brief) = call(&app, "GET", "/brief?workspace=orders-api", None).await;
    let rows = brief["lessons"]["items"].as_array().unwrap();
    let of = |k: &str| rows.iter().find(|r| r["key"] == k).unwrap()["enforced_by"].clone();
    assert_eq!(of("lesson-merge-locally"), enforced, "{brief}");
    assert_eq!(of("lesson-advice"), json!([]));
    assert_eq!(brief["lessons"]["enforced"], 1);

    // a rewording that does not name enforcement keeps it; [] clears it
    add(lesson("Never with the web button or gh pr merge.", None)).await;
    let (_, e) = call(&app, "GET", "/knowledge/lesson-merge-locally", None).await;
    assert_eq!(e["enforced_by"], enforced, "{e}");

    // one of the two was never written down
    let (_, v) = call(&app, "GET", "/confident/lint", None).await;
    assert_eq!(v["enforced"], 1);
    let missing = &v["enforcement_missing"];
    assert_eq!(missing[0]["key"], "lesson-merge-locally", "{v}");
    assert_eq!(missing[0]["missing"], json!(["check-merge-author"]));
    assert_eq!(v["ok"], false);

    add(lesson("Never with the web button.", Some(json!([])))).await;
    let (_, e) = call(&app, "GET", "/knowledge/lesson-merge-locally", None).await;
    assert!(e.get("enforced_by").is_none(), "{e}");
    let (_, v) = call(&app, "GET", "/confident/lint", None).await;
    assert_eq!(
        (v["enforced"].clone(), v["ok"].clone()),
        (json!(0), json!(true)),
        "{v}"
    );
}

#[test]
fn a_workspace_names_its_project_by_the_first_part() {
    assert_eq!(project_of("kyb/ui").as_deref(), Some("kyb"));
    assert_eq!(project_of(" Orders-API ").as_deref(), Some("orders-api"));
    assert_eq!(project_of(""), None);
    assert_eq!(project_of("/abs"), None);
}
