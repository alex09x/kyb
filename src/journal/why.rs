/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! `why`: a line -> its commit (git blame) -> the session events that produced it.

use super::capture::clip;
use super::commands::seen;
use super::git::Repo;
use super::link::Span;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// Shorter lines (`}`, `return x;`) are too common to name one edit.
const MIN_LINE_CHARS: usize = 12;

/// What `by_text` found: the session, the events to show, and whether they are shown
/// although out of this checkout's view (the blamed commit carries their linked commit).
type Found = (String, Vec<Span>, bool);

fn read_event(repo: &Repo, sha: &str) -> Value {
    serde_json::from_str(&repo.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")])).unwrap_or_default()
}

/// The start of a JSON string value cut off anywhere, decoded up to its closing quote or the cut.
fn string_prefix(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => break,
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('u') => {
                    let hex: String = it.by_ref().take(4).collect();
                    out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                }
                Some(x) => out.push(x),
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

/// `wrote_line` for an input cut at the limit (no JSON any more): only the new text it still
/// holds counts, decoded: a Write's content, an edit's new string, or a patch's added lines
/// under this file's header. Replaced text never does.
fn cut_wrote_line(input: &str, line: &str, about: &dyn Fn(&Option<String>) -> bool) -> bool {
    let field = |name: &str| input.find(&format!("\"{name}\":\"")).map(|i| string_prefix(&input[i + name.len() + 4..]));
    let names_this = input.find("\"file_path\":\"").or(input.find("\"path\":\"")).is_none_or(|i| {
        let rest = &input[i..];
        let named = string_prefix(&rest[rest.find(":\"").map_or(0, |j| j + 2)..]);
        about(&Some(named))
    });
    for name in ["content", "new_string", "new_str"] {
        if let Some(text) = field(name) {
            return names_this && text.lines().any(|l| l.trim() == line);
        }
    }
    let patch = field("command").filter(|c| c.trim_start().starts_with("*** Begin Patch"));
    let Some(patch) = field("input").or(field("patch")).or(patch) else { return false };
    let mut here = false;
    for l in patch.lines() {
        if let Some(f) = l.strip_prefix("*** Update File: ").or(l.strip_prefix("*** Add File: ")).or(l.strip_prefix("+++ b/")) {
            here = about(&Some(f.trim().to_string()));
        } else if here && l.strip_prefix('+').is_some_and(|a| a.trim() == line) {
            return true;
        }
    }
    false
}

/// Whether an edit's input wrote `line` into `path`: a whole line it added there (not a part
/// of a longer one, `// return x()` is no `return x()`), and in that file's piece of a patch
/// that spans several. An input whose pieces name no file is about the edit's one file.
fn wrote_line(input: &str, path: &str, line: &str) -> bool {
    let about = |f: &Option<String>| {
        f.as_deref().is_none_or(|f| {
            let f = f.trim_start_matches("./");
            f == path || f.ends_with(&format!("/{path}")) || path.ends_with(&format!("/{f}"))
        })
    };
    if input.trim_start().starts_with('{') && serde_json::from_str::<Value>(input).is_err() {
        return cut_wrote_line(input, line, &about);
    }
    super::carry::pieces(input).iter().filter(|p| about(&p.file)).any(|p| {
        p.added.iter().map(String::as_str).chain(p.whole.as_deref().map(str::lines).into_iter().flatten()).any(|l| l.trim() == line)
    })
}

/// The newest edit of `path` that wrote the blamed line's text, as its session and its turn
/// up to the edit; with `within`, only an edit one of those sessions' spans covers. An edit
/// this checkout does not see counts only when its own linked commit is carried by the
/// blamed `commit` (a squash nobody mapped yet), and then that commit's spans are shown: a
/// line main also has must not lead to an unmerged branch's session. `all` sees everything.
fn by_text(
    repo: &Repo,
    db: &Connection,
    all: bool,
    commit: &str,
    blame: &str,
    path: &str,
    within: &[(String, Vec<Span>)],
) -> Option<Found> {
    let text = blame.lines().find_map(|l| l.strip_prefix('\t'))?.trim();
    if text.chars().count() < MIN_LINE_CHARS {
        return None;
    }
    // tool input is stored as JSON text, where quotes and backslashes are escaped
    let escaped = serde_json::to_string(text).ok()?;
    let escaped = &escaped[1..escaped.len() - 1];
    let file = serde_json::to_string(path).ok()?;
    let mut st = db
        .prepare(
            r"SELECT commit_sha, session, seq, COALESCE(worktree, ''), COALESCE(branch, ''),
                     commit_sha IN (SELECT commit_sha FROM visible_events)
              FROM events WHERE type = 'edit' AND files LIKE ?3 ESCAPE '\' AND (instr(text, ?1) > 0 OR instr(text, ?2) > 0)
              ORDER BY at DESC",
        )
        .ok()?;
    let like = format!("%{}%", super::index::like_literal(&file));
    type Row = (String, String, i64, String, String, bool);
    let rows: Vec<Row> = st
        .query_map(params![text, escaped, like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .ok()?
        .filter_map(|r| r.ok())
        .collect();
    let inside = |r: &Row| within.is_empty() || within.iter().any(|(w, sp)| *w == r.1 && sp.iter().any(|x| x.covers(r.2, &r.3, &r.4)));
    for r in rows.iter().filter(|r| inside(r)) {
        // the text must be in what the edit wrote, not only in the text it replaced or its output
        let ev = read_event(repo, &r.0);
        if !(ev["data"]["files"].as_array().is_some_and(|f| f.iter().any(|x| x == path))
            && wrote_line(ev["data"]["input"].as_str().unwrap_or(""), path, text))
        {
            continue;
        }
        if all || r.5 {
            let t = super::query::events_table(all);
            let start: i64 = db
                .query_row(
                    // the request on the edit's own worktree and branch: a later prompt elsewhere
                    // would start a span its filter then empties
                    &format!(
                        "SELECT COALESCE(MAX(seq), ?2) FROM {t} WHERE session = ?1 AND type = 'prompt' AND seq <= ?2
                         AND COALESCE(worktree, '') = ?3 AND COALESCE(branch, '') = ?4"
                    ),
                    params![r.1, r.2, r.3, r.4],
                    |x| x.get(0),
                )
                .ok()?;
            return Some((r.1.clone(), vec![Span { first: start, last: r.2, worktree: r.3.clone(), branch: Some(r.4.clone()) }], false));
        }
        // out of view: only through a linked commit of its own that `commit` carries
        if let Some(spans) = carried_link(repo, db, commit, path, text, r) {
            return Some((r.1.clone(), spans, true));
        }
    }
    None
}

/// The spans of a commit event of the edit's session that covers the edit, whose commit
/// changed `path` to a content holding the line, and which `commit` carries. Only spans that
/// name their branch: a link from before branches were recorded may hold another branch's
/// prompts between its ends.
fn carried_link(
    repo: &Repo,
    db: &Connection,
    commit: &str,
    path: &str,
    text: &str,
    r: &(String, String, i64, String, String, bool),
) -> Option<Vec<Span>> {
    let mut st = db.prepare("SELECT commit_sha, head FROM events WHERE session = ?1 AND type = 'commit' AND seq > ?2 ORDER BY seq").ok()?;
    let links: Vec<(String, String)> =
        st.query_map(params![r.1, r.2], |x| Ok((x.get(0)?, x.get(1)?))).ok()?.filter_map(|x| x.ok()).collect();
    links.into_iter().find_map(|(sha, head)| {
        let spans: Vec<Span> = Span::all(&read_event(repo, &sha)["data"]).into_iter().filter(|s| s.branch.is_some()).collect();
        if !spans.iter().any(|s| s.covers(r.2, &r.3, &r.4)) {
            return None;
        }
        let touched = repo.git(&[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            "--root",
            "-m",
            "--first-parent",
            &head,
            "--",
            &format!(":(literal){path}"),
        ]);
        let holds = repo.git(&["cat-file", "-p", &format!("{head}:{path}")]).lines().any(|l| l.trim() == text);
        // `carries` refuses a linked commit made on top of the blamed one (a branch that put
        // an old line back)
        (!touched.trim().is_empty() && holds && super::merge::carries(repo, commit, &head)).then_some(spans)
    })
}

/// Whether a journal event (from git) is one of `spans`.
fn covered(spans: &[Span], e: &Value) -> bool {
    e["seq"]
        .as_i64()
        .is_some_and(|q| spans.iter().any(|s| s.covers(q, e["worktree"].as_str().unwrap_or(""), e["branch"].as_str().unwrap_or(""))))
}

/// Which of a merge note's sessions made the blamed line: the one whose edit wrote its text,
/// else the first whose linked spans edited the file.
fn of_merge(
    repo: &Repo,
    db: &Connection,
    all_scope: bool,
    commit: &str,
    blame: &str,
    path: &str,
    all: &[Value],
) -> Option<(String, Vec<Span>)> {
    let ranges: Vec<(String, Vec<Span>)> =
        all.iter().filter_map(|s| Some((s["session"].as_str()?.to_string(), Span::all(s)))).filter(|(_, sp)| !sp.is_empty()).collect();
    if let Some((s, _, _)) = by_text(repo, db, all_scope, commit, blame, path, &ranges) {
        if let Some(r) = ranges.iter().find(|r| r.0 == s) {
            return Some(r.clone());
        }
    }
    ranges.into_iter().find(|(s, spans)| {
        repo.events(&Repo::ref_for(s)).into_iter().any(|(_, e)| {
            e["type"] == "edit" && covered(spans, &e) && e["data"]["files"].as_array().is_some_and(|f| f.iter().any(|x| x == path))
        })
    })
}

/// Line -> commit (git blame) -> note -> the session events that produced it; without a
/// note, the edit that wrote the line's text. Only events this checkout sees.
pub fn why(repo: &Repo, path: &str, line: u32) -> Value {
    match super::index::open(repo) {
        Ok(db) => why_in(repo, &db, path, line, false),
        Err(e) => json!({"error": format!("{e:#}")}),
    }
}

/// `why` on an open index; with `all`, every branch's events.
pub fn why_in(repo: &Repo, db: &Connection, path: &str, line: u32, all: bool) -> Value {
    let blame = repo.git(&["blame", "-L", &format!("{line},{line}"), "--porcelain", "--", path]);
    let Some(commit) = blame.split_whitespace().next() else {
        return json!({"error": format!("cannot blame {path}:{line}")});
    };
    let mut out = json!({"file": path, "line": line, "commit": commit,
                         "subject": repo.git(&["log", "-1", "--format=%s", commit]).trim(), "session": null});
    let note = repo.read_note(commit);
    // events the blamed commit itself carries are shown even when this checkout's scope does
    // not reach their session's branch
    let mut carried = false;
    let (session, spans) = if note.is_empty() {
        // no link on this commit: a squash or rebase on the server made a new one. The edit
        // that wrote the line still holds its text.
        let Some((session, spans, via)) = by_text(repo, db, all, commit, &blame, path, &[]) else { return out };
        out["matched_by"] = Value::from("line text");
        carried = via;
        (session, spans)
    } else {
        let n: Value = serde_json::from_str(&note).unwrap_or(Value::Null);
        let spans = Span::all(&n);
        let Some(session) = n["session"].as_str().filter(|_| !spans.is_empty()) else {
            out["note"] = Value::from(note);
            return out;
        };
        let all_scope = all;
        match n["sessions"].as_array().filter(|s| s.len() > 1) {
            Some(every) => {
                out["sessions"] = every.iter().map(|s| s["session"].clone()).collect();
                of_merge(repo, db, all_scope, commit, &blame, path, every).unwrap_or((session.to_string(), spans))
            }
            None => (session.to_string(), spans),
        }
    };
    let session = session.as_str();
    out["session"] = Value::from(session);
    // the whole linked range from git, not show's first page: a long output early in the
    // range must not hide the prompts and edits after it
    // a scope that cannot be read shows nothing rather than everything
    let seen = if all || carried { None } else { Some(seen(db, session).unwrap_or_default()) };
    let visible = |e: &Value| seen.as_ref().is_none_or(|s| e["seq"].as_i64().is_some_and(|q| s.contains(&q)));
    let evs: Vec<Value> =
        repo.events(&Repo::ref_for(session)).into_iter().map(|(_, e)| e).filter(|e| covered(&spans, e) && visible(e)).collect();
    out["prompts"] = evs.iter().filter(|e| e["type"] == "prompt").map(|e| Value::from(clip(&e["data"]["prompt"], 500))).collect();
    out["edits"] = evs
        .iter()
        .filter(|e| e["type"] == "edit" && e["data"]["files"].as_array().is_some_and(|f| f.iter().any(|x| x == path)))
        .map(|e| json!({"seq": e["seq"], "tool": e["data"]["tool"], "files": e["data"]["files"]}))
        .collect();
    // a commit tied to a session can carry a file that session never edited (a hand-made
    // change committed with it): the session made the commit's other work, not this line
    if !note.is_empty() && out["edits"].as_array().is_some_and(|e| e.is_empty()) {
        out["commit_session"] = out["session"].take();
        out["note"] = Value::from("the commit is linked to this session, which did not edit this file");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::wrote_line;

    #[test]
    fn an_edit_wrote_a_line_only_whole_and_in_that_file() {
        let commented = r#"{"file_path":"/w/a.rs","old_string":"x","new_string":"// return compute_value()"}"#;
        assert!(!wrote_line(commented, "a.rs", "return compute_value()"));
        let real = r#"{"file_path":"/w/a.rs","old_string":"x","new_string":"    return compute_value()"}"#;
        assert!(wrote_line(real, "a.rs", "return compute_value()"));
        let patch =
            "*** Begin Patch\n*** Update File: b.rs\n@@\n+return compute_value()\n*** Update File: a.rs\n@@\n+other()\n*** End Patch";
        assert!(!wrote_line(patch, "a.rs", "return compute_value()"), "the line went to b.rs");
        assert!(wrote_line(patch, "b.rs", "return compute_value()"));
        // cut at the limit: the new text still there counts, decoded; the replaced text never
        let cut = r#"{"file_path":"/w/a.rs","old_string":"return compute_value()","new_string":"\tprintln!(\"hello world\");\nmore… [900 more chars]"#;
        assert!(wrote_line(cut, "a.rs", r#"println!("hello world");"#));
        assert!(!wrote_line(cut, "a.rs", "return compute_value()"));
        let cut = r#"{"input":"*** Begin Patch\n*** Update File: b.rs\n@@\n+return compute_value()\n*** Update File: a.rs\n@@\n+other_line_here()… [900 more chars]"#;
        assert!(!wrote_line(cut, "a.rs", "return compute_value()"));
        assert!(wrote_line(cut, "b.rs", "return compute_value()"));
    }
}
