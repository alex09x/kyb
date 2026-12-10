/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Search quality on a committed base, so anyone can recompute the numbers:
//! eval/search/base.jsonl (an invented company's infrastructure notes) and
//! eval/search/questions.tsv (questions with the keys that answer them).
//!
//! Prints, for lexical search, vector search and the fused search the server
//! ships, by kind of question: top-1 (an expected key comes first) and
//! recall@5 (an expected key is among the first five). Then it sweeps the
//! fusion's rank constant and weight on the same candidates, which is how they
//! were chosen.
//!
//! Needs the embedding model and skips without it, like the golden vector; the
//! CI job that has the model runs it, and the floors at the end turn a drop in
//! quality into a failed build:
//!     KYB_MODEL=<dir with model.onnx and tokenizer.json> scripts/eval-search.sh

use crate::api_tests::call;
use crate::{auth, build_app, build_state_with, config, embed, exact_match, index};
use axum::http::StatusCode;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

const TOP: usize = 5;
/// As many candidates per side as the server fuses.
const CANDIDATES: usize = 24;
/// What the shipped search must keep over all questions: (top-1, recall@5).
/// Measured 64 and 76 of 85 with the pinned model; the margin absorbs int8
/// arithmetic differing slightly between CPUs. Raise them when search improves.
const FLOOR: (usize, usize) = (61, 74);

struct Question {
    kind: String,
    text: String,
    want: Vec<String>,
}

fn questions(path: &Path) -> Vec<Question> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let cols: Vec<&str> = l.split('\t').collect();
            assert_eq!(cols.len(), 3, "kind<TAB>question<TAB>keys: {l}");
            Question {
                kind: cols[0].into(),
                text: cols[1].into(),
                want: cols[2].split(',').map(|k| k.trim().to_string()).collect(),
            }
        })
        .collect()
}

fn first(keys: &[String], want: &[String]) -> bool {
    keys.first().is_some_and(|k| want.contains(k))
}

fn found(keys: &[String], want: &[String]) -> bool {
    keys.iter().take(TOP).any(|k| want.contains(k))
}

/// Per kind of question and in all: (first, in the top five, questions).
#[derive(Default)]
struct Tally(BTreeMap<String, (usize, usize, usize)>);

impl Tally {
    fn add(&mut self, kind: &str, keys: &[String], want: &[String]) {
        for k in [kind, "all"] {
            let e = self.0.entry(k.to_string()).or_default();
            e.0 += first(keys, want) as usize;
            e.1 += found(keys, want) as usize;
            e.2 += 1;
        }
    }

    fn get(&self, kind: &str) -> (usize, usize, usize) {
        self.0.get(kind).copied().unwrap_or_default()
    }

    /// "top-1 / recall@5 of questions"
    fn cell(&self, kind: &str) -> String {
        let (a, b, n) = self.get(kind);
        format!("{a}/{b} of {n}")
    }
}

