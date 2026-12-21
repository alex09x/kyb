/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Turn agent hook payloads into journal events. Claude Code, Codex, Muse and Qwen Code send the
//! same three hooks with the same fields: UserPromptSubmit (`prompt`), PostToolUse
//! (`tool_name`, `tool_input`, `tool_response`) and Stop (`last_assistant_message`, or the
//! transcript at `transcript_path`). Every string is redacted before it is written, and only
//! then clipped: clipping first could cut a secret's end marker and leave its body behind.

use super::git::Repo;
use super::{index, redact};
use anyhow::Result;
use serde_json::{json, Value};
use std::path::Path;

/// File-changing tools of the supported agents.
const EDIT_TOOLS: &[&str] = &[
    "Edit",
    "Write",
    "MultiEdit",
    "NotebookEdit",
    "apply_patch",
    "ApplyPatch",
    "edit",
    "write_file",
    "replace",
    "write",
    "edit_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
    "multiedit",
    "patch",
    "create",
    "create_file",
    "replace_string_in_file",
    "multi_replace_string_in_file",
    "StrReplace",
    "Delete",
];
const INPUT_LIMIT: usize = 2000;

/// Tool output kept per event. Search cuts a window around the match, so a long output no
/// longer floods a result; 20000 measured better than 2000 on the MemROI corpus.
pub fn tool_output_limit() -> usize {
    std::env::var("KYB_JOURNAL_TOOL_CHARS").ok().and_then(|v| v.parse().ok()).unwrap_or(20000)
}

pub fn clip(v: &Value, limit: usize) -> String {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    match s.char_indices().nth(limit) {
        None => s,
        Some((i, _)) => format!("{}… [{} more chars]", &s[..i], s.chars().count() - limit),
    }
}

fn is_prompt(m: &Value) -> bool {
    match &m["content"] {
        Value::String(_) => true,
        Value::Array(parts) => {
            parts.iter().any(|p| matches!(p["type"].as_str(), Some("text" | "image"))) && !parts.iter().any(|p| p["type"] == "tool_result")
        }
        _ => false,
    }
}

/// The assistant's text since the last user prompt, from a Claude Code transcript.
pub fn last_reply(transcript: Option<&str>) -> String {
    let Some(text) = transcript.and_then(|p| std::fs::read_to_string(p).ok()) else {
        return String::new();
    };
    let mut texts: Vec<String> = vec![];
    for line in text.lines() {
        let Ok(d) = serde_json::from_str::<Value>(line) else { continue };
        let m = &d["message"];
        if m["role"] == "user" && is_prompt(m) {
            texts.clear();
        } else if m["role"] == "assistant" {
            if let Some(parts) = m["content"].as_array() {
                texts.extend(parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).map(String::from));
            }
        }
    }
    texts.into_iter().filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// A path inside the repository as a path from its root; other paths as given. A relative
/// path is taken from the hook's working directory, which can be a subdirectory.
fn rel(repo: &Repo, cwd: &Path, f: &str) -> String {
    let p = cwd.join(f);
    let top = repo.top.canonicalize().unwrap_or_else(|_| repo.top.clone());
    let rp = p.canonicalize().unwrap_or_else(|_| {
        // a deleted file: canonicalize its directory
        match (p.parent().and_then(|d| d.canonicalize().ok()), p.file_name()) {
            (Some(d), Some(n)) => d.join(n),
            _ => p.clone(),
        }
    });
    match rp.strip_prefix(&top) {
        Ok(r) => r.to_string_lossy().to_string(),
        Err(_) => f.to_string(),
    }
}

/// Files a tool call wrote: the usual path keys, and the headers of a Codex patch.
fn files_of_call(repo: &Repo, cwd: &Path, input: &Value) -> Vec<String> {
    let rel = |f: &str| rel(repo, cwd, f);
    let mut out: Vec<String> = std::iter::once(input)
        .chain(input["edits"].as_array().into_iter().flatten())
        .flat_map(|edit| ["file_path", "notebook_path", "path"].into_iter().filter_map(move |k| edit[k].as_str()))
        .map(rel)
        .collect();
    let patch = super::carry::patch_of(input).unwrap_or("");
    for line in patch.lines() {
        for head in ["*** Update File: ", "*** Add File: ", "*** Delete File: "] {
            if let Some(f) = line.strip_prefix(head) {
                out.push(rel(f.trim()));
            }
        }
    }
    out.dedup();
    out
}

