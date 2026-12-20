/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The journal's git notes: one per linked commit, naming the sessions and spans that made
//! it; read in bulk, parsed when git joined two, and written as one object.

use super::git::{Repo, NOTES_REF};
use super::link::Span;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Which commits have a note, and its blob: listed once, then read for any set of commits.
pub(super) struct NoteList(HashMap<String, String>);

impl Repo {
    pub(super) fn note_list(&self) -> NoteList {
        NoteList(
            self.git(&["notes", "--ref", NOTES_REF, "list"])
                .lines()
                .filter_map(|l| l.split_once(' '))
                .map(|(b, c)| (c.trim().to_string(), b.to_string()))
                .collect(),
        )
    }

    /// The notes of `commits` that have one, in one git run whatever their number: a hook
    /// reading every commit of a long session must not start a process per commit.
    pub(super) fn read_notes(&self, list: &NoteList, commits: &[String]) -> HashMap<String, String> {
        let want: HashSet<&str> = commits.iter().map(String::as_str).collect();
        let blobs: Vec<(String, String)> = want.iter().filter_map(|c| Some((list.0.get(*c)?.clone(), c.to_string()))).collect();
        let mut out = HashMap::new();
        if blobs.is_empty() {
            return out;
        }
        let input: String = blobs.iter().map(|(b, _)| format!("{b}\n")).collect();
        let raw = self.git_input(&["cat-file", "--batch"], &input);
        let mut rest = raw.as_str();
        for (_, commit) in &blobs {
            // "<sha> blob <size>\n<content>\n"
            let Some((header, body)) = rest.split_once('\n') else { break };
            let Some(size) = header.rsplit(' ').next().and_then(|s| s.parse::<usize>().ok()) else { break };
            let Some(text) = body.get(..size) else { break };
            out.insert(commit.clone(), text.trim().to_string());
            rest = body.get(size + 1..).unwrap_or("");
        }
        out
    }
}

/// The JSON objects of a note: one, or two when git joined an amended commit's note with the
/// note post-commit had already written on the new commit.
pub(super) fn note_objects(note: &str) -> Vec<Value> {
    serde_json::Deserializer::from_str(note).into_iter::<Value>().map_while(|v| v.ok()).filter(|v| v.is_object()).collect()
}

/// A note `merge` wrote for a commit made on the server.
pub(super) fn is_merge_note(note: &str) -> bool {
    note_objects(note).iter().any(|n| n["merged"] == true)
}

/// Every session a note ties its commit to, with its spans: each entry of a merge note's
/// `sessions`, else the note's own session; all of them in a note git joined.
pub(super) fn note_entries(note: &str) -> Vec<(String, Vec<Span>)> {
    let mut out: Vec<(String, Vec<Span>)> = vec![];
    for v in note_objects(note) {
        let list = v["sessions"].as_array().cloned().unwrap_or_else(|| vec![v.clone()]);
        for e in &list {
            let spans = Span::all(e);
            let Some(s) = e["session"].as_str().filter(|_| !spans.is_empty()) else { continue };
            match out.iter_mut().find(|(x, _)| x == s) {
                Some((_, mine)) => spans.into_iter().for_each(|sp| Span::add_to(mine, sp)),
                None => out.push((s.to_string(), spans)),
            }
        }
    }
    out
}

/// One note object for `entries` (never empty): the first session on top, and the `sessions`
/// list when there are several or `merge` made it.
pub(super) fn note_of(entries: &[(String, Vec<Span>)], merged: bool) -> Value {
    let entry = |s: &str, r: &[Span]| {
        let mut v = Span::json(r);
        v["session"] = Value::from(s);
        v
    };
    let (first, fs) = &entries[0];
    let mut note = entry(first, fs);
    note["kyb_journal"] = json!(1);
    if merged || entries.len() > 1 {
        note["sessions"] = entries.iter().map(|(s, r)| entry(s, r)).collect();
    }
    if merged {
        note["merged"] = json!(true);
    }
    note
}
