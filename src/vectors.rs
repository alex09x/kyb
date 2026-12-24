/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Keeps the vectors in step with the base, for the main model and for the one beside it
//! (meaning.rs). Each step begins under the writer lock and computes after it.

use crate::embed::{RebuildJob, Semantic, UpdateTicket};
use crate::{model, passages, AppState};
use std::sync::Arc;
use tantivy::IndexWriter;
use tokio::sync::OwnedMutexGuard;

/// The main model first. The order never changes while the server runs.
fn models(st: &AppState) -> impl Iterator<Item = &Semantic> {
    st.semantic.iter().chain(&st.multilingual)
}

/// Whether this server keeps vectors at all.
pub fn any(st: &AppState) -> bool {
    models(st).next().is_some()
}

/// The pieces of every entry that can be found by meaning: the live tree, and the archived
/// incidents and tasks, which the default search covers too.
fn docs(st: &AppState) -> Option<Vec<(String, Vec<String>)>> {
    let mut entries = match st.store.list_committed() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("kyb: cannot list canon for embeddings: {e:#}");
            return None;
        }
    };
    match st.store.archived_latest() {
        Ok(mut archived) => entries.append(&mut archived),
        Err(e) => eprintln!("kyb: archived entries not embedded: {e:#}"),
    }
    Some(entries.iter().map(|e| (e.key.clone(), passages::of(e))).collect())
}

/// Installs every cached vector and returns what is left to compute, a job for each model.
/// The caller holds the writer lock.
pub async fn begin_rebuild(st: &AppState) -> Vec<RebuildJob> {
    let mut jobs = vec![];
    if let Some(docs) = any(st).then(|| docs(st)).flatten() {
        for model in models(st) {
            jobs.push(model.begin_rebuild(docs.clone()).await);
        }
    }
    jobs
}

/// One model after the other, as they share the processor, and the main one first: most
/// questions are its.
pub async fn finish_rebuild(st: &AppState, jobs: Vec<RebuildJob>) {
    for (model, job) in models(st).zip(jobs) {
        match model.finish_rebuild(job).await {
            Ok(n) => eprintln!("kyb: embedded {n} entries"),
            Err(e) => eprintln!("kyb: embedding failed, staying lexical: {e:#}"),
        }
    }
}

/// Puts the vectors of a committed entry in place. Those of its last version are out before the
/// writer lock is given back. It returns once the main model is done: a search in English finds
/// the entry then, and nobody waits for the other one.
pub async fn upsert(st: Arc<AppState>, entry: model::Entry, writer: OwnedMutexGuard<IndexWriter>) {
    let mut tickets = vec![];
    for model in models(&st) {
        tickets.push(model.begin_upsert(&entry.key).await);
    }
    drop(writer);
    let pieces = passages::of(&entry);
    let mut tickets = tickets.into_iter().enumerate();
    if let Some(main) = tickets.next() {
        finish(&st, main, &entry.key, &pieces).await;
    }
    if tickets.len() > 0 {
        tokio::spawn(async move {
            for ticket in tickets {
                finish(&st, ticket, &entry.key, &pieces).await;
            }
        });
    }
}

async fn finish(st: &AppState, (nth, ticket): (usize, UpdateTicket), key: &str, pieces: &[String]) {
    let Some(model) = models(st).nth(nth) else { return };
    if let Err(e) = model.finish_upsert(ticket, pieces).await {
        eprintln!("kyb: embedding not updated for {key}: {e:#}");
    }
}

/// Takes a retracted entry out. The caller holds the writer lock.
pub async fn invalidate(st: &AppState, key: &str) {
    for model in models(st) {
        model.invalidate(key).await;
    }
}
