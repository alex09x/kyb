/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Statements anywhere in the base, found by a name that stands in them (steps.rs).
//!
//! An entry may hold hundreds of them, and one name may stand in hundreds of entries. The index
//! knows the place of every word, so the ones to read are chosen by what else of the question
//! stands near the name, and only their entries are loaded.
//!
//! They come from the entries that the search itself would show, and never from those the base
//! does not vouch for: a stranger's statement could lead anywhere.

use super::rank::side_by_side;
use super::{columns, Generation, Hit, SearchIndex, SearchOpts};
use crate::{look, statement};
use anyhow::Result;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use tantivy::collector::DocSetCollector;
use tantivy::query::BooleanQuery;
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocAddress, DocId, DocSet, Postings, SegmentReader, Term, TERMINATED};

/// Words of the question count as near a name when no more than this many words lie between:
/// about as many as one statement has.
const NEAR: u32 = 12;
/// So many statements are read for one name, those with the most of the question near it, and
/// no more than so many places looked at for them: one statement may have it many times.
const READ: usize = 24;
const PLACES: usize = 200;
/// Of a longer statement so many words around the name are read.
const LONGEST: usize = 60;
/// More words of a question than this are not looked for.
pub const ASKED: usize = 32;
/// A word that stands in more than this share of the statements, and in more than so many,
/// leads nowhere.
const EVERYWHERE: f64 = 0.2;
const SOME: f64 = 8.0;

/// One statement of an entry.
pub struct Statement {
    pub entry: Arc<Hit>,
    pub text: String,
    /// The number it has in its entry, where that numbers what it says: "12." of a list.
    pub number: String,
    /// Its words, and those of the title of its entry, as the index has them.
    pub words: Vec<String>,
    pub title: Vec<String>,
    /// Of two that fit alike the one written later is the better: the place of its entry in the
    /// order of writing, and its own in the entry.
    pub order: (u64, usize, usize),
}

impl Statement {
    pub fn has(&self, word: &str) -> bool {
        self.words.iter().chain(&self.title).any(|own| own == word)
    }
}

/// An entry that was loaded, and its texts as words and statements.
struct Page {
    entry: Arc<Hit>,
    seq: u64,
    title: Vec<String>,
    texts: [Text; 3],
}

struct Text {
    words: Vec<(usize, usize)>,
    said: Vec<Range<usize>>,
}

impl Text {
    fn of(text: &str) -> Text {
        let at = |part: &str| part.as_ptr() as usize - text.as_ptr() as usize;
        let said = statement::statements(text).into_iter().map(|part| at(part)..at(part) + part.len());
        Text { words: look::words(text), said: said.collect() }
    }
}

/// A place in an entry with a name in it, or in an entry called so.
struct Spot {
    doc: DocAddress,
    text: usize,
    word: u32,
    worth: f64,
}

/// What one question reads of the base.
pub struct Reading<'a> {
    index: &'a SearchIndex,
    generation: Arc<Generation>,
    /// By segment and document, whether the search would show it and the base vouches for it.
    shown: Vec<Vec<bool>>,
    /// About how many statements there are.
    all: f64,
    times: HashMap<String, f64>,
    pages: HashMap<DocAddress, Arc<Page>>,
}

impl SearchIndex {
    /// The statements that a search with these filters may tell. What no longer holds is left
    /// out even where the search shows it, marked: here nothing would mark it.
    pub fn reading(&self, opts: &SearchOpts) -> Result<Reading<'_>> {
        let generation = self.generation();
        let mut clauses = self.admitted(&generation, &SearchOpts { expired: false, superseded: false, ..opts.clone() });
        clauses.push(self.vouched());
        let segments = generation.searcher.segment_readers();
        let mut shown: Vec<Vec<bool>> = segments.iter().map(|segment| vec![false; segment.max_doc() as usize]).collect();
        for doc in generation.searcher.search(&BooleanQuery::new(clauses), &DocSetCollector)? {
            shown[doc.segment_ord as usize][doc.doc_id as usize] = true;
        }
        let mut all = 1.0;
        for (segment, shown) in segments.iter().zip(&shown) {
            let long = segment.get_fieldnorms_reader(self.fields.body)?;
            all += (0..shown.len()).filter(|doc| shown[*doc]).map(|doc| said(long.fieldnorm(doc as DocId))).sum::<f64>();
        }
        Ok(Reading { index: self, generation, shown, all, times: HashMap::new(), pages: HashMap::new() })
    }
}

