/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Cue parsing, retired/superseded lifecycle filtering, and match scoring for
//! `GET /context`.

use crate::{confident_lint, index};
use serde_json::{json, Value};

const MAX_CUE_ITEMS: usize = 12;
const MAX_FAILURE_TOKENS: usize = 8;

#[derive(Debug, Default, Clone)]
pub struct Cues {
    pub role: Option<String>,
    pub areas: Vec<String>,
    pub stack: Vec<String>,
    pub failure: Option<String>,
    failure_tokens: Vec<String>,
    topic_tokens: Vec<String>,
}

fn split_csv(raw: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(s) = raw else { return out };
    for part in s.split(',') {
        let clean = part.trim().to_ascii_lowercase();
        if !clean.is_empty() && !out.contains(&clean) {
            out.push(clean);
            if out.len() >= MAX_CUE_ITEMS {
                break;
            }
        }
    }
    out
}

fn extract_tokens(raw: &str, cap: usize) -> Vec<String> {
    let mut out = Vec::new();
    for tok in raw.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
        let t = tok.trim().to_ascii_lowercase();
        if t.len() >= 3 && !out.contains(&t) {
            out.push(t);
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

impl Cues {
    pub fn from_params(
        role: Option<&str>,
        areas: Option<&str>,
        stack: Option<&str>,
        failure: Option<&str>,
        topic: &str,
    ) -> Self {
        let role = role
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let areas = split_csv(areas);
        let stack = split_csv(stack);
        let failure = failure
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let failure_tokens = failure
            .as_deref()
            .map(|f| extract_tokens(f, MAX_FAILURE_TOKENS))
            .unwrap_or_default();
        let topic_tokens = extract_tokens(topic, MAX_FAILURE_TOKENS);
        Self {
            role,
            areas,
            stack,
            failure,
            failure_tokens,
            topic_tokens,
        }
    }

    /// Build a combined search query for workspace-scoped hybrid retrieval.
    /// Keeps `topic` first so task intent dominates when present.
    pub fn search_query(&self, topic: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !topic.is_empty() {
            parts.push(topic.to_string());
        }
        if let Some(f) = &self.failure {
            parts.push(f.clone());
        }
        parts.extend(self.areas.iter().cloned());
        parts.extend(self.stack.iter().cloned());
        if let Some(r) = &self.role {
            parts.push(r.clone());
        }
        parts.join(" ")
    }

    pub fn to_json(&self) -> Value {
        json!({
            "role": self.role,
            "areas": self.areas,
            "stack": self.stack,
            "failure": self.failure,
        })
    }
}

/// True when an entry is retired, withdrawn, merged, or superseded and must
/// stay out of active operational context (while remaining searchable via
/// `/search?history=true` and `/search?as_of=...`).
pub fn is_retired_or_superseded(h: &index::Hit) -> bool {
    let has_retired_tag = h.tags.iter().any(|t| {
        t.eq_ignore_ascii_case(confident_lint::RETIRED_TAG)
            || t.eq_ignore_ascii_case("retired")
            || t.eq_ignore_ascii_case("withdrawn")
            || t.eq_ignore_ascii_case("superseded")
    });
    if has_retired_tag {
        return true;
    }
    let title = h.title.trim().to_ascii_lowercase();
    title.starts_with("[withdrawn]")
        || title.starts_with("[merged into ")
        || title.starts_with("[superseded]")
}

fn contains_term(haystack: &str, term: &str) -> bool {
    if term.is_empty() {
        return false;
    }
    haystack.contains(term)
}

fn score_term(tags: &[String], title_lc: &str, body_lc: &str, term: &str) -> usize {
    if tags.iter().any(|t| t.eq_ignore_ascii_case(term)) {
        return 3;
    }
    if contains_term(title_lc, term) {
        return 2;
    }
    if contains_term(body_lc, term) {
        return 1;
    }
    0
}

fn push_unique(reasons: &mut Vec<String>, r: String) {
    if !reasons.contains(&r) {
        reasons.push(r);
    }
}

/// Score a hit against optional agent cues and return `(score, matched_reasons)`.
/// `base_reasons` captures structural match reasons (e.g. `workspace:<ws>`, `scope:all`, `topic`).
pub fn score_hit(
    h: &index::Hit,
    cues: &Cues,
    mut reasons: Vec<String>,
) -> (usize, Vec<String>) {
    let title_lc = h.title.to_ascii_lowercase();
    let body_lc = h.body.to_ascii_lowercase();
    let mut score = 0usize;

    if let Some(role) = &cues.role {
        let s = score_term(&h.tags, &title_lc, &body_lc, role);
        if s > 0 {
            score += s;
            push_unique(&mut reasons, format!("role:{role}"));
        }
    }
    for area in &cues.areas {
        let s = score_term(&h.tags, &title_lc, &body_lc, area);
        if s > 0 {
            score += s;
            push_unique(&mut reasons, format!("area:{area}"));
        }
    }
    for tech in &cues.stack {
        let s = score_term(&h.tags, &title_lc, &body_lc, tech);
        if s > 0 {
            score += s;
            push_unique(&mut reasons, format!("stack:{tech}"));
        }
    }
    if !cues.failure_tokens.is_empty() {
        let mut fail_hits = 0usize;
        for tok in &cues.failure_tokens {
            let s = score_term(&h.tags, &title_lc, &body_lc, tok);
            if s > 0 {
                score += s + 1; // failure cues carry slightly higher operational urgency
                fail_hits += 1;
            }
        }
        if fail_hits > 0 {
            push_unique(&mut reasons, "failure".into());
        }
    }
    if !cues.topic_tokens.is_empty() && !reasons.iter().any(|r| r == "topic") {
        let matched = cues
            .topic_tokens
            .iter()
            .any(|tok| score_term(&h.tags, &title_lc, &body_lc, tok) > 0);
        if matched {
            score += 1;
            push_unique(&mut reasons, "topic".into());
        }
    }

    (score, reasons)
}
