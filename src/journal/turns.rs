/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Search results as turns: a turn runs from a prompt to the next one. Long agent turns hold dozens
//! of replies and tool results, so each turn is cut to its request, the events that matched (around
//! the match) and what the agent said meanwhile, its last word first; all turns together fit in
//! ANSWER_CHARS, most of it for the best one.
//!
//! What an agent reads is what a search costs. The tool calls next to a match fill much of the text
//! and are hardly ever the only place of a value that is asked for, so a search leaves them out.

use super::index::{files_of, CHUNK_CHARS};
use super::search::{search, Hit};
use anyhow::Result;
use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

/// What all turns of an answer take together, in characters.
const ANSWER_CHARS: usize = 9000;
const REQUEST_CHARS: usize = 400;
/// Files and commits listed per turn, and characters per commit.
const MAX_LISTED: usize = 8;
const COMMIT_CHARS: usize = 300;
/// The JSON around a turn and around each event in it, in characters.
const TURN_OVERHEAD: usize = 140;
const EVENT_OVERHEAD: usize = 40;
const FOCUS_CHARS: usize = 1600;
const NEIGHBOUR_CHARS: usize = 700;

pub fn search_chars() -> usize {
    std::env::var("KYB_JOURNAL_SEARCH_CHARS").ok().and_then(|v| v.parse().ok()).unwrap_or(ANSWER_CHARS)
}

pub fn terms(q: &str) -> Vec<String> {
    static W: OnceLock<Regex> = OnceLock::new();
    let w = W.get_or_init(|| Regex::new(r"\w+").expect("word pattern"));
    w.find_iter(&q.to_lowercase()).map(|m| m.as_str().to_string()).filter(|t| t.chars().count() >= 3).collect()
}

