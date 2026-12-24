/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What a question names: a person, a service, a host, a code.
//!
//! "Which port does the zorbax relay use?" is close to everything the base says about the
//! quarn relay, by words and by meaning alike, and yet none of it is an answer. What gives
//! it away is the name no entry has. So names are told from the ordinary words of the
//! language here; `index_names.rs` asks the base about them.
//!
//! Only English is taken apart this way. In a question in another language a word the lists
//! do not know is most likely a plain word of that language, so there only codes count, and
//! whatever is written in Latin letters inside another script.

use crate::{abbreviation, asking};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::sync::OnceLock;

/// Lower case, one a line, sorted. See words/README.md.
const ORDINARY: &str = include_str!("words/ordinary.txt");
const FOREIGN: &str = include_str!("words/foreign.txt");

/// So much of a question's plain words have to be English for it to be read as English.
const ENGLISH: f64 = 0.6;
/// And with one sign of another language, less than this for it to be in that language.
const HARDLY: f64 = 0.5;
/// From here on it is English whatever signs of other languages stand in it, as in the title
/// "Au Revoir Les Enfants" or in "Wi-Fi" and "IL-1".
const MOSTLY: f64 = 0.7;
/// Letters of another script make a question one in another language from this share on: names
/// and terms often stand in it in Latin letters.
const SCRIPT: f64 = 0.3;

#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    /// As the question writes it.
    pub text: String,
    /// Its words in lower case: one, or those of an identifier with joints (`host-17`).
    pub words: Vec<String>,
    /// Told only by being no word of the language: it may be one with a slip in it.
    odd: bool,
    /// An abbreviation whose words stand beside it (abbreviation.rs): whoever has those has the name.
    pub explained: bool,
}

impl Name {
    /// Whether it is an ordinary word with a slip in it ("pacakges").
    pub fn misspelt(&self) -> bool {
        self.odd && misspelt(&self.words[0])
    }

    /// Whether it is a code: an identifier with joints, or a word with a number in it.
    pub fn code(&self) -> bool {
        self.words.len() > 1 || self.words[0].contains(|c: char| c.is_ascii_digit())
    }
}

/// A stretch of Latin letters and digits, with where it ends in the question.
struct Run<'a> {
    text: &'a str,
    from: usize,
    to: usize,
}

fn latin(c: char) -> bool {
    c.is_ascii_alphanumeric() || (matches!(c, '\u{c0}'..='\u{24f}' | '\u{1e00}'..='\u{1eff}') && c.is_alphabetic())
}

/// Whether `word` has letters of another script than the Latin one.
pub fn other_script(word: &str) -> bool {
    word.chars().any(|c| c.is_alphabetic() && !latin(c))
}

fn runs(text: &str) -> Vec<Run<'_>> {
    let mut out: Vec<Run> = vec![];
    for (at, c) in text.char_indices().filter(|(_, c)| latin(*c)) {
        match out.last_mut() {
            Some(run) if run.to == at => run.to = at + c.len_utf8(),
            _ => out.push(Run { text: "", from: at, to: at + c.len_utf8() }),
        }
    }
    for run in &mut out {
        run.text = &text[run.from..run.to];
    }
    out
}

/// Whether `word`, in lower case, is a word of the language and names nothing.
pub fn ordinary(word: &str) -> bool {
    let (mut low, mut high) = (0, ORDINARY.len());
    while low < high {
        let start = ORDINARY[..(low + high) / 2].rfind('\n').map_or(0, |i| i + 1);
        let end = ORDINARY[start..].find('\n').map_or(ORDINARY.len(), |i| start + i);
        match ORDINARY[start..end].cmp(word) {
            Ordering::Less => low = end + 1,
            Ordering::Greater => high = start,
            Ordering::Equal => return true,
        }
    }
    false
}

/// How many slips of the hand a word of this length may hold and still be that word.
fn slips(length: usize) -> usize {
    match length {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// Whether one becomes the other by at most `limit` letters dropped, added, changed or
/// swapped with the next one.
fn within(a: &[char], b: &[char], limit: usize) -> bool {
    if a.len().abs_diff(b.len()) > limit {
        return false;
    }
    let (mut before, mut last): (Vec<usize>, Vec<usize>) = (vec![], (0..=b.len()).collect());
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            row[j] = (last[j] + 1).min(row[j - 1] + 1).min(last[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before[j - 2] + 1);
            }
        }
        if row.iter().all(|d| *d > limit) {
            return false;
        }
        (before, last) = (last, row);
    }
    last[b.len()] <= limit
}

