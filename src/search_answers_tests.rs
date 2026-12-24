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

/// "did" is rare in a base of notes and says nothing: it must not weigh like the name asked about.
#[tokio::test]
async fn a_rare_function_word_does_not_make_an_answer_weak() {
    let (app, _data, _idx) = app_with_tmp();
    for n in 0..8 {
        put(&app, &format!("heron-{n}"), &format!("Heron job {n}"), "Exports the tables every night.").await;
    }
    let (_, v) = call(&app, "GET", "/search?q=what+did+she+do+about+heron&weak=false", None).await;
    assert_eq!((&v["count"], &v["weak_left_out"]), (&json!(8), &Value::Null), "{v}");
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

async fn ask(app: &Router, query: &str) -> Value {
    call(app, "GET", &format!("/search?{query}"), None).await.1
}

/// The base knows the quarn relay. A question about another one gets no answer out of it.
#[tokio::test]
async fn a_name_no_entry_has_makes_an_entry_near_and_not_an_answer() {
    let (app, _data, _idx) = app_with_tmp();
    put(&app, "quarn-relay-port", "The quarn relay listens on port 7001", "Every replica of the relay binds to it.").await;
    put(&app, "backups", "Nightly backups", "The tables are copied every night.").await;

    let v = ask(&app, "q=which+port+does+the+quarn+relay+use&weak=false").await;
    assert_eq!((&v["verdict"], &v["hits"][0]["key"], &v["near"]), (&json!("direct"), &json!("quarn-relay-port"), &Value::Null), "{v}");

    let v = ask(&app, "q=which+port+does+the+Zorbax+relay+use&weak=false").await;
    assert_eq!((&v["verdict"], &v["count"], &v["unknown"]), (&json!("near"), &json!(0), &json!(["Zorbax"])), "{v}");
    let row = json!({"key": "quarn-relay-port", "title": "The quarn relay listens on port 7001", "lacks": ["Zorbax"], "passage": "Every replica of the relay binds to it."});
    assert_eq!(v["near"][0], row, "what it says of the rest can be read: {v}");
    // whoever asks for everything sees it in its place, marked
    let v = ask(&app, "q=which+port+does+the+zorbax+relay+use").await;
    assert_eq!((&v["hits"][0]["key"], &v["hits"][0]["lacks"]), (&json!("quarn-relay-port"), &json!(["zorbax"])), "{v}");

    // a stranger's words stay marked there too
    let note = json!({"key": "relay-note", "title": "Heard about the relay", "body": "Somebody says the beacon relay blinks amber.", "origin": "untrusted"});
    assert!(call(&app, "POST", "/knowledge", Some(note)).await.0.is_success());
    let v = ask(&app, "q=does+the+Zorbax+beacon+blink+amber&weak=false").await;
    assert_eq!((&v["near"][0]["key"], &v["near"][0]["origin"], v["untrusted"].is_string()), (&json!("relay-note"), &json!("untrusted"), true), "{v}");

    let v = ask(&app, "q=how+is+sourdough+bread+baked&weak=false").await;
    assert_eq!((&v["verdict"], &v["near"]), (&json!("none"), &Value::Null), "{v}");
    // a name alone leaves nothing else to judge by
    let v = ask(&app, "q=what+is+Zorbax&weak=false").await;
    assert_eq!((&v["verdict"], &v["near"]), (&json!("none"), &Value::Null), "{v}");
    let v = ask(&app, "q=which+port+does+the+Zorbax+relay+use&weak=false&features=none").await;
    assert_eq!((&v["count"], &v["weak_left_out"], &v["verdict"], &v["near"]), (&json!(0), &json!(3), &Value::Null, &Value::Null), "as in 0.10.11: {v}");
}

/// What a word the base does not know must not cost.
#[tokio::test]
async fn an_unfamiliar_word_does_not_hide_the_answer() {
    let (app, _data, _idx) = app_with_tmp();
    put(&app, "quarn-relay-port", "The Quarn relay on host-16 listens on port 7001", "PostgreSQL 16.2 keeps its state. Zürich hosts it.").await;
    for (key, title, body) in [
        ("backups", "Nightly backups", "The tables are copied every night."),
        ("lamp", "The lamp in the hall", "Amber since the spring."),
        ("vost-bridge", "The Vost bridge", "Closed for repairs until May."),
    ] {
        put(&app, key, title, body).await;
    }
    for question in [
        "which port does the Qurn relay use",            // a slip in the name
        "which prot does the quarn relay lsiten on",     // and in plain words
        "which port do the quarnrelay replicas use",     // written as one word
        "does the quarn relay keep state in Postgres",   // a shorter form
        "is the quarn relay hosted in Zurich",           // without the accent
        "what is the TTL of the quarn relay",            // terms of the trade
        "quarn relay entrypoint",
        "Какой порт у quarn relay в проде?",
        "quarn-relay-port",
    ] {
        let uri = url::form_urlencoded::Serializer::new(String::new()).append_pair("q", question).finish();
        let v = ask(&app, &format!("{uri}&weak=false")).await;
        assert_eq!((&v["verdict"], &v["hits"][0]["key"]), (&json!("direct"), &json!("quarn-relay-port")), "{question}: {v}");
    }
    // the plain words of another language are not names nobody knows
    let v = ask(&app, "q=que+puerto+usa+el+quarn+relay+de+facturaci%C3%B3n&weak=false").await;
    assert_eq!((&v["unknown"], &v["near"]), (&Value::Null, &Value::Null), "{v}");
    // a digit is never a slip
    for (question, name) in [("what runs on host-17 with the quarn relay", "host-17"), ("is the quarn relay on port 7002", "7002"), ("does the quarn relay need PostgreSQL 16.2.1", "16.2.1")] {
        let uri = url::form_urlencoded::Serializer::new(String::new()).append_pair("q", question).finish();
        let v = ask(&app, &format!("{uri}&weak=false")).await;
        assert_eq!((&v["verdict"], &v["unknown"]), (&json!("near"), &json!([name])), "{question}: {v}");
    }
}

/// "coronary artery bypass graft (CABG)" asks about what an entry calls by its whole name.
#[tokio::test]
async fn an_abbreviation_the_question_explains_is_not_missed() {
    let (app, _data, _idx) = app_with_tmp();
    put(&app, "quarn-relay", "The quarn relay", "Failed billing jobs wait in the dead letter queue of the relay for seven days.").await;
    for (key, title, body) in [("lamp", "The lamp in the hall", "Amber since the spring."), ("backups", "Nightly backups", "Tables are copied every night.")] {
        put(&app, key, title, body).await;
    }
    let v = ask(&app, "q=how+long+does+the+dead+letter+queue+(DLQ)+keep+failed+billing+jobs&weak=false").await;
    assert_eq!((&v["verdict"], &v["unknown"], &v["hits"][0]["key"]), (&json!("direct"), &Value::Null, &json!("quarn-relay")), "{v}");
    let v = ask(&app, "q=how+long+does+the+dead+letter+queue+(ZRX)+keep+failed+billing+jobs&weak=false").await;
    assert_eq!((&v["verdict"], &v["unknown"]), (&json!("near"), &json!(["ZRX"])), "{v}");
}

/// Entries are in English, so a question in another language finds one by a name at best.
#[tokio::test]
async fn a_question_no_model_reads_is_to_be_asked_again_in_english() {
    let (app, _data, _idx) = app_with_tmp();
    put(&app, "quarn-relay", "The quarn relay", "The quarn relay listens on port 7341.").await;
    put(&app, "backups", "Nightly backups", "Tables are copied every night, and nobody has to start it.").await;
    let again = |v: &Value| v["hint"].as_str().is_some_and(|hint| hint.contains("ask again in English"));
    for lost in ["wer+hat+die+Sicherung+der+Tabellen+eingerichtet", "%D0%B3%D0%B4%D0%B5+%D0%BA%D0%BE%D0%BF%D0%B8%D0%B8+%D0%B1%D0%B0%D0%B7%D1%8B"] {
        for way in ["", "&weak=false"] {
            assert!(again(&ask(&app, &format!("q={lost}{way}")).await), "{lost}{way}");
        }
        for way in ["&semantic=false", "&features=none", "&history=true"] {
            assert!(!again(&ask(&app, &format!("q={lost}{way}")).await), "{lost}{way}");
        }
    }
    let by_name = ask(&app, "q=%D0%BF%D0%BE%D1%80%D1%82+quarn-relay").await;
    assert_eq!((&by_name["hits"][0]["key"], again(&by_name)), (&json!("quarn-relay"), false), "{by_name}");
    assert!(!again(&ask(&app, "q=who+paints+the+fence+of+the+observatory&weak=false").await));
}

/// Two parts of the search need a model of their own. A request for one that is not there is
/// refused, and the server does not say it has it.
#[tokio::test]
async fn a_part_without_its_model_is_not_on() {
    let (app, _data, _idx) = app_with_tmp();
    for (part, setting) in [("rerank", "KYB_RERANKER"), ("languages", "KYB_MULTILINGUAL_MODEL")] {
        let (status, v) = call(&app, "GET", &format!("/search?q=relay&features={part}"), None).await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{v}");
        assert!(v["error"].as_str().unwrap().contains(setting), "{v}");
    }
    let (_, v) = call(&app, "GET", "/healthz", None).await;
    let on: Vec<&str> = v["features"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(on.contains(&"strength") && !on.contains(&"rerank") && !on.contains(&"languages"), "{v}");
    assert_eq!((&v["vectors_pending"], &v["multilingual_vectors_pending"]), (&Value::Null, &Value::Null), "{v}");
}
