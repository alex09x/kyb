/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Hybrid search over the chunks, as the KYB server does it: the lexical (BM25) and the
//! vector rankings fused by reciprocal rank (k=5, vector weight 0.8), each side taking BUDGET
//! events. A chunk hit stands for its event; the chunk's offset tells the reader where in a
//! long event the match is. Equal scores put the newer event first, so a later value outranks
//! the one it replaced.

use super::index::{dot_q, parse_query, quantize};
use crate::embed::Embedder;
use crate::journal::query::Query;
use anyhow::Result;
use rusqlite::{params, params_from_iter, Connection};
use std::collections::HashMap;
use std::path::PathBuf;

const BUDGET: usize = 24;
const RRF_K: f32 = 5.0;
const W_SEM: f32 = 0.8;
const EMBED_BATCH: usize = 32;

#[derive(Clone, Debug)]
pub struct Hit {
    pub commit: String,
    pub session: String,
    pub seq: i64,
    pub kind: String,
    pub agent: String,
    pub at: i64,
    pub files: String,
    /// byte offset of the matched chunk in the event's text
    pub focus: usize,
    pub text: String,
}

/// The embedding model, when one is installed: KYB_JOURNAL_MODEL, KYB_MODEL, or the
/// default ~/.local/share/kyb/model. Without it search is lexical only.
pub fn model_dir() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".local/share/kyb/model"));
    [std::env::var("KYB_JOURNAL_MODEL").ok().map(PathBuf::from), std::env::var("KYB_MODEL").ok().map(PathBuf::from), home]
        .into_iter()
        .flatten()
        .find(|d| d.join("model.onnx").is_file() && d.join("tokenizer.json").is_file())
}

pub fn load_embedder() -> Option<(Embedder, String)> {
    let dir = model_dir()?;
    let meta = std::fs::metadata(dir.join("model.onnx")).ok()?;
    let tok = std::fs::metadata(dir.join("tokenizer.json")).ok()?;
    let at = |m: &std::fs::Metadata| m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    // which model, tokenizer and recipe made a stored vector: a change throws the old vectors out
    let stamp = format!("{}|{}|{}|{}|{}|cls|512|int8|chunk", dir.display(), meta.len(), at(&meta)?, tok.len(), at(&tok)?);
    Embedder::load_with(&dir, threads()).ok().map(|e| (e, stamp))
}

/// The journal embeds while an agent waits on its first search after new events (about
/// 100 ms a chunk on four threads): half the machine, 4 to 16 threads, unless
/// KYB_EMBED_THREADS says otherwise.
fn threads() -> usize {
    let half = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(4);
    crate::embed::intra_threads(half.clamp(4, 16))
}

const HIT_SQL: &str = "SELECT e.rowid, e.commit_sha, e.session, e.seq, e.type, COALESCE(e.agent, ''), e.at, e.files, e.text, c.start";

fn hit_of(r: &rusqlite::Row) -> rusqlite::Result<Hit> {
    // column 0 is the event's rowid, read by the queries that select into this
    Ok(Hit {
        commit: r.get(1)?,
        session: r.get(2)?,
        seq: r.get(3)?,
        kind: r.get(4)?,
        agent: r.get(5)?,
        at: r.get(6)?,
        files: r.get(7)?,
        text: r.get(8)?,
        focus: r.get::<_, i64>(9)? as usize,
    })
}