fn reply_of(payload: &Value) -> String {
    for k in ["last_assistant_message", "message"] {
        if let Some(s) = payload[k].as_str().filter(|s| !s.trim().is_empty()) {
            return s.to_string();
        }
    }
    last_reply(payload["transcript_path"].as_str())
}

/// Write one event for a hook payload; returns the event commit, or None for other hooks.
pub fn record(agent: &str, hook: &str, payload: &Value) -> Result<Option<String>> {
    record_at(agent, hook, payload, chrono::Utc::now().timestamp())
}

/// Only the replay caller supplies a time. Agent payloads cannot override the live clock.
pub(super) fn record_at(agent: &str, hook: &str, payload: &Value, at: i64) -> Result<Option<String>> {
    let cwd = payload["cwd"].as_str().unwrap_or(".");
    let repo = Repo::find(Path::new(cwd))?;
    let Some((session, kind, data, masked)) = event_of(&repo, hook, payload) else { return Ok(None) };
    write(&repo, &Place::of(&repo), &session, agent, kind, data, at, masked).map(Some)
}

/// One event of a past session, rebuilt from its transcript: time, hook, the payload the
/// hook would have got, and the branch it was made on when the transcript says.
pub(super) type Past = (i64, &'static str, Value, Option<String>);

/// Events of a past session written as its hooks would have written them: at their own time
/// and branch, and at `head`, the commit HEAD was on when the session began.
pub(super) fn replay(repo: &Repo, agent: &str, head: &str, events: &[Past]) -> Result<usize> {
    let mut place = Place::of(repo);
    place.bulk = true;
    place.head = head.to_string();
    let mut n = 0;
    for (at, hook, payload, branch) in events {
        // stored and compared as `Repo::head` gives it. A branch the transcript does not name is
        // stored as "?", which git allows in no ref name (not as the branch checked out today,
        // nor "", a detached HEAD), so its work claims no commit
        place.branch = branch.as_deref().map_or_else(|| "?".to_string(), redact::ident);
        if let Some((session, kind, data, masked)) = event_of(repo, hook, payload) {
            write(repo, &place, &session, agent, kind, data, *at, masked)?;
            n += 1;
        }
    }
    Ok(n)
}

/// The session, event type, data and the count masked already, for one hook payload.
fn event_of(repo: &Repo, hook: &str, payload: &Value) -> Option<(String, &'static str, Value, usize)> {
    let cwd = payload["cwd"].as_str().unwrap_or(".");
    let session = match &payload["session_id"] {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Null => "unknown".into(),
        other => other.to_string(),
    };
    let mut args_masked = 0; // masked in an argument list before the event's own pass
    let (kind, data) = match hook {
        "UserPromptSubmit" => ("prompt", json!({"prompt": payload["prompt"].as_str().unwrap_or("")})),
        "PostToolUse" => {
            let tool = payload["tool_name"].as_str().unwrap_or("").to_string();
            let mut input = payload["tool_input"].clone();
            let command = match &input["command"] {
                Value::Null => Value::Null,
                Value::String(s) => Value::from(s.as_str()),
                // an argument with spaces stays one quoted value, so a redacted option takes all of it
                Value::Array(a) => {
                    let args: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_string).collect();
                    // credential values masked one argument at a time, before shell quoting
                    let args = if redact::enabled() {
                        let (masked, n) = redact::argv(&args);
                        args_masked = n;
                        masked
                    } else {
                        args
                    };
                    let quoted: Vec<String> = args
                        .iter()
                        .map(|s| if s.is_empty() || s.contains(char::is_whitespace) { super::install::quote(s) } else { s.to_string() })
                        .collect();
                    Value::from(quoted.join(" "))
                }
                other => Value::from(other.to_string()),
            };
            if input["command"].is_array() {
                // as one line, so `--password` and its value are redacted together
                input["command"] = command.clone();
            }
            let changes_file = EDIT_TOOLS.contains(&tool.as_str())
                || (tool == "str_replace_editor"
                    && matches!(input["command"].as_str(), Some("create" | "str_replace" | "insert" | "undo_edit")));
            let kind = if changes_file && payload["is_error"] != true { "edit" } else { "tool" };
            let files = files_of_call(repo, Path::new(cwd), &input);
            (
                kind,
                json!({"tool": tool, "tool_use_id": payload["tool_use_id"], "files": files,
                          "command": command, "input": input, "output": payload["tool_response"]}),
            )
        }
        "Stop" => ("reply", json!({"reply": reply_of(payload)})),
        _ => return None,
    };
    Some((session, kind, data, args_masked))
}

