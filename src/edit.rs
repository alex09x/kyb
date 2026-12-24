/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Changes to a part of an entry.
//!
//! A change names its place by the text that stands there or by a heading, never by a line
//! number. All changes of a request speak of the version their writer read, and they are made
//! together or not at all. A place that is not there, or that could be another one, is refused
//! with what the entry has instead: the server never guesses which one was meant.

use crate::edit_parts::{self as parts, Part, Unclear};
use serde::{Deserialize, Serialize};
use std::ops::Range;

const BREAKS: [char; 2] = ['\n', '\r'];
/// So many lines are shown of an entry that does not have what a change names.
const SHOWN: usize = 5;
/// So much of a line is shown.
const CLIPPED: usize = 220;

/// One of `{old, new}`, `{append}` and `{section, new}`. With `section` the first two look only
/// under that heading.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    #[serde(default, alias = "old_string")]
    pub old: Option<String>,
    #[serde(default, alias = "new_string")]
    pub new: Option<String>,
    #[serde(default)]
    pub append: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shown {
    pub line: usize,
    pub text: String,
}

/// Why a change cannot be made to this text.
#[derive(Debug, PartialEq)]
pub struct Misfit {
    pub reason: &'static str,
    pub error: String,
    /// Which one, from 0.
    pub change: usize,
    pub lines: Vec<Shown>,
}

/// Where a change came to stand in the new text.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub change: usize,
    pub at: Range<usize>,
    /// What stood there before.
    pub gone: String,
}

#[derive(Debug, PartialEq)]
pub struct Edited {
    pub body: String,
    pub places: Vec<Place>,
    /// Changes whose text the entry has already.
    pub held: Vec<usize>,
}

struct Span {
    change: usize,
    at: Range<usize>,
    text: String,
}

fn misfit(reason: &'static str, error: impl Into<String>, lines: Vec<Shown>) -> Misfit {
    Misfit { reason, error: error.into(), change: 0, lines }
}

/// The line of `text` that `at` falls into, cut to what stands around it.
pub fn shown(text: &str, at: usize) -> Shown {
    let from = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let to = text[at..].find('\n').map_or(text.len(), |n| at + n);
    let (line, inside) = (text[..from].matches('\n').count() + 1, text[from..at].chars().count());
    let all: Vec<char> = text[from..to].chars().collect();
    let start = if all.len() <= CLIPPED { 0 } else { inside.saturating_sub(CLIPPED / 3).min(all.len() - CLIPPED) };
    let end = (start + CLIPPED).min(all.len());
    let dots = |cut: bool| if cut { "…" } else { "" };
    let text = format!("{}{}{}", dots(start > 0), all[start..end].iter().collect::<String>(), dots(end < all.len()));
    Shown { line, text: text.trim().to_string() }
}

/// Makes `changes` to `body`, each at the place it has there before any of them is made. When
/// some do not fit none is made, and all of those are told of.
pub fn apply(body: &str, changes: &[Change]) -> Result<Edited, Vec<Misfit>> {
    let (mut spans, mut held, mut unfit): (Vec<Span>, Vec<usize>, Vec<Misfit>) = (vec![], vec![], vec![]);
    for (i, change) in changes.iter().enumerate() {
        match place(body, change, &spans) {
            Ok(Some((at, text))) => spans.push(Span { change: i, at, text }),
            Ok(None) => held.push(i),
            Err(m) => unfit.push(Misfit { change: i, ..m }),
        }
    }
    if !unfit.is_empty() {
        return Err(unfit);
    }
    // what is added at one place keeps the order it was given in
    spans.sort_by_key(|s| (s.at.start, s.at.end));
    if let Some([a, b]) = spans.windows(2).find(|two| two[1].at.start < two[0].at.end) {
        let (first, second) = (a.change.min(b.change), a.change.max(b.change));
        let error = format!("it changes the same text as edits[{first}]. Make them one change");
        return Err(vec![Misfit { change: second, ..misfit("overlap", error, vec![shown(body, b.at.start)]) }]);
    }
    let (mut out, mut places, mut done) = (String::with_capacity(body.len()), vec![], 0);
    for span in spans {
        out.push_str(&body[done..span.at.start]);
        let from = out.len();
        out.push_str(&span.text);
        places.push(Place { change: span.change, at: from..out.len(), gone: body[span.at.clone()].to_string() });
        done = span.at.end;
    }
    out.push_str(&body[done..]);
    Ok(Edited { body: out, places, held })
}

