/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The words of a statement and what each does in it: it names a thing, is a value, or leads
//! to one.

use crate::names;
use crate::statement::{is_value, plain};

/// What stands before one of these is the thing a statement speaks of.
const COPULAS: [&str; 10] = ["is", "are", "was", "were", "be", "has", "have", "uses", "use", "="];
/// Words that lead to a value as well, by what they say of it.
const ROLES: [&[&str]; 3] = [&["on", "at", "in", "into", "to", "over", "under", "via"], &["by", "from", "with"], &["of", "for", "as", "named", "called"]];
/// A value may be followed by one of these, and what else follows it it belongs to: "the relay
/// on Tamarack is down".
const GOES_ON: [&str; 27] = [
    "to", "in", "into", "on", "at", "by", "from", "with", "for", "as", "under", "over", "via", "and", "or", "but", "since", "until",
    "while", "when", "every", "per", "during", "after", "before", "because", "so",
];
/// Words by which a text says that something holds next to what held before.
const BESIDES: [&str; 15] = [
    "also", "additionally", "too", "second", "secondary", "another", "both", "beside", "besides", "extra", "additional", "addition",
    "alongside", "sometimes", "occasionally",
];
/// After one of these a value stands as after a link: "every Monday", "since 2024".
const BEFORE_TIMES: [&str; 7] = ["every", "per", "since", "until", "during", "after", "before"];
const DENIALS: [&str; 4] = ["not", "no", "never", "cannot"];
/// With one of these "to" leads to the new value, as "is" does.
const CHANGING: [&str; 39] = [
    "change", "changed", "changes", "move", "moved", "switch", "switched", "shift", "shifted", "slipped", "migrate", "migrated",
    "upgrade", "upgraded", "downgraded", "update", "updated", "raise", "raised", "lower", "lowered", "increase", "increased", "reduce",
    "reduced", "bump", "bumped", "rename", "renamed", "revert", "reverted", "set", "reset", "extended", "back", "been", "corrected",
    "transferred", "scheduled",
];
const FILLER: [&str; 12] =
    ["the", "a", "an", "now", "currently", "still", "already", "again", "remains", "recently", "however", "unchanged"];
/// Before a link or a value these say no more than "is": "runs on port 80", "located in Rome".
const BEING: [&str; 24] = [
    "run", "runs", "running", "operate", "operates", "operating", "work", "works", "listen", "listens", "listening", "hosted", "located",
    "lives", "sits", "resides", "stays", "found", "available", "reachable", "bound", "served", "executes", "occurs",
];
/// Words of a title that speak of the text and not of its thing.
const OF_THE_TEXT: [&str; 47] = [
    "initial", "setup", "updated", "update", "updates", "overview", "detail", "details", "fact", "facts", "information", "info", "spec",
    "specs", "specification", "specifications", "note", "notes", "summary", "configuration", "config", "current", "new", "latest", "old",
    "previous", "revised", "revision", "partial", "incomplete", "correction", "corrected", "change", "changed", "changes", "description",
    "about", "general", "basic", "added", "missing", "entry", "record", "original", "settings", "properties", "parameters",
];
/// Ordinary words that tell one thing from another of its kind.
const APART: [&str; 38] = [
    "staging", "production", "prod", "test", "testing", "dev", "development", "sandbox", "demo", "canary", "primary", "secondary",
    "tertiary", "main", "backup", "standby", "replica", "master", "internal", "external", "public", "private", "local", "remote",
    "frontend", "backend", "client", "server", "left", "right", "north", "south", "east", "west", "first", "third", "upper", "lower",
];
/// Values that are words: how often, when and how many.
const TIMES: [&str; 45] = [
    "daily", "weekly", "hourly", "monthly", "quarterly", "yearly", "annually", "nightly", "biweekly", "fortnightly", "weekday",
    "weekdays", "weekend", "weekends", "noon", "midnight", "morning", "mornings", "evening", "evenings", "night", "nights", "spring",
    "summer", "autumn", "winter", "today", "tomorrow", "yesterday", "once", "twice", "two", "three", "four", "five", "six", "seven",
    "eight", "nine", "ten", "eleven", "twelve", "twenty", "thirty", "hundred",
];

/// What the base knows of words: the stems of one, without those that say nothing, and how much
/// it counts.
pub struct Known<'a> {
    pub stems: &'a dyn Fn(&str) -> Vec<String>,
    pub worth: &'a dyn Fn(&str) -> f64,
}

#[derive(Debug)]
pub struct Word {
    pub text: String,
    pub stems: Vec<String>,
    /// It stands where a value does, directly after a link.
    pub led: bool,
    pub link: bool,
    pub copula: bool,
    pub goes_on: bool,
    pub besides: bool,
    pub denial: bool,
    pub value: bool,
    /// It tells one thing from others: "Tamarack", "MailBridge", `host-17`.
    pub name: bool,
}

fn any(of: &[&str], word: &str) -> bool {
    of.contains(&word)
}

/// Whether a word says how much, when or which: "8081", "v2.3", "Tuesday", "daily".
pub fn value(word: &str) -> bool {
    let day = |word: &str| word != "may" && names::CALENDAR.contains(&word);
    is_value(word) || any(&TIMES, word) || day(word) || word.strip_suffix('s').is_some_and(day)
}

pub fn copula(word: &str) -> bool {
    any(&COPULAS, word)
}

pub fn leads(word: &str) -> bool {
    copula(word) || ROLES.iter().any(|role| any(role, word))
}

/// Whether a value may stand after this one: a link, "every", or the value itself.
pub fn goes_on(word: &str) -> bool {
    leads(word) || any(&GOES_ON, word) || value(word)
}

