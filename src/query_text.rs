/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What the query parser of the index is given for a question.
//!
//! The parser reads a language of its own: `field:value`, `-word`, `[a TO b]`, `word^2`. A
//! question is ordinary text with the same marks in it. "gone: 404" asked for 404 in a field
//! called `gone`, "the relay - quarn" left out whatever has the word quarn, and after the
//! bracket in "a) restart it" nothing was read at all. [`plain`] keeps of that language what
//! people write on purpose: quotes, and with a capital AND or OR between words also NOT, a
//! minus and brackets.
//!
//! [`safe`] stands before the parser whatever the switches say, and bounds the work that one
//! question can ask of it.

use std::sync::OnceLock;

/// The marks that end a word. The others (`-`, `.`, `/`, `'`) stand inside names, and marks of
/// other scripts inside words.
const APART: &str = "()[]{}<>\"^*~`|!?;,…—–→«»“”„、。，！？；：（）「」『』【】《》";

/// A text with more opening brackets or more NOT than this is no query. Their number bounds the
/// depth, wherever a quotation ends.
const GROUPS: usize = 10;
const DENIALS: usize = 50;
/// So many words of a question are read.
const WORDS: usize = 1000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Piece<'a> {
    Word(&'a str),
    /// The words between two quotes.
    Phrase(&'a str),
    Open,
    Close,
    And,
    Or,
    Not,
    /// Right before a word.
    Minus,
    Plus,
}

impl Piece<'_> {
    fn operand(&self) -> bool {
        matches!(self, Piece::Word(_) | Piece::Phrase(_))
    }

    fn joins(&self) -> bool {
        matches!(self, Piece::And | Piece::Or)
    }
}

/// The question for the parser: ordinary text unless it is written as a query. One without a
/// word stays what it is, `*` for everything too.
pub fn plain(question: &str) -> String {
    let pieces = pieces(question);
    if !pieces.iter().any(Piece::operand) {
        return question.to_string();
    }
    let ends = |p: &Piece| p.operand() || *p == Piece::Close;
    let joined = (1..pieces.len()).any(|at| {
        let after = || pieces[at..].iter().find(|p| !p.joins());
        pieces[at].joins() && ends(&pieces[at - 1]) && after().is_some_and(|p| *p != Piece::Close)
    });
    // "HOW TO STOP AND RESTART" is a headline, "HTTP AND NOT TLS" is none
    let letters = |test: fn(char) -> bool| {
        pieces.iter().any(|p| matches!(p, Piece::Word(text) | Piece::Phrase(text) if text.contains(test)))
    };
    let headline = letters(char::is_uppercase) && !letters(char::is_lowercase) && pieces.windows(2).any(|p| p[0].operand() && p[1].operand());
    if joined && !headline {
        query(&pieces)
    } else {
        text(&pieces)
    }
}

fn pieces(question: &str) -> Vec<Piece<'_>> {
    let mut out = vec![];
    let mut at = 0;
    while let Some(c) = question[at..].chars().next() {
        let before = question[..at].chars().next_back();
        let rest = &question[at + c.len_utf8()..];
        let starts = before.is_none_or(|b| b.is_whitespace() || b == '(');
        let word = |c: char| c.is_alphanumeric() || matches!(c, '"' | '(');
        at += c.len_utf8();
        match c {
            '(' => out.push(Piece::Open),
            ')' => out.push(Piece::Close),
            // after a letter or a digit it is an inch, or closes nothing
            '"' if before.is_none_or(|b| !b.is_alphanumeric()) => {
                if let Some(end) = rest.find('"') {
                    if rest[..end].contains(char::is_alphanumeric) {
                        out.push(Piece::Phrase(&rest[..end]));
                    }
                    at += end + 1;
                }
            }
            '-' if starts && rest.starts_with(word) => out.push(Piece::Minus),
            '+' if starts && rest.starts_with(word) => out.push(Piece::Plus),
            _ if c.is_whitespace() || APART.contains(c) => {}
            _ => {
                let from = at - c.len_utf8();
                at = from + length(&question[from..]);
                match &question[from..at] {
                    "AND" => out.push(Piece::And),
                    "OR" => out.push(Piece::Or),
                    "NOT" => out.push(Piece::Not),
                    word if word.contains(char::is_alphanumeric) => out.push(Piece::Word(word)),
                    _ => {}
                }
            }
        }
    }
    out
}

/// How much of `text` is its first word. A comma between digits belongs to a number.
fn length(text: &str) -> usize {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let ends = |at: usize, c: char| {
        let number = c == ',' && digit(text[..at].chars().next_back()) && digit(text[at + 1..].chars().next());
        c.is_whitespace() || APART.contains(c) && !number
    };
    text.char_indices().find(|(at, c)| ends(*at, *c)).map_or(text.len(), |(at, _)| at)
}

