/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What speaks against one text taking the place of another, judged by their words alone.
//!
//! Nothing here decides that two texts are about one thing. It finds what a reader has to look
//! at: a statement the new text does not say again, two that are the same but for the thing or
//! the property they speak of, a second value beside the first. A statement with another value
//! is said again, and a value may be a word: "the channel is beta", "the channel is stable". So
//! is one the new text denies, "the relay is down" for "the relay is not down": that is the same
//! fact, and the writer asks for it to change.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[path = "doubt_pairs.rs"]
mod pairs;
#[path = "doubt_parts.rs"]
mod parts;
#[path = "doubt_words.rs"]
mod words;

use pairs::{aligned, judge, Run, Says};
use parts::{read, Statement};
pub use words::Known;
use words::Word;

/// Of the words of a statement, names and values aside, the new text has to hold this share for
/// the statement to count as said again there.
const SAID_AGAIN: f64 = 0.5;
/// So many statements of the old text are looked for in the new one, each held word by word
/// against this many that share most words with it. A longer text is always asked about.
const COMPARED: usize = 2000;
const CLOSE: usize = 8;
/// Of a thousand words two statements about one thing share so many.
const ALIKE: usize = 600;
/// In a text of so few statements every word may be what tells two things apart.
const SHORT: usize = 2;
/// So many words name a thing in a title.
const NAMING: usize = 3;
const SAME_THING: &str = ": is it the same thing?";

#[derive(Debug, PartialEq, Clone, serde::Serialize)]
pub struct Change {
    pub was: String,
    pub now: String,
}

/// What a reader has to look at before the new text takes the place of the old one.
#[derive(Debug, Default)]
pub struct Found {
    pub why: Vec<String>,
    /// Statements of the old text that nobody would find any more.
    pub unsaid: Vec<String>,
    /// Values that differ in statements that are otherwise the same.
    pub changed: Vec<Change>,
}

impl Found {
    fn doubt(&mut self, reason: String) {
        if !self.why.contains(&reason) {
            self.why.push(reason);
        }
    }
}

/// Some words of a statement, and which of them count.
type Kind<'a> = (&'a [Word], fn(&Word) -> bool);

/// A text with all its words at hand: the statements each stands in.
struct Text<'a> {
    says: Vec<Statement<'a>>,
    words: HashMap<String, Vec<usize>>,
    stems: HashMap<String, Vec<usize>>,
}

impl<'a> Text<'a> {
    fn new(text: &'a str, known: &Known) -> Text<'a> {
        let says = read(text, known);
        let (mut words, mut stems) = (HashMap::<String, Vec<usize>>::new(), HashMap::<String, Vec<usize>>::new());
        for (at, word) in says.iter().enumerate().flat_map(|(at, said)| said.words.iter().map(move |word| (at, word))) {
            words.entry(word.text.clone()).or_default().push(at);
            word.stems.iter().for_each(|stem| stems.entry(stem.clone()).or_default().push(at));
        }
        Text { words, stems, says }
    }

    fn holds(&self, word: &Word) -> bool {
        self.words.contains_key(&word.text) || !word.value && !word.stems.is_empty() && word.stems.iter().all(|stem| self.stems.contains_key(stem))
    }

    /// The places of the statements that share most words with `said`, in their order when they
    /// share as many.
    fn close_to(&self, said: &Statement) -> Vec<usize> {
        let mut shared = HashMap::<usize, usize>::new();
        for word in &said.words {
            let places = if word.value { self.words.get(&word.text) } else { word.stems.first().map_or(self.words.get(&word.text), |stem| self.stems.get(stem)) };
            places.into_iter().flatten().for_each(|at| *shared.entry(*at).or_default() += if word.tells() { 10 } else { 1 });
        }
        let mut close: Vec<(Reverse<usize>, usize)> = shared.into_iter().map(|(at, shared)| (Reverse(shared), at)).collect();
        close.sort_unstable();
        close.into_iter().map(|(_, at)| at).filter(|at| !self.says[*at].label).take(CLOSE).collect()
    }

    /// The statement that is most like `said`.
    fn nearest(&self, said: &Statement) -> Option<Near> {
        let near = |at: usize| {
            let (shared, runs) = aligned(&said.words, &self.says[at].words)?;
            Some(Near { at, share: 1000 * shared / said.words.len().max(self.says[at].words.len()), runs })
        };
        // of equally close ones the first
        self.close_to(said).into_iter().rev().filter_map(near).max_by_key(|near| near.share)
    }

    /// Whether a word that tells one thing from another stands in the run and nowhere here.
    fn lacks(&self, run: &[Word]) -> bool {
        let named = run.iter().any(Word::apart);
        run.iter().filter(|word| if named { word.apart() } else { word.tells() }).any(|word| !self.holds(word))
    }

    /// The title, when it states nothing.
    fn label(&self) -> Option<&Statement<'a>> {
        self.says.iter().find(|said| said.label)
    }

