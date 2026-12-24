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
const COMMON: [&str; 89] = [
    "a", "about", "also", "an", "and", "ani", "are", "as", "at", "be", "been", "befor", "but", "by", "can",
    "could", "did", "do", "doe", "done", "for", "from", "had", "has", "have", "he", "her", "him", "his", "how",
    "i", "if", "in", "into", "is", "it", "its", "just", "mani", "may", "me", "might", "much", "must", "my",
    "new", "no", "not", "now", "of", "on", "onc", "one", "or", "our", "she", "should", "so", "some", "such",
    "than", "that", "the", "their", "them", "then", "there", "these", "they", "this", "those", "to", "veri",
    "was", "we", "were", "what", "when", "where", "which", "who", "whi", "whom", "whose", "will", "with",
    "would", "you", "your",
];

/// Whether a word, stemmed, says something about the subject.
pub fn tells(word: &str) -> bool {
    !COMMON.contains(&word)
}

impl SearchIndex {
    /// The distinct stemmed words of `text`, common ones left out.
    pub fn terms(&self, text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let Some(mut analyzer) = self.index.tokenizers().get(ANALYZER) else { return out };
        let mut stream = analyzer.token_stream(text);
        while stream.advance() {
            let word = &stream.token().text;
            if tells(word) {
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
            .unwrap_or(0);
        self.rarity_of(having as usize)
    }

    /// [`Self::rarity`] of what `having` entries have.
    pub fn rarity_of(&self, having: usize) -> f64 {
        (1.0 + (self.reader.searcher().num_docs() as f64 + 1.0) / (having as f64 + 1.0)).ln()
    }

    /// The rarity of a word no entry has: no word is worth more.
    pub fn rarest(&self) -> f64 {
        (2.0 + self.reader.searcher().num_docs() as f64).ln()
    }
}
