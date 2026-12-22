/*
 * KYB (Know Your Business) — local journal embeddings
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Only the caller owns the journal. The model process returns numbers for a batch
//! of cleaned text and knows nothing about repositories, sessions or SQLite.

use super::index::chunks;
#[cfg(unix)]
use super::index::quantize;
use super::query::Query;
#[cfg(unix)]
use crate::embed::Embedder;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BATCH: usize = 4;
const HOOK_BUDGET: Duration = Duration::from_secs(3);
const SEARCH_BUDGET: Duration = Duration::from_secs(5);

pub(super) fn model_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/kyb/model"));
    // macOS can return the user-level launcher symlink. The packaged model
    // lives under the binary's installation prefix, including a Homebrew Cellar.
    let share = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.canonicalize().ok())
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share/kyb")));
    let bundled = share.as_ref().map(|p| p.join("granite-97m-r2-int8"));
    let legacy = share.map(|p| p.join("bge-base-en-v1.5-int8"));
    [
        std::env::var_os("KYB_JOURNAL_MODEL").map(PathBuf::from),
        bundled,
        std::env::var_os("KYB_MODEL").map(PathBuf::from),
        home,
        legacy,
    ]
    .into_iter()
    .flatten()
    .find(|d| d.join("model.onnx").is_file() && d.join("tokenizer.json").is_file())
    .and_then(|d| d.canonicalize().ok())
}

#[derive(Serialize, Deserialize)]
pub(super) enum Request {
    Profile,
    Passages(Vec<String>),
    Query(String),
}

#[derive(Serialize, Deserialize)]
pub(super) enum Answer {
    Profile,
    Passages(Vec<Vec<u8>>),
    Query(Vec<f32>),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Response {
    pub stamp: String,
    pub answer: Answer,
}

#[cfg(unix)]
pub(super) fn compute(emb: &mut Embedder, req: Request) -> Result<Answer> {
    match req {
        Request::Profile => Ok(Answer::Profile),
        Request::Passages(texts) => {
            ensure!(!texts.is_empty() && texts.len() <= BATCH, "invalid batch size");
            if !emb.multilingual() {
                return english_passages(emb, &texts);
            }
            let vectors = emb.embed_passages(&texts)?;
            Ok(Answer::Passages(vectors.iter().map(|v| quantize(v)).collect()))
        }
        Request::Query(text) if !emb.multilingual() && super::language::has_foreign(&text) => Ok(Answer::Query(Vec::new())),
        Request::Query(text) => Ok(Answer::Query(emb.embed_query(&text)?)),
    }
}

fn request(dir: &Path, req: Request, until: Instant) -> Result<Response> {
    #[cfg(unix)]
    {
        super::daemon::request(dir, req, until)
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, req, until);
        anyhow::bail!("local journal embeddings need Unix sockets")
    }
}

pub(super) fn current(db: &Connection) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT value FROM meta WHERE key='embedding'", [], |r| r.get(0))
        .optional()?)
}

/// Compare and switch under the writer lock. A late batch must never roll back a newer model.
pub(super) fn activate(db: &Connection, before: Option<&str>, stamp: &str) -> Result<()> {
    let now = current(db)?;
    if now.as_deref() == Some(stamp) {
        return Ok(());
    }
    ensure!(now.as_deref() == before, "embedding model changed concurrently");
    db.execute("DELETE FROM vectors", [])?;
    db.execute("INSERT OR REPLACE INTO meta(key,value) VALUES ('embedding',?1)", [stamp])?;
    Ok(())
}

pub(super) fn profile(dir: &Path, until: Instant) -> Result<String> {
    let Response { stamp, answer } = request(dir, Request::Profile, until)?;
    ensure!(
        matches!(answer, Answer::Profile) && !stamp.is_empty(),
        "invalid journal model profile"
    );
    Ok(stamp)
}

fn passages(dir: &Path, texts: Vec<String>, until: Instant) -> Result<(String, Vec<Vec<u8>>)> {
    let n = texts.len();
    let Response { stamp, answer } = request(dir, Request::Passages(texts), until)?;
    let Answer::Passages(v) = answer else {
        anyhow::bail!("expected passage vectors")
    };
    ensure!(n == v.len(), "invalid vector batch");
    if stamp.contains("|granite-r2|") {
        ensure!(v.iter().all(|x| x.len() == 384), "unexpected Granite vector size");
    }
    Ok((stamp, v))
}

/// Only a legacy English model skips non-Latin text. Empty vectors mark
/// those chunks as handled without suppressing full-text search.
#[cfg(unix)]
fn english_passages(emb: &mut Embedder, texts: &[String]) -> Result<Answer> {
    let wanted: Vec<Option<String>> = texts.iter().map(|t| super::language::for_vectors(t)).collect();
    let todo: Vec<String> = wanted.iter().flatten().cloned().collect();
    let got = emb.embed_passages(&todo)?;
    ensure!(got.len() == todo.len(), "incomplete vector batch");
    let mut vectors = got.iter().map(|v| quantize(v));
    Ok(Answer::Passages(
        wanted
            .iter()
            .map(|w| w.as_ref().and_then(|_| vectors.next()).unwrap_or_default())
            .collect(),
    ))
}

// Preserve the index connection's regular busy timeout. Optional vector writes
// must not sit behind a rebuild for the full ten seconds allowed to a hook.
fn bounded<T>(db: &Connection, until: Instant, action: impl FnOnce() -> Result<T>) -> Result<T> {
    let left = until
        .checked_duration_since(Instant::now())
        .ok_or_else(|| anyhow::anyhow!("embedding deadline"))?;
    let old: u64 = db.pragma_query_value(None, "busy_timeout", |r| r.get(0))?;
    db.busy_timeout(left.min(Duration::from_millis(100)))?;
    let result = action();
    db.busy_timeout(Duration::from_millis(old))?;
    result
}

/// Called by a writer after Git and the text index are durable. Address the exact
/// event, even when other hooks have committed in the meantime. No lock during IPC.
pub(super) fn on_insert(db: &Connection, commit: &str, text: &str) {
    let Some(dir) = model_dir() else { return };
    if text.is_empty() {
        return;
    }
    let until = Instant::now() + HOOK_BUDGET;
    let Ok(mut before) = current(db) else {
        super::backfill::schedule(db, &dir, "");
        return;
    };
    let mut attempt = || -> Result<()> {
        for part in chunks(text).chunks(BATCH) {
            let texts: Vec<String> = part.iter().map(|&(a, b)| text[a..b].to_owned()).collect();
            let (stamp, vectors) = passages(&dir, texts, until)?;
            bounded(db, until, || {
                let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
                activate(&tx, before.as_deref(), &stamp)?;
                for (&(start, _), v) in part.iter().zip(vectors) {
                    tx.execute(
                        "INSERT OR IGNORE INTO vectors(chunk, vec)
                 SELECT c.id, ?3 FROM events e JOIN chunks c ON c.event=e.rowid
                 WHERE e.commit_sha=?1 AND c.start=?2 AND e.cold=0",
                        params![commit, start as i64, v],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })?;
            if before.as_ref().is_some_and(|previous| previous != &stamp) {
                super::backfill::schedule(db, &dir, &stamp);
            }
            before = Some(stamp);
        }
        Ok(())
    };
    if attempt().is_err() {
        super::backfill::retry(db, &dir, before.as_deref());
    }
}

/// Prepared before opening the checkout. Qualifiers never leave the client.
pub(super) struct QueryVector {
    dir: PathBuf,
    stamp: String,
    values: Vec<f32>,
    until: Instant,
}

pub(super) fn prepare(q: &str) -> Option<QueryVector> {
    let query = super::query::parse_query(q, 0);
    query.fts()?;
    let words = query.words.join(" ").replace('"', "");
    if !words.chars().any(char::is_alphabetic) {
        return None;
    }
    let dir = model_dir()?;
    let until = Instant::now() + SEARCH_BUDGET;
    let Response { stamp, answer } = request(&dir, Request::Query(words), until).ok()?;
    let Answer::Query(values) = answer else { return None };
    if values.is_empty() {
        return None;
    }
    Some(QueryVector { dir, stamp, values, until })
}

/// Repair a bounded batch of missed inserts. The response must still identify
/// this on-disk model before we replace a previous index generation.
pub(super) fn query(db: &Connection, q: QueryVector, filter: &Query) -> Result<(String, Vec<f32>)> {
    let before = current(db)?;
    if before.as_deref() != Some(q.stamp.as_str()) {
        bounded(db, q.until, || {
            let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
            activate(&tx, before.as_deref(), &q.stamp)?;
            tx.commit()?;
            Ok(())
        })?;
    }
    let switched = before.as_ref().is_some_and(|previous| previous != &q.stamp);
    let more = repair(db, &q.dir, Repair::Pinned(Some(&q.stamp)), filter, q.until);
    if switched || !matches!(more, Ok(false)) {
        super::backfill::schedule(db, &q.dir, &q.stamp);
    }
    Ok((q.stamp, q.values))
}

pub(super) enum Repair<'a> {
    /// A foreground import may switch the index to the configured model.
    Import,
    /// A worker without a stamp may initialize or continue its own model only.
    Pinned(Option<&'a str>),
}

pub(super) fn repair(db: &Connection, dir: &Path, policy: Repair<'_>, filter: &Query, until: Instant) -> Result<bool> {
    // Bulk imports and detached workers may be the first reader after upgrade.
    super::derived::ensure(db)?;
    let before = current(db)?;
    if matches!(policy, Repair::Pinned(Some(stamp)) if Some(stamp) != before.as_deref()) {
        return Ok(false);
    }
    let (filters, mut args) = filter.filters();
    let pending = {
        let mut st = db.prepare(&format!(
            "SELECT c.id,e.text,c.start,c.end FROM journal_pending p
             CROSS JOIN chunks c ON c.id=p.chunk CROSS JOIN events e ON e.rowid=c.event
             WHERE e.cold=0 AND e.text!='' {filters} ORDER BY p.chunk DESC LIMIT ?"
        ))?;
        args.push(rusqlite::types::Value::Integer((BATCH + 1) as i64));
        let rows = st.query_map(rusqlite::params_from_iter(args), |r| {
            let t: String = r.get(1)?;
            let a = r.get::<_, i64>(2)? as usize;
            let b = r.get::<_, i64>(3)? as usize;
            Ok((r.get::<_, i64>(0)?, t.get(a..b).unwrap_or_default().to_owned()))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if pending.is_empty() {
        return Ok(false);
    }
    let texts: Vec<String> = pending.iter().take(BATCH).map(|x| x.1.clone()).collect();
    let (got, vectors) = passages(dir, texts, until)?;
    if let Repair::Pinned(expected) = policy {
        if expected.or(before.as_deref()).is_some_and(|stamp| stamp != got) {
            return Ok(false);
        }
    }
    bounded(db, until, || {
        let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        activate(&tx, before.as_deref(), &got)?;
        for ((id, _), v) in pending.iter().zip(vectors) {
            tx.execute(
                "INSERT OR IGNORE INTO vectors(chunk, vec) SELECT c.id,?2 FROM chunks c JOIN events e ON e.rowid=c.event
             WHERE c.id=?1 AND e.cold=0 AND (SELECT value FROM meta WHERE key='embedding')=?3",
                params![id, v, got],
            )?;
        }
        tx.commit()?;
        // A switch cleared the entire previous vector set, including chunks that
        // were outside this batch when we selected the pending rows.
        Ok(pending.len() > BATCH || before.as_ref().is_some_and(|previous| previous != &got))
    })
}