fn lexical(db: &Connection, q: &Query, fts: &str, n: usize) -> Result<Vec<Hit>> {
    let (filters, mut args) = q.filters();
    // the best chunk of each event first, then the limit, so one long event cannot take every
    // slot; equal scores go to the newer event. Event text is read for the winners only.
    let sql = format!(
        "SELECT e.rowid, e.commit_sha, e.session, e.seq, e.type, COALESCE(e.agent, ''), e.at, e.files, e.text, b.start
         FROM (SELECT rid, start, score, ROW_NUMBER() OVER (PARTITION BY rid ORDER BY score) AS rn
               FROM (SELECT c.event AS rid, c.start AS start, bm25(chunks_fts) AS score
                     FROM chunks_fts f JOIN chunks c ON c.id = f.rowid JOIN events e ON e.rowid = c.event
                     WHERE chunks_fts MATCH ?{filters})) b
         JOIN events e ON e.rowid = b.rid WHERE b.rn = 1 ORDER BY b.score, e.at DESC LIMIT ?"
    );
    args.insert(0, rusqlite::types::Value::Text(fts.to_string()));
    args.push(rusqlite::types::Value::Integer(n as i64));
    let mut st = db.prepare(&sql)?;
    let rows = st.query_map(params_from_iter(args), hit_of)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Embed the chunks of warm events that have no vector yet. The model runs outside any
/// transaction and each batch is written in its own, so hooks never wait behind it.
pub fn ensure_vectors(db: &Connection, emb: &mut Embedder, stamp: &str) -> Result<()> {
    let old: Option<String> = db.query_row("SELECT value FROM meta WHERE key = 'embedding'", [], |r| r.get(0)).ok();
    if old.as_deref() != Some(stamp) {
        // together: a reader never sees the new stamp over the old model's vectors
        let tx = db.unchecked_transaction()?;
        tx.execute("DELETE FROM vectors", [])?;
        tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('embedding', ?1)", [stamp])?;
        tx.commit()?;
    }
    let missing: Vec<(i64, String)> = {
        let mut st = db.prepare(
            "SELECT c.id, e.text, c.start, c.end FROM chunks c JOIN events e ON e.rowid = c.event
             LEFT JOIN vectors v ON v.chunk = c.id WHERE v.chunk IS NULL AND e.cold = 0 AND e.text != ''",
        )?;
        let rows = st.query_map([], |r| {
            let text: String = r.get(1)?;
            let (s, e) = (r.get::<_, i64>(2)? as usize, r.get::<_, i64>(3)? as usize);
            Ok((r.get(0)?, text.get(s..e).unwrap_or("").to_string()))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for part in missing.chunks(EMBED_BATCH) {
        let texts: Vec<String> = part.iter().map(|(_, t)| t.clone()).collect();
        let vecs = emb.embed_passages(&texts)?;
        let tx = db.unchecked_transaction()?;
        for ((id, _), v) in part.iter().zip(vecs) {
            // only while the chunk exists, its event is warm and the model is still this one:
            // a rebuild, gc or a search with another model may have run meanwhile
            tx.execute(
                "INSERT OR REPLACE INTO vectors(chunk, vec) SELECT c.id, ?2 FROM chunks c JOIN events e ON e.rowid = c.event
                 WHERE c.id = ?1 AND e.cold = 0 AND (SELECT value FROM meta WHERE key = 'embedding') = ?3",
                rusqlite::params![id, quantize(&v), stamp],
            )?;
        }
        tx.commit()?;
    }
    Ok(())
}

/// The events whose chunks are nearest to `query`. Scoring and reading the winners happen in
/// the caller's read transaction: a rebuild in between reuses event rowids, and the pair read
/// back must be the pair that was scored.
fn semantic(db: &Connection, q: &Query, query: &[f32], n: usize) -> Result<Vec<Hit>> {
    let (filters, args) = q.filters();
    // score every vector without reading event text; the text is read for the winners only
    let sql = format!(
        "SELECT c.event, c.start, e.at, v.vec FROM chunks c JOIN events e ON e.rowid = c.event JOIN vectors v ON v.chunk = c.id
         WHERE 1 = 1{filters}"
    );
    let mut st = db.prepare(&sql)?;
    let mut scored: Vec<(f32, i64, i64, i64)> = st
        .query_map(params_from_iter(args), |r| {
            let vec: Vec<u8> = r.get(3)?;
            Ok((dot_q(query, &vec), r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(b.3.cmp(&a.3)));
    let mut seen = std::collections::HashSet::new();
    let mut st = db.prepare(&format!("{HIT_SQL} FROM events e JOIN chunks c ON c.event = e.rowid WHERE e.rowid = ?1 AND c.start = ?2"))?;
    let mut out = vec![];
    for (_, event, start, _) in scored {
        if out.len() >= n {
            break;
        }
        if seen.insert(event) {
            out.extend(st.query_row(params![event, start], hit_of).ok());
        }
    }
    Ok(out)
}

fn latest(db: &Connection, q: &Query, n: usize) -> Result<Vec<Hit>> {
    let (filters, mut args) = q.filters();
    let sql = format!(
        "{HIT_SQL} FROM events e JOIN chunks c ON c.event = e.rowid AND c.start = 0 WHERE 1 = 1{filters}
         ORDER BY e.at DESC, e.seq DESC LIMIT ?"
    );
    args.push(rusqlite::types::Value::Integer(n as i64));
    let mut st = db.prepare(&sql)?;
    let rows = st.query_map(params_from_iter(args), hit_of)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Events matching `q`, best first. With no free words: the newest events passing the filters.
pub fn search(db: &Connection, q: &str, limit: usize, emb: Option<(&mut Embedder, &str)>) -> Result<Vec<Hit>> {
    let now = chrono::Utc::now().timestamp();
    let query = parse_query(q, now);
    let Some(fts) = query.fts() else {
        return latest(db, &query, limit);
    };
    let Some((emb, stamp)) = emb else {
        return lexical(db, &query, &fts, limit);
    };
    // the model runs outside any transaction; both rankings then read one snapshot
    ensure_vectors(db, emb, stamp)?;
    let words = query.words.join(" ").replace('"', "");
    let qvec = emb.embed_query(&words)?;
    db.execute_batch("BEGIN")?;
    let read = || -> Result<(Vec<Hit>, Vec<Hit>)> {
        let lex = lexical(db, &query, &fts, BUDGET)?;
        // vectors of another model (a search with another one ran meanwhile) are not compared
        let current: Option<String> = db.query_row("SELECT value FROM meta WHERE key = 'embedding'", [], |r| r.get(0)).ok();
        let sem = if current.as_deref() == Some(stamp) { semantic(db, &query, &qvec, BUDGET)? } else { vec![] };
        Ok((lex, sem))
    };
    let got = read();
    let _ = db.execute_batch(if got.is_ok() { "COMMIT" } else { "ROLLBACK" });
    let (lex, sem) = got?;
    // events are told apart by their journal commit, which a rebuild never gives another event
    let mut score: HashMap<String, f32> = HashMap::new();
    let mut by_id: HashMap<String, Hit> = HashMap::new();
    for (i, h) in lex.into_iter().enumerate() {
        *score.entry(h.commit.clone()).or_default() += (1.0 - W_SEM) / (RRF_K + i as f32 + 1.0);
        by_id.insert(h.commit.clone(), h);
    }
    for (i, h) in sem.into_iter().enumerate() {
        *score.entry(h.commit.clone()).or_default() += W_SEM / (RRF_K + i as f32 + 1.0);
        by_id.entry(h.commit.clone()).or_insert(h);
    }
    let mut ids: Vec<String> = score.keys().cloned().collect();
    ids.sort_by(|a, b| score[b].partial_cmp(&score[a]).unwrap_or(std::cmp::Ordering::Equal).then(by_id[b].at.cmp(&by_id[a].at)));
    Ok(ids.into_iter().take(limit).filter_map(|id| by_id.remove(&id)).collect())
}
