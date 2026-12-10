/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! `GET /confident/lint`, behind `kyb confident lint`: the lessons that cannot
//! reach an agent, and the retired ones that still do.
//!
//! A lesson reaches a brief through a scope tag - `all`, or the folder name of a
//! project. A scope that names no project agents work in hides the lesson from
//! every brief, and nothing else would say so. A retired lesson that kept its
//! `lesson` tag is the opposite failure: withdrawn, and still shown as binding
//! in every brief and every `confident check`. A lesson marked enforced by an
//! entry that is not there is the third: brief calls it enforced, and nothing is.

use crate::brief::{lesson_scope, LESSON_TAG};
use crate::{model, AppState, Reply, St};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeSet;

/// The tag a lesson carries once it is folded into another or withdrawn.
pub const RETIRED_TAG: &str = "lesson-retired";

#[derive(Debug, Serialize, PartialEq)]
pub struct Finding {
    pub key: String,
    pub title: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Report {
    /// Every project a write has come from, by the first part of its
    /// `Kyb-Workspace` trailer: the names a scope tag can match.
    pub workspaces: Vec<String>,
    pub lessons: usize,
    /// Lessons no brief shows: no `all`, and no tag naming a known project.
    pub unreachable: Vec<Finding>,
    /// Retired lessons still tagged `lesson`, so brief and check still show them.
    pub retired_visible: Vec<Finding>,
    /// How many lessons name what enforces them; the rest are advice.
    pub enforced: usize,
    /// Lessons whose `enforced_by` names an entry that is not there: the hook
    /// or check was never written down, or its entry was retracted. Brief
    /// still marks such a lesson enforced, so nobody looks at it again.
    pub enforcement_missing: Vec<Unenforced>,
    pub ok: bool,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Unenforced {
    pub key: String,
    pub title: String,
    /// The keys in `enforced_by` that name no live entry.
    pub missing: Vec<String>,
}

/// The project a `Kyb-Workspace` trailer names: `kyb/ui` is project `kyb`.
pub fn project_of(workspace: &str) -> Option<String> {
    let first = workspace.trim().split('/').next()?.trim();
    (!first.is_empty()).then(|| first.to_ascii_lowercase())
}

/// The lint itself, over the live entries and the projects writes came from.
pub fn lint(heads: &[model::Entry], workspaces: &BTreeSet<String>) -> Report {
    let has = |tags: &[String], want: &str| tags.iter().any(|t| t.eq_ignore_ascii_case(want));
    let finding = |e: &model::Entry| Finding {
        key: e.key.clone(),
        title: e.title.clone(),
        tags: e.tags.clone(),
    };
    let lessons: Vec<&model::Entry> = heads
        .iter()
        .filter(|e| e.kind == model::KIND_KNOWLEDGE && has(&e.tags, LESSON_TAG))
        .collect();
    let mut unreachable = Vec::new();
    let mut retired_visible = Vec::new();
    for e in &lessons {
        if has(&e.tags, RETIRED_TAG) {
            retired_visible.push(finding(e));
            continue;
        }
        let shown = lesson_scope(&e.tags, None).is_some()
            || workspaces
                .iter()
                .any(|w| lesson_scope(&e.tags, Some(w)).is_some());
        if !shown {
            unreachable.push(finding(e));
        }
    }
    let live: BTreeSet<&str> = heads.iter().map(|e| e.key.as_str()).collect();
    let enforced = lessons.iter().filter(|e| !e.enforced_by.is_empty()).count();
    let enforcement_missing: Vec<Unenforced> = lessons
        .iter()
        .filter_map(|e| {
            let missing: Vec<String> = e
                .enforced_by
                .iter()
                .filter(|k| !live.contains(k.as_str()))
                .cloned()
                .collect();
            (!missing.is_empty()).then(|| Unenforced {
                key: e.key.clone(),
                title: e.title.clone(),
                missing,
            })
        })
        .collect();
    let ok = unreachable.is_empty() && retired_visible.is_empty() && enforcement_missing.is_empty();
    Report {
        workspaces: workspaces.iter().cloned().collect(),
        lessons: lessons.len(),
        unreachable,
        retired_visible,
        enforced,
        enforcement_missing,
        ok,
    }
}

/// `GET /confident/lint`. Always 200: the report is the answer, and `ok` says
/// whether it found anything.
pub async fn handler(State(st): St) -> Reply {
    let heads = match st.store.list_head() {
        Ok(h) => h,
        Err(e) => return crate::err500(e),
    };
    let workspaces = match projects(&st) {
        Ok(w) => w,
        Err(e) => return crate::err500(e),
    };
    (StatusCode::OK, Json(json!(lint(&heads, &workspaces))))
}

/// Every project a write has come from: the names a scope tag can match.
pub fn projects(st: &AppState) -> anyhow::Result<BTreeSet<String>> {
    let history = st.history_index()?;
    Ok(history
        .keys()
        .flat_map(|k| history.versions(k))
        .filter_map(|v| v.by.and_then(|b| project_of(&b.workspace)))
        .collect())
}

#[cfg(test)]
#[path = "confident_lint_tests.rs"]
mod tests;
