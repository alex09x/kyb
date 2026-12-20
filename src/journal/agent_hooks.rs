/*
 * KYB (Know Your Business) — project-local agent integrations
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{git::Repo, install::quote};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const EVENTS: &[&str] = &["UserPromptSubmit", "PostToolUse", "Stop"];
const PI: &str = include_str!("pi-extension.ts");
const OPENCODE: &str = include_str!("opencode-plugin.ts");
const AGY: &str = "kyb-journal";

pub(super) fn defaults() -> Vec<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let present = |dir: &str| home.as_ref().is_some_and(|h| h.join(dir).is_dir());
    let configured = |name: &str| std::env::var_os(name).is_some_and(|v| Path::new(&v).is_dir());
    let mut agents = vec![];
    for (agent, dir, env) in [
        ("claude", ".claude", "CLAUDE_CONFIG_DIR"),
        ("codex", ".codex", "CODEX_HOME"),
        ("qwen", ".qwen", "QWEN_HOME"),
        ("pi", ".pi/agent", "PI_CODING_AGENT_DIR"),
        ("cursor", ".cursor", "CURSOR_CONFIG_DIR"),
    ] {
        if present(dir) || configured(env) {
            agents.push(agent.to_string());
        }
    }
    if [".gemini/antigravity-cli", ".gemini/antigravity", ".gemini/antigravity-ide"].iter().any(|d| present(d)) {
        agents.push("antigravity".into());
    }
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".config")));
    if present(".copilot")
        || configured("COPILOT_HOME")
        || config.as_ref().is_some_and(|p| p.join("github-copilot").is_dir())
        || [
            "Library/Application Support/Code/User/globalStorage/github.copilot-chat",
            ".config/Code/User/globalStorage/github.copilot-chat",
        ]
        .iter()
        .any(|d| present(d))
        || [".vscode/extensions", ".vscode-insiders/extensions", ".vscode-server/extensions"].iter().any(|d| {
            home.as_ref()
                .and_then(|h| h.join(d).read_dir().ok())
                .is_some_and(|entries| entries.flatten().any(|e| e.file_name().to_string_lossy().starts_with("github.copilot-")))
        })
    {
        agents.push("copilot".into());
    }
    if config.as_ref().is_some_and(|p| p.join("muse").is_dir()) {
        agents.push("muse".into());
    }
    if config.as_ref().is_some_and(|p| p.join("opencode").is_dir()) || configured("OPENCODE_CONFIG_DIR") || present(".opencode") {
        agents.push("opencode".into());
    }
    agents
}

fn file(agent: &str) -> Result<&'static str> {
    match agent {
        "claude" => Ok(".claude/settings.local.json"),
        "codex" => Ok(".codex/hooks.json"),
        "qwen" => Ok(".qwen/settings.json"),
        "antigravity" | "agy" => Ok(".agents/hooks.json"),
        "pi" => Ok(".pi/extensions/kyb-journal.ts"),
        "muse" => Ok(".muse/hooks.json"),
        "opencode" => Ok(".opencode/plugin/kyb-journal.ts"),
        "cursor" => Ok(".cursor/hooks.json"),
        "copilot" => Ok(".github/hooks/kyb-journal.json"),
        _ => bail!("unknown agent {agent} (claude, codex, qwen, antigravity, pi, muse, opencode, cursor, copilot)"),
    }
}

// Do not follow a checkout's symlinks into the user's global configuration.
fn existing(repo: &Repo, rel: &str) -> Result<Option<String>> {
    let mut p = repo.top.clone();
    for part in Path::new(rel) {
        p.push(part);
        match p.symlink_metadata() {
            Ok(m) => ensure!(!m.is_symlink(), "refusing a symlink in {rel}"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    ensure!(p.is_file(), "{rel} must be a regular file");
    Ok(Some(std::fs::read_to_string(p)?))
}

fn agy_config(exe: &str) -> Value {
    let handler = |event: &str| {
        json!({"type":"command", "timeout":10,
        "command":format!("{} journal hook antigravity {event}",quote(exe))})
    };
    json!({
        "PreInvocation": [handler("PreInvocation")],
        "PostToolUse": [{"matcher":"*", "hooks":[handler("PostToolUse")]}],
        "Stop": [handler("Stop")],
    })
}

fn configure_agy(cfg: &mut Value, exe: &str) -> Result<()> {
    let mut new = agy_config(exe);
    if let Some(old) = cfg.get(AGY) {
        let mut owned = old.clone();
        if let Some(enabled) = owned.as_object_mut().and_then(|o| o.remove("enabled")) {
            new["enabled"] = enabled;
        }
        let previous = owned["PreInvocation"][0]["command"]
            .as_str()
            .and_then(|s| s.strip_suffix("' journal hook antigravity PreInvocation"))
            .and_then(|s| s.strip_prefix('\''))
            .map(|s| s.replace(r"'\''", "'"));
        ensure!(previous.is_some_and(|path| owned == agy_config(&path)), "existing {AGY} hook was customized, leaving it alone");
    }
    cfg[AGY] = new;
    Ok(())
}

fn extension(template: &str, exe: &str) -> String {
    let body = template.replacen("\"__KYB_EXECUTABLE__\"", &Value::from(exe).to_string(), 1);
    format!("// kyb-journal generated sha256={:x}\n{body}", Sha256::digest(body.as_bytes()))
}

fn render(agent: &str, rel: &str, exe: &str, text: Option<&str>) -> Result<String> {
    if matches!(agent, "pi" | "opencode") {
        if let Some(old) = text {
            let generated = old
                .split_once('\n')
                .is_some_and(|(header, body)| header == format!("// kyb-journal generated sha256={:x}", Sha256::digest(body.as_bytes())));
            ensure!(generated, "{rel} already contains a different or modified extension");
        }
        return Ok(extension(if agent == "pi" { PI } else { OPENCODE }, exe));
    }
    let mut cfg: Value = serde_json::from_str(text.unwrap_or("{}")).with_context(|| format!("{rel} is not valid JSON"))?;
    ensure!(cfg.is_object(), "{rel} is not a JSON object");
    let before = cfg.clone();
    if matches!(agent, "cursor" | "copilot") {
        super::editor_hooks::configure(&mut cfg, agent, exe)?;
    } else if matches!(agent, "antigravity" | "agy") {
        configure_agy(&mut cfg, exe)?;
    } else {
        ensure!(cfg.get("hooks").is_none_or(Value::is_object), "{rel}: hooks must be an object");
        for event in EVENTS {
            ensure!(cfg["hooks"].get(*event).is_none_or(Value::is_array), "{rel}: hooks.{event} must be an array");
        }
        merge(&mut cfg, agent, exe);
    }
    if let Some(t) = text.filter(|_| cfg == before) {
        return Ok(t.to_owned());
    }
    Ok(serde_json::to_string_pretty(&cfg)? + "\n")
}

pub(super) fn check(repo: &Repo, agent: &str, exe: &str) -> Result<()> {
    let rel = file(agent)?;
    if repo.git_checked(&["ls-files", "--", rel])?.trim() == rel {
        return Ok(());
    }
    render(agent, rel, exe, existing(repo, rel)?.as_deref())?;
    // A project .gitignore can override info/exclude. In verbose mode Git
    // reports the negative rule even when the file does not yet exist.
    let rule = repo.git(&["check-ignore", "-v", "--", rel]);
    let negated = rule.split_once('\t').and_then(|(head, _)| head.rsplit_once(':')).is_some_and(|(_, pattern)| pattern.starts_with('!'));
    ensure!(!negated, "project rules prevent excluding {rel}");
    Ok(())
}

pub(super) fn install(repo: &Repo, exe: &str, agent: &str) -> Result<String> {
    let rel = file(agent)?;
    if repo.git_checked(&["ls-files", "--", rel])?.trim() == rel {
        return Ok(format!("skipped {agent}: {rel} is tracked by git"));
    }
    let old = existing(repo, rel)?;
    let output = render(agent, rel, exe, old.as_deref())?;
    let exclude = repo.common.join("info/exclude");
    if repo.git(&["check-ignore", "--", rel]).trim().is_empty() {
        use std::io::Write;
        std::fs::create_dir_all(repo.common.join("info"))?;
        let rule = format!("/{rel}");
        if !std::fs::read_to_string(&exclude).unwrap_or_default().lines().any(|l| l.trim() == rule) {
            let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&exclude)?;
            writeln!(out, "\n# kyb-journal: local {agent} integration\n{rule}")?;
        }
        ensure!(!repo.git(&["check-ignore", "--", rel]).trim().is_empty(), "project rules prevent excluding {rel}");
    }
    if old.as_deref() != Some(&output) {
        let path = repo.top.join(rel);
        std::fs::create_dir_all(path.parent().context("agent parent")?)?;
        let tmp = path.with_extension(format!("kyb-{}.tmp", std::process::id()));
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        let result = (|| -> Result<()> {
            use std::io::Write;
            super::git::set_mode(&tmp, 0o600)?;
            f.write_all(output.as_bytes())?;
            ensure!(existing(repo, rel)? == old, "{rel} changed while installing");
            std::fs::rename(&tmp, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result?;
    }
    Ok(format!("{agent} integration in {rel}{}", next_step(agent)))
}

/// What the client still needs before it runs project hooks. Codex skips them silently until
/// the project is trusted and each hook approved.
fn next_step(agent: &str) -> &'static str {
    match agent {
        "codex" => {
            "\n  codex runs project hooks only in a trusted project, each hook approved once: start codex here, \
             trust the project and answer 'Trust all and continue' when it asks to review hooks; \
             until then nothing is recorded"
        }
        _ => "",
    }
}

fn merge(cfg: &mut Value, agent: &str, exe: &str) {
    for ev in EVENTS {
        let cmd = format!("{} journal hook {agent} {ev}", quote(exe));
        // our handler from an earlier install (another binary path) is replaced; nothing else
        // in its entry is touched, and an entry is dropped only when nothing else is left
        let ours_tail = format!("kyb-server' journal hook {agent} {ev}");
        let stale = |x: &Value| x["command"].as_str().is_some_and(|c| c.starts_with('\'') && c.ends_with(&ours_tail) && c != cmd);
        let mut list: Vec<Value> = cfg["hooks"][*ev].as_array().cloned().unwrap_or_default();
        let had = list.clone();
        for e in list.iter_mut() {
            if let Some(h) = e["hooks"].as_array_mut() {
                h.retain(|x| !stale(x));
            }
        }
        list.retain(|e| e["hooks"].as_array().is_none_or(|h| !h.is_empty()));
        if list != had {
            cfg["hooks"][*ev] = Value::Array(list.clone());
        }
        let present =
            list.iter().any(|e| e["hooks"].as_array().is_some_and(|h| h.iter().any(|x| x["command"].as_str() == Some(cmd.as_str()))));
        if !present {
            let mut entry = json!({"hooks": [{"type": "command", "command": cmd, "timeout": 10}]});
            if *ev == "PostToolUse" {
                entry["matcher"] = Value::from(".*");
            }
            let mut list = list;
            list.push(entry);
            cfg["hooks"][*ev] = Value::Array(list);
        }
    }
}