/// `text` as nothing but a word. The parser takes the parts of a joined one for words side by
/// side, and a colon joins them like a dash.
fn word(text: &str) -> String {
    let own = text.trim_matches(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric()).replace(':', "-");
    match own.as_str() {
        "AND" | "OR" | "NOT" => own.to_lowercase(),
        _ => own,
    }
}

/// The words of ordinary text. Those around a colon are two: "port:9310" may be "port 9310" in
/// an entry, and "it listens on 9310" as well.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    let apart = |c: char| c.is_whitespace() || c == ':' || APART.contains(c) && c != ',';
    text.split(apart).filter(|word| word.contains(char::is_alphanumeric)).map(word)
}

fn phrase(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', " ").trim())
}

/// Ordinary text: the words, and those in quotes also side by side.
fn text(pieces: &[Piece]) -> String {
    let (mut out, mut quoted) = (vec![], vec![]);
    for piece in pieces {
        match piece {
            Piece::Word(text) => out.extend(words(text)),
            Piece::Phrase(text) => {
                let before = out.len();
                out.extend(words(text));
                if out.len() > before + 1 {
                    quoted.push(phrase(text));
                }
            }
            Piece::And => out.push("and".into()),
            Piece::Or => out.push("or".into()),
            Piece::Not => out.push("not".into()),
            Piece::Minus | Piece::Plus | Piece::Open | Piece::Close => {}
        }
    }
    out.extend(quoted);
    out.join(" ")
}

/// A query: what joins its words is kept where it joins two of them, a bracket where it has a
/// pair.
fn query(pieces: &[Piece]) -> String {
    let (mut open, mut operands) = (vec![], 0);
    let mut paired = vec![false; pieces.len()];
    for (at, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Open => open.push((at, operands)),
            Piece::Close => {
                // a pair with nothing in it groups nothing
                if let Some((from, _)) = open.pop().filter(|(_, before)| operands > *before) {
                    (paired[from], paired[at]) = (true, true);
                }
            }
            _ => operands += usize::from(piece.operand()),
        }
    }
    let bracket = |p: &Piece| matches!(p, Piece::Open | Piece::Close);
    let kept: Vec<Piece> = pieces.iter().zip(&paired).filter(|(p, paired)| !bracket(p) || **paired).map(|(p, _)| *p).collect();
    let mut out = String::new();
    let mut last = None;
    for (at, piece) in kept.iter().enumerate() {
        let next = kept.get(at + 1);
        let operand = next.is_some_and(|n| n.operand() || *n == Piece::Open);
        match piece {
            Piece::And | Piece::Or => {
                let after = operand || next.is_some_and(|n| matches!(n, Piece::Not | Piece::Minus | Piece::Plus));
                if !after || !matches!(last, Some(Piece::Word(_) | Piece::Phrase(_) | Piece::Close)) {
                    continue;
                }
                out.push_str(if *piece == Piece::And { "AND " } else { "OR " });
            }
            Piece::Not | Piece::Minus if operand => out.push('-'),
            Piece::Plus if operand => out.push('+'),
            Piece::Not | Piece::Minus | Piece::Plus => continue,
            Piece::Open => out.push('('),
            Piece::Close => out.push_str(") "),
            Piece::Word(text) => out.push_str(&(word(text) + " ")),
            Piece::Phrase(text) => out.push_str(&(phrase(text) + " ")),
        }
        last = Some(*piece);
    }
    out.trim_end().to_string()
}

/// `question` within the bounds of what the parser is given.
pub fn safe(question: &str) -> String {
    static WEIGHT: OnceLock<regex::Regex> = OnceLock::new();
    static DENIAL: OnceLock<regex::Regex> = OnceLock::new();
    let pattern = |raw: &str| regex::Regex::new(raw).expect("a pattern of the query parser");
    // these four are white space to the parser, any other kind becomes a space
    let known = |c: char| !c.is_whitespace() || matches!(c, ' ' | '\t' | '\r' | '\n');
    let mut out: String = first_words(question).chars().map(|c| if known(c) { c } else { ' ' }).collect();
    // a weight is left out where brackets follow a field name. Where those end only the parser can
    // tell, so none stays
    if out.match_indices(':').any(|(at, _)| out[at + 1..].trim_start().starts_with('(')) {
        out = WEIGHT.get_or_init(|| pattern(r"\^[0-9.]*")).replace_all(&out, " ").into_owned();
    }
    if out.matches('(').count() > GROUPS {
        out = out.replace(['(', ')'], " ");
    }
    let denial = DENIAL.get_or_init(|| pattern(r"\bNOT\b"));
    if denial.find_iter(&out).count() > DENIALS {
        out = denial.replace_all(&out, " ").into_owned();
    }
    out
}

/// `question` up to the last word that is read.
fn first_words(question: &str) -> &str {
    let starts = |(at, c): &(usize, char)| c.is_alphanumeric() && !question[..*at].ends_with(char::is_alphanumeric);
    question.char_indices().filter(starts).nth(WORDS).map_or(question, |(at, _)| &question[..at])
}

#[cfg(test)]
#[path = "query_text_tests.rs"]
mod tests;
