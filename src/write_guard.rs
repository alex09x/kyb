/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Which write a client means: a new fact, or a new version of one it has read.
//!
//! `mode: "create"` refuses a key that exists and a fact the base seems to hold
//! already, naming the entries it found. The writer reads them and either updates
//! one of them or says in `distinct_from` that they are different facts. `mode:
//! "update"` needs the `base` it read and keeps the tags and refs left out.
//! `mode: "check"` answers the same question and writes nothing.
//!
//! The server compares texts; it never decides that two of them state one fact and
//! never merges them. Without a mode a write lands as it always did, and the reply
//! says what it wiped or doubled. `KYB_WRITE_MODE` makes a mode mandatory.

use crate::{expiry, index, model, supersede, trust, AppState, Reply, UpsertReq};
use axum::http::StatusCode;
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashSet;

/// How much of the rarer text, by weight of its words, the other one has to share.
const SAME_WORDS: f64 = 0.55;
/// Of each entry only this much text is compared: its head carries the topic.
const COMPARED_CHARS: usize = 600;
const EXCERPT_CHARS: usize = 300;
/// How many of the closest entries are compared, and how many are shown.
const LOOKED_AT: usize = 24;
const SHOWN: usize = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Create,
    Update,
    Check,
}

/// Who has to name a mode, from `KYB_WRITE_MODE`.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Rule {
    /// Nobody: a write without one lands, with warnings.
    #[default]
    Warn,
    /// Calls of the MCP tool. An agent reads the refusal and acts on it.
    Agents,
    /// Every write of a knowledge entry.
    Strict,
}

impl Rule {
    pub fn from_env() -> anyhow::Result<Rule> {
        Self::parse(&std::env::var("KYB_WRITE_MODE").unwrap_or_default())
    }

    fn parse(raw: &str) -> anyhow::Result<Rule> {
        match raw.trim() {
            "" | "warn" => Ok(Rule::Warn),
            "agents" => Ok(Rule::Agents),
            "strict" => Ok(Rule::Strict),
            other => anyhow::bail!("KYB_WRITE_MODE must be warn, agents or strict, got '{other}'"),
        }
    }
}

/// The mode of this request; None for a write that names none and need not.
pub fn mode_of(rule: Rule, r: &UpsertReq) -> Result<Option<Mode>, Reply> {
    let has_base = r.base.as_deref().is_some_and(|b| !b.trim().is_empty());
    let mode = match r.mode.as_deref().map(str::trim).unwrap_or("") {
        "create" => Mode::Create,
        "update" => Mode::Update,
        "check" => Mode::Check,
        // a base says as much as the word would: this is a new version of what was read
        "" if has_base && rule != Rule::Warn => Mode::Update,
        "" if rule == Rule::Strict || (rule == Rule::Agents && r.via_mcp) => {
            return Err(refuse(
                StatusCode::PRECONDITION_REQUIRED,
                "mode",
                "this server needs to know what the write is: mode=create for a new fact, or mode=update \
                 with the base you read for a new version of an entry",
                json!({"key": r.key}),
            ))
        }
        "" => return Ok(None),
        other => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error": format!("mode must be create, update or check, got '{other}'")})),
            ))
        }
    };
    if mode == Mode::Update && !has_base {
        return Err(refuse(
            StatusCode::PRECONDITION_REQUIRED,
            "base",
            "mode=update needs base: read the entry, keep what still holds, and pass its sha",
            json!({"key": r.key}),
        ));
    }
    if mode == Mode::Create && has_base {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "mode=create takes no base; a new version of an entry is mode=update"})),
        ));
    }
    Ok(Some(mode))
}

fn refuse(status: StatusCode, reason: &str, error: &str, more: Value) -> Reply {
    let mut body = json!({"error": error, "reason": reason});
    if let (Some(b), Some(m)) = (body.as_object_mut(), more.as_object()) {
        b.extend(m.clone());
    }
    (status, Json(body))
}