#[tokio::test]
async fn search_eval() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let model =
        std::env::var("KYB_MODEL").unwrap_or_else(|_| root.join("model").display().to_string());
    if !Path::new(&model).join("model.onnx").is_file() {
        eprintln!("search_eval: skipped, no model.onnx in {model} (set KYB_MODEL)");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let idx = tempfile::tempdir().unwrap();
    let cfg = config::Config {
        data_dir: data.path().to_path_buf(),
        index_dir: idx.path().to_path_buf(),
        audit_path: idx.path().join("audit.jsonl"),
        model_dir: model.clone().into(),
        addr: String::new(),
    };
    let st = build_state_with(&cfg, auth::Auth::off()).unwrap();
    let sem = st.semantic.as_ref().expect("the model must load");
    let app = build_app(st.clone());

    // the base, written the way agents write it, so every entry is embedded
    let base = std::fs::read_to_string(root.join("eval/search/base.jsonl")).unwrap();
    let mut titles: Vec<(String, String)> = vec![];
    for line in base.lines().filter(|l| !l.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line).unwrap();
        let (status, v) = call(&app, "POST", "/knowledge", Some(entry.clone())).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let key = entry["key"].as_str().unwrap().to_string();
        titles.push((key, entry["title"].as_str().unwrap().to_string()));
    }
    let qs = questions(&root.join("eval/search/questions.tsv"));

    let keys_of = |v: &Value| -> Vec<String> {
        let hits = v["hits"].as_array().unwrap();
        hits.iter()
            .map(|h| h["key"].as_str().unwrap().to_string())
            .collect()
    };
    let enc = |q: &str| {
        q.replace('%', "%25")
            .replace(' ', "%20")
            .replace('&', "%26")
            .replace('?', "%3F")
    };

    let (mut lexical, mut vector, mut shipped) =
        (Tally::default(), Tally::default(), Tally::default());
    let mut no_exact_rule = Tally::default();
    // (k, weight) -> tally, over the same candidates the server fuses
    let ks = [1.0, 5.0, 10.0, 20.0, 60.0];
    let weights = [0.4, 0.5, 0.6, 0.7, 0.8];
    let cell_key = |k: f64, w: f64| ((k * 10.0) as u32, (w * 100.0) as u32);
    let mut sweep: BTreeMap<(u32, u32), Tally> = BTreeMap::new();
    let mut misses: Vec<String> = vec![];
    for q in &qs {
        let lexical_uri = format!("/search?q={}&limit={TOP}&semantic=false", enc(&q.text));
        let (_, v) = call(&app, "GET", &lexical_uri, None).await;
        lexical.add(&q.kind, &keys_of(&v), &q.want);
        let (_, v) = call(
            &app,
            "GET",
            &format!("/search?q={}&limit={TOP}", enc(&q.text)),
            None,
        )
        .await;
        let got = keys_of(&v);
        shipped.add(&q.kind, &got, &q.want);
        if !first(&got, &q.want) {
            misses.push(format!(
                "  {:<10} {:<62} want {} got {}",
                q.kind,
                q.text,
                q.want.join(","),
                got.join(" ")
            ));
        }
        let near = sem.search(&q.text, CANDIDATES).await.unwrap();
        let near_keys: Vec<String> = near.iter().map(|(k, _)| k.clone()).collect();
        vector.add(&q.kind, &near_keys, &q.want);

        let opts = index::SearchOpts {
            limit: CANDIDATES,
            ..Default::default()
        };
        let lex: Vec<String> = st
            .index
            .search(&q.text, &opts)
            .unwrap()
            .into_iter()
            .map(|h| h.key)
            .collect();
        let named = exact_match(
            &q.text,
            titles.iter().map(|(k, t)| (k.as_str(), t.as_str())),
        );
        let plain = embed::fuse_lists(&lex, &near, embed::SEMANTIC_WEIGHT, embed::RRF_K);
        no_exact_rule.add(&q.kind, &plain, &q.want);
        for &k in &ks {
            for &w in &weights {
                let mut fused = embed::fuse_lists(&lex, &near, w, k);
                // the server puts an exact key or title first; so does the sweep
                if let Some(i) = named {
                    let key = titles[i].0.clone();
                    fused.retain(|f| *f != key);
                    fused.insert(0, key);
                }
                sweep
                    .entry(cell_key(k, w))
                    .or_default()
                    .add(&q.kind, &fused, &q.want);
            }
        }
    }

    let kinds = ["paraphrase", "keyword", "exact", "all"];
    println!(
        "\neval/search: {} entries, {} questions, model {model}",
        titles.len(),
        qs.len()
    );
    println!("each cell: top-1 / recall@{TOP} of questions\n");
    println!(
        "{:<20} {:>14} {:>14} {:>14} {:>14}",
        "", kinds[0], kinds[1], kinds[2], kinds[3]
    );
    let rows = [
        ("lexical (BM25)", &lexical),
        ("vector", &vector),
        ("fused, no exact rule", &no_exact_rule),
        ("fused, as shipped", &shipped),
    ];
    for (name, t) in rows {
        let [a, b, c, d] = kinds.map(|k| t.cell(k));
        println!("{name:<20} {a:>14} {b:>14} {c:>14} {d:>14}");
    }
    println!(
        "shipped: k={} weight={} (+ exact key or title first)",
        embed::RRF_K,
        embed::SEMANTIC_WEIGHT
    );
    println!(
        "\nfusion sweep over all questions, top-1 / recall@{TOP} (rows k, columns vector weight):"
    );
    print!("{:>6}", "k \\ w");
    for w in weights {
        print!("{w:>14}");
    }
    println!();
    for k in ks {
        print!("{k:>6}");
        for w in weights {
            print!("{:>14}", sweep[&cell_key(k, w)].cell("all"));
        }
        println!();
    }
    if !misses.is_empty() {
        println!("\nnot first in the shipped search:");
        for m in &misses {
            println!("{m}");
        }
    }

    let (top1, at5, n) = shipped.get("all");
    assert!(
        top1 >= FLOOR.0 && at5 >= FLOOR.1,
        "search got worse on eval/search: top-1 {top1}/{n}, recall@{TOP} {at5}/{n}, floors {FLOOR:?}"
    );
    let (exact_first, _, exact_n) = shipped.get("exact");
    assert_eq!(
        exact_first, exact_n,
        "a query naming a key or a whole title must put that entry first"
    );
}