fn misspelt(word: &str) -> bool {
    // the letters a word has, a bit each: a slip adds one, takes one, or both
    let set = |w: &str| w.bytes().filter(u8::is_ascii_lowercase).fold(0u32, |set, b| set | 1 << (b - b'a'));
    let letters: Vec<char> = word.chars().collect();
    let (limit, have) = (slips(letters.len()), set(word));
    limit > 0
        && ORDINARY.lines().any(|line| {
            line.len() >= 4
                && line.len().abs_diff(letters.len()) <= limit
                && (letters.len() >= 6 || line.starts_with(letters[0]))
                && (set(line) ^ have).count_ones() as usize <= 2 * limit
                && within(&letters, &line.chars().collect::<Vec<_>>(), limit)
        })
}

/// Whether `word` is the name `name` written another way: with a slip, longer or shorter
/// ("Postgres", "PostgreSQL"), or with its letters counted ("k8s"). Both in lower case and
/// without accents. Digits are never a slip: 7001 is not 7002.
pub fn same_name(name: &str, word: &str) -> bool {
    if name == word {
        return true;
    }
    if let Some(same) = counted(name, word).or_else(|| counted(word, name)) {
        return same;
    }
    if name.chars().chain(word.chars()).any(|c| c.is_ascii_digit()) {
        return false;
    }
    let (a, b): (Vec<char>, Vec<char>) = (name.chars().collect(), word.chars().collect());
    let (short, long) = (a.len().min(b.len()), a.len().max(b.len()));
    if short >= 4 && long >= 5 && (short >= 6 || a[0] == b[0]) && within(&a, &b, slips(long)) {
        return true;
    }
    short >= 5 && short * 10 >= long * 7 && (name.starts_with(word) || word.starts_with(name))
}

/// For a word that counts its letters, whether `full` is what it stands for.
fn counted(short: &str, full: &str) -> Option<bool> {
    let from = short.find(|c: char| c.is_ascii_digit())?;
    let to = short.rfind(|c: char| c.is_ascii_digit())? + 1;
    let (head, tail) = (&short[..from], &short[to..]);
    let count: usize = short[from..to].parse().ok().filter(|n| (2..30).contains(n))?;
    if head.is_empty() || tail.is_empty() || full.chars().any(|c| !c.is_alphabetic()) {
        return None;
    }
    Some(full.chars().count() == head.len() + count + tail.len() && full.starts_with(head) && full.ends_with(tail))
}

/// A number with its unit or ending ("80s", "3rd", "400mg") says how much and names nothing.
fn quantity(word: &str) -> bool {
    const UNITS: &str = " s st nd rd th er ern x k m b h d w y g l v a ms us ns kb mb gb tb kib mib gib kg mg cm \
        mm km nm um ml hz khz mhz ghz kw mw gw fps dpi px pm am mmol mol min sec hrs usd eur ";
    let unit = word.trim_start_matches(|c: char| c.is_ascii_digit());
    unit.len() < word.len() && UNITS.contains(&format!(" {unit} "))
}

/// Months and days of the week say when and name nothing, for all their capitals. Someone
/// called April is taken for the month then: better an entry too many than the right one held back.
pub const CALENDAR: [&str; 19] = [
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december",
    "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
];

