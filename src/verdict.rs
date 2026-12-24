/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What a page of hits is to the question: an answer, something near it, or nothing.
//!
//! A hit is near when it is close by words or by meaning, but the question names something
//! no entry has and this hit does not hold it under another spelling. It is never dropped
//! without a word: the name may be another one of a thing the entry is about, or a guess of
//! whoever asked. So when there is no answer, what the near entries say on the rest of the
//! question can be read in the reply.

use crate::index::{Asked, Hit, SearchIndex};
use crate::meaning::Meaning;
use crate::names::Name;
use crate::{look, trust, AppState};
use anyhow::Result;
use serde_json::{json, Value};

/// So many near entries are listed beside the answers.
const NEAR: usize = 5;

const UNREAD: &str = "no model of this server knows the language of the question: ask again in English, unless a hit answers it";
const LEFT_OUT: &str = "entries that only came closest were left out: the base may not hold this. Ask in other English words, or pass weak=true to see them";
const ONLY_NEAR: &str = "no entry has the names under unknown. The entries under near fit the rest of the question: they may answer it if such a name was only a guess or another name of the same thing, and are about something else if not";

#[derive(Debug, PartialEq)]
pub enum Kind {
    Answer,
    /// The names of the question it lacks.
    Near(Vec<String>),
    /// It shares too little with the question.
    Weak,
}

/// What the page says, for the fields of the reply beside the hits.
#[derive(Default)]
pub struct Page {
    answers: usize,
    weak: usize,
    /// So many of its hits are near.
    nears: usize,
    /// The first of those taken off the page, with the names each lacks and what it says
    /// closest to the question.
    near: Vec<Hit>,
    lacks: Vec<Vec<String>>,
    passages: Vec<String>,
    /// No model of this server reads the question, and no hit answers it by its words.
    unread: bool,
}

/// What each hit is to the question `asked`, which names `unknown`.
pub fn kinds(index: &SearchIndex, asked: &Asked, unknown: &[Name], hits: &[Hit], related: Option<f32>) -> Result<Vec<Kind>> {
    let lacks: Vec<Vec<String>> = hits.iter().map(|hit| index.lacks(hit, unknown)).collect();
    // a name the hit holds in another spelling speaks for it like any other rare word
    let holds: Vec<f64> = lacks.iter().map(|lacks| (unknown.len() - lacks.len()) as f64 * index.rarest()).collect();
    let kind = |(strong, lacks): (bool, Vec<String>)| match strong {
        false => Kind::Weak,
        true if lacks.is_empty() => Kind::Answer,
        true => Kind::Near(lacks),
    };
    Ok(index.answers(asked, &holds, hits, related)?.into_iter().zip(lacks).map(kind).collect())
}

impl Page {
    /// Counts what is on the page of `limit` hits; with `only_answers` leaves the rest out
    /// of `hits`, which then may reach below that page.
    pub fn sort_out(hits: &mut Vec<Hit>, kinds: &mut Vec<Kind>, limit: usize, only_answers: bool) -> Page {
        let mut page = Page::default();
        for kind in kinds.iter().take(limit) {
            match kind {
                Kind::Answer => {}
                Kind::Weak => page.weak += 1,
                Kind::Near(_) => page.nears += 1,
            }
        }
        // a listing has no kinds, and all of it stays
        if only_answers && !kinds.is_empty() {
            let mut answers = vec![];
            for (place, (hit, kind)) in hits.drain(..).zip(kinds.drain(..)).enumerate() {
                match kind {
                    Kind::Answer => answers.push(hit),
                    Kind::Near(lacks) if place < limit && page.near.len() < NEAR => {
                        page.near.push(hit);
                        page.lacks.push(lacks);
                    }
                    _ => {}
                }
            }
            kinds.extend(answers.iter().map(|_| Kind::Answer));
            *hits = answers;
        }
        hits.truncate(limit);
        kinds.truncate(limit);
        page.answers = kinds.iter().filter(|k| **k == Kind::Answer).count();
        page
    }

    /// Notes that no model of this server knows the language of the question. What such a model
    /// takes for close is chance, so only the words of a hit can make it an answer.
    pub fn unread(&mut self, index: &SearchIndex, asked: &Asked, unknown: &[Name], hits: &[Hit]) -> Result<()> {
        self.unread = !kinds(index, asked, unknown, hits, Some(f32::INFINITY))?.contains(&Kind::Answer);
        Ok(())
    }

    /// Reads what the near entries say on the rest of the question, when there is no answer to
    /// read instead. `meaning` is the question as a model read it, when one had a part in the search.
    pub async fn quote(&mut self, st: &AppState, asked: &Asked, meaning: Option<&Meaning<'_>>) {
        if self.answers > 0 || self.near.is_empty() {
            return;
        }
        match look::read(st, asked, meaning, &self.near.iter().collect::<Vec<_>>()).await {
            Ok(passages) => self.passages = passages,
            Err(e) => eprintln!("kyb: the near entries are listed without their text: {e:#}"),
        }
    }

    /// Adds `verdict`, and beside a page without an answer the names nobody knows and what
    /// was left out.
    pub fn tell(self, index: &SearchIndex, verdict: bool, only_answers: bool, unknown: &[Name], answer: &mut Value) {
        let unread = self.unread;
        if verdict {
            answer["verdict"] = json!(match (self.answers, self.nears) {
                (0, 0) => "none",
                (0, _) => "near",
                _ => "direct",
            });
            if self.answers == 0 && !unknown.is_empty() {
                answer["unknown"] = json!(unknown.iter().map(|n| &n.text).collect::<Vec<_>>());
            }
        }
        if only_answers {
            self.left_out(index, answer);
        }
        if unread {
            answer["hint"] = json!(UNREAD);
        }
    }

    /// What a page of answers alone does not hold.
    fn left_out(self, index: &SearchIndex, answer: &mut Value) {
        if self.weak > 0 {
            answer["weak_left_out"] = json!(self.weak);
            answer["hint"] = json!(LEFT_OUT);
        }
        if !self.near.is_empty() {
            let mut passages = self.passages.into_iter();
            let rows = self.near.iter().zip(self.lacks).map(|(hit, lacks)| row(index, hit, &lacks, passages.next()));
            answer["near"] = rows.collect();
            if self.answers == 0 {
                answer["hint"] = json!(ONLY_NEAR);
            }
        }
    }
}

fn row(index: &SearchIndex, hit: &Hit, lacks: &[String], passage: Option<String>) -> Value {
    let mut out = json!({"key": hit.key, "title": hit.title, "lacks": lacks});
    if let Some(passage) = passage {
        out["passage"] = json!(passage);
    }
    mark(index, hit, &mut out);
    out
}

/// Marks an entry told beside the hits like any of them, when its words are a stranger's or
/// hold no longer.
pub fn mark(index: &SearchIndex, hit: &Hit, out: &mut Value) {
    if hit.origin == trust::UNTRUSTED {
        out["origin"] = json!(hit.origin);
    }
    if hit.expired {
        out["expired"] = json!(true);
    }
    if let Some(by) = index.replaced(&hit.key) {
        out["superseded"] = json!(by);
    }
}
