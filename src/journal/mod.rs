/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The local session journal: what agents asked, answered, ran and saw in one project,
//! recorded by their own hooks into a private git store next to the project and never pushed.
//! KYB holds what a fleet verified and decided; the journal holds what happened, here.

mod agent_hooks;
mod antigravity;
mod backfill;
pub mod capture;
mod carry;
mod codex_trust;
pub mod commands;
#[cfg(unix)]
mod daemon;
mod derived;
mod editor_hooks;
mod fast;
mod fit;
pub mod git;
mod global;
mod history;
pub mod index;
pub mod install;
pub mod language;
pub mod link;
pub mod maintain;
pub mod mcp;
mod notes;
mod owner;
mod recovery;
pub mod redact;
mod revisions;
pub mod search;
mod transcript;
pub mod turns;
mod vectors;
mod wait;
pub mod why;

pub mod merge;
pub mod query;
pub mod scope;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_agents;
#[cfg(test)]
mod tests_edges;
#[cfg(test)]
mod tests_editors;
#[cfg(test)]
mod tests_history;
#[cfg(test)]
mod tests_links;
#[cfg(test)]
mod tests_recovery;
#[cfg(test)]
mod tests_review;
#[cfg(test)]
mod tests_round2;
#[cfg(test)]
mod tests_scope;
#[cfg(test)]
mod tests_scale;

use anyhow::{anyhow, bail, Result};
use git::Repo;
use serde_json::Value;
use std::io::{BufRead, Read};