/// "ember-8" is a name with a number in it, "v2.3" and "10am" are values.
fn numbered(word: &str) -> bool {
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    is_value(word) && letters >= 2 && word.starts_with(char::is_alphabetic) && !word.contains("://")
}

impl Word {
    fn new(text: String, name: bool, led: bool, known: &Known) -> Word {
        let value = value(&text);
        Word {
            // "the owner is Ann" says what "it is owned by Ann" says
            stems: if text.starts_with("owner") { vec!["own".into()] } else { (known.stems)(&text) },
            led,
            link: leads(&text),
            copula: copula(&text),
            goes_on: any(&GOES_ON, &text),
            besides: any(&BESIDES, &text),
            denial: any(&DENIALS, &text) || text.ends_with("n't"),
            name: if value { numbered(&text) } else { name },
            value,
            text,
        }
    }

    /// It says nothing by itself: "our", "very".
    fn idle(&self) -> bool {
        self.stems.is_empty() && !(self.link || self.goes_on || self.besides || self.denial || self.value || self.name)
    }

    /// Neither a name nor a value nor one that leads to them.
    pub fn ordinary(&self) -> bool {
        self.tells() && !self.value && !self.name
    }

    /// More than a word that joins others.
    pub fn tells(&self) -> bool {
        !self.link && !self.goes_on
    }

    /// Whether it can tell the thing it stands with from another one.
    pub fn apart(&self) -> bool {
        self.name || any(&APART, &self.text)
    }
}

/// What a link says of the value it leads to, by its first word.
pub fn role(link: &str) -> &'static str {
    ROLES.iter().find(|role| role.contains(&link)).map_or("", |role| role[0])
}

pub fn same(a: &Word, b: &Word) -> bool {
    a.text == b.text || a.copula && b.copula || !a.value && !b.value && !a.stems.is_empty() && a.stems == b.stems
}

/// Which of the words stand in quotation marks, four together at most: that is a name, not
/// something somebody said.
fn quoted(raw: &[&str]) -> Vec<bool> {
    const MARKS: [char; 7] = ['\'', '"', '`', '‘', '’', '“', '”'];
    let mut out = vec![false; raw.len()];
    let mut from = None;
    for (at, word) in raw.iter().enumerate() {
        if from.is_none() && word.trim_start_matches(['(', '[']).starts_with(MARKS) {
            from = Some(at);
        }
        let ends = word.trim_end_matches(|c: char| ".,:;)]".contains(c)).ends_with(MARKS);
        if let Some(start) = from.filter(|_| ends) {
            if at - start < 4 {
                out[start..=at].fill(true);
            }
            from = None;
        }
    }
    out
}

/// Whether a word of a title speaks of the text: "setup", "additional".
pub fn of_the_text(word: &str) -> bool {
    any(&OF_THE_TEXT, word) || any(&BESIDES, word)
}

/// "The port was changed to 7420" says what it is now.
pub fn changes(low: &[String]) -> bool {
    low.iter().any(|word| any(&CHANGING, word)) && low.iter().any(|word| word == "to")
}

/// The words of a statement, or of a title that states nothing and only says what the text is
/// about.
pub fn words(raw: &[&str], title: bool, known: &Known) -> Vec<Word> {
    let capital = |word: &str| word.trim_start_matches(|c: char| !c.is_alphanumeric()).starts_with(char::is_uppercase);
    let low: Vec<String> = raw.iter().map(|word| plain(word)).collect();
    let quoted = quoted(raw);
    // a headline writes its ordinary words with capitals too
    let long = |at: &usize| low[*at].len() >= 5 && low[*at].chars().all(char::is_alphabetic) && !quoted[*at];
    let long: Vec<usize> = (1..raw.len()).filter(long).collect();
    let headline = title || long.len() >= 2 && long.iter().all(|at| capital(raw[*at]));
    let changing = changes(&low);
    let (mut out, mut led) = (Vec::<Word>::new(), false);
    for (at, raw) in raw.iter().enumerate() {
        let (named, next) = (quoted[at], low.get(at + 1).map_or("", String::as_str));
        let mut text = low[at].clone();
        if ["->", "→", "="].contains(raw) || changing && text == "to" {
            text = "is".into();
        }
        if !named && any(&BEING, &text) {
            if goes_on(next) || next == "port" {
                continue;
            }
            // "runs Debian", "runs version 2.3"
            if text.starts_with("run") {
                text = "uses".into();
            }
        }
        let filler = any(&FILLER, &text) || changing && any(&CHANGING, &text) || title && any(&OF_THE_TEXT, &text);
        if text.is_empty() || filler && !named {
            continue;
        }
        let low = text.to_lowercase();
        let name = named || names::telling(&low) && (!names::ordinary(&low) || at > 0 && !headline && capital(raw));
        let word = Word::new(text, name, led, known);
        if word.idle() || title && out.is_empty() && word.link {
            continue;
        }
        let ends_value = word.value;
        // "was upgraded to" is one link
        let again = word.copula && out.last().is_some_and(|last| last.copula);
        led = word.link || any(&BEFORE_TIMES, &word.text);
        if !again {
            out.push(word);
        }
        // "retries: 3" says that they are 3, but "Relay: Tamarack" as a title names the relay
        if raw.ends_with([':', '=']) && (!title || value(next)) {
            out.push(Word::new("is".into(), false, false, known));
            led = true;
        } else if ends_value && raw.ends_with(',') && value(next) {
            // "ports 80, 443"
            out.push(Word::new("and".into(), false, false, known));
        }
    }
    out
}
