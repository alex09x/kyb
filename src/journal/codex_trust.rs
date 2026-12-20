/*
 * KYB (Know Your Business) — Codex hook trust for the local journal
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Codex runs a project's hooks only in a trusted project, and each hook only after it was
//! approved: its `hooks.state.<key>.trusted_hash` in ~/.codex/config.toml must match the hash
//! Codex computes for it. Until then it skips them without a word. The hash is Codex's own,
//! so it is asked from Codex itself, the way its TUI does: `codex app-server` over stdio,
//! `hooks/list` for the checkout, then `config/batchWrite`. Only our own hooks are approved.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

struct Server {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

impl Server {
    fn start(bin: &str) -> Result<Self> {
        let mut child = Command::new(bin)
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("could not start `{bin} app-server`"))?;
        let input = child.stdin.take().context("codex stdin")?;
        let out = child.stdout.take().context("codex stdout")?;
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut s = Server { child, input, lines, next: 0 };
        s.call("initialize", json!({"clientInfo": {"name": "kyb-journal", "version": env!("CARGO_PKG_VERSION")}}))?;
        writeln!(s.input, "{}", json!({"method": "initialized"}))?;
        Ok(s)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        writeln!(self.input, "{}", json!({"id": id, "method": method, "params": params}))?;
        self.input.flush()?;
        let until = Instant::now() + WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let line = self.lines.recv_timeout(left).with_context(|| format!("codex did not answer {method}"))?;
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            if msg["id"] != json!(id) {
                continue; // a notification, or an answer to something else
            }
            if !msg["error"].is_null() {
                bail!("codex {method}: {}", msg["error"]);
            }
            return Ok(msg["result"].clone());
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Our hooks in this checkout as Codex lists them: (key, current hash, trust status).
fn ours(server: &mut Server, top: &Path, exe: &str) -> Result<Vec<(String, String, String)>> {
    let listed = server.call("hooks/list", json!({"cwds": [top]}))?;
    let source = top.join(".codex/hooks.json");
    // exactly the commands install wrote: a longer one that merely starts like ours is someone
    // else's and stays for its owner to review
    let exact: Vec<String> = ["PostToolUse", "UserPromptSubmit", "Stop"]
        .iter()
        .map(|e| format!("{} journal hook codex {e}", super::install::quote(exe)))
        .collect();
    let hooks = listed["data"].as_array().into_iter().flatten().flat_map(|d| d["hooks"].as_array().into_iter().flatten());
    Ok(hooks
        .filter(|h| h["sourcePath"].as_str().map(Path::new) == Some(source.as_path()))
        .filter(|h| h["command"].as_str().is_some_and(|c| exact.iter().any(|e| e == c)))
        .map(|h| {
            let field = |k: &str| h[k].as_str().unwrap_or_default().to_string();
            (field("key"), field("currentHash"), field("trustStatus"))
        })
        .collect())
}

/// The project's Codex config is the journal's hooks and nothing else.
fn only_ours(top: &Path, exe: &str) -> Result<()> {
    let dir = top.join(".codex");
    let mut other: Vec<String> =
        std::fs::read_dir(&dir)?.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n != "hooks.json").collect();
    other.sort();
    if !other.is_empty() {
        bail!("the project has Codex config of its own ({}); trusting it is the project owner's call", other.join(", "));
    }
    let file: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("hooks.json"))?)?;
    // exactly what install writes: one hook per event, our command for that event, nothing else
    let events = ["PostToolUse", "UserPromptSubmit", "Stop"];
    let exact = file.as_object().is_some_and(|o| o.keys().all(|k| k == "hooks"))
        && file["hooks"].as_object().is_some_and(|hooks| {
            hooks.len() == events.len()
                && events.iter().all(|e| {
                    let commands: Vec<&Value> = hooks
                        .get(*e)
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .flat_map(|g| g["hooks"].as_array().into_iter().flatten())
                        .map(|h| &h["command"])
                        .collect();
                    commands == [&Value::from(format!("{} journal hook codex {e}", super::install::quote(exe)))]
                })
        });
    if !exact {
        bail!("{} holds hooks other than the journal's; trusting the project is its owner's call", dir.join("hooks.json").display());
    }
    Ok(())
}

/// Trust this checkout and approve our three hooks in Codex. Returns what it did.
pub(super) fn trust(top: &Path, exe: &str) -> Result<String> {
    trust_with(&std::env::var("KYB_CODEX_BIN").unwrap_or_else(|_| "codex".into()), top, exe)
}

pub(super) fn trust_with(bin: &str, top: &Path, exe: &str) -> Result<String> {
    let top = top.canonicalize()?;
    let mut server = Server::start(bin)?;
    let mut hooks = ours(&mut server, &top, exe)?;
    let mut done = vec![];
    if hooks.is_empty() {
        // project config is off until the project is trusted: its hooks are not even listed.
        // Trust turns on all of `.codex/`, so it is given here only when that holds nothing but
        // the hooks file install wrote; anything more is the project's, for its owner to trust
        only_ours(&top, exe)?;
        let path = top.to_string_lossy().to_string();
        let edit = json!({"keyPath": "projects", "value": {path: {"trust_level": "trusted"}}, "mergeStrategy": "upsert"});
        server.call("config/batchWrite", json!({"edits": [edit], "reloadUserConfig": true}))?;
        done.push("trusted the project");
        // a fresh server reads the project's config the trust just enabled
        drop(server);
        server = Server::start(bin)?;
        hooks = ours(&mut server, &top, exe)?;
    }
    if hooks.is_empty() {
        bail!("codex does not list the journal hooks of {}", top.display());
    }
    let pending: serde_json::Map<String, Value> =
        hooks.iter().filter(|(_, _, s)| s != "trusted").map(|(k, h, _)| (k.clone(), json!({"trusted_hash": h}))).collect();
    if !pending.is_empty() {
        let edit = json!({"keyPath": "hooks.state", "value": pending, "mergeStrategy": "upsert"});
        server.call("config/batchWrite", json!({"edits": [edit], "reloadUserConfig": true}))?;
        done.push("approved the journal hooks");
    }
    let left = ours(&mut server, &top, exe)?.into_iter().filter(|(_, _, s)| s != "trusted").count();
    if left > 0 {
        bail!("{left} journal hook(s) still not trusted by codex");
    }
    Ok(if done.is_empty() { "codex: the journal hooks were already trusted".into() } else { format!("codex: {}", done.join(", ")) })
}
