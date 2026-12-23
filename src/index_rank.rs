/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The order of equally good hits, and which hits are no answer at all.

use super::asked::{Asked, Row, View, Words};
use super::{head_doc_id, hist_doc_id, Hit, SearchIndex};
use anyhow::Result;
use std::collections::{BTreeSet, HashMap};
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{BooleanQuery, Occur, Query, RangeQuery};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocAddress, DocId, DocSet, Postings, Searcher, SegmentReader, Term, TERMINATED};

/// The share of a question's rare words an entry has to hold to answer it by words alone.
const WORDS: f64 = 0.4;

/// How much of a question stands together in a hit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    /// Of what its rare words are worth, from 0 to 1: of the question whole, and after it of
    /// each part of the text that may be all it asks.
    pub shares: Vec<f64>,
    /// Where its text has the most of one of them. None when only what names the entry has any.
    pub at: Option<Place>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Which text of the hit: its body, resolution or detection.
    pub text: usize,
    /// Which word of it.
    pub word: usize,
    /// How much of the question stands there, counted as in [`Held::shares`].
    pub share: f64,
}

impl Place {
    /// Whether an entry could answer the question with no more words of it than these.
    pub fn sure(&self) -> bool {
        self.share >= WORDS
    }
}

impl SearchIndex {
    /// Whether any live entry is past its term.
    pub fn some_expired(&self) -> bool {
        let now = std::ops::Bound::Included(chrono::Utc::now().timestamp());
        let past = RangeQuery::new_i64_bounds("expires_at".to_string(), std::ops::Bound::Unbounded, now);
        let live = RangeQuery::new_u64("is_head".to_string(), 1..2);
        let both = BooleanQuery::new(vec![(Occur::Must, Box::new(past)), (Occur::Must, Box::new(live))]);
        self.generation().searcher.search(&both, &Count).is_ok_and(|n| n > 0)
    }

