/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The past of an entry, statement by statement (then.rs tells of it): a statement stands from
//! the version that brings it to the one that leaves it out, and it became the statement most
//! like it among those that came with that version. An entry that took the place of another
//! goes on where that one ended.

use crate::index::SearchOpts;
use crate::model::Entry;
use crate::{passes_filters, statement, supersede, trust, AppState};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Of an entry so many versions are read, the newest, and no more once they come to so many
/// bytes; and so many entries that were replaced.
const VERSIONS: usize = 500;
const BYTES: usize = 2_000_000;
const REPLACED: usize = 5;

/// A version of an entry; one without statements when the entry was taken out.
#[derive(Default)]
pub struct Version {
    pub sha: String,
    pub at: i64,
    pub said: Vec<String>,
    pub untrusted: bool,
    pub replaces: Vec<String>,
    /// The end of its term.
    pub term: Option<i64>,
}

/// A statement while it stood in its entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Life {
    pub said: String,
    /// The last version that has it.
    pub sha: String,
    pub from: i64,
    /// When it was left out. None while it stands.
    pub until: Option<i64>,
    pub became: Option<String>,
    /// It went with the whole entry.
    pub taken_out: bool,
    /// Nobody vouched for the last version that has it.
    pub untrusted: bool,
}

/// An entry with its past: its place among the found ones, and since when it is there.
pub struct Past {
    pub key: String,
    pub place: usize,
    pub title: String,
    pub since: i64,
    /// It is older than that: its first versions were not read.
    pub cut: bool,
    pub lives: Vec<Life>,
    /// When each version was written, and its commit; none where the entry was taken out,
    /// replaced, or past its term.
    pub versions: Vec<(i64, Option<String>)>,
}

impl Past {
    /// The version that stood at this second.
    pub fn at(&self, second: i64) -> Option<&str> {
        self.versions.iter().rev().find(|(at, _)| *at <= second)?.1.as_deref()
    }
}

/// What an entry says, statement by statement, its fields among them.
fn statements(entry: &Entry) -> Vec<String> {
    let mut out = vec![entry.title.clone()];
    for text in [&entry.body, &entry.resolution, &entry.detection] {
        out.extend(statement::statements(text).into_iter().map(str::to_string));
    }
    let hosts = entry.hosts.join(", ");
    let fields = [
        ("status", &entry.status),
        ("severity", &entry.severity),
        ("priority", &entry.priority),
        ("assignee", &entry.assignee),
        ("service", &entry.service),
        ("hosts", &hosts),
        ("event date", &entry.event_date),
    ];
    out.extend(fields.iter().filter(|(_, value)| !value.is_empty()).map(|(name, value)| format!("{name}: {value}")));
    out
}

/// How long each statement of these versions, the oldest first, stood.
pub fn lives(versions: &[Version]) -> Vec<Life> {
    let mut out: Vec<Life> = vec![];
    let mut standing: HashMap<Rc<str>, usize> = HashMap::new();
    // most statements go on from version to version, and are boiled down once
    let mut gists: HashMap<&str, Rc<str>> = HashMap::new();
    for version in versions {
        let gist = |said: &'_ String| statement::gist(said).into();
        let here: Vec<(Rc<str>, &String)> = version.said.iter().map(|said| (gists.entry(said).or_insert_with(|| gist(said)).clone(), said)).collect();
        let new: Vec<&str> = here.iter().filter(|(gist, _)| !standing.contains_key(gist)).map(|(_, said)| said.as_str()).collect();
        let still: HashSet<&Rc<str>> = here.iter().map(|(gist, _)| gist).collect();
        standing.retain(|gist, at| {
            let stays = still.contains(gist);
            if !stays {
                out[*at].until = Some(version.at);
                out[*at].became = statement::successor(&out[*at].said, &new).map(str::to_string);
                out[*at].taken_out = version.said.is_empty();
            }
            stays
        });
        for (gist, said) in here {
            let at = *standing.entry(gist).or_insert_with(|| {
                out.push(Life { said: said.clone(), from: version.at, ..Default::default() });
                out.len() - 1
            });
            out[at].sha = version.sha.clone();
            out[at].untrusted = version.untrusted;
        }
    }
    out
}

/// Past its term an entry says nothing until it is written again: an empty version stands there.
/// The newest of them held until `end`.
pub fn gaps(versions: &mut Vec<Version>, end: i64) {
    for n in (1..=versions.len()).rev() {
        let (version, next) = (&versions[n - 1], versions.get(n).map_or(end, |next| next.at));
        if let Some(at) = version.term.map(|term| term.max(version.at)).filter(|at| *at < next) {
            versions.insert(n, Version { at, ..Default::default() });
        }
    }
}

/// What was read of an entry.
#[derive(Default)]
struct Read {
    /// The oldest first.
    versions: Vec<Version>,
    /// There are older ones.
    cut: bool,
    title: String,
}

