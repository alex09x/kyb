/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! One entry taking the place of another that lives under a different key.
//!
//! A new value of the same fact is a new version of its entry. This is for the rest: a
//! decision that ends an older one, one entry written out of three. The new entry names
//! what it replaces, `supersedes: ["old-key@sha"]`, with the version its writer read. The
//! old entry leaves the answers about the present; it stays in git, in `history`, in a
//! read by key (which says who replaced it) and in an `as_of` question about a time before.
//! Nothing is written into the old entry, so taking the new one back brings it back.
//!
//! Only a writer can say this. The server never concludes from two similar texts that one
//! replaces the other; it refuses what it doubts and says why: the old entry states more
//! than the new one says again, the two name different things, the new one says "also".
//! The writer then says the rest again, or confirms in `supersedes_anyway`.

use crate::doubt::{self, Change, Known};
use crate::{model, trust, AppState, Reply};
use anyhow::{bail, Result};
use axum::http::StatusCode;
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};

/// A value that is replaced this often belongs under one key.
const MOST: usize = 50;
/// So many findings are shown.
const SHOWN: usize = 5;

/// The key and the version in `key@sha`.
pub fn named(raw: &str) -> Option<(&str, &str)> {
    let (key, sha) = raw.trim().split_once('@')?;
    let version = (7..=40).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit());
    (version && model::is_valid_key(key)).then_some((key, sha))
}

pub fn validate(e: &model::Entry) -> Result<()> {
    if e.supersedes.is_empty() {
        return Ok(());
    }
    if e.kind != model::KIND_KNOWLEDGE {
        bail!("supersedes is for knowledge entries; an incident is resolved and a task is closed");
    }
    if e.supersedes.len() > MOST {
        bail!(
            "an entry can take the place of {MOST} others at most. A value that keeps changing belongs in one \
             entry: write its next version under the same key"
        );
    }
    match e.supersedes.iter().find(|r| named(r).is_none_or(|(key, sha)| key == e.key || sha.len() != 40)) {
        Some(wrong) => bail!("supersedes names versions of other entries as key@sha (got '{wrong}')"),
        None => Ok(()),
    }
}

/// Why an entry may not simply take the place of another.
#[derive(Serialize)]
struct Doubt {
    key: String,
    sha: String,
    title: String,
    why: Vec<String>,
    /// What the old entry states and nobody would find any more.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unsaid: Vec<String>,
}

fn refuse(status: StatusCode, reason: &str, error: String, more: Value) -> Reply {
    let mut body = json!({"error": error, "reason": reason});
    if let (Some(b), Some(m)) = (body.as_object_mut(), more.as_object()) {
        b.extend(m.clone());
    }
    (status, Json(body))
}

/// What a write asks to replace, as the request gives it.
#[derive(Clone, Copy)]
pub struct Asked<'a> {
    /// None: the field was left out, and what the entry replaced before stays.
    pub named: Option<&'a [String]>,
    /// Keys whose doubts the writer has read.
    pub anyway: &'a [String],
}

