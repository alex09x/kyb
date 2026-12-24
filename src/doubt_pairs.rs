/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Two statements held against each other: where their words differ, and whether what differs
//! is a value, a property or the thing they speak of.

use super::words::{role, same, Word};
use crate::statement::is_value;
use std::ops::Range;

/// Statements of more words than this are not compared word by word, but for those between the
/// words that both begin and end with.
const COMPARED_WORDS: usize = 60;
/// So many runs of words may differ in two statements that are otherwise the same, each a value
/// or a name and not half a sentence.
const RUNS: usize = 3;
const DIFFERING_WORDS: usize = 8;
/// So many words may say what a value is one of: "by the support team Ann".
const KIND: usize = 2;
/// "The metrics port", "the public API port": so many words tell one property from another.
const QUALIFIED: usize = 2;

/// Where two statements differ: the words of the old one and those that stand there in the new.
#[derive(Debug)]
pub struct Run {
    pub was: Range<usize>,
    pub now: Range<usize>,
}

/// How many words two long statements begin with alike, and how many they end with.
fn ends(a: &[Word], b: &[Word]) -> (usize, usize) {
    let most = a.len().min(b.len());
    let from = (0..most).take_while(|at| same(&a[*at], &b[*at])).count();
    let to = (1..=most - from).take_while(|at| same(&a[a.len() - at], &b[b.len() - at])).count();
    (from, to)
}

/// How many words two statements share in order, and where they differ. None when they share
/// less than about half of the shorter one.
pub fn aligned(a: &[Word], b: &[Word]) -> Option<(usize, Vec<Run>)> {
    let (from, to) = if a.len().max(b.len()) > COMPARED_WORDS { ends(a, b) } else { (0, 0) };
    let (n, m) = (a.len() - to, b.len() - to);
    if a.is_empty() || b.is_empty() || n.max(m) - from > COMPARED_WORDS {
        return None;
    }
    // longest common run of words in order
    let mut table = vec![vec![0u16; m - from + 1]; n - from + 1];
    for i in (0..n - from).rev() {
        for j in (0..m - from).rev() {
            table[i][j] = if same(&a[from + i], &b[from + j]) { table[i + 1][j + 1] + 1 } else { table[i + 1][j].max(table[i][j + 1]) };
        }
    }
    let shared = from + to + table[0][0] as usize;
    if shared == 0 || shared * 2 + 1 < a.len().min(b.len()) {
        return None;
    }
    let left = |i: usize, j: usize| table[i - from][j - from];
    let (mut i, mut j, mut open, mut runs) = (from, from, false, Vec::<Run>::new());
    let mut tells = a[..from].iter().chain(&a[n..]).any(Word::tells);
    while i < n || j < m {
        if i < n && j < m && same(&a[i], &b[j]) {
            tells |= a[i].tells();
            (i, j, open) = (i + 1, j + 1, false);
            continue;
        }
        if !std::mem::replace(&mut open, true) {
            runs.push(Run { was: i..i, now: j..j });
        }
        let run = runs.last_mut().expect("just opened");
        if j == m || i < n && left(i + 1, j) >= left(i, j + 1) {
            i += 1;
            run.was.end = i;
        } else {
            j += 1;
            run.now.end = j;
        }
    }
    let runs = whole_names(a, b, runs);
    let short = runs.iter().all(|run| run.was.len().max(run.now.len()) <= DIFFERING_WORDS);
    // "is at Tamarack" and "the schedule is every day at noon" share nothing
    (runs.len() <= if tells { RUNS } else { 1 } && short).then_some((shared, runs))
}

/// A name differs as a whole: "United States of America" and "United Kingdom" do not share half
/// of a value, nor do "Oslo University" and "University of Rome".
fn whole_names(a: &[Word], b: &[Word], runs: Vec<Run>) -> Vec<Run> {
    let part = |word: &Word| word.name || word.text == "of";
    let named = |run: &Run| {
        let mut words = a[run.was.clone()].iter().chain(&b[run.now.clone()]);
        words.clone().any(|word| word.name) && words.all(part)
    };
    let names = |run: &Run| {
        let (was, now) = (&a[run.was.clone()], &b[run.now.clone()]);
        !was.is_empty() && !now.is_empty() && was[0].name && now[0].name
    };
    let mut out: Vec<Run> = vec![];
    for mut run in runs {
        while names(&run) && run.was.start > 0 && run.now.start > 0 && !a[run.was.start].led && a[run.was.start - 1].name {
            (run.was.start, run.now.start) = (run.was.start - 1, run.now.start - 1);
        }
        while names(&run) && a.get(run.was.end).is_some_and(|word| word.name) && run.now.end < b.len() {
            (run.was.end, run.now.end) = (run.was.end + 1, run.now.end + 1);
        }
        match out.last_mut() {
            Some(last) if last.was.end >= run.was.start || named(last) && named(&run) && a[last.was.end..run.was.start].iter().all(part) => {
                (last.was.end, last.now.end) = (run.was.end, run.now.end);
            }
            _ => out.push(run),
        }
    }
    out
}

