/*
 * KYB (Know Your Business) — translate Antigravity hook events for the local journal
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

// Stop has no assistant text in the native wire format. Only the final public
// planner response in this conversation is eligible. Never read generic steps,
// tool arguments, attachments or thinking from the transcript.
fn last_response(payload: &Value, id: &str) -> Option<String> {
    last_response_in(&PathBuf::from(std::env::var_os("HOME")?), payload, id)
}

pub(super) fn last_response_in(home: &Path, payload: &Value, id: &str) -> Option<String> {
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
        return None;
    }
    let path = PathBuf::from(payload["transcriptPath"].as_str()?).canonicalize().ok()?;
    let expected = ["antigravity-cli", "antigravity", "antigravity-ide"].iter().any(|app| {
        let root = home.join(".gemini").join(app).join("brain").join(id);
        // the CLI names it transcript_full.jsonl since late 2026; rows are the same
        root.canonicalize()
            .ok()
            .is_some_and(|p| ["transcript.jsonl", "transcript_full.jsonl"].iter().any(|n| path == p.join(".system_generated/logs").join(n)))
    });
    if !expected || !path.is_file() {
        return None;
    }
    let row = super::transcript::latest(&path, |row| {
        row["type"] == "USER_INPUT" || (row["type"] == "PLANNER_RESPONSE" && row["source"] == "MODEL")
    })?;
    if row["type"] == "USER_INPUT" {
        return None;
    }
    row["content"].as_str().filter(|s| !s.trim().is_empty()).map(String::from)
}

fn cwd(p: &Value) -> Option<&str> {
    if let Some(s) = p["cwd"].as_str().filter(|s| !s.trim().is_empty()) {
        return Path::new(s).is_absolute().then_some(s);
    }
    // A secondary workspace in a multi-root session must never be selected by position.
    let paths = p["workspacePaths"].as_array()?;
    let [only] = paths.as_slice() else { return None };
    only.as_str().filter(|s| Path::new(s).is_absolute())
}

pub(super) fn normalize(event: &str, p: &Value) -> Option<(&'static str, Value)> {
    let session = p["conversationId"].as_str().filter(|s| !s.trim().is_empty())?;
    let mut out = json!({"session_id":session,"cwd":cwd(p)?});
    let kind = match event {
        "PreInvocation" => {
            if p["invocationNum"].as_u64() != Some(0) {
                return None;
            }
            out["prompt"] = Value::from(p["lastUserInput"].as_str().filter(|s| !s.trim().is_empty())?);
            "UserPromptSubmit"
        }
        "PostToolUse" => {
            let tool = &p["toolCall"];
            out["tool_name"] = Value::from(tool["name"].as_str()?);
            out["tool_use_id"] = tool["id"].clone();
            let mut input = tool["args"].clone();
            if let Some(map) = input.as_object_mut() {
                for (src, dst) in [
                    ("Path", "file_path"),
                    ("TargetFile", "file_path"),
                    ("Content", "content"),
                    ("CodeContent", "content"),
                    ("Target", "old_string"),
                    ("TargetContent", "old_string"),
                    ("Replacement", "new_string"),
                    ("ReplacementContent", "new_string"),
                    ("CommandLine", "command"),
                    ("ReplacementChunks", "edits"),
                ] {
                    if let Some(v) = map.remove(src) {
                        map.entry(dst).or_insert(v);
                    }
                }
                if let Some(edits) = map.get_mut("edits").and_then(Value::as_array_mut) {
                    for e in edits.iter_mut().filter_map(Value::as_object_mut) {
                        for (src, dst) in [("TargetContent", "old_string"), ("ReplacementContent", "new_string")] {
                            if let Some(v) = e.remove(src) {
                                e.entry(dst).or_insert(v);
                            }
                        }
                    }
                }
            }
            out["tool_input"] = input;
            if let Some(error) = p["error"].as_str().filter(|x| !x.is_empty()) {
                out["is_error"] = Value::Bool(true);
                out["tool_response"] = Value::from(error);
            } else {
                out["tool_response"] = p["result"].clone();
            }
            "PostToolUse"
        }
        "Stop" => {
            if p["fullyIdle"] == false {
                return None;
            }
            let answer =
                p["lastAssistantMessage"].as_str().filter(|s| !s.trim().is_empty()).map(String::from).or_else(|| last_response(p, session));
            if let Some(answer) = answer {
                out["last_assistant_message"] = Value::from(answer);
            }
            "Stop"
        }
        _ => return None,
    };
    Some((kind, out))
}
