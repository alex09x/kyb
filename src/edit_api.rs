/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! `POST /knowledge/{key}/edit`: a new version of an entry out of the one its writer read and
//! the changes to it, for a fact, an incident and a task alike.
//!
//! A long entry sent again as a whole costs its writer the whole of it, loses what they forget
//! to copy, and never arrives when their answer is cut short. Here only the changes travel.
//! `base` names the version they were written for. If the entry has moved since, nothing is
//! written and the answer shows what moved, unless the version after `base` is just what the
//! changes ask for: then the answer to the first request was lost, and repeating it is safe.

use crate::edit::{self, Change, Edited, Misfit};
use crate::{edit_show, err500, expiry, model, rewrite, supersede, trust, write_guard, AppState, Built, Reply, St};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditReq {
    /// The version the changes were written for.
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    edits: Vec<Change>,
    // left out, each of these stays as it is stored
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    refs: Option<Vec<String>>,
    #[serde(default)]
    event_date: Option<String>,
    #[serde(default)]
    origin: Option<String>,
}

impl EditReq {
    fn title(&self) -> Option<&str> {
        self.title.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    /// What the request adds to the text of the entry.
    fn said(&self) -> String {
        let texts = self.edits.iter().flat_map(|c| [&c.new, &c.append]).flatten().map(String::as_str);
        self.title().into_iter().chain(texts).collect::<Vec<_>>().join("\n")
    }
}

fn refuse(status: StatusCode, reason: &str, error: String, more: Value) -> Reply {
    let mut body = json!({"error": error, "reason": reason});
    if let (Some(b), Some(m)) = (body.as_object_mut(), more.as_object()) {
        b.extend(m.clone());
    }
    (status, Json(body))
}

pub async fn edit(State(st): St, Path(key): Path<String>, Json(r): Json<EditReq>) -> Reply {
    if let Some(bad) = crate::bad_key(&key) {
        return bad;
    }
    // git writes shas in lowercase; a sha copied in uppercase is the same version
    let base = r.base.as_deref().unwrap_or_default().trim().to_ascii_lowercase();
    if base.is_empty() {
        let error = "an edit needs base, the sha of the version you read: read the entry and send it again with that".to_string();
        return refuse(StatusCode::PRECONDITION_REQUIRED, "base", error, json!({"key": key}));
    }
    if !(7..=40).contains(&base.len()) || !base.bytes().all(|b| b.is_ascii_hexdigit()) {
        let error = "base must be the sha of the version you read (7 to 40 hex characters)".to_string();
        return refuse(StatusCode::BAD_REQUEST, "invalid", error, json!({"key": key}));
    }
    let more = r.tags.is_some() || r.refs.is_some() || r.event_date.is_some() || r.origin.is_some();
    if r.edits.is_empty() && r.title().is_none() && !more {
        let error = "edits is empty: a change is {old, new}, {append} or {section, new}".to_string();
        return refuse(StatusCode::BAD_REQUEST, "invalid", error, json!({"key": key}));
    }
    if let Err(refused) = trust::named(r.origin.as_deref()) {
        return refused;
    }
    crate::locked_write(&st, |st| build(st, &key, &base, &r)).await
}

/// The new version, settled under the writer lock against the one it is made from.
fn build(st: &AppState, key: &str, base: &str, r: &EditReq) -> Built {
    let versions = st.history_cached(key).map_err(err500)?;
    let mut stored = st.store.get_committed(key).map_err(err500)?;
    if stored.is_none() && !versions.is_empty() {
        // a closed incident or task has left the tree and can still be corrected
        stored = st.archived_version(key).map_err(err500)?.filter(|e| e.kind != model::KIND_KNOWLEDGE);
    }
    let head = versions.iter().find(|v| v.change != "deleted").map(|v| v.sha.as_str());
    let (Some(stored), Some(head)) = (stored, head) else {
        if versions.is_empty() {
            return Err((StatusCode::NOT_FOUND, Json(json!({"error": format!("no entry '{key}'")}))));
        }
        let error = format!("'{key}' was retracted, see its history for why. Nothing was written");
        return Err(refuse(StatusCode::CONFLICT, "retracted", error, json!({"key": key})));
    };
    if !head.starts_with(base) {
        return Err(stale(st, &stored, head, base, r));
    }
    let (mut entry, edited) = changed(&stored, r).map_err(|unfit| {
        let status = if unfit.iter().all(|m| m.reason == "invalid") { StatusCode::BAD_REQUEST } else { StatusCode::CONFLICT };
        refuse(status, unfit[0].reason, format!("{}. Nothing was written", told_of(&unfit)), json!({"key": key, "head": head, "lines": lines(&unfit)}))
    })?;
    let mut extra = json!({"base": head});
    let mut told: Vec<String> = vec![];
    if entry.kind == model::KIND_KNOWLEDGE {
        told.extend(trust::settle(&mut entry, Some(&stored), vouched(&stored, r), st.lesson_writers)?);
        let kept = supersede::settle(st, &mut entry, Some(&stored), supersede::Asked { named: None, anyway: &[] })?;
        if let (Some(extra), Some(kept)) = (extra.as_object_mut(), kept.as_object()) {
            extra.extend(kept.clone());
        }
        told.extend(supersede::guard_revival(st, &entry, Some(&stored), true)?);
        if expiry::past(&entry.expires) {
            told.push(format!("the entry expired at {} and is in no current answer. If it holds again, write it with a new term", entry.expires));
        }
    }
    told.extend(edited.held.iter().map(|i| format!("edits[{i}] was not added again: the entry has this text already")));
    if stored.same_content(&entry) {
        told.push("the entry stays as it is".into());
        return Err((StatusCode::OK, Json(json!({"key": key, "sha": head, "changed": false, "warnings": told}))));
    }
    let gone = edit_show::headings_gone(&edited);
    if !gone.is_empty() {
        told.push(format!("these headings went with the text they stood in: {}", gone.join(", ")));
    }
    extra["now"] = json!(edit_show::now(&edited));
    let still = edit_show::still(&entry.title, &edited);
    if !still.is_empty() {
        extra["old_value_still_in"] = json!(still);
    }
    if let Some(sha) = write_guard::restores(st, &entry) {
        extra["restores"] = json!(sha);
    }
    if !told.is_empty() {
        extra["warnings"] = json!(told);
    }
    Ok((entry, extra))
}

/// `from` with the changes made.
fn changed(from: &model::Entry, r: &EditReq) -> Result<(model::Entry, Edited), Vec<Misfit>> {
    let edited = edit::apply(&from.body, &r.edits)?;
    let mut entry = model::Entry { body: edited.body.clone(), ..from.clone() };
    name_fields(&mut entry, r);
    Ok((entry, edited))
}

/// Gives `entry` the fields the request names beside the text.
fn name_fields(entry: &mut model::Entry, r: &EditReq) {
    if let Some(title) = r.title() {
        entry.title = title.into();
    }
    if let Some(tags) = &r.tags {
        entry.tags.clone_from(tags);
    }
    if let Some(refs) = &r.refs {
        entry.refs.clone_from(refs);
    }
    if let Some(day) = &r.event_date {
        entry.event_date = day.trim().into();
    }
}

/// The origin the writer gives. Text in the entry that reads like an order to an agent was
/// vouched for when it was stored, and a change that adds none need not vouch for it again.
fn vouched<'a>(stored: &model::Entry, r: &'a EditReq) -> Option<&'a str> {
    let orders = |text: &str| trust::instruction(text, false).is_some();
    let known = || stored.origin.is_empty() && !orders(&r.said()) && orders(&format!("{}\n{}", stored.title, stored.body));
    r.origin.as_deref().or_else(|| known().then_some("own"))
}