/// Settles what `entry` takes the place of, or refuses the write. Runs under the writer
/// lock, so the versions it compares are the ones the commit lands on. Returns what the
/// reply should tell: `supersedes` and `back`.
pub fn settle(st: &AppState, entry: &mut model::Entry, stored: Option<&model::Entry>, asked: Asked) -> Result<Value, Reply> {
    let before = stored.map(|s| s.supersedes.clone()).unwrap_or_default();
    let Some(asked_for) = asked.named else {
        let holds = |key: &str| st.index.replaced(key).is_some_and(|r| r.by == entry.key);
        let kept: Vec<&str> = before.iter().filter_map(|b| named(b)).map(|(key, _)| key).filter(|key| holds(key)).collect();
        let told = if kept.is_empty() { json!({}) } else { json!({"still_supersedes": kept}) };
        entry.supersedes = before;
        return Ok(told);
    };
    if !st.index.follow_supersedes && !asked_for.is_empty() {
        let error = "this server does not follow supersedes (KYB_FEATURES). Nothing was written".to_string();
        return Err(refuse(StatusCode::BAD_REQUEST, "supersedes_off", error, json!({})));
    }
    let (mut held, mut told, mut doubts) = (vec![], vec![], vec![]);
    for raw in asked_for.iter().filter(|r| !r.trim().is_empty()) {
        let Some((key, sha)) = named(raw) else {
            let error = format!("supersedes takes key@sha, the sha you read (got '{raw}')");
            return Err((StatusCode::BAD_REQUEST, Json(json!({"error": error}))));
        };
        // said again on a rewrite: it was checked when it was first said
        let known = before.iter().find(|b| named(b).is_some_and(|(k, s)| k == key && s.starts_with(&sha.to_lowercase())));
        if let Some(known) = known {
            push(&mut held, known);
            continue;
        }
        let old = replaceable(st, entry, key, sha)?;
        push(&mut held, &format!("{key}@{}", old.sha));
        // what it had replaced itself: taking `key` back must not bring those back too
        for earlier in &old.entry.supersedes {
            let Some((k, _)) = named(earlier).filter(|(k, _)| *k != entry.key) else { continue };
            // a lesson stays replaced only by those who may replace one
            let lesson = st.store.get_committed(k).map_err(crate::err500)?.is_some_and(|e| trust::is_lesson(&e.tags));
            if !lesson || st.lesson_writers.admit().is_ok() {
                push(&mut held, earlier);
            }
        }
        let (doubt, changed) = compare(st, &old, entry);
        if let Some(doubt) = doubt.filter(|_| !asked.anyway.iter().any(|k| k.trim() == key)) {
            doubts.push(doubt);
        }
        told.push(json!({"key": key, "sha": old.sha, "title": old.entry.title, "changed": changed}));
    }
    if !doubts.is_empty() {
        let error = "the old entry may not be replaced as a whole, see doubts. Nothing was written. Say again in the \
                     new entry what still holds. If nothing in the old one does, repeat the write with its key in \
                     supersedes_anyway; if the two speak of different things, leave supersedes out"
            .to_string();
        return Err(refuse(StatusCode::CONFLICT, "supersedes_in_doubt", error, json!({"key": entry.key, "doubts": doubts})));
    }
    let mut extra = json!({});
    if !told.is_empty() {
        extra["supersedes"] = json!(told);
    }
    let back: Vec<&str> = before
        .iter()
        .filter(|b| !held.contains(b))
        .filter_map(|b| named(b))
        .filter(|(key, _)| st.index.replaced(key).is_some_and(|r| r.by == entry.key))
        .map(|(key, _)| key)
        .collect();
    if !back.is_empty() {
        extra["back"] = json!(back);
    }
    entry.supersedes = held;
    Ok(extra)
}

fn push(held: &mut Vec<String>, one: &str) {
    if !held.iter().any(|h| h == one) {
        held.push(one.to_string());
    }
}

struct Old {
    entry: model::Entry,
    sha: String,
}

/// The version `key@sha` when `entry` is allowed to take its place.
fn replaceable(st: &AppState, entry: &model::Entry, key: &str, sha: &str) -> Result<Old, Reply> {
    if key == entry.key {
        let error = "an entry cannot supersede itself: a new version of it is mode=update with its base";
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error": error}))));
    }
    if let Err((status, Json(mut told))) = crate::check_base(st, key, sha) {
        if status == StatusCode::CONFLICT {
            told["reason"] = json!("supersedes_moved");
            told["error"] = match told["head"].as_str() {
                Some(head) => json!(format!(
                    "'{key}' changed after version {sha}, so the entry you mean to replace says something else now. \
                     Read it, and if yours still replaces it, name {key}@{head}. Nothing was written"
                )),
                None => json!(format!("there is no live entry '{key}' to replace. Nothing was written")),
            };
        }
        return Err((status, Json(told)));
    }
    let gone = || (StatusCode::NOT_FOUND, Json(json!({"error": format!("no entry '{key}'")})));
    let old = st.store.get_committed(key).map_err(crate::err500)?.ok_or_else(gone)?;
    if old.kind != model::KIND_KNOWLEDGE {
        let error = format!("'{key}' is no knowledge entry: resolve the incident or close the task instead");
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error": error}))));
    }
    if let Some(by) = st.index.replaced(key).filter(|r| r.by != entry.key) {
        let error = format!(
            "'{key}' was already replaced by '{}'. Read that one, and if yours replaces it, name {}@{}. Nothing was written",
            by.by, by.by, by.sha
        );
        return Err(refuse(StatusCode::CONFLICT, "superseded", error, json!({"key": key, "superseded": by})));
    }
    if entry.origin == trust::UNTRUSTED && old.origin != trust::UNTRUSTED {
        let error = format!(
            "'{key}' was written by someone who vouched for it, and untrusted text cannot take its place. Check the \
             fact and write what you verified. Nothing was written"
        );
        return Err(refuse(StatusCode::CONFLICT, "untrusted_update", error, json!({"key": key})));
    }
    if trust::is_lesson(&old.tags) {
        st.lesson_writers.admit()?;
    }
    let head = st.history_cached(key).map_err(crate::err500)?.first().map(|v| v.sha.clone());
    Ok(Old { entry: old, sha: head.ok_or_else(gone)? })
}