/// The bytes a change takes the place of and what it puts there; None when the entry has it.
fn place(body: &str, change: &Change, before: &[Span]) -> Result<Option<(Range<usize>, String)>, Misfit> {
    let part = match change.section.as_deref().filter(|name| !name.trim().is_empty()) {
        Some(name) => Some(part(body, name)?),
        None => None,
    };
    match (&change.old, &change.new, &change.append, part) {
        (Some(old), Some(new), None, part) => replace(body, part.map_or(0..body.len(), |p| p.text), old, new).map(Some),
        (None, None, Some(text), part) => append(body, part, text, before),
        (None, Some(new), None, Some(part)) => Ok(Some(rewrite(body, &part, new))),
        (Some(_), None, None, _) => Err(misfit("invalid", "it has old and no new. An empty new takes the text out", vec![])),
        (None, Some(_), None, None) => {
            Err(misfit("invalid", "it has new and no place for it: give old, the text it replaces, or section", vec![]))
        }
        _ => Err(misfit("invalid", "a change is {old, new}, {append} or {section, new}, and only one of them", vec![])),
    }
}

fn part(body: &str, name: &str) -> Result<Part, Misfit> {
    parts::find(body, name).map_err(|unclear| match unclear {
        Unclear::Missing(names) if names.is_empty() => misfit(
            "no_section",
            format!("the entry has no heading or label '{name}', and no other either. Use old and new, or append without section"),
            vec![],
        ),
        Unclear::Missing(names) => {
            let error = format!(
                "the entry has no heading or label '{name}'. It has: {}. To begin a new part, append a text that starts with its heading",
                names.join(", ")
            );
            misfit("no_section", error, vec![])
        }
        Unclear::Several(found) => {
            let error = format!("the entry has {} parts called '{name}'. Use old and new with text of the one you mean", found.len());
            misfit("ambiguous", error, found.iter().take(SHOWN).map(|p| shown(body, p.from)).collect())
        }
    })
}

/// Whether the ends of a match fall inside a word or a number: "port 80" is not in "port 8080".
fn cuts(text: &str, at: &Range<usize>) -> bool {
    let word = |c: Option<char>| {
        c.is_some_and(|c| match c {
            // an accent may be a character of its own
            '_' | '\u{300}'..='\u{36f}' => true,
            // scripts from Thai on write no space between words; more Latin and Greek stands among them
            '\u{e00}'..='\u{1dff}' | '\u{2000}'.. => false,
            _ => c.is_alphanumeric(),
        })
    };
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let point = |c: Option<char>| c.is_some_and(|c| matches!(c, '.' | ','));
    let split = |inner: Option<char>, next: Option<char>, after: Option<char>| {
        word(inner) && word(next) || digit(inner) && point(next) && digit(after)
    };
    let (mut left, mut right) = (text[..at.start].chars().rev(), text[at.end..].chars());
    let inner = &text[at.clone()];
    split(inner.chars().next(), left.next(), left.next()) || split(inner.chars().next_back(), right.next(), right.next())
}

/// Every place where `what` stands in `text`, also one that begins inside the one before it:
/// "0 | 0" is in "0 | 0 | 0" twice.
fn all(text: &str, what: &str) -> Vec<Range<usize>> {
    let (mut found, mut from) = (vec![], 0);
    let Some(first) = what.chars().next() else { return found };
    while let Some(at) = text[from..].find(what) {
        found.push(from + at..from + at + what.len());
        from += at + first.len_utf8();
    }
    found
}

