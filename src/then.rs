/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What the found entries said at the time a question asks about (when.rs).
//!
//! The hits stay as they are, about the present. This goes beside them: the statements that
//! stood in the entries then (then_past.rs), with their days and the version to read.

use crate::index::{Asked, Hit, SearchOpts};
use crate::meaning::Meaning;
use crate::then_past::{once, past, Life, Past};
use crate::when::{What, When};
use crate::{asking, iso_secs, names, trust, AppState};
use anyhow::Result;
use serde_json::{json, Value};
use std::sync::Arc;

/// The past of so many found entries is read, and of so many besides: found at the time asked,
/// or taken out since.
const ENTRIES: usize = 10;
const BESIDES: usize = 5;
/// So many statements are told, each no longer than this.
const TOLD: usize = 5;
const LONGEST: usize = 300;

/// What puts one statement before another. The share of the question that it holds together
/// with the title of its entry counts whole; besides that the share it holds by itself, the
/// place of its entry among the found ones, whether it is gone since, and how close it is in
/// meaning. Chosen on the versions of an invented base and confirmed on another one.
const ITSELF: f64 = 0.2;
const PLACE: f64 = 0.05;
const GONE: f64 = 0.5;
/// Taken from what was gone by the time asked, or came later.
const ASIDE: f64 = 0.3;
const MEANING: f64 = 3.0;
/// The model reads so many of those the words put first, and so many of those that stand today
/// as they did then.
const READ: usize = 12;
const STILL: usize = 4;
/// The words of a question in another language put none of them first, so more of these are
/// read then.
const STILL_ALONE: usize = 12;
/// What its words leave this far behind the first is not read.
const AWAY: f64 = 0.9;
/// So many of the found entries that changed since are named with the version of that time.
const WHOLE: usize = 3;
/// What is this far behind the first is not told.
const BEHIND: f64 = 0.75;
/// What an entry said at first may do for a time up to a year before it was written.
const YEAR: i64 = 366 * 86_400;
const TODAY: &str = "the hits say what is so today";
const STATEMENTS: &str = "; these statements stood in their entries from one time until the other, or still do when there is no `until`";
const VERSIONS: &str = "; `whole` names the versions of that time, for kyb_get";

/// A statement that may be told, and what speaks for it.
struct Row {
    key: String,
    title: String,
    life: Life,
    /// It was there before the first version that was read.
    older: bool,
    part: Part,
    score: f64,
}

/// What a statement is to the time asked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    /// It stood then and is gone since, or it changed in the time asked.
    Gone,
    /// It was gone by then: told after those that stood.
    Before,
    /// It stands today and came later: then the entry did not say it.
    Later,
    /// It stood then as it does today.
    Still,
}

/// None for a statement that does not belong to what is asked.
fn part(what: What, life: &Life, past: &Past) -> Option<Part> {
    let (from, to) = match what {
        What::At(from, to) => (from, to),
        What::Until(at) => (at, at),
        What::Before => return life.until.map(|_| Part::Gone),
        What::Changed(from, to) => {
            let within = |at: i64| (from..=to).contains(&at);
            // what took the place of another statement is told with that one
            let told = || past.lives.iter().any(|other| other.until == Some(life.from) && other.became.as_ref() == Some(&life.said));
            return match life.until {
                None => within(life.from).then_some(Part::Later),
                Some(until) if within(until) => Some(Part::Gone),
                Some(_) => (within(life.from) && !told()).then_some(Part::Gone),
            };
        }
    };
    // nothing was written yet: what the entry said at first comes closest
    let ahead = past.since - to;
    let oldest = life.from == past.since && ahead > 0 && (past.cut || ahead <= YEAR);
    match life.until {
        Some(until) if life.from <= to && until > from => Some(Part::Gone),
        Some(_) if matches!(what, What::Until(_)) && life.from <= to || oldest => Some(Part::Before),
        Some(_) => None,
        None if life.from <= to || oldest => Some(Part::Still),
        None => (ahead <= 0).then_some(Part::Later),
    }
}

/// Whether the entry says today all it said then, and nothing it did not say.
fn same(what: What, past: &Past) -> bool {
    past.lives.iter().all(|life| matches!(part(what, life, past), None | Some(Part::Still)))
}

