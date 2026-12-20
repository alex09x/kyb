/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The journal end to end in throwaway repositories, driven the way hooks drive it.

use super::git::{Repo, NOTES_REF};
use super::{capture, commands, index, install, link, maintain, search, turns};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub(super) fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git")
}

pub(super) fn out(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git(dir, args).stdout).trim().to_string()
}

pub(super) struct T {
    pub tmp: tempfile::TempDir,
    pub dir: PathBuf,
    pub repo: Repo,
}

pub(super) fn setup() -> T {
    // an install in a test never reaches the developer's own Codex or Claude Code settings
    static CLIENTS: std::sync::Once = std::sync::Once::new();
    CLIENTS.call_once(|| {
        std::env::set_var("KYB_CODEX_BIN", "/nonexistent/codex");
        std::env::set_var("KYB_CLAUDE_BIN", "/nonexistent/claude");
    });
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().join("proj");
    std::fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("app.py"), "def a():\n    return 1\n").unwrap();
    git(&dir, &["add", "app.py"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    let repo = Repo::find(&dir).unwrap();
    T { tmp, dir, repo }
}

impl T {
    pub fn rec(&self, hook: &str, payload: Value) -> Option<String> {
        let mut p = payload;
        p["cwd"] = Value::from(self.dir.to_string_lossy().to_string());
        capture::record("claude", hook, &p).unwrap()
    }

    /// prompt (with a planted token), an edit of app.py, a reply read from the transcript
    pub fn session(&self, sid: &str) -> String {
        let transcript = self.tmp.path().join(format!("{sid}.jsonl"));
        let lines = [
            json!({"message": {"role": "user", "content": "make a() return two"}}),
            json!({"message": {"role": "assistant", "content": [{"type": "text", "text": "Done: a() returns 2 now."}]}}),
        ];
        std::fs::write(&transcript, lines.iter().map(|l| l.to_string() + "\n").collect::<String>()).unwrap();
        let tp = transcript.to_string_lossy().to_string();
        let token = format!("ghp_{}", "Z".repeat(36));
        self.rec("UserPromptSubmit", json!({"session_id": sid, "prompt": format!("make a() return two, token={token}")}));
        std::fs::write(self.dir.join("app.py"), "def a():\n    return 2\n").unwrap();
        let file = self.dir.join("app.py").to_string_lossy().to_string();
        self.rec(
            "PostToolUse",
            json!({"session_id": sid, "tool_name": "Edit", "tool_use_id": "tu1",
                                       "tool_input": {"file_path": file}, "tool_response": "ok"}),
        );
        self.rec("Stop", json!({"session_id": sid, "transcript_path": tp})).unwrap()
    }

    pub fn events(&self, sid: &str) -> Vec<Value> {
        self.repo.events(&Repo::ref_for(sid)).into_iter().map(|(_, e)| e).collect()
    }

    pub fn journal_text(&self) -> String {
        super::recovery::journal_refs(&self.repo)
            .unwrap()
            .lines()
            .flat_map(|line| self.repo.events(line.split_once(' ').unwrap().1))
            .map(|(_, e)| e.to_string())
            .collect()
    }
}

#[test]
fn events_chain_in_a_private_ref_and_a_token_never_reaches_git() {
    let t = setup();
    let index_before = std::fs::read(t.dir.join(".git/index")).unwrap();
    let reply = t.session("s-1");
    let evs = t.events("s-1");
    assert_eq!(evs.iter().map(|e| e["type"].as_str().unwrap()).collect::<Vec<_>>(), ["prompt", "edit", "reply"]);
    assert_eq!(evs.iter().map(|e| e["seq"].as_i64().unwrap()).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(evs[1]["data"]["files"], json!(["app.py"]));
    assert_eq!(evs[2]["data"]["reply"], "Done: a() returns 2 now.");
    assert!(!t.journal_text().contains(&"Z".repeat(36)));
    assert_eq!(evs[0]["redacted"], 1);
    // the project repository holds no journal refs or objects, and the user's index is untouched
    assert_eq!(out(&t.dir, &["for-each-ref", "refs/kyb"]), "");
    assert!(!git(&t.dir, &["cat-file", "-e", &reply]).status.success());
    assert_eq!(std::fs::read(t.dir.join(".git/index")).unwrap(), index_before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(t.repo.journal_dir()).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "the private store must be closed to group and others");
    }
}

#[test]
fn commit_link_why_search_and_recent() {
    let t = setup();
    t.session("s-1");
    git(&t.dir, &["commit", "-q", "-am", "a returns two"]);
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    let head = out(&t.dir, &["rev-parse", "HEAD"]);
    let note: Value = serde_json::from_str(&out(&t.dir, &["notes", "--ref", NOTES_REF, "show", &head])).unwrap();
    assert_eq!(note["session"], "s-1");
    assert_eq!(note["events"], json!([1, 3]));
    let w = commands::why(&t.repo, "app.py", 2);
    assert_eq!(w["commit"], head);
    assert_eq!(w["session"], "s-1");
    assert!(w["prompts"][0].as_str().unwrap().starts_with("make a() return two"));
    assert_eq!(w["edits"][0]["seq"], 2);
    let db = index::connect(&t.repo).unwrap();
    let found = turns::search_turns(&db, "returns", 5, None).unwrap();
    assert_eq!(found.len(), 1, "the reply and the prompt are one turn, given once");
    assert!(found[0]["request"].as_str().unwrap().starts_with("make a() return two"));
    assert!(found[0]["events"].as_array().unwrap().iter().any(|e| e["text"].as_str().unwrap().contains("returns 2")));
    assert_eq!(found[0]["files_edited"], json!(["app.py"]));
    assert!(!search::search(&db, "file:app.py type:edit", 10, None).unwrap().is_empty());
    assert!(commands::recent(&db, 5).unwrap()[0]["commits"][0].as_str().unwrap().contains("a returns two"));
    // a second link of the same commit does nothing
    assert!(link::link_commit(&t.repo).unwrap().is_none());
}

#[test]
fn pushes_never_carry_the_journal_or_its_notes() {
    let t = setup();
    t.session("s-1");
    git(&t.dir, &["commit", "-q", "-am", "a returns two"]);
    link::link_commit(&t.repo).unwrap();
    install::install(&t.repo, "/usr/bin/true", &["claude".to_string()]).unwrap();
    let remote = t.tmp.path().join("remote.git");
    git(t.tmp.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]);
    git(&t.dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
    assert!(git(&t.dir, &["push", "-q", "origin", "main"]).status.success());
    let r = git(&t.dir, &["push", "origin", NOTES_REF]);
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("stays local"));
    assert!(!git(&t.dir, &["push", "--mirror", "origin"]).status.success());
    assert_eq!(out(&remote, &["for-each-ref", "refs/kyb", "refs/notes"]), "");
    // the journal's own objects are not in the project's repository: a push by sha finds nothing
    let tip = t.repo.tip(&Repo::ref_for("s-1"));
    assert!(!git(&t.dir, &["push", "origin", &format!("{tip}:refs/heads/leaked")]).status.success());
    // a notes commit pushed under another name is refused by the guard
    let notes_tip = out(&t.dir, &["rev-parse", NOTES_REF]);
    let r = git(&t.dir, &["push", "origin", &format!("{notes_tip}:refs/heads/notes-leak")]);
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("carries session journal commits"));
}

