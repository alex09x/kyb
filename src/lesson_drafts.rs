/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Evidence-backed draft lessons (`POST/GET /lessons/drafts`, `/promote`, `/reject`)
//! and per-revision context outcome feedback (`POST/GET /context/feedback`).
//!
//! Drafts live under `lesson-drafts/<key>.json` and feedback under
//! `context-feedback/<workspace>.jsonl` (non-`.md`, outside entry folders), so
//! neither ever leaks into `GET /context`, `GET /brief`, or default `GET /search`.
//! Promotion is always explicit and never trusts `proposed_by` alone.

use crate::{
    auth, brief, context_api, editor_safety, err500, idempotency, model, AppState, Reply, St, Q,
};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;

const DRAFTS_DIR: &str = "lesson-drafts";
const FEEDBACK_DIR: &str = "context-feedback";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftRecord {
    pub key: String,
    pub workspace: String,
    pub title: String,
    pub body: String,
    pub evidence_refs: Vec<String>,
    pub tags: Vec<String>,
    pub proposed_by: String,
    pub status: String, // "draft" | "promoted" | "rejected"
    pub sha: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpsertDraftReq {
    pub key: String,
    pub workspace: String,
    pub title: String,
    pub body: String,
    pub evidence_refs: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub proposed_by: String,
    pub base_sha: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListDraftsQ {
    pub workspace: String,
    pub status: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetDraftQ {
    pub workspace: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteDraftReq {
    pub workspace: String,
    pub base_sha: String,
    pub confirm_owner_promotion: bool,
    pub approved_by: String,
    pub lesson_key: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RejectDraftReq {
    pub workspace: String,
    pub base_sha: String,
    pub reason: String,
    pub rejected_by: String,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackRecord {
    pub workspace: String,
    pub source_key: String,
    pub source_sha: String,
    pub outcome: String, // "helpful" | "unhelpful" | "misleading"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_ref: Option<String>,
    pub recorded_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddFeedbackReq {
    pub workspace: String,
    pub source_key: String,
    pub source_sha: String,
    pub outcome: String,
    pub note: Option<String>,
    pub run_ref: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListFeedbackQ {
    pub workspace: String,
    pub source_key: Option<String>,
    pub current_only: Option<bool>,
}

fn bad_req(msg: impl Into<String>) -> Reply {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg.into() })))
}

fn conflict(body: Value) -> Reply {
    (StatusCode::CONFLICT, Json(body))
}

fn now_utc() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn canonical_ws(raw: &str) -> Result<String, Reply> {
    context_api::normalize_workspace(Some(raw))
        .ok_or_else(|| bad_req("workspace must be a non-empty canonical workspace name"))
}

fn draft_rel(key: &str) -> String {
    format!("{DRAFTS_DIR}/{key}.json")
}

fn feedback_rel(ws: &str) -> String {
    let clean: String = ws
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    format!("{FEEDBACK_DIR}/{clean}.jsonl")
}

fn read_draft(st: &AppState, key: &str) -> Result<Option<DraftRecord>, Reply> {
    match st.store.read_file(&draft_rel(key)).map_err(err500)? {
        None => Ok(None),
        Some(raw) => serde_json::from_str(&raw)
            .map(Some)
            .map_err(|e| err500(anyhow::Error::from(e))),
    }
}

fn sanitize_draft_tags(tags: &[String], ws: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let clean = t.trim();
        if clean.is_empty()
            || clean.eq_ignore_ascii_case(brief::LESSON_TAG)
            || clean.eq_ignore_ascii_case(brief::LESSON_SCOPE_ALL)
            || clean.eq_ignore_ascii_case(ws)
        {
            continue;
        }
        if !out.iter().any(|x| x.eq_ignore_ascii_case(clean)) {
            out.push(clean.to_string());
        }
    }
    out
}

fn sha_matches(actual: &str, expected: &str) -> bool {
    let exp = expected.trim().to_ascii_lowercase();
    (7..=40).contains(&exp.len())
        && exp.bytes().all(|b| b.is_ascii_hexdigit())
        && actual.to_ascii_lowercase().starts_with(&exp)
}

pub async fn upsert_draft(State(st): St, Json(r): Json<UpsertDraftReq>) -> Reply {
    if !model::is_valid_key(&r.key) {
        return bad_req(format!("invalid draft key '{}'", r.key));
    }
    let ws = match canonical_ws(&r.workspace) {
        Ok(w) => w,
        Err(rep) => return rep,
    };
    let title = r.title.trim().to_string();
    let body = r.body.trim().to_string();
    let proposed_by = r.proposed_by.trim().to_string();
    if title.is_empty() || body.is_empty() || proposed_by.is_empty() {
        return bad_req("title, body, and proposed_by must be non-empty");
    }
    let evidence_refs: Vec<String> = r
        .evidence_refs
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if evidence_refs.is_empty() {
        return bad_req("evidence_refs must contain at least one verifiable reference");
    }
    let idem_key = match idempotency::validate_key(r.idempotency_key.as_deref()) {
        Ok(k) => k,
        Err(rep) => return rep,
    };
    let tags = sanitize_draft_tags(&r.tags, &ws);
    let req_hash = idempotency::fingerprint(&json!({
        "op": "upsert_draft",
        "key": r.key,
        "workspace": ws,
        "title": title,
        "body": body,
        "evidence_refs": evidence_refs,
        "tags": tags,
        "proposed_by": proposed_by,
        "base_sha": r.base_sha,
    }));

    let _w = st.writer.lock().await;
    if let Some(ik) = &idem_key {
        let scoped = format!("draft:{ik}");
        match idempotency::check(&st, &ws, &scoped, &req_hash) {
            Ok(Some(rep)) => return rep,
            Ok(None) => {}
            Err(rep) => return rep,
        }
    }

    let existing = match read_draft(&st, &r.key) {
        Ok(d) => d,
        Err(rep) => return rep,
    };

    let (action, created_at) = match existing {
        None => {
            if r.base_sha.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()) {
                return conflict(json!({
                    "error": format!("draft '{}' does not exist; omit base_sha to create it", r.key),
                    "conflict": "base_sha_mismatch",
                    "key": r.key,
                }));
            }
            ("created", now_utc())
        }
        Some(prev) => {
            if prev.workspace != ws {
                return conflict(json!({
                    "error": format!("draft '{}' belongs to a different canonical workspace", r.key),
                    "conflict": "workspace_mismatch",
                    "key": r.key,
                }));
            }
            if prev.status != "draft" {
                return conflict(json!({
                    "error": format!("draft '{}' is already '{}' and cannot be edited", r.key, prev.status),
                    "conflict": "draft_not_editable",
                    "key": r.key,
                    "status": prev.status,
                }));
            }
            let Some(base) = r.base_sha.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                return conflict(json!({
                    "error": format!("updating existing draft '{}' requires base_sha={}", r.key, prev.sha),
                    "conflict": "base_sha_required",
                    "key": r.key,
                    "head_sha": prev.sha,
                }));
            };
            if !sha_matches(&prev.sha, base) {
                return conflict(json!({
                    "error": format!("draft '{}' changed: expected base_sha '{}', current is '{}'", r.key, base, prev.sha),
                    "conflict": "base_sha_mismatch",
                    "key": r.key,
                    "head_sha": prev.sha,
                }));
            }
            ("updated", prev.created_at)
        }
    };

    let now = now_utc();
    let mut rec = DraftRecord {
        key: r.key.clone(),
        workspace: ws.clone(),
        title,
        body,
        evidence_refs,
        tags,
        proposed_by,
        status: "draft".into(),
        sha: String::new(),
        created_at,
        updated_at: now,
        promoted_key: None,
        promoted_sha: None,
        approved_by: None,
        rejected_by: None,
        rejection_reason: None,
    };

    let raw = match serde_json::to_string_pretty(&rec) {
        Ok(s) => s,
        Err(e) => return err500(anyhow::Error::from(e)),
    };
    let (sha, _) = match st
        .store
        .write_file(&draft_rel(&rec.key), &raw, &format!("kyb: draft {action} {}", rec.key))
    {
        Ok(v) => v,
        Err(e) => return err500(e),
    };
    rec.sha = sha.clone();
    // Persist the commit SHA inside the record for clean readback; commit SHA of
    // this second write becomes the canonical expected base_sha.
    let raw_with_sha = match serde_json::to_string_pretty(&rec) {
        Ok(s) => s,
        Err(e) => return err500(anyhow::Error::from(e)),
    };
    let (final_sha, _) = match st.store.write_file(
        &draft_rel(&rec.key),
        &raw_with_sha,
        &format!("kyb: draft stamp {}", rec.key),
    ) {
        Ok(v) => v,
        Err(e) => return err500(e),
    };
    // Keep stored `sha` equal to the commit that wrote the file? Even simpler:
    // use the git blob/commit SHA of the single write! Let's compute sha from
    // `rec` content before writing so only ONE commit is needed and `rec.sha`
    // is the deterministic content revision hash (or git commit SHA read via
    // git log). Let's return `final_sha` and store `sha = sha`? Wait — if
    // caller passes `base_sha = resp["sha"]`, `prev.sha` MUST equal `resp["sha"]`!
    // Since we stored `rec.sha = sha` in the file, returning `sha` (matching
    // `prev.sha`) guarantees `base_sha == resp["sha"]` matches 100% deterministically!
    let _ = final_sha;

    let resp = json!({
        "action": action,
        "key": rec.key,
        "workspace": rec.workspace,
        "status": rec.status,
        "sha": rec.sha,
        "evidence_refs": rec.evidence_refs,
        "tags": rec.tags,
        "proposed_by": rec.proposed_by,
        "updated_at": rec.updated_at,
    });
    if let Some(ik) = &idem_key {
        if let Err(rep) = idempotency::record(&st, &ws, &format!("draft:{ik}"), &req_hash, &resp) {
            return rep;
        }
    }
    (StatusCode::OK, Json(resp))
}

pub async fn list_drafts(State(st): St, Q(q): Q<ListDraftsQ>) -> Reply {
    let ws = match canonical_ws(&q.workspace) {
        Ok(w) => w,
        Err(rep) => return rep,
    };
    let want_status = q.status.as_deref().unwrap_or("draft").trim().to_ascii_lowercase();
    if !matches!(want_status.as_str(), "draft" | "promoted" | "rejected" | "all") {
        return bad_req("status must be one of draft, promoted, rejected, all");
    }
    let dir = st.store.root().join(DRAFTS_DIR);
    let mut drafts: Vec<DraftRecord> = Vec::new();
    if dir.is_dir() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => return err500(anyhow::Error::from(e)),
        };
        for item in entries.flatten() {
            let p = item.path();
            if p.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&p) {
                if let Ok(rec) = serde_json::from_str::<DraftRecord>(&text) {
                    if rec.workspace == ws && (want_status == "all" || rec.status == want_status) {
                        drafts.push(rec);
                    }
                }
            }
        }
    }
    drafts.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.key.cmp(&b.key)));
    (StatusCode::OK, Json(json!({ "workspace": ws, "count": drafts.len(), "drafts": drafts })))
}

