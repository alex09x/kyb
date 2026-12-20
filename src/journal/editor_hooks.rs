/*
 * KYB (Know Your Business) — Cursor and GitHub Copilot journal hooks
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Both hosts use flat command arrays. PascalCase Copilot events select the
//! VS Code compatible wire format. Accept native CLI payloads on stdin too.

use super::install::quote;
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

const CURSOR: &[&str] = &["beforeSubmitPrompt", "postToolUse", "postToolUseFailure", "afterAgentResponse"];
const COPILOT: &[&str] = &["UserPromptSubmit", "PostToolUse", "PostToolUseFailure", "Stop"];

fn entry(agent: &str, event: &str, exe: &str) -> Value {
    let cmd = format!("{} journal hook {agent} {event}", quote(exe));
    if agent == "cursor" {
        json!({"command":cmd,"timeout":10})
    } else {
        json!({"type":"command","command":cmd,"timeout":10})
    }
}

pub(super) fn configure(cfg: &mut Value, agent: &str, exe: &str) -> Result<()> {
    ensure!(cfg.get("version").is_none_or(|v| v == 1), "{agent}: unsupported hooks version");
    ensure!(cfg.get("hooks").is_none_or(Value::is_object), "{agent}: hooks must be an object");
    cfg["version"] = json!(1);
    for &event in if agent == "cursor" { CURSOR } else { COPILOT } {
        if cfg["hooks"].get(event).is_none() {
            cfg["hooks"][event] = json!([]);
        }
        let list = &mut cfg["hooks"][event];
        let handlers = list.as_array_mut().ok_or_else(|| anyhow::anyhow!("{agent}: {event} must be an array"))?;
        let mut found = false;
        for item in handlers.iter_mut() {
            let Some(path) = item["command"]
                .as_str()
                .and_then(|cmd| cmd.strip_suffix(&format!("' journal hook {agent} {event}")))
                .and_then(|p| p.strip_prefix('\''))
                .map(|p| p.replace(r"'\''", "'"))
            else {
                continue;
            };
            let previous = entry(agent, event, &path);
            if previous["command"] != item["command"] {
                continue;
            }
            ensure!(!found && *item == previous, "{agent}: customized or repeated {event} journal handler");
            *item = entry(agent, event, exe);
            found = true;
        }
        if !found {
            handlers.push(entry(agent, event, exe));
        }
    }
    Ok(())
}

fn field<'a>(p: &'a Value, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| p[*name].as_str().filter(|s| !s.trim().is_empty()))
}

fn directory(agent: &str, p: &Value) -> Option<PathBuf> {
    let explicit = field(p, &["cwd"]).map(PathBuf::from).filter(|d| d.is_absolute());
    let process = std::env::current_dir().ok();
    if agent == "copilot" {
        return explicit.or(process);
    }
    let roots = p["workspace_roots"].as_array()?;
    let paths: Vec<_> = roots
        .iter()
        .filter_map(|v| v.as_str().map(PathBuf::from))
        .filter(|d| d.is_absolute())
        .filter_map(|d| d.canonicalize().ok())
        .collect();
    if let Some(dir) = explicit.and_then(|p| p.canonicalize().ok()) {
        if paths.iter().any(|root| dir.starts_with(root)) {
            return Some(dir);
        }
    }
    if let Some(dir) = process.and_then(|p| p.canonicalize().ok()) {
        if let Some(root) = paths.iter().find(|root| root.join(".cursor") == dir) {
            return Some(root.clone());
        }
        if paths.iter().any(|root| dir.starts_with(root)) {
            return Some(dir);
        }
    }
    if roots.len() == 1 {
        return paths.into_iter().next();
    }
    None
}

fn copilot_reply(p: &Value, id: &str) -> Option<String> {
    if let Some(reply) = field(p, &["last_assistant_message", "lastAssistantMessage"]) {
        return Some(reply.to_owned());
    }
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
        return None;
    }
    let file = PathBuf::from(field(p, &["transcript_path", "transcriptPath"])?);
    if !file.is_absolute() {
        return None;
    }
    let file = file.canonicalize().ok()?;
    let home = PathBuf::from(std::env::var_os("HOME")?).canonicalize().ok()?;
    let cli = std::env::var_os("COPILOT_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".copilot"));
    let in_cli = cli.canonicalize().is_ok_and(|d| file == d.join("session-state").join(id).join("events.jsonl"));
    let editor_base = file.parent()?.parent()?.parent()?;
    let storage = if editor_base.ends_with("globalStorage") { editor_base } else { editor_base.parent()? };
    let in_editor = file.file_name()?.to_str()? == format!("{id}.jsonl")
        && file.parent()?.file_name()? == "transcripts"
        && file.parent()?.parent()?.file_name()?.to_str()?.eq_ignore_ascii_case("github.copilot-chat")
        && (storage.ends_with("workspaceStorage") || storage.ends_with("globalStorage"))
        && [
            ".config/Code/User",
            ".config/Code - Insiders/User",
            "Library/Application Support/Code/User",
            "Library/Application Support/Code - Insiders/User",
            ".vscode-server/data/User",
            ".vscode-server-insiders/data/User",
        ]
        .iter()
        .any(|prefix| storage.parent() == Some(home.join(prefix).as_path()));
    if !in_cli && !in_editor {
        return None;
    }
    let row = super::transcript::latest(&file, |row| {
        row["type"] == "user.message"
            || (row["type"] == "assistant.message" && row["agentId"].is_null() && row["data"]["agentId"].is_null())
    })?;
    if row["type"] != "assistant.message" || row["data"]["toolRequests"].as_array().is_some_and(|a| !a.is_empty()) {
        return None;
    }
    field(&row["data"], &["content"]).map(String::from)
}

fn decoded(value: &Value) -> Value {
    if let Some(raw) = value.as_str().filter(|s| s.trim_start().starts_with('{')) {
        if let Ok(v) = serde_json::from_str::<Value>(raw) {
            return v;
        }
    }
    value.clone()
}

fn edit_fields(input: &mut Value) {
    let Some(map) = input.as_object_mut() else { return };
    for (from, to) in [
        ("filePath", "file_path"),
        ("target_file", "file_path"),
        ("oldString", "old_string"),
        ("newString", "new_string"),
        ("patchText", "patch"),
    ] {
        if let Some(v) = map.remove(from) {
            map.entry(to).or_insert(v);
        }
    }
}

// Copilot and Cursor can also discover the project's Claude configuration.
// Drop the extra delivery only when it carries the other client's own fields.
pub(super) fn foreign_claude_event(p: &Value) -> bool {
    p.get("cursor_version").is_some()
        || (p.get("conversation_id").is_some() && p.get("workspace_roots").is_some())
        || p.get("sessionId").is_some()
        || p.get("tool_result").is_some()
        || (p.get("timestamp").is_some()
            && p.get("session_id").is_some()
            && p.get("permission_mode").is_none()
            && (p.get("stop_reason").is_some() || p.get("transcript_path").is_none()))
}

pub(super) fn normalize(agent: &str, event: &str, p: &Value) -> Option<(&'static str, Value)> {
    let cursor = agent == "cursor";
    let id = if cursor { field(p, &["conversation_id", "session_id"])? } else { field(p, &["session_id", "sessionId"])? };
    let mut out = json!({"session_id":id,"cwd":directory(agent,p)?});
    let kind = match event {
        "beforeSubmitPrompt" | "UserPromptSubmit" | "userPromptSubmitted" => {
            out["prompt"] = Value::from(field(p, &["prompt"])?);
            "UserPromptSubmit"
        }
        "postToolUse" | "PostToolUse" | "postToolUseFailure" | "PostToolUseFailure" => {
            let name = field(p, &["tool_name", "toolName"])?;
            let mut input = decoded(p.get("tool_input").or_else(|| p.get("toolArgs")).unwrap_or(&Value::Null));
            edit_fields(&mut input);
            if name == "multi_replace_string_in_file" {
                if let Some(map) = input.as_object_mut() {
                    if let Some(mut edits) = map.remove("replacements") {
                        if let Some(items) = edits.as_array_mut() {
                            items.iter_mut().for_each(edit_fields);
                        }
                        map.insert("edits".into(), edits);
                    }
                }
            }
            let result = p.get("tool_result").or_else(|| p.get("toolResult")).unwrap_or(&Value::Null);
            let failed = event.ends_with("Failure")
                || field(result, &["result_type", "resultType"])
                    .is_some_and(|s| matches!(s, "failure" | "error" | "failed" | "denied" | "cancelled" | "canceled"));
            let output = if failed {
                Value::from(
                    field(p, &["error_message", "error"])
                        .or_else(|| field(result, &["text_result_for_llm", "textResultForLlm"]))
                        .unwrap_or("tool failed"),
                )
            } else if let Some(v) = p.get("tool_output").or_else(|| p.get("tool_response")) {
                decoded(v)
            } else if let Some(s) = field(result, &["text_result_for_llm", "textResultForLlm"]) {
                Value::from(s)
            } else {
                result.clone()
            };
            out["tool_name"] = Value::from(name);
            out["tool_use_id"] = json!(field(p, &["tool_use_id", "toolUseId"]));
            out["tool_input"] = input;
            out["tool_response"] = output;
            out["is_error"] = Value::from(failed);
            "PostToolUse"
        }
        "afterAgentResponse" | "Stop" | "agentStop" => {
            let answer = if cursor { field(p, &["text"]).map(String::from) } else { copilot_reply(p, id) };
            if let Some(text) = answer {
                out["last_assistant_message"] = Value::from(text);
            }
            "Stop"
        }
        _ => return None,
    };
    Some((kind, out))
}