/// Where events are written from, looked up once per process: HEAD, its branch and the index.
struct Place {
    head: String,
    branch: String,
    db: Result<rusqlite::Connection>,
    bulk: bool,
}

impl Place {
    fn of(repo: &Repo) -> Place {
        let (head, branch) = repo.head();
        Place { head, branch, db: index::connect_within(repo, std::time::Duration::from_secs(1)), bulk: false }
    }
}

/// Redact, clip and append one event. Every field that reaches git is redacted, the session
/// and agent names too: the session also names the ref and goes into the project's notes.
/// `masked` counts what the caller masked already.
#[allow(clippy::too_many_arguments)]
fn write(
    repo: &Repo,
    place: &Place,
    session: &str,
    agent: &str,
    kind: &str,
    mut data: Value,
    at: i64,
    mut masked: usize,
) -> Result<String> {
    let (head, branch) = (&place.head, &place.branch);
    // the session and branch identify: stable ids of their own (`redact::ident`), never a
    // mask or a marker two of them could share; `branch` is one already (`Repo::head`)
    let mut meta = json!({"session": redact::ident(session), "agent": agent, "branch": branch});
    if redact::enabled() {
        masked += redact::redact_value(&mut data);
        masked += redact::redact_value(&mut meta);
    }
    if kind == "tool" || kind == "edit" {
        // an edit's input is the code it wrote: kept like an output, so `why` can find a line
        // by its text after a squash or rebase
        let input_limit = if kind == "edit" { tool_output_limit() } else { INPUT_LIMIT };
        data["input"] = Value::from(clip(&data["input"], input_limit));
        data["output"] = Value::from(clip(&data["output"], tool_output_limit()));
    }
    let session = meta["session"].as_str().unwrap_or("unknown").to_string();
    let mut ev = json!({"v": 1, "type": kind, "session": session, "seq": 0, "agent": meta["agent"],
                        "at": at, "head": head, "branch": meta["branch"],
                        "worktree": repo.worktree_id(), "data": data, "redacted": masked});
    let commit = repo.append_indexed(&session, &mut ev, place.db.as_ref().ok())?;
    index::add_or_mark(repo, place.db.as_ref().map_err(|e| anyhow::anyhow!("{e:#}")), &commit, &ev, place.bulk)?;
    Ok(commit)
}

/// `import` for many lines: one lookup of HEAD and one index connection for all of them.
pub fn import_all(repo: &Repo, lines: impl Iterator<Item = Result<Value>>) -> Result<usize> {
    let mut place = Place::of(repo);
    place.bulk = true;
    let mut n = 0;
    for line in lines {
        import_at(repo, &place, &line?)?;
        n += 1;
    }
    if n > 0 {
        if let Ok(db) = &place.db {
            super::backfill::import(db);
        }
    }
    Ok(n)
}

/// Write an event from outside a hook (`kyb-server journal import`): a JSON line with
/// session, type, at, agent and data (an object). Redacted and clipped like a hook's.
#[cfg(test)]
pub fn import(repo: &Repo, line: &Value) -> Result<String> {
    import_at(repo, &Place::of(repo), line)
}

fn import_at(repo: &Repo, place: &Place, line: &Value) -> Result<String> {
    let session = line["session"].as_str().unwrap_or("import");
    let kind = line["type"].as_str().unwrap_or("tool");
    if !["prompt", "reply", "tool", "edit", "commit"].contains(&kind) {
        anyhow::bail!("unknown event type {kind}");
    }
    let data = match &line["data"] {
        Value::Object(_) => line["data"].clone(),
        Value::Null => json!({}),
        _ => anyhow::bail!("data must be a JSON object"),
    };
    let at = line["at"].as_i64().unwrap_or_else(|| chrono::Utc::now().timestamp());
    write(repo, place, session, line["agent"].as_str().unwrap_or("import"), kind, data, at, 0)
}
