/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! `POST /confident/retire` and the retired-lesson warning on learn, through
//! the real router.

use crate::api_tests::{app_with_tmp, call};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::util::ServiceExt;

/// A lesson written from `workspace`, so that project is known to the base.
async fn learn(app: &Router, workspace: &str, key: &str, tags: &[&str]) -> Value {
    let body = json!({"key": key, "title": format!("Lesson {key}"),
                      "body": format!("The rule of {key}."), "tags": tags});
    let req = Request::builder()
        .method("POST")
        .uri("/knowledge")
        .header("content-type", "application/json")
        .header("x-kyb-workspace", workspace)
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "{key}");
    serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

async fn retire(app: &Router, body: Value) -> (StatusCode, Value) {
    call(app, "POST", "/confident/retire", Some(body)).await
}

async fn get(app: &Router, key: &str) -> Value {
    call(app, "GET", &format!("/knowledge/{key}"), None).await.1
}

#[tokio::test]
async fn merging_retires_the_lesson_in_one_write() {
    let (app, _data, _idx) = app_with_tmp();
    let tags = ["lesson", "orders-api", "deploys"];
    learn(&app, "orders-api", "lesson-orders-deploy-window", &tags).await;
    learn(
        &app,
        "orders-api",
        "lesson-deploy-rules",
        &["lesson", "all"],
    )
    .await;

    let why = "both said the same about deploy windows";
    let into =
        json!({"key": "lesson-orders-deploy-window", "into": "lesson-deploy-rules", "why": why});
    let (st, v) = retire(&app, into).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        (v["retired"].clone(), v["target"].clone()),
        (json!("merged"), json!("lesson-deploy-rules"))
    );

    let e = get(&app, "lesson-orders-deploy-window").await;
    assert_eq!(
        e["title"],
        "[merged into lesson-deploy-rules] Lesson lesson-orders-deploy-window"
    );
    // the scope goes with the lesson tag; a topic tag stays
    assert_eq!(e["tags"], json!(["deploys", "lesson-retired"]));
    let body = e["body"].as_str().unwrap();
    assert!(body.starts_with("Merged on "), "{body}");
    assert!(
        body.contains("into [[lesson-deploy-rules]]") && body.contains(why),
        "{body}"
    );
    assert!(
        body.ends_with("--- original lesson ---\nThe rule of lesson-orders-deploy-window."),
        "{body}"
    );

    // no brief shows it, and the lint finds nothing left to fix
    let (_, brief) = call(&app, "GET", "/brief?workspace=orders-api", None).await;
    let shown: Vec<&str> = brief["lessons"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["key"].as_str().unwrap())
        .collect();
    assert_eq!(shown, ["lesson-deploy-rules"]);
    let (_, lint) = call(&app, "GET", "/confident/lint", None).await;
    assert_eq!(lint["ok"], true, "{lint}");

    // a new lesson close to the retired one is told about it, and why
    let v = learn(
        &app,
        "orders-api",
        "lesson-orders-deploy-windows",
        &["lesson", "orders-api"],
    )
    .await;
    let named = &v["retired_similar"][0];
    assert_eq!(named["key"], "lesson-orders-deploy-window", "{v}");
    assert!(
        named["why"].as_str().unwrap().starts_with("Merged on "),
        "{v}"
    );
    assert!(v["retired_hint"].is_string(), "{v}");
}

#[tokio::test]
async fn withdrawing_points_at_what_replaced_it() {
    let (app, _data, _idx) = app_with_tmp();
    learn(
        &app,
        "orders-api",
        "lesson-use-node-seven",
        &["lesson", "orders-api"],
    )
    .await;
    learn(&app, "orders-api", "orders-api-hosts", &["hosts"]).await;
    let by = json!({"key": "lesson-use-node-seven", "withdrawn_by": "orders-api-hosts"});
    let (st, v) = retire(&app, by).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let e = get(&app, "lesson-use-node-seven").await;
    assert_eq!(e["title"], "[withdrawn] Lesson lesson-use-node-seven");
    assert_eq!(e["tags"], json!(["lesson-retired"]));
    let body = e["body"].as_str().unwrap();
    assert!(
        body.starts_with("Withdrawn on ")
            && body.contains("superseded by [[orders-api-hosts]]. Kept"),
        "{body}"
    );
}

#[tokio::test]
async fn a_retirement_that_cannot_be_right_is_refused() {
    let (app, _data, _idx) = app_with_tmp();
    learn(&app, "orders-api", "lesson-a", &["lesson", "all"]).await;
    learn(&app, "orders-api", "lesson-b", &["lesson", "all"]).await;
    learn(&app, "orders-api", "orders-api-hosts", &["hosts"]).await;
    // a task tagged lesson is not a lesson: brief and lint only count knowledge
    let task = json!({"key": "task-lesson-tagged", "title": "A task", "status": "open",
                      "body": "b", "tags": ["lesson", "all"]});
    assert_eq!(
        call(&app, "POST", "/tasks", Some(task)).await.0,
        StatusCode::OK
    );
    let cases = [
        (json!({"key": "lesson-a"}), StatusCode::BAD_REQUEST),
        (
            json!({"key": "lesson-a", "into": "../README"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "lesson-a", "withdrawn_by": "Bad Key"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "lesson-a", "into": "task-lesson-tagged"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "lesson-a", "into": "lesson-b", "withdrawn_by": "orders-api-hosts"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "lesson-a", "into": "lesson-a"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "orders-api-hosts", "into": "lesson-a"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "lesson-a", "into": "orders-api-hosts"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "lesson-missing", "into": "lesson-b"}),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({"key": "lesson-a", "withdrawn_by": "nothing-here"}),
            StatusCode::NOT_FOUND,
        ),
    ];
    for (body, want) in cases {
        let (st, v) = retire(&app, body.clone()).await;
        assert_eq!(st, want, "{body}: {v}");
    }
    assert_eq!(
        get(&app, "lesson-a").await["title"],
        "Lesson lesson-a",
        "a refused retirement writes nothing"
    );

    let ok = json!({"key": "lesson-a", "into": "lesson-b"});
    assert_eq!(retire(&app, ok.clone()).await.0, StatusCode::OK);
    assert_eq!(
        retire(&app, ok).await.0,
        StatusCode::CONFLICT,
        "already retired"
    );
    // and nothing can be folded into a retired lesson
    let into_retired = json!({"key": "lesson-b", "into": "lesson-a"});
    assert_eq!(retire(&app, into_retired).await.0, StatusCode::BAD_REQUEST);
}
