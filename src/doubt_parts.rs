/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A text taken apart into what it states, one thing at a time.
//!
//! "The relay runs on port 7420, is owned by Ann, and has a limit of 5" states three things of
//! the relay. Another text may say them in another order or leave one out, so each is held
//! against the other text by itself, with the relay in front of it.

use super::words::{changes, copula, goes_on, leads, of_the_text, words, Known, Word};
use crate::names;
use crate::statement::{gist, is_value, plain, statements};
use std::collections::HashSet;

/// A list names its things this close to their values: "an owner named Ann".
const NEAR: usize = 4;

pub struct Statement<'a> {
    pub text: &'a str,
    pub words: Vec<Word>,
    /// A title that states nothing and only says what the text is about.
    pub label: bool,
}

/// What a text states, each thing once. Its first line is its title; without another one it is
/// all the text says.
pub fn read<'a>(text: &'a str, known: &Known) -> Vec<Statement<'a>> {
    let said = statements(text);
    let titles = Some(statements(text.lines().next().unwrap_or_default()).len()).filter(|titles| *titles < said.len()).unwrap_or(0);
    let (mut seen, mut out) = (HashSet::new(), vec![]);
    for (at, said) in said.into_iter().enumerate().filter(|(_, said)| seen.insert(gist(said))) {
        let raw: Vec<&str> = said.split_whitespace().collect();
        let low: Vec<String> = raw.iter().map(|word| plain(word)).collect();
        // "setup of the relay", "additional port for the relay", but not "the relay moved to Tamarack"
        let link = low.iter().position(|word| leads(word));
        let label = low[..link.unwrap_or(low.len())].iter().any(|word| of_the_text(word)) || link.is_none();
        if at < titles && label && !changes(&low) && !low.iter().any(|word| copula(word)) {
            let words = words(&raw, true, known);
            let states = words.iter().any(|word| word.value && !word.name && is_value(&word.text));
            out.push(Statement { text: said, words, label: !states });
            continue;
        }
        out.extend(parts(said, &raw, &low).into_iter().map(|(text, raw)| Statement { text, words: words(&raw, false, known), label: false }));
    }
    out.retain(|said| !said.words.is_empty());
    out
}

/// A word that says what a thing does: "runs", "owned". Only what follows it tells.
fn verb(low: &[String], at: usize) -> bool {
    let word = low[at].as_str();
    let ending = word.ends_with('s') || word.ends_with("ed");
    let next = low.get(at + 1).is_some_and(|next| goes_on(next));
    copula(word) || ending && word.len() >= 4 && next && !leads(word) && names::ordinary(word)
}

fn key(raw: &str) -> bool {
    raw.len() > 1 && raw.ends_with(':')
}

fn joins(word: &str) -> bool {
    ["and", "but", "while", "though", "although", "whereas"].contains(&word)
}

fn stands_for(word: &str) -> bool {
    ["it", "which"].contains(&word)
}

/// The first word from `at` on that is not "also" or "now".
fn told(low: &[String], at: usize) -> usize {
    let passing = |word: &&String| ["also", "now", "still", "currently", "additionally", "then"].contains(&word.as_str());
    (at + low[at..].iter().take_while(passing).count()).min(low.len() - 1)
}

/// Whether the word at `at` begins to state another thing.
fn begins(raw: &[&str], low: &[String], at: usize) -> bool {
    if !raw[at - 1].ends_with(',') && !joins(&low[at - 1]) {
        return false;
    }
    let near = |words: usize| at + 1..raw.len().min(at + 1 + words);
    let does = |at: usize| copula(&low[at]) || verb(low, at);
    let of = |at: usize| ["of", "named", "called"].contains(&low[at].as_str()) || does(at) || key(raw[at]);
    let article = ["a", "an", "the", "its", "their"].contains(&low[at].as_str());
    // "port is 8081" may begin without one
    let bare = raw[at].starts_with(char::is_lowercase) && !goes_on(&low[at]) && near(2).any(does);
    key(raw[at]) || stands_for(&low[at]) || verb(low, told(low, at)) || bare || article && near(NEAR).any(of)
}

/// The parts of a statement, each with the words it is read by: its own, and before them the
/// thing the first part speaks of.
fn parts<'a>(said: &'a str, raw: &[&'a str], low: &[String]) -> Vec<(&'a str, Vec<&'a str>)> {
    let mut starts = vec![0];
    starts.extend((1..raw.len()).filter(|at| begins(raw, low, *at)));
    if starts.len() == 1 {
        return vec![(said, raw.to_vec())];
    }
    let place = |word: &str| word.as_ptr() as usize - said.as_ptr() as usize;
    let of_first = |is: &dyn Fn(usize) -> bool| (1..starts[1]).find(|at| is(*at));
    let subject = of_first(&|at| copula(&low[at])).or_else(|| of_first(&|at| verb(low, at))).unwrap_or(0);
    let mut out = vec![];
    for (nth, &from) in starts.iter().enumerate() {
        let mut to = starts.get(nth + 1).copied().unwrap_or(raw.len());
        while to > from + 1 && joins(&low[to - 1]) {
            to -= 1;
        }
        let text = said[place(raw[from])..place(raw[to - 1]) + raw[to - 1].len()].trim_end_matches(',');
        let (it, does) = (stands_for(&low[from]), verb(low, told(low, from)));
        // what "it" stands for may be named sentences ago
        let whole = nth == 0 || it || !does && (from..to).any(|at| copula(&low[at]) || verb(low, at) || key(raw[at]));
        let mut words = if whole { vec![] } else { raw[..subject].to_vec() };
        if !whole && !does {
            words.push("has");
        }
        words.extend(&raw[from + usize::from(it)..to]);
        out.push((text, words));
    }
    out
}