    fn stated(&self) -> impl Iterator<Item = &Statement<'a>> {
        self.says.iter().filter(|said| !said.label)
    }

    /// The names its title gives to what it speaks of.
    fn names(&self) -> Vec<&Word> {
        let Some(title) = self.says.first() else { return vec![] };
        let end = if title.label { None } else { title.words.iter().position(|word| word.link) };
        title.words[..end.unwrap_or(title.words.len())].iter().filter(|word| word.name).collect()
    }

    /// Whether what a statement says of its thing are names and values, and none of them stands
    /// here.
    fn lost(&self, said: &Statement) -> bool {
        let mut told = said.words.iter().skip_while(|word| !word.link).filter(|word| word.value || word.name).peekable();
        told.peek().is_some() && !told.any(|word| self.holds(word))
    }

    /// Whether it says a statement again, perhaps with another value. What the statement speaks
    /// of has to be named here, but two facts of one thing share its name, so that does not count
    /// for more.
    fn says_again(&self, said: &Statement, known: &Known) -> bool {
        let copula = said.words.iter().position(|word| word.copula);
        let end = copula.or_else(|| said.words.iter().position(|word| word.led)).unwrap_or(said.words.len());
        let (subject, rest) = said.words.split_at(end);
        let mut names = subject.iter().filter(|word| word.name).peekable();
        if names.peek().is_some() && !names.any(|word| self.holds(word)) {
            return false;
        }
        // the very same value, in whatever words
        let mut told = rest.iter().filter(|word| word.value || word.name).peekable();
        if told.peek().is_some_and(|word| word.text.len() >= 3) && told.all(|word| self.holds(word)) {
            return true;
        }
        let kinds: [Kind; 4] = [
            (rest, Word::ordinary),
            (subject, Word::ordinary),
            (&said.words, |word| word.name),
            (&said.words, |word| word.value),
        ];
        for (words, kind) in kinds {
            let stems: HashSet<&String> = words.iter().filter(|word| kind(word)).flat_map(|word| &word.stems).collect();
            let worth = |held: bool| stems.iter().filter(|stem| !held || self.stems.contains_key(**stem)).map(|stem| (known.worth)(stem)).sum::<f64>();
            if worth(false) > 0.0 {
                return worth(true) / worth(false) >= SAID_AGAIN;
            }
        }
        true
    }
}

/// "7420 and 7421", but not "fast and loud".
fn several(run: &[Word]) -> bool {
    let value = |word: &Word| word.value || word.name;
    run.windows(3).any(|words| value(&words[0]) && words[1].text == "and" && value(&words[2]))
}

/// Whether the run is part of a list that stands there without it: "and 443" of "80 and 443".
fn item(words: &[Word], run: &Range<usize>) -> bool {
    let and = |at: usize| words.get(at).is_some_and(|word| word.text == "and");
    let value = |at: usize| words.get(at).is_some_and(|word| word.value || word.name);
    and(run.start) || and(run.end - 1) || run.start > 0 && value(run.start - 1) && (and(run.end) || value(run.end))
}

/// A statement of the new text that is much like one of the old, and where the two differ.
struct Near {
    at: usize,
    share: usize,
    runs: Vec<Run>,
}

fn told(run: &[Word]) -> String {
    let from = run.iter().position(Word::tells).unwrap_or(0);
    let to = run.iter().rposition(Word::tells).map_or(run.len(), |at| at + 1);
    run[from..to].iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ")
}

