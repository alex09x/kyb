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
use crate::api_tests::{app_with_tmp, call};
use axum::Router;

async fn put(app: &Router, kind: &str, entry: Value) -> String {
    let (st, v) = call(app, "POST", &format!("/{kind}"), Some(entry)).await;
    assert!(st.is_success(), "{v}");
    v["sha"].as_str().unwrap().to_string()
}

async fn search(app: &Router, query: &str) -> Value {
    call(app, "GET", &format!("/search?weak=false&{query}"), None).await.1
}

fn keys(v: &Value) -> Vec<&str> {
    v["chains"]["entries"].as_array().into_iter().flatten().filter_map(|row| row["key"].as_str()).collect()
}

/// A decision that names what led to it, and the check that says how it went. None of them has
/// more than its own part of the question.
async fn base(app: &Router) {
    for i in 0..12 {
        put(app, "knowledge", json!({"key": format!("other-{i}"), "title": format!("Entry number {i}"), "body": format!("Plain text {i}.")})).await;
    }
    let body = "We moved the quarn relay to two hosts because of [[lamp-outage]].";
    put(app, "knowledge", json!({"key": "relay-decision", "title": "Move of the quarn relay", "body": body, "tags": ["net"]})).await;
    put(app, "knowledge", json!({"key": "lamp-outage", "title": "Lamps went dark", "body": "Nobody saw it for an hour.", "tags": ["net"]})).await;
    let body = "Cutting one cable, see [[lamp-outage]]. Signed by Ann Vessel after a week.";
    put(app, "knowledge", json!({"key": "cable-test", "title": "Cable test", "body": body, "tags": ["net"]})).await;
}

const QUESTION: &str = "q=who+signed+the+test+after+we+moved+the+quarn+relay&limit=1";

#[tokio::test]
async fn links_are_followed_to_the_entry_that_answers_the_rest() {
    let (app, _data, _idx) = app_with_tmp();
    base(&app).await;
    let v = search(&app, QUESTION).await;
    assert_eq!((&v["count"], &v["hits"][0]["key"]), (&json!(1), &json!("relay-decision")), "{v}");
    // the outage adds nothing by itself: it is the way to the test
    assert_eq!(keys(&v), ["lamp-outage", "cable-test"], "{v}");
    let [outage, test] = [&v["chains"]["entries"][0], &v["chains"]["entries"][1]];
    assert_eq!((&outage["from"], &outage["by"], &outage["inferred"]), (&json!("relay-decision"), &json!("link"), &Value::Null), "{v}");
    assert_eq!(outage["says"], "We moved the quarn relay to two hosts because of [[lamp-outage]]", "{v}");
    assert_eq!(outage["stated_in"], format!("relay-decision@{}", v["hits"][0]["sha"].as_str().unwrap()), "{v}");
    // the words that connect the two stand in the test itself
    assert_eq!((&test["from"], &test["stated_in"]), (&json!("lamp-outage"), &json!(format!("cable-test@{}", test["sha"].as_str().unwrap()))), "{v}");
    assert!(test["passage"].as_str().unwrap().contains("Ann Vessel"), "{v}");

    // the switch off, a search by words asked for outright, and a question the hit answers
    for query in [format!("{QUESTION}&features=codes"), format!("{QUESTION}&semantic=false"), "q=quarn+relay+moved&limit=1".into()] {
        assert_eq!(search(&app, &query).await["chains"], Value::Null, "{query}");
    }
    // what is on the page is not told again
    let v = search(&app, "q=who+signed+the+cable+test+after+we+moved+the+quarn+relay&limit=5").await;
    assert_eq!(keys(&v), Vec::<&str>::new(), "{v}");
}

#[tokio::test]
async fn a_name_leads_on_and_is_called_a_guess() {
    let (app, _data, _idx) = app_with_tmp();
    base(&app).await;
    put(&app, "knowledge", json!({"key": "gauge", "title": "Brass gauge", "body": "The brass gauge hangs in Vossborg."})).await;
    put(&app, "knowledge", json!({"key": "city", "title": "Vossborg (harbour)", "body": "The mayor is Ida Rusk."})).await;
    let v = search(&app, "q=who+is+the+mayor+where+the+brass+gauge+hangs&limit=1").await;
    let row = &v["chains"]["entries"][0];
    assert_eq!((&v["hits"][0]["key"], &row["key"]), (&json!("gauge"), &json!("city")), "{v}");
    assert_eq!((&row["by"], &row["inferred"], &row["says"]), (&json!("name"), &json!(true), &json!("The brass gauge hangs in Vossborg")), "{v}");
}

