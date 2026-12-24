/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use crate::api_tests::{app_with_tmp, call};
use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

const OK: StatusCode = StatusCode::OK;
const CONFLICT: StatusCode = StatusCode::CONFLICT;

fn with(mut v: Value, more: Value) -> Value {
    v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    v
}

fn task() -> Value {
    json!({"key": "task-move", "title": "Move the relay", "body": "- [ ] copy", "priority": "high", "assignee": "ops",
        "knowledge": ["relay"], "refs": ["relay.toml"], "tags": ["relay"]})
}

fn report() -> Value {
    json!({"key": "inc-relay", "title": "The relay drops links", "service": "relay", "severity": "high", "body": "Root cause: unknown",
        "hosts": ["oak-a"], "detection": "nc -z oak-a 7001", "affected": [{"scope": "links", "from": "2026-12-01T00:00:00Z", "to": "2026-12-02T00:00:00Z"}]})
}

async fn post(app: &Router, path: &str, v: Value) -> (StatusCode, Value) {
    call(app, "POST", path, Some(v)).await
}

async fn versions(app: &Router, key: &str) -> usize {
    call(app, "GET", &format!("/knowledge/{key}/history"), None).await.1["versions"].as_array().unwrap().len()
}

/// Two agents read the same version. The second to write hears of the first, whose text stays.
#[tokio::test]
async fn a_rewrite_with_base_does_not_take_the_place_of_a_newer_version() {
    let (app, _data, _idx) = app_with_tmp();
    for (path, entry) in [("/tasks", task()), ("/incidents", report())] {
        let key = entry["key"].as_str().unwrap().to_string();
        let base = post(&app, path, entry.clone()).await.1["sha"].clone();
        let (status, said) = post(&app, path, with(entry.clone(), json!({"body": "The first was here.", "base": base}))).await;
        assert_eq!((status, &said["changed"], said.get("warnings")), (OK, &json!(true), None), "{said}");
        let head = said["sha"].clone();
        let late = with(entry.clone(), json!({"body": "The second was here.", "base": base}));
        let (status, said) = post(&app, path, late.clone()).await;
        assert_eq!((status, &said["head"]), (CONFLICT, &head), "{said}");
        assert!(said["diff"]["body"].to_string().contains("The first was here."), "{said}");
        assert_eq!(versions(&app, &key).await, 2);
        // the same request sent again is no conflict: what it says is there
        let (status, said) = post(&app, path, with(entry.clone(), json!({"body": "The first was here.", "base": base}))).await;
        assert_eq!((status, &said["changed"], &said["sha"]), (OK, &json!(false), &head), "{said}");
        assert_eq!(post(&app, path, with(late, json!({"base": head}))).await.0, OK);
        assert_eq!(post(&app, path, with(entry, json!({"body": "x", "base": "newest"}))).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(versions(&app, &key).await, 3);
    }
    let (status, said) = post(&app, "/tasks", with(task(), json!({"key": "task-new", "base": "0123456"}))).await;
    assert_eq!(status, CONFLICT, "there is no version to rewrite: {said}");
}

/// Without `base` it lands as before, and the answer says what went with the old version.
#[tokio::test]
async fn a_rewrite_without_base_says_what_it_replaced() {
    let (app, _data, _idx) = app_with_tmp();
    let (_, said) = post(&app, "/tasks", task()).await;
    assert_eq!(said.get("warnings"), None, "a new task replaces nothing: {said}");
    assert_eq!(post(&app, "/tasks", task()).await.1.get("warnings"), None, "nor does the same one");
    let (status, said) = post(&app, "/tasks", json!({"key": "task-move", "title": "Move the relay", "body": "- [x] copy"})).await;
    let told = said["warnings"].to_string();
    assert_eq!(status, OK);
    for says in ["'task-move' was there", "base", "kyb_edit", "refs [\\\"relay.toml\\\"]", "knowledge", "priority \\\"high\\\"", "assignee \\\"ops\\\""] {
        assert!(told.contains(says), "no {says} in {told}");
    }
    assert!(!told.contains("tags"), "left out, tags are kept: {told}");

    post(&app, "/incidents", report()).await;
    let short = json!({"key": "inc-relay", "title": "The relay drops links", "service": "relay", "severity": "high", "body": "Root cause: a full disk"});
    let told = post(&app, "/incidents", short).await.1["warnings"].to_string();
    assert!(told.contains("hosts") && told.contains("nc -z oak-a 7001") && told.contains("affected (1 windows)"), "{told}");
}

/// A closed task keeps its newest version as the base of a rewrite that opens it again.
#[tokio::test]
async fn a_closed_task_is_rewritten_from_its_last_version() {
    let (app, _data, _idx) = app_with_tmp();
    let first = post(&app, "/tasks", task()).await.1["sha"].clone();
    post(&app, "/tasks/task-move/resolve", json!({"resolution": "moved"})).await;
    let closed = call(&app, "GET", "/knowledge/task-move", None).await.1;
    assert_eq!(closed["archived"], true, "{closed}");
    assert_eq!(post(&app, "/tasks", with(task(), json!({"base": first, "body": "Again."}))).await.0, CONFLICT);
    let (status, said) = post(&app, "/tasks", with(task(), json!({"base": closed["sha"], "body": "Again."}))).await;
    assert_eq!(status, OK, "{said}");
    assert_eq!(call(&app, "GET", "/knowledge/task-move", None).await.1["status"], "open");
}

/// The answer to an update was lost and the agent sends it again.
#[tokio::test]
async fn a_repeated_update_of_a_fact_is_written_once() {
    let (app, _data, _idx) = app_with_tmp();
    let fact = json!({"key": "relay", "title": "The relay", "body": "Port 7001.", "tags": ["relay"], "origin": "untrusted"});
    let base = post(&app, "/knowledge", fact.clone()).await.1["sha"].clone();
    let update = json!({"key": "relay", "title": "The relay", "body": "Port 7002.", "mode": "update", "base": base});
    let made = post(&app, "/knowledge", update.clone()).await.1["sha"].clone();
    let (status, said) = post(&app, "/knowledge", update.clone()).await;
    assert_eq!((status, &said["changed"], &said["sha"]), (OK, &json!(false), &made), "{said}");
    assert_eq!(post(&app, "/knowledge", with(update.clone(), json!({"body": "Port 7003."}))).await.0, CONFLICT);
    assert_eq!(post(&app, "/knowledge", with(update.clone(), json!({"tags": ["other"]}))).await.0, CONFLICT, "other tags are another request");
    assert_eq!(versions(&app, "relay").await, 2);

    // later, when somebody else has written since
    let head = post(&app, "/knowledge", with(update.clone(), json!({"body": "Port 7004.", "base": made}))).await.1["sha"].clone();
    let (status, said) = post(&app, "/knowledge", update.clone()).await;
    assert_eq!((status, &said["already"], &said["sha"], &said["head"]), (OK, &json!(true), &made, &head), "{said}");

    // and when it was taken out since, the base does not hold what the writer sent, nor does the
    // next entry of that key
    call(&app, "DELETE", "/knowledge/relay", None).await;
    for _ in 0..2 {
        let (status, said) = post(&app, "/knowledge", update.clone()).await;
        assert_eq!((status, said.get("already")), (CONFLICT, None), "{said}");
        assert_eq!(post(&app, "/knowledge", fact.clone()).await.0, OK);
    }
}

/// What was retracted and written again is another entry, and a base that is none is refused as before.
#[tokio::test]
async fn a_repetition_is_looked_for_only_right_after_its_base() {
    let (app, _data, _idx) = app_with_tmp();
    let fact = |more: Value| with(json!({"key": "relay", "title": "The relay", "body": "Port 7001."}), more);
    let base = post(&app, "/knowledge", fact(json!({}))).await.1["sha"].clone();
    call(&app, "DELETE", "/knowledge/relay", None).await;
    post(&app, "/knowledge", fact(json!({"body": "Port 7002."}))).await;
    let update = |base: &Value| fact(json!({"body": "Port 7002.", "mode": "update", "base": base}));
    let (status, said) = post(&app, "/knowledge", update(&base)).await;
    assert_eq!((status, said.get("already")), (CONFLICT, None), "{said}");
    let short = json!(base.as_str().unwrap()[..5]);
    assert_eq!(post(&app, "/knowledge", update(&short)).await.0, StatusCode::BAD_REQUEST);

    // a closed task leaves the tree and comes back with the request that opens it again
    post(&app, "/tasks", task()).await;
    post(&app, "/tasks/task-move/resolve", json!({"resolution": "moved"})).await;
    let closed = call(&app, "GET", "/knowledge/task-move", None).await.1["sha"].clone();
    let open = with(task(), json!({"base": closed, "body": "Again."}));
    let made = post(&app, "/tasks", open.clone()).await.1["sha"].clone();
    let (status, said) = post(&app, "/tasks", open).await;
    assert_eq!((status, &said["already"], &said["sha"]), (OK, &json!(true), &made), "{said}");
}

/// The same words for an older version are no repetition when the request changes something else:
/// whose words they are, or what the entry takes the place of.
#[tokio::test]
async fn a_late_write_with_the_same_text_is_still_a_conflict() {
    let (app, _data, _idx) = app_with_tmp();
    let fact = |key: &str, body: &str| json!({"key": key, "title": "The relay", "body": body, "origin": "untrusted"});
    let other = post(&app, "/knowledge", json!({"key": "relay-old", "title": "The old relay", "body": "Port 6001."})).await.1["sha"].clone();
    let base = post(&app, "/knowledge", fact("relay", "Port 7001.")).await.1["sha"].clone();
    let update = |more: Value| with(json!({"key": "relay", "title": "The relay", "body": "Port 7002.", "mode": "update", "base": base}), more);
    post(&app, "/knowledge", update(json!({}))).await;
    let replaces = json!({"supersedes": [format!("relay-old@{}", other.as_str().unwrap())], "supersedes_anyway": ["relay-old"]});
    for more in [json!({"origin": "own"}), replaces] {
        let (status, said) = post(&app, "/knowledge", update(more)).await;
        assert_eq!((status, said.get("already")), (CONFLICT, None), "{said}");
    }
    let now = call(&app, "GET", "/knowledge/relay", None).await.1;
    assert_eq!((&now["origin"], versions(&app, "relay").await), (&json!("untrusted"), 2));
    assert_eq!(call(&app, "GET", "/knowledge/relay-old", None).await.1.get("superseded"), None);
}