/// The names in a question, in its order, each once.
pub fn names(question: &str) -> Vec<Name> {
    let question = &*timeless(question);
    let runs = runs(question);
    let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count();
    let script = letters(question) > 0 && 2 * runs.iter().map(|r| letters(r.text)).sum::<usize>() <= letters(question);
    let foreign = script || !english(&runs);
    // a headline writes its ordinary words with capitals too
    let long: Vec<&Run> = runs.iter().skip(1).filter(|r| r.text.len() >= 4).collect();
    let title = long.len() >= 3 && 2 * long.iter().filter(|r| capital(r.text)).count() > long.len();
    let mut out: Vec<Name> = vec![];
    let mut joined: Vec<std::ops::Range<usize>> = vec![];
    for (at, name) in identifiers(question) {
        joined.push(at..at + name.text.len());
        if !out.contains(&name) {
            out.push(name);
        }
    }
    let explained: Vec<&str> = runs.iter().filter(|r| abbreviation::explained(question, r.from..r.to)).map(|r| r.text).collect();
    for (nth, run) in runs.iter().enumerate().filter(|(_, r)| !joined.iter().any(|j| j.contains(&r.from))) {
        let word = run.text.to_lowercase();
        let rest = &question[run.to..];
        // the first half of "didn't", "we've"
        let cut = rest.strip_prefix(['\'', '’']).is_some_and(|r| {
            ["t", "re", "ve", "ll", "d", "m"].iter().any(|e| r.strip_prefix(e).is_some_and(|r| !r.starts_with(char::is_alphanumeric)))
        });
        if word.chars().count() < 2 || cut || quantity(&word) || CALENDAR.contains(&word.as_str()) {
            continue;
        }
        let digits = word.chars().filter(|c| c.is_ascii_digit()).count();
        let plain = ordinary(&word);
        let coded = digits > 0 && digits < word.len() || camel(run.text);
        let loud = digits == 0 && !title && run.text.chars().all(char::is_uppercase);
        let inside = capital(run.text) && !starts(question, run.from) && !(kept(question, &runs, nth) && around(question, run.from));
        let (named, odd) = if digits == word.len() {
            (!foreign && digits >= 3 && !amount(question, run), false)
        } else if foreign {
            (!plain && (coded || loud || script), false)
        } else if coded || loud || inside {
            (!plain || inside && !loud && !coded && !title, false)
        } else {
            (!plain, true)
        };
        if named && !out.iter().any(|n| n.words == [word.as_str()]) {
            out.push(Name { text: run.text.to_string(), words: vec![word], odd, explained: explained.contains(&run.text) });
        }
    }
    out
}

/// The signs of another language in a text in Latin letters, words with accents and little words
/// of those languages, and the share of its plain words that are English. In a text all in
/// capitals there are none, and only the signs can tell.
fn signs(runs: &[Run]) -> (usize, f64) {
    let plain: Vec<&str> = runs.iter().map(|r| r.text).filter(|w| w.len() > 1 && w.chars().all(char::is_lowercase)).collect();
    let accented = plain.iter().filter(|w| !w.is_ascii()).count();
    let little = runs.iter().filter(|r| FOREIGN.lines().any(|f| f == r.text.to_lowercase())).count();
    let signs = accented + little;
    let known = match plain.len() {
        0 if signs < 2 => 1.0,
        0 => 0.0,
        all => plain.iter().filter(|w| ordinary(w)).count() as f64 / all as f64,
    };
    (signs, known)
}

/// Whether text in Latin letters is English, by its plain words.
fn english(runs: &[Run]) -> bool {
    let (signs, known) = signs(runs);
    known >= if signs < 2 { ENGLISH } else { MOSTLY }
}

/// Whether a question is in another language than English, for a model that reads those.
///
/// Words that no list knows are no sign of it: "kubelet cgroupfs mismatch" is English. It takes
/// letters of another script, accents, or little words like "der" and "qué".
pub fn other_language(question: &str) -> bool {
    let letters = question.chars().filter(|c| c.is_alphabetic());
    let (all, other) = letters.fold((0, 0), |(all, other), c| (all + 1, other + usize::from(!latin(c))));
    if other > 0 && other as f64 >= SCRIPT * all as f64 {
        return true;
    }
    let (signs, known) = signs(&runs(question));
    signs >= 2 && known < MOSTLY || signs == 1 && known < HARDLY
}

/// Words for a place where knowledge is kept.
const KEPT: [&str; 28] = [
    "archive", "archives", "base", "database", "docs", "documentation", "handbook", "history", "journal", "knowledge", "library",
    "log", "logs", "manual", "memories", "memory", "notebook", "notes", "records", "register", "registry", "repository", "runbook",
    "runbooks", "storage", "store", "vault", "wiki",
];

/// Whether the words with capitals around this one may be what somebody calls the base itself:
/// "Based on the Archival Memory, …", "Look it up in the Team Handbook". It has no entry on
/// itself, and none was asked for. In the question itself, "Who owns Red Vault?", they are a name.
fn kept(question: &str, runs: &[Run], nth: usize) -> bool {
    let joined = |a: usize| capital(runs[a].text) && capital(runs[a + 1].text) && question[runs[a].to..runs[a + 1].from].trim().is_empty();
    let from = (0..nth).rev().take_while(|a| joined(*a)).last().unwrap_or(nth);
    let to = (nth..runs.len() - 1).take_while(|a| joined(*a)).last().map_or(nth, |a| a + 1);
    runs[from..=to].iter().any(|run| KEPT.contains(&run.text.to_lowercase().as_str()))
}