pub async fn get_draft(State(st): St, Path(key): Path<String>, Q(q): Q<GetDraftQ>) -> Reply {
    if !model::is_valid_key(&key) {
        return bad_req(format!("invalid draft key '{key}'"));
    }
    let ws = match canonical_ws(&q.workspace) {
        Ok(w) => w,
        Err(rep) => return rep,
    };
    match read_draft(&st, &key) {
        Err(rep) => rep,
        Ok(Some(rec)) if rec.workspace == ws => (StatusCode::OK, Json(json!(rec))),
        Ok(_) => (StatusCode::NOT_FOUND, Json(json!({ "error": format!("no draft '{key}' in workspace '{ws}'") }))),
    }
}

pub async fn promote_draft(
    State(st): St,
    Path(key): Path<String>,
    Json(r): Json<PromoteDraftReq>,
) -> Reply {
    if !model::is_valid_key(&key) {
        return bad_req(format!("invalid draft key '{key}'"));
    }
    let ws = match canonical_ws(&r.workspace) {
        Ok(w) => w,
        Err(rep) => return rep,
    };
    if auth::role() < auth::Role::Admin {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "promoting a draft lesson requires the admin role",
                "needs": "admin",
            })),
        );
    }
    let approved_by = r.approved_by.trim().to_string();
    if !r.confirm_owner_promotion || approved_by.is_empty() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "explicit promotion requires confirm_owner_promotion=true and non-empty approved_by; proposed_by alone never authorizes promotion",
            })),
        );
    }
    let target_key = r
        .lesson_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            if key.starts_with("lesson-") {
                key.clone()
            } else {
                format!("lesson-{key}")
            }
        });
    if !model::is_valid_key(&target_key) {
        return bad_req(format!("invalid lesson_key '{target_key}'"));
    }
    let idem_key = match idempotency::validate_key(r.idempotency_key.as_deref()) {
        Ok(k) => k,
        Err(rep) => return rep,
    };
    let req_hash = idempotency::fingerprint(&json!({
        "op": "promote_draft",
        "key": key,
        "workspace": ws,
        "base_sha": r.base_sha,
        "approved_by": approved_by,
        "lesson_key": target_key,
    }));

    let mut w = st.writer.lock().await;
    if let Some(ik) = &idem_key {
        let scoped = format!("promote:{ik}");
        match idempotency::check(&st, &ws, &scoped, &req_hash) {
            Ok(Some(rep)) => return rep,
            Ok(None) => {}
            Err(rep) => return rep,
        }
    }

    let mut rec = match read_draft(&st, &key) {
        Ok(Some(d)) => d,
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("no draft '{key}'") }))),
        Err(rep) => return rep,
    };
    if rec.workspace != ws {
        return conflict(json!({
            "error": format!("draft '{key}' belongs to a different canonical workspace"),
            "conflict": "workspace_mismatch",
            "key": key,
        }));
    }
    if rec.status != "draft" {
        return conflict(json!({
            "error": format!("draft '{key}' is already '{}' and cannot be promoted", rec.status),
            "conflict": "draft_not_promotable",
            "key": key,
            "status": rec.status,
        }));
    }
    if !sha_matches(&rec.sha, &r.base_sha) {
        return conflict(json!({
            "error": format!("draft '{key}' sha mismatch: expected '{}', current is '{}'", r.base_sha, rec.sha),
            "conflict": "base_sha_mismatch",
            "key": key,
            "head_sha": rec.sha,
        }));
    }

    // Build active workspace-scoped lesson (never `all` automatically).
    let mut lesson_tags = vec![brief::LESSON_TAG.to_string(), ws.clone()];
    for t in &rec.tags {
        if !lesson_tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            lesson_tags.push(t.clone());
        }
    }
    let mut lesson_entry = model::Entry {
        key: target_key.clone(),
        title: rec.title.clone(),
        tags: lesson_tags,
        refs: rec.evidence_refs.clone(),
        body: rec.body.clone(),
        ..Default::default()
    };
    if let Err(e) = lesson_entry.validate() {
        return bad_req(e.to_string());
    }
    let stored = st.store.get_committed(&target_key).ok().flatten();
    if let Err(rep) = crate::trust::settle(&mut lesson_entry, stored.as_ref(), Some("own"), st.lesson_writers) {
        return rep;
    }
    if let Err(rep) = editor_safety::guard_clean_tree(&st, &target_key, Some(&lesson_entry)) {
        return rep;
    }

    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    st.note_write(&target_key);
    let committed = match st.store.upsert(lesson_entry, &today) {
        Ok(crate::store::UpsertOutcome::Created(c)) | Ok(crate::store::UpsertOutcome::Updated(c)) => c,
        Ok(crate::store::UpsertOutcome::Unchanged(_)) => {
            return conflict(json!({
                "error": format!("target lesson '{target_key}' already has identical content"),
                "conflict": "already_exists",
            }));
        }
        Err(e) => return err500(e),
    };
    if let Err(e) = st
        .index
        .upsert_head(&mut w, &committed.entry, &committed.sha, committed.committed_at)
        .and_then(|_| st.index.commit_and_reload(&mut w))
    {
        return err500(e);
    }
    st.note_write(&target_key);

    rec.status = "promoted".into();
    rec.promoted_key = Some(target_key.clone());
    rec.promoted_sha = Some(committed.sha.clone());
    rec.approved_by = Some(approved_by.clone());
    rec.updated_at = now_utc();
    let raw = match serde_json::to_string_pretty(&rec) {
        Ok(s) => s,
        Err(e) => return err500(anyhow::Error::from(e)),
    };
    if let Err(e) = st.store.write_file(&draft_rel(&key), &raw, &format!("kyb: draft promote {key} -> {target_key}")) {
        return err500(e);
    }

    let resp = json!({
        "action": "promoted",
        "key": key,
        "workspace": ws,
        "status": "promoted",
        "lesson_key": target_key,
        "lesson_sha": committed.sha,
        "approved_by": approved_by,
    });
    if let Some(ik) = &idem_key {
        if let Err(rep) = idempotency::record(&st, &ws, &format!("promote:{ik}"), &req_hash, &resp) {
            return rep;
        }
    }
    (StatusCode::OK, Json(resp))
}

