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
use super::git::Repo;
use super::index::files_of;
use super::link::Span;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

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

/// Events of one session in order, optionally a range of event numbers. The answer stops
/// before SHOW_CHARS and says where, so a long session is read in ranges.
/// The event numbers of `session` this checkout sees.
pub fn seen(db: &Connection, session: &str) -> Result<HashSet<i64>> {
    let mut st = db.prepare("SELECT seq FROM visible_events WHERE session = ?1")?;
    let rows = st.query_map([session], |r| r.get::<_, i64>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// `seen` holds the event numbers this checkout sees (None: every event, `--all`).
pub fn show(repo: &Repo, session: &str, start: i64, end: Option<i64>, seen: Option<&HashSet<i64>>) -> Vec<Value> {
    let mut out = vec![];
    let mut used = 0;
    for (sha, ev) in repo.events(&Repo::ref_for(session)) {
        let seq = ev["seq"].as_i64().unwrap_or(0);
        if seq < start || end.is_some_and(|e| seq > e) || seen.is_some_and(|s| !s.contains(&seq)) {
            continue;
        }
        let mut item = json!({"seq": seq, "type": ev["type"], "agent": ev["agent"], "at": when(ev["at"].as_i64().unwrap_or(0)),
                          "event": &sha[..12.min(sha.len())], "data": ev["data"]});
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
            out.push(json!({"truncated": true, "next_start": seq}));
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

/// Shorter lines (`}`, `return x;`) are too common to name one edit.
const MIN_LINE_CHARS: usize = 12;

/// What an edit wrote, from its recorded input: the new text of Claude, Qwen and Codex edit
/// tools, never the text it replaced. An input cut at the limit is no longer JSON; then the
/// whole input stands in.
fn written(input: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(input) else { return input.to_string() };
    let mut out = String::new();
    // an edit's new text minus the lines it only kept as context
    // (lines compared whole, indentation included, and counted: a duplicated line or one that
    // only moved in or out is new)
    let mut added = |new: &str, old: &str| {
        let mut kept: HashMap<&str, usize> = HashMap::new();
        for l in old.lines() {
            *kept.entry(l).or_default() += 1;
        }
        for l in new.lines() {
            match kept.get_mut(l) {
                Some(n) if *n > 0 => *n -= 1,
                _ => {
                    out.push_str(l);
                    out.push('\n');
                }
            }
        }
    };
    for e in std::iter::once(&v).chain(v["edits"].as_array().into_iter().flatten()) {
        for (new, old) in [("new_string", "old_string"), ("new_str", "old_str"), ("content", ""), ("new_source", "")] {
            if let Some(s) = e[new].as_str() {
                added(s, e[old].as_str().unwrap_or(""));
            }
        }
    }
    // a Codex patch: the added lines
    let patch = v["input"].as_str().or(v["patch"].as_str()).or(v.as_str()).unwrap_or("");
    for l in patch.lines().filter_map(|l| l.strip_prefix('+')) {
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// What `by_text` found: the session, the events to show, and whether they are shown
/// although out of this checkout's view (the blamed commit carries their linked commit).
type Found = (String, Vec<Span>, bool);

fn read_event(repo: &Repo, sha: &str) -> Value {
    serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default()
}

/// The newest edit of `path` that wrote the blamed line's text, as its session and its turn
/// up to the edit; with `within`, only an edit one of those sessions' spans covers. An edit
/// this checkout does not see counts only when its own linked commit is carried by the
/// blamed `commit` (a squash nobody mapped yet), and then that commit's spans are shown: a
/// line main also has must not lead to an unmerged branch's session. `all` sees everything.
fn by_text(
    repo: &Repo,
    db: &Connection,
    all: bool,
    commit: &str,
    blame: &str,
    path: &str,
    within: &[(String, Vec<Span>)],
) -> Option<Found> {
    let text = blame.lines().find_map(|l| l.strip_prefix('\t'))?.trim();
    if text.chars().count() < MIN_LINE_CHARS {
        return None;
    }
    // tool input is stored as JSON text, where quotes and backslashes are escaped
    let escaped = serde_json::to_string(text).ok()?;
    let escaped = &escaped[1..escaped.len() - 1];
    let file = serde_json::to_string(path).ok()?;
    let mut st = db
        .prepare(
            r"SELECT commit_sha, session, seq, COALESCE(worktree, ''), COALESCE(branch, ''),
                     commit_sha IN (SELECT commit_sha FROM visible_events)
              FROM events WHERE type = 'edit' AND files LIKE ?3 ESCAPE '\' AND (instr(text, ?1) > 0 OR instr(text, ?2) > 0)
              ORDER BY at DESC",
        )
        .ok()?;
    let like = format!("%{}%", super::index::like_literal(&file));
    type Row = (String, String, i64, String, String, bool);
    let rows: Vec<Row> = st
        .query_map(params![text, escaped, like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .ok()?
        .filter_map(|r| r.ok())
        .collect();
    let inside = |r: &Row| within.is_empty() || within.iter().any(|(w, sp)| *w == r.1 && sp.iter().any(|x| x.covers(r.2, &r.3, &r.4)));
    for r in rows.iter().filter(|r| inside(r)) {
        // the text must be in what the edit wrote, not only in the text it replaced or its output
        let ev = read_event(repo, &r.0);
        let w = written(ev["data"]["input"].as_str().unwrap_or(""));
        if !(ev["data"]["files"].as_array().is_some_and(|f| f.iter().any(|x| x == path)) && (w.contains(text) || w.contains(escaped))) {
            continue;
        }
        if all || r.5 {
            let t = super::query::events_table(all);
            let start: i64 = db
                .query_row(
                    &format!("SELECT COALESCE(MAX(seq), ?2) FROM {t} WHERE session = ?1 AND type = 'prompt' AND seq <= ?2"),
                    params![r.1, r.2],
                    |x| x.get(0),
                )
                .ok()?;
            return Some((r.1.clone(), vec![Span { first: start, last: r.2, worktree: r.3.clone(), branch: Some(r.4.clone()) }], false));
        }
        // out of view: only through a linked commit of its own that `commit` carries
        if let Some(spans) = carried_link(repo, db, commit, r) {
            return Some((r.1.clone(), spans, true));
        }
    }
    None
}

/// The spans of a commit event of the edit's session that covers the edit and whose commit
/// `commit` carries.
fn carried_link(repo: &Repo, db: &Connection, commit: &str, r: &(String, String, i64, String, String, bool)) -> Option<Vec<Span>> {
    let mut st = db.prepare("SELECT commit_sha, head FROM events WHERE session = ?1 AND type = 'commit' AND seq > ?2 ORDER BY seq").ok()?;
    let links: Vec<(String, String)> =
        st.query_map(params![r.1, r.2], |x| Ok((x.get(0)?, x.get(1)?))).ok()?.filter_map(|x| x.ok()).collect();
    links.into_iter().find_map(|(sha, head)| {
        let spans = Span::all(&read_event(repo, &sha)["data"]);
        (spans.iter().any(|s| s.covers(r.2, &r.3, &r.4)) && super::merge::carries(repo, commit, &head)).then_some(spans)
    })
}

/// Whether a journal event (from git) is one of `spans`.
fn covered(spans: &[Span], e: &Value) -> bool {
    e["seq"]
        .as_i64()
        .is_some_and(|q| spans.iter().any(|s| s.covers(q, e["worktree"].as_str().unwrap_or(""), e["branch"].as_str().unwrap_or(""))))
}

/// Which of a merge note's sessions made the blamed line: the one whose edit wrote its text,
/// else the first whose linked spans edited the file.
fn of_merge(
    repo: &Repo,
    db: &Connection,
    all_scope: bool,
    commit: &str,
    blame: &str,
    path: &str,
    all: &[Value],
) -> Option<(String, Vec<Span>)> {
    let ranges: Vec<(String, Vec<Span>)> =
        all.iter().filter_map(|s| Some((s["session"].as_str()?.to_string(), Span::all(s)))).filter(|(_, sp)| !sp.is_empty()).collect();
    if let Some((s, _, _)) = by_text(repo, db, all_scope, commit, blame, path, &ranges) {
        if let Some(r) = ranges.iter().find(|r| r.0 == s) {
            return Some(r.clone());
        }
    }
    ranges.into_iter().find(|(s, spans)| {
        repo.events(&Repo::ref_for(s)).into_iter().any(|(_, e)| {
            e["type"] == "edit" && covered(spans, &e) && e["data"]["files"].as_array().is_some_and(|f| f.iter().any(|x| x == path))
        })
    })
}

/// Line -> commit (git blame) -> note -> the session events that produced it; without a
/// note, the edit that wrote the line's text. Only events this checkout sees.
pub fn why(repo: &Repo, path: &str, line: u32) -> Value {
    match super::index::open(repo) {
        Ok(db) => why_in(repo, &db, path, line, false),
        Err(e) => json!({"error": format!("{e:#}")}),
    }
}

/// `why` on an open index; with `all`, every branch's events.
pub fn why_in(repo: &Repo, db: &Connection, path: &str, line: u32, all: bool) -> Value {
    let blame = repo.git(&["blame", "-L", &format!("{line},{line}"), "--porcelain", "--", path]);
    let Some(commit) = blame.split_whitespace().next() else {
        return json!({"error": format!("cannot blame {path}:{line}")});
    };
    let mut out = json!({"file": path, "line": line, "commit": commit,
                         "subject": repo.git(&["log", "-1", "--format=%s", commit]).trim(), "session": null});
    let note = repo.read_note(commit);
    // events the blamed commit itself carries are shown even when this checkout's scope does
    // not reach their session's branch
    let mut carried = false;
    let (session, spans) = if note.is_empty() {
        // no link on this commit: a squash or rebase on the server made a new one. The edit
        // that wrote the line still holds its text.
        let Some((session, spans, via)) = by_text(repo, db, all, commit, &blame, path, &[]) else { return out };
        out["matched_by"] = Value::from("line text");
        carried = via;
        (session, spans)
    } else {
        let n: Value = serde_json::from_str(&note).unwrap_or(Value::Null);
        let spans = Span::all(&n);
        let Some(session) = n["session"].as_str().filter(|_| !spans.is_empty()) else {
            out["note"] = Value::from(note);
            return out;
        };
        let all_scope = all;
        match n["sessions"].as_array().filter(|s| s.len() > 1) {
            Some(every) => {
                out["sessions"] = every.iter().map(|s| s["session"].clone()).collect();
                of_merge(repo, db, all_scope, commit, &blame, path, every).unwrap_or((session.to_string(), spans))
            }
            None => (session.to_string(), spans),
        }
    };
    let session = session.as_str();
    out["session"] = Value::from(session);
    // the whole linked range from git, not show's first page: a long output early in the
    // range must not hide the prompts and edits after it
    // a scope that cannot be read shows nothing rather than everything
    let seen = if all || carried { None } else { Some(seen(db, session).unwrap_or_default()) };
    let visible = |e: &Value| seen.as_ref().is_none_or(|s| e["seq"].as_i64().is_some_and(|q| s.contains(&q)));
    let evs: Vec<Value> =
        repo.events(&Repo::ref_for(session)).into_iter().map(|(_, e)| e).filter(|e| covered(&spans, e) && visible(e)).collect();
    out["prompts"] = evs.iter().filter(|e| e["type"] == "prompt").map(|e| Value::from(clip(&e["data"]["prompt"], 500))).collect();
    out["edits"] = evs
        .iter()
        .filter(|e| e["type"] == "edit" && e["data"]["files"].as_array().is_some_and(|f| f.iter().any(|x| x == path)))
        .map(|e| json!({"seq": e["seq"], "tool": e["data"]["tool"], "files": e["data"]["files"]}))
        .collect();
    out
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
                 holds about a system (value now, old value as a dated history line), `kyb confident learn` \
                 for what the owner taught, `kyb incident` for what broke. Never copy secrets."
    }))
}