/// The versions of `key`, up to the version `last` when one is given.
fn versions(st: &AppState, key: &str, last: Option<&str>) -> Result<Read> {
    let (all, texts) = (st.history_cached(key)?, st.store.versions()?);
    let newest = last.and_then(|last| all.iter().position(|v| v.sha.starts_with(last))).unwrap_or(0);
    let (mut out, mut bytes, mut named) = (Read::default(), 0, false);
    for version in &all[newest..] {
        if out.versions.len() == VERSIONS || bytes > BYTES {
            out.cut = true;
            break;
        }
        let at = chrono::DateTime::parse_from_rfc3339(&version.committed_at)?.timestamp();
        let mut now = Version { sha: version.sha.clone(), at, ..Default::default() };
        if version.change != "deleted" {
            let read = texts.read(version)?;
            now.said = statements(&read);
            now.untrusted = read.origin == trust::UNTRUSTED;
            now.term = chrono::DateTime::parse_from_rfc3339(&read.expires).map(|t| t.timestamp()).ok();
            now.replaces = read.supersedes;
            bytes += read.body.len() + read.resolution.len() + read.detection.len();
            // as it was called last
            if !std::mem::replace(&mut named, true) {
                out.title = read.title;
            }
        }
        out.versions.push(now);
    }
    out.versions.reverse();
    Ok(out)
}

/// The version an entry was replaced at, and the version of the other one that did it.
type Replaced = (String, Version);

fn replaced(st: &AppState, key: &str) -> Result<Option<Replaced>> {
    let Some(by) = st.index.replaced(key) else { return Ok(None) };
    let theirs = versions(st, &by.by, None)?.versions;
    let named = |v: &Version| v.replaces.iter().filter_map(|raw| supersede::named(raw)).find(|(old, _)| *old == key).map(|(_, sha)| sha.to_string());
    // the first version that says so
    Ok(theirs.into_iter().find_map(|v| Some((named(&v)?, v))))
}

/// Whether an entry was written once, in no other's place, and holds: then its hit says when
/// all of it began.
pub fn once(st: &AppState, key: &str) -> Result<bool> {
    let any = SearchOpts { expired: true, superseded: true, ..Default::default() };
    let alone = st.index.get_live(key, &any)?.is_some_and(|hit| hit.supersedes.is_empty() && !hit.expired);
    Ok(alone && st.index.replaced(key).is_none() && st.history_cached(key)?.len() == 1)
}

/// The past of these entries, each with its place among the found ones, and of those they took
/// the place of.
pub fn past(st: &AppState, keys: Vec<(usize, String)>, opts: &SearchOpts) -> Result<Vec<Past>> {
    let mut out: Vec<Past> = vec![];
    let mut seen: HashSet<String> = keys.iter().map(|(_, key)| key.clone()).collect();
    let most = seen.len() + REPLACED;
    let mut todo: Vec<(usize, String, Option<Replaced>)> = keys.into_iter().map(|(place, key)| (place, key, None)).collect();
    let hidden = SearchOpts { superseded: true, ..opts.clone() };
    while let Some((place, key, by)) = todo.pop() {
        let by = match by {
            Some(by) => Some(by),
            None => replaced(st, &key)?,
        };
        let Read { mut versions, cut, title } = versions(st, &key, by.as_ref().map(|(sha, _)| sha.as_str()))?;
        for version in &versions {
            for (old, sha) in version.replaces.iter().filter_map(|raw| supersede::named(raw)) {
                // it is told of only where a search for it would be: one deleted since by what
                // it was when it was replaced
                let shown = || match st.index.get_live(old, &hidden)? {
                    None => st.index.get_version(old, sha),
                    live => Ok(live),
                };
                if seen.len() < most && !seen.contains(old) && shown()?.is_some_and(|hit| passes_filters(opts, &hit)) {
                    seen.insert(old.to_string());
                    let by = Version { sha: version.sha.clone(), at: version.at, said: version.said.clone(), ..Default::default() };
                    todo.push((place, old.to_string(), Some((sha.to_string(), by))));
                }
            }
        }
        let since = versions.first().map_or(0, |v| v.at);
        let replaced = by.as_ref().map(|(_, by)| by.at);
        gaps(&mut versions, replaced.unwrap_or(chrono::Utc::now().timestamp() + 1));
        let written = versions.iter().map(|v| (v.at, (!v.said.is_empty()).then(|| v.sha.clone())));
        let written = written.chain(replaced.map(|at| (at, None))).collect();
        versions.extend(by.map(|(_, by)| by));
        let mut lives = lives(&versions);
        if replaced.is_some() {
            // what went on in the entry that replaced it is told there
            let end = versions.last().map_or(0, |v| v.at);
            lives.retain(|life| life.until.is_some() && life.from <= end);
        }
        out.push(Past { key, place, title, since, cut, lives, versions: written });
    }
    out.sort_by_key(|past| past.place);
    Ok(out)
}
