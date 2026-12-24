/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What a question asks, in the words of the index, and what each of them is worth.

use super::names::Named;
use super::SearchIndex;
use std::collections::{BTreeMap, BTreeSet};

/// So many words as rare as a word of the base can be are a whole question, however long the
/// request around them. "Look it up in the notes first and tell me briefly" names nothing, but its
/// words counted as missing from every entry, and with them all what the question did name came to
/// nothing. Where the question is found among the parts of the text it changes little.
const WHOLE: f64 = 4.0;

/// And so many are the least a part of a text asks: what holds both words of "Thanks a lot!"
/// answers nothing.
const PART: f64 = 1.5;

/// Of a long text the parts that say the most are looked at.
const PARTS: usize = 8;

/// A code the base has counts as so many words as rare as it is, its own words among them: it
/// alone is a whole question. "The supplier asks when we pay INV-00595, can you see whether it
/// was approved" is about that invoice, but any other entry on paying suppliers shares more
/// words with it.
const CODE: f64 = WHOLE;

/// Words of a question, each with the part of it that it makes.
pub type Words = BTreeMap<String, f64>;

/// The rare words of a question and what each is worth, worked out once for all the hits.
pub struct Asked {
    /// Its words, each with its worth; of a code also what it is worth beyond them.
    pub(super) words: Vec<(String, f64)>,
    /// Each of its words, and each way entries write a code of it.
    pub(super) rows: Vec<Row>,
    /// The question looked at whole, and after it the parts of its text that may be all it asks.
    pub(super) views: Vec<View>,
    /// Rare words were left out of it: a question of nothing else is no question of common words.
    pub(super) apart: bool,
}

/// Words side by side, and the numbers of what an entry that has them holds of the question.
pub(super) struct Row {
    pub words: Vec<String>,
    pub holds: Vec<usize>,
}

/// The question, or a part of it that may be all it asks.
pub(super) struct View {
    /// By the number of a word, whether it belongs here.
    has: Vec<bool>,
    /// What its words are worth together.
    pub all: f64,
    /// What an entry that answers it holds at the least.
    pub whole: f64,
}

impl View {
    /// What those of the words `held` that belong here are worth.
    pub fn worth(&self, asked: &Asked, held: impl Iterator<Item = usize>) -> f64 {
        held.filter(|word| self.has[*word]).map(|word| asked.words[word].1).sum()
    }

    /// What its words no more than `within` apart are worth together, where that is the most, and
    /// the first of them there. `found` are places with the word standing there, in their order.
    pub fn densest(&self, asked: &Asked, found: &[(u32, usize)], within: u32) -> (f64, usize) {
        let here: Vec<(u32, usize)> = found.iter().copied().filter(|(_, word)| self.has[*word]).collect();
        let mut inside = vec![0; asked.words.len()];
        let (mut first, mut sum, mut best) = (0, 0.0, (0.0, 0));
        for &(at, word) in &here {
            inside[word] += 1;
            if inside[word] == 1 {
                sum += asked.words[word].1;
            }
            while at - here[first].0 >= within {
                let gone = here[first].1;
                inside[gone] -= 1;
                if inside[gone] == 0 {
                    sum -= asked.words[gone].1;
                }
                first += 1;
            }
            // rounded: what was added and taken away again leaves a trace in the last digits
            if (sum - best.0) * 1e6 > 1.0 {
                best = (sum, here[first].0 as usize);
            }
        }
        best
    }
}

impl Asked {
    /// All its words. The parts add up to more than one when the question is a long one, see
    /// [`WHOLE`].
    pub fn words(&self) -> Words {
        let whole = self.views[0].whole;
        self.words.iter().map(|(word, worth)| (word.clone(), worth / whole)).collect()
    }
}

impl SearchIndex {
    #[cfg(test)]
    pub fn asked(&self, question: &str) -> Asked {
        self.asked_of(question, &crate::asking::parts(question), &Named::default(), &BTreeSet::new())
    }

    /// What `question` asks about, whole and by its `parts` (asking.rs), the codes `named` found
    /// in the base counting as such, and the words `but` left out: whoever judges a hit by them
    /// does it apart.
    pub fn asked_of(&self, question: &str, parts: &[&str], named: &Named, but: &BTreeSet<String>) -> Asked {
        let mut words: Vec<(String, f64)> =
            self.terms(question).into_iter().filter(|w| !but.contains(w)).map(|w| (w.clone(), self.rarity(&w))).collect();
        let mut rows: Vec<Row> = words.iter().enumerate().map(|(nth, (w, _))| Row { words: vec![w.clone()], holds: vec![nth] }).collect();
        let number: BTreeMap<String, usize> = words.iter().enumerate().map(|(nth, (w, _))| (w.clone(), nth)).collect();
        for code in &named.codes {
            let mut holds: Vec<usize> = code.words.iter().filter_map(|w| number.get(w).copied()).collect();
            let beyond = CODE * code.rarity - holds.iter().map(|word| words[*word].1).sum::<f64>();
            if beyond > 0.0 {
                holds.push(words.len());
                // no word of the index has a space in it
                words.push((format!("{} ", code.text), beyond));
            }
            rows.extend(code.rows.iter().map(|words| Row { words: words.clone(), holds: holds.clone() }));
        }
        let most = WHOLE * self.rarest();
        let all: f64 = words.iter().map(|(_, worth)| worth).sum();
        let mut views = vec![View { has: vec![true; words.len()], all, whole: all.min(most) }];
        for part in parts {
            let there = self.terms(part);
            let mut has: Vec<bool> = words.iter().map(|(w, _)| there.contains(w)).collect();
            for (nth, (text, _)) in words.iter().enumerate().skip(number.len()) {
                has[nth] = part.contains(text.trim_end());
            }
            let worth: f64 = words.iter().zip(&has).filter(|(_, has)| **has).map(|((_, worth), _)| worth).sum();
            if worth > 0.0 && !views.iter().any(|view| view.has == has) {
                let all = worth.max(PART * self.rarest());
                views.push(View { has, all, whole: all.min(most) });
            }
        }
        views[1..].sort_by(|a, b| b.all.total_cmp(&a.all));
        views.truncate(1 + PARTS);
        Asked { words, rows, views, apart: !but.is_empty() }
    }
}
