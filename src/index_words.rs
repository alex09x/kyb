/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Words as the index sees them, for comparing two texts outside a search.

use super::{SearchIndex, ANALYZER};
use std::collections::BTreeSet;
use tantivy::Term;

/// Words that say nothing about the subject. Stemmed, like the terms they are taken from.
const COMMON: [&str; 58] = [
    "a", "an", "and", "ani", "are", "as", "at", "be", "befor", "but", "by", "can", "do", "doe", "for",
    "from", "has", "have", "how", "if", "in", "into", "is", "it", "its", "may", "must", "new", "no", "not",
    "now", "of", "on", "onc", "one", "or", "our", "so", "that", "the", "their", "then", "they", "this", "to",
    "was", "we", "what", "when", "where", "which", "who", "whi", "will", "with", "you", "your", "there",
];

impl SearchIndex {
    /// The distinct stemmed words of `text`, common ones left out.
    pub fn terms(&self, text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let Some(mut analyzer) = self.index.tokenizers().get(ANALYZER) else { return out };
        let mut stream = analyzer.token_stream(text);
        while stream.advance() {
            let word = &stream.token().text;
            if !COMMON.contains(&word.as_str()) {
                out.insert(word.clone());
            }
        }
        out
    }

    /// How much sharing `word` says: next to nothing when every entry has it.
    pub fn rarity(&self, word: &str) -> f64 {
        let searcher = self.reader.searcher();
        let having = [self.fields.body, self.fields.title]
            .iter()
            .filter_map(|f| searcher.doc_freq(&Term::from_field_text(*f, word)).ok())
            .max()
            .unwrap_or(0) as f64;
        (1.0 + (searcher.num_docs() as f64 + 1.0) / (having + 1.0)).ln()
    }
}