    /// The best `limit` documents; of equal ones the newest first. Left to itself the
    /// index orders equals by where they lie on disk, which changes from run to run.
    pub(super) fn ranked(&self, searcher: &Searcher, query: &dyn Query, limit: usize) -> Result<Vec<(f32, DocAddress)>> {
        let mut fetch = limit;
        let mut top = searcher.search(query, &TopDocs::with_limit(fetch))?;
        // a tie across the cut is settled only once all of its members are here
        while top.len() == fetch && fetch > 0 {
            fetch *= 2;
            top = searcher.search(query, &TopDocs::with_limit(fetch))?;
            if top.len() <= limit || top.last().map(|t| t.0) != Some(top[limit - 1].0) {
                break;
            }
        }
        let mut columns = HashMap::new();
        let mut rows = Vec::with_capacity(top.len());
        for (score, addr) in top {
            let column = match columns.entry(addr.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(searcher.segment_reader(addr.segment_ord).fast_fields().u64("seq")?)
                }
            };
            rows.push((score, column.first(addr.doc_id).unwrap_or(0), addr));
        }
        rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        rows.truncate(limit);
        Ok(rows.into_iter().map(|(score, _, addr)| (score, addr)).collect())
    }

    /// Which of `hits` can be an answer to the question: close enough by meaning, or holding
    /// enough of its rare words, or of those of a part that may be all it asks. `related` is the
    /// model's bar; None leaves meaning alone to decide nothing. `besides` is by hit what it holds
    /// of the words left out of `asked`.
    pub fn answers(&self, asked: &Asked, besides: &[f64], hits: &[Hit], related: Option<f32>) -> Result<Vec<bool>> {
        self.near_or_held(asked, &asked.views, besides, hits, related, !asked.apart)
    }

    /// [`Self::answers`] for text nobody asked to see: a question of common words alone,
    /// which gives nothing to judge by, brings nothing, and one sentence of it is not enough.
    pub fn on_topic(&self, asked: &Asked, hits: &[Hit], related: Option<f32>) -> Result<Vec<bool>> {
        self.near_or_held(asked, &asked.views[..1], &vec![0.0; hits.len()], hits, related, false)
    }

    fn near_or_held(&self, asked: &Asked, views: &[View], besides: &[f64], hits: &[Hit], related: Option<f32>, unasked: bool) -> Result<Vec<bool>> {
        let held = |found: Found, besides: f64| {
            if asked.views[0].all + besides <= 0.0 {
                return unasked;
            }
            let words = found.all();
            views.iter().any(|view| (view.worth(asked, words.iter().copied()) + besides) / (view.all + besides) >= WORDS)
        };
        let found = self.found(asked, &hits.iter().collect::<Vec<_>>())?;
        let each = hits.iter().zip(found).zip(besides);
        Ok(each.map(|((hit, found), besides)| near(hit, related) || held(found, *besides)).collect())
    }

    /// By key, how many of the question's rare words stand together in each hit: in
    /// what names it, and besides that no more than `within` words apart in its text. A long
    /// entry of many facts holds most words of any question somewhere, but the one that
    /// answers it holds them in one place.
    pub fn together<'a>(&self, asked: &Asked, hits: impl Iterator<Item = &'a Hit>, within: u32) -> Result<HashMap<String, Held>> {
        let hits: Vec<&Hit> = hits.collect();
        if asked.rows.is_empty() {
            return Ok(HashMap::new());
        }
        let held = |found: Found| {
            let mut held = Held::default();
            for view in &asked.views {
                let name = view.worth(asked, found.named.iter().copied());
                let (most, at) = most(asked, view, &found.texts, within);
                // rounded: entries with the same words are equal in whatever order they were added up
                held.shares.push(((name + most) / view.whole * 1e6).round().min(1e6) / 1e6);
                if at.is_some_and(|at| held.at.is_none_or(|best| at.share > best.share)) {
                    held.at = at;
                }
            }
            held
        };
        let found = self.found(asked, &hits)?;
        Ok(hits.iter().zip(found).map(|(hit, found)| (hit.key.clone(), held(found))).collect())
    }

    /// The asked words each of `hits` holds together, by the same measure as [`Self::together`],
    /// and where the most of them stand.
    pub fn holding(&self, asked: &Asked, hits: &[&Hit], within: u32) -> Result<Vec<(Words, Option<Place>)>> {
        let whole = &asked.views[0];
        let part = |word: usize| (asked.words[word].0.clone(), asked.words[word].1 / whole.whole);
        let held = |found: Found| {
            let mut words: Words = found.named.iter().map(|word| part(*word)).collect();
            let (_, place) = most(asked, whole, &found.texts, within);
            if let Some(Place { text, word, .. }) = place {
                let there = found.texts[text].iter().filter(|(at, _)| (word..word + within as usize).contains(&(*at as usize)));
                words.extend(there.map(|(_, word)| part(*word)));
            }
            (words, place)
        };
        Ok(self.found(asked, hits)?.into_iter().map(held).collect())
    }

    /// At which word of `text`, a part of an entry, the most of the question stands together.
    pub fn place_in(&self, asked: &Asked, text: &str, within: u32) -> Option<usize> {
        let words = self.stems(text);
        let at = |row: &Row| starts(&words, &row.words).flat_map(|at| row.holds.iter().map(move |word| (at, *word))).collect::<Vec<_>>();
        let mut found: Vec<(u32, usize)> = asked.rows.iter().flat_map(at).collect();
        found.sort_unstable();
        let mut best: Option<Place> = None;
        for view in &asked.views {
            let (_, at) = most(asked, view, std::slice::from_ref(&found), within);
            if at.is_some_and(|at| best.is_none_or(|best| at.share > best.share)) {
                best = at;
            }
        }
        best.map(|place| place.word)
    }

    /// The asked words each of `hits` holds. The long texts are not read for it: the index
    /// knows the places of every word, so a page of long entries costs no more than one of
    /// short ones.
    fn found(&self, asked: &Asked, hits: &[&Hit]) -> Result<Vec<Found>> {
        let mut out: Vec<Found> = hits.iter().map(|_| Found::default()).collect();
        if asked.rows.is_empty() {
            return Ok(out);
        }
        for segment in self.generation().searcher.segment_readers() {
            let ids = segment.inverted_index(self.fields.doc_id)?;
            let mut docs = vec![];
            for (i, hit) in hits.iter().enumerate() {
                let id = if hit.is_head { head_doc_id(&hit.key) } else { hist_doc_id(&hit.sha, &hit.key) };
                let Some(mut at) = ids.read_postings(&Term::from_field_text(self.fields.doc_id, &id), IndexRecordOption::Basic)? else { continue };
                while at.doc() != TERMINATED && segment.is_deleted(at.doc()) {
                    at.advance();
                }
                if at.doc() != TERMINATED {
                    docs.push((at.doc(), i));
                }
            }
            docs.sort_unstable();
            self.places(segment, asked, &docs, &mut out)?;
        }
        for (hit, Found { named: name, texts }) in hits.iter().zip(&mut out) {
            let headline = self.stems(&named(hit));
            let there = asked.rows.iter().filter(|row| starts(&headline, &row.words).next().is_some());
            name.extend(there.flat_map(|row| &row.holds));
            for text in texts {
                text.retain(|(_, word)| !name.contains(word));
                text.sort_unstable();
            }
        }
        Ok(out)
    }

    /// How much of the question a text that is no hit holds, 0 to 1.
    pub fn held_in(&self, asked: &Asked, text: &str) -> f64 {
        let words = self.stems(text);
        let there = asked.rows.iter().filter(|row| starts(&words, &row.words).next().is_some());
        let holds: BTreeSet<usize> = there.flat_map(|row| row.holds.iter().copied()).collect();
        let share = |view: &View| view.worth(asked, holds.iter().copied()) / view.all;
        asked.views.iter().filter(|view| view.all > 0.0).map(share).fold(0.0, f64::max)
    }

    /// Writes down where the asked words stand in the long texts of `docs` (ascending), each
    /// under its number in `out`.
    fn places(&self, segment: &SegmentReader, asked: &Asked, docs: &[(DocId, usize)], out: &mut [Found]) -> Result<()> {
        for (text, field) in [self.fields.body, self.fields.resolution, self.fields.detection].into_iter().enumerate() {
            for row in &asked.rows {
                for (i, at) in side_by_side(segment, field, &row.words, docs)? {
                    out[i].texts[text].extend(row.holds.iter().map(|word| (at, *word)));
                }
            }
        }
        Ok(())
    }
}

