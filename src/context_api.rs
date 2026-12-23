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
//! project: applicable active lessons (workspace + global) and relevant
//! knowledge facts (optionally ranked by `topic` and agent cues `role`,
//! `areas`, `stack`, `failure`), with verification status, matched reasons,
//! source revisions, zero duplicates, retired/withdrawn/superseded filtering,
//! and hard count/character caps.

use crate::brief;
use crate::context_cues::{self, Cues};
use crate::{index, model, verify, AppState, Reply, St, Q};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

const DEFAULT_LIMIT: usize = 6;
const MAX_LIMIT: usize = 20;
const MAX_LESSONS_CAP: usize = 50;
const DEFAULT_MAX_CHARS: usize = 2400;
const MIN_MAX_CHARS: usize = 400;
const MAX_MAX_CHARS: usize = 8000;
const SNIPPET_CHARS: usize = 240;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextQ {
    /// Project folder path or canonical workspace name. Empty/omitted returns
    /// no project-specific facts (fail-closed isolation).
    workspace: Option<String>,
    /// Optional current task or user prompt used to rank workspace facts.
    topic: Option<String>,
    /// Optional extra comma-separated tag filter (all must match).
    tag: Option<String>,
    /// Maximum number of knowledge facts (1-20, default 6).
    limit: Option<usize>,
    /// Hard character cap for the rendered `text` block (400-8000, default 2400).
    max_chars: Option<usize>,
    /// Optional agent role cue (e.g. `reviewer`, `builder`, `release`).
    role: Option<String>,
    /// Optional comma-separated subsystem/area cues (e.g. `auth,billing`).
    areas: Option<String>,
    /// Optional comma-separated tech stack cues (e.g. `rust,postgres`).
    stack: Option<String>,
    /// Optional failure or error cue used to boost relevant rules and facts.
    failure: Option<String>,
    /// Optional repository scope cue (e.g. `td_client` or `org/td_client`).
    /// Excludes entries explicitly tagged for a different `repo:<other>`.
    repo: Option<String>,
    /// Optional comma-separated repositories to exclude from results.
    exclude_repos: Option<String>,
    /// Optional hard cap on emitted lessons (0-50).
    max_lessons: Option<usize>,
}

struct LessonItem {
    key: String,
    title: String,
    scope: String,
    enforced_by: Vec<String>,
    sha: String,
    updated_at: String,
    at: Option<DateTime<Utc>>,
    repos: Vec<String>,
    cue_score: usize,
    matched_reasons: Vec<String>,
}

struct FactItem {
    hit: index::Hit,
    cue_score: usize,
    matched_reasons: Vec<String>,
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
    // a stranger's words are no context for work: they are read on purpose, marked, in a search
    Ok(st.index.search("", &opts)?.into_iter().filter(|h| h.is_head && h.origin.is_empty()).collect())
}

fn sort_lessons(items: &mut [LessonItem]) {
    items.sort_by(|a, b| {
        b.cue_score
            .cmp(&a.cue_score)
            .then_with(|| b.enforced_by.is_empty().cmp(&a.enforced_by.is_empty()).reverse())
            .then_with(|| b.at.cmp(&a.at))
            .then_with(|| a.key.cmp(&b.key))
    });
}

