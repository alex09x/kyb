/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What of a text sent to a search is the question.
//!
//! "Based on the team archive, which port does the relay use?" asks no more than "which port
//! does the relay use?". But the words around a question are missing from the entry that answers
//! it, and counted against it they let entries win that are only close in meaning. So a text is
//! looked at twice: whole, and by the parts of it that may be all it asks. A part never takes
//! the place of the whole, for "In the July migration, which port changed?" does ask about July.
//!
//! The rules read English. A question in another language is looked at whole.

use regex::Regex;
use std::sync::OnceLock;

/// Words a question begins with.
const ASKS: [&str; 10] = ["what", "whats", "which", "who", "whom", "whose", "when", "where", "why", "how"];
/// Those of them that after a comma may as well go on about what was named before it.
const RELATIVE: [&str; 6] = ["which", "who", "whom", "whose", "where", "when"];
const VERBS: [&str; 23] = [
    "is", "are", "was", "were", "am", "do", "does", "did", "can", "could", "should", "shall", "would", "will", "has", "have", "had",
    "may", "might", "must", "isn", "aren", "doesn",
];
/// Words that say by what or where to answer: "according to", "from", "going by".
const SOURCES: [&str; 23] = [
    "based", "according", "going", "judging", "drawing", "relying", "from", "in", "per", "as", "using", "given", "with", "by", "on",
    "under", "considering", "following", "looking", "reading", "consulting", "searching", "checking",
];
/// A condition is a part of the question: "When a backup fails, who is told?"
const CONDITIONS: [&str; 13] =
    ["when", "if", "after", "before", "while", "since", "because", "once", "unless", "until", "though", "although", "whenever"];
/// Words of whoever sends the question along: "Task: …", "Please check the notes: …"
const REQUESTS: [&str; 22] = [
    "please", "check", "look", "search", "find", "use", "answer", "tell", "remind", "recall", "retrieve", "read", "see", "consult",
    "query", "quote", "task", "question", "user", "request", "quick", "ask",
];
/// Short for something, with a dot that ends no sentence.
const SHORT: [&str; 22] = [
    "mr", "mrs", "ms", "dr", "st", "mt", "jr", "sr", "prof", "co", "inc", "ltd", "corp", "dept", "vs", "etc", "al", "cf", "ca",
    "approx", "fig", "ver",
];

/// The parts of `text` that may be all it asks, none when that is the text itself: its
/// questions, or every sentence where none is one, each whole and without what stands before it.
pub fn parts(text: &str) -> Vec<&str> {
    let mut out: Vec<&str> = vec![];
    for sentence in asking(text) {
        for part in [Some(sentence), inner(sentence)].into_iter().flatten() {
            if part != text.trim() && !out.contains(&part) {
                out.push(part);
            }
        }
    }
    out
}

/// What is left of `text` without the words around its questions.
pub fn bare(text: &str) -> Vec<&str> {
    asking(text).into_iter().map(|sentence| inner(sentence).unwrap_or(sentence)).collect()
}

/// The sentences that ask, or all of them where none does.
fn asking(text: &str) -> Vec<&str> {
    let mut sentences = sentences(text);
    if sentences.iter().any(|sentence| asks(sentence)) {
        sentences.retain(|sentence| asks(sentence));
    }
    sentences
}

fn asks(sentence: &str) -> bool {
    sentence.trim_end_matches(['"', '\'', ')', ']', ' ']).ends_with('?')
}

