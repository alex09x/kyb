/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Which entries an entry leads to: the ones its author linked, the ones it names, and those
//! that link to it or name it.
//!
//! Every one of them has to pass the filters of the search it is read for, so nothing comes
//! in by a neighbour that the search itself would not show. A link or a name in the words of a
//! stranger leads nowhere: whoever wrote them could pull any entry into an answer, or push
//! their own beside one the base vouches for.

use super::rank::{starts, Place};
use super::{Generation, Hit, SearchIndex, SearchOpts};
use crate::{links, look, model, title, trust};
use anyhow::Result;
use std::collections::{BTreeSet, HashMap, HashSet};
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{BooleanQuery, EmptyQuery, Occur, PhraseQuery, Query, TermQuery, TermSetQuery};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{Order, Searcher, Term};

/// A name that stands in more entries than this, and in more than this share of the base,
/// says nothing about the ones it stands in.
const MENTIONS: usize = 5;
const MENTIONED: f64 = 0.003;
/// So many words of an entry are read for names, around those that hold the question, so many
/// of its links and words that may be keys are looked up, and so many entries are looked at.
const READ: usize = 300;
/// So many of these are followed each way, the newest first.
const EACH: usize = 24;

/// The key of the one is written out in the text of the other.
pub const VIA_KEY: &str = "key";

/// How two entries belong together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// What the title of the one is about stands in the text of the other. Nobody said that
    /// they belong together.
    Name,
    /// Whoever wrote the one named the other in this field or by a link, see links.rs, or
    /// by its key.
    Stated(&'static str),
}

/// An entry another one leads to.
pub struct Lead {
    pub hit: Hit,
    pub by: By,
    /// The words that connect the two stand in this entry, not in the one that leads to it.
    pub back: bool,
    /// In how many entries the name stands; 1 for what an author stated.
    pub named: usize,
    /// The words that connect the two, as the index has them.
    pub row: Vec<String>,
}

/// What the entries are called, read from the index once after each write.
pub(super) struct Names {
    all: HashSet<String>,
    /// How many words the longest name that begins with this one has.
    longest: HashMap<String, usize>,
    /// How many entries there are that the base vouches for.
    entries: usize,
}

impl Names {
    fn read(index: &SearchIndex, searcher: &Searcher) -> Result<Names> {
        let entries = searcher.search(&BooleanQuery::new(vec![index.live(), index.vouched()]), &Count)?;
        let mut out = Names { all: HashSet::new(), longest: HashMap::new(), entries };
        for segment in searcher.segment_readers() {
            let terms = segment.inverted_index(index.fields.names)?;
            let mut terms = terms.terms().stream()?;
            while terms.advance() {
                let name = String::from_utf8_lossy(terms.key()).into_owned();
                let first = name.split(' ').next().unwrap_or_default().to_string();
                let longest = out.longest.entry(first).or_default();
                *longest = name.split(' ').count().max(*longest);
                out.all.insert(name);
            }
        }
        Ok(out)
    }

    /// The names that stand in a text of these words.
    fn within(&self, words: &[String]) -> BTreeSet<Vec<String>> {
        let mut out = BTreeSet::new();
        for (at, first) in words.iter().enumerate() {
            let mut name = String::new();
            for (more, word) in words[at..].iter().take(self.longest.get(first).copied().unwrap_or(0)).enumerate() {
                if more > 0 {
                    name.push(' ');
                }
                name.push_str(word);
                if self.all.contains(&name) {
                    out.insert(words[at..=at + more].to_vec());
                }
            }
        }
        out
    }
}

impl Generation {
    fn names(&self, index: &SearchIndex) -> Result<&Names> {
        if let Some(names) = self.names.get() {
            return Ok(names);
        }
        let names = Names::read(index, &self.searcher)?;
        Ok(self.names.get_or_init(|| names))
    }
}

impl SearchIndex {
    /// The words by which others can name an entry: what its title is about.
    pub(super) fn name_of(&self, title: &str) -> Option<Vec<String>> {
        title::subject(title).map(|name| self.stems(name)).filter(|row| !row.is_empty())
    }

    /// The entries `from` leads to that `opts` lets through. `asked` is the question and where
    /// `from` answers it, to follow names as well; without it only what authors stated counts.
    pub fn leads(&self, from: &Hit, asked: Option<(&str, Option<Place>)>, opts: &SearchOpts) -> Result<Vec<Lead>> {
        let generation = self.generation();
        let mut out = self.stated(&generation, from, opts)?;
        if let Some(asked) = asked {
            let known: HashSet<String> = out.iter().map(|lead| lead.hit.key.clone()).collect();
            out.extend(self.by_name(&generation, from, asked, opts)?.into_iter().filter(|lead| !known.contains(&lead.hit.key)));
        }
        out.retain(|lead| lead.hit.key != from.key);
        Ok(out)
    }

