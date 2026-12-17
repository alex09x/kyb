/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Per-workspace caller-supplied idempotency ledger for write endpoints.
//!
//! Persisted as git-backed JSON under `idempotency/<workspace>.json` via
//! `Store::write_file` (outside entry folders and non-`.md`, so it never enters
//! operational search, context, or brief). Retries with the same
//! `(workspace, idempotency_key)` and identical request fingerprint replay the
//! original response; reusing a key with a different payload fails closed with
//! `409 Conflict`.

use crate::{err500, AppState, Reply};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MAX_KEY_LEN: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    request_hash: String,
    response: Value,
}

fn safe_ws_file(ws: &str) -> String {
    let clean: String = ws
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    format!("idempotency/{clean}.json")
}

/// Validate an optional caller-supplied idempotency key.
pub fn validate_key(raw: Option<&str>) -> Result<Option<String>, Reply> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let ok = s.len() <= MAX_KEY_LEN
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    if !ok {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "idempotency_key must be 1..=128 characters of [A-Za-z0-9._:-]"
            })),
        ));
    }
    Ok(Some(s.to_string()))
}

/// Canonical SHA-256 hex digest of a JSON payload (`serde_json::Map` uses BTreeMap).
pub fn fingerprint(payload: &Value) -> String {
    let raw = serde_json::to_string(payload).unwrap_or_default();
    let digest = Sha256::digest(raw.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn load_ledger(st: &AppState, ws: &str) -> Result<BTreeMap<String, Record>, Reply> {
    let rel = safe_ws_file(ws);
    match st.store.read_file(&rel).map_err(err500)? {
        None => Ok(BTreeMap::new()),
        Some(text) => serde_json::from_str(&text).map_err(|e| err500(anyhow::Error::from(e))),
    }
}

/// Check if `(workspace, scoped_key)` was already executed.
/// Returns `Ok(Some(reply))` for an identical retry, `Err(409)` for a conflicting
/// reuse, or `Ok(None)` when fresh.
pub fn check(
    st: &AppState,
    ws: &str,
    scoped_key: &str,
    req_hash: &str,
) -> Result<Option<Reply>, Reply> {
    let ledger = load_ledger(st, ws)?;
    let Some(existing) = ledger.get(scoped_key) else {
        return Ok(None);
    };
    if existing.request_hash != req_hash {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!(
                    "idempotency_key '{scoped_key}' was already used in workspace '{ws}' with a different payload"
                ),
                "conflict": "idempotency_key_conflict",
                "workspace": ws,
                "idempotency_key": scoped_key,
            })),
        ));
    }
    let mut replay = existing.response.clone();
    if let Some(obj) = replay.as_object_mut() {
        obj.insert("idempotent_replay".into(), json!(true));
    }
    Ok(Some((StatusCode::OK, Json(replay))))
}

/// Persist a successful response under `(workspace, scoped_key)`.
pub fn record(
    st: &AppState,
    ws: &str,
    scoped_key: &str,
    req_hash: &str,
    response: &Value,
) -> Result<(), Reply> {
    let mut ledger = load_ledger(st, ws)?;
    ledger.insert(
        scoped_key.to_string(),
        Record {
            request_hash: req_hash.to_string(),
            response: response.clone(),
        },
    );
    let body = serde_json::to_string_pretty(&ledger).map_err(|e| err500(anyhow::Error::from(e)))?;
    st.store
        .write_file(&safe_ws_file(ws), &body, &format!("kyb: idempotency {ws} {scoped_key}"))
        .map_err(err500)?;
    Ok(())
}
