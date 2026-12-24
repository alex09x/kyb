/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Statements that lead from one to the next, for a question that no single one answers.
//!
//! "Which country is the spouse of the author of Tall Grass a citizen of?" takes three: who wrote
//! it, whom they married, where that person is a citizen. In a long record they stand anywhere
//! and share no words with each other but the names, so a search for the question finds the
//! first of them at best. Here each name in a statement leads to the statements about it
//! (index_steps.rs), and of all the ways those are kept that hold the most of the question.
//!
//! It is done when a request asks for it (`steps=true`): only whoever asks knows that the
//! question is one of several steps, and for any other there is nothing to be told here. No
//! model takes part, so it takes milliseconds.

use crate::index::{tells, Reading, SearchOpts, Statement, ASKED};
use crate::{look, mentions, title, AppState};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

/// So many ways are followed at once, so many statements each may go on to, and so often.
const KEPT: usize = 5;
const NEXT: usize = 4;
const STEPS: usize = 3;
/// It starts from the statements with the rarest words of the question.
const RAREST: usize = 6;
/// So many statements are told, those of the best ways first.
const TOLD: usize = 12;
/// What a further statement costs a way, and what a name adds that leads to it for sure, both
/// against the whole question.
const PRICE: f64 = 0.02;
const LINK: f64 = 0.1;
/// A statement that begins with the name is about it. One with another form of it alone,
/// "Christian" for "Christianity", or with a longer name that has it, "Ada Quarn Bridge", may
/// be about something else: it is followed where nothing has the name itself, and less surely.
const ABOUT: f64 = 0.1;
/// A name worth less than this against the best one of its statement is not followed.
const WEAK: f64 = 0.5;

const NOTE: &str = "statements that lead from one to the next by the names in them, those of the best way first; `after` is the number \
    of the one that led there, from 0. They are found by their words: nobody said that they belong together. Where two say different things of the same, \
    the one written later comes first";

/// What leads from one statement to others.
struct Name {
    /// Its words as the index has them, and as they are written.
    row: Vec<String>,
    written: Vec<String>,
    /// What an entry with this key would have.
    key: String,
    /// It is the title of the entry that names it, not the statement.
    titled: bool,
}

/// Statements one after the other.
#[derive(Clone)]
struct Way {
    row: Vec<Arc<Statement>>,
    /// Which words of the question they hold.
    have: Vec<bool>,
    /// How surely each leads to the next, on the average.
    link: f64,
    worth: f64,
}

/// The statements for `question`, those of the best way first.
pub fn say(st: &AppState, question: &str, opts: &SearchOpts) -> Result<Value> {
    Ok(told(&ways(&mut st.index.reading(opts)?, question)?))
}

/// The ways of two statements and more, the best first.
fn ways(reading: &mut Reading, question: &str) -> Result<Vec<Way>> {
    let mut asked = vec![];
    for word in reading.asked(question) {
        let worth = reading.worth(&word)?;
        asked.push((word, worth));
    }
    asked.sort_by(|(a, first), (b, second)| second.total_cmp(first).then(a.cmp(b)));
    asked.truncate(ASKED);
    let all: f64 = asked.iter().map(|(_, worth)| worth).sum();
    let mut front = begin(reading, &asked)?;
    let mut out: Vec<Way> = vec![];
    for step in 0..=STEPS {
        for way in &mut front {
            let have: f64 = asked.iter().zip(&way.have).filter(|(_, have)| **have).map(|((_, worth), _)| worth).sum();
            way.worth = have / all - PRICE * (way.row.len() - 1) as f64 + LINK * way.link;
        }
        front.sort_by(better);
        front.truncate(KEPT);
        out.extend(front.iter().cloned());
        if step == STEPS {
            break;
        }
        let mut next = vec![];
        for way in front.drain(..).filter(|way| way.have.contains(&false)) {
            next.extend(onward(reading, &way, &asked, all)?);
        }
        front = next;
    }
    out.sort_by(better);
    Ok(out)
}

/// Rounded, so that what was added up in another order is equal; of equal ones the latest.
fn better(a: &Way, b: &Way) -> std::cmp::Ordering {
    let rounded = |way: &Way| (way.worth * 1e9).round();
    let late = |way: &Way| way.row.iter().rev().map(|statement| statement.order).collect::<Vec<_>>();
    rounded(b).total_cmp(&rounded(a)).then_with(|| late(b).cmp(&late(a)))
}

/// The statements to start from.
fn begin(reading: &mut Reading, asked: &[(String, f64)]) -> Result<Vec<Way>> {
    let (mut out, mut seen) = (vec![], HashSet::new());
    let mut words = 0;
    for (nth, (word, _)) in asked.iter().enumerate() {
        if words == RAREST || nth > 0 && reading.everywhere(word)? {
            break;
        }
        let found = reading.telling(std::slice::from_ref(word), "", asked)?;
        words += usize::from(!found.is_empty());
        for (statement, _) in found.into_iter().take(KEPT) {
            if seen.insert(statement.order) {
                let have = asked.iter().map(|(word, _)| statement.has(word)).collect();
                out.push(Way { row: vec![statement], have, link: 0.0, worth: 0.0 });
            }
        }
    }
    Ok(out)
}