/// Leaves in `hits` those that have to do with one of `texts`.
fn only_on_topic(st: &AppState, texts: &[&str], hits: &mut Vec<index::Hit>, related: Option<f32>) -> anyhow::Result<()> {
    let mut keep = vec![false; hits.len()];
    for text in texts {
        let named = st.index.named(text, false, st.features.codes)?;
        let on_topic = st.index.on_topic(&st.index.asked_of(text, &[], &named, &Default::default()), hits, related)?;
        keep.iter_mut().zip(on_topic).for_each(|(keep, on)| *keep |= on);
    }
    let mut keep = keep.into_iter();
    hits.retain(|_| keep.next().unwrap_or(false));
    Ok(())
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
    let max_lessons = match q.max_lessons {
        None => None,
        Some(n) if n <= MAX_LESSONS_CAP => Some(n),
        Some(n) => {
            return bad_request(format!(
                "max_lessons: expected 0 to {MAX_LESSONS_CAP}, got {n}"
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
    let cues = Cues::from_params(
        q.role.as_deref(),
        q.areas.as_deref(),
        q.stack.as_deref(),
        q.failure.as_deref(),
        q.repo.as_deref(),
        q.exclude_repos.as_deref(),
        topic,
    );

    let mut knowledge: Vec<index::Hit> = match live_knowledge(&st) {
        Ok(k) => k
            .into_iter()
            .filter(|h| !context_cues::is_retired_or_superseded(h) && context_cues::admits_repo(&h.tags, &cues))
            .collect(),
        Err(e) => return crate::err500(e),
    };

    // 1. Applicable active lessons (workspace-scoped first, then global `all`).
    let mut ws_lessons: Vec<LessonItem> = Vec::new();
    let mut global_lessons: Vec<LessonItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for h in &knowledge {
        if let Some(scope) = brief::lesson_scope(&h.tags, workspace.as_deref()) {
            let base = if scope == brief::LESSON_SCOPE_ALL {
                vec!["scope:all".to_string()]
            } else {
                vec![format!("workspace:{scope}")]
            };
            let (cue_score, matched_reasons) = context_cues::score_hit(h, &cues, base);
            let enforced_by = st
                .store
                .get(&h.key)
                .ok()
                .flatten()
                .map(|e| e.enforced_by)
                .unwrap_or_default();
            let item = LessonItem {
                key: h.key.clone(),
                title: h.title.clone(),
                scope: scope.clone(),
                enforced_by,
                sha: h.sha.clone(),
                updated_at: h.updated_at.clone(),
                at: instant(&h.committed_at),
                repos: context_cues::entry_repos(&h.tags),
                cue_score,
                matched_reasons,
            };
            seen.insert(h.key.clone());
            if scope == brief::LESSON_SCOPE_ALL {
                global_lessons.push(item);
            } else {
                ws_lessons.push(item);
            }
        }
    }
    sort_lessons(&mut ws_lessons);
    sort_lessons(&mut global_lessons);

    // 2. Workspace-scoped knowledge facts (strictly empty when workspace is undefined).
    let mut selected: Vec<FactItem> = Vec::new();

    if let Some(ws) = workspace.as_deref() {
        let search_query = cues.search_query(topic);
        if !search_query.is_empty() {
            let mut search_tags = vec![ws.to_string()];
            search_tags.extend(extra_tags.iter().cloned());
            let opts = index::SearchOpts {
                tags: search_tags,
                limit: limit.max(12),
                kind: Some(model::KIND_KNOWLEDGE.into()),
                plain: st.features.plain,
                ..Default::default()
            };
            let named = st.index.named(&search_query, false, st.features.codes).unwrap_or_default();
            if let Ok(mut hits) = st.index.search_named(&search_query, &named, st.semantic.is_none(), &opts) {
                let _ = crate::hybrid(&st, (&search_query, &named), &opts, st.features, limit.max(12), &mut hits).await;
                let related = st.semantic.as_ref().and_then(|s| s.related);
                if let Err(e) = only_on_topic(&st, &[&search_query], &mut hits, related) {
                    return crate::err500(e);
                }
                for h in hits {
                    if h.is_head
                        && h.origin.is_empty()
                        && !is_lesson(&h.tags)
                        && !context_cues::is_retired_or_superseded(&h)
                        && context_cues::admits_repo(&h.tags, &cues)
                        && belongs_to_workspace(&h, ws)
                        && matches_extra_tags(&h, &extra_tags)
                        && seen.insert(h.key.clone())
                    {
                        let mut base = vec![format!("workspace:{ws}")];
                        if !topic.is_empty() {
                            base.push("topic".into());
                        }
                        for t in &extra_tags {
                            base.push(format!("tag:{}", t.to_ascii_lowercase()));
                        }
                        let (cue_score, matched_reasons) = context_cues::score_hit(&h, &cues, base);
                        selected.push(FactItem { hit: h, cue_score, matched_reasons });
                        if selected.len() >= limit {
                            break;
                        }
                    }
                }
            }
        }

        // Fill remaining slots with cue-ranked / freshest workspace-scoped entries.
        if selected.len() < limit {
            knowledge.retain(|h| {
                !is_lesson(&h.tags)
                    && belongs_to_workspace(h, ws)
                    && matches_extra_tags(h, &extra_tags)
                    && !seen.contains(&h.key)
            });
            // asked about a topic, an entry does not answer it by being new or of the same repo
            if !topic.is_empty() {
                let texts: Vec<&str> = [Some(topic), cues.failure.as_deref()].into_iter().flatten().collect();
                if let Err(e) = only_on_topic(&st, &texts, &mut knowledge, None) {
                    return crate::err500(e);
                }
            }
            let mut ws_entries: Vec<FactItem> = knowledge
                .into_iter()
                .map(|h| {
                    let mut base = vec![format!("workspace:{ws}")];
                    for t in &extra_tags {
                        base.push(format!("tag:{}", t.to_ascii_lowercase()));
                    }
                    let (cue_score, mut matched_reasons) = context_cues::score_hit(&h, &cues, base);
                    if cue_score == 0 {
                        matched_reasons.push("recent".into());
                    }
                    FactItem { hit: h, cue_score, matched_reasons }
                })
                .collect();
            ws_entries.sort_by(|a, b| {
                b.cue_score
                    .cmp(&a.cue_score)
                    .then_with(|| instant(&b.hit.committed_at).cmp(&instant(&a.hit.committed_at)))
                    .then_with(|| a.hit.key.cmp(&b.hit.key))
            });
            for item in ws_entries {
                if seen.insert(item.hit.key.clone()) {
                    selected.push(item);
                    if selected.len() >= limit {
                        break;
                    }
                }
            }
        }
    }

    // 3. Render bounded text and structured JSON.
    // Priority order when project facts exist:
    //   1) workspace-scoped lessons (capped to at most 1/3 of max_chars and max_lessons),
    //   2) project knowledge facts (guaranteed budget, never starved by global lessons),
    //   3) global (`all`) lessons using remaining max_chars and max_lessons.
    let mut lesson_json: Vec<Value> = Vec::new();
    let mut fact_json: Vec<Value> = Vec::new();
    let mut sources: Vec<String> = Vec::new();
    let mut source_revisions: BTreeMap<String, String> = BTreeMap::new();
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

    // 3a. Workspace-specific lessons first (bounded by char cap and max_lessons).
    if !ws_lessons.is_empty() {
        let ws_lesson_cap = if selected.is_empty() {
            max_chars
        } else {
            (used_chars + (max_chars / 3).max(240)).min(max_chars)
        };
        let mut added_header = false;
        for l in &ws_lessons {
            if max_lessons.is_some_and(|cap| lesson_json.len() >= cap) {
                truncated = true;
                break;
            }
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
            source_revisions.insert(l.key.clone(), l.sha.clone());
            lesson_json.push(json!({
                "key": l.key,
                "title": l.title,
                "scope": l.scope,
                "enforced": !l.enforced_by.is_empty(),
                "sha": l.sha,
                "updated_at": l.updated_at,
                "repos": l.repos,
                "matched_reasons": l.matched_reasons,
            }));
        }
    }

    // 3b. Project knowledge facts next — never starved by global `all` lessons.
    if !selected.is_empty() {
        let mut added_header = false;
        for item in &selected {
            let h = &item.hit;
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
            source_revisions.insert(h.key.clone(), h.sha.clone());
            fact_json.push(json!({
                "key": h.key,
                "title": h.title,
                "snippet": snip,
                "tags": h.tags,
                "sha": h.sha,
                "updated_at": h.updated_at,
                "verification": vlabel,
                "repos": context_cues::entry_repos(&h.tags),
                "matched_reasons": item.matched_reasons,
            }));
        }
    }

    // 3c. Global (`all`) lessons fill remaining character and lesson budget.
    if !global_lessons.is_empty() {
        let mut added_header = false;
        for l in &global_lessons {
            if max_lessons.is_some_and(|cap| lesson_json.len() >= cap) {
                truncated = true;
                break;
            }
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
            source_revisions.insert(l.key.clone(), l.sha.clone());
            lesson_json.push(json!({
                "key": l.key,
                "title": l.title,
                "scope": l.scope,
                "enforced": !l.enforced_by.is_empty(),
                "sha": l.sha,
                "updated_at": l.updated_at,
                "repos": l.repos,
                "matched_reasons": l.matched_reasons,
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
            "cues": cues.to_json(),
            "lessons": lesson_json,
            "facts": fact_json,
            "sources": sources,
            "source_revisions": source_revisions,
            "truncated": truncated,
            "max_chars": max_chars,
            "text": text,
        })),
    )
}

#[cfg(test)]
#[path = "context_api_tests.rs"]
mod tests;
