/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The order of equally good hits, and which hits are no answer at all.

use super::{Hit, SearchIndex};
use anyhow::Result;
use std::collections::HashMap;
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{BooleanQuery, Occur, Query, RangeQuery};
use tantivy::{DocAddress, Searcher};

/// The share of a question's rare words an entry has to hold to answer it by words alone.
const WORDS: f64 = 0.4;

impl SearchIndex {
    /// Whether any live entry is past its term.
    pub fn some_expired(&self) -> bool {
        let now = std::ops::Bound::Included(chrono::Utc::now().timestamp());
        let past = RangeQuery::new_i64_bounds("expires_at".to_string(), std::ops::Bound::Unbounded, now);
        let live = RangeQuery::new_u64("is_head".to_string(), 1..2);
        let both = BooleanQuery::new(vec![(Occur::Must, Box::new(past)), (Occur::Must, Box::new(live))]);
        self.generation().searcher.search(&both, &Count).is_ok_and(|n| n > 0)
    }

    /// The best `limit` documents; of equal ones the newest first. Left to itself the
    /// index orders equals by where they lie on disk, which changes from run to run.
    pub(super) fn ranked(&self, searcher: &Searcher, query: &dyn Query, limit: usize) -> Result<Vec<(f32, DocAddress)>> {
        let mut fetch = limit;
        let mut top = searcher.search(query, &TopDocs::with_limit(fetch))?;
        // a tie across the cut is settled only once all of its members are here
        while top.len() == fetch && fetch > 0 {
            fetch *= 2;
            top = searcher.search(query, &TopDocs::with_limit(fetch))?;
            if top.len() <= limit || top.last().map(|t| t.0) != Some(top[limit - 1].0) {
                break;
            }
        }
        let mut columns = HashMap::new();
        let mut rows = Vec::with_capacity(top.len());
        for (score, addr) in top {
            let column = match columns.entry(addr.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(searcher.segment_reader(addr.segment_ord).fast_fields().u64("seq")?)
                }
            };
            rows.push((score, column.first(addr.doc_id).unwrap_or(0), addr));
        }
        rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        rows.truncate(limit);
        Ok(rows.into_iter().map(|(score, _, addr)| (score, addr)).collect())
    }

    /// Whether `hit` can be an answer to `question`: close enough by meaning, or holding
    /// enough of its rare words. `related` is the model's bar; None leaves meaning alone
    /// to decide nothing.
    pub fn answers(&self, question: &str, hit: &Hit, related: Option<f32>) -> bool {
        near(hit, related) || self.held(question, hit).is_none_or(|share| share >= WORDS)
    }

    /// [`Self::answers`] for text nobody asked to see: a question of common words alone,
    /// which gives nothing to judge by, brings nothing.
    pub fn on_topic(&self, question: &str, hit: &Hit, related: Option<f32>) -> bool {
        near(hit, related) || self.held(question, hit).is_some_and(|share| share >= WORDS)
    }

    /// The share of the question's rare words in the hit; None when it has none.
    fn held(&self, question: &str, hit: &Hit) -> Option<f64> {
        let asked = self.terms(question);
        let all: f64 = asked.iter().map(|w| self.rarity(w)).sum();
        if all == 0.0 {
            return None;
        }
        let text = [
            &hit.key, &hit.title, &hit.body, &hit.service, &hit.resolution, &hit.detection, &hit.status, &hit.severity,
            &hit.priority, &hit.assignee, &hit.blocked_reason, &hit.tags.join(" "), &hit.hosts.join(" "),
            &hit.knowledge.join(" "), &hit.deadline.waits_on,
        ]
        .map(String::as_str)
        .join("\n");
        let held = self.terms(&text);
        Some(asked.intersection(&held).map(|w| self.rarity(w)).sum::<f64>() / all)
    }
}

fn near(hit: &Hit, related: Option<f32>) -> bool {
    hit.cosine.is_some_and(|cosine| related.is_none_or(|bar| cosine >= bar))
}
