/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! `GET /context`, behind `kyb context`, the `kyb_context` MCP tool, and the
//! opt-in `kyb-context-hook` (`UserPromptSubmit`).
//!
//! Returns a short, bounded, workspace-isolated context block for the active
//! project: applicable lessons (workspace + global) and relevant knowledge
//! facts (optionally ranked by the current task `topic`), with verification
//! status, explicit sources, zero duplicates, and a hard character cap.

use crate::brief::{self, LessonRow};
use crate::{index, model, verify, AppState, Reply, St, Q};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;

const DEFAULT_LIMIT: usize = 6;
const MAX_LIMIT: usize = 20;
const DEFAULT_MAX_CHARS: usize = 2400;
const MIN_MAX_CHARS: usize = 400;
const MAX_MAX_CHARS: usize = 8000;
const SNIPPET_CHARS: usize = 240;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextQ {
    /// Project folder path or workspace name. Empty/omitted returns no
    /// project-specific facts (fail-closed isolation).
    workspace: Option<String>,
    /// Optional current task or user prompt used to rank workspace facts.
    topic: Option<String>,
    /// Optional extra comma-separated tag filter (all must match).
    tag: Option<String>,
    /// Maximum number of knowledge facts (1-20, default 6).
    limit: Option<usize>,
    /// Hard character cap for the rendered `text` block (400-8000, default 2400).
    max_chars: Option<usize>,
}

fn bad_request(msg: String) -> Reply {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg })))
}

/// Normalize a workspace path or label into a clean project basename.
/// Returns `None` for empty, root, or traversal paths so callers never leak
/// cross-project facts when the workspace is undefined.
pub fn normalize_workspace(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    let segment = trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if segment.is_empty() || segment == "." || segment == ".." {
        return None;
    }
    Some(segment.to_ascii_lowercase())
}

fn is_lesson(tags: &[String]) -> bool {
    tags.iter().any(|t| t.eq_ignore_ascii_case(brief::LESSON_TAG))
}

fn belongs_to_workspace(h: &index::Hit, ws: &str) -> bool {
    if h.tags.iter().any(|t| t.eq_ignore_ascii_case(ws)) {
        return true;
    }
    let key = h.key.to_ascii_lowercase();
    key == ws || key.starts_with(&format!("{ws}-"))
}

fn matches_extra_tags(h: &index::Hit, extra: &[String]) -> bool {
    extra.iter().all(|want| h.tags.iter().any(|t| t.eq_ignore_ascii_case(want)))
}

fn instant(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim()).ok().map(|t| t.with_timezone(&Utc))
}

fn snippet_of(body: &str) -> String {
    let compact: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= SNIPPET_CHARS {
        return compact;
    }
    let head: String = compact.chars().take(SNIPPET_CHARS.saturating_sub(3)).collect();
    format!("{}...", head.trim_end())
}

fn live_knowledge(st: &AppState) -> anyhow::Result<Vec<index::Hit>> {
    let limit = st.index.reader.searcher().num_docs().max(1) as usize;
    let opts = index::SearchOpts {
        limit,
        kind: Some(model::KIND_KNOWLEDGE.into()),
        ..Default::default()
    };
    Ok(st.index.search("", &opts)?.into_iter().filter(|h| h.is_head).collect())
}