#[test]
fn unrelated_sessions_reads_and_empty_commits_claim_nothing() {
    let t = setup();
    t.session("s-1");
    git(&t.dir, &["commit", "-q", "-am", "first"]);
    link::link_commit(&t.repo).unwrap();
    std::fs::write(t.dir.join("other.txt"), "x\n").unwrap();
    git(&t.dir, &["add", "other.txt"]);
    git(&t.dir, &["commit", "-q", "-m", "second, by hand"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none());
    let file = t.dir.join("app.py").to_string_lossy().to_string();
    t.rec("PostToolUse", json!({"session_id": "s-7", "tool_name": "Read", "tool_input": {"file_path": file}}));
    std::fs::write(t.dir.join("app.py"), "def a():\n    return 9\n").unwrap();
    git(&t.dir, &["commit", "-q", "-am", "by hand"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none());
    git(&t.dir, &["commit", "-q", "--allow-empty", "-m", "empty"]);
    assert!(link::link_commit(&t.repo).unwrap().is_none());
    assert_eq!(commands::why(&t.repo, "other.txt", 1)["session"], Value::Null);
}

#[test]
fn a_note_without_its_commit_event_is_completed_once() {
    let t = setup();
    t.session("s-1");
    git(&t.dir, &["commit", "-q", "-am", "a returns two"]);
    let head = out(&t.dir, &["rev-parse", "HEAD"]);
    t.repo.note(&head, &json!({"kyb_journal": 1, "session": "s-1", "events": [1, 3]}).to_string(), true).unwrap();
    assert!(link::link_commit(&t.repo).unwrap().is_some());
    assert!(link::link_commit(&t.repo).unwrap().is_none());
    assert_eq!(t.events("s-1").iter().filter(|e| e["type"] == "commit").count(), 1);
}

#[test]
fn secrets_are_redacted_before_clipping_and_in_structures() {
    let t = setup();
    let key = format!(concat!("-----BEGIN RSA PRIVATE", " KEY-----\n{}\n-----END RSA PRIVATE KEY-----"), "QUJD".repeat(8000));
    t.rec("PostToolUse", json!({"session_id": "s-2", "tool_name": "Bash", "tool_input": {"command": "cat id_rsa"}, "tool_response": key}));
    std::fs::write(t.dir.join("my file.md"), "doc\n").unwrap();
    let file = t.dir.join("my file.md").to_string_lossy().to_string();
    t.rec(
        "PostToolUse",
        json!({"session_id": "s-8", "tool_name": "Write",
        "tool_input": {"file_path": file, "content": "{\"password\": \"hunter2\"}", "api_key": "abc",
                       "headers": {"Authorization": "Basic dXNlcjpwYXNz"}},
        "tool_response": {"config": {"client_secret": "zz9", "note": "lock order matters"}}}),
    );
    let text = t.journal_text();
    for secret in ["QUJDQUJD", "hunter2", "\"abc\"", "zz9", "dXNlcjpwYXNz"] {
        assert!(!text.contains(secret), "{secret} reached the journal");
    }
    let db = index::connect(&t.repo).unwrap();
    let hits = search::search(&db, "\"lock order\"", 10, None).unwrap();
    assert_eq!(index::files_of(&hits[0].files), ["my file.md"]);
}

#[test]
fn a_fact_deep_in_a_long_output_is_found_and_shown_around_its_place() {
    let t = setup();
    let filler: String = (0..400).map(|i| format!("line {i}: loading weights for layer {i}\n")).collect();
    let output = format!("{filler}Config init failed: full_key diarizer.clustering.parameters missing\n{filler}");
    t.rec("UserPromptSubmit", json!({"session_id": "s-long", "prompt": "run the diarization test"}));
    t.rec(
        "PostToolUse",
        json!({"session_id": "s-long", "tool_name": "Bash", "tool_input": {"command": "docker run x"}, "tool_response": output}),
    );
    let db = index::connect(&t.repo).unwrap();
    let found = turns::search_turns(&db, "config key missing diarizer", 5, None).unwrap();
    let shown: String = found[0]["events"].as_array().unwrap().iter().map(|e| e["text"].as_str().unwrap().to_string()).collect();
    assert!(shown.contains("diarizer.clustering.parameters"), "{shown}");
    assert!(shown.chars().count() < 4000, "the window, not the whole output");
}

#[test]
fn codex_and_qwen_payloads_are_recorded() {
    let t = setup();
    let mut p = json!({"session_id": "c-1", "tool_name": "apply_patch",
        "tool_input": {"input": "*** Begin Patch\n*** Update File: app.py\n@@\n-    return 1\n+    return 3\n*** End Patch"},
        "tool_response": "Success"});
    p["cwd"] = Value::from(t.dir.to_string_lossy().to_string());
    capture::record("codex", "PostToolUse", &p).unwrap();
    let stop = json!({"session_id": "c-1", "cwd": t.dir.to_string_lossy(), "last_assistant_message": "Patched app.py"});
    capture::record("codex", "Stop", &stop).unwrap();
    let q = json!({"session_id": "q-1", "cwd": t.dir.to_string_lossy(), "tool_name": "write_file",
                   "tool_input": {"file_path": t.dir.join("app.py").to_string_lossy()}, "tool_response": "ok"});
    capture::record("qwen", "PostToolUse", &q).unwrap();
    let c = t.events("c-1");
    assert_eq!(c[0]["type"], "edit");
    assert_eq!(c[0]["data"]["files"], json!(["app.py"]));
    assert_eq!(c[1]["data"]["reply"], "Patched app.py");
    assert_eq!(t.events("q-1")[0]["data"]["files"], json!(["app.py"]));
    assert_eq!(t.events("q-1")[0]["agent"], "qwen");
}

#[test]
fn install_writes_each_agents_hooks_and_keeps_them_out_of_git() {
    let t = setup();
    let agents: Vec<String> = ["claude", "codex", "qwen"].iter().map(|s| s.to_string()).collect();
    install::install(&t.repo, "/opt/kyb/kyb-server", &agents).unwrap();
    install::install(&t.repo, "/opt/kyb/kyb-server", &agents).unwrap(); // idempotent
    for (agent, rel) in [("claude", ".claude/settings.local.json"), ("codex", ".codex/hooks.json"), ("qwen", ".qwen/settings.json")] {
        let cfg: Value = serde_json::from_str(&std::fs::read_to_string(t.dir.join(rel)).unwrap()).unwrap();
        let cmds = cfg["hooks"]["PostToolUse"].as_array().unwrap();
        assert_eq!(cmds.len(), 1, "{rel}");
        assert_eq!(cmds[0]["hooks"][0]["command"], format!("'/opt/kyb/kyb-server' journal hook {agent} PostToolUse"));
    }
    assert_eq!(out(&t.dir, &["status", "--porcelain"]), "", "the hook files are excluded from git");
    // a tracked agent file is left alone
    let t2 = setup();
    std::fs::create_dir_all(t2.dir.join(".qwen")).unwrap();
    std::fs::write(t2.dir.join(".qwen/settings.json"), "{}\n").unwrap();
    git(&t2.dir, &["add", ".qwen/settings.json"]);
    git(&t2.dir, &["commit", "-q", "-m", "qwen settings"]);
    let lines = install::install(&t2.repo, "/opt/kyb/kyb-server", &["qwen".to_string()]).unwrap();
    assert!(lines.iter().any(|l| l.starts_with("skipped qwen")));
    assert_eq!(std::fs::read_to_string(t2.dir.join(".qwen/settings.json")).unwrap(), "{}\n");
}

#[test]
fn a_projects_own_hook_or_hook_manager_blocks_install() {
    let t = setup();
    let own = t.dir.join(".git/hooks/pre-push");
    std::fs::write(&own, "#!/bin/sh\nexit 0\n").unwrap();
    assert!(install::install(&t.repo, "/usr/bin/true", &["claude".to_string()]).is_err());
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "#!/bin/sh\nexit 0\n");
    assert!(!t.dir.join(".claude/settings.local.json").exists());
    std::fs::remove_file(&own).unwrap();
    git(&t.dir, &["config", "core.hooksPath", ".husky/_"]);
    assert!(install::install(&t.repo, "/usr/bin/true", &["claude".to_string()]).is_err());
}

#[test]
fn old_events_turn_cold_and_lose_their_vectors() {
    let t = setup();
    let old = chrono::Utc::now().timestamp() - 200 * 86400;
    capture::import(&t.repo, &json!({"session": "old", "type": "reply", "at": old, "data": {"reply": "an old answer"}})).unwrap();
    capture::import(&t.repo, &json!({"session": "new", "type": "reply", "data": {"reply": "a new answer"}})).unwrap();
    let db = index::connect(&t.repo).unwrap();
    db.execute("INSERT INTO vectors(chunk, vec) SELECT id, x'00' FROM chunks", []).unwrap();
    drop(db);
    let report = maintain::gc(&t.repo).unwrap();
    assert_eq!(report["cold_events"], 1);
    assert_eq!(report["vectors_dropped"], 1);
    let db = index::connect(&t.repo).unwrap();
    assert_eq!(db.query_row("SELECT COUNT(*) FROM vectors", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    // cold events are still found by words
    assert_eq!(search::search(&db, "old answer", 5, None).unwrap()[0].session, "old");
}

#[test]
fn digest_condenses_a_session() {
    let t = setup();
    t.session("s-1");
    t.rec(
        "PostToolUse",
        json!({"session_id": "s-1", "tool_name": "Bash", "tool_input": {"command": "pytest"},
                                "tool_response": "collected 3 items\nFAILED test_app.py::test_a - AssertionError"}),
    );
    git(&t.dir, &["commit", "-q", "-am", "a returns two"]);
    link::link_commit(&t.repo).unwrap();
    let d = commands::digest(&index::connect(&t.repo).unwrap(), "s-1", false).unwrap();
    assert!(d["requests"][0].as_str().unwrap().starts_with("make a() return two"));
    assert_eq!(d["final_reply"], "Done: a() returns 2 now.");
    assert_eq!(d["files_edited"], json!(["app.py"]));
    assert!(d["errors_seen"][0]["lines"][0].as_str().unwrap().contains("FAILED"));
    assert!(d["commits"][0].as_str().unwrap().contains("a returns two"));
}

#[test]
fn rebuild_restores_the_index_from_git() {
    let t = setup();
    t.session("s-1");
    std::fs::remove_file(t.repo.kyb_dir().unwrap().join("index.sqlite")).unwrap();
    assert_eq!(index::rebuild(&t.repo).unwrap(), 3);
    let db = index::connect(&t.repo).unwrap();
    assert_eq!(search::search(&db, "returns", 5, None).unwrap().len(), 1);
}

#[test]
fn a_sha256_project_records_events() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("sha256proj");
    std::fs::create_dir(&d).unwrap();
    if !git(&d, &["init", "-q", "--object-format=sha256"]).status.success() {
        return; // this git has no sha256 support
    }
    std::fs::write(d.join("f.txt"), "x\n").unwrap();
    git(&d, &["add", "f.txt"]);
    git(&d, &["commit", "-q", "-m", "init"]);
    let c = capture::record("claude", "UserPromptSubmit", &json!({"session_id": "s-256", "cwd": d.to_string_lossy(), "prompt": "hi"}))
        .unwrap()
        .unwrap();
    assert_eq!(c.len(), 64);
}
