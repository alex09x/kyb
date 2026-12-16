/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Retiring a lesson, behind `kyb confident retire`, and the warning a new
//! lesson gets when a retired one already said much the same.
//!
//! A lesson is retired by folding it into the lesson that now carries the rule
//! (`into`) or because something replaced it (`withdrawn_by`). Either way it
//! stays in the base as the record of an earlier decision, in the shape the
//! retired lessons already have: a `[merged into X]` or `[withdrawn]` title, a
//! note on top of the original text, the `lesson-retired` tag instead of
//! `lesson` and its scope. One write instead of several hand edits.

use crate::brief::{LESSON_SCOPE_ALL, LESSON_TAG};
use crate::confident_lint::{projects, RETIRED_TAG};
use crate::{model, AppState, Built, Reply, St};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetireReq {
    key: String,
    /// The live lesson that now carries the rule.
    #[serde(default)]
    into: Option<String>,
    /// The entry that replaced it: a newer lesson, a decision, a runbook.
    #[serde(default)]
    withdrawn_by: Option<String>,
    /// Why, in a sentence; it goes into the note on top.
    #[serde(default)]
    why: String,
}

fn has(tags: &[String], want: &str) -> bool {
    tags.iter().any(|t| t.eq_ignore_ascii_case(want))
}

fn refuse(status: StatusCode, msg: String) -> Reply {
    (status, Json(json!({ "error": msg })))
}

/// `POST /confident/retire`.
pub async fn handler(State(st): St, Json(r): Json<RetireReq>) -> Reply {
    crate::locked_write(&st, move |st| retired(st, r)).await
}

/// The retired version of the lesson, built under the writer lock.
fn retired(st: &AppState, r: RetireReq) -> Built {
    if let Some(bad) = crate::bad_key(&r.key) {
        return Err(bad);
    }
    let clean = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let (merged, target) = match (clean(r.into), clean(r.withdrawn_by)) {
        (Some(t), None) => (true, t),
        (None, Some(t)) => (false, t),
        _ => {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "name exactly one of into (the live lesson that now carries the rule) or \
                 withdrawn_by (the entry that replaced it)"
                    .into(),
            ))
        }
    };
    // the target is a key too: never a path to walk
    if let Some(bad) = crate::bad_key(&target) {
        return Err(bad);
    }
    if target == r.key {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "a lesson cannot retire into itself".into(),
        ));
    }
    let get = |key: &str| st.store.get(key).map_err(crate::err500);
    let Some(old) = get(&r.key)? else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("no entry '{}'", r.key),
        ));
    };
    if has(&old.tags, RETIRED_TAG) {
        return Err(refuse(
            StatusCode::CONFLICT,
            format!("'{}' is already retired", r.key),
        ));
    }
    if old.kind != model::KIND_KNOWLEDGE || !has(&old.tags, LESSON_TAG) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            format!("'{}' is not a lesson", r.key),
        ));
    }
    let Some(to) = get(&target)? else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("no entry '{target}' to point to"),
        ));
    };
    let live_lesson = to.kind == model::KIND_KNOWLEDGE
        && has(&to.tags, LESSON_TAG)
        && !has(&to.tags, RETIRED_TAG);
    if merged && !live_lesson {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            format!("into must name a live lesson, and '{target}' is not one"),
        ));
    }

    let today = chrono::Local::now().format("%Y-%m-%d");
    let why = match r.why.trim() {
        "" => String::new(),
        w => format!("{}. ", w.trim_end_matches('.')),
    };
    let (title, note) = if merged {
        (
            format!("[merged into {target}] {}", old.title),
            format!(
                "Merged on {today} into [[{target}]], which now carries the current rule. {why}\
                 This record keeps the original case and is no longer a lesson."
            ),
        )
    } else {
        (
            format!("[withdrawn] {}", old.title),
            format!(
                "Withdrawn on {today}: superseded by [[{target}]]. {why}Kept as a record of the \
                 earlier decision; it is no longer a lesson and must not be followed."
            ),
        )
    };
    // the scope goes with the lesson tag: `all` and every project name
    let scopes = projects(st).map_err(crate::err500)?;
    let mut tags: Vec<String> = old
        .tags
        .iter()
        .filter(|t| {
            let t = t.to_ascii_lowercase();
            t != LESSON_TAG && t != LESSON_SCOPE_ALL && !scopes.contains(&t)
        })
        .cloned()
        .collect();
    tags.push(RETIRED_TAG.into());
    let entry = model::Entry {
        title,
        body: format!("{note}\n\n--- original lesson ---\n{}", old.body),
        tags,
        ..old
    };
    let how = if merged { "merged" } else { "withdrawn" };
    Ok((entry, json!({ "retired": how, "target": target })))
}

/// How close in meaning a new lesson must be to a retired one to be named
/// (bge-base-en-v1.5 cosine, the bar `confident check` uses for lessons).
const RETIRED_SIMILARITY: f32 = 0.62;
/// How many of the closest entries are looked through.
const RETIRED_WINDOW: usize = 150;
/// At most this many retired lessons are named.
const RETIRED_SHOWN: usize = 3;

/// A new lesson that says what a retired one said may be the decision that was
/// taken back, written again by someone who cannot see it was. Name each
/// retired lesson close to it - by key or by meaning - with the note that says
/// why it was retired.
pub async fn retired_like(st: &AppState, key: &str, title: &str, answer: &mut Value) {
    let mut keys: Vec<String> = answer["similar"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|k| k.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if let Some(sem) = st.semantic.as_ref() {
        match sem.search(title, RETIRED_WINDOW).await {
            Ok(scored) => keys.extend(
                scored
                    .into_iter()
                    .filter(|(k, s)| *s >= RETIRED_SIMILARITY && k != key)
                    .map(|(k, _)| k),
            ),
            Err(e) => eprintln!("kyb: retired lessons for {key} looked up by key only: {e:#}"),
        }
    }
    let mut named: Vec<Value> = Vec::new();
    for k in keys {
        if named.len() >= RETIRED_SHOWN || named.iter().any(|n| n["key"] == k.as_str()) {
            continue;
        }
        let Ok(Some(e)) = st.store.get(&k) else {
            continue;
        };
        if !has(&e.tags, RETIRED_TAG) {
            continue;
        }
        let why: String = e
            .body
            .split("\n\n")
            .next()
            .unwrap_or("")
            .chars()
            .take(400)
            .collect();
        named.push(json!({ "key": e.key, "title": e.title, "why": why }));
    }
    if !named.is_empty() {
        answer["retired_similar"] = json!(named);
        answer["retired_hint"] = json!(
            "a retired lesson said something close to this one; read why it was retired \
             before keeping both"
        );
    }
}

#[cfg(test)]
#[path = "confident_retire_tests.rs"]
mod tests;