/// Whether this place of the text is in the words around what it asks.
fn around(text: &str, at: usize) -> bool {
    !asking::bare(text).iter().any(|part| {
        let from = part.as_ptr() as usize - text.as_ptr() as usize;
        (from..from + part.len()).contains(&at)
    })
}

fn capital(word: &str) -> bool {
    word.starts_with(char::is_uppercase)
}

fn camel(word: &str) -> bool {
    word.as_bytes().windows(2).any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
}

/// Whether a sentence starts here, so that a capital says nothing.
fn starts(question: &str, at: usize) -> bool {
    let before = question[..at].trim_end_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '!' | '?' | ':'));
    before.is_empty() || before.ends_with(['.', '!', '?', ':'])
}

/// Whether digits standing alone say when or how much ("in 2031", "$500", "12,000", "300 %").
fn amount(question: &str, run: &Run) -> bool {
    let rest = &question[run.to..];
    let year = run.text.len() == 4 && ("1500".."2100").contains(&run.text);
    let part = rest.strip_prefix(['.', ',']).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    year || part || rest.trim_start().starts_with('%') || question[..run.from].ends_with(['$', '€', '£', '.', ','])
}

/// Words a number after them only counts or grades.
const COUNTED: [&str; 16] = [
    "chapter", "class", "day", "grade", "level", "page", "part", "phase", "section", "stage", "step", "tier", "top", "type",
    "week", "year",
];

/// Whether a word, in lower case, can be part of a name: it has letters, and says neither when nor
/// how much.
pub fn telling(word: &str) -> bool {
    word.chars().count() > 1 && word.chars().any(char::is_alphabetic) && !quantity(word) && !CALENDAR.contains(&word)
}

/// Whether a number after `word` counts parts: "phase 2".
pub fn counted_by(word: &str) -> bool {
    COUNTED.contains(&word)
}

/// The question with the moments written out in it, "2026-07-04T10:00:00Z", left blank: they
/// say when and name nothing.
fn timeless(question: &str) -> Cow<'_, str> {
    static MOMENT: OnceLock<regex::Regex> = OnceLock::new();
    let moment = MOMENT.get_or_init(|| {
        let (day, time, zone) = ("[0-9]{4}-[0-9]{2}-[0-9]{2}", "[0-9]{2}(:[0-9]{2}){0,2}([.][0-9]+)?", "(Z|[+-][0-9]{2}(:?[0-9]{2})?)?");
        regex::Regex::new(&format!("(?i){day}T{time}{zone}")).expect("the pattern of a moment")
    });
    moment.replace_all(question, |moment: &regex::Captures| " ".repeat(moment[0].len()))
}

/// Identifiers written with joints, each with its place: `host-17`, `192.0.2.17`, `max_retry`.
fn identifiers(question: &str) -> Vec<(usize, Name)> {
    let joint = |c: char| matches!(c, '-' | '_' | '.' | ':' | '/' | '#');
    let mut out: Vec<(usize, Name)> = vec![];
    for token in question.split(|c: char| !(c.is_ascii_alphanumeric() || joint(c))) {
        let token = token.trim_matches(joint);
        let at = token.as_ptr() as usize - question.as_ptr() as usize;
        let words: Vec<String> = token.split(joint).map(str::to_lowercase).collect();
        let number = |w: &String| w.chars().all(|c| c.is_ascii_digit());
        let version = |w: &String| w.strip_prefix('v').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        let plain = |w: &String| number(w) || quantity(w) || COUNTED.contains(&w.as_str()) || w.len() > 3 && ordinary(w);
        // one of many of a kind (`node-3`), but not `top-10` or `phase-2`
        let numbered = words.len() == 2 && number(&words[1]) && !number(&words[0]) && !COUNTED.contains(&words[0].as_str());
        let identifier = if words.len() < 2 || words.iter().any(String::is_empty) {
            false
        } else if words.iter().all(number) {
            // an address or a version; two numbers are a fraction, a range or a time
            token.matches('.').count() >= 2 && !token.contains(['-', '/']) && words[0].len() < 4 && !date(&words)
        } else {
            token.contains('_') || numbered || words.iter().any(|w| number(w) || version(w)) && !words.iter().all(plain)
        };
        if identifier {
            out.push((at, Name { text: token.to_string(), words, odd: false, explained: false }));
        }
    }
    out
}

/// 22.12.2026
fn date(words: &[String]) -> bool {
    words.len() == 3 && words[2].len() == 4
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
