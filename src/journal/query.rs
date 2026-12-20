/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A search query: free words for full-text search, qualifiers that filter, and the branch
//! scope (see `scope`): by default only what the current checkout's history holds.

use serde_json::Value;

/// Free words go to full-text search; qualifiers file:, agent:, after:, session:, type:
/// filter; scope:all lifts the branch scope.
#[derive(Default, Debug)]
pub struct Query {
    pub words: Vec<String>,
    pub file: Option<String>,
    pub agent: Option<String>,
    pub after: Option<i64>,
    pub session: Option<String>,
    pub kind: Option<String>,
    /// every branch's events, merged or not
    pub all: bool,
}

/// What the current checkout sees, from the temp tables `scope::prepare` fills: its own
/// events, sessions whose commits its history holds, and main-line events up to its HEAD.
/// Without a prepared scope (no HEAD, or a connection nobody prepared) everything is seen,
/// and so is an event that recorded no worktree: nothing ties it to one line of work.
pub const SCOPE_SQL: &str = "(NOT EXISTS (SELECT 1 FROM temp.journal_scope)
  OR COALESCE(e.worktree, '') = ''
  OR (e.worktree = (SELECT worktree FROM temp.journal_scope) AND COALESCE(e.branch, '') = (SELECT branch FROM temp.journal_scope)
      AND ((SELECT branch FROM temp.journal_scope) != '' OR e.head IN (SELECT sha FROM temp.journal_reach)))
  OR EXISTS (SELECT 1 FROM temp.journal_merged m WHERE m.session = e.session AND e.seq BETWEEN m.first AND m.last
             AND (m.worktree = '' OR COALESCE(e.worktree, '') = m.worktree)
             AND (m.branch IS NULL OR COALESCE(e.branch, '') = m.branch))
  OR (e.type = 'commit' AND e.head IN (SELECT sha FROM temp.journal_reach))
  OR (COALESCE(e.branch, '') = (SELECT main FROM temp.journal_scope) AND e.head IN (SELECT sha FROM temp.journal_reach)
      AND NOT COALESCE((SELECT e.head = fork AND e.at > born FROM temp.journal_scope), 0)))";

/// The table a read of one session's events goes to: what this checkout sees, or with
/// `scope:all` every event.
pub fn events_table(all: bool) -> &'static str {
    if all {
        "events"
    } else {
        "visible_events"
    }
}

pub fn tokens(q: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = q.trim_start();
    while !rest.is_empty() {
        let end = if let Some(stripped) = rest.strip_prefix('"') {
            stripped.find('"').map(|i| i + 2).unwrap_or(rest.len())
        } else {
            rest.find(char::is_whitespace).unwrap_or(rest.len())
        };
        out.push(rest[..end].to_string());
        rest = rest[end..].trim_start();
    }
    out
}

fn age_secs(v: &str) -> Option<i64> {
    let unit = v.chars().last()?;
    let n: i64 = v[..v.len() - unit.len_utf8()].parse().ok().filter(|n: &i64| *n >= 0)?;
    n.checked_mul(match unit {
        'h' => 3600,
        'd' => 86400,
        'w' => 604800,
        _ => return None,
    })
}

/// `2026-01-01` as the second it starts, UTC.
fn date_secs(v: &str) -> Option<i64> {
    Some(chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0)?.and_utc().timestamp())
}

pub fn parse_query(q: &str, now: i64) -> Query {
    let mut out = Query::default();
    for tok in tokens(q) {
        let (key, val) = tok.split_once(':').unwrap_or((tok.as_str(), ""));
        match (key, val.is_empty()) {
            ("file", false) => out.file = Some(val.to_string()),
            ("agent", false) => out.agent = Some(val.to_string()),
            ("session", false) => out.session = Some(val.to_string()),
            ("type", false) => out.kind = Some(val.to_string()),
            ("after", false) if age_secs(val).is_some() => out.after = age_secs(val).map(|s| now.saturating_sub(s)),
            // or a date, from its start (UTC)
            ("after", false) if date_secs(val).is_some() => out.after = date_secs(val),
            ("scope", false) if val == "all" => out.all = true,
            _ => out.words.push(tok),
        }
    }
    out
}

/// `%` and `_` are ordinary characters in file names and session ids, not wildcards.
pub(super) fn like_literal(s: &str) -> String {
    s.replace('\\', r"\\").replace('%', r"\%").replace('_', r"\_")
}

impl Query {
    /// SQL conditions on `e` (events) with their arguments.
    pub fn filters(&self) -> (String, Vec<rusqlite::types::Value>) {
        use rusqlite::types::Value as V;
        let mut w = vec![];
        let mut a: Vec<V> = vec![];
        if let Some(f) = &self.file {
            // the same encoding as the stored JSON list, so non-ASCII paths match
            let enc = Value::from(f.as_str()).to_string();
            w.push(r"e.files LIKE ? ESCAPE '\'");
            a.push(V::Text(format!("%{}%", like_literal(&enc[1..enc.len() - 1]))));
        }
        if let Some(v) = &self.agent {
            w.push("e.agent = ?");
            a.push(V::Text(v.clone()));
        }
        if let Some(v) = &self.session {
            w.push(r"e.session LIKE ? ESCAPE '\'");
            a.push(V::Text(format!("{}%", like_literal(v))));
        }
        if let Some(v) = &self.kind {
            w.push("e.type = ?");
            a.push(V::Text(v.clone()));
        }
        if let Some(v) = self.after {
            w.push("e.at >= ?");
            a.push(V::Integer(v));
        }
        if !self.all {
            w.push(SCOPE_SQL);
        }
        (w.iter().map(|c| format!(" AND {c}")).collect(), a)
    }

    /// Each word as a prefix term, a "quoted phrase" as a phrase, OR-ed; None when no word.
    pub fn fts(&self) -> Option<String> {
        let terms: Vec<String> = self
            .words
            .iter()
            .filter_map(|t| {
                let body = t.trim_matches('"').replace('"', "");
                if body.is_empty() {
                    None
                } else if t.starts_with('"') {
                    Some(format!("\"{body}\""))
                } else {
                    Some(format!("\"{body}\"*"))
                }
            })
            .collect();
        (!terms.is_empty()).then(|| terms.join(" OR "))
    }
}