/// Where the words of `row` stand side by side in a field of `docs` (ascending): the number
/// that comes with the document, and the place of the first word.
fn side_by_side(segment: &SegmentReader, field: Field, row: &[String], docs: &[(DocId, usize)]) -> Result<Vec<(usize, u32)>> {
    let index = segment.inverted_index(field)?;
    let mut lists = vec![];
    for word in row {
        match index.read_postings(&Term::from_field_text(field, word), IndexRecordOption::WithFreqsAndPositions)? {
            Some(having) => lists.push(having),
            None => return Ok(vec![]),
        }
    }
    let (mut out, mut places) = (vec![], vec![]);
    for (doc, i) in docs {
        let mut starts: Option<Vec<u32>> = None;
        for (nth, having) in lists.iter_mut().enumerate() {
            if having.doc() < *doc {
                having.seek(*doc);
            }
            places.clear();
            if having.doc() == *doc {
                having.positions(&mut places);
            }
            // both in ascending order
            let here = |at: &u32| places.binary_search(&(at + nth as u32)).is_ok();
            starts = Some(match starts {
                None => places.clone(),
                Some(starts) => starts.into_iter().filter(here).collect(),
            });
        }
        out.extend(starts.into_iter().flatten().map(|at| (*i, at)));
    }
    Ok(out)
}

/// The places in `words` where those of `row` stand side by side.
pub(super) fn starts<'a>(words: &'a [String], row: &'a [String]) -> impl Iterator<Item = u32> + 'a {
    let rows = words.windows(row.len().max(1)).enumerate();
    rows.filter(move |(_, here)| *here == row).map(|(at, _)| at as u32)
}

/// The asked words a hit holds, by their numbers.
#[derive(Default)]
struct Found {
    /// In what names it.
    named: BTreeSet<usize>,
    /// The others in its body, resolution and detection, each after its place.
    texts: [Vec<(u32, usize)>; 3],
}

impl Found {
    /// All of them, wherever they stand.
    fn all(&self) -> BTreeSet<usize> {
        self.named.iter().chain(self.texts.iter().flatten().map(|(_, word)| word)).copied().collect()
    }
}

/// Where in the texts of a hit the most of `view` stands together, and what it is worth.
fn most(asked: &Asked, view: &View, texts: &[Vec<(u32, usize)>], within: u32) -> (f64, Option<Place>) {
    let (mut most, mut at) = (0.0, None);
    for (text, found) in texts.iter().enumerate() {
        let (worth, word) = view.densest(asked, found, within);
        if worth > most {
            (most, at) = (worth, Some(Place { text, word, share: worth / view.whole }));
        }
    }
    (most, at)
}

/// What names an entry: its key, headline and short fields.
pub(super) fn named(hit: &Hit) -> String {
    [
        &hit.key, &hit.title, &hit.service, &hit.status, &hit.severity, &hit.priority, &hit.assignee,
        &hit.blocked_reason, &hit.tags.join(" "), &hit.hosts.join(" "), &hit.knowledge.join(" "), &hit.deadline.waits_on,
    ]
    .map(String::as_str)
    .join("\n")
}

fn near(hit: &Hit, related: Option<f32>) -> bool {
    hit.cosine.is_some_and(|cosine| related.is_none_or(|bar| cosine >= bar))
}

#[cfg(test)]
#[path = "index_rank_tests.rs"]
pub(super) mod tests;
