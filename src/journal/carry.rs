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
    /// the patch deleted the file
    pub deleted: bool,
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

/// A Codex patch or a unified diff: its lines per file. `+++ b/` and `--- a/` name a file
/// only in a unified diff; in a Codex patch they are an added `++x` or a removed `--x`.
fn patch_pieces(patch: &str) -> Vec<Piece> {
    let unified = patch.starts_with("--- ") || patch.starts_with("diff --git") || patch.contains("\n@@ -");
    let mut out: Vec<Piece> = vec![];
    for l in patch.lines() {
        let mut header = ["*** Update File: ", "*** Add File: ", "*** Delete File: "].iter().find_map(|h| l.strip_prefix(h));
        if unified && header.is_none() {
            header = ["+++ b/", "--- a/"].iter().find_map(|h| l.strip_prefix(h));
        }
        if let Some(p) = header {
            let p = p.trim();
            if !out.last().is_some_and(|x| x.file.as_deref() == Some(p)) {
                out.push(Piece { file: Some(p.to_string()), ..Default::default() });
            }
            if l.starts_with("*** Delete File: ") {
                if let Some(x) = out.last_mut() {
                    x.deleted = true;
                }
            }
            continue;
        }
        if l.starts_with("*** ") || (unified && (l.starts_with("+++ ") || l.starts_with("--- "))) {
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
                out.push(Piece { file: f.clone(), added, removed, ..Default::default() });
            }
        }
    }
    if let Some(p) = patch_of(&v) {
        out.extend(patch_pieces(p));
    }
    out
}

/// The patch text of an apply_patch call. Codex sends it as `tool_input.command`; older
/// payloads and the tests used `input` or `patch`. A shell command is never a patch.
pub(super) fn patch_of(input: &Value) -> Option<&str> {
    input["patch"]
        .as_str()
        .or(input["input"].as_str())
        .or(input["command"].as_str().filter(|c| c.trim_start().starts_with("*** Begin Patch")))
        .or(input.as_str())
}

fn telling_or_blank(l: &str) -> bool {
    !l.contains(redact::MASK) && !l.contains(language::WORD) && !l.contains(language::TEXT)
}

/// A line that can stand as evidence: not masked, not replaced by the language filter, and
/// with a letter or a digit in it.
fn telling(l: &str) -> bool {
    telling_or_blank(l) && l.chars().any(char::is_alphanumeric)
}

/// A path with `.` and `..` resolved and no leading `./`, so `./foo.rs` is `foo.rs`.
fn normal(p: &str) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for c in std::path::Path::new(p).components() {
        match c {
            Component::CurDir => {}
            // a `..` above where the path started stays: `../foo` from `dir/sub` is not `foo`
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Whether a path a tool named is the repository file `rel`: an absolute path under the
/// checkout, or a relative one, exactly (`src/foo` is never `foo`).
fn same_file(repo: &Repo, named: &str, rel: &str) -> bool {
    let p = normal(named);
    if !p.is_absolute() {
        return p == std::path::Path::new(rel);
    }
    let top = repo.top.canonicalize().unwrap_or_else(|_| repo.top.clone());
    // through a symlink too, the way capture resolved it: the path as named (a `..` after a
    // link goes up from where the link points), else its folder when the file is gone
    let named = std::path::Path::new(named);
    let real = std::fs::canonicalize(named).ok().or_else(|| Some(std::fs::canonicalize(named.parent()?).ok()?.join(named.file_name()?)));
    p == normal(&repo.top.join(rel).to_string_lossy()) || p == top.join(rel) || real.is_some_and(|r| r == top.join(rel))
}

type Lines = HashMap<String, usize>;

/// The lines `head` adds and removes in `f` against its first parent (a root commit against
/// nothing), each as often as it does.
fn diff_of(repo: &Repo, head: &str, f: &str) -> (Lines, Lines) {
    let d = repo.git(&[
        "diff-tree",
        "-p",
        "--root",
        "-m",
        "--first-parent",
        "--no-commit-id",
        "--no-ext-diff",
        "--no-color",
        "--text",
        "--no-textconv",
        "-U0",
        head,
        "--",
        &format!(":(literal){f}"),
    ]);
    // hunk lines only: a header ("+++ b/x") comes before the first "@@"
    let hunks: Vec<&str> = d.lines().skip_while(|l| !l.starts_with("@@")).collect();
    let side = |s: char| {
        let mut m = Lines::new();
        for l in hunks.iter().filter_map(|l| l.strip_prefix(s)) {
            *m.entry(l.trim_end_matches('\r').to_string()).or_default() += 1;
        }
        m
    };
    (side('+'), side('-'))
}

/// Whether every one of `want` is among `have`, as often as `want` holds it.
fn within(want: &[&String], have: &Lines) -> bool {
    let mut need: HashMap<&str, usize> = HashMap::new();
    for l in want {
        *need.entry(l.trim_end_matches('\r')).or_default() += 1;
    }
    need.iter().all(|(l, n)| have.get(*l).is_some_and(|h| h >= n))
}

/// The repository files a piece is about, among the ones the commit changed: those the edit
/// was recorded for (`own`, resolved from where the agent worked); a patch's path picks
/// among them, exactly, or as a path relative to a subdirectory.
fn targets<'a>(repo: &Repo, p: &Piece, own: &BTreeSet<String>, changed: &'a BTreeSet<String>) -> Vec<&'a String> {
    let mine: Vec<&String> = changed.iter().filter(|f| own.contains(*f)).collect();
    let Some(n) = &p.file else { return mine };
    if std::path::Path::new(n).is_absolute() {
        return mine.into_iter().filter(|f| same_file(repo, n, f)).collect();
    }
    // a relative name: from the top (exactly), or from a subdirectory, below it (`foo.rs` from
    // `sub` is `sub/foo.rs`) or above it (`../foo.rs` from `sub` is `foo.rs`, or any `x/foo.rs`
    // from deeper down)
    let norm = normal(n);
    let up = norm.starts_with("..");
    let rest: std::path::PathBuf = norm.components().skip_while(|c| matches!(c, std::path::Component::ParentDir)).collect();
    let rest = rest.to_string_lossy().to_string();
    let fits = |f: &String| same_file(repo, n, f) || f.ends_with(&format!("/{rest}")) || (up && *f == rest);
    // among every file the edit was recorded for: when two fit (`../foo` and `../x/foo` from
    // `a/b`, `foo` and `../foo` from `a`), which one is unknown, and the piece checks nothing
    // rather than the wrong one
    if own.iter().filter(|f| fits(f)).count() > 1 {
        return vec![];
    }
    mine.into_iter().filter(|f| fits(f)).collect()
}

