/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Where in a long entry to read for a question: a hundred words around the place that holds
//! the most of it. The reranker reads them (rerank.rs), and so does whoever asked and got
//! entries that are only near (verdict.rs).

use crate::index::{Asked, Held, Hit, Place, SearchIndex};
use crate::meaning::Meaning;
use crate::{fusion, passages, AppState};
use anyhow::Result;
use std::collections::HashMap;
use std::ops::Range;

/// How many words of a hit are read, around the place that holds most of the question.
const WIDTH: usize = 100;
/// And so many of a sentence that says how two entries belong together.
const SENTENCE: usize = 40;

/// The passage to read in each of `hits`; `meaning` is the question as a model read it, when one
/// had a part in the search.
pub async fn read(st: &AppState, asked: &Asked, meaning: Option<&Meaning<'_>>, hits: &[&Hit]) -> Result<Vec<String>> {
    let held = st.index.together(asked, hits.iter().copied(), fusion::TOGETHER)?;
    let pieces = match meaning {
        Some(meaning) => meaning.closest_pieces(&hits.iter().map(|hit| hit.key.as_str()).collect()).await,
        None => HashMap::new(),
    };
    let look = Look { index: &st.index, asked, held: &held, pieces: &pieces };
    Ok(hits.iter().map(|hit| look.passage(hit)).collect())
}

/// What shows where in a long entry to read.
pub struct Look<'a> {
    pub index: &'a SearchIndex,
    pub asked: &'a Asked,
    /// Where the words of the question stand (`SearchIndex::together`).
    pub held: &'a HashMap<String, Held>,
    /// Which piece of the body is the nearest by meaning (`Meaning::closest_pieces`).
    pub pieces: &'a HashMap<String, usize>,
}

impl Look<'_> {
    /// The title of a hit and the passage to read in it.
    pub fn titled(&self, hit: &Hit) -> String {
        format!("{}\n{}", hit.title, self.passage(hit))
    }

    pub fn passage(&self, hit: &Hit) -> String {
        let place = self.held.get(&hit.key).and_then(|held| held.at);
        let piece = self.pieces.get(&hit.key).and_then(|&piece| passages::parts(&hit.body).get(piece).cloned());
        let shared = |text: &str| self.index.place_in(self.asked, text, fusion::TOGETHER);
        passage(hit, begin(&hit.body, place, piece, shared))
    }
}

/// From which word of which text a hit is read.
///
/// Around the words of the question, when enough of them stand in one place. Asked in other words
/// or in another language, an entry has no such place, and then the piece of its body nearest by
/// meaning is read, around the words this piece does share with the question.
fn begin(body: &str, place: Option<Place>, piece: Option<Range<usize>>, shared: impl Fn(&str) -> Option<usize>) -> (usize, usize) {
    // two thirds of what is read follow the place: an answer comes after the words that ask for it
    let before = |word: usize| word.saturating_sub(WIDTH / 3);
    match (place, piece) {
        (Some(place), piece) if place.sure() || piece.is_none() => (place.text, before(place.word)),
        (_, Some(piece)) => {
            let start = words(&body[..piece.start]).len();
            let text = &body[piece];
            let skip = if words(text).len() > WIDTH { shared(text).map_or(0, before) } else { 0 };
            (0, start + skip)
        }
        _ => (0, 0),
    }
}

/// The words of a text of the hit from this one on.
fn passage(hit: &Hit, (text, from): (usize, usize)) -> String {
    excerpt([&hit.body, &hit.resolution, &hit.detection][text.min(2)], from, WIDTH)
}

/// A sentence, of a long one the part around the word `at`.
pub fn around(sentence: &str, at: usize) -> String {
    excerpt(sentence, at.saturating_sub(SENTENCE / 2), SENTENCE)
}

/// How many words a text has.
pub fn length(text: &str) -> usize {
    words(text).len()
}

/// `width` words of a text from this one on.
pub fn slice(text: &str, from: usize, width: usize) -> &str {
    let words = words(text);
    let to = (from + width).min(words.len());
    if from < to { &text[words[from].0..words[to - 1].1] } else { "" }
}

/// The same with a sign where something is left out, and moved back where the text ends early.
fn excerpt(text: &str, from: usize, width: usize) -> String {
    let words = words(text);
    let from = from.min(words.len().saturating_sub(width));
    let to = (from + width).min(words.len());
    if to - from == words.len() {
        return text.to_string();
    }
    let (before, after) = (if from > 0 { "… " } else { "" }, if to < words.len() { " …" } else { "" });
    format!("{before}{}{after}", &text[words[from].0..words[to - 1].1])
}

/// Where the words of a text begin and end, numbered the way the index numbers them.
pub fn words(text: &str) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = vec![];
    let mut inside = false;
    for (at, c) in text.char_indices() {
        if c.is_alphanumeric() {
            if !inside {
                out.push((at, at));
            }
            out.last_mut().expect("a word was begun").1 = at + c.len_utf8();
        }
        inside = c.is_alphanumeric();
    }
    out
}

#[cfg(test)]
#[path = "look_tests.rs"]
mod tests;
