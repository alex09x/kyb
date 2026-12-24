/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Which entries another one took the place of, worked out from the documents of one
//! generation: nothing is stored about it, so taking a replacement back is enough to
//! bring the old entry back.
//!
//! An entry is replaced while a live entry within its term names exactly the version the
//! old one has now. A later version of the old entry was written after the replacement,
//! so it shows again.

use super::{head_doc_id, hist_doc_id, holds_at, Generation, SearchIndex};
use crate::{expiry, supersede};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use tantivy::collector::{DocSetCollector, TopDocs};
use tantivy::query::{BooleanQuery, Occur, Query, RangeQuery, TermQuery, TermSetQuery};
use tantivy::schema::{IndexRecordOption, Value};
use tantivy::{Searcher, TantivyDocument, Term};

/// The entry that took the place of another.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Replaced {
    pub by: String,
    /// The version of `by` that says so.
    pub sha: String,
    pub title: String,
    /// Unix seconds until which `by` holds; then the old entry is back.
    #[serde(skip)]
    until: i64,
    #[serde(skip)]
    seq: u64,
}

impl SearchIndex {
    /// Who took the place of this entry, if anyone has and still holds.
    pub fn replaced(&self, key: &str) -> Option<Replaced> {
        let now = chrono::Utc::now().timestamp();
        self.generation().superseded.get(key).filter(|r| r.until > now).cloned()
    }

    pub fn some_replaced(&self) -> bool {
        !self.generation().superseded.is_empty()
    }

    fn flag(&self, field: tantivy::schema::Field, value: u64) -> (Occur, Box<dyn Query>) {
        (Occur::Must, Box::new(TermQuery::new(Term::from_field_u64(field, value), IndexRecordOption::Basic)))
    }

    /// The document with this id, with its place in the order of writing.
    fn by_id(&self, searcher: &Searcher, id: &str) -> Result<Option<(TantivyDocument, u64)>> {
        let query = TermQuery::new(Term::from_field_text(self.fields.doc_id, id), IndexRecordOption::Basic);
        let Some((_, addr)) = searcher.search(&query, &TopDocs::with_limit(1))?.pop() else { return Ok(None) };
        let doc: TantivyDocument = searcher.doc(addr)?;
        let seq = doc.get_first(self.fields.seq).and_then(|v| v.as_u64()).unwrap_or(0);
        Ok(Some((doc, seq)))
    }

    /// Old key -> who took its place, by the live documents.
    pub(super) fn superseded_now(&self, searcher: &Searcher) -> Result<HashMap<String, Replaced>> {
        let live = BooleanQuery::new(vec![self.flag(self.fields.replaces, 1), self.flag(self.fields.is_head, 1)]);
        let mut out: HashMap<String, Replaced> = HashMap::new();
        for addr in searcher.search(&live, &DocSetCollector)? {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let text = |f| doc.get_first(f).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let by = Replaced {
                by: text(self.fields.key),
                sha: text(self.fields.sha),
                title: text(self.fields.title),
                until: doc.get_first(self.fields.expires_at).and_then(|v| v.as_i64()).unwrap_or(expiry::NEVER),
                seq: doc.get_first(self.fields.seq).and_then(|v| v.as_u64()).unwrap_or(0),
            };
            for (key, sha) in doc.get_all(self.fields.supersedes).filter_map(|v| v.as_str()).filter_map(supersede::named) {
                let Some((old, _)) = self.by_id(searcher, &head_doc_id(key))? else { continue };
                if old.get_first(self.fields.sha).and_then(|v| v.as_str()) != Some(sha) {
                    continue;
                }
                // of two that replaced it, the one that holds longer, then the later one
                let held = out.entry(key.to_string()).or_insert_with(|| by.clone());
                if (by.until, by.seq) > (held.until, held.seq) {
                    *held = by.clone();
                }
            }
        }
        Ok(out)
    }

    /// The clause that leaves the replaced entries out of an answer about the present.
    pub(super) fn not_replaced(&self, generation: &Generation) -> Option<(Occur, Box<dyn Query>)> {
        let now = chrono::Utc::now().timestamp();
        let gone: Vec<Term> = generation
            .superseded
            .iter()
            .filter(|(_, r)| r.until > now)
            .map(|(key, _)| Term::from_field_text(self.fields.key, key))
            .collect();
        (!gone.is_empty()).then(|| (Occur::MustNot, Box::new(TermSetQuery::new(gone)) as Box<dyn Query>))
    }

    /// Takes out of a snapshot (key -> `seq` of its version at `at`) the entries whose
    /// version then had been replaced by the version another entry had then.
    pub(super) fn drop_superseded_at(&self, searcher: &Searcher, at: i64, current: &mut HashMap<String, u64>) -> Result<()> {
        let written = RangeQuery::new_i64("committed_at".to_string(), i64::MIN..at.saturating_add(1));
        let then = BooleanQuery::new(vec![
            self.flag(self.fields.replaces, 1),
            self.flag(self.fields.is_head, 0),
            (Occur::Must, Box::new(written)),
            holds_at(at),
        ]);
        let mut gone: HashSet<String> = HashSet::new();
        for addr in searcher.search(&then, &DocSetCollector)? {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let key = doc.get_first(self.fields.key).and_then(|v| v.as_str()).unwrap_or_default();
            if current.get(key).copied() != doc.get_first(self.fields.seq).and_then(|v| v.as_u64()) {
                continue;
            }
            for (old, sha) in doc.get_all(self.fields.supersedes).filter_map(|v| v.as_str()).filter_map(supersede::named) {
                let version = self.by_id(searcher, &hist_doc_id(sha, old))?;
                if version.is_some_and(|(_, seq)| current.get(old) == Some(&seq)) {
                    gone.insert(old.to_string());
                }
            }
        }
        current.retain(|key, _| !gone.contains(key));
        Ok(())
    }
}