    /// Both ways along the links that authors wrote.
    fn stated(&self, generation: &Generation, from: &Hit, opts: &SearchOpts) -> Result<Vec<Lead>> {
        let mut out = vec![];
        let row = |key: &str| self.stems(&key.replace('-', " "));
        let named = |hit: &Hit| pointed(&hit.key, &hit.parent_task, &hit.knowledge, [&hit.title, &hit.body, &hit.resolution, &hit.detection]);
        if own(from) {
            let to: HashMap<String, &'static str> = named(from).into_iter().take(READ).collect();
            let keys = |written: bool| -> Box<dyn Query> {
                let keys = to.iter().filter(|(_, via)| (**via == VIA_KEY) == written);
                Box::new(TermSetQuery::new(keys.map(|(key, _)| Term::from_field_text(self.fields.key, key))))
            };
            // a stranger can pick a key that others write for something else: "on-call"
            let written = BooleanQuery::new(vec![(Occur::Must, keys(true)), self.vouched()]);
            let any = either(vec![keys(false), Box::new(written)]);
            for hit in self.newest(generation, vec![(Occur::Must, any)], opts, |_| true)? {
                let (row, via) = (row(&hit.key), to[&hit.key]);
                out.push(Lead { by: By::Stated(via), back: false, named: 1, row, hit });
            }
        }
        let row = row(&from.key);
        let exact = |field| -> Box<dyn Query> {
            Box::new(TermQuery::new(Term::from_field_text(field, &from.key), IndexRecordOption::Basic))
        };
        let fields = [exact(self.fields.knowledge), exact(self.fields.parent_task)];
        // the fields first: more entries may have the key in their text than are followed
        for any in [either(fields.into()), exact(self.fields.points)] {
            let new = |hit: &Hit| !out.iter().any(|lead: &Lead| lead.hit.key == hit.key);
            for hit in self.newest(generation, vec![(Occur::Must, any), self.vouched()], opts, new)? {
                let via = named(&hit).into_iter().find(|(key, _)| *key == from.key);
                if let Some((_, via)) = via.filter(|(_, via)| *via != VIA_KEY || own(from)) {
                    out.push(Lead { by: By::Stated(via), back: true, named: 1, row: row.clone(), hit });
                }
            }
        }
        Ok(out)
    }

    /// Both ways along the names that stand in the texts. A name the question has itself leads
    /// to nothing the search has not looked for.
    fn by_name(&self, generation: &Generation, from: &Hit, (question, place): (&str, Option<Place>), opts: &SearchOpts) -> Result<Vec<Lead>> {
        if !own(from) {
            return Ok(vec![]);
        }
        let names = generation.names(self)?;
        let most = MENTIONS.max((names.entries as f64 * MENTIONED) as usize);
        let said = self.stems(question);
        let telling = |row: &[String]| -> Result<Option<usize>> {
            if starts(&said, row).next().is_some() {
                return Ok(None);
            }
            let mentions = BooleanQuery::new(vec![self.live(), self.vouched(), (Occur::Must, self.saying(row))]);
            let mentions = generation.searcher.search(&mentions, &Count)?;
            Ok((mentions <= most).then_some(mentions.max(1)))
        };
        let mut out = vec![];
        let ours = self.name_of(&from.title);
        let mut found: HashMap<Vec<String>, usize> = HashMap::new();
        for row in names.within(&self.told(from, place)) {
            if let Some(named) = telling(&row)?.filter(|_| ours.as_ref() != Some(&row)) {
                found.insert(row, named);
            }
        }
        let terms = found.keys().map(|row| Term::from_field_text(self.fields.names, &row.join(" ")));
        for hit in self.newest(generation, vec![(Occur::Must, Box::new(TermSetQuery::new(terms)))], opts, |_| true)? {
            if let Some((named, row)) = self.name_of(&hit.title).and_then(|row| Some((*found.get(&row)?, row))) {
                out.push(Lead { hit, by: By::Name, back: false, named, row });
            }
        }
        let Some(row) = ours else { return Ok(out) };
        let Some(named) = telling(&row)? else { return Ok(out) };
        // the parts of one conversation have one title, and none of them names another
        let back = self.newest(generation, vec![(Occur::Must, self.saying(&row)), self.vouched()], opts, |hit| hit.title != from.title)?;
        out.extend(back.into_iter().map(|hit| Lead { hit, by: By::Name, back: true, named, row: row.clone() }));
        Ok(out)
    }

