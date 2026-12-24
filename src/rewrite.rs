/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! An entry written again as a whole: what keeps the change of somebody else from being lost.
//!
//! With `base` the write is refused when the entry has moved since that version. A task or an
//! incident may still be replaced without it, and then the answer says so and names the fields
//! that went with the old version.

use crate::{model, AppState, Reply};
use axum::{http::StatusCode, Json};
use serde_json::json;

/// The answer to a request whose `base` is not the newest version: `refused`, or, when it was
/// made before and only its answer was lost, which version it made.
pub fn again(st: &AppState, key: &str, base: &str, refused: Reply, nothing_new: impl Fn(&model::Entry) -> bool) -> Reply {
    let made = || made_before(st, key, base, nothing_new);
    Some(()).filter(|()| refused.0 == StatusCode::CONFLICT).and_then(|()| made()).unwrap_or(refused)
}

/// Only the version right after `base` can be the one a request for `base` made. It is, or it is
/// as good as that, when the request would change nothing in it.
pub fn made_before(st: &AppState, key: &str, base: &str, nothing_new: impl Fn(&model::Entry) -> bool) -> Option<Reply> {
    let versions = st.history_cached(key).ok()?;
    let live = |v: &crate::store::VersionInfo| v.change != "deleted";
    let base = base.to_ascii_lowercase();
    let read = versions.iter().position(|v| live(v) && v.sha.starts_with(&base))?;
    let next = versions[..read].iter().rposition(live)?;
    let made = st.store.get_at(key, &versions[next].sha).ok().flatten().filter(|v| nothing_new(v))?;
    // closing a task takes it from the tree; a fact that was retracted is gone, and another one
    // when it is written again
    if made.kind == model::KIND_KNOWLEDGE && !versions[..read].iter().all(live) {
        return None;
    }
    let (made, head) = (&versions[next].sha, &versions.iter().find(|v| live(v))?.sha);
    let mut told = vec![format!("this change was made before, in version {made}. Nothing more was written")];
    if made != head {
        told.push(format!("the entry has changed again since: the newest version is {head}"));
    }
    let said = json!({"key": key, "sha": made, "head": head, "changed": false, "already": true, "warnings": told});
    Some((StatusCode::OK, Json(said)))
}

/// Checks the rewrite of an incident or a task, whose routes take any. Returns what to tell its
/// writer.
pub fn settle(st: &AppState, entry: &model::Entry, base: Option<&str>) -> Result<Vec<String>, Reply> {
    let stored = crate::stored_version(st, &entry.key);
    if let Some(base) = base.map(str::trim).filter(|b| !b.is_empty()) {
        let checked = crate::check_base(st, &entry.key, base).map(|()| vec![]);
        return checked.map_err(|refused| again(st, &entry.key, base, refused, |made| made.same_content(entry)));
    }
    let Some(old) = stored.filter(|old| !old.same_content(entry)) else { return Ok(vec![]) };
    let mut told = vec![format!(
        "'{}' was there and has been replaced as a whole: a change made after you read it would be lost unnoticed. \
         Send the sha you read as base, or only the parts that change with kyb_edit",
        old.key
    )];
    let gone = dropped(&old, entry);
    if !gone.is_empty() {
        told.push(format!("dropped by this write: {}", gone.join(", ")));
    }
    Ok(told)
}

/// The fields of `old` that `new` no longer has, with what they said.
fn dropped(old: &model::Entry, new: &model::Entry) -> Vec<String> {
    let lists = [
        ("tags", &old.tags, &new.tags),
        ("refs", &old.refs, &new.refs),
        ("knowledge", &old.knowledge, &new.knowledge),
        ("hosts", &old.hosts, &new.hosts),
    ];
    let texts = [
        ("priority", &old.priority, &new.priority),
        ("assignee", &old.assignee, &new.assignee),
        ("parent_task", &old.parent_task, &new.parent_task),
        ("detection", &old.detection, &new.detection),
    ];
    let less = |was: &[String], now: &[String]| was.iter().filter(|x| !now.contains(x)).cloned().collect::<Vec<_>>();
    let mut out: Vec<String> = lists
        .into_iter()
        .map(|(name, was, now)| (name, less(was, now)))
        .filter(|(_, gone)| !gone.is_empty())
        .map(|(name, gone)| format!("{name} {}", json!(gone)))
        .collect();
    out.extend(texts.into_iter().filter(|(_, was, now)| !was.is_empty() && now.is_empty()).map(|(name, was, _)| format!("{name} {}", json!(was))));
    if !old.affected.is_empty() && new.affected.is_empty() {
        out.push(format!("affected ({} windows)", old.affected.len()));
    }
    out
}

#[cfg(test)]
#[path = "rewrite_tests.rs"]
mod tests;