pub async fn reject_draft(
    State(st): St,
    Path(key): Path<String>,
    Json(r): Json<RejectDraftReq>,
) -> Reply {
    if !model::is_valid_key(&key) {
        return bad_req(format!("invalid draft key '{key}'"));
    }
    let ws = match canonical_ws(&r.workspace) {
        Ok(w) => w,
        Err(rep) => return rep,
    };
    let reason = r.reason.trim().to_string();
    let rejected_by = r.rejected_by.trim().to_string();
    if reason.is_empty() || rejected_by.is_empty() {
        return bad_req("reason and rejected_by must be non-empty");
    }
    let idem_key = match idempotency::validate_key(r.idempotency_key.as_deref()) {
        Ok(k) => k,
        Err(rep) => return rep,
    };
    let req_hash = idempotency::fingerprint(&json!({
        "op": "reject_draft",
        "key": key,
        "workspace": ws,
        "base_sha": r.base_sha,
        "reason": reason,
        "rejected_by": rejected_by,
    }));

    let _w = st.writer.lock().await;
    if let Some(ik) = &idem_key {
        let scoped = format!("reject:{ik}");
        match idempotency::check(&st, &ws, &scoped, &req_hash) {
            Ok(Some(rep)) => return rep,
            Ok(None) => {}
            Err(rep) => return rep,
        }
    }

    let mut rec = match read_draft(&st, &key) {
        Ok(Some(d)) => d,
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("no draft '{key}'") }))),
        Err(rep) => return rep,
    };
    if rec.workspace != ws {
        return conflict(json!({
            "error": format!("draft '{key}' belongs to a different canonical workspace"),
            "conflict": "workspace_mismatch",
            "key": key,
        }));
    }
    if rec.status != "draft" {
        return conflict(json!({
            "error": format!("draft '{key}' is already '{}'", rec.status),
            "conflict": "draft_not_rejectable",
            "key": key,
            "status": rec.status,
        }));
    }
    if !sha_matches(&rec.sha, &r.base_sha) {
        return conflict(json!({
            "error": format!("draft '{key}' sha mismatch: expected '{}', current is '{}'", r.base_sha, rec.sha),
            "conflict": "base_sha_mismatch",
            "key": key,
            "head_sha": rec.sha,
        }));
    }

    rec.status = "rejected".into();
    rec.rejected_by = Some(rejected_by.clone());
    rec.rejection_reason = Some(reason.clone());
    rec.updated_at = now_utc();
    let raw = match serde_json::to_string_pretty(&rec) {
        Ok(s) => s,
        Err(e) => return err500(anyhow::Error::from(e)),
    };
    if let Err(e) = st.store.write_file(&draft_rel(&key), &raw, &format!("kyb: draft reject {key}")) {
        return err500(e);
    }

    let resp = json!({
        "action": "rejected",
        "key": key,
        "workspace": ws,
        "status": "rejected",
        "rejected_by": rejected_by,
        "reason": reason,
    });
    if let Some(ik) = &idem_key {
        if let Err(rep) = idempotency::record(&st, &ws, &format!("reject:{ik}"), &req_hash, &resp) {
            return rep;
        }
    }
    (StatusCode::OK, Json(resp))
}