pub fn whole(text: &str, what: &str) -> Vec<Range<usize>> {
    all(text, what).into_iter().filter(|at| !cuts(text, at)).collect()
}

/// Where the words of `old` stand one after another, however the lines are broken.
fn loose(text: &str, old: &str) -> Vec<Range<usize>> {
    let words: Vec<&str> = old.split_whitespace().collect();
    let mut found = vec![];
    for Range { start: at, mut end } in all(text, words[0]) {
        let fits = words[1..].iter().all(|word| {
            let rest = &text[end..];
            let next = rest.trim_start();
            let fits = next.len() < rest.len() && next.starts_with(word);
            if fits {
                end += rest.len() - next.len() + word.len();
            }
            fits
        });
        if fits {
            found.push(at..end);
        }
    }
    found
}

fn replace(body: &str, scope: Range<usize>, old: &str, new: &str) -> Result<(Range<usize>, String), Misfit> {
    let (old, mut new) = (old.trim_matches(BREAKS), new.trim_matches(BREAKS));
    if old.trim().is_empty() {
        return Err(misfit("invalid", "old is empty. To add text, use append", vec![]));
    }
    let text = &body[scope.clone()];
    let mut found = all(text, old);
    if found.is_empty() {
        // quoted with its lines broken elsewhere, it is the same text
        (found, new) = (loose(text, old), new.trim());
    }
    let own: Vec<&Range<usize>> = found.iter().filter(|at| !cuts(text, at)).collect();
    let lines = |of: &[&Range<usize>]| of.iter().take(SHOWN).map(|at| shown(body, scope.start + at.start)).collect();
    let at = match own[..] {
        [one] => scope.start + one.start..scope.start + one.end,
        [] if !found.is_empty() => {
            let error = "this text stands there only inside a longer word or number. Quote the whole of it";
            return Err(misfit("not_found", error, lines(&found.iter().collect::<Vec<_>>())));
        }
        [] => return Err(absent(body, scope, old, new)),
        _ => {
            let error = format!(
                "this text stands there {} times, and it is not clear which one is meant. Quote more of what is around it, or name its section",
                own.len()
            );
            return Err(misfit("ambiguous", error, lines(&own)));
        }
    };
    if new.trim().is_empty() {
        return Ok((taken(body, at), String::new()));
    }
    Ok((at, new.to_string()))
}

/// The refusal for a text that is not there: what comes closest to it, and whether the text that
/// was to take its place is there already.
fn absent(body: &str, scope: Range<usize>, old: &str, new: &str) -> Misfit {
    if let Some(at) = whole(&body[scope.clone()], new.trim()).first().filter(|_| !new.trim().is_empty()) {
        let error = "the entry has no such text, but what you put in its place stands there already: this change may have been made before";
        return misfit("not_found", error, vec![shown(body, scope.start + at.start)]);
    }
    let words = |text: &str| -> std::collections::HashSet<String> {
        text.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(str::to_lowercase).collect()
    };
    let asked = words(old);
    let mut near: Vec<(usize, usize)> = vec![];
    let mut from = scope.start;
    for line in body[scope].split_inclusive('\n') {
        let common = words(line).intersection(&asked).count();
        near.extend((common * 2 >= asked.len() && common > 0).then_some((common, from)));
        from += line.len();
    }
    near.sort_by_key(|(common, at)| (std::cmp::Reverse(*common), *at));
    let error = "the entry has no such text. Quote it exactly as the entry has it";
    misfit("not_found", error, near.iter().take(2).map(|(_, at)| shown(body, *at)).collect())
}