impl Reading<'_> {
    /// The words of a question that say something, each once.
    pub fn asked(&self, question: &str) -> Vec<String> {
        self.index.terms(question).into_iter().collect()
    }

    /// How much a word says of a statement: next to nothing when most have it.
    pub fn worth(&mut self, word: &str) -> Result<f64> {
        Ok((1.0 + self.all / (1.0 + self.times(word)?)).ln())
    }

    /// Whether a word stands in so many statements that it leads nowhere.
    pub fn everywhere(&mut self, word: &str) -> Result<bool> {
        Ok(self.times(word)? > SOME.max(EVERYWHERE * self.all))
    }

    /// In about how many statements a word stands. One in a title stands in all of its entry.
    fn times(&mut self, word: &str) -> Result<f64> {
        if let Some(known) = self.times.get(word) {
            return Ok(*known);
        }
        let mut times = 0.0;
        let fields = &self.index.fields;
        for (segment, shown) in self.generation.searcher.segment_readers().iter().zip(&self.shown) {
            let long = segment.get_fieldnorms_reader(fields.body)?;
            for field in [fields.body, fields.title] {
                let term = Term::from_field_text(field, word);
                let having = segment.inverted_index(field)?.read_postings(&term, IndexRecordOption::WithFreqs)?;
                let Some(mut having) = having else { continue };
                while having.doc() != TERMINATED {
                    if shown[having.doc() as usize] {
                        times += if field == fields.title { said(long.fieldnorm(having.doc())) } else { having.term_freq() as f64 };
                    }
                    having.advance();
                }
            }
        }
        self.times.insert(word.to_string(), times);
        Ok(times)
    }

    /// The words of a text as the index has them, in their order.
    pub fn stems(&self, text: &str) -> Vec<String> {
        self.index.stems(text)
    }

    /// The statements that have the words of `name` side by side, or are of an entry with that
    /// title or with this `key`, those first that hold the most of `open`, the words asked for
    /// with what each is worth.
    pub fn telling(&mut self, name: &[String], key: &str, open: &[(String, f64)]) -> Result<Vec<(Arc<Statement>, f64)>> {
        let mut spots = self.spots(name, key, open)?;
        let docs: Vec<DocAddress> = spots.iter().map(|spot| spot.doc).collect();
        let mut spots: Vec<(Spot, u64)> = spots.drain(..).zip(columns::seqs(&self.generation.searcher, &docs)?).collect();
        spots.sort_by(|(a, first), (b, second)| b.worth.total_cmp(&a.worth).then(second.cmp(first)).then(b.word.cmp(&a.word)));
        let (mut out, mut seen) = (vec![], HashSet::new());
        for (spot, seq) in spots.into_iter().take(PLACES) {
            if out.len() == READ {
                break;
            }
            let Some(statement) = self.page(spot.doc, seq)?.statement(self.index, spot.text, spot.word as usize) else { continue };
            if seen.insert(statement.order) {
                let worth = open.iter().filter(|(word, _)| statement.has(word)).map(|(_, worth)| worth).sum();
                out.push((Arc::new(statement), worth));
            }
        }
        out.sort_by(|(a, first), (b, second): &(Arc<Statement>, f64)| second.total_cmp(first).then(b.order.cmp(&a.order)));
        Ok(out)
    }

    /// Every place with the name, and what of `open` stands near it.
    fn spots(&self, name: &[String], key: &str, open: &[(String, f64)]) -> Result<Vec<Spot>> {
        let fields = &self.index.fields;
        let mut out = vec![];
        for (ord, segment) in self.generation.searcher.segment_readers().iter().enumerate() {
            let titled = self.having(ord, segment, fields.title, name)?;
            let mut called: BTreeSet<DocId> = side_by_side(segment, fields.title, name, &titled)?.into_iter().map(|(nth, _)| titled[nth].0).collect();
            called.extend(self.having(ord, segment, fields.key, &[key.to_string()])?.into_iter().map(|(doc, _)| doc));
            let called: Vec<(DocId, usize)> = called.into_iter().enumerate().map(|(nth, doc)| (doc, nth)).collect();
            for (text, field) in [fields.body, fields.resolution, fields.detection].into_iter().enumerate() {
                let docs = self.having(ord, segment, field, name)?;
                for (docs, named) in [(&docs, true), (&called, false)] {
                    let mut near: Vec<Vec<(u32, usize)>> = vec![vec![]; docs.len()];
                    for (nth, (word, _)) in open.iter().enumerate() {
                        for (doc, at) in side_by_side(segment, field, std::slice::from_ref(word), docs)? {
                            near[doc].push((at, nth));
                        }
                    }
                    near.iter_mut().for_each(|near| near.sort_unstable());
                    // an entry is about what its title or key names, whatever words its
                    // statements use, and the first of them says what that is
                    let places = match named {
                        true => side_by_side(segment, field, name, docs)?,
                        false => {
                            let first = (0..docs.len()).filter(|_| text == 0).map(|doc| (doc, 0));
                            first.chain(near.iter().enumerate().flat_map(|(doc, near)| near.iter().map(move |(at, _)| (doc, *at)))).collect()
                        }
                    };
                    for (doc, at) in places {
                        let from = near[doc].partition_point(|(other, _)| *other + NEAR < at);
                        let there = near[doc][from..].iter().take_while(|(other, _)| *other <= at + name.len() as u32 + NEAR);
                        let there = there.fold(0u64, |there, (_, nth)| there | 1 << nth);
                        let worth = open.iter().enumerate().filter(|(nth, _)| there >> nth & 1 == 1).map(|(_, (_, worth))| worth).sum();
                        out.push(Spot { doc: DocAddress::new(ord as u32, docs[doc].0), text, word: at, worth });
                    }
                }
            }
        }
        Ok(out)
    }

    /// The documents to show that have the rarest word of the name, in their order, each with
    /// its number here.
    fn having(&self, ord: usize, segment: &SegmentReader, field: Field, name: &[String]) -> Result<Vec<(DocId, usize)>> {
        let index = segment.inverted_index(field)?;
        let mut rarest: Option<(u32, Term)> = None;
        for word in name {
            let term = Term::from_field_text(field, word);
            let docs = index.doc_freq(&term)?;
            if rarest.as_ref().is_none_or(|(least, _)| docs < *least) {
                rarest = Some((docs, term));
            }
        }
        let mut out = vec![];
        let Some((_, term)) = rarest else { return Ok(out) };
        let Some(mut having) = index.read_postings(&term, IndexRecordOption::Basic)? else { return Ok(out) };
        while having.doc() != TERMINATED {
            if self.shown[ord][having.doc() as usize] {
                out.push((having.doc(), out.len()));
            }
            having.advance();
        }
        Ok(out)
    }

    fn page(&mut self, doc: DocAddress, seq: u64) -> Result<Arc<Page>> {
        if let Some(page) = self.pages.get(&doc) {
            return Ok(page.clone());
        }
        let entry = self.index.to_hit(&self.generation.searcher, doc, 0.0)?;
        let texts = [&entry.body, &entry.resolution, &entry.detection].map(|text| Text::of(text));
        let page = Arc::new(Page { title: self.index.stems(&entry.title), entry: Arc::new(entry), seq, texts });
        self.pages.insert(doc, page.clone());
        Ok(page)
    }
}

