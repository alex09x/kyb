/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A text as the statements it makes, and a statement as its words.

use std::collections::HashSet;

/// The sentences and list lines of a text, as they stand in it.
pub fn statements(text: &str) -> Vec<&str> {
    let mut out = vec![];
    for line in text.lines() {
        let line = unmarked(line);
        let (mut from, bytes) = (0, line.as_bytes());
        for (at, c) in line.char_indices() {
            let ends = matches!(c, '.' | '!' | '?' | ';') && bytes.get(at + 1).is_none_or(u8::is_ascii_whitespace);
            if ends && !(c == '.' && abbreviation(&line[from..at], &line[at + 1..])) {
                out.push(line[from..at].trim());
                from = at + 1;
            }
        }
        out.push(line[from..].trim());
    }
    out.retain(|s| s.chars().any(char::is_alphanumeric));
    out
}

/// A line without the marks of a heading, a list or a quotation: "- #ops hears of it" is
/// about the channel #ops.
fn unmarked(line: &str) -> &str {
    let mut line = line.trim();
    while let Some((mark, rest)) = line.split_once(char::is_whitespace) {
        if mark.is_empty() || !mark.chars().all(|c| "#-*>".contains(c)) {
            break;
        }
        line = rest.trim_start();
    }
    line
}

/// Whether a full stop between these belongs to the word before it: "e.g.", "No. 7", "J. Smith",
/// "the A.B.C.D. is".
fn abbreviation(before: &str, after: &str) -> bool {
    let last = before.rsplit(char::is_whitespace).next().unwrap_or_default();
    let last = last.trim_start_matches(['(', '"', '\'']);
    // these end a name, and may end a sentence as well
    let goes_on = !after.trim_start().starts_with(char::is_uppercase);
    last.contains('.') && last.len() <= 4 && !last.chars().any(|c| c.is_ascii_digit())
        || last.len() == 1 && last.chars().all(|c| c.is_uppercase())
        || ["no", "vs", "approx", "dr", "mr", "mrs", "st"].contains(&last.to_lowercase().as_str())
        || goes_on && ["inc", "ltd", "corp", "jr", "sr"].contains(&last.to_lowercase().as_str())
        || after.trim_start().starts_with(char::is_lowercase) && last.contains('.') && last.split('.').all(|part| part.len() == 1 && part.chars().all(char::is_uppercase))
}

/// A word as compared: without the punctuation around it, the case kept only where it can
/// make another value (`AB12`).
pub fn plain(word: &str) -> String {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && !"/$€£%~_".contains(c));
    if is_value(word) { word.to_string() } else { word.to_lowercase() }
}

/// Whether a word is a value: a number, a time, an address, an id.
pub fn is_value(word: &str) -> bool {
    word.chars().any(|c| c.is_ascii_digit()) || word.contains("://") || word.starts_with('/') && word.len() > 1
}

const FILLER: [&str; 6] = ["the", "a", "an", "now", "currently", "is"];

fn words(statement: &str) -> Vec<String> {
    statement.split_whitespace().map(plain).filter(|w| !w.is_empty() && !FILLER.contains(&w.as_str())).collect()
}

/// A statement as compared: the same for two that say the same in other marks and cases.
pub fn gist(statement: &str) -> String {
    words(statement).join(" ")
}

/// Which of `new` took the place of `old`: the one that has most of its words, at least half.
pub fn successor<'a>(old: &str, new: &[&'a str]) -> Option<&'a str> {
    let had: HashSet<String> = words(old).into_iter().collect();
    let kept = |new: &str| {
        let has: HashSet<String> = words(new).into_iter().collect();
        1000 * had.intersection(&has).count() / had.len().max(has.len()).max(1)
    };
    // the first of equal ones
    let best = new.iter().rev().max_by_key(|new| kept(new))?;
    (kept(best) >= 500).then_some(*best)
}

#[cfg(test)]
#[path = "statement_tests.rs"]
mod tests;