/// An entry that may already state the fact being written.
#[derive(Clone, Serialize)]
pub struct Candidate {
    pub key: String,
    /// What to pass as `base` to update it.
    pub sha: String,
    pub title: String,
    pub tags: Vec<String>,
    pub excerpt: String,
    /// `same_text`, or `close`: the reader decides whether it is the same fact.
    pub relation: &'static str,
    /// The share of words both have, weighted by how rare each word is.
    pub words: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meaning: Option<f64>,
    /// Tagged with nothing the draft is tagged with: shown, and never in the way of a create.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub other_scope: bool,
}

/// The text of a write as the comparison sees it.
#[derive(Clone)]
pub struct Draft {
    pub key: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub refs: Vec<String>,
    /// `expires` counts from the moment of the write.
    pub term_from_now: bool,
    /// Entries the writer has read and found to state something else.
    pub distinct_from: Vec<String>,
}

impl Draft {
    pub fn of(r: &UpsertReq) -> Draft {
        Draft {
            key: r.key.clone(),
            title: r.title.clone(),
            body: r.body.clone(),
            tags: r.tags.clone().unwrap_or_default(),
            refs: r.refs.clone().unwrap_or_default(),
            term_from_now: r.expires.as_deref().is_some_and(expiry::from_now),
            // an entry it replaces was read too, and is not in the way of a create
            distinct_from: r
                .distinct_from
                .iter()
                .map(|k| k.trim())
                .chain(r.supersedes.iter().flatten().filter_map(|s| supersede::named(s)).map(|(key, _)| key))
                .map(String::from)
                .collect(),
        }
    }

    /// Tags carry the scope. Two entries that both have tags and share none usually belong
    /// to different projects, and the same sentence can hold in one and not in the other.
    /// A tag can also be a mere topic, so such an entry is still shown to the writer.
    fn other_scope(&self, tags: &[String]) -> bool {
        !self.tags.is_empty()
            && !tags.is_empty()
            && !self.tags.iter().any(|t| tags.iter().any(|o| o.to_lowercase() == t.trim().to_lowercase()))
    }
}

