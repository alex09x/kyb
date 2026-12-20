/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Whether a commit carries an agent's edit: the edit is split per file (Write, Edit,
//! MultiEdit, str_replace, apply_patch), and each part is checked against what the commit
//! changed in that very file. A line the journal masked or cut proves nothing either way,
//! and neither does a line without a letter or digit (`}`): it would tie anything to anything.

use super::git::Repo;
use super::{language, redact};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

/// What one edit did to one file.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Piece {
    /// the path as the tool named it (absolute or relative); None: the edit's own file
    pub file: Option<String>,
    /// the whole new content (Write)
    pub whole: Option<String>,
    /// lines the edit added and removed, a line kept as context counted out
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

fn count(t: &str) -> HashMap<&str, i64> {
    let mut m: HashMap<&str, i64> = HashMap::new();
    for l in t.lines() {
        *m.entry(l).or_default() += 1;
    }
    m
}

fn diff_lines(new: &str, old: &str) -> (Vec<String>, Vec<String>) {
    let (mut o, mut n) = (count(old), count(new));
    let added = new.lines().filter(|l| o.get_mut(l).is_none_or(|c| (*c -= 1, *c < 0).1)).map(String::from).collect();
    let removed = old.lines().filter(|l| n.get_mut(l).is_none_or(|c| (*c -= 1, *c < 0).1)).map(String::from).collect();
    (added, removed)
}

/// A Codex patch or a unified diff: its lines per file.
fn patch_pieces(patch: &str) -> Vec<Piece> {
    let mut out: Vec<Piece> = vec![];
    for l in patch.lines() {
        let header =
            ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "+++ b/", "--- a/"].iter().find_map(|h| l.strip_prefix(h));
        if let Some(p) = header {
            if !out.last().is_some_and(|x| x.file.as_deref() == Some(p.trim())) {
                out.push(Piece { file: Some(p.trim().to_string()), ..Default::default() });
            }
            continue;
        }
        if l.starts_with("+++") || l.starts_with("---") || l.starts_with("*** ") {
            continue;
        }
        let Some(cur) = out.last_mut() else { continue };
        if let Some(a) = l.strip_prefix('+') {
            cur.added.push(a.to_string());
        } else if let Some(r) = l.strip_prefix('-') {
            cur.removed.push(r.to_string());
        }
    }
    out
}

/// The parts of a recorded tool input; none for an input cut at the journal's limit.
pub(super) fn pieces(input: &str) -> Vec<Piece> {
    let Ok(v) = serde_json::from_str::<Value>(input) else {
        // a raw patch string, whole unless clipped
        let clipped = input.trim_end().ends_with("more chars]") && input.contains("… [");
        return if clipped { vec![] } else { patch_pieces(input) };
    };
    let mut out = vec![];
    let file = |e: &Value| e["file_path"].as_str().or(e["path"].as_str()).or(e["filePath"].as_str()).map(String::from);
    for e in std::iter::once(&v).chain(v["edits"].as_array().into_iter().flatten()) {
        let f = file(e).or_else(|| file(&v));
        if let Some(c) = e["content"].as_str() {
            out.push(Piece { file: f.clone(), whole: Some(c.to_string()), ..Default::default() });
        }
        for (new, old) in [("new_string", "old_string"), ("new_str", "old_str"), ("new_source", "")] {
            if e.get(new).is_some() || (!old.is_empty() && e.get(old).is_some()) {
                let (added, removed) = diff_lines(e[new].as_str().unwrap_or(""), e[old].as_str().unwrap_or(""));
                out.push(Piece { file: f.clone(), whole: None, added, removed });
            }
        }
    }
    if let Some(p) = v["input"].as_str().or(v["patch"].as_str()).or(v.as_str()) {
        out.extend(patch_pieces(p));
    }
    out
}

/// A line that can stand as evidence: not masked, not replaced by the language filter, and
/// with a letter or a digit in it.
fn telling(l: &str) -> bool {
    !l.contains(redact::MASK) && !l.contains(language::WORD) && !l.contains(language::TEXT) && l.chars().any(char::is_alphanumeric)
}