pub async fn context(State(st): St, Q(q): Q<ContextQ>) -> Reply {
    let limit = match q.limit {
        None => DEFAULT_LIMIT,
        Some(n) if (1..=MAX_LIMIT).contains(&n) => n,
        Some(n) => return bad_request(format!("limit: expected 1 to {MAX_LIMIT}, got {n}")),
    };
    let max_chars = match q.max_chars {
        None => DEFAULT_MAX_CHARS,
        Some(n) if (MIN_MAX_CHARS..=MAX_MAX_CHARS).contains(&n) => n,
        Some(n) => {
            return bad_request(format!(
                "max_chars: expected {MIN_MAX_CHARS} to {MAX_MAX_CHARS}, got {n}"
            ))
        }
    };
    let workspace = normalize_workspace(q.workspace.as_deref());
    let topic = q.topic.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");
    let extra_tags: Vec<String> = q
        .tag
        .as_deref()
        .map(|t| t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();

    let knowledge = match live_knowledge(&st) {
        Ok(k) => k,
        Err(e) => return crate::err500(e),
    };

    // 1. Applicable lessons (workspace-scoped first, then global `all`).
    let mut lessons: Vec<LessonRow> = knowledge
        .iter()
        .filter_map(|h| {
            brief::lesson_scope(&h.tags, workspace.as_deref()).map(|scope| LessonRow {
                key: h.key.clone(),
                title: h.title.clone(),
                scope,
                enforced_by: st
                    .store
                    .get(&h.key)
                    .ok()
                    .flatten()
                    .map(|e| e.enforced_by)
                    .unwrap_or_default(),
                at: instant(&h.committed_at),
            })
        })
        .collect();
    brief::sort_lessons(&mut lessons);

    // 2. Workspace-scoped knowledge facts (strictly empty when workspace is undefined).
    let mut selected: Vec<index::Hit> = Vec::new();
    let mut seen: HashSet<String> = lessons.iter().map(|l| l.key.clone()).collect();

    if let Some(ws) = workspace.as_deref() {
        // When a topic is given, rank workspace entries with hybrid search first.
        if !topic.is_empty() {
            let mut search_tags = vec![ws.to_string()];
            search_tags.extend(extra_tags.iter().cloned());
            let opts = index::SearchOpts {
                tags: search_tags,
                limit: limit.max(12),
                kind: Some(model::KIND_KNOWLEDGE.into()),
                ..Default::default()
            };
            if let Ok(mut hits) = st.index.search(topic, &opts) {
                let _ = crate::hybrid(&st, topic, &opts, limit.max(12), &mut hits).await;
                for h in hits {
                    if h.is_head
                        && !is_lesson(&h.tags)
                        && belongs_to_workspace(&h, ws)
                        && matches_extra_tags(&h, &extra_tags)
                        && seen.insert(h.key.clone())
                    {
                        selected.push(h);
                        if selected.len() >= limit {
                            break;
                        }
                    }
                }
            }
        }

        // Fill remaining slots with freshest workspace-scoped entries (covers key-prefix
        // entries and topic-less startup calls while preserving strict workspace isolation).
        if selected.len() < limit {
            let mut ws_entries: Vec<index::Hit> = knowledge
                .into_iter()
                .filter(|h| {
                    !is_lesson(&h.tags)
                        && belongs_to_workspace(h, ws)
                        && matches_extra_tags(h, &extra_tags)
                        && !seen.contains(&h.key)
                })
                .collect();
            ws_entries.sort_by(|a, b| {
                instant(&b.committed_at).cmp(&instant(&a.committed_at)).then(a.key.cmp(&b.key))
            });
            for h in ws_entries {
                if seen.insert(h.key.clone()) {
                    selected.push(h);
                    if selected.len() >= limit {
                        break;
                    }
                }
            }
        }
    }

    // 3. Build structured items with verification receipts and render bounded text.
    // Priority order when project facts exist:
    //   1) workspace-scoped lessons (capped to at most 1/3 of max_chars so they
    //      cannot starve project knowledge),
    //   2) project knowledge facts (guaranteed budget, never starved by fleet-wide
    //      global lessons),
    //   3) global (`all`) lessons using whatever character budget remains.
    let (ws_lessons, global_lessons): (Vec<&LessonRow>, Vec<&LessonRow>) =
        lessons.iter().partition(|l| l.scope != "all");

    let mut lesson_json: Vec<Value> = Vec::new();
    let mut fact_json: Vec<Value> = Vec::new();
    let mut sources: Vec<String> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut truncated = false;

    let header = match workspace.as_deref() {
        Some(ws) => format!("KYB context for {ws} (read-only context; not a to-do list):"),
        None => "KYB context (workspace undefined — project facts omitted; read-only context):".into(),
    };
    lines.push(header);
    let mut used_chars = lines[0].len();

    let push_line_under =
        |line: String, cap: usize, lines: &mut Vec<String>, used: &mut usize, trunc: &mut bool| -> bool {
            let needed = line.len() + 1;
            if *used + needed > cap {
                *trunc = true;
                return false;
            }
            *used += needed;
            lines.push(line);
            true
        };

    // 3a. Workspace-specific lessons first (bounded when facts exist).
    if !ws_lessons.is_empty() {
        let ws_lesson_cap = if selected.is_empty() {
            max_chars
        } else {
            (used_chars + (max_chars / 3).max(240)).min(max_chars)
        };
        let mut added_header = false;
        for l in &ws_lessons {
            let badge = if l.enforced_by.is_empty() { "" } else { " [enforced]" };
            let line = format!("  - [{}] ({}){} {}", l.key, l.scope, badge, l.title);
            if !added_header {
                if !push_line_under("Workspace rules:".into(), ws_lesson_cap, &mut lines, &mut used_chars, &mut truncated) {
                    break;
                }
                added_header = true;
            }
            if !push_line_under(line, ws_lesson_cap, &mut lines, &mut used_chars, &mut truncated) {
                break;
            }
            sources.push(l.key.clone());
            lesson_json.push(json!({
                "key": l.key,
                "title": l.title,
                "scope": l.scope,
                "enforced": !l.enforced_by.is_empty(),
            }));
        }
    }

    // 3b. Project knowledge facts next — never starved by global `all` lessons.
    if !selected.is_empty() {
        let mut added_header = false;
        for h in &selected {
            let rec = verify::receipt(&st, &h.key);
            let vstat = verify::status(rec.as_ref(), &h.sha);
            let vlabel = vstat["status"].as_str().unwrap_or("unchecked");
            let snip = snippet_of(&h.body);
            let line = format!("  - [{}] ({}) {}: {}", h.key, vlabel, h.title, snip);
            if !added_header {
                if !push_line_under("Project knowledge:".into(), max_chars, &mut lines, &mut used_chars, &mut truncated) {
                    break;
                }
                added_header = true;
            }
            if !push_line_under(line, max_chars, &mut lines, &mut used_chars, &mut truncated) {
                break;
            }
            sources.push(h.key.clone());
            fact_json.push(json!({
                "key": h.key,
                "title": h.title,
                "snippet": snip,
                "tags": h.tags,
                "sha": h.sha,
                "updated_at": h.updated_at,
                "verification": vlabel,
            }));
        }
    }

    // 3c. Global (`all`) lessons fill any remaining character budget.
    if !global_lessons.is_empty() {
        let mut added_header = false;
        for l in &global_lessons {
            let badge = if l.enforced_by.is_empty() { "" } else { " [enforced]" };
            let line = format!("  - [{}] ({}){} {}", l.key, l.scope, badge, l.title);
            if !added_header {
                if !push_line_under("Rules/lessons:".into(), max_chars, &mut lines, &mut used_chars, &mut truncated) {
                    break;
                }
                added_header = true;
            }
            if !push_line_under(line, max_chars, &mut lines, &mut used_chars, &mut truncated) {
                break;
            }
            sources.push(l.key.clone());
            lesson_json.push(json!({
                "key": l.key,
                "title": l.title,
                "scope": l.scope,
                "enforced": !l.enforced_by.is_empty(),
            }));
        }
    }

    let text = if sources.is_empty() {
        String::new()
    } else {
        if truncated {
            let note = "(truncated to max_chars; use `kyb get <key>` or `kyb query` for details)";
            if used_chars + note.len() + 1 <= max_chars {
                lines.push(note.into());
            }
        }
        lines.join("\n")
    };

    (
        StatusCode::OK,
        Json(json!({
            "workspace": workspace.unwrap_or_default(),
            "topic": topic,
            "isolated": true,
            "lessons": lesson_json,
            "facts": fact_json,
            "sources": sources,
            "truncated": truncated,
            "max_chars": max_chars,
            "text": text,
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_tests::call;
    use crate::{auth, build_app, build_state_with, config};
    use axum::http::StatusCode;

    fn test_app() -> (tempfile::TempDir, axum::Router) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config::Config {
            data_dir: dir.path().join("data"),
            index_dir: dir.path().join("index"),
            audit_path: dir.path().join("audit.jsonl"),
            model_dir: dir.path().join("no-model"),
            addr: "127.0.0.1:0".into(),
        };
        let state = build_state_with(&cfg, auth::Auth::off()).unwrap();
        (dir, build_app(state))
    }

    #[test]
    fn normalize_workspace_handles_paths_and_rejects_traversal() {
        assert_eq!(normalize_workspace(Some("/Users/dev/work/orders-api/")), Some("orders-api".into()));
        assert_eq!(normalize_workspace(Some("  Billing-Svc ")), Some("billing-svc".into()));
        assert_eq!(normalize_workspace(Some("")), None);
        assert_eq!(normalize_workspace(Some("/")), None);
        assert_eq!(normalize_workspace(Some("..")), None);
        assert_eq!(normalize_workspace(None), None);
    }

    #[tokio::test]
    async fn context_isolates_workspaces_respects_undefined_and_reports_verification() {
        let (_dir, app) = test_app();
        // Project A knowledge + verification
        let (st, v) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": "alpha-db-port",
                "title": "Alpha database port",
                "body": "Alpha Postgres runs on port 5544 with TLS required.",
                "tags": ["proj-alpha", "db"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let (st, _) = call(
            &app,
            "POST",
            "/verify",
            Some(json!({"key": "alpha-db-port", "how": "checked pg_isready -p 5544"})),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Project B knowledge
        let (st, _) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": "beta-cache-host",
                "title": "Beta Redis host",
                "body": "Beta Redis runs on host-beta-01 port 6380.",
                "tags": ["proj-beta", "redis"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Global lesson + Project A lesson
        let (st, _) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": "lesson-global-rule",
                "title": "Never deploy prod without asking",
                "body": "Always confirm before prod deploy.",
                "tags": ["lesson", "all"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 1. Request context for proj-alpha with topic
        let (st, body) = call(&app, "GET", "/context?workspace=/tmp/work/proj-alpha&topic=postgres%20port", None).await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert_eq!(body["workspace"], "proj-alpha");
        let facts = body["facts"].as_array().unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0]["key"], "alpha-db-port");
        assert_eq!(facts[0]["verification"], "verified");
        assert!(!body["text"].as_str().unwrap().contains("beta-cache-host"));

        // 2. Request context with undefined workspace -> 0 project facts, only global lesson
        let (st, undef) = call(&app, "GET", "/context?workspace=", None).await;
        assert_eq!(st, StatusCode::OK, "{undef}");
        assert_eq!(undef["workspace"], "");
        assert_eq!(undef["facts"].as_array().unwrap().len(), 0);
        assert_eq!(undef["lessons"].as_array().unwrap().len(), 1);
        assert!(!undef["text"].as_str().unwrap().contains("alpha-db-port"));
        assert!(!undef["text"].as_str().unwrap().contains("beta-cache-host"));

        // 3. Edit alpha-db-port -> verification becomes stale in /context
        let (st, _) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": "alpha-db-port",
                "title": "Alpha database port",
                "body": "Alpha Postgres moved to port 5545.",
                "tags": ["proj-alpha", "db"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, after) = call(&app, "GET", "/context?workspace=proj-alpha", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(after["facts"][0]["verification"], "stale");
    }

    #[tokio::test]
    async fn many_global_lessons_never_starve_project_facts() {
        let (_dir, app) = test_app();
        // Seed 30 long global lessons (>3500 chars total, exceeding default 2400 max_chars).
        for i in 0..30 {
            let (st, _) = call(
                &app,
                "POST",
                "/knowledge",
                Some(json!({
                    "key": format!("lesson-global-rule-{i:02}"),
                    "title": format!("Global standing guidance rule number {i:02} covering fleet release discipline and safety"),
                    "body": "Standing rule body for every workspace.",
                    "tags": ["lesson", "all"]
                })),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
        }
        // Workspace-scoped lesson + target project fact + unrelated project fact.
        let (st, _) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": "lesson-proj-alpha-only",
                "title": "Proj-alpha specific rule",
                "body": "Applies only to proj-alpha.",
                "tags": ["lesson", "proj-alpha"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": "proj-alpha-radar",
                "title": "Proj-alpha radar scanner",
                "body": "Radar scanner runs hourly and writes digest reports to the queue.",
                "tags": ["proj-alpha", "radar"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = call(
            &app,
            "POST",
            "/knowledge",
            Some(json!({
                "key": "proj-beta-radar",
                "title": "Proj-beta radar scanner",
                "body": "Unrelated project beta entry.",
                "tags": ["proj-beta", "radar"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, body) = call(
            &app,
            "GET",
            "/context?workspace=proj-alpha&topic=radar%20scanner&limit=6&max_chars=2400",
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{body}");
        let facts = body["facts"].as_array().unwrap();
        assert_eq!(facts.len(), 1, "project fact must not be starved by global lessons: {body}");
        assert_eq!(facts[0]["key"], "proj-alpha-radar");
        let lessons = body["lessons"].as_array().unwrap();
        assert!(lessons.iter().any(|l| l["key"] == "lesson-proj-alpha-only"), "{lessons:?}");
        let text = body["text"].as_str().unwrap();
        assert!(text.len() <= 2400, "text exceeded max_chars: {}", text.len());
        assert!(text.contains("proj-alpha-radar"));
        assert!(!text.contains("proj-beta-radar"), "cross-project leak");
        assert_eq!(body["truncated"], json!(true));
    }
}
