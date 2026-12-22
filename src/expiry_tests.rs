/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::parse;
use crate::api_tests::{app_with_tmp, call};
use axum::http::StatusCode;
use axum::Router;
use chrono::{DateTime, Utc};
use rstest::rstest;
use serde_json::{json, Value};

#[rstest]
#[case("90m", "2026-05-01T13:30:00Z")]
#[case("12h", "2026-05-02T00:00:00Z")]
#[case("30d", "2026-05-31T12:00:00Z")]
#[case("2026-05-01", "2026-05-02T00:00:00Z")] // a day holds through its end
#[case("2026-05-01T14:00:00+01:00", "2026-05-01T13:00:00Z")]
#[case("2026-05-01T12:00:00.5Z", "2026-05-01T12:00:01Z")] // never earlier than said
#[case("", "")]
fn a_term_is_stored_as_one_instant(#[case] raw: &str, #[case] stored: &str) {
    let now: DateTime<Utc> = "2026-05-01T12:00:00Z".parse().unwrap();
    assert_eq!(parse(raw, now).unwrap(), stored);
}

#[rstest]
#[case("2026-04-30")]
#[case("0d")]
#[case("-3h")]
#[case("2026-05-01T12:00:00Z")]
#[case("soon")]
#[case("30")]
#[case("2026-02-30")]
#[case("99999999999d")]
#[case("-100000000000000s")]
fn a_term_that_is_past_or_unreadable_is_refused(#[case] raw: &str) {
    let now: DateTime<Utc> = "2026-05-01T12:00:00Z".parse().unwrap();
    assert!(parse(raw, now).is_err(), "{raw}");
}

async fn write(app: &Router, key: &str, body: &str, more: Value) -> Value {
    let mut v = json!({"key": key, "title": format!("{key} override"), "body": body, "tags": ["orders-api"]});
    v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let (status, reply) = call(app, "POST", "/knowledge", Some(v)).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

async fn found(app: &Router, uri: &str) -> Vec<String> {
    let (status, v) = call(app, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    v["hits"].as_array().unwrap().iter().map(|h| h["key"].as_str().unwrap().to_string()).collect()
}

/// Past its term an entry leaves every answer about the present, with no write and no
/// restart in between, and stays wherever the past is asked about.
#[tokio::test]
async fn an_expired_entry_leaves_the_present_and_stays_in_the_past() {
    let (app, _data, _idx) = app_with_tmp();
    write(&app, "limit-lasting", "The request limit is 100 a second.", json!({})).await;
    write(&app, "limit-short", "During the sale the request limit is 900 a second.", json!({"expires": "2s"})).await;
    let held = Utc::now().to_rfc3339().replace('+', "%2B");
    let current = [
        "/search?q=request%20limit",
        "/search?q=",
        "/search?q=limit-short",
        "/search?q=&tag=orders-api",
        "/search?q=request%20limit&kind=knowledge",
    ];
    for uri in current {
        assert!(found(&app, uri).await.contains(&"limit-short".to_string()), "{uri}");
    }
    // the term is rounded up to a whole second
    tokio::time::sleep(std::time::Duration::from_millis(3100)).await;

    for uri in current {
        let keys = found(&app, uri).await;
        assert!(!keys.contains(&"limit-short".to_string()), "{uri}: {keys:?}");
    }
    for uri in ["/brief", "/context?workspace=orders-api&topic=request%20limit"] {
        let (_, v) = call(&app, "GET", uri, None).await;
        let text = v.to_string();
        assert!(!text.contains("limit-short") && text.contains("limit-lasting"), "{uri}: {text}");
    }
    let (_, v) = call(&app, "GET", "/knowledge/limit-short", None).await;
    assert_eq!((&v["expired"], v["body"].is_string()), (&json!(true), true), "{v}");
    let (_, v) = call(&app, "GET", "/search?q=request%20limit&expired=true", None).await;
    let hit = v["hits"].as_array().unwrap().iter().find(|h| h["key"] == "limit-short").unwrap().clone();
    assert_eq!(hit["expired"], true, "{hit}");
    assert_eq!(found(&app, "/search?q=sale&history=true").await, ["limit-short"]);
    assert_eq!(found(&app, &format!("/search?q=sale&as_of={held}")).await, ["limit-short"]);
    // the last moment that can be asked about is judged by the same term
    assert!(found(&app, "/search?q=sale&as_of=2999-01-01").await.is_empty());
    let (_, v) = call(&app, "POST", "/reindex", None).await;
    assert_eq!(v["ok"], true);
    assert!(found(&app, "/search?q=sale").await.is_empty(), "a rebuilt index knows the term");
}

/// Old versions with a past term do not count: only a live entry makes a search look for them.
#[test]
fn only_a_live_expired_entry_counts() {
    let dir = tempfile::tempdir().unwrap();
    let index = crate::index::SearchIndex::open_or_create(dir.path()).unwrap();
    let mut w = index.writer().unwrap();
    let mut e = crate::model::Entry { key: "limit".into(), title: "Limit".into(), ..Default::default() };
    e.expires = "2001-01-01T00:00:00Z".into();
    index.upsert_head(&mut w, &e, "a1", 1).unwrap();
    index.commit_and_reload(&mut w).unwrap();
    assert!(index.some_expired());
    e.expires = String::new();
    index.upsert_head(&mut w, &e, "b2", 2).unwrap();
    index.commit_and_reload(&mut w).unwrap();
    assert!(!index.some_expired());
}

/// Rewording keeps a term that still runs, an empty one clears it, and a write to an
/// expired entry brings it back for good and says so.
#[tokio::test]
async fn a_rewrite_keeps_a_running_term_and_drops_a_past_one() {
    let (app, _data, _idx) = app_with_tmp();
    let term = || async { call(&app, "GET", "/knowledge/window", None).await.1["expires"].clone() };
    write(&app, "window", "Writes are frozen.", json!({"expires": "2999-01-01"})).await;
    write(&app, "window", "Writes are frozen for the migration.", json!({})).await;
    assert_eq!(term().await, "2999-01-02T00:00:00Z");
    write(&app, "window", "Writes are frozen for the migration.", json!({"expires": ""})).await;
    assert_eq!(term().await, Value::Null);

    write(&app, "window", "Writes are frozen.", json!({"expires": "1s"})).await;
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    let reply = write(&app, "window", "Writes are frozen again.", json!({})).await;
    assert!(reply["warnings"].to_string().contains("expired"), "{reply}");
    assert_eq!(term().await, Value::Null);
    assert_eq!(found(&app, "/search?q=frozen").await, ["window"]);

    let past = json!({"key": "window", "title": "t", "body": "b", "expires": "2001-01-01"});
    assert_eq!(call(&app, "POST", "/knowledge", Some(past)).await.0, StatusCode::BAD_REQUEST);
}
