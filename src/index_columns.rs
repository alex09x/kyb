/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What many documents have in the fast columns: a search as of a day looks at every version
//! written until then, and a stored document takes a block of the store to decompress.

use anyhow::Result;
use std::collections::HashMap;
use tantivy::{DocAddress, Searcher, SegmentOrdinal};

/// Which of `addrs` lie in each segment.
fn by_segment(addrs: &[DocAddress]) -> HashMap<SegmentOrdinal, Vec<usize>> {
    let mut out: HashMap<SegmentOrdinal, Vec<usize>> = HashMap::new();
    for (at, addr) in addrs.iter().enumerate() {
        out.entry(addr.segment_ord).or_default().push(at);
    }
    out
}

/// The place of each document in the order of writing.
pub(super) fn seqs(searcher: &Searcher, addrs: &[DocAddress]) -> Result<Vec<u64>> {
    let mut out = vec![0; addrs.len()];
    for (segment, places) in by_segment(addrs) {
        let column = searcher.segment_reader(segment).fast_fields().u64("seq")?;
        for at in places {
            out[at] = column.first(addrs[at].doc_id).unwrap_or(0);
        }
    }
    Ok(out)
}

/// The key of each document. The keys of a segment are gone through once, in their order: one
/// looked up by itself unpacks a block of them.
pub(super) fn keys(searcher: &Searcher, addrs: &[DocAddress]) -> Result<Vec<String>> {
    let mut out = vec![String::new(); addrs.len()];
    for (segment, places) in by_segment(addrs) {
        let Some(column) = searcher.segment_reader(segment).fast_fields().str("key")? else { continue };
        let number = |at: usize| Some((column.term_ords(addrs[at].doc_id).next()?, at));
        let mut wanted: Vec<(u64, usize)> = places.into_iter().filter_map(number).collect();
        wanted.sort_unstable();
        let mut wanted = wanted.into_iter().peekable();
        let mut all = column.dictionary().stream()?;
        while wanted.peek().is_some() && all.advance() {
            while let Some((_, at)) = wanted.next_if(|(number, _)| *number == all.term_ord()) {
                out[at] = std::str::from_utf8(all.key())?.to_string();
            }
        }
    }
    Ok(out)
}
