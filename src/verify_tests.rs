/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Receipts through the real router: a check vouches for the version it
//! names, and for nothing written after it.

use crate::api_tests::{app_with_tmp, call};
use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

async fn write(app: &Router, key: &str, body: &str) -> Value {
    let entry = json!({"key": key, "title": "Orders API runs on two hosts", "body": body, "tags": ["orders-api"]});
    let (st, v) = call(app, "POST", "/knowledge", Some(entry)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

async fn verify(app: &Router, body: Value) -> (StatusCode, Value) {
    call(app, "POST", "/verify", Some(body)).await
}

async fn status_of(app: &Router, key: &str) -> Value {
    call(app, "GET", &format!("/knowledge/{key}"), None).await.1["verification"].clone()
}

#[tokio::test]
async fn a_check_holds_until_the_entry_changes() {
    let (app, _data, _idx) = app_with_tmp();
    let first = write(
        &app,
        "orders-api-hosts",
        "Both hosts run it behind the proxy.",
    )
    .await;
    let unchecked = status_of(&app, "orders-api-hosts").await;
    assert_eq!(unchecked["status"], "unchecked");
    assert_eq!(
        unchecked["sha"], first["sha"],
        "the read names the version a check would"
    );

    let how = "Ran `curl -s orders-a:8080/health` and the same on orders-b: both returned ok.";
    let (st, v) = verify(
        &app,
        json!({"key": "orders-api-hosts", "how": how, "sha": first["sha"]}),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["verification"]["status"], "verified");

    let now = status_of(&app, "orders-api-hosts").await;
    assert_eq!(
        (now["status"].clone(), now["checked_sha"].clone()),
        (json!("verified"), first["sha"].clone())
    );
    assert_eq!(now["how"], how);
    let (_, hits) = call(&app, "GET", "/search?q=proxy", None).await;
    assert_eq!(hits["hits"][0]["verification"], "verified", "{hits}");

    // someone edits it: the check is about the old text now
    let second = write(
        &app,
        "orders-api-hosts",
        "Three hosts run it behind the proxy.",
    )
    .await;
    let stale = status_of(&app, "orders-api-hosts").await;
    assert_eq!(stale["status"], "stale", "{stale}");
    assert_eq!(stale["checked_sha"], first["sha"]);
    assert_eq!(stale["sha"], second["sha"]);
    let (_, hits) = call(&app, "GET", "/search?q=proxy", None).await;
    assert_eq!(hits["hits"][0]["verification"], "stale");
    let (_, brief) = call(&app, "GET", "/brief", None).await;
    assert_eq!(
        brief["changed"]["items"][0]["verification"], "stale",
        "{brief}"
    );

    // a check of the first version cannot vouch for the second
    let (st, v) = verify(
        &app,
        json!({"key": "orders-api-hosts", "how": how, "sha": first["sha"]}),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["head"], second["sha"]);
    assert_eq!(
        status_of(&app, "orders-api-hosts").await["status"],
        "stale",
        "a refused check records nothing"
    );

    // a past version read with ?at= carries no status: the receipt is about the newest
    let past = format!(
        "/knowledge/orders-api-hosts?at={}",
        first["sha"].as_str().unwrap()
    );
    assert!(call(&app, "GET", &past, None)
        .await
        .1
        .get("verification")
        .is_none());

    // checked again, without naming the version: it is the newest one
    let (st, _) = verify(
        &app,
        json!({"key": "orders-api-hosts", "how": "Read the proxy config on all three."}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, v) = call(
        &app,
        "GET",
        "/knowledge/orders-api-hosts/verification",
        None,
    )
    .await;
    assert_eq!(
        (v["status"].clone(), v["checked_sha"].clone()),
        (json!("verified"), second["sha"].clone()),
        "{v}"
    );
}

#[tokio::test]
async fn a_receipt_must_say_how_and_name_a_live_entry() {
    let (app, _data, _idx) = app_with_tmp();
    write(&app, "orders-api-hosts", "Both hosts.").await;
    let cases = [
        (
            json!({"key": "orders-api-hosts", "how": "   "}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "orders-api-hosts", "how": "checked", "sha": "main"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "orders-api-hosts", "how": "Проверил"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "orders-api-hosts", "how": "x".repeat(2001)}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "Not A Key", "how": "checked"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"key": "never-written", "how": "checked"}),
            StatusCode::NOT_FOUND,
        ),
    ];
    for (body, want) in cases {
        let (st, v) = verify(&app, body.clone()).await;
        assert_eq!(st, want, "{body}: {v}");
    }
    assert_eq!(
        status_of(&app, "orders-api-hosts").await["status"],
        "unchecked"
    );
    let (st, _) = call(&app, "GET", "/knowledge/never-written/verification", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}