pub const USAGE: &str = "kyb-server journal <command>
  install [--agent NAME]...                project hooks for claude, codex, qwen, antigravity (agy),
                                           pi, muse, opencode, cursor and copilot (GitHub Copilot CLI and VS Code)
                                           default: detect agents by their config directories
                                           trust the project and reload extensions in each client
                                           also imports the sessions agents ran here before (history)
  history                                  import earlier Claude Code and Codex sessions of this checkout
                                           from their transcripts, then link the commits they made
  clients                                  approve the journal hooks in Codex and register the search
                                           tools in Claude Code for this checkout (a new worktree runs it)
  hook AGENT EVENT [--at UNIX_SECONDS]      record stdin using the live clock or an explicit replay time
  link                                     tie HEAD to the session that made it (git post-commit)
  checkout                                 agent hooks for a new worktree (git post-checkout)
  merged [FROM [TO [BRANCH]]]              tie commits a pull brought to their sessions (git post-merge)
  search [--events] [--limit N] QUERY      matching turns (or events); qualifiers file: agent: after: session: type:
  recent [N]                               the latest sessions
  show [--all] SESSION [START [END]]       events of a session (--all: every branch's)
  why PATH:LINE                            the session behind a line of code
  digest [--all] SESSION                   a session condensed, for keeping verified facts in KYB
  import                                   events as JSON lines on stdin (session, type, at, agent, data)
  rebuild                                  recreate the index from the journal
  wait [--timeout SECONDS]                 finish local embeddings, default 60 seconds
  gc                                       turn old events cold and pack the store
  mcp                                      the read tools as an MCP server on stdio

The local journal shares one embedding process across hooks and searches per user and model.
The release archives include multilingual IBM Granite Embedding 97M R2. Set KYB_JOURNAL_MODEL
to a directory with model.onnx and tokenizer.json to override it. The bundled weights select the
Granite profile even if moved. Other weights use the legacy BGE profile. The process exits after 300 idle
seconds (KYB_JOURNAL_IDLE_SECS). When unavailable, text search still works. During recovery
from an import or rebuild, semantic results can be incomplete while the client fills gaps.";

fn print(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn log_failure(e: &anyhow::Error) {
    // best effort: a hook must exit 0 whatever happens, logging included
    if let Ok(home) = std::env::var("HOME") {
        let p = std::path::Path::new(&home).join(".cache").join("kyb-journal.log");
        let _ = std::fs::create_dir_all(p.parent().expect("cache dir"));
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            use std::io::Write;
            let _ = writeln!(f, "{} {e:#}", chrono::Utc::now().to_rfc3339());
        }
    }
}

fn hook(rest: &[String], global: bool, mut stdin: impl Read) -> Result<()> {
    let [agent, event, options @ ..] = rest else {
        bail!("usage: journal hook AGENT EVENT [--at UNIX_SECONDS]")
    };
    let (agent, event) = (agent.as_str(), event.as_str());
    let at = match options {
        [] => None,
        [flag, value] if !global && flag == "--at" => {
            // Reject millisecond timestamps rather than silently recording the distant future.
            let Ok(at @ 0..=253_402_300_799) = value.parse::<i64>() else {
                bail!("--at expects Unix seconds between 1970 and 9999");
            };
            Some(at)
        }
        _ => bail!("expected journal hook AGENT EVENT [--at UNIX_SECONDS] or global-hook AGENT EVENT"),
    };
    let skipped = || {
        if at.is_some() {
            bail!("payload did not produce a replay event");
        }
        Ok(())
    };
    let mut run = || -> Result<()> {
        let mut input = String::new();
        stdin.read_to_string(&mut input)?;
        let mut payload: Value = serde_json::from_str(&input)?;
        if global && agent == "copilot" && !payload["cwd"].as_str().is_some_and(|s| std::path::Path::new(s).is_absolute()) {
            return Ok(());
        }
        if agent == "claude" && editor_hooks::foreign_claude_event(&payload) {
            return skipped();
        }
        let (agent, event, payload) = if agent == "gemini" {
            let Some(name) = global::gemini(event, &mut payload) else {
                return skipped();
            };
            (agent, name, payload)
        } else if matches!(agent, "antigravity" | "agy") {
            let Some((name, mut normalized)) = antigravity::normalize(event, &payload) else {
                return skipped();
            };
            global::copy_identity(&payload, &mut normalized);
            ("antigravity", name, normalized)
        } else if matches!(agent, "cursor" | "copilot") {
            let Some((name, mut normalized)) = editor_hooks::normalize(agent, event, &payload) else {
                return skipped();
            };
            global::copy_identity(&payload, &mut normalized);
            (agent, name, normalized)
        } else {
            (agent, event, payload)
        };
        if global {
            let Some(cwd) = payload["cwd"].as_str().filter(|s| std::path::Path::new(s).is_absolute()) else { return Ok(()) };
            if Repo::find(std::path::Path::new(cwd))?.common.join("kyb/no-capture").exists() {
                return Ok(());
            }
        }
        // A cancelled turn or missing transcript still ends a turn for GC.
        if event != "Stop"
            || !matches!(agent, "pi" | "omp" | "antigravity" | "opencode" | "cursor" | "copilot")
            || payload["last_assistant_message"].is_string()
        {
            if let Some(at) = at {
                // A replay has one explicit delivery, never a second global hook to pair.
                if capture::record_at(agent, event, &payload, at)?.is_none() {
                    bail!("unsupported journal replay event");
                }
            } else {
                global::record(agent, event, &payload, global)?;
            }
        } else if at.is_some() {
            return skipped();
        }
        // Wall-clock GC during a replay could discard the vectors we just wrote.
        if event == "Stop" && at.is_none() {
            let cwd = payload["cwd"].as_str().unwrap_or(".");
            maintain::maybe_gc(&Repo::find(std::path::Path::new(cwd))?)?;
        }
        Ok(())
    };
    if let Err(e) = run() {
        if at.is_some() {
            return Err(e);
        }
        if e.downcast_ref::<git::NotARepo>().is_none() {
            log_failure(&e);
        }
    }
    Ok(())
}

/// `kyb-server journal ...`; returns the process exit code.
pub fn cli(args: &[String]) -> Result<i32> {
    let Some((cmd, rest)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(0);
    };
    #[cfg(unix)]
    if cmd == "embed-daemon" {
        daemon::run()?;
        return Ok(0);
    }
    if cmd == "embed-pending" {
        backfill::run()?;
        return Ok(0);
    }
    if cmd == "global-template" {
        let [agent, exe] = rest else { bail!("expected agent and absolute executable path") };
        print!("{}", global::template(agent, exe)?);
        return Ok(0);
    }
    if matches!(cmd.as_str(), "hook" | "global-hook") {
        hook(rest, cmd == "global-hook", std::io::stdin())?;
        if rest.first().is_some_and(|a| a == "cursor") {
            if rest.get(1).is_some_and(|e| e == "beforeSubmitPrompt") {
                println!("{}", serde_json::json!({"continue":true}));
            } else {
                println!("{{}}");
            }
        } else if rest.first().is_some_and(|a| a == "gemini") {
            println!("{{}}");
        } else if rest.first().is_some_and(|a| matches!(a.as_str(), "antigravity" | "agy")) {
            // No input edits, permission decisions, or continuation requests.
            if rest.get(1).is_some_and(|e| e == "Stop") {
                println!("{}", serde_json::json!({"decision":"stop"}));
            } else {
                println!("{{}}");
            }
        }
        return Ok(0);
    }
    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        println!("{USAGE}");
        return Ok(0);
    }
    let cwd = std::env::current_dir()?;
    if cmd == "mcp" {
        return mcp::serve(Repo::find(&cwd).ok()).map(|_| 0);
    }
    if cmd == "wait" {
        return wait::run(cwd, rest);
    }
    let repo = Repo::find(&cwd)?;
    match cmd.as_str() {
        "link" => link::link_commit(&repo).map(drop)?,
        "search" => {
            let mut events = false;
            let mut limit = None;
            let mut words = vec![];
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--events" => events = true,
                    "--limit" => limit = it.next().and_then(|n| n.parse::<usize>().ok()),
                    _ => words.push(a.clone()),
                }
            }
            let q = words.join(" ");
            let emb = vectors::prepare(&q);
            let db = index::open(&repo)?;
            if events {
                let hits = search::search(&db, &q, limit.unwrap_or(10), emb)?;
                let rows: Vec<Value> = hits
                    .iter()
                    .map(|h| {
                        serde_json::json!({"session": h.session, "seq": h.seq, "type": h.kind, "agent": h.agent,
                            "at": commands::when(h.at), "files": index::files_of(&h.files),
                            "snippet": turns::window(&h.text, &turns::terms(&q), 160, Some(h.focus)),
                            "event": &h.commit[..12.min(h.commit.len())]})
                    })
                    .collect();
                print(&Value::from(rows));
            } else {
                // compact, the form the answer budget is measured in
                println!("{}", Value::from(turns::search_turns(&db, &q, limit.unwrap_or(5), emb)?));
            }
        }
        "recent" => {
            let n = rest.first().and_then(|n| n.parse().ok()).unwrap_or(5);
            print(&Value::from(commands::recent(&index::open(&repo)?, n)?));
        }
        "show" => {
            let [all, full] = ["--all", "--full"].map(|flag| rest.iter().any(|a| a == flag));
            let rest: Vec<&String> = rest.iter().filter(|a| *a != "--all" && *a != "--full").collect();
            let session = rest.first().ok_or_else(|| anyhow!("usage: journal show [--all] [--full] SESSION [START [END]]"))?;
            let start = rest.get(1).and_then(|n| n.parse().ok()).unwrap_or(1);
            let seen = if all { None } else { Some(commands::seen(&index::open(&repo)?, session)?) };
            let end = rest.get(2).and_then(|n| n.parse().ok());
            print(&Value::from(commands::show(&repo, session, (start, end), seen.as_ref(), full, &[])));
        }
        "why" => {
            let arg = rest.first().map(String::as_str).unwrap_or("");
            let (path, line) = arg.rsplit_once(':').ok_or_else(|| anyhow!("usage: journal why PATH:LINE"))?;
            let line: u32 = line.parse().map_err(|_| anyhow!("usage: journal why PATH:LINE"))?;
            print(&commands::why(&repo, &commands::repo_path(&repo, path, &cwd), line));
        }
        "digest" => {
            let all = rest.iter().any(|a| a == "--all");
            let session = rest.iter().find(|a| *a != "--all").ok_or_else(|| anyhow!("usage: journal digest [--all] SESSION"))?;
            print(&commands::digest(&index::open(&repo)?, session, all)?);
        }
        "import" => {
            let lines = std::io::stdin()
                .lock()
                .lines()
                .filter(|l| l.as_ref().map_or(true, |l| !l.trim().is_empty()))
                .map(|l| -> Result<Value> { Ok(serde_json::from_str(&l?)?) });
            println!("{} events imported", capture::import_all(&repo, lines)?);
        }
        "rebuild" => println!("{} events indexed", index::rebuild(&repo)?),
        "gc" => print(&maintain::gc(&repo)?),
        "install" => {
            let mut agents = vec![];
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                if a != "--agent" {
                    bail!("unexpected install argument: {a}");
                }
                let agent = it.next().filter(|s| !s.is_empty() && !s.starts_with('-')).ok_or_else(|| anyhow!("--agent needs a name"))?;
                let name = match agent.as_str() {
                    "agy" => "antigravity",
                    "github-copilot" => "copilot",
                    other => other,
                };
                if !agents.iter().any(|a| a == name) {
                    agents.push(name.to_owned());
                }
            }
            if agents.is_empty() {
                agents = install::default_agents();
            }
            let exe = install::stable_exe()?;
            for line in install::install(&repo, &exe, &agents)? {
                println!("{line}");
            }
            // the sessions run here before, so the journal starts with them: a long history
            // takes minutes, so it is read in the background and the install returns now
            println!("{}", history::start(&repo, &exe));
        }
        "history" => println!("{}", history::import_once(&repo)?),
        // from git post-merge: commits a pull brought, tied to the sessions they came from
        "merged" => {
            let orig = repo.git(&["rev-parse", "-q", "--verify", "ORIG_HEAD"]);
            let from = rest.first().cloned().unwrap_or_else(|| orig.trim().to_string());
            let to = rest.get(1).cloned().unwrap_or_else(|| "HEAD".to_string());
            let branch = rest.get(2).cloned().unwrap_or_else(|| repo.head().1);
            // the hook runs this in the background: a failure goes to the log with the range to rerun
            let lines = merge::map_merged(&repo, &from, &to, &branch).map_err(|e| {
                let e = e.context(format!("journal merged {from} {to} {}", redact::ident(&branch)));
                log_failure(&e);
                e
            })?;
            lines.iter().for_each(|line| println!("{line}"));
        }
        // from git post-checkout: a new worktree gets the agent hooks the project was installed with
        "checkout" => {
            let exe = install::stable_exe()?;
            for line in install::worktree(&repo, &exe)? {
                println!("{line}");
            }
        }
        // started by `checkout`: Codex's trust and Claude Code's search tools for this checkout
        "clients" => {
            for line in install::clients_here(&repo, &install::stable_exe()?)? {
                println!("{line}");
            }
        }
        other => {
            eprintln!("unknown journal command {other}\n{USAGE}");
            return Ok(2);
        }
    }
    Ok(0)
}
