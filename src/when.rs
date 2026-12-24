/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What a question asks about the past: how things stood on a day, what was so before,
//! what changed and when.
//!
//! "Which port did the relay use in July?" finds the right entry and the port of today.
//! The time is read out of the question here, and `then.rs` says what the found entries
//! said at it.
//!
//! English is understood, Russian by its words of time (when_russian.rs), and dates in figures
//! in any language. What can be read two ways (8/1/2026) is not read at all. Days are UTC, as in
//! `as_of`.

use chrono::{DateTime, Utc};

#[path = "when_dates.rs"]
mod dates;
#[path = "when_russian.rs"]
mod russian;

#[derive(Debug, PartialEq)]
pub struct When {
    /// The words of the question that say so.
    pub said: String,
    /// These and its verbs of change: they say nothing of what the entry is about.
    pub apart: String,
    pub what: What,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    /// How things stood from one second to another, both included.
    At(i64, i64),
    /// How things stood until this second, and what was so before that.
    Until(i64),
    /// What was so before it changed.
    Before,
    /// What changed from one second to another, and when.
    Changed(i64, i64),
}

/// A word of the question without the punctuation around it.
struct Word<'a> {
    text: &'a str,
    /// In lower case, and in English.
    low: String,
    /// Its form says that it is a word of time: "may" may be another one, "мая" is not.
    time: bool,
}

/// The first and the last of the words that ask it, and what they ask.
type Found = (usize, usize, What);

const WHOSE: [&str; 9] = ["the", "its", "their", "our", "your", "his", "her", "this", "that"];
/// Words between a date and the one that says how it is meant: "by the end of July".
const BETWEEN: [&str; 9] = ["the", "of", "day", "end", "start", "beginning", "early", "late", "or"];
/// "Back when it was still February".
const CLAUSE: [&str; 9] = ["back", "when", "if", "it", "it's", "was", "is", "still", "only"];
/// Verbs by which one fact becomes another.
const CHANGED: [&str; 21] = [
    "change", "changed", "changes", "updated", "modified", "edited", "revised", "moved", "switched", "shifted", "replaced", "renamed",
    "migrated", "upgraded", "bumped", "added", "removed", "raised", "lowered", "increased", "reduced",
];
/// The same as nouns and after "did". They say nothing of the entry either when the question is
/// about change.
const BECAME: [&str; 18] = [
    "switch", "move", "shift", "migrate", "migration", "upgrade", "update", "rename", "replace", "raise", "lower", "increase", "reduce",
    "become", "became", "date", "made", "exactly",
];
const HISTORY: [&str; 6] = ["since when", "how long ago", "how long has", "how long have", "history of", "timeline of"];
const ONCE: [&str; 13] = [
    "no longer", "any more", "anymore", "back then", "back when", "in the past", "at first", "at the time", "at that time",
    "until recently", "until now", "a while ago", "some time ago",
];
/// What stands before the "when" of a question, as in "tell me when" and "who and when".
const ASKING: [&str; 16] = [
    "me", "us", "know", "remember", "recall", "exactly", "date", "day", "time", "moment", "and", "or", "learn", "see", "out", "about",
];

/// Verbs of the past that do not end in "ed".
const PAST: [&str; 22] = [
    "did", "was", "were", "had", "ran", "kept", "held", "went", "came", "sent", "took", "got", "made", "gave", "stood", "wrote",
    "built", "paid", "chose", "led", "began", "became",
];
const DID: [&str; 6] = ["did", "was", "were", "had", "has", "have"];

fn any(words: &[Word], of: &[&str]) -> bool {
    words.iter().any(|w| of.contains(&w.low.as_str()))
}

fn past(words: &[Word]) -> bool {
    any(words, &PAST) || words.iter().any(|w| w.low.len() > 4 && w.low.ends_with("ed"))
}

/// What `question` asks about the past, if it does.
pub fn asked(question: &str, now: DateTime<Utc>) -> Option<When> {
    // "mid-July" is two words
    let split = |w: &'_ str| ["mid-", "early-", "late-"].iter().any(|part| w.get(..part.len()).is_some_and(|w| w.eq_ignore_ascii_case(part)));
    let apart = question.split_whitespace().flat_map(|w| w.splitn(if split(w) { 2 } else { 1 }, '-'));
    let bare = apart.map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).filter(|w| !w.is_empty());
    let words: Vec<Word> = bare.map(|text| Word { text, low: text.to_lowercase().replace('’', "'"), time: false }).collect();
    let words = russian::read(words);
    let (first, last, what) = (0..words.len()).find_map(|i| dated(&words, i, now)).or_else(|| undated(&words, now))?;
    let place = |word: &Word| word.text.as_ptr() as usize - question.as_ptr() as usize;
    let said = question[place(&words[first])..place(&words[last]) + words[last].text.len()].to_string();
    let turned = |w: &Word| CHANGED.contains(&w.low.as_str()) || matches!(what, What::Changed(..)) && BECAME.contains(&w.low.as_str());
    let verbs = words.iter().filter(|w| turned(w)).map(|w| format!(" {}", w.text.to_lowercase()));
    Some(When { apart: said.clone() + &verbs.collect::<String>(), said, what })
}

