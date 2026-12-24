/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Read commands shared by the CLI and the MCP server; every one returns plain JSON.

use super::capture::clip;
use super::fit;
use super::git::Repo;
use super::index::files_of;
pub use super::why::{why, why_in};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::HashSet;

const SHOW_CHARS: usize = 40000;
const DIGEST_ERRORS: usize = 8;

pub fn when(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

fn strings(db: &Connection, sql: &str, session: &str) -> Result<Vec<String>> {
    let mut st = db.prepare(sql)?;
    let rows = st.query_map([session], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn edited(db: &Connection, t: &str, session: &str) -> Result<Vec<String>> {
    let mut files: Vec<String> = strings(db, &format!("SELECT files FROM {t} WHERE session = ?1 AND type = 'edit'"), session)?
        .iter()
        .flat_map(|f| files_of(f))
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// The latest sessions: first prompt, files edited, commits made.
pub fn recent(db: &Connection, limit: usize) -> Result<Vec<Value>> {
    let sessions: Vec<(String, i64, i64, i64)> = {
        // only what this checkout's history holds (see scope)
        let mut st = db.prepare(&format!(
            "SELECT e.session, MIN(e.at), MAX(e.at), COUNT(*) FROM events e WHERE {} GROUP BY e.session ORDER BY MAX(e.at) DESC LIMIT ?1",
            super::query::SCOPE_SQL
        ))?;
        let rows = st.query_map([limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut out = vec![];
    for (session, from, to, n) in sessions {
        // the session's details within the same scope as the list
        let first = strings(db, "SELECT text FROM visible_events WHERE session = ?1 AND type = 'prompt' ORDER BY seq LIMIT 1", &session)?;
        let commits = strings(db, "SELECT text FROM visible_events WHERE session = ?1 AND type = 'commit' ORDER BY seq", &session)?;
        let mut files = edited(db, "visible_events", &session)?;
        files.truncate(30);
        out.push(json!({"session": session, "from": when(from), "to": when(to), "events": n,
                        "first_prompt": first.first().map(|p| clip(&Value::from(p.as_str()), 300)).unwrap_or_default(),
                        "commits": commits, "files_edited": files}));
    }
    Ok(out)
}

/// The event numbers of `session` this checkout sees.
pub fn seen(db: &Connection, session: &str) -> Result<HashSet<i64>> {
    let mut st = db.prepare("SELECT seq FROM visible_events WHERE session = ?1")?;
    let rows = st.query_map([session], |r| r.get::<_, i64>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Events of one session in order, optionally a range of event numbers. Of several events
/// what tools were given and gave back is cut (fit.rs), unless `full`. The answer stops before
/// SHOW_CHARS and says where, so a long session is read in ranges. `seen` holds the event
/// numbers this checkout sees (None: every event, `--all`), `words` what was last searched for.
pub fn show(
    repo: &Repo,
    session: &str,
    (start, end): (i64, Option<i64>),
    seen: Option<&HashSet<i64>>,
    full: bool,
    words: &[String],
) -> Vec<Value> {
    let mut out = vec![];
    let mut used = 0;
    let events = repo.events(&Repo::ref_for(session));
    // the walk stops at the first event it cannot read: what lies behind it is missing, and
    // the answer says so rather than passing a tail off as the whole session
    if let Some(first) = events.first().and_then(|(_, ev)| ev["seq"].as_i64()).filter(|n| *n > 1 && *n > start) {
        out.push(json!({"incomplete": true, "error": format!("events before #{first} of this session cannot be read")}));
    }
    let mut items = vec![];
    for (sha, mut ev) in events {
        let seq = ev["seq"].as_i64().unwrap_or(0);
        if seq < start || end.is_some_and(|e| seq > e) || seen.is_some_and(|s| !s.contains(&seq)) {
            continue;
        }
        items.push(json!({"seq": seq, "type": ev["type"], "agent": ev["agent"], "at": when(ev["at"].as_i64().unwrap_or(0)),
                          "event": &sha[..12.min(sha.len())], "data": ev["data"].take()}));
    }
    if !full && items.len() > 1 {
        fit::fit(&mut items, fit::RANGE_CHARS, words);
    }
    for mut item in items {
        if item.to_string().len() > SHOW_CHARS {
            // one event alone over the limit (a huge pasted prompt): its long strings are cut
            if let Some(m) = item["data"].as_object_mut() {
                for v in m.values_mut().filter(|v| v.as_str().is_some_and(|s| s.len() > SHOW_CHARS / 4)) {
                    *v = Value::from(clip(v, SHOW_CHARS / 4));
                }
            }
            if item.to_string().len() > SHOW_CHARS {
                // still over (nested structures, wide characters): the data as cut JSON text
                let text = Value::from(item["data"].to_string());
                item["data"] = Value::from(clip(&text, SHOW_CHARS / 8));
            }
            item["clipped"] = Value::from(true);
        }
        let size = item.to_string().len();
        if used + size > SHOW_CHARS && !out.is_empty() {
            out.push(json!({"truncated": true, "next_start": item["seq"]}));
            break;
        }
        used += size;
        out.push(item);
    }
    out
}

/// A path given relative to the caller's directory, as a path from the repository root.
pub fn repo_path(repo: &Repo, path: &str, cwd: &std::path::Path) -> String {
    let p = cwd.join(path);
    let p = p.canonicalize().unwrap_or(p);
    let top = repo.top.canonicalize().unwrap_or_else(|_| repo.top.clone());
    p.strip_prefix(&top).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| path.to_string())
}

fn error_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| {
            let low = l.to_lowercase();
            ["error", "failed", "panic", "traceback", "exception"].iter().any(|w| low.contains(w))
        })
        .map(|l| clip(&Value::from(l.trim()), 200))
        .take(3)
        .collect()
}

/// What a session did, condensed for the step from this checkout's journal to the shared base:
/// its requests, final reply, commits, files and the errors it ran into. The agent decides
/// what of it is a verified fact worth keeping; the journal never writes to KYB itself.
pub fn digest(db: &Connection, session: &str, all: bool) -> Result<Value> {
    let t = super::query::events_table(all);
    let span: (Option<i64>, Option<i64>, i64) =
        db.query_row(&format!("SELECT MIN(at), MAX(at), COUNT(*) FROM {t} WHERE session = ?1"), [session], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if span.2 == 0 {
        return Ok(json!({"error": format!("no session {session} in this checkout's scope")}));
    }
    let prompts: Vec<String> = strings(db, &format!("SELECT text FROM {t} WHERE session = ?1 AND type = 'prompt' ORDER BY seq"), session)?
        .iter()
        .map(|p| clip(&Value::from(p.as_str()), 500))
        .collect();
    let reply = strings(db, &format!("SELECT text FROM {t} WHERE session = ?1 AND type = 'reply' ORDER BY seq DESC LIMIT 1"), session)?;
    let commits = strings(db, &format!("SELECT text FROM {t} WHERE session = ?1 AND type = 'commit' ORDER BY seq"), session)?;
    let mut errors = vec![];
    let mut st = db.prepare(&format!("SELECT seq, text FROM {t} WHERE session = ?1 AND type IN ('tool', 'edit') ORDER BY seq"))?;
    for row in st.query_map(params![session], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (seq, text) = row?;
        let lines = error_lines(&text);
        if !lines.is_empty() && errors.len() < DIGEST_ERRORS {
            errors.push(json!({"seq": seq, "lines": lines}));
        }
    }
    Ok(json!({
        "session": session, "from": when(span.0.unwrap_or(0)), "to": when(span.1.unwrap_or(0)), "events": span.2,
        "requests": prompts, "final_reply": reply.first().map(|r| clip(&Value::from(r.as_str()), 2000)).unwrap_or_default(),
        "commits": commits, "files_edited": edited(db, t, session)?, "errors_seen": errors,
        "keep": "Facts worth keeping beyond this checkout go to KYB once verified: `kyb add` for what \
                 holds about a system (the value now, and why it changed), `kyb confident learn` \
                 for what the owner taught, `kyb incident` for what broke. Never copy secrets."
    }))
}
