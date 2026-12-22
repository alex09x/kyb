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
//! long event the match is. Every score is weighed by age, softly (`fresh`): an old match
//! that is clearly better still wins, a close one goes to the newer event, so a later value
//! outranks the one it replaced. Equal scores put the newer event first.

use super::index::{dot_q, parse_query};
use super::vectors;
use crate::journal::query::Query;
use anyhow::Result;
use rusqlite::{params, params_from_iter, Connection};
use std::collections::HashMap;

const BUDGET: usize = 24;
const RRF_K: f32 = 5.0;
const W_SEM: f32 = 0.8;
/// The weight of a match by its age: 1 now, 0.85 at a month, never under 0.70.
/// Hits with their relevance, higher is better.
type Scored = Vec<(Hit, f32)>;

const AGE_FLOOR: f32 = 0.70;
const AGE_HALF_LIFE_DAYS: f32 = 30.0;

/// How much a match of an event made at `at` keeps of its score at `now`.
fn fresh(at: i64, now: i64) -> f32 {
    let days = now.saturating_sub(at).max(0) as f32 / 86_400.0;
    AGE_FLOOR + (1.0 - AGE_FLOOR) * (-days / AGE_HALF_LIFE_DAYS).exp2()
}

/// Best first by `score` weighed by age, the newer event first on a tie.
fn by_weighed(mut hits: Vec<(Hit, f32)>, now: i64, limit: usize, query: &Query) -> Vec<Hit> {
    let w = |h: &Hit, s: f32| s * fresh(h.at, now);
    hits.sort_by(|(a, x), (b, y)| {
        w(b, *y)
            .total_cmp(&w(a, *x))
            .then(b.at.cmp(&a.at))
            .then(a.session.cmp(&b.session))
            .then(b.seq.cmp(&a.seq))
            .then(a.commit.cmp(&b.commit))
    });
    super::revisions::prefer_updates(&mut hits, query);
    hits.into_iter().take(limit).map(|(h, _)| h).collect()
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub branch: String,
    pub worktree: String,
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

#[test]
fn tied_events_from_a_fused_map_keep_the_same_order() {
    let hit = |seq| Hit {
        branch: String::new(),
        worktree: String::new(),
        commit: format!("event{seq}"),
        session: "same".into(),
        seq,
        kind: "tool".into(),
        agent: String::new(),
        at: 100,
        files: "[]".into(),
        focus: 0,
        text: String::new(),
    };
    for pair in [[1, 2], [2, 1]] {
        let scores = pair.into_iter().map(|seq| (hit(seq), 0.1)).collect();
        assert_eq!(by_weighed(scores, 100, 1, &Query::default())[0].seq, 2);
    }
}

const HIT_SQL: &str = "SELECT e.rowid, e.commit_sha, e.session, e.seq, e.type, COALESCE(e.agent, ''), e.at, e.files, e.text, c.start, e.branch, e.worktree";

fn hit_of(r: &rusqlite::Row) -> rusqlite::Result<Hit> {
    // column 0 is the event's rowid, read by the queries that select into this
    Ok(Hit {
        branch: r.get::<_, Option<String>>(10)?.unwrap_or_default(),
        worktree: r.get::<_, Option<String>>(11)?.unwrap_or_default(),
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

/// The best `n` events by BM25, each with its relevance (higher is better).
fn lexical(db: &Connection, q: &Query, fts: &str, n: usize) -> Result<Vec<(Hit, f32)>> {
    let (filters, mut args) = q.filters();
    // the best chunk of each event first, then the limit, so one long event cannot take every
    // slot; equal scores go to the newer event. Event text is read for the winners only.
    let sql = format!(
        "SELECT e.rowid, e.commit_sha, e.session, e.seq, e.type, COALESCE(e.agent, ''), e.at, e.files, e.text, b.start, e.branch, e.worktree, b.score
         FROM (SELECT rid, start, score, ROW_NUMBER() OVER (PARTITION BY rid ORDER BY score) AS rn
               FROM (SELECT c.event AS rid, c.start AS start, bm25(chunks_fts) AS score
                     FROM chunks_fts f JOIN chunks c ON c.id = f.rowid JOIN events e ON e.rowid = c.event
                     WHERE chunks_fts MATCH ?{filters})) b
         JOIN events e ON e.rowid = b.rid WHERE b.rn = 1 ORDER BY b.score, e.at DESC LIMIT ?"
    );
    args.insert(0, rusqlite::types::Value::Text(fts.to_string()));
    args.push(rusqlite::types::Value::Integer(n as i64));
    let mut st = db.prepare(&sql)?;
    // bm25 is lower for a better match
    let rows = st
        .query_map(params_from_iter(args), |r| Ok((hit_of(r)?, -(r.get::<_, f64>(12)? as f32))))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Match {
    score: f32,
    event: i64,
    start: i64,
    at: i64,
}

impl Match {
    fn ahead(self, other: Self) -> bool {
        self.score > other.score || (self.score == other.score && self.at > other.at)
    }
}

/// Maintain a stable top N of distinct events. A single long event can own
/// arbitrarily many of the highest-scoring chunks, so a fixed chunk cut is unsafe.
/// With a full list the common path only compares against the last winner.
fn consider(best: &mut Vec<Match>, candidate: Match, n: usize) {
    if n == 0 || (best.len() == n && !candidate.ahead(best[n - 1])) {
        return;
    }
    if let Some(i) = best.iter().position(|item| item.event == candidate.event) {
        if !candidate.ahead(best[i]) {
            return;
        }
        best.remove(i);
    } else if best.len() == n {
        best.pop();
    }
    let pos = best.partition_point(|item| !candidate.ahead(*item));
    best.insert(pos, candidate);
}

/// The events whose chunks are nearest to `query`. Scoring and reading the winners happen in
/// the caller's read transaction: a rebuild in between reuses event rowids, and the pair read
/// back must be the pair that was scored.
fn semantic(db: &Connection, q: &Query, query: &[f32], n: usize) -> Result<Vec<Hit>> {
    let (filters, args) = q.filters();
    // score every vector without reading event text; the text is read for the winners only
    let sql = format!(
        "SELECT c.event, c.start, e.at, v.vec FROM chunks c JOIN events e ON e.rowid = c.event JOIN vectors v ON v.chunk = c.id
         WHERE length(v.vec) > 0{filters}"
    );
    let mut st = db.prepare(&sql)?;
    let mut scored = Vec::new();
    let mut rows = st.query(params_from_iter(args))?;
    while let Some(row) = rows.next()? {
        let score = dot_q(query, row.get_ref(3)?.as_blob()?);
        let item = Match {
            score,
            event: row.get(0)?,
            start: row.get(1)?,
            at: row.get(2)?,
        };
        // Large explicit CLI limits would make sorted insertion quadratic.
        if n > 128 {
            scored.push(item);
        } else {
            consider(&mut scored, item, n);
        }
    }
    if n > 128 {
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.at.cmp(&a.at))
        });
        let mut seen = std::collections::HashSet::new();
        scored.retain(|m| seen.insert(m.event));
        scored.truncate(n);
    }
    let mut st = db.prepare(&format!(
        "{HIT_SQL} FROM events e JOIN chunks c ON c.event = e.rowid WHERE e.rowid = ?1 AND c.start = ?2"
    ))?;
    let mut out = vec![];
    for item in scored {
        out.push(st.query_row(params![item.event, item.start], hit_of)?);
    }
    Ok(out)
}

#[test]
fn semantic_top_matches_stable_sort_for_repeated_events_and_ties() {
    let mut input = Vec::new();
    for i in 0..2400 {
        let event = if i < 700 { 1 } else { i * 17 % 101 };
        input.push(Match {
            score: ((i * 23) % 19) as f32,
            event,
            start: i,
            at: event % 5,
        });
    }
    let mut expected = input.clone();
    expected.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.at.cmp(&a.at)));
    let mut seen = std::collections::HashSet::new();
    expected.retain(|item| seen.insert(item.event));
    for n in [0, 1, 5, 24, 32, 120] {
        let mut best = Vec::new();
        for item in &input {
            consider(&mut best, *item, n);
        }
        assert_eq!(best, expected[..n.min(expected.len())]);
    }
}