/// What a run of words says about replacing the old statement with the new one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Says {
    Value,
    /// "Citizen of Portugal" and "married to Ann" are no two values of one property.
    Property,
    Thing,
    /// Words on one side only.
    More,
}

/// The words of a run that say what its value is one of, down to the last link in it.
fn property(run: &[Word]) -> Vec<&str> {
    let end = run.iter().rposition(|word| word.link).map(|at| at + 1).filter(|end| *end < run.len());
    let kept = run[..end.unwrap_or(0)].iter().filter(|word| !word.value && !word.name && !word.copula);
    kept.map(|word| if word.link { role(&word.text) } else { word.text.as_str() }).collect()
}

/// The words of a run that gives no value: "an active status".
fn bare(run: &[Word]) -> Vec<&str> {
    let none = !run.iter().any(|word| word.value || word.name);
    run.iter().filter(|word| none && word.ordinary()).map(|word| word.text.as_str()).collect()
}

fn run_has_value(run: &[Word]) -> bool {
    run.iter().any(|word| word.value || word.name)
}

/// Whether a value stands at `at`: right after a link, or after one and what it is one of: "by
/// the user Ann".
fn led(words: &[Word], at: usize) -> bool {
    (at.saturating_sub(KIND)..=at).rev().take_while(|k| *k == at || words[*k].ordinary()).any(|k| words[k].led)
}

/// `before` and `after` tell whether the old text and the new one hold a word anywhere.
pub fn judge(a: &[Word], b: &[Word], runs: &[Run], before: &dyn Fn(&Word) -> bool, after: &dyn Fn(&Word) -> bool) -> Vec<Says> {
    let ordinary = |run: &[Word]| run.iter().filter(|word| word.tells()).all(Word::ordinary);
    let values = |run: &[Word]| run.iter().any(|word| word.value);
    let idle = |run: &[Word]| !run.iter().any(Word::tells);
    let one = |(at, run): (usize, &Run)| {
        let (was, now, next) = (&a[run.was.clone()], &b[run.now.clone()], a.get(run.was.end));
        if idle(was) || idle(now) {
            return Says::More;
        }
        let (mut theirs, mut ours) = (property(was), property(now));
        if theirs.is_empty() {
            theirs = bare(was);
        } else if ours.is_empty() {
            ours = bare(now);
        }
        // "created by" one, "performed by" another
        let leads = at + 1 < runs.len() && next.is_some_and(|word| word.link && !word.copula);
        // "the owner Ann" and "port 80", in a text that has said its port elsewhere
        let kind = |run: &[Word], has: &dyn Fn(&Word) -> bool| {
            let mut kind = run.iter().filter(|word| word.ordinary()).peekable();
            kind.peek().is_some() && kind.all(has)
        };
        let elsewhere = kind(was, &|word| !after(word)) && kind(now, before) && run_has_value(was) && run_has_value(now);
        // "the team prefers Slack", but not "the process Tamarack is"
        let verb = |word: &Word| word.ordinary() && (word.text.ends_with("ed") || word.text.ends_with('s') && !word.text.ends_with("ss"));
        let does = run.was.start.checked_sub(1).is_some_and(|at| verb(&a[at])) && !next.is_some_and(|word| word.link);
        let led = led(a, run.was.start) && led(b, run.now.start) || does && was[0].name && now[0].name;
        if !theirs.is_empty() && !ours.is_empty() && theirs != ours || leads && ordinary(was) && ordinary(now) || elsewhere {
            Says::Property
        } else if values(was) && values(now) || led && next.is_none_or(|word| word.goes_on) {
            Says::Value
        } else {
            Says::Thing
        }
    };
    let mut out: Vec<Says> = runs.iter().enumerate().map(one).collect();
    let first = out.iter().position(|says| *says != Says::More);
    let numbers = |run: &Run| a[run.was.clone()].iter().any(|word| is_value(&word.text));
    if let Some(at) = first.filter(|at| out[*at] == Says::Value && !led(a, runs[*at].was.start) && numbers(&runs[*at])) {
        // "relay 1 listens on 7001" and "relay 2 listens on 7002" are about two relays
        if out[at + 1..].contains(&Says::Value) {
            out[at] = Says::Thing;
        }
    }
    // "the port is 7420" and "the metrics port is 9100" are about two ports, "the relay is down"
    // and "the relay version is 1.2" about two things to know of a relay
    for at in 0..runs.len() {
        let (added, end) = (&b[runs[at].now.clone()], runs[at].now.end);
        let qualifies = runs[at].was.is_empty() && (1..=QUALIFIED).contains(&added.len()) && added.iter().all(Word::ordinary);
        let noun = b.get(end).is_some_and(Word::ordinary) && b.get(end + 1).is_some_and(|word| word.link || word.value);
        let property = noun || runs[at].now.start > 0 && b.get(end).is_some_and(|word| word.copula);
        if qualifies && property && !added.iter().any(|word| word.besides || before(word)) && out[at + 1..].contains(&Says::Value) {
            out[at] = Says::Property;
        }
    }
    out
}
