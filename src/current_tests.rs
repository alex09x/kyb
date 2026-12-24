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
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// While one writer adds version after version, whoever reads the entry gets the text of the
/// very version whose sha comes with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_text_comes_with_the_sha_of_its_own_version() {
    let (app, _data, _idx) = app_with_tmp();
    let version = |n: usize| json!({"key": "relay", "title": "The relay", "body": format!("Round {n}.")});
    call(&app, "POST", "/knowledge", Some(version(0))).await;
    let done = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..5)
        .map(|_| {
            let (app, done) = (app.clone(), done.clone());
            tokio::spawn(async move {
                let mut seen: BTreeMap<String, Vec<Value>> = BTreeMap::new();
                while !done.load(Ordering::Relaxed) {
                    let got = call(&app, "GET", "/knowledge/relay", None).await.1;
                    let said = json!([got["body"], got["verification"]["sha"]]);
                    let texts = seen.entry(got["sha"].as_str().unwrap().to_string()).or_default();
                    if !texts.contains(&said) {
                        texts.push(said);
                    }
                }
                seen
            })
        })
        .collect();
    for n in 1..=20 {
        assert_eq!(call(&app, "POST", "/knowledge", Some(version(n))).await.0, StatusCode::OK);
    }
    done.store(true, Ordering::Relaxed);
    let mut read = 0;
    for reader in readers {
        for (sha, texts) in reader.await.unwrap() {
            let that = call(&app, "GET", &format!("/knowledge/relay?at={sha}"), None).await.1;
            assert_eq!(texts, [json!([that["body"], sha])], "with the sha {sha}");
            read += 1;
        }
    }
    assert!(read > 5, "too few versions were read to tell: {read}");
}