fn change(a: &[Word], b: &[Word], run: &Run) -> Change {
    // "port" and "metrics port" rather than nothing and "metrics"
    let more = usize::from(run.was.is_empty());
    Change { was: told(&a[run.was.start..run.was.end + more]), now: told(&b[run.now.start..run.now.end + more]) }
}

/// Sets the two texts side by side.
pub fn look(old: &str, new: &str, known: &Known) -> Found {
    let (theirs, ours) = (Text::new(old, known), Text::new(new, known));
    let mut found = Found::default();
    let short = theirs.stated().count() <= SHORT;
    let pairs: Vec<(&Statement, Option<Near>)> = theirs.stated().take(COMPARED).map(|said| (said, ours.nearest(said))).collect();
    let mut taken = HashMap::<usize, usize>::new();
    for near in pairs.iter().filter_map(|(_, near)| near.as_ref()) {
        let share = taken.entry(near.at).or_default();
        *share = near.share.max(*share);
    }
    for (said, near) in &pairs {
        // "uses 3 workers" has no counterpart in "is on Juniper" when "is on Tamarack" has it
        let gone = |run: &Run| said.words[run.was.clone()].iter().any(|word| word.ordinary() && !ours.holds(word));
        match near.as_ref().filter(|near| near.share == taken[&near.at] || !near.runs.iter().any(gone)) {
            Some(near) => side_by_side(&mut found, (&theirs, said), (&ours, &ours.says[near.at]), near, short, known),
            None if !ours.says_again(said, known) || ours.lost(said) => found.unsaid.push(said.text.to_string()),
            None => {}
        }
    }
    let rest = theirs.stated().skip(COMPARED).filter(|said| !ours.says_again(said, known));
    found.unsaid.extend(rest.map(|said| said.text.to_string()));
    titles(&mut found, &theirs, &ours);
    let stated = theirs.stated().count();
    if stated > COMPARED {
        found.doubt(format!("only the first {COMPARED} of its {stated} statements were compared"));
    }
    if !found.unsaid.is_empty() {
        found.why.insert(0, format!("{} of its {stated} statements are not said again", found.unsaid.len()));
    }
    found
}

/// What a statement and the closest one of the new text say differently.
fn side_by_side(found: &mut Found, (theirs, said): (&Text, &Statement), (ours, other): (&Text, &Statement), near: &Near, short: bool, known: &Known) {
    let (a, b, runs) = (&said.words, &other.words, &near.runs);
    let says = judge(a, b, runs, &|word| theirs.holds(word), &|word| ours.holds(word));
    let again = ours.says_again(said, known);
    // two sentences of a longer text may share half their words and still have nothing in common
    let one_thing = near.share >= ALIKE || runs.first().is_some_and(|run| a[..run.was.start].iter().any(Word::tells));
    // what the value is one of has to stand there too
    let property = |run: &Run| {
        let mut words = a[run.was.clone()].iter().filter(|word| word.ordinary()).peekable();
        words.peek().is_some() && words.all(|word| ours.holds(word))
    };
    let mut changes = vec![];
    for (run, says) in runs.iter().zip(&says) {
        let (was, now) = (&a[run.was.clone()], &b[run.now.clone()]);
        let denied = was.iter().chain(now).any(|word| word.denial);
        let apart = |run: &[Word]| run.iter().any(Word::apart);
        match says {
            Says::Value => {
                let differ = change(a, b, run);
                if several(was) && !several(now) {
                    found.doubt(format!("the old one says '{}' where the new one says only '{}': do all of them end?", differ.was, differ.now));
                }
                changes.push(differ);
            }
            Says::Property if one_thing && (!again || !property(run)) => {
                let differ = change(a, b, run);
                found.doubt(format!("the old one says '{}' where the new one says '{}': is it the same fact?", differ.was, differ.now));
            }
            Says::Thing if !denied && ours.lacks(was) && theirs.lacks(now) && (short || apart(was) && apart(now)) => {
                let differ = change(a, b, run);
                found.doubt(format!("the old one says '{}' where the new one says '{}'{SAME_THING}", differ.was, differ.now));
            }
            _ => {}
        }
    }
    let other_fact = says.contains(&Says::Property);
    let elsewhere = !one_thing || runs.iter().zip(&says).any(|(run, says)| *says == Says::Property && property(run));
    if other_fact && !(again && elsewhere) || changes.is_empty() && !runs.is_empty() && !again {
        found.unsaid.push(said.text.to_string());
    } else {
        // "the lead is Mara" and "Jonas is the lead now"
        let another = runs.iter().any(|run| run.was.is_empty() && b[run.now.clone()].iter().any(|word| word.apart() && !theirs.holds(word)));
        for run in runs.iter().filter(|run| run.now.is_empty()) {
            let was = &a[run.was.clone()];
            let gone = |is: fn(&Word) -> bool| was.iter().any(|word| is(word) && !ours.holds(word));
            // "port 8081" may have another value further on, "daily" alone has none
            let further = was.iter().any(|word| word.ordinary() && ours.holds(word));
            if gone(|word| word.value || word.name) && item(a, &run.was) || short && !further && gone(|word| word.value) {
                found.doubt(format!("the new one leaves out '{}', which the old one says: does it still hold?", told(was)));
            } else if short && !another && gone(Word::apart) {
                found.doubt(format!("the new one does not say '{}'{SAME_THING}", told(was)));
            }
        }
    }
    if changes.is_empty() || other_fact {
        return;
    }
    let in_value = |at: usize| runs.iter().zip(&says).any(|(run, says)| *says == Says::Value && run.now.contains(&at));
    let denied = a.iter().any(|word| word.denial);
    let more = b.iter().enumerate().find(|(at, word)| (word.besides || word.denial && !denied) && !in_value(*at) && !a.iter().any(|w| w.text == word.text));
    if let Some((_, word)) = more {
        found.doubt(format!("the new one says '{}', so both may hold: \"{}\" and \"{}\"", word.text, said.text, other.text));
    }
    for change in changes {
        if !found.changed.contains(&change) {
            found.changed.push(change);
        }
    }
}