fn same_file(named: &str, rel: &str) -> bool {
    named == rel || named.ends_with(&format!("/{rel}"))
}

/// Whether commit `head` makes the change one of `pieces` describes, in the file it names:
/// a Write's content is the file's content; an edit's every telling added line is among the
/// lines the commit adds there (its removed lines, for an edit that only removed). `own` is
/// the file an edit without a path of its own was recorded for.
pub(super) fn kept(repo: &Repo, head: &str, pieces: &[Piece], own: &BTreeSet<String>, changed: &BTreeSet<String>) -> bool {
    let mut diffs: HashMap<String, (BTreeSet<String>, BTreeSet<String>)> = HashMap::new();
    let mut diff_of = |f: &str| -> (BTreeSet<String>, BTreeSet<String>) {
        diffs
            .entry(f.to_string())
            .or_insert_with(|| {
                let d = repo.git(&[
                    "diff",
                    "--no-ext-diff",
                    "--no-color",
                    "--text",
                    "--no-textconv",
                    "-U0",
                    &format!("{head}^"),
                    head,
                    "--",
                    &format!(":(literal){f}"),
                ]);
                // hunk lines only: a header ("+++ b/x") comes before the first "@@"
                let hunks: Vec<&str> = d.lines().skip_while(|l| !l.starts_with("@@")).collect();
                let side = |s: char| hunks.iter().filter_map(|l| l.strip_prefix(s)).map(|l| l.trim_end_matches('\r').to_string()).collect();
                (side('+'), side('-'))
            })
            .clone()
    };
    pieces.iter().any(|p| {
        let targets: Vec<&String> = match &p.file {
            Some(n) => changed.iter().filter(|f| same_file(n, f)).collect(),
            None => changed.iter().filter(|f| own.contains(*f)).collect(),
        };
        targets.into_iter().any(|f| {
            if let Some(w) = &p.whole {
                if !w.lines().all(telling_or_blank) {
                    return false; // masked or filtered: the content cannot be compared
                }
                return repo.git(&["cat-file", "-p", &format!("{head}:{f}")]).trim_end() == w.trim_end();
            }
            let (plus, minus) = diff_of(f);
            let added: Vec<&String> = p.added.iter().filter(|l| telling(l)).collect();
            if !added.is_empty() {
                return added.iter().all(|l| plus.contains(l.trim_end_matches('\r')));
            }
            let removed: Vec<&String> = p.removed.iter().filter(|l| telling(l)).collect();
            p.added.iter().all(|l| l.trim().is_empty())
                && !removed.is_empty()
                && removed.iter().all(|l| minus.contains(l.trim_end_matches('\r')))
        })
    })
}

fn telling_or_blank(l: &str) -> bool {
    !l.contains(redact::MASK) && !l.contains(language::WORD) && !l.contains(language::TEXT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_splits_per_file() {
        let p = pieces(r#"{"file_path":"/w/a.rs","old_string":"x\n","new_string":"x\ny\n"}"#);
        assert_eq!(p, vec![Piece { file: Some("/w/a.rs".into()), whole: None, added: vec!["y".into()], removed: vec![] }]);
        let p = pieces(r#"{"file_path":"/w/a.rs","edits":[{"old_string":"gone line","new_string":""}]}"#);
        assert_eq!(p[0].removed, vec!["gone line".to_string()]);
        assert_eq!(p[0].file.as_deref(), Some("/w/a.rs"));
        let p = pieces(r#"{"path":"a.rs","old_str":"old","new_str":"new"}"#);
        assert_eq!((p[0].added.clone(), p[0].removed.clone()), (vec!["new".to_string()], vec!["old".to_string()]));
        let patch = "*** Begin Patch\n*** Update File: one.txt\n@@\n+agent text\n*** Update File: two.txt\n@@\n+other text\n-old two\n*** End Patch";
        let p = pieces(patch);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].file.as_deref(), p[0].added.clone()), (Some("one.txt"), vec!["agent text".to_string()]));
        assert_eq!((p[1].added.clone(), p[1].removed.clone()), (vec!["other text".to_string()], vec!["old two".to_string()]));
        assert!(pieces("*** Begin Patch\n+cut… [120 more chars]").is_empty());
    }
}