/// Tool calls and outputs often hold JSON inside JSON; layers of escaping hide the words and
/// eat the budget, so runs of backslashes before n, t and quotes are undone for reading.
pub fn readable(text: &str) -> String {
    static R: OnceLock<[Regex; 3]> = OnceLock::new();
    let [n, t, q] = R.get_or_init(|| [Regex::new(r"\\+n").unwrap(), Regex::new(r"\\+t").unwrap(), Regex::new(r#"\\+(["'/])"#).unwrap()]);
    let s = n.replace_all(text, "\n");
    let s = t.replace_all(&s, "\t");
    q.replace_all(&s, "$1").into_owned()
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn take_chars(s: &str, n: usize) -> (&str, bool) {
    match s.char_indices().nth(n) {
        Some((i, _)) => (&s[..i], true),
        None => (s, false),
    }
}

/// At most `size` characters of `text`: where the most different query words occur together,
/// preferring the matched chunk at byte offset `focus` when there is one.
pub fn window(text: &str, terms: &[String], size: usize, focus: Option<usize>) -> String {
    if text.chars().count() <= size {
        return readable(text);
    }
    let low = text.to_lowercase();
    let same_len = low.len() == text.len(); // lowercasing can change byte lengths; offsets then lie
    let mut hits: Vec<(usize, &str)> = vec![];
    if same_len {
        for t in terms {
            hits.extend(low.match_indices(t.as_str()).map(|(i, _)| (i, t.as_str())));
        }
    }
    hits.sort();
    hits.truncate(2000);
    let span = size * 2 / 3;
    let region = focus.map(|f| (f, f + CHUNK_CHARS * 4));
    let mut best = (0usize, focus.unwrap_or(0));
    for pass in [region, None] {
        for (i, (pos, _)) in hits.iter().enumerate() {
            if let Some((a, b)) = pass {
                if *pos < a || *pos >= b {
                    continue;
                }
            }
            let mut seen = std::collections::HashSet::new();
            for (p, w) in &hits[i..] {
                if *p >= pos + span {
                    break;
                }
                seen.insert(*w);
            }
            if seen.len() > best.0 {
                best = (seen.len(), *pos);
            }
        }
        if best.0 > 0 || pass.is_none() {
            break;
        }
    }
    let start = floor_boundary(text, best.1.saturating_sub(size / 3));
    // escapes shrink when undone, so take twice the room and cut after
    let end = floor_boundary(text, start + size * 8);
    let piece = readable(&text[start..end]);
    let (cut, more) = take_chars(&piece, size);
    let more = more || end < text.len();
    format!("{}{}{}", if start > 0 { "…" } else { "" }, cut, if more { "…" } else { "" })
}

struct Row {
    seq: i64,
    kind: String,
    at: i64,
    text: String,
    files: String,
}

fn when(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// One turn of `session` from the prompt at `start`. Its bounds come from every prompt, seen
/// or not, so a hidden prompt still ends the turn before it; its events are read from `t`
/// (see query::events_table), so only those the hit's scope sees are shown, and a hidden
/// request is left out rather than replaced by another.
fn turn(db: &Connection, t: &str, session: &str, start: i64, focus: &[(i64, usize)], terms: &[String], budget: usize) -> Result<Value> {
    let next: Option<i64> =
        db.query_row("SELECT MIN(seq) FROM events WHERE session = ?1 AND type = 'prompt' AND seq > ?2", params![session, start], |r| {
            r.get(0)
        })?;
    let mut st =
        db.prepare(&format!("SELECT seq, type, at, text, files FROM {t} WHERE session = ?1 AND seq >= ?2 AND seq < ?3 ORDER BY seq"))?;
    let rows: Vec<Row> = st
        .query_map(params![session, start, next.unwrap_or(i64::MAX)], |r| {
            Ok(Row { seq: r.get(0)?, kind: r.get(1)?, at: r.get(2)?, text: r.get(3)?, files: r.get(4)? })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let prompts: Vec<&str> = rows.iter().filter(|r| r.kind == "prompt").map(|r| r.text.as_str()).collect();
    let request = window(&prompts.join("\n\n"), terms, REQUEST_CHARS.min(budget / 4), None);
    let mut files: Vec<String> = rows.iter().filter(|r| r.kind == "edit").flat_map(|r| files_of(&r.files)).collect();
    files.sort();
    files.dedup();
    // lists are bounded too, and they and the JSON around the events come out of the
    // turn's budget before any event text does
    let files_more = files.len().saturating_sub(MAX_LISTED);
    files.truncate(MAX_LISTED);
    let mut commits: Vec<String> =
        rows.iter().filter(|r| r.kind == "commit").take(MAX_LISTED).map(|r| take_chars(&r.text, COMMIT_CHARS).0.to_string()).collect();
    // the lists take at most a third of a small budget, shortened from the end
    let mut files_more = files_more;
    while json!(files).to_string().len() + json!(commits).to_string().len() > budget / 3 && !(files.is_empty() && commits.is_empty()) {
        if json!(files).to_string().len() >= json!(commits).to_string().len() {
            files.pop();
            files_more += 1;
        } else {
            commits.pop();
        }
    }
    // characters as they come out: JSON escapes count
    let fixed = json!(request).to_string().len() + json!(files).to_string().len() + json!(commits).to_string().len() + TURN_OVERHEAD;
    let mut left = budget.saturating_sub(fixed) as i64;
    let body: Vec<&Row> = rows.iter().filter(|r| r.kind != "prompt").collect();
    let mut picked: HashMap<i64, String> = HashMap::new();
    for (seq, offset) in focus {
        let Some(row) = body.iter().find(|r| r.seq == *seq) else { continue };
        if picked.contains_key(seq) || left <= 0 {
            continue;
        }
        let size = FOCUS_CHARS.min(((left / 2) as usize).max(300));
        let w = window(&row.text, terms, size, Some(*offset));
        left -= (json!(w).to_string().len() + EVENT_OVERHEAD) as i64;
        picked.insert(*seq, w);
    }
    let fseqs: Vec<i64> = focus.iter().map(|f| f.0).collect();
    // what the agent said of the work, the last word on it first
    let last = body.iter().rev().find(|r| r.kind == "reply").map(|r| r.seq);
    let mut near: Vec<&&Row> = body.iter().filter(|r| r.kind == "reply" && !picked.contains_key(&r.seq)).collect();
    near.sort_by_key(|r| (Some(r.seq) != last, fseqs.iter().map(|f| (r.seq - f).abs()).min().unwrap_or(0)));
    for row in near {
        if left < 200 {
            break;
        }
        let w = window(&row.text, terms, NEIGHBOUR_CHARS.min(left as usize), None);
        left -= (json!(w).to_string().len() + EVENT_OVERHEAD) as i64;
        picked.insert(row.seq, w);
    }
    let events: Vec<Value> =
        body.iter().filter_map(|r| picked.get(&r.seq).map(|t| json!({"seq": r.seq, "type": r.kind, "text": t}))).collect();
    let mut out = json!({
        "session": session,
        "turn_events": [rows.first().map(|r| r.seq).unwrap_or(start), rows.last().map(|r| r.seq).unwrap_or(start)],
        "at": rows.first().map(|r| when(r.at)).unwrap_or_default(),
        "request": request,
        "events": events,
        "events_left_out": body.len() - picked.len(),
        "files_edited": files,
        "files_left_out": files_more,
        "commits": commits,
    });
    out.as_object_mut().expect("a turn").retain(|_, value| ![json!([]), json!(0), json!("")].contains(value));
    Ok(out)
}

/// The turns the best events of `q` belong to, best turn first; journal_show gives a whole turn.
pub(super) fn search_turns(db: &Connection, q: &str, limit: usize, emb: Option<super::vectors::QueryVector>) -> Result<Vec<Value>> {
    let limit = limit.clamp(1, 8);
    let parsed = super::index::parse_query(q, 0);
    let words = terms(&parsed.words.join(" "));
    let t = super::query::events_table(parsed.all);
    let hits: Vec<Hit> = search(db, q, (limit * 4).max(20), emb)?;
    let mut order: Vec<(String, i64)> = vec![];
    let mut focus: HashMap<(String, i64), Vec<(i64, usize)>> = HashMap::new();
    for h in hits {
        // the turn starts at the prompt before the hit, seen or not (see turn)
        let start: i64 = db.query_row(
            "SELECT COALESCE(MAX(seq), 1) FROM events WHERE session = ?1 AND type = 'prompt' AND seq <= ?2",
            params![h.session, h.seq],
            |r| r.get(0),
        )?;
        let key = (h.session.clone(), start);
        if !focus.contains_key(&key) {
            if order.len() >= limit {
                continue;
            }
            order.push(key.clone());
        }
        focus.entry(key).or_default().push((h.seq, h.focus));
    }
    let mut out = vec![];
    let mut left = search_chars();
    let n = order.len();
    // the second turn gets half of what the first one does, the third a third of it
    let part = |i: usize| 1.0 / (i + 1) as f64;
    for (i, key) in order.iter().enumerate() {
        let share = part(i) / (i..n).map(part).sum::<f64>();
        let tv = turn(db, t, &key.0, key.1, &focus[key], &words, (left as f64 * share) as usize)?;
        left = left.saturating_sub(tv.to_string().chars().count());
        out.push(tv);
    }
    // the budget holds for the answer as it goes out (compact JSON, the list included): the
    // estimates above can overshoot, so the last turn is cut to fit, or dropped
    let size = |v: &[Value]| Value::from(v.to_vec()).to_string().chars().count();
    let budget = search_chars();
    let mut tries = 0;
    while size(&out) > budget {
        let Some(last) = out.pop() else { break };
        let over = size(&out) + 1 + last.to_string().chars().count();
        let room = last.to_string().chars().count().saturating_sub(over.saturating_sub(budget) + 64 * (tries + 1));
        tries += 1;
        if room < 600 || tries > 4 {
            continue; // dropped
        }
        let key = &order[out.len()];
        out.push(turn(db, t, &key.0, key.1, &focus[key], &words, room)?);
    }
    Ok(out)
}
