/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The parts of an entry that a change can name.
//!
//! Agents divide an entry in three ways: a heading (`## Ports`), a line that is nothing but a
//! label (`History:`, `**Ports**`), and a paragraph that begins with one (`**Why.** So that ...`,
//! `Fix: restart it`). A heading owns what follows up to the next one of its rank. A label owns
//! the block it opens, with the lists, tables and code that go on from it, and no more: a
//! paragraph after that may well speak of something else.

use std::ops::Range;

/// The rank of a label, below that of every heading.
const LABEL: usize = 7;
/// A label with text behind it is this short, or it is the beginning of a sentence.
const LABEL_WORDS: usize = 4;
const LABEL_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Without the marks around it.
    pub name: String,
    pub rank: usize,
    /// Where its heading or label begins.
    pub from: usize,
    /// What it owns, without the blank lines around.
    pub text: Range<usize>,
    /// Where its own text ends: what follows belongs to a heading below it.
    pub own: usize,
}

impl Part {
    pub fn is_label(&self) -> bool {
        self.rank == LABEL
    }
}

struct Line<'a> {
    from: usize,
    text: &'a str,
    /// Inside a fence, or the fence itself.
    code: bool,
}

/// The run of backticks or tildes a line of code begins or ends with, and what follows it.
pub fn fence(text: &str) -> Option<(char, usize, &str)> {
    let text = text.trim_start();
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let count = text.chars().take_while(|c| *c == mark).count();
    (count >= 3 && !text[count..].contains(mark)).then(|| (mark, count, text[count..].trim()))
}

fn lines(body: &str) -> Vec<Line<'_>> {
    let (mut from, mut open) = (0, None);
    let mut out = vec![];
    for raw in body.split_inclusive('\n') {
        let text = raw.trim_end_matches(['\n', '\r']);
        let was = open;
        match (open, fence(text)) {
            (None, Some((mark, count, _))) => open = Some((mark, count)),
            (Some((mark, least)), Some((same, count, ""))) if mark == same && count >= least => open = None,
            _ => {}
        }
        out.push(Line { from, text, code: was.is_some() || open.is_some() });
        from += raw.len();
    }
    out
}

/// The rank and the name of a heading.
pub fn heading(text: &str) -> Option<(usize, &str)> {
    let rank = text.bytes().take_while(|b| *b == b'#').count();
    let name = &text[rank..];
    let own = (1..LABEL).contains(&rank) && (name.is_empty() || name.starts_with([' ', '\t']));
    own.then(|| (rank, name.trim().trim_end_matches('#').trim_end()))
}

/// The label a line begins with, and where the text behind it goes on.
pub fn label(text: &str) -> Option<(&str, usize)> {
    if let Some(bold) = text.strip_prefix("**") {
        let end = bold.find("**").filter(|end| !bold[..*end].trim().is_empty())?;
        let behind = end + 4;
        return Some((&bold[..end], behind + text[behind..].starts_with(':') as usize));
    }
    let end = text.find(':')?;
    let (name, rest) = (&text[..end], &text[end + 1..]);
    let alone = rest.trim().is_empty();
    let short = name.len() <= LABEL_CHARS && (alone || name.split_whitespace().count() <= LABEL_WORDS);
    let own = name.starts_with(char::is_uppercase) && short && (alone || rest.starts_with(' '));
    own.then_some((name, end + 1))
}

/// Whether a line is an item of a list.
pub fn item(text: &str) -> bool {
    let text = text.trim_start();
    let rest = text.strip_prefix(['-', '*', '+']).or_else(|| {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        text[digits..].strip_prefix(['.', ')']).filter(|_| (1..=9).contains(&digits))
    });
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
}

/// A name without its marks, so that `## Ports`, `**Ports:**` and `ports` are one.
pub fn plain(name: &str) -> String {
    let bare = name.trim_matches(|c: char| c.is_whitespace() || matches!(c, '#' | '*' | '_' | ':' | '.' | '`'));
    bare.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The bytes of the lines `rows` without the blank ones around, or an empty place at `at`.
fn filled(lines: &[Line], rows: Range<usize>, at: usize) -> Range<usize> {
    let mut held = lines[rows].iter().filter(|line| !line.text.trim().is_empty());
    let Some(first) = held.next() else { return at..at };
    let last = held.next_back().unwrap_or(first);
    first.from..last.from + last.text.trim_end().len()
}

/// Every part of `body`, in the order they stand.
pub fn parts(body: &str) -> Vec<Part> {
    let lines = lines(body);
    let rank_of = |i: usize| heading(lines[i].text).filter(|_| !lines[i].code).map(|(rank, _)| rank);
    let labelled = |i: usize| !lines[i].code && rank_of(i).is_none() && label(lines[i].text).is_some();
    let mut out = vec![];
    for (i, line) in lines.iter().enumerate().filter(|(_, line)| !line.code) {
        let end = line.from + line.text.trim_end().len();
        if let Some((rank, name)) = heading(line.text) {
            let until = |most: usize| (i + 1..lines.len()).find(|j| rank_of(*j).is_some_and(|r| r <= most)).unwrap_or(lines.len());
            let text = filled(&lines, i + 1..until(rank), end);
            let own = filled(&lines, i + 1..until(LABEL), end).end;
            out.push(Part { name: name.into(), rank, from: line.from, text, own });
        } else if let Some((name, behind)) = label(line.text) {
            let rest = &line.text[behind..];
            let mut text = filled(&lines, i + 1..block(&lines, i + 1, rest.trim().is_empty(), labelled), end);
            if !rest.trim().is_empty() {
                text = line.from + line.text.len() - rest.trim_start().len()..text.end;
            }
            out.push(Part { name: name.trim_end_matches([':', '.']).into(), rank: LABEL, from: line.from, own: text.end, text });
        }
    }
    out
}

/// Where the block ends that a label opens in the line before `from`. It goes on over a blank
/// line only to a list, a table, code or what is indented, and when nothing has come yet.
fn block(lines: &[Line], from: usize, alone: bool, labelled: impl Fn(usize) -> bool) -> usize {
    let (mut empty, mut blank) = (alone, false);
    for (i, line) in lines.iter().enumerate().skip(from) {
        let text = line.text;
        if text.trim().is_empty() && !line.code {
            blank = true;
            continue;
        }
        let goes_on = line.code || item(text) || text.starts_with(['|', ' ', '\t']);
        if !line.code && (heading(text).is_some() || labelled(i)) || blank && !empty && !goes_on {
            return i;
        }
        (empty, blank) = (false, false);
    }
    lines.len()
}

/// Why no single part goes by a name.
#[derive(Debug, PartialEq)]
pub enum Unclear {
    /// None does; the names there are.
    Missing(Vec<String>),
    /// These do.
    Several(Vec<Part>),
}

/// The part called `name`. With `#` before it, a heading of that rank.
pub fn find(body: &str, name: &str) -> Result<Part, Unclear> {
    let (rank, asked) = (heading(name.trim()).map(|(rank, _)| rank), plain(name));
    let all = parts(body);
    let mut found: Vec<Part> = all.iter().filter(|p| plain(&p.name) == asked && rank.is_none_or(|r| r == p.rank)).cloned().collect();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(Unclear::Missing(all.into_iter().map(|p| p.name).collect())),
        _ => Err(Unclear::Several(found)),
    }
}