/// About how many statements a text of so many words has.
fn said(words: u32) -> f64 {
    1.0 + words as f64 / NEAR as f64
}

impl Page {
    /// The statement that the word with this number stands in.
    fn statement(&self, index: &SearchIndex, text: usize, word: usize) -> Option<Statement> {
        let whole = [&self.entry.body, &self.entry.resolution, &self.entry.detection][text];
        let (from, _) = *self.texts[text].words.get(word)?;
        let all = &self.texts[text].said;
        let mut nth = all.partition_point(|said| said.end <= from);
        // the number before a statement is read as one of its own
        nth += usize::from(all.get(nth).is_some_and(|said| said.contains(&from) && whole[said.clone()].bytes().all(|b| b.is_ascii_digit())));
        let said = all.get(nth).filter(|said| from < said.end && (nth == 0 || all[nth - 1].start <= from))?;
        let from = from.max(said.start);
        let mut part = &whole[said.clone()];
        if look::length(part) > LONGEST {
            part = look::slice(part, look::length(&whole[said.start..from]).saturating_sub(LONGEST / 3), LONGEST);
        }
        let number = whole[..said.start].trim_end().rsplit(char::is_whitespace).next().unwrap_or_default();
        let counted = number.len() > 1 && number.ends_with('.') && number[..number.len() - 1].bytes().all(|b| b.is_ascii_digit());
        Some(Statement {
            entry: self.entry.clone(),
            text: part.to_string(),
            number: if counted { number.to_string() } else { String::new() },
            words: index.stems(part),
            title: self.title.clone(),
            order: (self.seq, text, nth),
        })
    }
}