fn head_of(title: &str, body: &str) -> String {
    format!("{title}\n{}", body.chars().take(COMPARED_CHARS).collect::<String>())
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Keys close to the draft by meaning. Empty without a model. Computed before the
/// writer lock is taken: inference is slow and the lock is one for all writes.
pub async fn by_meaning(st: &AppState, d: &Draft) -> Vec<(String, f32)> {
    let Some(sem) = st.semantic.as_ref() else { return vec![] };
    match sem.search_heads(&d.title, LOOKED_AT).await {
        Ok(scored) => scored.into_iter().filter(|(_, s)| *s >= sem.same_topic).collect(),
        Err(e) => {
            eprintln!("kyb: entries like {} looked up by words only: {e:#}", d.key);
            vec![]
        }
    }
}

/// The live knowledge entries that may state the same fact, closest first. The word
/// side reads the index, so under the writer lock it sees every write before this one.
pub fn candidates(st: &AppState, d: &Draft, near: &[(String, f32)]) -> anyhow::Result<Vec<Candidate>> {
    let text = head_of(&d.title, &d.body);
    let terms = st.index.terms(&text);
    let opts = index::SearchOpts {
        limit: LOOKED_AT,
        kind: Some(model::KIND_KNOWLEDGE.into()),
        ..Default::default()
    };
    // words only, so nothing in the text is read as query syntax
    let query: Vec<&str> = terms.iter().map(String::as_str).collect();
    let mut hits = if query.is_empty() { vec![] } else { st.index.search(&query.join(" "), &opts)? };
    for (key, _) in near {
        if !hits.iter().any(|h| h.key == *key) {
            hits.extend(st.index.get_live(key, &Default::default())?);
        }
    }
    let weight = |words: &mut dyn Iterator<Item = &String>| words.map(|w| st.index.rarity(w)).sum::<f64>();
    let own = weight(&mut terms.iter());
    let same_text = squeezed(&format!("{} {}", d.title, d.body));
    let mut found = vec![];
    let mut seen = HashSet::new();
    for h in hits {
        if h.kind != model::KIND_KNOWLEDGE
            || h.key == d.key
            || d.distinct_from.contains(&h.key)
            || !seen.insert(h.key.clone())
        {
            continue;
        }
        let theirs = st.index.terms(&head_of(&h.title, &h.body));
        let least = own.min(weight(&mut theirs.iter()));
        let words = if least > 0.0 { weight(&mut terms.intersection(&theirs)) / least } else { 0.0 };
        let meaning = near.iter().find(|(k, _)| *k == h.key).map(|(_, s)| *s as f64);
        let same = squeezed(&format!("{} {}", h.title, h.body)) == same_text;
        let other_scope = d.other_scope(&h.tags);
        if !same && words < SAME_WORDS && (meaning.is_none() || other_scope) {
            continue;
        }
        found.push(Candidate {
            other_scope,
            relation: if same { "same_text" } else { "close" },
            excerpt: h.body.chars().take(EXCERPT_CHARS).collect(),
            words: (words * 100.0).round() / 100.0,
            meaning: meaning.map(|m| (m * 100.0).round() / 100.0),
            key: h.key,
            sha: h.sha,
            title: h.title,
            tags: h.tags,
        });
    }
    found.sort_by(|a, b| {
        let rank = |c: &Candidate| ((c.relation == "same_text") as u8 as f64) * 10.0 + c.words + c.meaning.unwrap_or(0.0);
        a.other_scope.cmp(&b.other_scope).then(rank(b).total_cmp(&rank(a))).then(a.key.cmp(&b.key))
    });
    found.truncate(SHOWN);
    Ok(found)
}

/// Refuses a create whose key is taken or whose fact may be in the base. Runs under
/// the writer lock, so of two agents filing one fact at once the second sees the first.
/// Returns the entries that say it under other tags, for the writer to look at.
pub fn guard_create(
    st: &AppState,
    d: &Draft,
    entry: &mut model::Entry,
    near: &[(String, f32)],
) -> Result<Vec<Candidate>, Reply> {
    if let Some(held) = st.store.get_committed(&d.key).map_err(crate::err500)? {
        // "12h" said again a minute later is the same term, not a longer one
        if d.term_from_now && expiry::shortly_before(&held.expires, &entry.expires) {
            entry.expires.clone_from(&held.expires);
        }
        // a client that never saw the reply repeats its own create, and nothing is written
        if held.same_content(entry) {
            return Ok(vec![]);
        }
        let head = st.history_cached(&d.key).map_err(crate::err500)?.first().map(|v| v.sha.clone());
        return Err(refuse(
            StatusCode::CONFLICT,
            "exists",
            &format!(
                "'{}' exists. Read it, keep what still holds, and write again with mode=update and its sha as base",
                d.key
            ),
            json!({"key": d.key, "head": head, "title": held.title}),
        ));
    }
    let found = candidates(st, d, near).map_err(crate::err500)?;
    if found.iter().all(|c| c.other_scope) {
        return Ok(found);
    }
    Err(refuse(
        StatusCode::CONFLICT,
        "candidates",
        "the base may hold this fact already. Read the entries below. If one states it, write a new version of \
         that one: mode=update, its key, its sha as base. If none does, repeat mode=create with their keys in \
         distinct_from. Nothing was written",
        json!({"key": d.key, "candidates": found}),
    ))
}

/// `mode: "check"`: what a create would answer, without writing.
pub async fn check(st: &AppState, d: &Draft, r: &UpsertReq) -> Reply {
    if let Some(bad) = crate::bad_key(&d.key) {
        return bad;
    }
    let mut entry = model::Entry {
        key: d.key.clone(),
        title: d.title.clone(),
        body: d.body.clone(),
        tags: d.tags.clone(),
        refs: d.refs.clone(),
        enforced_by: r.enforced_by.clone().unwrap_or_default(),
        event_date: r.event_date.as_deref().map(str::trim).unwrap_or_default().into(),
        ..Default::default()
    };
    let term = expiry::parse(r.expires.as_deref().unwrap_or_default(), chrono::Utc::now());
    if let Err(e) = term.and_then(|_| entry.validate()) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": e.to_string()})));
    }
    let stored = st.store.get_committed(&d.key).ok().flatten();
    let told = match trust::settle(&mut entry, stored.as_ref(), r.origin.as_deref(), st.lesson_writers) {
        Ok(told) => told,
        Err(refused) => return refused,
    };
    let asked = supersede::Asked { named: r.supersedes.as_deref(), anyway: &r.supersedes_anyway };
    let replaced = match supersede::settle(st, &mut entry, stored.as_ref(), asked) {
        Ok(told) => told,
        Err(refused) => return refused,
    };
    // with what it takes the place of, now that it is settled
    if let Err(e) = entry.validate() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": e.to_string()})));
    }
    let near = by_meaning(st, d).await;
    let gathered = (|| -> anyhow::Result<_> {
        let head = match st.store.get_committed(&d.key)? {
            Some(_) => st.history_cached(&d.key)?.first().map(|v| v.sha.clone()),
            None => None,
        };
        Ok((head, candidates(st, d, &near)?))
    })();
    match gathered {
        Err(e) => crate::err500(e),
        Ok((head, close)) => {
            let verdict = match (&head, close.iter().all(|c| c.other_scope)) {
                (Some(_), _) => "exists",
                (None, false) => "candidates",
                (None, true) => "clear",
            };
            let mut answer = json!({"key": d.key, "verdict": verdict, "head": head, "candidates": close});
            if let Some(told) = told {
                answer["warnings"] = json!([told]);
            }
            if let (Some(a), Some(more)) = (answer.as_object_mut(), replaced.as_object()) {
                a.extend(more.clone());
            }
            (StatusCode::OK, Json(answer))
        }
    }
}

