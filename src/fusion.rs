/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! One order out of the hits by words and the hits by meaning.
//!
//! Joining the two lists by place weighs a sure hit and a guess the same. A vector averages
//! what its text says, so among entries of many unrelated facts the whole list by meaning is
//! a guess, while the words of the question stand there in one sentence; for a question in
//! other words it is the other way round. So each side counts by how strong its match is.
//!
//! How strong the words of an entry are shows against the other entries: words that eight of
//! them have as well tell none of them apart, and then the meaning decides.
//!
//! A question often comes with words around it: "Going by our notes, …", "Could you tell me …".
//! No entry has those, so the right one seems to hold a half of what was asked, as many others
//! do. So an entry is measured by the whole text and by each part that may be all it asks
//! (asking.rs), and the one by which it stands out the most counts.
//!
//! The numbers were chosen on public question sets that have no part in eval/search.

use std::collections::HashMap;

/// What the words count in the order; the meaning counts the rest.
pub const WORDS: f64 = 0.65;
/// The share of the words counts only as far as it is above that of the entry with the eighth most
/// of them. Raised to a power instead, so that much counts for more and little for less, it would
/// put long texts that hold the words of a question by chance above the one that answers it.
const CROWD: usize = 8;
/// And only as far as it is above this: one word of five is a stray one, whoever has it.
const STRAY: f64 = 0.2;
/// Words of a question no further apart than this in an entry speak of one thing: about a sentence.
/// Counted over the whole entry instead, long entries win questions they do not answer.
pub const TOGETHER: u32 = 25;
/// The similarity at this place of the list by meaning is one any entry of the base has.
const BACKGROUND: usize = 24;

/// What the similarities of a base are measured by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    background: f32,
    nearest: f32,
}

impl Scale {
    /// `semantic` are the entries by similarity, the nearest first.
    pub fn of(semantic: &[(String, f32)]) -> Option<Scale> {
        let background = semantic[..semantic.len().min(BACKGROUND)].last()?.1;
        Some(Scale { background, nearest: semantic[0].1 })
    }

    /// 0 for the similarity any entry has, 1 for that of the nearest, below 0 for less.
    pub fn place(&self, similarity: f32) -> f64 {
        if self.nearest > self.background {
            return f64::from((similarity - self.background) / (self.nearest - self.background));
        }
        // all of them equally near: each is as good as the nearest
        f64::from(u8::from(similarity >= self.nearest))
    }
}

/// The candidates of both sides with what they count, from 0 to 1, best first. `words` tells
/// the share of the question's rare words standing together in an entry, of the question whole
/// and of each part that may be all it asks (`Held::shares`); the one by which an entry stands
/// out the most counts. Similarity counts from 0 at [`BACKGROUND`] to 1 at the nearest
/// entry: every model spreads its cosines differently, and this way none needs a scale of
/// its own. Equal entries keep the order of the words.
pub fn scored<'a>(
    lexical: &[String],
    semantic: &[(String, f32)],
    weight: f64,
    words: impl Fn(&str) -> &'a [f64],
) -> Vec<(String, f64)> {
    let Some(scale) = Scale::of(semantic) else { return by_place(lexical.to_vec()) };
    let meaning: HashMap<&str, f64> = semantic.iter().map(|(key, similarity)| (key.as_str(), scale.place(*similarity).max(0.0))).collect();
    let mut found: Vec<(&String, &[f64])> = vec![];
    for key in lexical.iter().chain(semantic.iter().map(|(key, _)| key)) {
        if !found.iter().any(|(seen, _)| *seen == key) {
            found.push((key, words(key)));
        }
    }
    let views = found.iter().map(|(_, shares)| shares.len()).max().unwrap_or(0);
    let crowd = |view: usize| {
        let mut shares: Vec<f64> = found.iter().filter_map(|(_, shares)| shares.get(view).copied()).collect();
        shares.sort_by(|a, b| b.total_cmp(a));
        shares.get(CROWD - 1).map_or(STRAY, |share| share.max(STRAY))
    };
    let common: Vec<f64> = (0..views).map(crowd).collect();
    let count = |(key, shares): &(&String, &[f64])| {
        let words = shares.iter().zip(&common).map(|(share, common)| share - common).fold(0.0, f64::max);
        let meaning = meaning.get(key.as_str()).copied().unwrap_or(0.0);
        (key.to_string(), weight * words + (1.0 - weight) * meaning)
    };
    let mut scored: Vec<(String, f64)> = found.iter().map(count).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored
}