fn told_of(unfit: &[Misfit]) -> String {
    unfit.iter().map(|m| format!("edits[{}]: {}", m.change, m.error)).collect::<Vec<_>>().join(". ")
}

fn lines(unfit: &[Misfit]) -> Vec<Value> {
    let of = |m: &Misfit| m.lines.iter().map(|l| json!({"edit": m.change, "line": l.line, "text": l.text})).collect::<Vec<_>>();
    unfit.iter().flat_map(of).collect()
}

/// The answer to changes written for an older version than `head`.
fn stale(st: &AppState, stored: &model::Entry, head: &str, base: &str, r: &EditReq) -> Reply {
    let key = &stored.key;
    let versions = st.history_cached(key).unwrap_or_default();
    let at = |sha: &str| st.store.get_at(key, sha).ok().flatten();
    let read = versions.iter().find(|v| v.change != "deleted" && v.sha.starts_with(base)).and_then(|v| at(&v.sha));
    let Some(read) = read else {
        let error = format!("'{key}' has no version {base}. The newest is {head}: read it, and write the change for that one. Nothing was written");
        return refuse(StatusCode::CONFLICT, "base", error, json!({"key": key, "head": head}));
    };
    if let Ok((wanted, _)) = changed(&read, r) {
        let origin = trust::named(r.origin.as_deref()).ok().flatten();
        let nothing_new = |made: &model::Entry| {
            let mut again = model::Entry { body: wanted.body.clone(), ..made.clone() };
            name_fields(&mut again, r);
            origin.is_none_or(|o| made.origin == o) && again.same_content(made)
        };
        if let Some(made) = rewrite::made_before(st, key, base, nothing_new) {
            return made;
        }
    }
    let moved = format!("'{key}' changed after version {base}: the newest is {head}, and diff shows what moved. Nothing was written");
    let now = changed(stored, r);
    let error = match &now {
        Ok(_) => format!("{moved}. Your change still fits it: if it still holds, send it again with base={head}"),
        Err(unfit) => format!("{moved}. Your change does not fit it as it is: {}. Write it for base={head}", told_of(unfit)),
    };
    let (fields, body) = model::diff_entries(&read, stored);
    let more = json!({"key": key, "base": base, "head": head, "fits": now.is_ok(), "diff": {"fields": fields, "body": body}});
    refuse(StatusCode::CONFLICT, "base", error, more)
}

#[cfg(test)]
#[path = "edit_api_tests.rs"]
mod tests;