/// What the date that starts at word `i` asks, by the word before it.
fn dated(words: &[Word], i: usize, now: DateTime<Utc>) -> Option<Found> {
    let mut date = dates::at(words, i, now)?;
    // "the 2026-08-09 incident" and "the July outage" name a thing by its day
    if date.names && i > 0 && i + date.words < words.len() && WHOSE.contains(&words[i - 1].low.as_str()) {
        return None;
    }
    let between = words[..i].iter().rev().take_while(|w| BETWEEN.contains(&w.low.as_str())).count();
    let (before, part) = words[..i].split_at(i - between);
    if any(part, &["end"]) {
        date.from = date.to;
    } else if any(part, &["start", "beginning"]) {
        date.to = date.from;
    }
    let how = |back: usize| before.len().checked_sub(back).map_or("", |at| before[at].low.as_str());
    let (mut last, clock) = (i + date.words - 1, now.timestamp());
    let changed = any(words, &CHANGED);
    let within = |from: i64, to: i64| if changed { What::Changed(from, to.min(clock)) } else { What::At(from, to.min(clock)) };
    let until = |to: i64| (to < clock).then_some(if changed { What::Changed(0, to) } else { What::Until(to) });
    // "it was still February"
    let clause = before.iter().rev().take_while(|w| CLAUSE.contains(&w.low.as_str())).count();
    let (taken, what) = match how(1) {
        "before" | "until" | "till" => (1, until(date.from - 1)?),
        "to" if ["prior", "up"].contains(&how(2)) => (2, until(date.from - 1)?),
        "than" if how(2) == "earlier" => (2, until(date.from - 1)?),
        "by" => (1, until(date.to)?),
        // what happened on the day itself is told too: its row says when
        "since" | "after" => (1, What::Changed(date.from, clock)),
        // "changed from Friday to Monday" is about two values
        "from" if date.bare && any(words, &[&CHANGED[..], &BECAME].concat()) => return None,
        "from" | "between" => match dates::end(words, last + 1, now) {
            Some(end) => {
                last += 1 + end.words;
                // two days said the wrong way round are the same time
                let (from, to) = date.starts_before(end.to).map_or((end.from, date.to), |from| (from, end.to));
                (1, within(from, to))
            }
            // "where did it come from two weeks ago"
            None if !date.names => (0, within(date.from, date.to)),
            None => return None,
        },
        // "listens on 2022" says no year
        "on" | "at" if date.year => return None,
        "in" | "on" | "at" | "as" | "during" | "over" | "within" | "around" | "about" | "circa" | "throughout" => (1, within(date.from, date.to)),
        _ if any(&before[before.len() - clause..], &["it", "it's"]) => (clause, within(date.from, date.to)),
        _ if between == 0 && (date.alone || date.full && last + 1 == words.len()) => (0, within(date.from, date.to)),
        _ => return None,
    };
    let from = match what {
        What::At(from, _) | What::Changed(from, _) => from,
        What::Until(_) | What::Before => 0,
    };
    // what is still to come has no past
    (from <= clock).then_some((if taken > 0 { before.len() - taken } else { i }, last, what))
}

/// What a question without a date asks about the past.
fn undated(words: &[Word], now: DateTime<Utc>) -> Option<Found> {
    let ever = What::Changed(0, now.timestamp());
    let low = |at: usize| words.get(at).map_or("", |w| w.low.as_str());
    let phrase = |of: &[&str]| {
        of.iter().find_map(|phrase| {
            let phrase: Vec<&str> = phrase.split(' ').collect();
            let at = words.windows(phrase.len()).position(|w| w.iter().zip(&phrase).all(|(w, p)| w.low == *p))?;
            Some((at, at + phrase.len() - 1))
        })
    };
    // "Sapiens: A Brief History of Humankind" is a title
    let title = |at: usize| at > 0 && words[at].text.starts_with(char::is_uppercase);
    if let Some((first, last)) = phrase(&HISTORY).filter(|(first, _)| !title(*first)) {
        return Some((first, last, ever));
    }
    let word = |i: usize| {
        let (before, last, next) = (&words[..i], if i > 0 { low(i - 1) } else { "" }, low(i + 1));
        let own = i == 0 || WHOSE.contains(&last) || last.ends_with("'s");
        let after = &words[i + 1..];
        let (to, what) = match low(i) {
            // "when did", "tell me when", "who and when", but not "what broke when"
            "when" if i == 0 && DID.contains(&next) || ASKING.contains(&last) && (past(after) || after.is_empty() && past(before)) => (i, ever),
            "date" | "day" | "month" if ["what", "which"].contains(&last) && DID.contains(&next) => (i, ever),
            "date" if last == "the" && past(after) => (i, ever),
            // "what should be changed" and "how do I change it" are about what is to come
            "changed" if !any(before, &["be", "is", "are", "to", "can", "should", "must"]) => (i, ever),
            "change" if any(before, &["did"]) => (i, ever),
            "over" if next == "time" && (past(before) || any(before, &["has", "have", "history"])) => (i + 1, ever),
            // but "is used to deploy"
            "used" if next == "to" && !["be", "is", "are", "was", "were", "been", "being", "get"].contains(&last) => (i + 1, What::Before),
            "use" if next == "to" && any(before, &["did", "didn't"]) => (i + 1, What::Before),
            "previously" | "formerly" | "originally" | "initially" => (i, What::Before),
            "previous" | "former" | "prior" | "old" | "older" | "original" | "earlier" if own && !["", "to", "than"].contains(&next) => (i, What::Before),
            // but "what do I check before the release", "what did we do before restarting it"
            "before" if ["now", "that"].contains(&next) || i > 0 && (next.is_empty() || past(words) && !next.ends_with("ing")) => (i, What::Before),
            "prior" if next == "to" && !low(i + 2).ends_with("ing") => (i + 1, What::Before),
            _ => return None,
        };
        Some((i, to, what))
    };
    (0..words.len()).find_map(word).or_else(|| phrase(&ONCE).map(|(first, last)| (first, last, What::Before)))
}

#[cfg(test)]
#[path = "when_tests.rs"]
mod tests;