/// What one piece says about `head` in file `f`: Some(true) carried, Some(false)
/// contradicted, None nothing checkable (masked, filtered, or no line with a letter or digit).
/// A Write: its telling lines are in the file as committed (a hand may have changed others
/// since) and the commit adds at least one. An edit: its telling added lines are among the
/// commit's added lines there, else its telling removed lines among the removed ones. A
/// deleted file is gone.
fn piece_verdict(repo: &Repo, head: &str, p: &Piece, f: &str, diffs: &mut HashMap<String, (Lines, Lines)>) -> Option<bool> {
    let at_head = repo.git_checked(&["cat-file", "-p", &format!("{head}:{f}")]);
    if p.deleted {
        return Some(at_head.is_err());
    }
    let (plus, minus) = diffs.entry(f.to_string()).or_insert_with(|| diff_of(repo, head, f));
    if let Some(w) = &p.whole {
        let wrote: Vec<&str> = w.lines().filter(|l| telling(l)).collect();
        if wrote.is_empty() {
            // an empty file written on purpose can be checked; masked or bare-symbol content not
            // (and only when the commit makes it so: creates it or takes its lines away)
            if w.lines().all(|l| l.trim().is_empty()) {
                let made = !minus.is_empty() || repo.git_checked(&["cat-file", "-e", &format!("{head}^:{f}")]).is_err();
                // byte for byte
                return Some(made && at_head.is_ok_and(|t| t == *w));
            }
            return None;
        }
        let Ok(text) = at_head else { return Some(false) };
        let mut has = Lines::new();
        for l in text.lines() {
            *has.entry(l.trim_end_matches('\r').to_string()).or_default() += 1;
        }
        let wrote: Vec<String> = wrote.into_iter().map(String::from).collect();
        let refs: Vec<&String> = wrote.iter().collect();
        return Some(within(&refs, &has) && wrote.iter().any(|l| plus.contains_key(l.trim_end_matches('\r'))));
    }
    let added: Vec<&String> = p.added.iter().filter(|l| telling(l)).collect();
    if !added.is_empty() {
        return Some(within(&added, plus));
    }
    // else the removals, with whatever visible added lines there are (a closing brace, `);`) added too:
    // only masked or filtered additions are left out
    let removed: Vec<&String> = p.removed.iter().filter(|l| telling(l)).collect();
    let shown: Vec<&String> = p.added.iter().filter(|l| telling_or_blank(l) && !l.trim().is_empty()).collect();
    (!removed.is_empty()).then(|| within(&removed, minus) && within(&shown, plus))
}

/// Whether commit `head` carries an edit made of `pieces`, judged only by the pieces about
/// the files in `changed`: Some(true) when one of them is carried, Some(false) when the
/// checkable ones all are contradicted, None when none of them can be checked.
pub(super) fn verdict(repo: &Repo, head: &str, pieces: &[Piece], own: &BTreeSet<String>, changed: &BTreeSet<String>) -> Option<bool> {
    let mut diffs: HashMap<String, (Lines, Lines)> = HashMap::new();
    let mut seen = None;
    for p in pieces {
        for f in targets(repo, p, own, changed) {
            match piece_verdict(repo, head, p, f, &mut diffs) {
                Some(true) => return Some(true),
                Some(false) => seen = Some(false),
                None => {}
            }
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_splits_per_file() {
        let p = pieces(r#"{"file_path":"/w/a.rs","old_string":"x\n","new_string":"x\ny\n"}"#);
        assert_eq!(p, vec![Piece { file: Some("/w/a.rs".into()), added: vec!["y".into()], ..Default::default() }]);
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
        let p = pieces("*** Begin Patch\n*** Update File: c.c\n@@\n+++counter;\n---gone;\n*** Delete File: old.txt\n*** End Patch");
        assert_eq!((p[0].added.clone(), p[0].removed.clone()), (vec!["++counter;".to_string()], vec!["--gone;".to_string()]));
        assert!(p[1].deleted && p[1].file.as_deref() == Some("old.txt"));
    }

    #[test]
    fn a_path_keeps_the_parent_steps_it_cannot_resolve() {
        assert_eq!(normal("./src/../foo.rs"), std::path::PathBuf::from("foo.rs"));
        assert_eq!(normal("../foo.rs"), std::path::PathBuf::from("../foo.rs"));
        assert_eq!(normal("a/../../foo.rs"), std::path::PathBuf::from("../foo.rs"));
    }
}
