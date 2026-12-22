/*
 * KYB (Know Your Business) — order related edits in local search results
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{query::Query, search::Hit};
use serde_json::Value;

struct Edit {
    old: String,
    new: String,
}

/// Read only complete structured edits. The next line after the tool name
/// contains the input. A result or a pasted transcript is never evidence.
fn edit(h: &Hit) -> Option<Edit> {
    if h.kind != "edit" || h.branch.is_empty() || h.branch == "?" || h.worktree.is_empty() {
        return None;
    }
    let files: Vec<String> = serde_json::from_str(&h.files).ok()?;
    if files.len() != 1 || files[0].is_empty() {
        return None;
    }
    let data: Value = serde_json::from_str(h.text.lines().nth(1)?).ok()?;
    let old = data
        .get("old_string")
        .or_else(|| data.get("old_str"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let new = data
        .get("new_string")
        .or_else(|| data.get("new_str"))
        .or_else(|| data.get("content"))?
        .as_str()?;
    if new.trim().is_empty() || old == new {
        return None;
    }
    Some(Edit {
        old: old.into(),
        new: new.into(),
    })
}

fn replaces(earlier: &Edit, later: &Edit, words: &[String]) -> bool {
    if later.old.trim().len() < 8 || !earlier.new.contains(&later.old) || later.new.contains(&later.old) {
        return false;
    }
    // A query naming the removed value is looking for history. A replacement
    // must still mention a query term in the affected text, not just the file.
    let old = later.old.to_lowercase();
    let new = later.new.to_lowercase();
    let mut shared = false;
    for word in words {
        if old.contains(word) {
            if !new.contains(word) {
                return false;
            }
            shared |= word.chars().count() >= 3;
        }
    }
    shared
}

/// Promote a later, matching replacement into the earlier edit's slot.
/// Keep the old evidence and leave other ranks untouched. Bound the work
/// even when a CLI caller asks for thousands of individual events.
pub(super) fn prefer_updates(hits: &mut [(Hit, f32)], query: &Query) {
    if query.words.is_empty() || query.words.iter().any(|w| w.starts_with('"')) {
        return;
    }
    let words: Vec<_> = query.words.iter().map(|w| w.to_lowercase()).collect();
    let mut edits: Vec<_> = hits.iter().take(64).map(|(h, _)| edit(h)).collect();
    for i in 0..edits.len() {
        while let Some(first) = &edits[i] {
            let a = &hits[i].0;
            let next = (i + 1..edits.len())
                .filter(|&j| {
                    let b = &hits[j].0;
                    a.session == b.session
                        && a.worktree == b.worktree
                        && a.branch == b.branch
                        && a.files == b.files
                        && b.seq > a.seq
                        && b.at >= a.at
                        && edits[j].as_ref().is_some_and(|e| replaces(first, e, &words))
                })
                .max_by_key(|&j| hits[j].0.seq);
            let Some(j) = next else { break };
            hits.swap(i, j);
            edits.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hit(seq: i64, old: &str, new: &str) -> (Hit, f32) {
        let edit = json!({"old_string": old, "new_string":new});
        let h = Hit {
            branch: "main".into(),
            worktree: "project".into(),
            session: "one".into(),
            seq,
            commit: seq.to_string(),
            at: 100,
            agent: "codex".into(),
            kind: "edit".into(),
            files: json!(["config"]).to_string(),
            focus: 0,
            text: format!("patch\n{edit}\nOK"),
        };
        (h, 1.0)
    }

    #[test]
    fn journal_replacement_promotes_the_last_change_and_retains_history() {
        let mut hits = vec![
            hit(1, "", "retry_delay=12"),
            hit(2, "retry_delay=12", "retry_delay=25"),
            hit(3, "retry_delay=25", "retry_delay=30"),
        ];
        let query = |text| super::super::query::parse_query(text, 0);
        for text in ["retry_delay 12", "\"retry_delay\"", "different"] {
            prefer_updates(&mut hits, &query(text));
            assert_eq!(hits[0].0.seq, 1);
        }
        prefer_updates(&mut hits, &query("retry_delay"));
        assert_eq!(hits.iter().map(|h| h.0.seq).collect::<Vec<_>>(), [3, 2, 1]);
    }

    #[test]
    fn journal_replacement_cannot_cross_an_unrelated_edit_or_branch() {
        let a = hit(1, "", "retry_delay=12");
        for field in ["session", "branch", "worktree", "files", "time", "text"] {
            let mut b = hit(2, "retry_delay=12", "retry_delay=25");
            match field {
                "session" => b.0.session = "two".into(),
                "branch" => b.0.branch = "feature".into(),
                "worktree" => b.0.worktree = "second".into(),
                "files" => b.0.files = json!(["elsewhere"]).to_string(),
                "time" => b.0.at -= 1,
                _ => b.0.text.clear(),
            }
            let mut hits = vec![a.clone(), b];
            prefer_updates(&mut hits, &super::super::query::parse_query("retry_delay", 0));
            assert_eq!(hits[0].0.seq, 1, "{field}");
        }
    }
}