fn latest(db: &Connection, q: &Query, n: usize) -> Result<Vec<Hit>> {
    let (filters, mut args) = q.filters();
    let sql = format!(
        "{HIT_SQL} FROM events e JOIN chunks c ON c.event = e.rowid AND c.start = 0 WHERE 1 = 1{filters}
         ORDER BY e.at DESC, e.seq DESC LIMIT ?"
    );
    args.push(rusqlite::types::Value::Integer(n as i64));
    let mut st = db.prepare(&sql)?;
    let rows = st
        .query_map(params_from_iter(args), hit_of)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Events matching `q`, best first. With no free words: the newest events passing the filters.
pub(super) fn search(db: &Connection, q: &str, limit: usize, vector: Option<vectors::QueryVector>) -> Result<Vec<Hit>> {
    let now = chrono::Utc::now().timestamp();
    let query = parse_query(q, now);
    let Some(fts) = query.fts() else {
        return latest(db, &query, limit);
    };
    let Some((stamp, qvec)) = vector.and_then(|v| vectors::query(db, v, &query).ok()) else {
        return Ok(by_weighed(lexical(db, &query, &fts, BUDGET.max(limit))?, now, limit, &query));
    };
    let budget = BUDGET.max(limit);
    db.execute_batch("BEGIN")?;
    let read = || -> Result<(Scored, Vec<Hit>)> {
        let lex = lexical(db, &query, &fts, budget)?;
        // vectors of another model (a search with another one ran meanwhile) are not compared
        let current: Option<String> = db
            .query_row("SELECT value FROM meta WHERE key = 'embedding'", [], |r| r.get(0))
            .ok();
        let sem = if current.as_deref() == Some(stamp.as_str()) {
            semantic(db, &query, &qvec, budget)?
        } else {
            vec![]
        };
        Ok((lex, sem))
    };
    let got = read();
    let _ = db.execute_batch(if got.is_ok() { "COMMIT" } else { "ROLLBACK" });
    let (lex, sem) = got?;
    // events are told apart by their journal commit, which a rebuild never gives another event
    let mut score: HashMap<String, f32> = HashMap::new();
    let mut by_id: HashMap<String, Hit> = HashMap::new();
    for (i, (h, _)) in lex.into_iter().enumerate() {
        *score.entry(h.commit.clone()).or_default() += (1.0 - W_SEM) / (RRF_K + i as f32 + 1.0);
        by_id.insert(h.commit.clone(), h);
    }
    for (i, h) in sem.into_iter().enumerate() {
        *score.entry(h.commit.clone()).or_default() += W_SEM / (RRF_K + i as f32 + 1.0);
        by_id.entry(h.commit.clone()).or_insert(h);
    }
    let hits: Vec<(Hit, f32)> = by_id.into_iter().map(|(id, h)| (h, score[&id])).collect();
    Ok(by_weighed(hits, now, limit, &query))
}
