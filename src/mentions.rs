/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The names that stand in a statement, by which other statements are found (steps.rs).
//!
//! "The author of Tall Grass is Ada Quarn" leads to what is said of Ada Quarn, and only to
//! statements that have the whole name: those with one word of it are about somebody else.

use std::ops::Range;

/// Words inside a name: "Bank of England", "Vasco da Gama". Not "and": "Ada and Boris" are two.
const INSIDE: [&str; 11] = ["of", "the", "de", "la", "du", "del", "di", "da", "der", "van", "von"];
const ARTICLES: [&str; 3] = ["the", "a", "an"];
/// What two words of one name have between them when no space stands there. A comma parts two.
const JOINS: &str = "-._/:@&+#~'’";

/// The names in `text`, each by the numbers of its words, which stand at `spans`. A word that
/// is `passed` names nothing by itself: a common one, or one that led here. Without capitals
/// nothing shows where a name ends, so there each word counts as well as all of them together.
pub fn mentions(text: &str, spans: &[(usize, usize)], passed: impl Fn(usize) -> bool) -> Vec<Range<usize>> {
    let line = Line { text, spans };
    let mut out = vec![];
    let mut at = 0;
    while at < spans.len() {
        // the s of "Ada's" is no word
        if at > 0 && line.owns(at - 1) {
            at += 1;
            continue;
        }
        let capital = line.capital(at);
        let end = if capital { line.name(at) } else { line.words(at, &passed) };
        let from = (at..end).find(|word| !ARTICLES.contains(&line.word(*word).to_lowercase().as_str())).unwrap_or(end);
        // a letter alone names nothing
        let telling = |name: &Range<usize>| name.clone().any(|word| !passed(word) && (name.len() > 1 || line.word(word).len() > 1));
        out.extend(Some(from..end).filter(telling));
        if !capital {
            out.extend(line.units(from, end).filter(|unit| unit.len() < end - from).filter(telling));
        }
        at = end;
    }
    out
}

struct Line<'a> {
    text: &'a str,
    spans: &'a [(usize, usize)],
}

impl Line<'_> {
    fn word(&self, at: usize) -> &str {
        &self.text[self.spans[at].0..self.spans[at].1]
    }

    /// What stands between a word and the next one; None after the last.
    fn gap(&self, at: usize) -> Option<&str> {
        Some(&self.text[self.spans[at].1..self.spans.get(at + 1)?.0])
    }

    /// Whether a word and the next one are written as one: "host-17", "db.internal", "O'Hara",
    /// but not "Ada's".
    fn glued(&self, at: usize) -> bool {
        self.gap(at).is_some_and(|gap| gap.chars().all(|c| JOINS.contains(c))) && !self.owns(at)
    }

    /// Whether something belongs to the word: "Ada's".
    fn owns(&self, at: usize) -> bool {
        self.gap(at).is_some_and(|gap| ["'", "’"].contains(&gap)) && self.word(at + 1) == "s"
    }

    /// The words from one to another, those that are written as one together.
    fn units(&self, from: usize, to: usize) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut start = from;
        (from..to).filter_map(move |word| {
            let unit = start..word + 1;
            (word + 1 == to || !self.glued(word)).then(|| {
                start = word + 1;
                unit
            })
        })
    }

    fn capital(&self, at: usize) -> bool {
        self.word(at).starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit())
    }

    /// Where the name ends that begins with the capital at `at`.
    fn name(&self, at: usize) -> usize {
        let mut end = at + 1;
        loop {
            // "J. Smith"
            let initial = self.word(end - 1).chars().count() == 1 && self.gap(end - 1) == Some(". ");
            let mut next = end;
            while next - end < 3 && self.gap(next - 1) == Some(" ") && INSIDE.contains(&self.word(next)) {
                next += 1;
            }
            let follows = self.gap(next - 1) == Some(" ") || next == end && initial;
            if next == end && self.glued(end - 1) || follows && self.capital(next) {
                end = next + 1;
            } else {
                return end;
            }
        }
    }

    /// Where words without a capital end that may be a name together: "association football",
    /// "billing-worker".
    fn words(&self, at: usize, passed: impl Fn(usize) -> bool) -> usize {
        let mut end = at + 1;
        while self.glued(end - 1) || self.gap(end - 1) == Some(" ") && !passed(end - 1) && !passed(end) && !self.capital(end) {
            end += 1;
        }
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look;
    use rstest::rstest;

    #[rstest]
    #[case("The author of Tall Grass is Ada Quarn", &["Tall Grass", "Ada Quarn"])]
    #[case("Ada Quarn is married to Beatrix of the Western Isles", &["Ada Quarn", "married", "Beatrix of the Western Isles"])]
    #[case("goalkeeper is associated with the sport of association football", &["goalkeeper", "associated", "sport", "association football", "association", "football"])]
    #[case("the relay runs on host-17 and db.internal", &["relay runs", "relay", "runs", "host-17", "db.internal"])]
    #[case("see [[lamp-outage]]; cut in cable-test yesterday", &["see", "lamp-outage", "cut", "cable-test yesterday", "cable-test", "yesterday"])]
    #[case("Ada's cat", &["Ada", "cat"])]
    #[case("the town's old mill at O'Hara's Point", &["town", "old mill", "old", "mill", "O'Hara", "Point"])]
    #[case("signed by Ada,Boris(Carl);Dora", &["signed by", "signed", "by", "Ada", "Boris", "Carl", "Dora"])]
    #[case("J. K. Vance and Ada moved to Port-au-Mer in 2019", &["J. K. Vance", "Ada", "moved", "Port-au-Mer", "2019"])]
    #[case("It is what it is", &[])]
    #[case("", &[])]
    fn whole_names_are_found(#[case] text: &str, #[case] names: &[&str]) {
        let common = ["the", "is", "of", "to", "it", "with", "and", "at", "on", "in", "what", "author"];
        let spans = look::words(text);
        let passed = |at: usize| common.contains(&text[spans[at].0..spans[at].1].to_lowercase().as_str());
        let found: Vec<&str> = mentions(text, &spans, passed).into_iter().map(|name| &text[spans[name.start].0..spans[name.end - 1].1]).collect();
        assert_eq!(found, names);
    }
}
