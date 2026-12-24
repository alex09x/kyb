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
//! recall@5 (an expected key is among the first five). Then it sweeps what the
//! words count against the meaning, on the same candidates. The constants of fusion.rs
//! were chosen on other questions; this base only holds them to its floors.
//!
//! Needs the embedding model and skips without it, like the golden vector; the
//! CI job that has the model runs it, and the floors at the end turn a drop in
//! quality into a failed build:
//!     KYB_MODEL=<dir with model.onnx and tokenizer.json> scripts/eval-search.sh
//!
//! languages_eval asks the same thirty questions in fourteen languages of the English base
//! grown by base-more.jsonl, with the model in KYB_MULTILINGUAL_MODEL
//! (scripts/multilingual-model.sh). A question whose expected key is `-` has no answer in
//! the base: it is left out of the scores, and only the similarity of its nearest entry is
//! printed, next to that of the answerable ones. With KYB_MODEL set as well, the same model is
//! then put beside the main one (search_eval_beside.rs).

use crate::api_tests::call;
use crate::{
    auth, build_app, build_state_with, config, exact_match, fusion, index, model, store, vectors, AppState,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TOP: usize = 5;
/// As many candidates per side as the server fuses.
const CANDIDATES: usize = 24;
/// What the shipped search must keep over all questions: (top-1, recall@5). The margin absorbs int8
/// arithmetic differing slightly between CPUs.
const FLOOR: (usize, usize) = (59, 78);
/// What each language must keep of its thirty questions in recall@5: two
/// or more below what the pinned Arctic model found, since int8 arithmetic differs
/// slightly between CPUs.
const LANGUAGE_FLOORS: [(&str, usize); 15] = [
    ("en", 23),
    ("ru", 17),
    ("fr", 22),
    ("de", 23),
    ("es", 22),
    ("pt", 21),
    ("it", 22),
    ("pl", 18),
    ("tr", 9),
    ("zh", 17),
    ("ja", 16),
    ("ko", 17),
    ("ar", 18),
    ("hi", 16),
    ("mixed", 14),
];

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

/// The model directory `var` names, or `fallback` in the repository; None without a model there.
fn model_in(var: &str, fallback: &str) -> Option<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let model = std::env::var(var).unwrap_or_else(|_| root.join(fallback).display().to_string());
    if Path::new(&model).join("model.onnx").is_file() {
        return Some(model);
    }
    eprintln!("skipped, no model.onnx in {model} (set {var})");
    None
}

#[tokio::test]
async fn search_eval() {
    let Some(model) = model_in("KYB_MODEL", "model") else {
        return;
    };
    let shipped = evaluate(&model, &["base.jsonl"], "questions.tsv").await;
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

/// A question in any of these languages finds the English entry that answers it.
#[tokio::test]
async fn languages_eval() {
    let Some(model) = model_in("KYB_MULTILINGUAL_MODEL", "multilingual-model") else {
        return;
    };
    let bases = ["base.jsonl", "base-more.jsonl"];
    let shipped = evaluate(&model, &bases, "questions-languages.tsv").await;
    let low: Vec<String> = LANGUAGE_FLOORS
        .iter()
        .filter(|(kind, floor)| shipped.get(kind).1 < *floor)
        .map(|(kind, floor)| format!("{kind} {} (floor {floor})", shipped.cell(kind)))
        .collect();
    assert!(
        low.is_empty(),
        "recall@{TOP} below the floor: {}",
        low.join(", ")
    );
}

fn eval_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("eval/search")
}

/// The notes in `bases`, files of eval/search.
fn notes(bases: &[&str]) -> Vec<model::Entry> {
    let mut out = vec![];
    for base in bases {
        let lines = std::fs::read_to_string(eval_dir().join(base)).unwrap();
        for line in lines.lines().filter(|l| !l.trim().is_empty()) {
            let v: Value = serde_json::from_str(line).unwrap();
            let text = |field: &str| v[field].as_str().unwrap().to_string();
            out.push(model::Entry {
                key: text("key"),
                title: text("title"),
                body: text("body"),
                tags: serde_json::from_value(v["tags"].clone()).unwrap(),
                ..Default::default()
            });
        }
    }
    out
}

/// A server started over a canon that already holds `entries`, all of them embedded. The
/// directories live as long as the returned guards.
async fn serve(
    model: &str,
    entries: Vec<model::Entry>,
) -> (Arc<AppState>, [tempfile::TempDir; 2]) {
    serve_with(model, None, entries).await
}

/// The same with another model beside the main one.
async fn serve_with(
    model: &str,
    beside: Option<&str>,
    entries: Vec<model::Entry>,
) -> (Arc<AppState>, [tempfile::TempDir; 2]) {
    let data = tempfile::tempdir().unwrap();
    let idx = tempfile::tempdir().unwrap();
    let cfg = config::Config {
        data_dir: data.path().to_path_buf(),
        index_dir: idx.path().to_path_buf(),
        audit_path: idx.path().join("audit.jsonl"),
        model_dir: model.into(),
        multilingual_dir: beside.map(PathBuf::from),
        addr: String::new(),
    };
    let store = store::Store::open(data.path()).unwrap();
    for entry in entries {
        entry.validate().unwrap();
        store.upsert(entry, "2026-12-21").unwrap();
    }
    let st = build_state_with(&cfg, auth::Auth::off()).unwrap();
    let jobs = vectors::begin_rebuild(&st).await;
    let two = beside.is_some() && !st.semantic.as_ref().unwrap().multilingual;
    assert_eq!(jobs.len(), 1 + usize::from(two), "every model must load");
    vectors::finish_rebuild(&st, jobs).await;
    assert_eq!(st.semantic.as_ref().unwrap().pending(), 0);
    (st, [data, idx])
}