/// An order that came without scores: from 1 for the first evenly down.
pub fn by_place(keys: Vec<String>) -> Vec<(String, f64)> {
    let step = 1.0 / keys.len().max(BACKGROUND) as f64;
    keys.into_iter().enumerate().map(|(place, key)| (key, 1.0 - place as f64 * step)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn order(lexical: &[String], semantic: &[(String, f32)], weight: f64, words: impl Fn(&str) -> f64) -> Vec<String> {
        by_parts(lexical, semantic, weight, |key| vec![words(key)])
    }

    fn by_parts(lexical: &[String], semantic: &[(String, f32)], weight: f64, words: impl Fn(&str) -> Vec<f64>) -> Vec<String> {
        let keys = lexical.iter().chain(semantic.iter().map(|(key, _)| key));
        let shares: HashMap<&str, Vec<f64>> = keys.map(|key| (key.as_str(), words(key))).collect();
        scored(lexical, semantic, weight, |key| &shares[key]).into_iter().map(|(key, _)| key).collect()
    }

    /// Thirty entries by meaning, "near-00" the nearest.
    fn near() -> Vec<(String, f32)> {
        (0..30).map(|i| (format!("near-{i:02}"), 0.7 - i as f32 / 200.0)).collect()
    }

    #[test]
    fn an_entry_only_one_side_found_can_come_first() {
        // the model rates a long entry of many facts low, though one of its sentences answers
        let by_words = order(&keys(&["sentence", "near-03"]), &near(), WORDS, |k| if k == "sentence" { 0.9 } else { 0.1 });
        assert_eq!(by_words[0], "sentence");
        // a question in other words: what the words found shares a stray one with it
        let by_meaning = order(&keys(&["stray"]), &near(), WORDS, |k| if k == "stray" { 0.5 } else { 0.0 });
        assert_eq!(by_meaning[0], "near-00");
        assert_eq!(by_meaning.len(), 31, "nothing is lost or doubled: {by_meaning:?}");
    }

    #[test]
    fn an_entry_both_sides_like_comes_first() {
        let share = |k: &str| match k { "words" => 0.8, "near-00" | "near-01" => 0.7, _ => 0.3 };
        let order = order(&keys(&["words", "near-01"]), &near(), WORDS, share);
        assert_eq!(order[0], "near-00");
        assert!(order.iter().position(|k| k == "near-01") < order.iter().position(|k| k == "words"), "{order:?}");
    }

    #[test]
    fn words_that_many_entries_hold_count_for_none_of_them() {
        // it holds nearly all of the question, and so do ten others: a post on the same thing
        let common = |k: &str| if k == "words" || k > "near-19" { 0.9 } else { 0.1 };
        assert_eq!(order(&keys(&["words"]), &near(), WORDS, common)[..2], ["near-00", "near-01"]);
        // alone it is the answer
        assert_eq!(order(&keys(&["words"]), &near(), WORDS, |k| if k == "words" { 0.9 } else { 0.1 })[0], "words");
        // one word of the question, which no other entry has, moves nothing
        let stray = order(&keys(&["near-02"]), &near(), WORDS, |k| if k == "near-02" { 0.2 } else { 0.0 });
        assert_eq!(stray[..3], ["near-00", "near-01", "near-02"]);
    }

    #[test]
    fn an_entry_that_holds_all_of_a_part_stands_out() {
        // with the words around the question it has as much of it as many others have
        let whole = |k: &str| if k == "sentence" { 0.5 } else { 0.4 };
        let part = |k: &str| if k == "sentence" { 1.0 } else { 0.3 };
        let lexical = keys(&["sentence"]);
        assert_eq!(order(&lexical, &near(), WORDS, whole)[0], "near-00");
        assert_eq!(by_parts(&lexical, &near(), WORDS, |k| vec![whole(k), part(k)])[0], "sentence");
        // a part that says nothing of its own takes nothing away
        let order = by_parts(&lexical, &near(), WORDS, |k| vec![part(k), 0.0]);
        assert_eq!(order[0], "sentence");
    }

    #[test]
    fn equal_entries_keep_the_order_of_the_words() {
        let words = keys(&["c", "a", "b"]);
        assert_eq!(order(&words, &[], WORDS, |_| 0.5), words, "nothing by meaning");
        let equal: Vec<(String, f32)> = keys(&["b", "a", "c"]).into_iter().map(|k| (k, 0.6)).collect();
        assert_eq!(order(&words, &equal, WORDS, |_| 0.5), words, "all equally near");
    }

    /// A model that packs its similarities into a narrow band is read the same way.
    #[test]
    fn the_scale_of_the_model_does_not_matter() {
        let narrow: Vec<(String, f32)> = near().into_iter().map(|(k, s)| (k, 0.8 + s / 10.0)).collect();
        let words = |k: &str| if k == "near-05" { 0.4 } else { 0.3 };
        let lexical = keys(&["near-05", "other"]);
        assert_eq!(order(&lexical, &near(), WORDS, words), order(&lexical, &narrow, WORDS, words));
    }
}