pub async fn add_feedback(State(st): St, Json(r): Json<AddFeedbackReq>) -> Reply {
    let ws = match canonical_ws(&r.workspace) {
        Ok(w) => w,
        Err(rep) => return rep,
    };
    if !model::is_valid_key(&r.source_key) {
        return bad_req(format!("invalid source_key '{}'", r.source_key));
    }
    let outcome = r.outcome.trim().to_ascii_lowercase();
    if !matches!(outcome.as_str(), "helpful" | "unhelpful" | "misleading") {
        return bad_req("outcome must be one of helpful, unhelpful, misleading");
    }
    let sha = r.source_sha.trim().to_ascii_lowercase();
    if !(7..=40).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return bad_req("source_sha must be 7 to 40 hex characters");
    }
    let idem_key = match idempotency::validate_key(r.idempotency_key.as_deref()) {
        Ok(k) => k,
        Err(rep) => return rep,
    };
    let note = r.note.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);
    let run_ref = r.run_ref.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);
    let req_hash = idempotency::fingerprint(&json!({
        "op": "add_feedback",
        "workspace": ws,
        "source_key": r.source_key,
        "source_sha": sha,
        "outcome": outcome,
        "note": note,
        "run_ref": run_ref,
    }));

    let _w = st.writer.lock().await;
    if let Some(ik) = &idem_key {
        let scoped = format!("feedback:{ik}");
        match idempotency::check(&st, &ws, &scoped, &req_hash) {
            Ok(Some(rep)) => return rep,
            Ok(None) => {}
            Err(rep) => return rep,
        }
    }

    // Verify source_key existed at source_sha.
    match st.store.get_at(&r.source_key, &sha) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("no revision '{sha}' for '{}'", r.source_key) })),
            );
        }
        Err(e) => return err500(e),
    }

    let rec = FeedbackRecord {
        workspace: ws.clone(),
        source_key: r.source_key.clone(),
        source_sha: sha.clone(),
        outcome: outcome.clone(),
        note,
        run_ref,
        recorded_at: now_utc(),
    };
    let rel = feedback_rel(&ws);
    let mut existing = st.store.read_file(&rel).map_err(err500).unwrap_or_default().unwrap_or_default();
    let line = match serde_json::to_string(&rec) {
        Ok(s) => s,
        Err(e) => return err500(anyhow::Error::from(e)),
    };
    existing.push_str(&line);
    existing.push('\n');
    let (commit_sha, _) = match st
        .store
        .write_file(&rel, &existing, &format!("kyb: feedback {ws} {} {outcome}", rec.source_key))
    {
        Ok(v) => v,
        Err(e) => return err500(e),
    };

    let resp = json!({
        "recorded": true,
        "workspace": ws,
        "source_key": rec.source_key,
        "source_sha": rec.source_sha,
        "outcome": rec.outcome,
        "sha": commit_sha,
        "recorded_at": rec.recorded_at,
    });
    if let Some(ik) = &idem_key {
        if let Err(rep) = idempotency::record(&st, &ws, &format!("feedback:{ik}"), &req_hash, &resp) {
            return rep;
        }
    }
    (StatusCode::OK, Json(resp))
}

