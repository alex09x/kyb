/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Which of the names in a question (names.rs) the base knows, and which hits hold them.

use super::rank::named;
use super::{Hit, SearchIndex, ANALYZER};
use crate::codes;
use crate::names::{self, Name};
use anyhow::Result;
use std::collections::BTreeSet;
use tantivy::collector::Count;
use tantivy::query::{BooleanQuery, Occur, PhraseQuery, Query, TermQuery};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::tokenizer::{AsciiFoldingFilter, LowerCaser, SimpleTokenizer, TextAnalyzer};
use tantivy::{Searcher, Term};

/// So many commits may begin the same before a shortened hash names none of them.
const COMMITS: usize = 3;

/// What a question names, looked up in the base.
#[derive(Default)]
pub struct Named {
    /// The names no entry, of today or of the past, has.
    pub unknown: Vec<Name>,
    /// The codes some entry has.
    pub codes: Vec<Code>,
    /// The words that say nothing about how well a hit fits the rest of the question: those of
    /// the unknown names, a plain word with a slip in it, and the words of a script no entry
    /// is written in.
    pub apart: BTreeSet<String>,
}

/// A code of the question the way the base writes it.
pub struct Code {
    /// As the question writes it.
    pub text: String,
    /// Its words, as the index has them.
    pub words: BTreeSet<String>,
    /// The rows of words that mean it, each side by side in some entry.
    pub rows: Vec<Vec<String>>,
    /// How much sharing it says, on the scale of [`SearchIndex::rarity`].
    pub rarity: f64,
}

/// How much more a code counts in a search that has nothing but words to go by. With less, entries
/// that share the common words of a question stand above the one that has its code; with more,
/// ordinary questions with a number in them lose the entry that came first.
const ALONE: f64 = 3.0;

/// For so many codes of a question their entries are looked up. A piece of a log has hundreds.
const LOOKED_UP: usize = 4;

impl Named {
    /// The question for the search by words, a code that entries write in another way standing
    /// there in both. With `alone` nothing puts the hits in order after it, so there every code
    /// is said again, and louder.
    pub fn spelled(&self, question: &str, alone: bool) -> String {
        let mut out = question.to_string();
        for code in &self.codes {
            let boost = if alone { format!("^{ALONE:.1}") } else { String::new() };
            let rows = code.rows.iter().filter(|row| alone || !code.asked(row));
            let ways: String = rows.map(|row| format!(" \"{}\"{boost}", row.join(" "))).collect();
            if ways.is_empty() {
                continue;
            }
            // query_text.rs takes a colon out of it
            let read = [":", "-", " "].iter().map(|joint| code.text.replace(':', joint));
            let Some(text) = read.into_iter().find(|text| !stands(&out, text).is_empty()) else { continue };
            // in their place, so that `relay AND ax3343c` still asks for both
            for at in stands(&out, &text).into_iter().rev() {
                out.replace_range(at..at + text.len(), &format!("({text}{ways})"));
            }
        }
        out
    }

    /// The codes that tell the most: those the fewest entries have.
    pub(super) fn rarest(&self) -> Vec<&Code> {
        let mut codes: Vec<&Code> = self.codes.iter().collect();
        codes.sort_by(|a, b| b.rarity.total_cmp(&a.rarity));
        codes.truncate(LOOKED_UP);
        codes
    }
}

/// Where `code` stands in `question` on its own. Inside quotes the words are meant as they are.
fn stands(question: &str, code: &str) -> Vec<usize> {
    let joint = |c: char| matches!(c, '-' | '_' | '.' | ':' | '/' | '#');
    let quotes = |text: &str| text.matches('"').count() % 2 == 1;
    let own = |at: &usize| {
        let (before, after) = (&question[..*at], &question[at + code.len()..]);
        // a minus after a space leaves out what follows, it joins nothing
        let before = before.strip_suffix('-').filter(|b| b.is_empty() || b.ends_with([' ', '('])).unwrap_or(before);
        let longer = after.trim_start_matches(joint).starts_with(char::is_alphanumeric);
        !before.ends_with(|c: char| c.is_alphanumeric() || joint(c)) && !longer && (quotes(question) || !quotes(before))
    };
    question.match_indices(code).map(|(at, _)| at).filter(own).collect()
}

