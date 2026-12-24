/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A query that names an entry's key or its whole title is a lookup: that
//! entry comes first, whatever the scores say. No model needed.

use crate::api_tests::{app_with_tmp, call};
use crate::exact_match;
use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

async fn add(app: &Router, key: &str, title: &str, body: &str, tags: &[&str]) {
    let entry = json!({"key": key, "title": title, "body": body, "tags": tags});
    let (status, v) = call(app, "POST", "/knowledge", Some(entry)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

async fn keys(app: &Router, query: &str) -> Vec<String> {
    let (status, v) = call(app, "GET", &format!("/search?{query}"), None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let hits = v["hits"].as_array().unwrap();
    hits.iter()
        .map(|h: &Value| h["key"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_key_wins_over_a_title_and_case_matters_only_for_keys() {
    let all = [("alpha-notes", "Beta"), ("beta", "Alpha notes")];
    assert_eq!(
        exact_match("beta", all.into_iter()),
        Some(1),
        "the key beta, not the title Beta"
    );
    assert_eq!(
        exact_match("  ALPHA NOTES ", all.into_iter()),
        Some(1),
        "a title, case and spaces aside"
    );
    assert_eq!(
        exact_match("alpha", all.into_iter()),
        None,
        "a part of a title is not a lookup"
    );
    assert_eq!(exact_match("   ", all.into_iter()), None);
}

#[tokio::test]
async fn the_entry_a_query_names_comes_first() {
    let (app, _data, _idx) = app_with_tmp();
    add(
        &app,
        "bus-streams",
        "Bus streams",
        "Retention of the bus.",
        &["bus"],
    )
    .await;
    // says the other entry's key and title over and over, so it outscores it on words
    let noisy = "bus-streams bus streams bus streams: consumers of bus-streams read bus streams.";
    add(
        &app,
        "bus-consumers",
        "Consumers of the bus streams",
        noisy,
        &["consumers"],
    )
    .await;
    add(
        &app,
        "card-box",
        "Payment box",
        "Runs the card terminal.",
        &["hardware"],
    )
    .await;

    assert_eq!(keys(&app, "q=bus-streams").await[0], "bus-streams");
    assert_eq!(
        keys(&app, "q=bus%20streams").await[0],
        "bus-streams",
        "the whole title"
    );
    assert_eq!(
        keys(&app, "q=Bus%20Streams&semantic=false").await[0],
        "bus-streams"
    );
    assert_eq!(keys(&app, "q=card-box&limit=1").await, ["card-box"]);
    // a filter the named entry does not pass keeps it out
    let filtered = keys(&app, "q=bus-streams&tag=consumers").await;
    assert!(
        !filtered.contains(&"bus-streams".to_string()),
        "{filtered:?}"
    );
    // words that only share a title's start are a search, not a lookup
    assert_eq!(keys(&app, "q=bus").await.len(), 2);
}

#[tokio::test]
async fn a_code_in_another_spelling_finds_its_entry() {
    let (app, _data, _idx) = app_with_tmp();
    add(&app, "pump-parts", "Spare parts of the pump", "It takes AX-3343-C.", &[]).await;
    for n in 0..6 {
        add(&app, &format!("pump-{n}"), &format!("Pump room {n}"), "Which part goes where is on the wall.", &[]).await;
    }
    let ask = "q=which+pump+takes+part+ax3343c";
    let (_, v) = call(&app, "GET", &format!("/search?{ask}"), None).await;
    assert_eq!((&v["hits"][0]["key"], &v["codes"]), (&json!("pump-parts"), &json!(["ax3343c"])), "{v}");
    // on a switch of its own, and a search by words alone is asked as it stands
    for plain in ["features=strength,unknown", "semantic=false"] {
        let (_, v) = call(&app, "GET", &format!("/search?{ask}&{plain}"), None).await;
        assert_eq!(v["codes"], Value::Null, "{plain}: {v}");
    }
    let (_, v) = call(&app, "GET", "/search?q=which+pump+takes+part+ax3399c&weak=false", None).await;
    assert_eq!((&v["codes"], &v["verdict"], &v["unknown"]), (&Value::Null, &json!("near"), &json!(["ax3399c"])), "{v}");
}