    /// The words of an entry that are read for the names of others: its title and its text, of a
    /// long one the part around `place`. Between two texts stands a word that is none.
    fn told(&self, hit: &Hit, place: Option<Place>) -> Vec<String> {
        let (text, word) = place.map_or((0, 0), |place| (place.text, place.word));
        let texts = [&hit.body, &hit.resolution, &hit.detection];
        let long = texts.iter().map(|text| look::length(text)).sum::<usize>() > READ;
        let read = |(i, whole): (usize, &&String)| match long {
            false => self.stems(whole),
            true if i == text.min(2) => self.stems(look::slice(whole, word.saturating_sub(READ / 3), READ)),
            true => vec![],
        };
        let texts = texts.iter().enumerate().map(read);
        [vec![self.stems(&hit.title)], texts.collect()].concat().join(&String::new())
    }

    /// The sentence of `hit` that has the words of `row`, or else its title.
    pub fn sentence(&self, hit: &Hit, row: &[String]) -> Option<String> {
        let has = |text: &&str| starts(&self.stems(text), row).next().is_some();
        let texts = [&hit.body, &hit.resolution, &hit.detection, &hit.title];
        let said = texts.iter().flat_map(|text| crate::statement::statements(text)).find(has)?;
        let at = starts(&self.stems(said), row).next().unwrap_or(0) as usize;
        Some(look::around(said, at))
    }

    /// The live entries with the words of `row` side by side in their title or text.
    fn saying(&self, row: &[String]) -> Box<dyn Query> {
        let said = |field: Field| -> Box<dyn Query> {
            let mut terms: Vec<Term> = row.iter().map(|word| Term::from_field_text(field, word)).collect();
            match terms.len() {
                0 => Box::new(EmptyQuery),
                1 => Box::new(TermQuery::new(terms.remove(0), IndexRecordOption::Basic)),
                _ => Box::new(PhraseQuery::new(terms)),
            }
        };
        either([self.fields.title, self.fields.body, self.fields.resolution, self.fields.detection].map(said).into())
    }

    /// Only what the base vouches for: a stranger's entries could crowd out the others.
    pub(super) fn vouched(&self) -> (Occur, Box<dyn Query>) {
        let stranger = Term::from_field_text(self.fields.origin, trust::UNTRUSTED);
        (Occur::MustNot, Box::new(TermQuery::new(stranger, IndexRecordOption::Basic)))
    }

    /// The newest live entries that match `any`, pass the filters of `opts` and are `meant`.
    fn newest(&self, generation: &Generation, any: Vec<(Occur, Box<dyn Query>)>, opts: &SearchOpts, meant: impl Fn(&Hit) -> bool) -> Result<Vec<Hit>> {
        let mut clauses = self.admitted(generation, opts);
        clauses.extend(any);
        let newest = TopDocs::with_limit(READ).order_by_fast_field::<u64>("seq", Order::Desc);
        let top = generation.searcher.search(&BooleanQuery::new(clauses), &newest)?;
        let hits = top.into_iter().map(|(_, at)| self.to_hit(&generation.searcher, at, 0.0));
        hits.filter(|hit| hit.as_ref().map_or(true, &meant)).take(EACH).collect()
    }
}

/// Whether the base vouches for what an entry says.
fn own(hit: &Hit) -> bool {
    hit.origin != trust::UNTRUSTED
}

/// The keys an entry names in its fields and its texts, the second of which is its body, and
/// how. A key of one word is a word like any other: only one that is written with its hyphens
/// is meant for sure.
pub(super) fn pointed(key: &str, parent_task: &str, knowledge: &[String], texts: [&String; 4]) -> Vec<(String, &'static str)> {
    let mut out = links::pointed(key, parent_task, knowledge, texts[1]);
    let mut known: HashSet<String> = out.iter().map(|(key, _)| key.clone()).chain([key.to_string()]).collect();
    let words = texts.into_iter().flat_map(|text| text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-'));
    let keys = words.map(|word| word.trim_matches('-')).filter(|word| word.contains('-') && model::is_valid_key(word));
    out.extend(keys.filter(|key| known.insert(key.to_string())).map(|key| (key.to_string(), VIA_KEY)));
    out
}

fn either(any: Vec<Box<dyn Query>>) -> Box<dyn Query> {
    Box::new(BooleanQuery::new(any.into_iter().map(|query| (Occur::Should, query)).collect()))
}

#[cfg(test)]
#[path = "index_leads_tests.rs"]
mod tests;
