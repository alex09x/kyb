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
use axum::http::StatusCode;
use axum::Router;
use rstest::rstest;

async fn put(app: &Router, entry: Value) -> String {
    let (st, v) = call(app, "POST", "/knowledge", Some(entry)).await;
    assert!(st.is_success(), "{v}");
    v["sha"].as_str().unwrap().to_string()
}

async fn note(app: &Router, key: &str, body: &str) -> String {
    put(app, json!({"key": key, "title": key, "body": body})).await
}

async fn steps(app: &Router, query: &str) -> Value {
    let (st, v) = call(app, "GET", &format!("/search?steps=true&{query}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["steps"].clone()
}

fn says(steps: &Value) -> Vec<&str> {
    steps["statements"].as_array().unwrap().iter().map(|row| row["says"].as_str().unwrap()).collect()
}

/// People, their books, spouses and countries, each said once and somewhere else.
async fn people(app: &Router) {
    let plain: String = (0..40).map(|i| format!("Number {i} of the shelf holds plain paper. ")).collect();
    note(app, "books", &format!("{plain}The author of Tall Grass is Ada Quarn. The author of Low Tide is Ada Voss.")).await;
    note(app, "couples", "Ada Voss lives in Eastmoor. Ada Quarn is married to Boris Lind. Carl Quarn keeps bees.").await;
    note(app, "papers", "1. Boris Lind is a citizen of Vesland. 2. Boris Rusk is a citizen of Norland. 3. Dora Lind is a citizen of Ostland.").await;
}

const QUESTION: &str = "q=Which+country+is+the+spouse+of+the+author+of+Tall+Grass+a+citizen+of%3F";

#[tokio::test]
async fn statements_lead_from_one_to_the_next_by_whole_names() {
    let (app, _data, _idx) = app_with_tmp();
    people(&app).await;
    let told = steps(&app, QUESTION).await;
    let wanted = ["The author of Tall Grass is Ada Quarn", "Ada Quarn is married to Boris Lind", "1. Boris Lind is a citizen of Vesland"];
    assert_eq!(says(&told)[..3], wanted, "{told}");
    let row = |at: usize| (&told["statements"][at]["key"], &told["statements"][at]["after"]);
    assert_eq!([row(0), row(1), row(2)], [(&json!("books"), &Value::Null), (&json!("couples"), &json!(0)), (&json!("papers"), &json!(1))], "{told}");
    assert!(told["statements"][2]["sha"].as_str().unwrap().len() == 40, "{told}");
    // half a name is somebody else's: Dora Lind and Boris Rusk stand here for the word citizen alone
    let led = told["statements"].as_array().unwrap().iter().filter(|row| row["after"].is_number()).map(|row| row["says"].as_str().unwrap());
    assert_eq!(led.collect::<Vec<_>>(), [wanted[1], wanted[2], "Ada Voss lives in Eastmoor"], "{told}");

    let (_, plain) = call(&app, "GET", &format!("/search?{QUESTION}"), None).await;
    assert_eq!(plain["steps"], Value::Null, "nobody asked for them");
}

#[tokio::test]
async fn an_mcp_client_asks_for_them() {
    let (app, _data, _idx) = app_with_tmp();
    people(&app).await;
    let ask = |more: Value| {
        let mut args = json!({"q": "Which country is the spouse of the author of Tall Grass a citizen of?"});
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "kyb_query", "arguments": args}});
        let app = app.clone();
        async move {
            let (_, said) = call(&app, "POST", "/mcp", Some(request)).await;
            serde_json::from_str::<Value>(said["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        }
    };
    let told = ask(json!({"steps": true})).await;
    assert_eq!(says(&told["steps"])[2], "1. Boris Lind is a citizen of Vesland", "{told}");
    assert_eq!(ask(json!({})).await["steps"], Value::Null);
}

#[tokio::test]
async fn a_longer_name_or_another_form_of_it_counts_only_where_nothing_has_the_name() {
    let (app, _data, _idx) = app_with_tmp();
    note(&app, "books", "The author of Tall Grass is Ada Quarn. The faith of Tall Grass is Christianity.").await;
    note(&app, "town", "Ada Quarn Bridge crosses the river. Christian Science has a hall.").await;
    let led = |told: &Value| {
        let rows = told["statements"].as_array().unwrap().iter().filter(|row| row["after"].is_number());
        let mut led: Vec<String> = rows.map(|row| row["says"].as_str().unwrap().to_string()).collect();
        led.sort();
        led
    };
    assert_eq!(led(&steps(&app, "q=what+else+of+Tall+Grass").await), ["Ada Quarn Bridge crosses the river", "Christian Science has a hall"]);
    note(&app, "people", "They say that Ada Quarn keeps bees. Many share Christianity.").await;
    assert_eq!(led(&steps(&app, "q=what+else+of+Tall+Grass").await), ["Many share Christianity", "They say that Ada Quarn keeps bees"]);
}

/// The one written later counts, whether it stands further down in the same entry or in another.
#[tokio::test]
async fn of_two_statements_that_fit_alike_the_later_one_comes_first() {
    let (app, _data, _idx) = app_with_tmp();
    people(&app).await;
    note(&app, "register", "Boris Lind is a citizen of Estmark. Boris Lind is a citizen of Sudland.").await;
    let told = steps(&app, QUESTION).await;
    let at = |country: &str| says(&told).iter().position(|said| said.ends_with(country)).unwrap_or(99);
    assert_eq!(at("Sudland"), 2, "{told}");
    assert!(at("Sudland") < at("Estmark") && at("Estmark") < at("Vesland"), "{told}");
}

/// Nothing is reached here that the search itself would not show, and no stranger leads on.
#[tokio::test]
async fn what_the_search_leaves_out_leads_nowhere() {
    let wanted = "Boris Lind is a citizen of Vesland";
    let fact = json!({"key": "papers", "title": "papers", "body": format!("{wanted}.")});
    let with = |name: &str, value: Value| {
        let mut fact = fact.clone();
        fact[name] = value;
        fact
    };
    for (entry, query, there) in [
        (fact.clone(), QUESTION.to_string(), true),
        (with("origin", json!("untrusted")), QUESTION.to_string(), false),
        (with("expires", json!("1s")), QUESTION.to_string(), false),
        (with("expires", json!("1s")), format!("{QUESTION}&expired=true"), false),
        (with("tags", json!(["people"])), format!("{QUESTION}&tag=people"), true),
        (fact.clone(), format!("{QUESTION}&tag=people"), false),
    ] {
        let (app, _data, _idx) = app_with_tmp();
        for (key, body) in [("books", "The author of Tall Grass is Ada Quarn."), ("couples", "Ada Quarn is married to Boris Lind.")] {
            put(&app, json!({"key": key, "title": key, "body": body, "tags": ["people"]})).await;
        }
        put(&app, entry.clone()).await;
        if entry["expires"].is_string() {
            tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
        }
        let told = steps(&app, &query).await;
        assert_eq!(says(&told).contains(&wanted), there, "{entry} {query}: {told}");
    }
}

#[tokio::test]
async fn an_entry_another_one_replaced_leads_nowhere() {
    let (app, _data, _idx) = app_with_tmp();
    people(&app).await;
    let old = note(&app, "wedding", "Ada Quarn is married to Carl Rusk.").await;
    let new = json!({"key": "wedding-2", "title": "wedding-2", "body": "Ada Quarn lives alone.",
        "supersedes": [format!("wedding@{old}")], "supersedes_anyway": ["wedding"]});
    put(&app, new).await;
    for query in [QUESTION.to_string(), format!("{QUESTION}&superseded=true")] {
        let told = steps(&app, &query).await;
        assert!(!says(&told).contains(&"Ada Quarn is married to Carl Rusk"), "{told}");
    }
}

/// What an entry said before says nothing about how common a name is, and an entry read by its
/// title begins with its first statement, whatever number stands before that.
#[tokio::test]
async fn old_versions_do_not_make_a_name_common() {
    let (app, _data, _idx) = app_with_tmp();
    people(&app).await;
    for i in 0..30 {
        note(&app, "couples", &format!("Ada Quarn is married to Boris Lind. Version {i} of Ada Quarn, Ada Quarn and Ada Quarn.")).await;
    }
    note(&app, "couples", "Ada Quarn is married to Boris Lind.").await;
    let told = steps(&app, QUESTION).await;
    assert_eq!(says(&told)[2], "1. Boris Lind is a citizen of Vesland", "{told}");

    put(&app, json!({"key": "glass", "title": "Glass", "body": "The glass was blown by Nora Pell."})).await;
    put(&app, json!({"key": "pell", "title": "Nora Pell", "body": "1. Born to a miller. 2. Lived long."})).await;
    let told = steps(&app, "q=who+blew+the+glass").await;
    assert_eq!(says(&told), ["The glass was blown by Nora Pell", "1. Born to a miller"], "{told}");
}

/// A title names what the whole entry is about, so its statements need not repeat it.
#[tokio::test]
async fn an_entry_is_found_by_the_name_in_its_title() {
    let (app, _data, _idx) = app_with_tmp();
    put(&app, json!({"key": "relay", "title": "Quarn relay (east)", "body": "It runs on host-17. Paint it green."})).await;
    put(&app, json!({"key": "host", "title": "host-17: a small box", "body": "Bought in spring. Its power comes from the Vossborg grid."})).await;
    put(&app, json!({"key": "other", "title": "host-18: a large box", "body": "Bought in autumn. Its power comes from the Lamp grid."})).await;
    let told = steps(&app, "q=which+grid+gives+power+to+the+box+where+the+quarn+relay+runs").await;
    assert_eq!(says(&told)[..2], ["It runs on host-17", "Its power comes from the Vossborg grid"], "{told}");
}

#[tokio::test]
async fn a_link_leads_to_the_entry_with_that_key() {
    let (app, _data, _idx) = app_with_tmp();
    let body = "We moved the quarn relay to two hosts because of [[lamp-outage]].";
    put(&app, json!({"key": "relay-decision", "title": "Two hosts for one", "body": body})).await;
    put(&app, json!({"key": "lamp-outage", "title": "A dark evening", "body": "Nobody saw it for an hour. It began with a cut cable."})).await;
    put(&app, json!({"key": "tea", "title": "Tea", "body": "Two hosts drink tea, see [[lamp-outage]]. A cable car goes up."})).await;
    let told = steps(&app, "q=which+cable+made+us+move+the+quarn+relay").await;
    assert_eq!(says(&told)[..2], ["We moved the quarn relay to two hosts because of [[lamp-outage]]", "It began with a cut cable"], "{told}");
}

#[tokio::test]
async fn nothing_that_leads_on_is_said_so() {
    let (app, _data, _idx) = app_with_tmp();
    for query in ["q=anything", QUESTION] {
        assert_eq!(steps(&app, query).await["statements"], json!([]), "an empty base");
    }
    people(&app).await;
    for query in ["q=the+of+a", "q=%3F", "q=zorbax+on+the+moon"] {
        assert_eq!(steps(&app, query).await["statements"], json!([]), "{query}");
    }
}

#[rstest]
#[case("q=x&history=true")]
#[case("q=x&as_of=2999-01-01")]
#[case("q=x&changed_between=2000-01-01,2999-01-01")]
#[case("q=x&sort=recent")]
#[case("q=")]
#[tokio::test]
async fn they_are_only_for_questions_about_the_present(#[case] query: &str) {
    let (app, _data, _idx) = app_with_tmp();
    note(&app, "x", "x").await;
    let (st, v) = call(&app, "GET", &format!("/search?steps=true&{query}"), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["error"].as_str().unwrap().starts_with("steps: "), "{v}");
    assert_eq!(call(&app, "GET", &format!("/search?steps=false&{query}"), None).await.0, StatusCode::OK);
}
