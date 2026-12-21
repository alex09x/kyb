/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use crate::api_tests::{app_with_tmp, call, upsert_body};
use axum::http::StatusCode;
use serde_json::{json, Value};

/// The day something happened is not the day it was written down: it is stored, comes
/// back on a read and on a search hit, and outlives a rewording.
#[tokio::test]
async fn an_event_date_is_kept_apart_from_the_time_of_writing() {
    let (app, _data, _idx) = app_with_tmp();
    let write = |body: &str, date: Option<&str>| {
        let mut v = upsert_body("outage", body);
        if let Some(d) = date {
            v["event_date"] = json!(d);
        }
        v
    };
    let read = || async {
        let (_, got) = call(&app, "GET", "/knowledge/outage", None).await;
        let (_, found) = call(&app, "GET", "/search?q=broker", None).await;
        assert_eq!(got["event_date"], found["hits"][0]["event_date"], "{found}");
        assert_ne!(got["updated_at"], "2024-02-29");
        got["event_date"].clone()
    };

    // an entry without one looks as it always did
    call(
        &app,
        "POST",
        "/knowledge",
        Some(write("The broker died.", None)),
    )
    .await;
    assert_eq!(read().await, Value::Null);

    let (st, _) = call(
        &app,
        "POST",
        "/knowledge",
        Some(write("The broker died.", Some("2024-02-29"))),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(read().await, "2024-02-29");
    call(
        &app,
        "POST",
        "/knowledge",
        Some(write("The broker ran out of disk.", None)),
    )
    .await;
    assert_eq!(
        read().await,
        "2024-02-29",
        "rewording must not lose the date"
    );

    for bad in ["2023-02-29", "29.02.2024", "2024-2-9", "yesterday"] {
        let (st, v) = call(&app, "POST", "/knowledge", Some(write("x", Some(bad)))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}: {v}");
    }
    call(
        &app,
        "POST",
        "/knowledge",
        Some(write("The broker ran out of disk.", Some(""))),
    )
    .await;
    assert_eq!(read().await, Value::Null, "an empty date clears it");
}
