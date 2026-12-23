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

fn scored(scores: &[f64]) -> Vec<(String, f64)> {
    scores.iter().enumerate().map(|(i, s)| (format!("k{i}"), *s)).collect()
}

fn keys(scored: &[(String, f64)]) -> Vec<&str> {
    scored.iter().map(|(key, _)| key.as_str()).collect()
}

#[test]
fn both_the_model_and_the_order_before_it_count() {
    let mut order = scored(&[0.9, 0.8, 0.2, 0.1]);
    blend(&mut order, &[-4.0, 6.0, 5.0]);
    assert_eq!(keys(&order), ["k1", "k2", "k0", "k3"], "k3 was not read and stays behind");
    // a model that sees no difference leaves the order alone
    let mut order = scored(&[0.9, 0.8, 0.7]);
    blend(&mut order, &[1.5, 1.5, 1.5]);
    assert_eq!(keys(&order), ["k0", "k1", "k2"]);
    blend(&mut order, &[]);
    assert_eq!(order.len(), 3);
}

/// Thirty hits in their order.
fn thirty() -> Vec<(String, f64)> {
    (0..30).map(|i| (format!("k{i}"), 1.0 - i as f64 / 30.0)).collect()
}

fn text(key: &str) -> String {
    format!("Text of {key}.")
}

#[tokio::test]
async fn the_first_hits_are_read_and_the_rest_stays() {
    let mut order = thirty();
    let model = Arc::new(Reranker::of(Model::Fixed(|question, text| {
        assert_eq!(question, "which one");
        Ok(if text.contains("k20.") || text.contains("k29.") { 9.0 } else { 0.0 })
    })));
    assert!(model.reorder("which one", &mut order, text).await);
    assert_eq!(keys(&order)[..3], ["k20", "k0", "k1"], "read and liked");
    assert_eq!(keys(&order)[24..], ["k24", "k25", "k26", "k27", "k28", "k29"], "never read");
}

#[tokio::test]
async fn without_an_answer_of_the_model_the_order_stays() {
    let before = thirty();
    let broken = Arc::new(Reranker::of(Model::Fixed(|_, _| bail!("no"))));
    let mut order = before.clone();
    assert!(!broken.reorder("q", &mut order, text).await);
    assert_eq!(order, before);

    let busy = Arc::new(Reranker::of(Model::Fixed(|_, _| Ok(1.0))));
    let turn = busy.turn.clone().acquire_owned().await.unwrap();
    assert!(!busy.reorder("q", &mut order, text).await);
    assert_eq!(order, before);
    drop(turn);
    assert!(busy.reorder("q", &mut order, text).await, "free again");
}

/// The pinned model, when the machine has it: `KYB_RERANKER=<dir>`.
#[test]
fn the_pinned_model_tells_an_answer_from_the_same_topic() {
    let Some(dir) = std::env::var_os("KYB_RERANKER") else {
        eprintln!("the_pinned_model_tells_an_answer_from_the_same_topic: KYB_RERANKER is not set, skipped");
        return;
    };
    let model = Reranker::load(Path::new(&dir)).unwrap();
    let texts = [
        "The relay was moved to another rack in spring.",
        "The relay listens on port 7001.",
        "Restart the relay after every update.",
    ]
    .map(String::from);
    for question in ["Which port does the relay use?", "Welchen Port benutzt das Relay?", "Какой порт у relay?"] {
        let read = model.model.lock().unwrap().read(question, &texts).unwrap();
        eprintln!("{question} {read:?}");
        assert!(read[1] > read[0] && read[1] > read[2], "{question}: {read:?}");
    }
}
