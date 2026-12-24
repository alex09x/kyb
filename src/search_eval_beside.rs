/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A multilingual model beside the main one (meaning.rs), with both pinned models.

use super::*;
use std::time::Duration;

/// Everything this server has on, but for the choice of the model.
async fn without_languages(app: &axum::Router) -> String {
    let healthz = call(app, "GET", "/healthz", None).await.1;
    let on: Vec<&str> = healthz["features"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|name| *name != "languages").collect();
    on.join(",")
}

async fn ask(app: &axum::Router, question: &str, rest: &str) -> Value {
    let text: String = question.bytes().map(|b| format!("%{b:02X}")).collect();
    let (status, answer) = call(app, "GET", &format!("/search?q={text}&limit={TOP}{rest}"), None).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{answer}");
    answer
}

fn keys(answer: &Value) -> Vec<String> {
    answer["hits"].as_array().unwrap().iter().map(|h| h["key"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn languages_eval_beside_the_main_model() {
    let (Some(main), Some(other)) = (model_in("KYB_MODEL", "model"), model_in("KYB_MULTILINGUAL_MODEL", "multilingual-model")) else {
        return;
    };
    let (st, _dirs) = serve_with(&main, Some(&other), notes(&["base.jsonl", "base-more.jsonl"])).await;
    if st.multilingual.is_none() {
        return; // the main model reads every question itself
    }
    let app = build_app(st);
    let less = without_languages(&app).await;

    // a question in English gets the same reply to the letter, whoever else is there
    let english = questions(&eval_dir().join("questions.tsv"));
    let everywhere = questions(&eval_dir().join("questions-languages.tsv"));
    for q in english.iter().chain(everywhere.iter().filter(|q| q.kind == "en")) {
        for weak in ["", "&weak=false"] {
            let without = ask(&app, &q.text, &format!("{weak}&features={less}")).await;
            assert_eq!(ask(&app, &q.text, weak).await, without, "{}", q.text);
        }
    }

    // and in another language as many of them find their entry as with that model alone
    let mut found_by = [Tally::default(), Tally::default()];
    for q in everywhere.iter().filter(|q| q.want != ["-"]) {
        for (tally, rest) in found_by.iter_mut().zip(["", &format!("&features={less}")]) {
            tally.add(&q.kind, &keys(&ask(&app, &q.text, rest).await), &q.want);
        }
    }
    let [with, without] = &found_by;
    for (kind, floor) in LANGUAGE_FLOORS {
        println!("{kind:<6} with the model beside {:>14}, without {:>14}", with.cell(kind), without.cell(kind));
        assert!(with.get(kind).1 >= floor, "{kind} {} (floor {floor})", with.cell(kind));
    }

    // an entry written later is found as soon as the second model has read it
    let note = serde_json::json!({"key": "quarn-kiln", "title": "Kiln of the pottery", "tags": ["pottery"],
        "body": "The pottery fires its clay cups on Thursdays, in the kiln behind the greenhouse."});
    let (status, told) = call(&app, "POST", "/knowledge", Some(note)).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{told}");
    let question = "по каким дням в мастерской обжигают глиняные чашки";
    let mut waited = 0;
    while keys(&ask(&app, question, "").await).first().is_none_or(|key| key != "quarn-kiln") {
        assert!(waited < 100, "ten seconds after the write it is not found");
        waited += 1;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    call(&app, "DELETE", "/knowledge/quarn-kiln", None).await;
    assert!(!keys(&ask(&app, question, "").await).contains(&"quarn-kiln".to_string()));
}

/// A server that reads English alone says so instead of "the base may not hold this".
#[tokio::test]
async fn search_eval_a_question_nobody_reads_is_told_so() {
    let Some(main) = model_in("KYB_MODEL", "model") else {
        return;
    };
    let (st, _dirs) = serve(&main, notes(&["base.jsonl"])).await;
    if st.semantic.as_ref().unwrap().multilingual {
        return;
    }
    let app = build_app(st);
    let foreign = "где хранятся резервные копии и кто за них отвечает";
    let answer = ask(&app, foreign, "&weak=false").await;
    assert_eq!(answer["verdict"], "none", "{answer}");
    assert!(answer["hint"].as_str().unwrap().contains("ask again in English"), "{answer}");
    let again = |answer: &Value| answer["hint"].as_str().is_some_and(|hint| hint.contains("ask again in English"));
    // the entries it takes for close are on this page, and the reply says what that is worth
    assert!(again(&ask(&app, foreign, "").await));
    assert!(!again(&ask(&app, foreign, "&weak=false&features=none").await));
    let english = ask(&app, "who paints the fence of the observatory", "&weak=false").await;
    assert!(!again(&english), "{english}");
}
