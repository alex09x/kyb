/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! SQLite index at `<git-common-dir>/kyb/index.sqlite`. It is a cache: `rebuild` recreates it
//! from the journal refs, so losing it loses nothing.
//!
//! Every event is cut into overlapping chunks and the chunks are what full-text search and the
//! vectors rank. A long tool output used to be one long document, and BM25's length
//! normalisation buried a fact that occurs once inside it; a chunk is short whatever the
//! event. Chunks keep only byte offsets into the event's text, never a second copy of it.

use super::git::{set_mode, Repo};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::time::Duration;

/// Chunk length and overlap, in characters.
pub const CHUNK_CHARS: usize = 1200;
const OVERLAP_CHARS: usize = 150;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events (
  commit_sha TEXT PRIMARY KEY, session TEXT NOT NULL, seq INTEGER NOT NULL, type TEXT NOT NULL,
  agent TEXT, at INTEGER NOT NULL, head TEXT, branch TEXT, files TEXT NOT NULL DEFAULT '[]',
  text TEXT NOT NULL DEFAULT '', worktree TEXT, cold INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS events_session ON events(session, seq);
CREATE INDEX IF NOT EXISTS events_at ON events(at);
-- AUTOINCREMENT: a chunk id is never reused, even after a rebuild, so an embedding computed
-- outside a transaction can never be stored against another chunk's text
CREATE TABLE IF NOT EXISTS chunks (
  id INTEGER PRIMARY KEY AUTOINCREMENT, event INTEGER NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS chunks_event ON chunks(event);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(text, files, content='', contentless_delete=1,
  tokenize='unicode61 remove_diacritics 2');
CREATE TABLE IF NOT EXISTS vectors (chunk INTEGER PRIMARY KEY, vec BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

pub fn connect(repo: &Repo) -> Result<Connection> {
    let path = repo.kyb_dir()?.join("index.sqlite");
    let db = Connection::open(&path)?;
    set_mode(&path, 0o600)?;
    db.busy_timeout(Duration::from_secs(10))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.execute_batch(SCHEMA)?;
    Ok(db)
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// The searchable text of an event: what was asked, answered, run and seen.
pub fn event_text(ev: &Value) -> String {
    let d = &ev["data"];
    ["prompt", "reply", "tool", "command", "summary", "input", "output"]
        .iter()
        .filter_map(|k| text_of(&d[*k]))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn files_json(ev: &Value) -> String {
    match &ev["data"]["files"] {
        Value::Array(a) => Value::Array(a.clone()).to_string(),
        _ => "[]".into(),
    }
}

/// The stored file list.
pub fn files_of(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

/// Byte ranges of overlapping chunks, on character boundaries.
pub fn chunks(text: &str) -> Vec<(usize, usize)> {
    let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len())).collect();
    let n = bounds.len() - 1; // characters
    if n <= CHUNK_CHARS {
        return vec![(0, text.len())];
    }
    let mut out = vec![];
    let mut start = 0;
    loop {
        let end = (start + CHUNK_CHARS).min(n);
        out.push((bounds[start], bounds[end]));
        if end == n {
            break;
        }
        start = end - OVERLAP_CHARS;
    }
    out
}

/// Index one event (a second add of the same commit is a no-op).
pub fn add(db: &Connection, commit: &str, ev: &Value) -> Result<()> {
    let text = event_text(ev);
    let files = files_json(ev);
    // a savepoint, not a transaction: rebuild calls this inside its own
    db.execute_batch("SAVEPOINT add_event")?;
    let r = insert(db, commit, ev, &text, &files);
    match r {
        Ok(()) => db.execute_batch("RELEASE add_event")?,
        Err(e) => {
            let _ = db.execute_batch("ROLLBACK TO add_event; RELEASE add_event");
            return Err(e);
        }
    }
    Ok(())
}

fn insert(tx: &Connection, commit: &str, ev: &Value, text: &str, files: &str) -> Result<()> {
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO events(commit_sha, session, seq, type, agent, at, head, branch, files, text, worktree)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            commit,
            ev["session"].as_str().unwrap_or(""),
            ev["seq"].as_i64().unwrap_or(0),
            ev["type"].as_str().unwrap_or(""),
            ev["agent"].as_str(),
            ev["at"].as_i64().unwrap_or(0),
            ev["head"].as_str(),
            ev["branch"].as_str(),
            files,
            text,
            ev["worktree"].as_str(),
        ],
    )?;
    if inserted == 1 {
        let rowid = tx.last_insert_rowid();
        let file_words = files_of(files).join(" ");
        for (i, (s, e)) in chunks(text).into_iter().enumerate() {
            tx.execute("INSERT INTO chunks(event, start, end) VALUES (?1, ?2, ?3)", params![rowid, s as i64, e as i64])?;
            let id = tx.last_insert_rowid();
            // the file names ride on the first chunk only, so a file: search finds the event once
            let f = if i == 0 { file_words.as_str() } else { "" };
            tx.execute("INSERT INTO chunks_fts(rowid, text, files) VALUES (?1, ?2, ?3)", params![id, &text[s..e], f])?;
        }
    }
    Ok(())
}

fn behind_marker(repo: &Repo) -> Option<std::path::PathBuf> {
    repo.kyb_dir().ok().map(|d| d.join("index-behind"))
}

/// An index write failed after its event reached git: the next catch-up checks every event.
pub fn mark_behind(repo: &Repo) {
    if let Some(p) = behind_marker(repo) {
        let _ = std::fs::write(p, "");
    }
}

fn known(db: &Connection, sha: &str) -> bool {
    db.query_row("SELECT 1 FROM events WHERE commit_sha = ?1", [sha], |_| Ok(())).is_ok()
}

/// Index the events of one session the index lacks, newest first; `whole` looks past the
/// first known one (a failed write can leave a gap under an indexed tip).
fn fill(repo: &Repo, db: &Connection, refname: &str, whole: bool) -> Result<()> {
    for sha in repo.jgit_soft(&["rev-list", refname]).lines() {
        if known(db, sha) {
            if whole {
                continue;
            }
            break;
        }
        let raw = repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")]);
        if let Ok(ev) = serde_json::from_str::<Value>(&raw) {
            add(db, sha, &ev)?;
        }
    }
    Ok(())
}

/// Index what git has and the index missed: an index write can fail after its event was
/// appended (behind a long rebuild, say). Sessions whose tip the index lacks are filled back
/// to what it has; after a recorded failure every event is checked. One git call when all is
/// well.
pub fn catch_up(repo: &Repo, db: &Connection) -> Result<()> {
    let marker = behind_marker(repo);
    let whole = marker.as_ref().is_some_and(|p| p.exists());
    if whole {
        // cleared first: a failure during this pass marks it again
        let _ = std::fs::remove_file(marker.as_ref().expect("marker"));
    }
    let refs = repo.jgit_soft(&["for-each-ref", "--format=%(objectname) %(refname)", "refs/kyb/journal/"]);
    let run = || -> Result<()> {
        for (tip, r) in refs.lines().filter_map(|l| l.split_once(' ')) {
            if whole || !known(db, tip) {
                fill(repo, db, r, whole)?;
            }
        }
        Ok(())
    };
    run().inspect_err(|_| {
        if whole {
            mark_behind(repo);
        }
    })
}

/// The index for reading: connected and caught up with git (best effort; a failed catch-up
/// leaves the index as it was, and the next one tries again).
pub fn open(repo: &Repo) -> Result<Connection> {
    let db = connect(repo)?;
    let _ = catch_up(repo, &db);
    Ok(db)
}

/// Recreate the index from the journal refs; returns the number of events. One write
/// transaction: a hook that writes meanwhile waits, and nothing it adds is half cleared.
pub fn rebuild(repo: &Repo) -> Result<usize> {
    let db = connect(repo)?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let refill = || -> Result<usize> {
        // events gc turned cold stay cold, so they are not embedded again
        db.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS keep_cold(sha TEXT PRIMARY KEY); DELETE FROM keep_cold;
             INSERT INTO keep_cold SELECT commit_sha FROM events WHERE cold = 1;
             DELETE FROM vectors; DELETE FROM chunks; DELETE FROM chunks_fts; DELETE FROM events; DELETE FROM meta;",
        )?;
        let mut n = 0;
        for r in repo.sessions() {
            for (sha, ev) in repo.events(&r) {
                add(&db, &sha, &ev)?;
                n += 1;
            }
        }
        db.execute("UPDATE events SET cold = 1 WHERE commit_sha IN (SELECT sha FROM keep_cold)", [])?;
        Ok(n)
    };
    match refill() {
        Ok(n) => {
            db.execute_batch("COMMIT")?;
            Ok(n)
        }
        Err(e) => {
            let _ = db.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// Free words go to full-text search; qualifiers file:, agent:, after:, session:, type: filter.
#[derive(Default, Debug)]
pub struct Query {
    pub words: Vec<String>,
    pub file: Option<String>,
    pub agent: Option<String>,
    pub after: Option<i64>,
    pub session: Option<String>,
    pub kind: Option<String>,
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

/// An int8 vector: L2-normalized components scaled to -127..127, a quarter of f32's size.
pub fn quantize(v: &[f32]) -> Vec<u8> {
    v.iter().map(|x| ((x * 127.0).round().clamp(-127.0, 127.0) as i8) as u8).collect()
}

pub fn dot_q(query: &[f32], stored: &[u8]) -> f32 {
    query.iter().zip(stored).map(|(q, s)| q * (*s as i8) as f32).sum::<f32>() / 127.0
}
