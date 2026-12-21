/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Long entries: the 150 notes of eval/search bound into 15 handbooks of ten unrelated
//! notes each, under titles that say nothing. The questions ask about notes that start
//! past the head of their handbook, which one vector per entry never saw.

use super::*;

const HANDBOOKS: usize = 15;
/// Characters of a body the first vector covers.
const HEAD: usize = 1200;

#[tokio::test]
async fn search_eval_finds_what_a_long_entry_says_far_down() {
    let Some(model) = model_in("KYB_MODEL", "model") else {
        return;
    };
    let mut books: Vec<model::Entry> = (0..HANDBOOKS)
        .map(|i| model::Entry {
            key: format!("handbook-{i}"),
            title: format!("Operations handbook, part {i}"),
            ..Default::default()
        })
        .collect();
    let mut place = BTreeMap::new();
    for (i, note) in notes(&["base-more.jsonl", "base.jsonl"])
        .into_iter()
        .enumerate()
    {
        let book = &mut books[i % HANDBOOKS];
        place.insert(note.key, (book.key.clone(), book.body.chars().count()));
        book.body
            .push_str(&format!("## {}\n\n{}\n\n", note.title, note.body));
    }
    let (st, _dirs) = serve(&model, books).await;
    let sem = st.semantic.as_ref().unwrap();

    let (mut asked, mut by_pieces, mut by_heads) = (0, 0, 0);
    for q in questions(&eval_dir().join("questions.tsv")) {
        let at: Vec<&(String, usize)> = q.want.iter().map(|k| &place[k]).collect();
        if q.kind != "paraphrase" || at.iter().any(|(_, start)| *start < HEAD) {
            continue;
        }
        let right = |found: Vec<(String, f32)>| {
            found
                .iter()
                .any(|(k, _)| at.iter().any(|(book, _)| book == k))
        };
        asked += 1;
        by_pieces += right(sem.search(&q.text, TOP).await.unwrap()) as usize;
        by_heads += right(sem.search_heads(&q.text, TOP).await.unwrap()) as usize;
    }
    println!("far down in a long entry, first {TOP} of {HANDBOOKS}: {by_pieces} of {asked}, by the head alone {by_heads}");
    assert!(asked >= 10, "only {asked} questions reach past the head");
    assert!(
        by_pieces >= 30 && by_pieces >= by_heads + 15,
        "{by_pieces} and {by_heads} of {asked}"
    );
}

/// Two rebuilds at once, as when /reindex is called during the start: the older one stops,
/// and neither its vectors nor its progress show through the newer one's.
#[tokio::test]
async fn search_eval_an_overtaken_rebuild_stops() {
    let Some(model) = model_in("KYB_MODEL", "model") else {
        return;
    };
    let (st, _dirs) = serve(&model, vec![]).await;
    let sem = st.semantic.as_ref().unwrap();
    let docs = |text: &str| {
        (0..3)
            .map(|i| (format!("k{i}"), vec![format!("{text} {i}")]))
            .collect::<Vec<_>>()
    };
    let old = sem.begin_rebuild(docs("old text")).await;
    let new = sem.begin_rebuild(docs("new text")).await;
    assert_eq!(sem.finish_rebuild(old).await.unwrap(), 0);
    assert_eq!(sem.pending(), 3, "the newer rebuild has not started yet");
    assert_eq!(sem.finish_rebuild(new).await.unwrap(), 3);
    assert_eq!(sem.pending(), 0);
}