/// Agents write a key as often as they link it.
#[tokio::test]
async fn a_key_written_out_is_followed_like_a_link() {
    let (app, _data, _idx) = app_with_tmp();
    base(&app).await;
    let body = "We moved the quarn relay to two hosts because of lamp-outage.";
    put(&app, "knowledge", json!({"key": "relay-decision", "title": "Move of the quarn relay", "body": body})).await;
    let v = search(&app, QUESTION).await;
    assert_eq!(keys(&v), ["lamp-outage", "cable-test"], "{v}");
    let outage = &v["chains"]["entries"][0];
    assert_eq!((&outage["by"], &outage["inferred"], &outage["says"]), (&json!("key"), &json!(true), &json!("We moved the quarn relay to two hosts because of lamp-outage")), "{v}");
}

/// Nothing comes in by a neighbour that the search itself would not show.
#[tokio::test]
async fn a_neighbour_passes_the_filters_of_the_search() {
    let (app, _data, _idx) = app_with_tmp();
    base(&app).await;
    let tagged = format!("{QUESTION}&tag=net");
    assert_eq!(keys(&search(&app, &tagged).await), ["lamp-outage", "cable-test"]);

    // out of the area asked for, and so is all it leads to
    let away = json!({"key": "lamp-outage", "title": "Lamps went dark", "body": "Nobody saw it for an hour.", "tags": ["own"]});
    put(&app, "knowledge", away).await;
    assert_eq!(keys(&search(&app, &tagged).await), Vec::<&str>::new());
    assert_eq!(keys(&search(&app, QUESTION).await), ["lamp-outage", "cable-test"]);

    // past its term
    let past = json!({"key": "lamp-outage", "title": "Lamps went dark", "body": "Nobody saw it for an hour.", "expires": "1s"});
    put(&app, "knowledge", past).await;
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    assert_eq!(keys(&search(&app, QUESTION).await), Vec::<&str>::new());
    let v = search(&app, &format!("{QUESTION}&expired=true")).await;
    assert_eq!((keys(&v), &v["chains"]["entries"][0]["expired"]), (vec!["lamp-outage", "cable-test"], &json!(true)), "{v}");

    // retracted
    assert!(call(&app, "DELETE", "/knowledge/lamp-outage", None).await.0.is_success());
    assert_eq!(keys(&search(&app, &format!("{QUESTION}&expired=true")).await), Vec::<&str>::new());
}

#[tokio::test]
async fn a_replaced_entry_is_not_led_to() {
    let (app, _data, _idx) = app_with_tmp();
    base(&app).await;
    let old = search(&app, "q=cable-test").await["hits"][0]["sha"].as_str().unwrap().to_string();
    let body = "Cutting one cable, see [[lamp-outage]]. Signed by Ann Vessel after two weeks.";
    let new = json!({"key": "cable-test-2", "title": "Cable test", "body": body, "supersedes": [format!("cable-test@{old}")], "supersedes_anyway": ["cable-test"]});
    put(&app, "knowledge", new).await;
    assert!(!keys(&search(&app, QUESTION).await).contains(&"cable-test"));
    let v = search(&app, &format!("{QUESTION}&superseded=true")).await;
    let test = v["chains"]["entries"].as_array().unwrap().iter().find(|row| row["key"] == "cable-test").unwrap();
    assert_eq!(test["superseded"]["by"], "cable-test-2", "{v}");
}

#[tokio::test]
async fn a_circle_of_links_ends_and_each_entry_is_told_once() {
    let (app, _data, _idx) = app_with_tmp();
    base(&app).await;
    let body = "Nobody saw it for an hour. See [[relay-decision]], [[cable-test]] and [[lamp-outage]].";
    put(&app, "knowledge", json!({"key": "lamp-outage", "title": "Lamps went dark", "body": body})).await;
    let v = search(&app, QUESTION).await;
    assert_eq!(keys(&v), ["lamp-outage", "cable-test"], "{v}");
}

#[tokio::test]
async fn an_entry_with_the_words_of_a_stranger_is_marked() {
    let (app, _data, _idx) = app_with_tmp();
    base(&app).await;
    let letter = json!({"key": "letter", "title": "From the vendor", "body": "The test was signed by Zed. See [[lamp-outage]].", "origin": "untrusted"});
    put(&app, "knowledge", letter).await;
    let body = "We moved the quarn relay to two hosts because of [[letter]].";
    put(&app, "knowledge", json!({"key": "relay-decision", "title": "Move of the quarn relay", "body": body})).await;
    let v = search(&app, QUESTION).await;
    assert_eq!(keys(&v), ["letter"], "and it leads nowhere: {v}");
    assert!(v["chains"]["entries"][0]["origin"] == "untrusted" && v["untrusted"].is_string(), "{v}");
}
