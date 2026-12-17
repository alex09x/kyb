/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Which vector hits a hybrid search fuses with the lexical list.
//!
//! The vector side ranks the whole base and the fusion takes a fixed budget of
//! its best keys. A filtered search (a tag, a kind, a status, ...) must spend
//! that budget on keys that pass the filters: cutting the ranking first and
//! filtering afterwards loses a matching entry that ranks just below the cut,
//! and the search comes back empty although a larger limit finds it.

use crate::index::SearchOpts;

/// Whether the search narrows the base with any exact filter.
pub(crate) fn has_filters(opts: &SearchOpts) -> bool {
    !opts.tags.is_empty()
        || opts.kind.is_some()
        || opts.status.is_some()
        || opts.service.is_some()
        || opts.priority.is_some()
        || opts.assignee.is_some()
        || opts.parent_task.is_some()
}

/// The first `budget` keys of `ranked` (best first) that `keep` accepts, in
/// rank order. `keep` is asked only until the budget is spent.
pub(crate) fn pick(
    ranked: Vec<(String, f32)>,
    budget: usize,
    mut keep: impl FnMut(&str) -> bool,
) -> Vec<(String, f32)> {
    let mut picked = Vec::with_capacity(budget.min(ranked.len()));
    for (key, sim) in ranked {
        if picked.len() >= budget {
            break;
        }
        if keep(&key) {
            picked.push((key, sim));
        }
    }
    picked
}

#[cfg(test)]
#[path = "semantic_pick_tests.rs"]
mod tests;
