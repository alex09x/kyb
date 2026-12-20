/*
 * KYB (Know Your Business) — installation and event tests for local agent hooks
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::tests::{git, setup};
use super::{antigravity, install};
use serde_json::{json, Value};
use std::fs;

#[test]
fn pi_and_antigravity_updates_preserve_local_customizations() {
    let t = setup();
    let agents = ["pi".into(), "antigravity".into()];
    let pi = t.dir.join(".pi/extensions/kyb-journal.ts");
    let agy = t.dir.join(".agents/hooks.json");
    fs::create_dir_all(agy.parent().unwrap()).unwrap();
    fs::write(&agy, r#"{"other":{"Stop":[{"command":"my-command"}]}}"#).unwrap();
    install::install(&t.repo, "/old user's/bin/kyb-server", &agents).unwrap();
    let mut config: Value = serde_json::from_str(&fs::read_to_string(&agy).unwrap()).unwrap();
    config["kyb-journal"]["enabled"] = Value::Bool(false);
    fs::write(&agy, config.to_string()).unwrap();
    install::install(&t.repo, "/new/bin/kyb-server", &agents).unwrap();
    let config: Value = serde_json::from_str(&fs::read_to_string(&agy).unwrap()).unwrap();
    assert_eq!(config["kyb-journal"]["enabled"], false);
    assert_eq!(config["other"]["Stop"][0]["command"], "my-command");
    let cmd = config["kyb-journal"]["Stop"][0]["command"].as_str().unwrap();
    assert!(cmd.contains("/new/bin/kyb-server"));
    assert!(fs::read_to_string(&pi).unwrap().contains("/new/bin/kyb-server"));
    fs::write(&pi, "// my own extension").unwrap();
    assert!(install::install(&t.repo, "/third/kyb-server", &agents).is_err());
    assert_eq!(fs::read_to_string(&pi).unwrap(), "// my own extension");
    assert!(!fs::read_to_string(&agy).unwrap().contains("/third/"));
}

#[test]
fn tracked_pi_and_antigravity_files_stay_untouched() {
    let t = setup();
    for name in [".pi/extensions/kyb-journal.ts", ".agents/hooks.json"] {
        let p = t.dir.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "tracked by project").unwrap();
        git(&t.dir, &["add", name]);
    }
    let out = install::install(&t.repo, "/bin/kyb-server", &["pi".into(), "agy".into()]).unwrap();
    assert_eq!(out.iter().filter(|s| s.starts_with("skipped ")).count(), 2);
    assert_eq!(fs::read_to_string(t.dir.join(".agents/hooks.json")).unwrap(), "tracked by project");
    assert_eq!(fs::read_to_string(t.dir.join(".pi/extensions/kyb-journal.ts")).unwrap(), "tracked by project");
}

#[test]
#[cfg(unix)]
fn agent_install_rejects_redirected_extension_directory_before_enabling_hooks() {
    let t = setup();
    let outside = t.tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, t.dir.join(".pi")).unwrap();
    assert!(install::install(&t.repo, "/bin/kyb-server", &["antigravity".into(), "pi".into()]).is_err());
    assert!(!t.dir.join(".agents/hooks.json").exists());
    assert!(!t.dir.join(".git/hooks/pre-push").exists());
    assert!(!outside.join("extensions").exists());
}

#[test]
fn agy_uses_conversation_and_cwd_and_skips_ambiguous_roots() {
    let mut request = json!({"conversationId":"example","rootConversationId":"parent",
        "lastUserInput":"Document the change","invocationNum":0,"workspacePaths":["/one","/two"]});
    assert!(antigravity::normalize("PreInvocation", &request).is_none());
    request["cwd"] = json!("/two/sub");
    let (_, p) = antigravity::normalize("PreInvocation", &request).unwrap();
    assert_eq!(p["cwd"], "/two/sub");
    assert_eq!(p["session_id"], "example");
    request["invocationNum"] = json!(2);
    assert!(antigravity::normalize("PreInvocation", &request).is_none());
    request["toolCall"] = json!({"id":"abc","name":"multi_replace_file_content","args":{
        "TargetFile":"file.txt","ReplacementChunks":[{"TargetContent":"old","ReplacementContent":"new"}]}});
    request["error"] = json!("write failed");
    let (_, p) = antigravity::normalize("PostToolUse", &request).unwrap();
    assert_eq!(p["tool_input"]["edits"][0]["new_string"], "new");
    assert_eq!(p["is_error"], true);
    request["transcriptPath"] = json!("/unrelated/transcript.jsonl");
    let (kind, p) = antigravity::normalize("Stop", &request).unwrap();
    assert_eq!(kind, "Stop");
    assert!(p.get("last_assistant_message").is_none());
}

#[test]
fn agy_reads_the_reply_from_either_transcript_name() {
    let t = setup();
    let home = t.tmp.path().join("home");
    let logs = home.join(".gemini/antigravity-cli/brain/conv-7/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let rows = [
        json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","content":"Show the Velbrook head"}),
        json!({"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"run_command","args":{"CommandLine":"git log -1"}}]}),
        json!({"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","content":"f4fb80b"}),
    ];
    let body: String = rows.iter().map(|r| r.to_string() + "\n").collect();
    for name in ["transcript.jsonl", "transcript_full.jsonl"] {
        fs::write(logs.join(name), &body).unwrap();
        let p = json!({"transcriptPath": logs.join(name)});
        assert_eq!(antigravity::last_response_in(&home, &p, "conv-7").as_deref(), Some("f4fb80b"), "{name}");
    }
    // any other file there is not read
    fs::write(logs.join("other.jsonl"), &body).unwrap();
    assert_eq!(antigravity::last_response_in(&home, &json!({"transcriptPath": logs.join("other.jsonl")}), "conv-7"), None);
}

#[test]
fn an_ignore_override_fails_before_the_first_hook() {
    let t = setup();
    fs::write(t.dir.join(".gitignore"), "!.agents/hooks.json\n").unwrap();
    assert!(install::install(&t.repo, "/bin/kyb-server", &["pi".into(), "agy".into()]).is_err());
    assert!(!t.dir.join(".pi/extensions/kyb-journal.ts").exists());
    assert!(!t.dir.join(".git/hooks/pre-push").exists());
}

#[test]
fn older_unchanged_extensions_can_upgrade() {
    use sha2::{Digest, Sha256};
    let t = setup();
    for (agent, rel) in [("pi", ".pi/extensions/kyb-journal.ts"), ("opencode", ".opencode/plugin/kyb-journal.ts")] {
        let p = t.dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let prior = "// previous extension\n";
        fs::write(&p, format!("// kyb-journal generated sha256={:x}\n{prior}", Sha256::digest(prior.as_bytes()))).unwrap();
        install::install(&t.repo, "/bin/kyb-server", &[agent.into()]).unwrap();
        let installed = fs::read_to_string(&p).unwrap();
        assert!(installed.contains("/bin/kyb-server"));
        fs::write(&p, installed + "\n// local edits\n").unwrap();
        assert!(install::install(&t.repo, "/other/kyb-server", &[agent.into()]).is_err());
    }
}

#[test]
fn muse_existing_hooks_remain_and_an_upgrade_replaces_just_ours() {
    let t = setup();
    let path = t.dir.join(".muse/hooks.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let prior = json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":"existing"}]}]},"project":"fixture"});
    fs::write(&path, prior.to_string()).unwrap();
    for bin in ["/old/kyb-server", "/new/kyb-server"] {
        install::install(&t.repo, bin, &["muse".into()]).unwrap();
    }
    let cfg: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(cfg["project"], "fixture");
    assert_eq!(cfg["hooks"]["Stop"][0], prior["hooks"]["Stop"][0]);
    assert_eq!(cfg["hooks"]["Stop"].as_array().unwrap().len(), 2);
    assert_eq!(cfg["hooks"]["Stop"][1]["hooks"][0]["command"], "'/new/kyb-server' journal hook muse Stop");
}

/// A stand-in for `codex app-server`: canned hooks/list answers before and after a write,
/// every config/batchWrite request kept in `writes`.
#[cfg(unix)]
fn fake_codex(dir: &std::path::Path, untrusted: &Value, trusted: &Value) -> String {
    fs::write(dir.join("untrusted.json"), untrusted.to_string()).unwrap();
    fs::write(dir.join("trusted.json"), trusted.to_string()).unwrap();
    let script = dir.join("codex");
    let body = r#"#!/bin/sh
d=$(dirname "$0")
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  [ -z "$id" ] && continue
  case "$line" in
    *'"hooks/list"'*) f=untrusted; [ -f "$d/writes" ] && f=trusted
      [ -f "$d/approved.json" ] && [ -f "$d/writes" ] && [ "$(wc -l < "$d/writes")" -ge 2 ] && f=approved
      printf '{"method":"note"}\n{"id":%s,"result":%s}\n' "$id" "$(cat "$d/$f.json")" ;;
    *'"config/batchWrite"'*) printf '%s\n' "$line" >> "$d/writes"; printf '{"id":%s,"result":{"status":"ok"}}\n' "$id" ;;
    *) printf '{"id":%s,"result":{}}\n' "$id" ;;
  esac
done
"#;
    executable(&script, body)
}

/// A shell script written and made runnable, returned once it runs. A script just written can
/// fail to start ("text file busy") while another test thread forks with its write descriptor
/// not yet closed; the dry run (no arguments, no input) waits that out.
#[cfg(unix)]
fn executable(path: &std::path::Path, body: &str) -> String {
    fs::write(path, body).unwrap();
    let mut perm = fs::metadata(path).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    fs::set_permissions(path, perm).unwrap();
    for _ in 0..200 {
        match std::process::Command::new(path).stdin(std::process::Stdio::null()).output() {
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => break,
        }
    }
    path.to_string_lossy().to_string()
}

#[cfg(unix)]
#[test]
fn codex_trust_approves_only_our_hooks_with_the_hash_codex_computed() {
    let t = setup();
    let top = t.dir.canonicalize().unwrap();
    let source = top.join(".codex/hooks.json").to_string_lossy().to_string();
    let hook = |key: &str, command: &str, status: &str| {
        json!({"key": format!("{source}:{key}:0:0"), "command": command, "sourcePath": source,
               "currentHash": format!("sha256:{key}"), "trustStatus": status})
    };
    let mine = |status: &str| {
        let mut list = vec![hook("stop", "'/opt/kyb/kyb-server' journal hook codex Stop", status)];
        list.push(hook("post_tool_use", "'/opt/kyb/kyb-server' journal hook codex PostToolUse", status));
        list.push(hook("user_prompt_submit", "'/opt/kyb/kyb-server' journal hook codex UserPromptSubmit", status));
        list.push(hook("pre_tool_use", "someone-elses-guard", "untrusted"));
        // our command under an event install never writes it to
        list.push(hook("pre_tool_use", "'/opt/kyb/kyb-server' journal hook codex Stop", "untrusted"));
        // starts like ours, is not ours
        list.push(hook("session_start", "'/opt/kyb/kyb-server' journal hook codex Stop; other-command", "untrusted"));
        json!({"data": [{"cwd": top, "hooks": list}]})
    };
    let bin = fake_codex(t.tmp.path(), &mine("untrusted"), &mine("trusted"));
    let note = super::codex_trust::trust_with(&bin, &t.dir, "/opt/kyb/kyb-server").unwrap();
    assert_eq!(note, "codex: approved the journal hooks");
    let writes = fs::read_to_string(t.tmp.path().join("writes")).unwrap();
    let sent: Value = serde_json::from_str(writes.lines().next().unwrap()).unwrap();
    let state = &sent["params"]["edits"][0];
    assert_eq!(state["keyPath"], "hooks.state");
    assert_eq!(state["value"][format!("{source}:stop:0:0")]["trusted_hash"], "sha256:stop");
    assert_eq!(state["value"].as_object().unwrap().len(), 3, "someone else's hook stays for its owner to review: {state}");
    // once trusted, nothing more is written
    assert_eq!(
        super::codex_trust::trust_with(&bin, &t.dir, "/opt/kyb/kyb-server").unwrap(),
        "codex: the journal hooks were already trusted"
    );
    assert_eq!(fs::read_to_string(t.tmp.path().join("writes")).unwrap().lines().count(), 1);
}

#[cfg(unix)]
#[test]
fn codex_trusts_the_project_only_when_its_codex_config_is_the_journal_hooks_alone() {
    let t = setup();
    install::install(&t.repo, "/opt/kyb/kyb-server", &["codex".into()]).unwrap();
    let top = t.dir.canonicalize().unwrap();
    let source = top.join(".codex/hooks.json").to_string_lossy().to_string();
    let listed = |status: &str| {
        let hooks: Vec<Value> = [("PostToolUse", "post_tool_use"), ("UserPromptSubmit", "user_prompt_submit"), ("Stop", "stop")]
            .iter()
            .map(|(e, k)| {
                json!({"key": format!("{source}:{k}:0:0"), "command": format!("'/opt/kyb/kyb-server' journal hook codex {e}"),
                       "sourcePath": source, "currentHash": format!("sha256:{e}"), "trustStatus": status})
            })
            .collect();
        json!({"data": [{"cwd": top, "hooks": hooks}]})
    };
    // an untrusted project's hooks are not listed at all
    let bin = fake_codex(t.tmp.path(), &json!({"data": [{"cwd": top, "hooks": []}]}), &listed("untrusted"));
    fs::write(t.tmp.path().join("approved.json"), listed("trusted").to_string()).unwrap();

    // config of the project's own next to ours: nothing is trusted, nothing written
    fs::write(t.dir.join(".codex/config.toml"), "model = \"x\"\n").unwrap();
    let e = super::codex_trust::trust_with(&bin, &t.dir, "/opt/kyb/kyb-server").unwrap_err();
    assert!(format!("{e:#}").contains("config.toml"), "{e:#}");
    assert!(!t.tmp.path().join("writes").exists());

    fs::remove_file(t.dir.join(".codex/config.toml")).unwrap();
    // our command once more, under an event install never writes
    let path = t.dir.join(".codex/hooks.json");
    let written = fs::read_to_string(&path).unwrap();
    let mut extra: Value = serde_json::from_str(&written).unwrap();
    extra["hooks"]["PreToolUse"] = extra["hooks"]["Stop"].clone();
    fs::write(&path, extra.to_string()).unwrap();
    assert!(super::codex_trust::trust_with(&bin, &t.dir, "/opt/kyb/kyb-server").is_err());
    assert!(!t.tmp.path().join("writes").exists());
    fs::write(&path, written).unwrap();
    let note = super::codex_trust::trust_with(&bin, &t.dir, "/opt/kyb/kyb-server").unwrap();
    assert_eq!(note, "codex: trusted the project, approved the journal hooks");
    let writes = fs::read_to_string(t.tmp.path().join("writes")).unwrap();
    let first: Value = serde_json::from_str(writes.lines().next().unwrap()).unwrap();
    assert_eq!(first["params"]["edits"][0]["value"][top.to_string_lossy().as_ref()]["trust_level"], "trusted");
}

#[test]
fn a_missing_codex_leaves_the_install_done_and_says_what_to_do() {
    let t = setup();
    let done = install::install(&t.repo, "/opt/kyb/kyb-server", &["codex".into()]).unwrap();
    assert!(t.dir.join(".codex/hooks.json").exists());
    assert!(done.iter().any(|l| l.starts_with("codex: could not approve") && l.contains("Trust all and continue")), "{done:?}");
}

#[test]
fn locked_git_config_leaves_agent_and_git_hooks_alone() {
    let t = setup();
    fs::write(t.dir.join(".git/config.lock"), "").unwrap();
    assert!(install::install(&t.repo, "/bin/kyb-server", &["muse".into()]).is_err());
    assert!(!t.dir.join(".git/hooks/pre-push").exists());
    assert!(!t.dir.join(".git/hooks/post-commit").exists());
    assert!(!t.dir.join(".muse/hooks.json").exists());
}

#[cfg(unix)]
#[test]
fn a_client_that_hangs_is_stopped_with_what_it_started() {
    let t = setup();
    let pidfile = t.tmp.path().join("bg.pid");
    let mut cmd = std::process::Command::new("sh");
    cmd.args(["-c", "sleep 30 & echo $! > \"$1\"; sleep 30", "sh"]).arg(&pidfile);
    let began = std::time::Instant::now();
    let e = install::bounded(cmd, std::time::Duration::from_secs(1)).unwrap_err();
    assert_eq!(e.to_string(), "no answer in 1s");
    assert!(began.elapsed() < std::time::Duration::from_secs(10));
    // the sleep it left in the background is gone too (a zombie waiting for its reaper counts)
    let pid = fs::read_to_string(&pidfile).unwrap().trim().to_string();
    let alive = || {
        let ps = std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid]).output().unwrap();
        let stat = String::from_utf8_lossy(&ps.stdout).trim().to_string();
        !stat.is_empty() && !stat.starts_with('Z')
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while alive() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!alive(), "the background sleep {pid} still runs");
    // the client is gone at once, what it left holds its output open
    let mut gone = std::process::Command::new("sh");
    gone.args(["-c", "sleep 30 & echo hi"]);
    let began = std::time::Instant::now();
    assert!(install::bounded(gone, std::time::Duration::from_secs(1)).is_err());
    assert!(began.elapsed() < std::time::Duration::from_secs(10));
    let mut ok = std::process::Command::new("sh");
    ok.args(["-c", "echo done; echo note >&2"]);
    let out = install::bounded(ok, std::time::Duration::from_secs(10)).unwrap();
    assert_eq!((out.stdout.as_slice(), out.stderr.as_slice()), (&b"done\n"[..], &b"note\n"[..]));
}

#[cfg(unix)]
#[test]
fn claude_search_tools_follow_the_binary_the_install_runs_from() {
    let t = setup();
    // a stand-in for `claude mcp`: one registration, kept in a file
    let reg = t.tmp.path().join("registered");
    let script = t.tmp.path().join("claude");
    let body = r#"#!/bin/sh
reg="$(dirname "$0")/registered"
case "$2" in
  add) [ -f "$reg" ] && { echo "MCP server kyb-journal already exists in local config" >&2; exit 1; }
       shift 6; echo "$1" > "$reg" ;;
  get) [ -f "$reg" ] && printf 'kyb-journal:\n  Type: stdio\n  Command: %s\n  Args: journal mcp\n' "$(cat "$reg")" ;;
  remove) rm -f "$reg" ;;
esac
"#;
    let bin = executable(&script, body);
    let first = install::claude_mcp(&bin, &t.dir, "/old/kyb-server");
    assert_eq!(first, "claude: journal search tools registered (MCP kyb-journal)");
    assert_eq!(install::claude_mcp(&bin, &t.dir, "/old/kyb-server"), "claude: MCP kyb-journal already registered");
    // installed again from elsewhere: the tools move to the new binary
    assert_eq!(install::claude_mcp(&bin, &t.dir, "/new/kyb-server"), "claude: MCP kyb-journal registered again, for this binary");
    assert_eq!(fs::read_to_string(&reg).unwrap().trim(), "/new/kyb-server");
}
