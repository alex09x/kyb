/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What the writer of a change sees of it: where its text stands now, and where the value it
//! took out still does. A new port next to the old one in the headline is no update.

use crate::edit::{shown, whole, Edited};
use crate::edit_parts::heading;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// So many places are shown, and so many of an old value.
const PLACES: usize = 8;
const VALUES: usize = 5;

/// The changed places as the entry has them now.
pub fn now(edited: &Edited) -> Vec<Value> {
    let place = |p: &crate::edit::Place| {
        let text = &edited.body[p.at.clone()];
        let at = p.at.start + text.len() - text.trim_start().len();
        if text.trim().is_empty() {
            return json!({"taken_out": shown(p.gone.trim(), 0).text});
        }
        let mut v = json!(shown(&edited.body, at));
        let more = text.trim().lines().count() - 1;
        if more > 0 {
            v["and_lines_after"] = json!(more);
        }
        v
    };
    edited.places.iter().take(PLACES).map(place).collect()
}

/// Where a value that a change took out still stands, with the headline as `title`.
pub fn still(title: &str, edited: &Edited) -> Vec<Value> {
    let said: Vec<&str> = edited.places.iter().map(|p| &edited.body[p.at.clone()]).collect();
    let gone: BTreeSet<&str> = edited.places.iter().flat_map(|p| values(&p.gone)).collect();
    let mut out = vec![];
    for value in gone.into_iter().filter(|value| said.iter().all(|text| whole(text, value).is_empty())) {
        if !whole(title, value).is_empty() {
            out.push(json!({"value": value, "in": "title", "text": title}));
        }
        // a line with a date says what was so on that day
        let lines = whole(&edited.body, value).into_iter().filter(|at| !dated(&edited.body, at.start));
        for at in lines.take(2) {
            let line = shown(&edited.body, at.start);
            out.push(json!({"value": value, "in": format!("line {}", line.line), "text": line.text}));
        }
    }
    out.truncate(VALUES);
    out
}

/// The headings that stood in a text a change replaced and are not in the new one.
pub fn headings_gone(edited: &Edited) -> Vec<String> {
    let names = |text: &str| -> Vec<String> { text.lines().filter_map(heading).map(|(_, name)| name.to_string()).collect() };
    let left = names(&edited.body);
    edited.places.iter().flat_map(|p| names(&p.gone)).filter(|name| !left.contains(name)).collect()
}

fn date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && [0, 1, 2, 3, 5, 6, 8, 9].iter().all(|i| b[*i].is_ascii_digit())
}

fn dated(body: &str, at: usize) -> bool {
    let from = body[..at].rfind('\n').map_or(0, |n| n + 1);
    let to = body[at..].find('\n').map_or(body.len(), |n| at + n);
    words(&body[from..to]).any(date)
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    let apart = |c: char| c.is_whitespace() || "()[]{}\"'`,;|<>=/".contains(c);
    text.split(apart).map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).filter(|w| !w.is_empty())
}

/// The numbers and names with a digit in them. A date or a year says when and not what, and of
/// short numbers a text has many.
fn values(text: &str) -> Vec<&str> {
    let year = |w: &str| w.len() == 4 && (w.starts_with("19") || w.starts_with("20"));
    let value = |w: &&str| {
        w.len() > 2 && w.contains(|c: char| c.is_ascii_digit()) && !date(w) && !(year(w) && w.bytes().all(|b| b.is_ascii_digit()))
    };
    // a day with its time is taken apart by the colons in it
    words(text).filter(|w| !date(w)).flat_map(|w| w.split(':')).filter(value).collect()
}