/// Sets the two texts side by side, see `doubt.rs`: what speaks against the replacement, and the
/// values that differ in statements that are otherwise the same.
fn compare(st: &AppState, old: &Old, new: &model::Entry) -> (Option<Doubt>, Vec<Change>) {
    let text = |e: &model::Entry| format!("{}\n{}", e.title, e.body);
    let known = Known { stems: &|word| st.index.terms(word).into_iter().collect(), worth: &|word| st.index.rarity(word) };
    let mut found = doubt::look(&text(&old.entry), &text(new), &known);
    if trust::is_lesson(&old.entry.tags) && !trust::is_lesson(&new.tags) {
        found.why.insert(0, "it is a lesson every agent follows, and the new one has no lesson tag".into());
    }
    found.why.truncate(SHOWN);
    found.changed.truncate(SHOWN);
    let doubt = (!found.why.is_empty()).then(|| Doubt {
        key: old.entry.key.clone(),
        sha: old.sha.clone(),
        title: old.entry.title.clone(),
        why: found.why,
        unsaid: found.unsaid.iter().take(SHOWN).map(|said| said.chars().take(200).collect()).collect(),
    });
    (doubt, found.changed)
}

/// A new version of an entry that was replaced shows again next to what replaced it. A
/// writer who named a mode has to say that this is meant, by naming the replacement in
/// `supersedes`; a write without one lands, and the reply says so.
pub fn guard_revival(st: &AppState, entry: &model::Entry, stored: Option<&model::Entry>, strict: bool) -> Result<Option<String>, Reply> {
    let Some(stored) = stored.filter(|s| !s.same_content(entry)) else { return Ok(None) };
    let Some(by) = st.index.replaced(&stored.key) else { return Ok(None) };
    if entry.supersedes.iter().filter_map(|r| named(r)).any(|(key, _)| key == by.by) {
        return Ok(None);
    }
    if !strict {
        return Ok(Some(format!(
            "'{}' had been replaced by '{}'. This version shows again next to it. If one of them no longer holds, \
             let the other one name it in supersedes",
            stored.key, by.by
        )));
    }
    let error = format!(
        "'{}' was replaced by '{}'. Write to that one. If this one holds again instead of it, pass \
         supersedes: [\"{}@{}\"]. Nothing was written",
        stored.key, by.by, by.by, by.sha
    );
    Err(refuse(StatusCode::CONFLICT, "superseded", error, json!({"key": stored.key, "superseded": by})))
}

/// The entries that hold again now that `gone`, which had replaced them, was retracted.
pub fn back_after(st: &AppState, gone: &model::Entry) -> Vec<String> {
    let current = |key: &str, sha: &str| {
        let versions = st.history_cached(key).unwrap_or_default();
        versions.first().is_some_and(|v| v.sha == sha && v.change != "deleted")
    };
    let named = gone.supersedes.iter().filter_map(|r| named(r));
    named.filter(|(key, sha)| st.index.replaced(key).is_none() && current(key, sha)).map(|(key, _)| key.into()).collect()
}

#[cfg(test)]
#[path = "supersede_tests.rs"]
mod tests;