/// Asks every question of a fresh server over `bases`, prints the tables and returns the
/// scores of the search as shipped.
async fn evaluate(model: &str, bases: &[&str], file: &str) -> Tally {
    let entries = notes(bases);
    let titles: Vec<(String, String)> =
        entries.iter().map(|e| (e.key.clone(), e.title.clone())).collect();
    let (st, _dirs) = serve(model, entries).await;
    let sem = st.semantic.as_ref().unwrap();
    let app = build_app(st.clone());
    let qs = questions(&eval_dir().join(file));

    let keys_of = |v: &Value| -> Vec<String> {
        let hits = v["hits"].as_array().unwrap();
        hits.iter()
            .map(|h| h["key"].as_str().unwrap().to_string())
            .collect()
    };
    let enc = |q: &str| -> String { q.bytes().map(|b| format!("%{b:02X}")).collect() };

    // the similarity of the nearest entry by kind of question, and the vector side's time
    let mut nearest: BTreeMap<String, Vec<f32>> = BTreeMap::new();
    let mut took: Vec<f32> = vec![];

    let (mut lexical, mut vector, mut shipped) =
        (Tally::default(), Tally::default(), Tally::default());
    let (mut by_place, mut no_exact_rule) = (Tally::default(), Tally::default());
    let weights = [0.5, 0.6, 0.7, 0.8, 0.9];
    // by weight of the words, over the same candidates the server orders
    let mut sweep: Vec<Tally> = weights.iter().map(|_| Tally::default()).collect();
    let mut misses: Vec<String> = vec![];
    for q in &qs {
        let asked = std::time::Instant::now();
        let near = sem.search(&q.text, CANDIDATES).await.unwrap();
        took.push(asked.elapsed().as_secs_f32() * 1000.0);
        nearest.entry(q.kind.clone()).or_default().push(near[0].1);
        if q.want == ["-"] {
            continue;
        }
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
        let (_, v) = call(&app, "GET", &format!("/search?q={}&limit={TOP}&features=none", enc(&q.text)), None).await;
        by_place.add(&q.kind, &keys_of(&v), &q.want);
        let near_keys: Vec<String> = near.iter().map(|(k, _)| k.clone()).collect();
        vector.add(&q.kind, &near_keys, &q.want);

        let opts = index::SearchOpts {
            limit: CANDIDATES,
            plain: true,
            ..Default::default()
        };
        let mut candidates = st.index.search(&q.text, &opts).unwrap();
        let lex: Vec<String> = candidates.iter().map(|h| h.key.clone()).collect();
        for key in near_keys.iter().filter(|k| !lex.contains(k)) {
            candidates.extend(st.index.get_live(key, &opts).unwrap());
        }
        let words = st.index.together(&st.index.asked(&q.text), candidates.iter(), fusion::TOGETHER).unwrap();
        let share = |key: &str| words.get(key).map_or(&[][..], |held| &held.shares);
        let order = |weight| -> Vec<String> {
            fusion::scored(&lex, &near, weight, share).into_iter().map(|(key, _)| key).collect()
        };
        let named = exact_match(
            &q.text,
            titles.iter().map(|(k, t)| (k.as_str(), t.as_str())),
        );
        no_exact_rule.add(&q.kind, &order(fusion::WORDS), &q.want);
        for (weight, tally) in weights.iter().zip(&mut sweep) {
            let mut fused = order(*weight);
            // the server puts an exact key or title first; so does the sweep
            if let Some(i) = named {
                let key = titles[i].0.clone();
                fused.retain(|f| *f != key);
                fused.insert(0, key);
            }
            tally.add(&q.kind, &fused, &q.want);
        }
    }

    let kinds: Vec<&str> = shipped.0.keys().map(String::as_str).collect();
    let line = |name: &str, cells: Vec<String>| {
        let cells: String = cells.iter().map(|c| format!(" {c:>14}")).collect();
        println!("{name:<20}{cells}");
    };
    println!(
        "\neval/search: {} entries, {} questions, model {model}",
        titles.len(),
        qs.len()
    );
    println!("each cell: top-1 / recall@{TOP} of questions\n");
    line("", kinds.iter().map(|k| k.to_string()).collect());
    let rows = [
        ("lexical (BM25)", &lexical),
        ("vector", &vector),
        ("by place (0.10.11)", &by_place),
        ("no exact rule", &no_exact_rule),
        ("as shipped", &shipped),
    ];
    for (name, t) in rows {
        line(name, kinds.iter().map(|k| t.cell(k)).collect());
    }
    println!("shipped: the words count {}, the meaning the rest (+ exact key or title first)", fusion::WORDS);
    println!("\nwhat the words count, top-1 / recall@{TOP} over all questions:");
    for (weight, tally) in weights.iter().zip(&sweep) {
        println!("{weight:>6}{:>14}", tally.cell("all"));
    }
    if !misses.is_empty() {
        println!("\nnot first in the shipped search:");
        for m in &misses {
            println!("{m}");
        }
    }

    let at = |v: &[f32], p: f32| v[((v.len() - 1) as f32 * p).round() as usize];
    println!("\nsimilarity of the nearest entry, p10 / p50 / p90:");
    for (kind, sims) in &mut nearest {
        sims.sort_by(f32::total_cmp);
        println!(
            "  {kind:<14} {:.3} {:.3} {:.3}",
            at(sims, 0.1),
            at(sims, 0.5),
            at(sims, 0.9)
        );
    }
    took.sort_by(f32::total_cmp);
    println!(
        "vector search, ms: p50 {:.1} p95 {:.1}",
        at(&took, 0.5),
        at(&took, 0.95)
    );
    shipped
}

#[path = "search_eval_beside.rs"]
mod beside;
#[path = "search_eval_long.rs"]
mod long;
