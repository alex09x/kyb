/*
 * KYB (Know Your Business) — Cursor and GitHub Copilot journal tests
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{
    editor_hooks, install,
    tests::{git, setup},
};
use serde_json::{json, Value};
use std::fs;

#[test]
fn editor_commands_upgrade_in_place_without_changing_other_hooks() {
    let t = setup();
    for (agent, file, event) in
        [("cursor", ".cursor/hooks.json", "postToolUse"), ("copilot", ".github/hooks/kyb-journal.json", "PostToolUse")]
    {
        let path = t.dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = json!({"version":1,"hooks":{(event):[{"command":"custom"}],"sessionStart":[{"command":"existing"}]}});
        fs::write(&path, original.to_string()).unwrap();
        for exe in ["/old user's/kyb-server", "/new/bin/kyb-server", "/new/bin/kyb-server"] {
            install::install(&t.repo, exe, &[agent.into()]).unwrap();
        }
        let result: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let list = result["hooks"][event].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], original["hooks"][event][0]);
        assert_eq!(result["hooks"]["sessionStart"], original["hooks"]["sessionStart"]);
        assert_eq!(list[1]["command"], format!("'/new/bin/kyb-server' journal hook {agent} {event}"));
        assert_eq!(result["version"], 1);
    }
    assert!(t.repo.git(&["status", "--porcelain"]).is_empty());
}

#[test]
fn invalid_config_aborts_before_writing_and_tracked_files_are_skipped() {
    let t = setup();
    let path = t.dir.join(".cursor/hooks.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for bad in [r#"{"version":2}"#, r#"{"hooks":{"beforeSubmitPrompt":null}}"#, r#"{"hooks":[]}"#] {
        fs::write(&path, bad).unwrap();
        assert!(install::install(&t.repo, "/bin/kyb-server", &["copilot".into(), "cursor".into()]).is_err());
        assert!(!t.dir.join(".github/hooks/kyb-journal.json").exists());
        assert!(!t.dir.join(".git/hooks/pre-push").exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
    git(&t.dir, &["add", ".cursor/hooks.json"]);
    let lines = install::install(&t.repo, "/bin/kyb-server", &["cursor".into()]).unwrap();
    assert!(lines.iter().any(|n| n.starts_with("skipped cursor")));
    assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"hooks":[]}"#);
}

#[test]
fn cursor_selects_the_active_checkout_and_never_uses_generation_as_session() {
    let t = setup();
    let other = t.tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    let mut p = json!({"workspace_roots":[other,t.dir], "conversation_id":"stable", "generation_id":"one","prompt":"Document status"});
    assert!(editor_hooks::normalize("cursor", "beforeSubmitPrompt", &p).is_none());
    p["cwd"] = json!(t.dir);
    let (_, event) = editor_hooks::normalize("cursor", "beforeSubmitPrompt", &p).unwrap();
    assert_eq!(event["session_id"], "stable");
    assert_eq!(event["cwd"], json!(t.dir.canonicalize().unwrap()));
    p["conversation_id"] = Value::Null;
    assert!(editor_hooks::normalize("cursor", "beforeSubmitPrompt", &p).is_none());
}

#[test]
fn copilot_cli_arguments_and_response_are_decoded_and_failures_are_tools() {
    let p = json!({"sessionId":"cli","toolName":"edit","toolArgs":r#"{"filePath":"file.txt","newString":"new text"}"#,
        "toolResult":{"resultType":"success","textResultForLlm":"ok"},"error":"no file"});
    let (kind, event) = editor_hooks::normalize("copilot", "postToolUse", &p).unwrap();
    assert_eq!(kind, "PostToolUse");
    assert_eq!(event["tool_response"], "ok");
    assert_eq!(event["tool_input"]["file_path"], "file.txt");
    assert_eq!(event["tool_input"]["new_string"], "new text");
    let (_, failed) = editor_hooks::normalize("copilot", "PostToolUseFailure", &p).unwrap();
    assert_eq!(failed["is_error"], true);
    assert_eq!(failed["tool_response"], "no file");
}

#[test]
fn a_stop_without_an_owned_transcript_never_imports_unrelated_data() {
    let t = setup();
    let path = t.dir.join("events.jsonl");
    fs::write(&path, json!({"type":"assistant.message","data":{"content":"unrelated"}}).to_string()).unwrap();
    for session in ["example", "../other"] {
        let p = json!({"session_id":session,"transcript_path":path});
        let (_, v) = editor_hooks::normalize("copilot", "Stop", &p).unwrap();
        assert!(v.get("last_assistant_message").is_none());
    }
}

#[test]
fn copilot_and_cursor_deliveries_to_claude_settings_are_not_recorded_twice() {
    let claude = json!({"hook_event_name":"UserPromptSubmit","permission_mode":"default","session_id":"test","timestamp":"time"});
    let cursor = json!({"conversation_id":"example","workspace_roots":["/repo"],"generation_id":"one"});
    let copilot = json!({"hook_event_name":"UserPromptSubmit","prompt":"Example","session_id":"copilot","timestamp":"time"});
    assert!(!editor_hooks::foreign_claude_event(&claude));
    assert!(editor_hooks::foreign_claude_event(&cursor));
    assert!(editor_hooks::foreign_claude_event(&copilot));
}