fn sentences(text: &str) -> Vec<&str> {
    static END: OnceLock<Regex> = OnceLock::new();
    let end = END.get_or_init(|| Regex::new(r#"[.!?]+["')\]]*\s+|\n+"#).expect("the end of a sentence"));
    let (mut out, mut from) = (vec![], 0);
    for found in end.find_iter(text) {
        if found.as_str().starts_with('.') {
            let before = &text[from..found.start()];
            if short(&before[before.trim_end_matches(char::is_alphabetic).len()..], &text[found.end()..]) {
                continue;
            }
        }
        out.push(text[from..found.end()].trim());
        from = found.end();
    }
    out.push(text[from..].trim());
    out.retain(|sentence| sentence.contains(char::is_alphanumeric));
    out
}

/// Whether a dot between `word` and `next` ends no sentence: "J. Smith", "St. Mary",
/// "Miller v. California", "pumps vs. valves", "No. 7", "Op. 5". One does in "20 ms. Who …".
fn short(word: &str, next: &str) -> bool {
    let numbered = next.starts_with(|c: char| c.is_ascii_digit());
    match word.chars().count() {
        0 => false,
        1 => true,
        2 | 3 if numbered => true,
        _ => SHORT.contains(&word.to_lowercase().as_str()) && word != "ms",
    }
}

/// What is left of a sentence without the words before its question; None when there are none.
fn inner(sentence: &str) -> Option<&str> {
    let begins = first(sentence);
    if let Some(question) = polite(sentence) {
        return question;
    }
    if ASKS.contains(&&*begins) || VERBS.contains(&&*begins) || CONDITIONS.contains(&&*begins) {
        return None;
    }
    if REQUESTS.contains(&&*begins) {
        // "Check the notes and tell me which port it is"
        let told = sentence.match_indices(" and ").find_map(|(at, and)| polite(&sentence[at + and.len()..]).flatten());
        if told.is_some() {
            return told;
        }
    }
    let source = SOURCES.contains(&&*begins);
    let gaps = || sentence.match_indices([',', ':']).filter(|(at, _)| sentence[at + 1..].starts_with(char::is_whitespace));
    for (at, sign) in gaps() {
        let rest = sentence[at + 1..].trim_start();
        let next = first(rest);
        let told = sign == ":" || source || asks(sentence) || !RELATIVE.contains(&&*next);
        if ASKS.contains(&&*next) && told || source && VERBS.contains(&&*next) || polite(rest).is_some() {
            return Some(inner(rest).unwrap_or(rest));
        }
    }
    let (at, sign) = gaps().next()?;
    let request = || words(&sentence[..at]).any(|word| REQUESTS.contains(&&*word));
    (source || sign == ":" && request()).then(|| sentence[at + 1..].trim_start())
}

/// The question behind "Could you tell me", "I would like to know", "so do we remember": None
/// where nothing like it stands at the beginning, Some(None) where no question follows.
fn polite(text: &str) -> Option<Option<&str>> {
    static LEAD: OnceLock<Regex> = OnceLock::new();
    let lead = LEAD.get_or_init(|| {
        let softly = "(?:please |maybe |perhaps |kindly |happen to |still )*";
        let ways = [
            &format!("(?:can|could|would|will) you {softly}(?:tell|remind|show|give) (?:me|us)"),
            &format!("do (?:you|we) {softly}(?:know|remember|recall)"),
            "(?:i|we)(?: would|'d) (?:like|love|want) to (?:know|understand|see)",
            "(?:i|we) (?:want|need|have|wanted|needed) to (?:know|understand|see)",
            "(?:i|we)(?: was| were| am| are|'m|'re) (?:wondering|curious|asking)",
            "(?:tell|remind) (?:me|us)",
            "(?:any|no) (?:idea|clue)",
            "let (?:me|us) know",
        ];
        let opens = r"(?:(?:so|ok|okay|hi|hello|hey|please|also|and|but|well)[,!]?\s+)*";
        Regex::new(&format!(r"(?i)^{opens}(?:{})\s+(?:about\s+)?", ways.join("|"))).expect("the ways to ask politely")
    });
    let rest = &text[lead.find(text)?.end()..];
    let next = first(rest);
    Some((ASKS.contains(&&*next) || ["if", "whether"].contains(&&*next)).then_some(rest))
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase)
}

fn first(text: &str) -> String {
    words(text).next().unwrap_or_default()
}

#[cfg(test)]
#[path = "asking_tests.rs"]
mod tests;
