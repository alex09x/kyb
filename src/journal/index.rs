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

pub(super) use super::query::like_literal;
pub use super::query::parse_query;

/// Chunk length and overlap, in characters.
pub const CHUNK_CHARS: usize = 1200;
const OVERLAP_CHARS: usize = 150;

pub(super) const SCHEMA: &str = "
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
    let db = connect_within(repo, Duration::from_secs(10))?;
    // A capture hook uses connect_within directly and never pays the one-time
    // cost of upgrading an existing journal before its Git append.
    super::derived::ensure(&db)?;
    Ok(db)
}

/// `connect`, waiting at most `wait` for a writer that holds the index. A hook passes a short
/// one: the event goes to git first whatever the index does, and an agent kills a hook that
/// runs long (the event never written at all).
pub fn connect_within(repo: &Repo, wait: Duration) -> Result<Connection> {
    let path = repo.kyb_dir()?.join("index.sqlite");
    let db = Connection::open(&path)?;
    set_mode(&path, 0o600)?;
    db.busy_timeout(wait)?;
    // writers starting together on a new index race to switch it to WAL and create the
    // schema, and SQLite answers some of them BUSY without waiting: retry for a while
    let started = std::time::Instant::now();
    loop {
        match db.pragma_update(None, "journal_mode", "WAL").and_then(|_| db.execute_batch(SCHEMA)) {
            Ok(()) => break,
            Err(rusqlite::Error::SqliteFailure(f, _))
                if matches!(f.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                    && started.elapsed() < wait =>
            {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(e.into()),
        }
    }
    // the branch scope of this connection, empty until scope::prepare fills it
    db.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS journal_scope(worktree TEXT, branch TEXT, main TEXT, fork TEXT, born INTEGER);
         CREATE TEMP TABLE IF NOT EXISTS journal_merged(session TEXT NOT NULL, first INTEGER NOT NULL, last INTEGER NOT NULL, worktree TEXT NOT NULL, branch TEXT);
         CREATE INDEX IF NOT EXISTS temp.journal_merged_session ON journal_merged(session);
         CREATE TEMP TABLE IF NOT EXISTS journal_reach(sha TEXT PRIMARY KEY);",
    )?;
    // the events this checkout sees: every read that follows a hit (its turn, the session's
    // other events, show, recent, digest) goes through it, not only the search itself
    db.execute_batch(&format!(
        "CREATE TEMP VIEW IF NOT EXISTS visible_events AS SELECT e.* FROM main.events e WHERE {}",
        super::query::SCOPE_SQL
    ))?;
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

/// The hook writes the vector itself, without holding a SQLite lock during
/// inference. Git and FTS survive a timeout. Retry missed batches off the hook path.
pub(super) fn add_live(db: &Connection, commit: &str, ev: &Value) -> Result<()> {
    add(db, commit, ev)?;
    if super::vectors::on_insert(db, commit, &event_text(ev)).is_err() {
        super::backfill::retry(db);
    }
    Ok(())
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

/// Marks of failed index writes: one empty file each, created whole, never rewritten.
fn behind_dir(repo: &Repo) -> Result<std::path::PathBuf> {
    Ok(repo.kyb_dir()?.join("index-behind.d"))
}

/// Index an event that is in git now. Every writer (hooks, import, link, merged) goes
/// through here: a failed index write only marks the index for a full catch-up on the next
/// read, and only a failed mark is an error, since nothing else would bring the event in.
pub fn add_or_mark(repo: &Repo, db: Result<&Connection>, commit: &str, ev: &Value, bulk: bool) -> Result<()> {
    let write = if bulk { add } else { add_live };
    let Err(e) = db.and_then(|db| write(db, commit, ev)) else { return Ok(()) };
    mark_behind(repo).map_err(|m| anyhow::anyhow!("event {commit} recorded, but neither indexed ({e:#}) nor marked ({m:#})"))?;
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "kyb journal: event {} recorded, its index write failed ({e:#}); the next read catches up",
        &commit[..12.min(commit.len())]
    );
    Ok(())
}

/// An index write failed after its event reached git: the next catch-up checks every event.
/// Each failure leaves its own mark, and a catch-up removes only the marks it started from.
pub fn mark_behind(repo: &Repo) -> Result<()> {
    let dir = behind_dir(repo)?;
    std::fs::create_dir_all(&dir)?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = format!("{nanos}-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], "");
    std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(name))?;
    Ok(())
}

/// The marks present now; a directory that cannot be read is an error, not "no marks".
fn marks(repo: &Repo) -> Result<Vec<std::path::PathBuf>> {
    let mut out: Vec<std::path::PathBuf> = match std::fs::read_dir(behind_dir(repo)?) {
        Ok(rd) => rd.map(|e| e.map(|e| e.path())).collect::<std::io::Result<_>>()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e.into()),
    };
    // the single mark file of earlier builds counts too
    let legacy = repo.kyb_dir()?.join("index-behind");
    if legacy.exists() {
        out.push(legacy);
    }
    Ok(out)
}

fn known(db: &Connection, sha: &str) -> bool {
    db.query_row("SELECT 1 FROM events WHERE commit_sha = ?1", [sha], |_| Ok(())).is_ok()
}

/// Use the tip we enumerated. The cached tip must still be its ancestor at
/// the same sequence number. Check gaps even when the latest event is known.
fn fill(repo: &Repo, db: &Connection, name: &str, tip: &str, indexed: Option<&(String, i64, i64)>, whole: bool) -> Result<()> {
    let history = repo.jgit(&["rev-list", "--first-parent", "--reverse", tip], None)?;
    let commits: Vec<_> = history.lines().collect();
    let mut skip = 0;
    if let Some((previous, seq, count)) = indexed {
        let n = usize::try_from(*seq)?;
        anyhow::ensure!(n > 0 && commits.get(n - 1) == Some(&previous.as_str()), "indexed journal history has been replaced or rewound");
        if !whole && seq == count {
            skip = n;
        }
    }
    for (i, sha) in commits.into_iter().enumerate().skip(skip) {
        if known(db, sha) {
            continue;
        }
        let raw = repo.jgit(&["cat-file", "blob", &format!("{sha}:event.json")], None)?;
        let ev = serde_json::from_str::<Value>(&raw)?;
        anyhow::ensure!(super::recovery::next_seq(&ev, name)? == i as i64 + 2, "invalid journal sequence at {sha}");
        add(db, sha, &ev)?;
    }
    Ok(())
}

/// Index what git has and the index missed: an index write can fail after its event was
/// appended (behind a long rebuild, say). Sessions whose tip the index lacks are filled back
/// to what it has; after a recorded failure every event is checked. One git call when all is
/// well.
pub fn catch_up(repo: &Repo, db: &Connection) -> Result<()> {
    // the marks stay until a whole pass succeeded, and only the marks seen before it are
    // removed: a writer that fails meanwhile leaves its own mark for the next pass
    let before = marks(repo)?;
    let whole = !before.is_empty();
    // a writer killed between its git append and its index write leaves no mark, only a gap:
    // event numbers run 1, 2, 3... in each session, so fewer indexed events than the highest
    // number means one is missing, and that session is checked whole
    // Read before Git so an append in between is only ever ahead.
    let mut indexed: std::collections::HashMap<String, (String, i64, i64)> = {
        let mut st = db.prepare(super::derived::TIPS)?;
        let rows = st.query_map([], |r| Ok((Repo::ref_for(&r.get::<_, String>(0)?), (r.get(1)?, r.get(2)?, r.get(3)?))))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let refs = super::recovery::refs(repo, db)?;
    for (tip, r) in refs.lines().filter_map(|l| l.split_once(' ')) {
        let cached = indexed.remove(r);
        if whole || !cached.as_ref().is_some_and(|(sha, seq, count)| sha == tip && seq == count) {
            if let Err(e) = fill(repo, db, r, tip, cached.as_ref(), whole) {
                mark_behind(repo)?;
                return Err(e);
            }
        }
    }
    anyhow::ensure!(indexed.is_empty(), "journal session refs are missing, preserving the existing index");
    for m in before {
        match std::fs::remove_file(m) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// A failed catch-up must not look like a successful search with no matches.
pub fn open(repo: &Repo) -> Result<Connection> {
    let db = connect(repo)?;
    catch_up(repo, &db)?;
    // what this checkout sees of the journal; a failure is an error, never an unscoped view
    super::scope::prepare(repo, &db)?;
    Ok(db)
}

/// Recreate the index from the journal refs; returns the number of events. One write
/// transaction: a hook that writes meanwhile waits, and nothing it adds is half cleared.
pub fn rebuild(repo: &Repo) -> Result<usize> {
    let mut db = connect(repo)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let count = super::recovery::refill(repo, &tx)?;
    tx.commit()?;
    Ok(count)
}

/// An int8 vector: L2-normalized components scaled to -127..127, a quarter of f32's size.
pub fn quantize(v: &[f32]) -> Vec<u8> {
    v.iter().map(|x| ((x * 127.0).round().clamp(-127.0, 127.0) as i8) as u8).collect()
}

pub fn dot_q(query: &[f32], stored: &[u8]) -> f32 {
    query.iter().zip(stored).map(|(q, s)| q * (*s as i8) as f32).sum::<f32>() / 127.0
}
