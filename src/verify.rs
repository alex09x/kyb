/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Verification receipts, behind `kyb verify`: which version of an entry was
//! checked against the real system, how, and by whom.
//!
//! Without them an entry edited after someone checked it reads exactly as if
//! the check still held. A receipt names the commit of the version it checked,
//! so the status follows from it: `verified` while the entry's newest version
//! is that commit, `stale` once the entry changes, `unchecked` with no receipt.
//! A receipt must say how the check was done (the command run, the commit or
//! file read): an unwitnessed outcome is a report, not a fact.
//!
//! The latest receipt of a key is `verified/<key>.json` in the canon; earlier
//! ones stay in its git history like every other version.

use crate::auth::By;
use crate::{model, AppState, Reply, St};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const DIR: &str = "verified";
/// Long enough for a command and what it printed; a transcript belongs in refs.
const HOW_MAX: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Receipt {
    pub key: String,
    /// The commit of the entry version that was checked.
    pub sha: String,
    /// How it was checked: the command run, the commit or file read.
    pub how: String,
    /// RFC3339 UTC, set by the server.
    pub at: String,
    /// Who checked it, as the commit author: empty for a caller without a token.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub actor: String,
    #[serde(default)]
    pub by: By,
}

fn rel(key: &str) -> String {
    format!("{DIR}/{key}.json")
}

fn refuse(status: StatusCode, msg: impl std::fmt::Display) -> Reply {
    (status, Json(json!({ "error": msg.to_string() })))
}

/// The latest receipt for `key`, if anyone checked it.
pub fn receipt(st: &AppState, key: &str) -> Option<Receipt> {
    let text = st.store.read_file(&rel(key)).ok().flatten()?;
    serde_json::from_str(&text)
        .map_err(|e| eprintln!("kyb: unreadable receipt for {key}: {e:#}"))
        .ok()
}

/// The commit of the newest live version of `key`.
fn head_sha(st: &AppState, key: &str) -> anyhow::Result<Option<String>> {
    let versions = st.history_cached(key)?;
    Ok(versions
        .into_iter()
        .next()
        .filter(|v| v.change != "deleted")
        .map(|v| v.sha))
}

/// What a reader is told about the checks of a version whose commit is `sha`.
pub fn status(rec: Option<&Receipt>, sha: &str) -> Value {
    match rec {
        None => json!({ "status": "unchecked" }),
        Some(r) => {
            let fresh = !sha.is_empty() && r.sha == sha;
            let mut v = json!({
                "status": if fresh { "verified" } else { "stale" },
                "checked_sha": r.sha,
                "how": r.how,
                "at": r.at,
            });
            if !r.actor.is_empty() {
                v["actor"] = json!(r.actor);
            }
            if r.by != By::default() {
                v["by"] = json!(r.by);
            }
            v
        }
    }
}

/// The status of the entry as it is now, for a head read.
pub fn current(st: &AppState, key: &str) -> Value {
    let sha = head_sha(st, key).ok().flatten().unwrap_or_default();
    let mut v = status(receipt(st, key).as_ref(), &sha);
    // the version a check of it would name
    v["sha"] = json!(sha);
    v
}

/// `GET /knowledge/{key}/verification`: the status alone, without the entry.
pub async fn get_one(State(st): St, Path(key): Path<String>) -> Reply {
    if let Some(bad) = crate::bad_key(&key) {
        return bad;
    }
    match st.store.get(&key) {
        Err(e) => crate::err500(e),
        Ok(None) => refuse(StatusCode::NOT_FOUND, format!("no entry '{key}'")),
        Ok(Some(_)) => {
            let mut v = current(&st, &key);
            v["key"] = json!(key);
            (StatusCode::OK, Json(v))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyReq {
    key: String,
    how: String,
    /// The version that was checked, as read; refused when the entry has
    /// moved on since, so a check of one version never vouches for another.
    /// Left out, the receipt names the newest version.
    #[serde(default)]
    sha: Option<String>,
}

/// `POST /verify`.
pub async fn handler(State(st): St, Json(r): Json<VerifyReq>) -> Reply {
    if let Some(bad) = crate::bad_key(&r.key) {
        return bad;
    }
    let how = r.how.trim();
    if how.is_empty() {
        return refuse(
            StatusCode::BAD_REQUEST,
            "how is empty: say how you checked it - the command you ran, the commit or file you read",
        );
    }
    if how.chars().count() > HOW_MAX {
        return refuse(
            StatusCode::BAD_REQUEST,
            format!(
                "how is longer than {HOW_MAX} characters; put a transcript in the entry's refs"
            ),
        );
    }
    if let Some(hit) = model::find_secret(how) {
        return refuse(
            StatusCode::BAD_REQUEST,
            format!("how looks like a secret ({hit}…)"),
        );
    }
    if let Some(word) = model::non_english_prose(how) {
        return refuse(
            StatusCode::BAD_REQUEST,
            format!("how must be in English, like every entry; translate '{word}'"),
        );
    }
    let _w = st.writer.lock().await;
    let head = match head_sha(&st, &r.key) {
        Err(e) => return crate::err500(e),
        Ok(Some(h)) if st.store.get(&r.key).ok().flatten().is_some() => h,
        Ok(_) => return refuse(StatusCode::NOT_FOUND, format!("no entry '{}'", r.key)),
    };
    if let Some(read) = r.sha.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let read = read.to_ascii_lowercase();
        let sha_like =
            (7..=40).contains(&read.len()) && read.bytes().all(|b| b.is_ascii_hexdigit());
        if !sha_like {
            return refuse(
                StatusCode::BAD_REQUEST,
                "sha must be 7 to 40 hex characters",
            );
        }
        if !head.starts_with(&read) {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": format!(
                        "'{}' changed after version {read}: the newest is {head}. Check that \
                         version, then verify it",
                        r.key
                    ),
                    "key": r.key, "sha": read, "head": head,
                })),
            );
        }
    }
    let rec = Receipt {
        key: r.key.clone(),
        sha: head.clone(),
        how: how.to_string(),
        at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        actor: {
            let (name, email) = crate::auth::signature();
            crate::auth::shown_author(&name, &email)
        },
        by: crate::auth::by().unwrap_or_default(),
    };
    let text = match serde_json::to_string_pretty(&rec) {
        Ok(t) => t,
        Err(e) => return crate::err500(e.into()),
    };
    let msg = format!("kyb: verify {} at {}", r.key, &head[..head.len().min(12)]);
    match st.store.write_file(&rel(&r.key), &text, &msg) {
        Err(e) => crate::err500(e),
        Ok((commit, _)) => (
            StatusCode::OK,
            Json(json!({
                "key": r.key,
                "commit": commit,
                "verification": status(Some(&rec), &head),
            })),
        ),
    }
}

#[cfg(test)]
#[path = "verify_tests.rs"]
mod tests;
