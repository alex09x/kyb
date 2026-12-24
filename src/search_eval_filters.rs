/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A filtered hybrid search finds a match that only the vector side can see,
//! however far below the fusion budget it ranks among unfiltered entries.
//!
//! Before 0.9.1 the vector ranking was cut to 24 keys and the filter applied
//! afterwards: one tagged note ranked 26th by similarity, sharing no word with
//! the question, made `/search?q=..&tag=..` come back empty while the same call
//! with limit=26 found it. Runs on the committed evaluation base with the real
//! model, like search_eval, and skips without it.

use crate::api_tests::call;
use crate::{auth, build_app, build_state_with, config, index};
use axum::http::StatusCode;
use serde_json::Value;
use std::path::Path;

/// As many vector candidates as the server fuses for a small limit.
const BUDGET: usize = 24;
/// Words no note of the evaluation base uses, so the lexical side is empty.
const QUESTION: &str = "zebra giraffe savanna";
const NEEDLE_TAG: &str = "needle-filter-tag";

#[tokio::test]
async fn search_eval_a_filtered_match_below_the_vector_cut_is_found() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let model =
        std::env::var("KYB_MODEL").unwrap_or_else(|_| root.join("model").display().to_string());
    if !Path::new(&model).join("model.onnx").is_file() {
        eprintln!("search_eval_filters: skipped, no model.onnx in {model} (set KYB_MODEL)");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let idx = tempfile::tempdir().unwrap();
    let cfg = config::Config {
        data_dir: data.path().to_path_buf(),
        index_dir: idx.path().to_path_buf(),
        audit_path: idx.path().join("audit.jsonl"),
        model_dir: model.clone().into(),
        multilingual_dir: None,
        addr: String::new(),
    };
    let st = build_state_with(&cfg, auth::Auth::off()).unwrap();
    let sem = st.semantic.as_ref().expect("the model must load");
    let app = build_app(st.clone());

    let base = std::fs::read_to_string(root.join("eval/search/base.jsonl")).unwrap();
    let mut entries: Vec<Value> = vec![];
    for line in base.lines().filter(|l| !l.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line).unwrap();
        let (status, v) = call(&app, "POST", "/knowledge", Some(entry.clone())).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        entries.push(entry);
    }

    let opts = index::SearchOpts { limit: 1000, ..Default::default() };
    let lexical = st.index.search(QUESTION, &opts).unwrap();
    assert!(lexical.is_empty(), "the question must share no word with the base");

    // Tag one note that ranks well below the budget. Tagging re-embeds it, so
    // its rank is read again after the write; the deepest candidates are tried
    // first so the precondition holds whatever the model's exact numbers are.
    let before = sem.search(QUESTION, usize::MAX).await.unwrap();
    let mut needle = None;
    for (key, _) in before.iter().rev().take(before.len() - 2 * BUDGET) {
        let mut entry = entries.iter().find(|e| e["key"] == key.as_str()).unwrap().clone();
        entry["tags"].as_array_mut().unwrap().push(NEEDLE_TAG.into());
        let (status, v) = call(&app, "POST", "/knowledge", Some(entry)).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let after = sem.search(QUESTION, usize::MAX).await.unwrap();
        let rank = after.iter().position(|(k, _)| k == key).unwrap();
        if rank >= BUDGET {
            needle = Some((key.clone(), rank));
            break;
        }
        // too close after all: take the tag off and try the next one
        let original = entries.iter().find(|e| e["key"] == key.as_str()).unwrap().clone();
        let (status, v) = call(&app, "POST", "/knowledge", Some(original)).await;
        assert_eq!(status, StatusCode::OK, "{v}");
    }
    let (needle, rank) = needle.expect("some note ranks below the vector budget");
    eprintln!("search_eval_filters: {needle} ranks {} by similarity", rank + 1);

    let q = QUESTION.replace(' ', "%20");
    for limit in [10, 100] {
        let uri = format!("/search?q={q}&tag={NEEDLE_TAG}&limit={limit}");
        let (status, v) = call(&app, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["semantic"], true, "{v}");
        let keys: Vec<&str> =
            v["hits"].as_array().unwrap().iter().map(|h| h["key"].as_str().unwrap()).collect();
        assert_eq!(keys, [needle.as_str()], "limit={limit}");
    }
}