/// What goes with a text that is taken out: the line it filled, with the mark of its list, and
/// the blank lines that would then stand next to each other.
fn taken(body: &str, at: Range<usize>) -> Range<usize> {
    let line = body[..at.start].rfind('\n').map_or(0, |n| n + 1);
    let end = body[at.end..].find('\n').map_or(body.len(), |n| at.end + n);
    let before = &body[line..at.start];
    if !body[at.end..end].trim().is_empty() || !(before.trim().is_empty() || parts::item(before) && before.split_whitespace().count() == 1) {
        let gap = before.ends_with(' ') && body[at.end..].chars().next().is_none_or(|c| c.is_whitespace() || ".,;:)".contains(c));
        return at.start - gap as usize..at.end;
    }
    let below = &body[end..];
    let blank = below.len() - below.trim_start_matches(BREAKS).len();
    if below.trim().is_empty() {
        return body[..line].trim_end().len()..body.len();
    }
    let apart = line == 0 || body[..line].ends_with("\n\n");
    line..end + if apart { blank } else { blank.min(1) }
}

fn rewrite(body: &str, part: &Part, new: &str) -> (Range<usize>, String) {
    let mut new = new.trim_matches(BREAKS);
    // said again before its text, the heading would stand there twice
    let first = new.lines().next().unwrap_or_default();
    let again = |name: &str| parts::plain(name) == parts::plain(&part.name);
    if parts::heading(first).is_some_and(|(_, name)| again(name)) {
        new = new[first.len()..].trim_start_matches(BREAKS);
    } else if let Some((_, behind)) = parts::label(first).filter(|(name, _)| again(name)) {
        new = new[behind..].trim_start_matches(' ').trim_start_matches(BREAKS);
    }
    if new.trim().is_empty() {
        return (taken(body, part.from..part.text.end), String::new());
    }
    let gap = match (part.text.is_empty(), part.is_label()) {
        (false, _) => "",
        (true, true) => "\n",
        (true, false) => "\n\n",
    };
    (part.text.clone(), format!("{gap}{new}"))
}

fn append(body: &str, part: Option<Part>, text: &str, before: &[Span]) -> Result<Option<(Range<usize>, String)>, Misfit> {
    let text = text.trim_matches(BREAKS).trim_end();
    if text.trim().is_empty() {
        return Err(misfit("invalid", "append is empty", vec![]));
    }
    // a new heading goes behind all of the part, other text before the parts within it
    let at = |p: &Part| if parts::heading(text).is_some() { p.text.end } else { p.own };
    let held = &body[part.as_ref().map_or(0..body.len(), |p| p.text.start..at(p).max(p.text.start))];
    let line = |c: Option<char>| c.is_none_or(|c| c == '\n');
    let mut same = held.match_indices(text);
    if same.any(|(at, _)| line(held[..at].chars().next_back()) && line(held[at + text.len()..].chars().next())) {
        return Ok(None);
    }
    let at = part.as_ref().map_or(body.trim_end().len(), at);
    let last = before.iter().rev().find(|s| s.at == (at..at)).map_or(&body[..at], |s| &s.text);
    Ok(Some((at..at, format!("{}{text}", joint(last, text, part.is_some_and(|p| p.is_label() && p.text.is_empty()))))))
}

/// What stands between a text and one added after it: a line break within a list or a table and
/// after a label, otherwise a blank line.
fn joint(before: &str, after: &str, labelled: bool) -> &'static str {
    let before = before.trim_end();
    if before.is_empty() {
        return "";
    }
    let block = &before[before.rfind("\n\n").map_or(0, |n| n + 2)..];
    // what is indented goes on with the item above it
    let last = block.lines().rev().find(|l| parts::item(l) || !l.starts_with([' ', '\t'])).unwrap_or_default();
    let list = parts::item(after) && (parts::item(block) || parts::item(last));
    let table = after.starts_with('|') && last.starts_with('|');
    if list || table || labelled { "\n" } else { "\n\n" }
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