/// The ways that go one statement further than `way`, through a name in its last one.
fn onward(reading: &mut Reading, way: &Way, asked: &[(String, f64)], all: f64) -> Result<Vec<Way>> {
    let (last, before) = way.row.split_last().expect("a way has a statement");
    let known = |word: &str| asked.iter().any(|(asked, _)| asked == word) || before.iter().any(|statement| statement.has(word));
    let mut names: Vec<(Name, f64)> = vec![];
    for name in named(reading, last, known) {
        let (mut worth, mut leads) = (0.0, false);
        for word in name.row.iter().filter(|word| tells(word)) {
            worth += reading.worth(word)?;
            leads |= !reading.everywhere(word)?;
        }
        if leads && !names.iter().any(|(other, _)| other.row == name.row) {
            names.push((name, worth));
        }
    }
    // "Notes 8" is a rare name and yet says less than those in the statement
    let most = |titled: bool| names.iter().filter(|(name, _)| name.titled == titled).map(|(_, worth)| *worth).fold(0.0, f64::max);
    let most = if most(false) > 0.0 { most(false) } else { most(true) };
    let open: Vec<(String, f64)> = asked.iter().zip(&way.have).filter(|(_, have)| !**have).map(|(word, _)| word.clone()).collect();
    let mut found: Vec<(f64, f64, Arc<Statement>)> = vec![];
    for (name, worth) in names.into_iter().filter(|(_, worth)| *worth >= WEAK * most) {
        // a title leads out of its entry: whoever reads the entry has the rest of it
        let again = |statement: &Statement| {
            way.row.iter().any(|before| before.order == statement.order) || name.titled && statement.entry.key == last.entry.key
        };
        let telling = reading.telling(&name.row, &name.key, &open)?.into_iter().filter(|(statement, _)| !again(statement));
        let telling: Vec<_> = telling.map(|(statement, holds)| (name.about(&statement), statement, holds)).collect();
        let whole = telling.iter().any(|(about, ..)| about.is_some());
        for (about, statement, holds) in telling.into_iter().filter(|(about, ..)| about.is_some() || !whole) {
            let link = (worth / most).min(1.0) + about.unwrap_or(-ABOUT);
            let value = link + holds / all;
            match found.iter_mut().find(|(_, _, other)| other.order == statement.order) {
                Some(other) if other.0 >= value => {}
                Some(other) => *other = (value, link, statement),
                None => found.push((value, link, statement)),
            }
        }
    }
    found.sort_by(|(a, _, first), (b, _, second)| b.total_cmp(a).then_with(|| second.order.cmp(&first.order)));
    let further = |(_, link, statement): (f64, f64, Arc<Statement>)| {
        let steps = way.row.len() as f64;
        let have = way.have.iter().zip(asked).map(|(have, (word, _))| *have || statement.has(word)).collect();
        Way { row: way.row.iter().cloned().chain([statement]).collect(), have, link: (way.link * (steps - 1.0) + link) / steps, worth: 0.0 }
    };
    Ok(found.into_iter().take(NEXT).map(further).collect())
}

impl Name {
    /// What it adds to a link that the statement begins with it. None when it has no such name
    /// as a whole.
    fn about(&self, statement: &Statement) -> Option<f64> {
        if statement.entry.key == self.key {
            return Some(ABOUT);
        }
        let whole = |text: &str| {
            let words = written(text);
            let from = usize::from(words.first().is_some_and(|word| word == "the"));
            let names = mentions::mentions(text, &look::words(text), |at| !tells(&words[at]));
            names.into_iter().find(|name| words[name.clone()] == self.written).map(|name| name.start - from.min(name.start))
        };
        let first = [&statement.text, &statement.entry.title].into_iter().filter_map(|text| whole(text)).min()?;
        Some(if first == 0 { ABOUT } else { 0.0 })
    }
}

fn written(text: &str) -> Vec<String> {
    look::words(text).into_iter().map(|(from, to)| text[from..to].to_lowercase()).collect()
}

/// The names in a statement, and the one in the title of its entry.
fn named(reading: &Reading, statement: &Statement, known: impl Fn(&str) -> bool) -> Vec<Name> {
    let spans = look::words(&statement.text);
    // where the index splits words in another way than the text is read here, none is sure
    if spans.len() != statement.words.len() {
        return vec![];
    }
    let passed = |at: usize| !tells(&statement.words[at]) || known(&statement.words[at]);
    let words = written(&statement.text);
    let within = mentions::mentions(&statement.text, &spans, passed).into_iter();
    let within = within.map(|name| Name {
        row: statement.words[name.clone()].to_vec(),
        written: words[name.clone()].to_vec(),
        key: statement.text[spans[name.start].0..spans[name.end - 1].1].to_lowercase(),
        titled: false,
    });
    let titled = title::subject(&statement.entry.title).map(|name| Name { row: reading.stems(name), written: written(name), key: String::new(), titled: true });
    within.chain(titled.filter(|name| name.row.iter().any(|word| tells(word) && !known(word)))).collect()
}

fn told(ways: &[Way]) -> Value {
    let mut rows: Vec<(Arc<Statement>, Option<usize>)> = vec![];
    for way in ways {
        let mut after = None;
        for statement in &way.row {
            let at = rows.iter().position(|(row, _)| row.order == statement.order);
            if at.is_none() && rows.len() == TOLD {
                break;
            }
            after = Some(at.unwrap_or_else(|| {
                rows.push((statement.clone(), after));
                rows.len() - 1
            }));
        }
    }
    let row = |(statement, after): &(Arc<Statement>, Option<usize>)| {
        let says = [statement.number.as_str(), statement.text.as_str()].join(" ");
        let entry = &statement.entry;
        let mut row = json!({"says": says.trim(), "key": entry.key, "sha": entry.sha, "updated_at": entry.updated_at});
        if let Some(after) = after {
            row["after"] = json!(after);
        }
        row
    };
    json!({"statements": rows.iter().map(row).collect::<Vec<_>>(), "note": NOTE})
}

#[cfg(test)]
#[path = "steps_tests.rs"]
mod tests;
