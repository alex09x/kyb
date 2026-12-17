/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Working-tree write safety guard.
//!
//! Protects uncommitted external Markdown edits, external deletions, and
//! external renames from being silently overwritten by any API write or delete.
//! Runs under the global writer lock before touching disk or git.

use crate::store::TreeState;
use crate::{entry_json, err500, model, AppState, Reply};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};

/// Machine-readable label for a non-clean working-tree state.
pub fn conflict_kind(state: &TreeState) -> &'static str {
    match state {
        TreeState::Clean => "clean",
        TreeState::Modified { .. } => "uncommitted_external_edit",
        TreeState::Deleted { .. } => "externally_deleted",
        TreeState::Moved { .. } => "externally_moved",
    }
}

/// Refuse any write or delete when the target key's working-tree file has
/// diverged from git `HEAD`. Preserves the on-disk file untouched and returns
/// an actionable `409 Conflict` containing both the working-tree state and the
/// caller's `proposed` entry for explicit recovery.
pub fn guard_clean_tree(
    st: &AppState,
    key: &str,
    proposed: Option<&model::Entry>,
) -> Result<(), Reply> {
    if !model::is_valid_key(key) {
        return Ok(());
    }
    let state = st.store.working_tree_state(key).map_err(err500)?;
    if state == TreeState::Clean {
        return Ok(());
    }

    let head = st
        .history_cached(key)
        .ok()
        .and_then(|v| v.into_iter().find(|x| x.change != "deleted"))
        .map(|v| v.sha);
    let committed = st.store.get_committed(key).ok().flatten();

    let (disk_rel, msg) = match &state {
        TreeState::Clean => unreachable!(),
        TreeState::Modified { rel } => (
            Some(rel.as_str()),
            format!(
                "'{key}' has uncommitted external edits on disk ({rel}); refusing to overwrite. \
                 Reconcile or commit the working-tree file before retrying this API write."
            ),
        ),
        TreeState::Deleted { head_rel } => (
            None,
            format!(
                "'{key}' was externally deleted or renamed on disk (expected {head_rel}); \
                 refusing to overwrite. Restore or commit the working-tree change first."
            ),
        ),
        TreeState::Moved { head_rel, disk_rel } => (
            Some(disk_rel.as_str()),
            format!(
                "'{key}' was externally moved on disk from {head_rel} to {disk_rel}; \
                 refusing to overwrite. Commit or reconcile the move first."
            ),
        ),
    };

    let (working_tree_val, parsed_disk) = match disk_rel {
        None => (Value::Null, None),
        Some(rel) => match st.store.read_raw_working_file(rel) {
            None => (Value::Null, None),
            Some(raw) => match model::Entry::from_markdown(&raw) {
                Ok(e) => (entry_json(&e, false), Some(e)),
                Err(err) => (
                    json!({
                        "raw": raw,
                        "parse_error": err.to_string(),
                    }),
                    None,
                ),
            },
        },
    };

    let mut payload = json!({
        "error": msg,
        "conflict": conflict_kind(&state),
        "dirty": true,
        "key": key,
        "head": head,
        "committed": committed.as_ref().map(|e| entry_json(e, false)),
        "working_tree": working_tree_val,
    });

    match &state {
        TreeState::Modified { rel } => {
            payload["path"] = json!(rel);
        }
        TreeState::Deleted { head_rel } => {
            payload["head_path"] = json!(head_rel);
        }
        TreeState::Moved { head_rel, disk_rel } => {
            payload["head_path"] = json!(head_rel);
            payload["disk_path"] = json!(disk_rel);
        }
        TreeState::Clean => {}
    }

    if let Some(p) = proposed {
        payload["proposed"] = entry_json(p, false);
    }

    if let (Some(c), Some(d)) = (&committed, &parsed_disk) {
        let (fields, body) = model::diff_entries(c, d);
        payload["diff"] = json!({ "fields": fields, "body": body });
    }

    Err((StatusCode::CONFLICT, Json(payload)))
}

#[cfg(test)]
#[path = "editor_safety_tests.rs"]
mod tests;