/// The statements that belong to what is asked, the best first; `share` says how much of the
/// question a text holds. Of those that stand as they did only a few come along, from entries
/// that have changed otherwise. With `deaf` the words of the question say nothing of either.
fn rows(what: What, past: &[Past], deaf: bool, share: impl Fn(&str) -> f64) -> Vec<Row> {
    let (mut rows, mut still) = (vec![], vec![]);
    for past in past {
        let title = share(&past.title);
        let changed = !same(what, past);
        for life in &past.lives {
            let Some(part) = part(what, life, past).filter(|part| changed || *part != Part::Still) else { continue };
            let text = format!("{}. {}", life.said, life.became.as_deref().unwrap_or_default());
            let (itself, together) = (share(&text), share(&format!("{}. {text}", past.title)));
            // what stands today is told when it is what the question is about, not its entry alone,
            // and a title when another one took its place
            if (life.until.is_none() && together <= title && !deaf) || (life.said == past.title && life.became.is_none()) {
                continue;
            }
            let gone = match part {
                Part::Gone => GONE,
                Part::Before => GONE - ASIDE,
                Part::Later | Part::Still => 0.0,
            };
            let score = together + ITSELF * itself - PLACE * past.place as f64 + gone;
            let older = past.cut && life.from == past.since;
            let row = Row { key: past.key.clone(), title: past.title.clone(), life: life.clone(), older, part, score };
            if part == Part::Still { still.push(row) } else { rows.push(row) }
        }
    }
    sort(&mut rows);
    sort(&mut still);
    rows.truncate(READ);
    rows.extend(still.into_iter().take(if deaf { STILL_ALONE } else { STILL }));
    let best = rows.iter().map(|row| row.score).fold(f64::MIN, f64::max);
    rows.retain(|row| row.score >= best - AWAY);
    rows
}

/// Of the statements that stand as they did the best one stays, when it fits the question
/// better than any that went: then nothing that matters has changed.
fn settle(rows: &mut Vec<Row>) {
    let best = |still: bool| rows.iter().filter(|r| (r.part == Part::Still) == still).map(|r| r.score).max_by(f64::total_cmp);
    let (gone, still) = (best(false), best(true));
    let keep = still.filter(|still| gone.is_none_or(|gone| still + GONE >= gone));
    let mut first = true;
    rows.retain(|r| r.part != Part::Still || keep == Some(r.score) && std::mem::take(&mut first));
    for row in rows.iter_mut().filter(|r| r.part == Part::Still) {
        row.score += GONE;
    }
    sort(rows);
}

/// The best first, and of equal ones what was said last.
fn sort(rows: &mut [Row]) {
    let last = |row: &Row| row.life.until.unwrap_or(row.life.from);
    rows.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| last(b).cmp(&last(a))));
}

/// Leaves those that are not far behind the first.
fn cut(rows: &mut Vec<Row>) {
    settle(rows);
    let best = rows.first().map_or(0.0, |row| row.score);
    rows.retain(|row| row.score >= best - BEHIND);
    rows.truncate(TOLD);
}

/// Adds to each statement how close to the question it is in meaning.
async fn read(meaning: &Meaning<'_>, rows: &mut [Row]) -> Result<()> {
    let texts: Vec<String> = rows.iter().map(|row| format!("{}. {}", row.title, short(&row.life.said))).collect();
    for (row, close) in rows.iter_mut().zip(meaning.closeness(&texts).await?) {
        row.score += MEANING * f64::from(close);
    }
    Ok(())
}