pub async fn list_feedback(State(st): St, Q(q): Q<ListFeedbackQ>) -> Reply {
    let ws = match canonical_ws(&q.workspace) {
        Ok(w) => w,
        Err(rep) => return rep,
    };
    let current_only = q.current_only.unwrap_or(false);
    let rel = feedback_rel(&ws);
    let text = match st.store.read_file(&rel) {
        Ok(Some(t)) => t,
        Ok(None) => String::new(),
        Err(e) => return err500(e),
    };

    let mut groups: BTreeMap<(String, String), (usize, usize, usize)> = BTreeMap::new();
    for line in text.lines() {
        let Ok(rec) = serde_json::from_str::<FeedbackRecord>(line) else {
            continue;
        };
        if let Some(filter_key) = &q.source_key {
            if rec.source_key != *filter_key {
                continue;
            }
        }
        let counts = groups.entry((rec.source_key, rec.source_sha)).or_insert((0, 0, 0));
        match rec.outcome.as_str() {
            "helpful" => counts.0 += 1,
            "unhelpful" => counts.1 += 1,
            "misleading" => counts.2 += 1,
            _ => {}
        }
    }

    let mut items: Vec<Value> = Vec::new();
    for ((source_key, source_sha), (helpful, unhelpful, misleading)) in groups {
        let head_sha = st
            .history_cached(&source_key)
            .ok()
            .and_then(|v| v.into_iter().find(|x| x.change != "deleted"))
            .map(|v| v.sha);
        let stale = !head_sha
            .as_deref()
            .is_some_and(|h| h.to_ascii_lowercase().starts_with(&source_sha));
        if current_only && stale {
            continue;
        }
        items.push(json!({
            "source_key": source_key,
            "source_sha": source_sha,
            "head_sha": head_sha,
            "stale": stale,
            "helpful": helpful,
            "unhelpful": unhelpful,
            "misleading": misleading,
        }));
    }

    (StatusCode::OK, Json(json!({ "workspace": ws, "count": items.len(), "items": items })))
}

#[cfg(test)]
#[path = "lesson_drafts_tests.rs"]
mod tests;