impl Code {
    /// Whether the words of the question find `row` as they are.
    fn asked(&self, row: &[String]) -> bool {
        row.iter().all(|word| self.words.contains(word))
    }
}

impl SearchIndex {
    /// Looks up what `question` names: the names the base has not, when `unknown`, and the
    /// codes it has, when `known`.
    pub fn named(&self, question: &str, unknown: bool, known: bool) -> Result<Named> {
        let mut out = Named::default();
        if !unknown && !known {
            return Ok(out);
        }
        let searcher = self.generation().searcher.clone();
        for name in names::names(question) {
            let (rows, having) = self.written(&searcher, &name, known)?;
            if having == 0 {
                let words = name.words.iter().flat_map(|w| self.terms(w));
                out.apart.extend(words.filter(|w| self.rarity(w) >= self.rarest()));
                if !name.misspelt() && !name.explained {
                    out.unknown.push(name);
                }
            } else if known && name.code() {
                let words = self.stems(&name.words.join(" ")).into_iter().collect();
                out.codes.push(Code { text: name.text, words, rows, rarity: self.rarity_of(having) });
            }
        }
        if !unknown {
            return Ok(Named { codes: out.codes, ..Named::default() });
        }
        let foreign: Vec<String> = self.terms(question).into_iter().filter(|w| names::other_script(w)).collect();
        if foreign.iter().all(|w| self.rarity(w) >= self.rarest()) {
            out.apart.extend(foreign);
        }
        Ok(out)
    }

    /// The rows of words by which entries write `name`, and how many entries have one. With `any`
    /// a code counts in each of its spellings: the entry on RFC 2616 names itself so, and those
    /// that mention it say RFC2616.
    fn written(&self, searcher: &Searcher, name: &Name, any: bool) -> Result<(Vec<Vec<String>>, usize)> {
        let mut ways = codes::same(&name.words);
        if any && name.code() {
            match codes::hash(&name.words) {
                Some(hash) => ways.extend(self.commits(searcher, hash)?.into_iter().map(|word| vec![word])),
                None => ways.extend(codes::others(&name.words)),
            }
        }
        let (mut rows, mut having) = (vec![], 0);
        for way in ways {
            let row = self.stems(&way.join(" "));
            let entries = if rows.contains(&row) { 0 } else { self.having(searcher, &row)? };
            if entries > 0 {
                having = entries;
                rows.push(row);
            }
        }
        // an entry that has a code in two spellings, or in two fields, is still one entry
        if any && name.code() && !rows.is_empty() {
            having = searcher.search(&self.having_any(&rows), &Count)?;
        }
        Ok((rows, having))
    }

    /// The documents that have one of `rows`, the spellings of a code.
    pub(super) fn having_any(&self, rows: &[Vec<String>]) -> BooleanQuery {
        let mut any: Vec<(Occur, Box<dyn Query>)> = vec![];
        for field in self.all_text() {
            for row in rows {
                let terms: Vec<Term> = row.iter().map(|word| Term::from_field_text(field, word)).collect();
                any.push((Occur::Should, match &terms[..] {
                    [word] => Box::new(TermQuery::new(word.clone(), IndexRecordOption::Basic)),
                    _ => Box::new(PhraseQuery::new(terms)),
                }));
            }
        }
        BooleanQuery::new(any)
    }

    /// The fields a name may stand in.
    fn all_text(&self) -> [Field; 7] {
        let f = &self.fields;
        [f.key_text, f.title, f.body, f.tags_text, f.meta_text, f.resolution, f.detection]
    }

