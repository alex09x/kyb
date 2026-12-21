/*
 * KYB (Know Your Business) — tests for the import of earlier agent sessions
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::tests::setup;
use super::{commands, history};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

fn iso(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).unwrap().to_rfc3339()
}

fn commit_at(dir: &Path, msg: &str, at: i64) {
    let date = format!("@{at} +0000");
    let ok = std::process::Command::new("git")
        .args(["commit", "-q", "-am", msg])
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .status()
        .unwrap();
    assert!(ok.success());
}

fn lines(v: &[Value]) -> String {
    v.iter().map(|l| l.to_string() + "\n").collect()
}

#[test]
fn journal_hook_replay_time_reaches_git_and_sqlite_only_on_explicit_request() {
    let t = setup();
    let payload = json!({"cwd":t.dir,"session_id":"replay","prompt":"trace this","at":3,"timestamp":4,
        "tool_name":"Bash","tool_response":"ok","last_assistant_message":"done"})
    .to_string();
    let send = |event: &str, at: &str, global| {
        let args = ["codex", event, "--at", at].map(String::from);
        super::hook(&args, global, payload.as_bytes())
    };
    for bad in ["", "-1", "abc", "1700000000000"] {
        assert!(send("UserPromptSubmit", bad, false).is_err());
    }
    assert!(send("UserPromptSubmit", "42", true).is_err());
    assert!(send("Unknown", "42", false).is_err());
    for (i, event) in ["UserPromptSubmit", "PostToolUse", "Stop"].iter().enumerate() {
        send(event, &(1_700_000_000 + i).to_string(), false).unwrap();
    }
    let start = chrono::Utc::now().timestamp();
    let live = ["codex", "UserPromptSubmit"].map(String::from);
    for global in [false, true] {
        super::hook(&live, global, payload.as_bytes()).unwrap();
    }
    let events = t.events("replay");
    assert_eq!(events.len(), 5);
    let db = super::index::connect(&t.repo).unwrap();
    let scheduled: bool = db
        .query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key='last_gc')", [], |r| r.get(0))
        .unwrap();
    assert!(!scheduled, "replaying Stop must not start wall-clock GC");
    for (i, ev) in events.iter().enumerate() {
        let at = ev["at"].as_i64().unwrap();
        if i < 3 {
            assert_eq!(at, 1_700_000_000 + i as i64);
        } else {
            assert!((start..=chrono::Utc::now().timestamp()).contains(&at));
        }
        let stored: i64 = db
            .query_row("SELECT at FROM events WHERE session='replay' AND seq=?1", [i as i64 + 1], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(stored, at);
    }
}

#[test]
fn earlier_sessions_of_both_agents_are_imported_and_their_commits_linked_once() {
    let t = setup();
    let top = t.dir.to_string_lossy().to_string();
    let home = t.tmp.path().join("home");
    let t0 = chrono::Utc::now().timestamp() - 7200;
    // Claude Code: one turn that edits app.py
    let claude_dir =
        home.join(".claude/projects").join(top.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>());
    fs::create_dir_all(&claude_dir).unwrap();
    let base = |at: i64| json!({"sessionId": "cl-hist", "cwd": top, "timestamp": iso(at), "gitBranch": "main"});
    let with = |at: i64, k: &str, v: Value| {
        let mut l = base(at);
        l[k] = v;
        l
    };
    let mut edit = with(t0 + 5, "type", json!("assistant"));
    edit["message"] = json!({"role": "assistant", "content": [{"type": "tool_use", "id": "tu-1", "name": "Edit",
        "input": {"file_path": format!("{top}/app.py"), "old_string": "    return 1", "new_string": "    return compute_invoice_total(order)"}}]});
    let mut result = with(t0 + 6, "type", json!("user"));
    result["message"] = json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tu-1", "content": "ok"}]});
    let mut prompt = with(t0, "type", json!("user"));
    prompt["message"] =
        json!({"role": "user", "content": "Make the invoice total come from compute_invoice_total for the Velbrook billing team"});
    let mut done = with(t0 + 8, "type", json!("assistant"));
    done["message"] = json!({"role": "assistant", "content": [{"type": "text", "text": "app.py now returns the invoice total"}]});
    let mut aside = with(t0 + 9, "type", json!("user"));
    aside["isSidechain"] = json!(true);
    aside["message"] = json!({"role": "user", "content": "a subagent's own prompt"});
    // the session moves to another project: its lines, and the next one that names no cwd, stay out
    let mut away = with(t0 + 10, "type", json!("user"));
    away["cwd"] = json!("/elsewhere/project");
    away["message"] = json!({"role": "user", "content": "Orvane work in another project"});
    let mut still = with(t0 + 11, "type", json!("user"));
    still.as_object_mut().unwrap().remove("cwd");
    still["message"] = json!({"role": "user", "content": "more Orvane work there"});
    fs::write(claude_dir.join("cl-hist.jsonl"), lines(&[prompt, edit, result, done, aside, away, still])).unwrap();
    fs::write(t.dir.join("app.py"), "def a():\n    return compute_invoice_total(order)\n").unwrap();
    commit_at(&t.dir, "invoice total", t0 + 60);
    // Codex: one turn that adds notes.md, an hour later
    let t1 = t0 + 3600;
    let day = home.join(".codex/sessions/2026/12/01");
    fs::create_dir_all(&day).unwrap();
    let item = |at: i64, it: Value| json!({"timestamp": iso(at), "type": "event_msg", "payload": {"type": "item_completed", "item": it}});
    let rollout = [
        json!({"timestamp": iso(t1), "type": "session_meta", "payload": {"id": "cx-hist", "cwd": top, "git": {"branch": "main"}}}),
        item(
            t1,
            json!({"type": "UserMessage", "content": [{"type": "text", "text": "Write release notes for the Velbrook billing change"}]}),
        ),
        item(
            t1 + 4,
            json!({"type": "FileChange", "status": "completed", "stdout": "Success",
            "changes": {format!("{top}/notes.md"): {"type": "add", "content": "Invoice totals now come from one function.\n"}}}),
        ),
        item(t1 + 6, json!({"type": "AgentMessage", "phase": "final_answer", "content": [{"type": "Text", "text": "notes.md written"}]})),
    ];
    fs::write(day.join("rollout-cx-hist.jsonl"), lines(&rollout)).unwrap();
    // another project's rollout stays out
    let other = [json!({"timestamp": iso(t1), "type": "session_meta", "payload": {"id": "cx-other", "cwd": "/elsewhere/project"}})];
    fs::write(day.join("rollout-other.jsonl"), lines(&other)).unwrap();
    fs::write(t.dir.join("notes.md"), "Invoice totals now come from one function.\n").unwrap();
    super::tests::git(&t.dir, &["add", "notes.md"]);
    commit_at(&t.dir, "release notes", t1 + 60);

    // the import runs from later work on another branch: the events keep the branch they were made on
    super::tests::git(&t.dir, &["checkout", "-q", "-b", "later-work"]);
    let (claude, codex) = (home.join(".claude/projects"), home.join(".codex/sessions"));
    let line = history::import_from(&t.repo, &claude, &codex).unwrap();
    assert!(line.contains("2 earlier session(s)") && line.contains("2 commit(s) linked"), "{line}");
    let w = commands::why(&t.repo, "app.py", 2);
    assert_eq!(w["session"], "cl-hist", "{w}");
    assert_eq!(w["subject"], "invoice total");
    assert_eq!(commands::why(&t.repo, "notes.md", 1)["session"], "cx-hist");
    let shown = t.events("cl-hist");
    assert!(shown.iter().all(|e| e["data"]["prompt"] != "a subagent's own prompt"), "a subagent's lines stay out");
    assert!(!shown.iter().any(|e| e.to_string().contains("Orvane")), "{shown:?}");
    assert_eq!(shown[0]["at"], json!(t0), "an event keeps its own time");
    assert!(shown.iter().all(|e| e["branch"] == "main"), "{shown:?}");
    // again: nothing new
    let again = history::import_from(&t.repo, &claude, &codex).unwrap();
    assert!(again.starts_with("history: 0 earlier session(s)"), "{again}");
}

#[test]
fn a_call_the_journal_holds_by_its_id_leaves_a_neighbour_of_its_kind_to_import() {
    let call = |at: i64, id: &str| (at, "PostToolUse", json!({"tool_use_id": id, "tool_name": "Bash"}), Some("main".to_string()));
    let prompt = (98, "UserPromptSubmit", json!({"prompt": "Velbrook rollout"}), Some("main".to_string()));
    // the hook caught the prompt and the second call only; both calls ran within two seconds
    let known = vec![
        json!({"at": 99, "type": "prompt", "data": {"prompt": "Velbrook rollout"}}),
        json!({"at": 102, "type": "tool", "data": {"tool_use_id": "tu-b"}}),
    ];
    let events = vec![prompt, call(100, "tu-a"), call(101, "tu-b")];
    let left = history::fresh(events.clone(), known, true);
    let ids: Vec<&str> = left.iter().map(|e| e.2["tool_use_id"].as_str().unwrap_or("")).collect();
    assert_eq!(ids, ["tu-a"], "the call the hook missed is imported, the one it caught is not");
    // a call the hook caught that the transcript does not show stands for no other call
    let stray = vec![json!({"at": 100, "type": "tool", "data": {"tool_use_id": "tu-z"}})];
    assert_eq!(history::fresh(events, stray, true).len(), 3);
}

#[test]
fn a_codex_session_started_in_a_subdirectory_names_its_files_from_the_root() {
    let t = setup();
    let top = t.dir.to_string_lossy().to_string();
    let home = t.tmp.path().join("home");
    let t0 = chrono::Utc::now().timestamp() - 3600;
    fs::create_dir_all(t.dir.join("docs")).unwrap();
    let day = home.join(".codex/sessions/2026/12/02");
    fs::create_dir_all(&day).unwrap();
    let item = |at: i64, it: Value| json!({"timestamp": iso(at), "type": "event_msg", "payload": {"type": "item_completed", "item": it}});
    let rollout = [
        json!({"timestamp": iso(t0), "type": "session_meta", "payload": {"id": "cx-sub", "cwd": format!("{top}/docs"), "git": {"branch": "main"}}}),
        item(t0, json!({"type": "UserMessage", "content": [{"type": "text", "text": "Describe the Orvane export in the docs"}]})),
        item(
            t0 + 4,
            json!({"type": "FileChange", "status": "completed", "stdout": "Success",
            "changes": {format!("{top}/docs/export.md"): {"type": "add", "content": "Orvane exports run nightly.\n"}}}),
        ),
    ];
    fs::write(day.join("rollout-cx-sub.jsonl"), lines(&rollout)).unwrap();
    fs::write(t.dir.join("docs/export.md"), "Orvane exports run nightly.\n").unwrap();
    super::tests::git(&t.dir, &["add", "docs/export.md"]);
    commit_at(&t.dir, "export docs", t0 + 60);
    let line = history::import_from(&t.repo, &home.join(".claude/projects"), &home.join(".codex/sessions")).unwrap();
    assert!(line.contains("1 commit(s) linked"), "{line}");
    assert_eq!(commands::why(&t.repo, "docs/export.md", 1)["session"], "cx-sub");
}