fn short(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// The part of the answer about the time `when`; None when the found entries say nothing of
/// it but what they say today. `meaning` is the question as a model read it, when one had a part in
/// the search.
pub async fn say(st: &Arc<AppState>, q: &str, meaning: Option<&Meaning<'_>>, when: When, found: Vec<String>, opts: &SearchOpts) -> Option<Value> {
    let (state, words, filters) = (st.clone(), q.to_string(), opts.clone());
    let looked = tokio::task::spawn_blocking(move || look(&state, &words, &when, found, &filters)).await;
    let (mut out, mut rows) = match looked.map_err(anyhow::Error::from).and_then(|looked| looked) {
        Ok(looked) => looked,
        Err(e) => {
            eprintln!("kyb: the past of the entries was not read: {e:#}");
            return None;
        }
    };
    if let (Some(meaning), true) = (meaning, rows.len() > 1) {
        if let Err(e) = read(meaning, &mut rows).await {
            eprintln!("kyb: the statements about the past stay in the order of their words: {e:#}");
        }
    }
    cut(&mut rows);
    let whole = out.get("whole").is_some();
    if rows.is_empty() && !whole && out.get("same").is_none() {
        return None;
    }
    if !rows.is_empty() {
        out["statements"] = rows.iter().map(row).collect();
    }
    if !rows.is_empty() || whole {
        let part = |told: bool, note: &'static str| if told { note } else { "" };
        out["note"] = json!(format!("{TODAY}{}{}", part(!rows.is_empty(), STATEMENTS), part(whole, VERSIONS)));
    }
    Some(out)
}

fn row(row: &Row) -> Value {
    let life = &row.life;
    let mut out = json!({"key": row.key, "sha": life.sha, "said": short(&life.said), "from": iso_secs(life.from)});
    if row.older {
        out["or_earlier"] = json!(true);
    }
    if let Some(until) = life.until {
        out["until"] = json!(iso_secs(until));
    }
    if let Some(became) = &life.became {
        out["became"] = json!(short(became));
    }
    if life.taken_out {
        out["taken_out"] = json!(true);
    }
    if life.untrusted {
        out["origin"] = json!(trust::UNTRUSTED);
    }
    out
}

/// The entries that answered the question then: those of the day, those that changed in the
/// time, and, when any time before today will do, those taken out of the base since.
fn besides(st: &AppState, q: &str, what: What, asked: &Asked, found: &[String], opts: &SearchOpts) -> Result<Vec<String>> {
    let on = |at: i64| SearchOpts { as_of: Some(at), ..opts.clone() };
    let within = |from: i64, to: i64| SearchOpts { changed_between: Some((from, to)), ..opts.clone() };
    let ever = || SearchOpts { history: true, ..opts.clone() };
    let searches = match what {
        What::At(from, to) if from == to => vec![on(to)],
        // an entry may have come, gone, or both in that time
        What::At(from, to) => vec![on(to), on(from), within(from, to)],
        What::Changed(from @ 1.., to) => vec![within(from, to)],
        What::Until(at) => vec![on(at), ever()],
        What::Before | What::Changed(..) => vec![ever()],
    };
    let any = SearchOpts { expired: true, superseded: true, ..Default::default() };
    let mut out: Vec<String> = vec![];
    for search in searches {
        // what is still there was found without its past
        let taken_out = search.history;
        let then: Vec<Hit> = st.index.search(q, &SearchOpts { limit: 24, ..search })?;
        let fits = st.index.answers(asked, &vec![0.0; then.len()], &then, None)?;
        for (hit, _) in then.into_iter().zip(fits).filter(|(_, fits)| *fits) {
            let new = out.len() < BESIDES && !found.contains(&hit.key) && !out.contains(&hit.key);
            if new && (!taken_out || st.index.get_live(&hit.key, &any)?.is_none()) {
                out.push(hit.key);
            }
        }
    }
    Ok(out)
}

/// The statements that may be told, and the entries that say today what they said then.
fn look(st: &AppState, q: &str, when: &When, mut found: Vec<String>, opts: &SearchOpts) -> Result<(Value, Vec<Row>)> {
    let asked = st.index.asked_of(q, &asking::parts(q), &Default::default(), &st.index.terms(&when.apart));
    found.truncate(ENTRIES);
    let answers = found.len();
    found.extend(besides(st, q, when.what, &asked, &found, opts)?);
    let mut keys = vec![];
    for (place, key) in found.into_iter().enumerate() {
        // when an entry that never changed was written, its hit says itself
        if !matches!(when.what, What::Changed(0, _)) || !once(st, &key)? {
            keys.push((place, key));
        }
    }
    let past = past(st, keys, opts)?;
    let mut out = json!({"asked": when.said});
    let time = match when.what {
        What::At(from, to) | What::Changed(from @ 1.., to) => Some((from, to, when.what)),
        What::Until(at) => Some((at, at, What::At(at, at))),
        What::Before | What::Changed(..) => None,
    };
    if let Some((from, to, then)) = time {
        (out["from"], out["to"]) = (json!(iso_secs(from)), json!(iso_secs(to)));
        let same = past.iter().filter(|p| p.place < answers && p.since <= from && same(then, p));
        let same: Vec<&str> = same.map(|p| p.key.as_str()).collect();
        if !same.is_empty() {
            out["same"] = json!(same);
        }
        // a few statements are not the whole entry: what they do not say may be read there
        let changed = past.iter().filter(|p| p.place < answers && !self::same(then, p));
        let whole: Vec<Value> = changed.filter_map(|p| Some(json!({"key": p.key, "at": p.at(to)?}))).take(WHOLE).collect();
        if !whole.is_empty() {
            out["whole"] = json!(whole);
        }
    }
    Ok((out, rows(when.what, &past, names::other_language(q), |text| st.index.held_in(&asked, text))))
}

#[cfg(test)]
#[path = "then_tests.rs"]
mod tests;