    /// In how many entries the words of `row` stand side by side in one field, the field where
    /// they do it most.
    fn having(&self, searcher: &Searcher, row: &[String]) -> Result<usize> {
        let mut most = 0;
        for field in self.all_text() {
            let terms: Vec<Term> = row.iter().map(|word| Term::from_field_text(field, word)).collect();
            let entries = match &terms[..] {
                [] => 0,
                [word] => searcher.doc_freq(word)? as usize,
                _ => searcher.search(&PhraseQuery::new(terms), &Count)?,
            };
            most = most.max(entries);
        }
        Ok(most)
    }

    /// The hashes of the base that begin with `hash`, or else the longest beginning of it that
    /// the base has.
    fn commits(&self, searcher: &Searcher, hash: &str) -> Result<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        for segment in searcher.segment_readers() {
            for field in self.all_text() {
                let words = segment.inverted_index(field)?;
                let mut words = words.terms().range().ge(hash).into_stream()?;
                while words.advance() && words.key().starts_with(hash.as_bytes()) {
                    let word = String::from_utf8_lossy(words.key()).into_owned();
                    if codes::hex(&word) {
                        out.insert(word);
                    }
                    if out.len() > COMMITS {
                        return Ok(BTreeSet::new());
                    }
                }
            }
        }
        for beginning in codes::beginnings(hash) {
            if !out.is_empty() {
                break;
            }
            if self.having(searcher, &[beginning.to_string()])? > 0 {
                out.insert(beginning.to_string());
            }
        }
        Ok(out)
    }

    /// The words of `text` as the index has them, in their order.
    pub(super) fn stems(&self, text: &str) -> Vec<String> {
        let mut out = vec![];
        if let Some(mut analyzer) = self.index.tokenizers().get(ANALYZER) {
            analyzer.token_stream(text).process(&mut |token| out.push(token.text.clone()));
        }
        out
    }

    /// The names among `unknown` that `hit` does not hold in another spelling either.
    pub fn lacks(&self, hit: &Hit, unknown: &[Name]) -> Vec<String> {
        if unknown.is_empty() {
            return vec![];
        }
        let words = folded(&[&named(hit), &hit.body, &hit.resolution, &hit.detection].map(String::as_str).join("\n"));
        let distinct: BTreeSet<&str> = words.iter().map(String::as_str).collect();
        unknown.iter().filter(|name| !holds(&words, &distinct, name)).map(|name| name.text.clone()).collect()
    }
}

/// The words of a text in their order, in lower case, without accents.
fn folded(text: &str) -> Vec<String> {
    let mut words = vec![];
    let filters = TextAnalyzer::builder(SimpleTokenizer::default()).filter(LowerCaser).filter(AsciiFoldingFilter);
    filters.build().token_stream(text).process(&mut |token| words.push(token.text.clone()));
    words
}

/// Whether a text of these words holds the name: written another way, as one word or as
/// several side by side.
fn holds(words: &[String], distinct: &BTreeSet<&str>, name: &Name) -> bool {
    let parts = folded(&name.words.join(" "));
    let one = parts.concat();
    let spelt = |part: &str| distinct.iter().copied().filter(|w| names::same_name(part, w)).collect::<BTreeSet<&str>>();
    let halves = |p: &[String]| {
        p[0].len() + p[1].len() == one.len() && p.iter().all(|w| w.len() >= 3) && one.starts_with(&p[0]) && one.ends_with(&p[1])
    };
    if !spelt(&one).is_empty() || words.windows(2).any(halves) {
        return true;
    }
    let each: Vec<BTreeSet<&str>> = parts.iter().map(|part| spelt(part)).collect();
    each.len() > 1 && words.windows(each.len()).any(|run| run.iter().zip(&each).all(|(word, same)| same.contains(word.as_str())))
}

#[cfg(test)]
#[path = "index_names_tests.rs"]
mod tests;