/// After a create without a mode: the entries it may have doubled, as information.
pub async fn point_at_candidates(st: &AppState, d: &Draft, answer: &mut Value) {
    let near = by_meaning(st, d).await;
    match candidates(st, d, &near) {
        Ok(close) if !close.is_empty() => {
            answer["candidates"] = json!(close);
            let said = "the entries in candidates may state this fact already. If one does, update it and retract this one";
            match answer["warnings"].as_array_mut() {
                Some(warnings) => warnings.push(json!(said)),
                None => answer["warnings"] = json!([said]),
            }
        }
        Ok(_) => {}
        Err(e) => eprintln!("kyb: entries like {} not looked up: {e:#}", d.key),
    }
}

/// What a write without a mode did that its author may not have meant.
pub fn warnings(before: Option<&model::Entry>, after: &model::Entry, had_base: bool) -> Vec<String> {
    let Some(old) = before else { return vec![] };
    let mut out = vec![];
    if !had_base {
        out.push(format!(
            "'{}' was replaced without base: a change someone made after you read it would be lost unnoticed. \
             Use mode=update with the sha you read",
            old.key
        ));
    }
    for (name, was, now) in [("tags", &old.tags, &after.tags), ("refs", &old.refs, &after.refs)] {
        let gone: Vec<&str> = was.iter().filter(|x| !now.contains(x)).map(String::as_str).collect();
        if !gone.is_empty() {
            out.push(format!("{name} dropped by this write: {}", gone.join(", ")));
        }
    }
    out
}

/// Said to an agent that sent a long entry again to change a little of it.
pub fn resent(before: Option<&model::Entry>, after: &model::Entry) -> Option<String> {
    const LONG: usize = 3000;
    let old: HashSet<&str> = before?.body.lines().collect();
    let (all, same) = after.body.lines().fold((0, 0), |(all, same), line| {
        let chars = line.chars().count();
        (all + chars, same + if old.contains(line) { chars } else { 0 })
    });
    (all >= LONG && same * 4 >= all * 3)
        .then(|| format!("{same} of {all} characters were sent again unchanged. kyb_edit takes only the changes"))
}

/// The earlier version whose title and body this write brings back, if any: quoting an
/// old text must not pass for news. Looks at the newest versions only.
pub fn restores(st: &AppState, entry: &model::Entry) -> Option<String> {
    const VERSIONS: usize = 30;
    let versions = st.history_cached(&entry.key).ok()?;
    let text = squeezed(&format!("{} {}", entry.title, entry.body));
    versions.iter().skip(1).take(VERSIONS).filter(|v| v.change != "deleted").find_map(|v| {
        let old = st.store.get_at(&entry.key, &v.sha).ok().flatten()?;
        (squeezed(&format!("{} {}", old.title, old.body)) == text).then(|| v.sha.clone())
    })
}

#[cfg(test)]
#[path = "write_guard_tests.rs"]
mod tests;