/// What the titles say: another name, or "additional".
fn titles(found: &mut Found, theirs: &Text, ours: &Text) {
    let same = |was: &str, now: &str| format!("the old one speaks of '{was}' and the new one of '{now}'{SAME_THING}");
    // a title may give the value too, "Backups to Tamarack"
    let part = |whole: &str, part: &str| part.split(' ').all(|word| whole.split(' ').any(|w| w == word));
    let changed = |was: &str, now: &str| found.changed.iter().any(|change| part(&change.was, was) && part(&change.now, now));
    let only = |words: Vec<&Word>, other: &Text| -> Vec<String> {
        words.into_iter().filter(|word| word.tells() && !word.besides && !other.holds(word)).map(|word| word.text.clone()).collect()
    };
    let (mut lost, mut fresh) = (only(theirs.names(), ours), only(ours.names(), theirs));
    if lost.is_empty() || fresh.is_empty() {
        // any word may be a name, but a long title is told in other words
        let label = |text: &Text, other: &Text| only(text.label().map(|title| title.words.iter().collect()).unwrap_or_default(), other);
        (lost, fresh) = (label(theirs, ours), label(ours, theirs));
        if lost.len().max(fresh.len()) > NAMING {
            lost.clear();
        }
    }
    let other = (!lost.is_empty() && !fresh.is_empty()).then(|| (lost.join(" "), fresh.join(" ")));
    let asked = found.why.iter().any(|why| why.ends_with(SAME_THING));
    if let Some((was, now)) = other.filter(|(was, now)| !asked && !changed(was, now)) {
        found.doubt(same(&was, &now));
    }
    // "Weekly backups" has become "Backups", and "Production relay" has become "Relay"
    let left_out = |word: &&Word| (word.value || word.apart()) && !ours.holds(word);
    let gone: Vec<&str> = theirs.label().into_iter().flat_map(|title| title.words.iter().filter(left_out)).map(|word| word.text.as_str()).collect();
    if !gone.is_empty() && fresh.is_empty() {
        found.doubt(format!("the title of the old one says '{}', which the new one leaves out", gone.join(" ")));
    }
    let beside = |text: &Text| text.label().and_then(|title| title.words.iter().find(|word| word.besides)).map(|word| word.text.clone());
    if let (None, Some(word)) = (beside(theirs), beside(ours)) {
        found.doubt(format!("the title of the new one says '{word}', so both may hold"));
    }
}

#[cfg(test)]
#[path = "doubt_tests.rs"]
mod tests;
