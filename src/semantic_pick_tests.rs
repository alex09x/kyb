/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{has_filters, pick};
use crate::index::{Hit, SearchOpts};
use crate::passes_filters;

fn ranking(n: usize) -> Vec<(String, f32)> {
    (0..n).map(|i| (format!("note-{i}"), 1.0 - i as f32 / 100.0)).collect()
}

#[test]
fn a_matching_key_below_the_budget_is_still_picked() {
    // the one tagged note ranks 26th of 40; the budget is 24
    let picked = pick(ranking(40), 24, |k| k == "note-25");
    let keys: Vec<&str> = picked.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["note-25"]);
}

#[test]
fn the_budget_counts_only_kept_keys_and_keeps_rank_order() {
    let picked = pick(ranking(100), 3, |k| k.ends_with('7'));
    let keys: Vec<&str> = picked.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["note-7", "note-17", "note-27"]);
}

#[test]
fn the_filter_is_not_asked_past_the_budget() {
    let mut asked = 0;
    pick(ranking(100), 2, |_| {
        asked += 1;
        true
    });
    assert_eq!(asked, 2);
}

// The index folds tags and services with to_lowercase; the check on a picked
// key must agree, or a key the index let through is refused after it took a
// place in the budget.
#[test]
fn filters_fold_non_ascii_case_like_the_index() {
    let hit = Hit {
        tags: vec!["café".into()],
        service: "zürich-api".into(),
        ..Default::default()
    };
    let tag = SearchOpts { tags: vec!["CAFÉ".into()], ..Default::default() };
    assert!(passes_filters(&tag, &hit));
    let service = SearchOpts { service: Some("ZÜRICH-API".into()), ..Default::default() };
    assert!(passes_filters(&service, &hit));
    let other = SearchOpts { tags: vec!["CAFE".into()], ..Default::default() };
    assert!(!passes_filters(&other, &hit));
}

#[test]
fn any_exact_filter_counts_as_a_filter() {
    assert!(!has_filters(&SearchOpts::default()));
    assert!(has_filters(&SearchOpts { tags: vec!["db".into()], ..Default::default() }));
    assert!(has_filters(&SearchOpts { kind: Some("task".into()), ..Default::default() }));
    assert!(has_filters(&SearchOpts { service: Some("api".into()), ..Default::default() }));
    assert!(has_filters(&SearchOpts { parent_task: Some("t".into()), ..Default::default() }));
}
