/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What a search returns when nothing answers it, and the order of equal answers.
//! The model's side of it is measured in search_eval.rs.

use crate::api_tests::{app_with_tmp, call};
use axum::Router;
use serde_json::{json, Value};

async fn put(app: &Router, key: &str, title: &str, body: &str) {
    let (st, v) = call(app, "POST", "/knowledge", Some(json!({"key": key, "title": title, "body": body}))).await;
    assert!(st.is_success(), "{v}");
}

async fn keys(app: &Router, query: &str) -> Vec<String> {
    let (_, v) = call(app, "GET", &format!("/search?{query}"), None).await;
    v["hits"].as_array().unwrap().iter().map(|h| h["key"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn equal_answers_come_newest_first_every_time() {
    let (app, _data, _idx) = app_with_tmp();
    for n in 0..7 {
        put(&app, &format!("note-{n}"), "Cache size", "The cache size is set.").await;
    }
    let newest_first: Vec<String> = (0..7).rev().map(|n| format!("note-{n}")).collect();
    assert_eq!(keys(&app, "q=cache+size").await, newest_first);
    // the cut falls inside the tie and still takes the newest
    assert_eq!(keys(&app, "q=cache+size&limit=3").await, newest_first[..3]);
    // a new version makes its entry the newest
    put(&app, "note-0", "Cache size", "The cache size is set. ").await;
    put(&app, "note-1", "Cache size", "The cache size is sets.").await;
    assert_eq!(keys(&app, "q=cache+size&limit=1").await, ["note-1"]);
}

#[tokio::test]
async fn a_shared_common_word_is_not_an_answer() {
    let (app, _data, _idx) = app_with_tmp();
    put(&app, "orders-api-deploy", "How the orders API is deployed", "CI rolls it out, one replica at a time.").await;
    put(&app, "orders-api-port", "The orders API listens on port 8100", "Every replica binds to it.").await;
    let ask = "q=how+is+the+sourdough+bread+baked+one+hour";
    let (_, all) = call(&app, "GET", &format!("/search?{ask}"), None).await;
    assert_eq!((&all["count"], &all["hits"][0]["weak"]), (&json!(2), &json!(true)), "{all}");
    let (_, v) = call(&app, "GET", &format!("/search?{ask}&weak=false"), None).await;
    assert_eq!((&v["count"], &v["weak_left_out"]), (&json!(0), &json!(2)), "{v}");

    let (_, v) = call(&app, "GET", "/search?q=which+port+does+the+orders+API+use&weak=false", None).await;
    assert_eq!(v["hits"][0]["key"], "orders-api-port", "{v}");
    assert_eq!(v["hits"][0]["weak"], Value::Null);
    // a listing answers no question, so nothing in it is weak
    let (_, v) = call(&app, "GET", "/search?q=&weak=false", None).await;
    assert_eq!(v["count"], 2, "{v}");
}

#[tokio::test]
async fn leaving_out_the_weak_ones_brings_up_the_answer_below_the_page() {
    let (app, _data, _idx) = app_with_tmp();
    // short, and loud with one of the asked words
    for n in 0..4 {
        put(&app, &format!("quota-{n}"), "Quota", "Quota quota quota.").await;
    }
    let long = "It has other duties too, described at length elsewhere in the runbook of the platform team. ".repeat(12);
    put(&app, "nightly-export", "Nightly export", &format!("The warehouse bucket quota of the export. {long}")).await;
    let ask = "q=warehouse+bucket+quota+export&limit=1";
    let (_, v) = call(&app, "GET", &format!("/search?{ask}&weak=false"), None).await;
    assert_eq!((&v["count"], &v["hits"][0]["key"]), (&json!(1), &json!("nightly-export")), "{v}");
    let (_, v) = call(&app, "GET", "/search?q=quota+of+the+glacier+expedition+permits&limit=2&weak=false", None).await;
    assert_eq!((&v["count"], &v["weak_left_out"]), (&json!(0), &json!(2)), "{v}");
}

#[tokio::test]
async fn an_incident_is_found_by_the_knowledge_it_names() {
    let (app, _data, _idx) = app_with_tmp();
    let (st, v) = call(&app, "POST", "/incidents", Some(json!({"key": "inc-gateway-down", "title": "Gateway down",
        "body": "No replies.", "service": "gateway", "severity": "high", "knowledge": ["heron-certificate-renewal"]}))).await;
    assert!(st.is_success(), "{v}");
    assert_eq!(keys(&app, "q=heron-certificate-renewal&weak=false").await, ["inc-gateway-down"]);
}
