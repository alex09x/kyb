/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Install into one project only:
//! - agent hooks: Claude Code in `.claude/settings.local.json`, Codex in `.codex/hooks.json`,
//!   Qwen Code in `.qwen/settings.json` (merged, never replaced; kept out of git through
//!   `.git/info/exclude`; a file git already tracks is left alone and that agent skipped);
//! - git hooks post-commit (link the commit), pre-push (refuse journal refs) and
//!   post-checkout (a new worktree gets the same agent hooks; git hooks, the journal and its
//!   index are already shared by every worktree through the common git directory) and
//!   post-merge and post-rewrite (commits a pull or `pull --rebase` brought in, squashed or
//!   rebased on the server, are tied to
//!   the sessions that made their sources, so the merged work becomes visible here).
//!
//! An existing git hook is never overwritten: install is refused with a message instead, and
//! the push guard goes in before any capture is enabled.

use super::git::Repo;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const MARK: &str = "# kyb-journal hook";
const EVENTS: &[&str] = &["UserPromptSubmit", "PostToolUse", "Stop"];

const PRE_PUSH: &str = r#"#!/bin/sh
# kyb-journal hook: refuse to push the local session journal or its notes, by name and by content
# (journal events and notes commits are all authored by kyb-journal@localhost)
while read -r local_ref local_sha remote_ref remote_sha; do
  case "$local_ref $remote_ref" in
    *refs/kyb/*|*refs/notes/kyb*)
      echo "kyb-journal: refusing to push $local_ref -> $remote_ref (the session journal stays local)" >&2
      exit 1 ;;
  esac
  case "$local_sha" in *[!0]*) ;; *) continue ;; esac
  # only history this remote already has is skipped (another remote's refs prove nothing);
  # pushing to a bare URL scans the whole history. A failed scan refuses the push.
  found="$(git rev-list -n1 --author='<kyb-journal@localhost>' "$local_sha" --not --remotes="$1" 2>/dev/null)" || {
    echo "kyb-journal: could not check $local_ref for session journal commits; refusing the push" >&2
    exit 1
  }
  if [ -n "$found" ]; then
    echo "kyb-journal: refusing to push $local_ref -> $remote_ref: it carries session journal commits" >&2
    exit 1
  fi
done
exit 0
"#;

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn hooks_dir(repo: &Repo) -> Result<PathBuf> {
    if !repo.git(&["config", "--get", "core.hooksPath"]).trim().is_empty() {
        bail!("core.hooksPath is set (a hook manager such as Husky); install the journal hooks there by hand");
    }
    let p = PathBuf::from(repo.git(&["rev-parse", "--git-path", "hooks"]).trim());
    Ok(if p.is_absolute() { p } else { repo.top.join(p) })
}

fn ours(p: &Path) -> bool {
    std::fs::read_to_string(p).map(|t| t.contains(MARK)).unwrap_or(false)
}

fn write_hook(dir: &Path, name: &str, body: &str) -> Result<String> {
    std::fs::create_dir_all(dir)?;
    let p = dir.join(name);
    std::fs::write(&p, body)?;
    super::git::set_mode(&p, 0o755)?;
    Ok(format!("installed {}", p.display()))
}

/// The agents whose home configuration exists on this machine.
pub fn default_agents() -> Vec<String> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    [("claude", ".claude"), ("codex", ".codex"), ("qwen", ".qwen")]
        .iter()
        .filter(|(_, d)| home.join(d).is_dir())
        .map(|(a, _)| a.to_string())
        .collect()
}

fn agent_file(agent: &str) -> Option<&'static str> {
    match agent {
        "claude" => Some(".claude/settings.local.json"),
        "codex" => Some(".codex/hooks.json"),
        "qwen" => Some(".qwen/settings.json"),
        _ => None,
    }
}

/// Merge the three journal hooks into one agent's project file (Claude's hook format, which
/// Codex and Qwen Code share).
fn agent_hooks(repo: &Repo, exe: &str, agent: &str) -> Result<String> {
    let Some(rel) = agent_file(agent) else { bail!("unknown agent {agent} (claude, codex, qwen)") };
    if repo.git(&["ls-files", "--", rel]).trim() == rel {
        return Ok(format!("skipped {agent}: {rel} is tracked by git and the journal's local hooks would be committed with it"));
    }
    let mut notes = vec![];
    // check-ignore prints the path when it is ignored, nothing when it is not
    if repo.git(&["check-ignore", "--", rel]).trim().is_empty() && !excluded(repo, rel) {
        let exclude = repo.common.join("info").join("exclude");
        std::fs::create_dir_all(exclude.parent().expect("info dir"))?;
        let mut text = std::fs::read_to_string(&exclude).unwrap_or_default();
        text.push_str(&format!("\n# kyb-journal: local {agent} hooks for this checkout\n/{rel}\n"));
        std::fs::write(&exclude, text)?;
        notes.push(format!("added /{rel} to {}", exclude.display()));
    }
    let path = repo.top.join(rel);
    std::fs::create_dir_all(path.parent().expect("agent dir"))?;
    let mut cfg: Value = match std::fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| anyhow::anyhow!("{rel} is not valid JSON: {e}"))?,
        Err(_) => json!({}),
    };
    if !cfg.is_object() {
        bail!("{rel} is not a JSON object");
    }
    let before = cfg.clone();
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
    if cfg != before {
        // untouched when the hooks are already there: post-checkout calls this on every checkout
        std::fs::write(&path, serde_json::to_string_pretty(&cfg)? + "\n")?;
    }
    notes.push(format!("{agent} hooks in {}", path.display()));
    Ok(notes.join("\n"))
}

/// The executable to name in hooks: the `kyb-server` on PATH when it is this same file. A
/// Homebrew link there survives upgrades; the versioned Cellar path behind it does not.
pub fn stable_exe() -> Result<String> {
    let me = std::env::current_exe()?;
    let real = me.canonicalize().unwrap_or_else(|_| me.clone());
    // only absolute PATH entries: git runs hooks from each worktree's root
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).filter(|d| d.is_absolute()) {
        let candidate = dir.join("kyb-server");
        if candidate.canonicalize().ok().as_ref() == Some(&real) {
            return Ok(candidate.to_string_lossy().to_string());
        }
    }
    Ok(me.to_string_lossy().to_string())
}

fn agents_file(repo: &Repo) -> Result<PathBuf> {
    Ok(repo.kyb_dir()?.join("agents"))
}

/// From git post-checkout, which git runs in every new worktree (`git worktree add`): give
/// this checkout the agent hooks the project was installed with. Git hooks and the journal
/// are shared by all worktrees; agent hook files belong to each checkout.
pub fn worktree(repo: &Repo, exe: &str) -> Result<Vec<String>> {
    let Ok(list) = std::fs::read_to_string(agents_file(repo)?) else { return Ok(vec![]) };
    let mut done = vec![];
    for agent in list.split_whitespace() {
        if check_agent(repo, agent).is_ok() {
            done.push(agent_hooks(repo, exe, agent)?);
        }
    }
    Ok(done)
}

/// An agent install would succeed: a known agent, and its file absent or a JSON object.
fn check_agent(repo: &Repo, agent: &str) -> Result<()> {
    let Some(rel) = agent_file(agent) else { bail!("unknown agent {agent} (claude, codex, qwen)") };
    if let Ok(t) = std::fs::read_to_string(repo.top.join(rel)) {
        let v: Value = serde_json::from_str(&t).map_err(|e| anyhow::anyhow!("{rel} is not valid JSON: {e}"))?;
        if !v.is_object() {
            bail!("{rel} is not a JSON object");
        }
    }
    Ok(())
}

fn excluded(repo: &Repo, rel: &str) -> bool {
    std::fs::read_to_string(repo.common.join("info").join("exclude"))
        .map(|t| t.lines().any(|l| l.trim() == format!("/{rel}")))
        .unwrap_or(false)
}

pub fn install(repo: &Repo, exe: &str, agents: &[String]) -> Result<Vec<String>> {
    // refuse before writing anything when either git hook belongs to the project
    let hooks = hooks_dir(repo)?;
    for name in ["pre-push", "post-commit"] {
        let p = hooks.join(name);
        if p.exists() && !ours(&p) {
            bail!("{} is the project's own hook; journal capture is not enabled", p.display());
        }
    }
    // and when an agent's file cannot take the hooks, so no agent is half set up
    for agent in agents {
        check_agent(repo, agent)?;
    }
    let mut done = vec![write_hook(&hooks, "pre-push", PRE_PUSH)?];
    let post =
        format!("#!/bin/sh\n{MARK}: link the commit to the session that made it\n{} journal link >/dev/null 2>&1 || true\n", quote(exe));
    done.push(write_hook(&hooks, "post-commit", &post)?);
    // rebase and amend carry the links over to the rewritten commits (a squash merge cannot)
    if !repo.git(&["config", "--get-all", "notes.rewriteRef"]).lines().any(|l| l.trim() == super::git::NOTES_REF) {
        repo.git(&["config", "--add", "notes.rewriteRef", super::git::NOTES_REF]);
        done.push(format!("notes.rewriteRef {} (links follow rebase and amend)", super::git::NOTES_REF));
    }
    for agent in agents {
        done.push(agent_hooks(repo, exe, agent)?);
    }
    // new worktrees get the same agent hooks from post-checkout; a project's own
    // post-checkout is left alone, and then `install` is run in each new worktree by hand
    let mut known: Vec<String> =
        std::fs::read_to_string(agents_file(repo)?).unwrap_or_default().split_whitespace().map(String::from).collect();
    known.extend(agents.iter().cloned());
    known.sort();
    known.dedup();
    std::fs::write(agents_file(repo)?, known.join("\n") + "\n")?;
    let checkout = hooks.join("post-checkout");
    if checkout.exists() && !ours(&checkout) {
        done.push(format!("{} is the project's own hook: run install in each new worktree", checkout.display()));
    } else {
        let body = format!("#!/bin/sh\n{MARK}: agent hooks for a new worktree\n{} journal checkout >/dev/null 2>&1 || true\n", quote(exe));
        done.push(write_hook(&hooks, "post-checkout", &body)?);
    }
    // a pull brings what the server merged; tying it to its sessions may ask `gh`, so it runs
    // in the background and the pull never waits for it
    // (post-merge after a merging or fast-forward pull, `pull --rebase` with nothing to replay
    // included, where the range starts at HEAD before the update, HEAD@{1}: ORIG_HEAD is not
    // moved by a fast-forward; post-rewrite after a `pull --rebase` that replayed local
    // commits, from ORIG_HEAD, set by rebase. A local rebase only rewrites linked commits,
    // whose notes git carries over, and costs nothing.)
    // without a reflog HEAD@{1} is missing and ORIG_HEAD stands in
    let tie = |guard: &str, start: &str| {
        format!(
            "#!/bin/sh\n{MARK}: tie commits a pull brought to their sessions\n{guard}\
             from=\"$(git rev-parse -q --verify '{start}' || git rev-parse -q --verify ORIG_HEAD)\"\n\
             to=\"$(git rev-parse HEAD)\"\nbranch=\"$(git symbolic-ref -q --short HEAD)\"\n\
             [ -n \"$from\" ] && ( {} journal merged \"$from\" \"$to\" \"$branch\" >/dev/null 2>&1 & )\nexit 0\n",
            quote(exe)
        )
    };
    // (`merge --squash` runs post-merge with 1 and moves nothing: skipped. An amend copies the
    // commit's note after post-commit ran, so post-rewrite links again: the copied note gets
    // its commit event, and the amended commit is seen where it lands)
    let rewrite =
        format!("[ \"$1\" = amend ] && {{ {} journal link >/dev/null 2>&1; exit 0; }}\n[ \"$1\" = rebase ] || exit 0\n", quote(exe));
    for (name, guard, start) in [("post-merge", "[ \"$1\" = 1 ] && exit 0\n", "HEAD@{1}"), ("post-rewrite", rewrite.as_str(), "ORIG_HEAD")]
    {
        let path = hooks.join(name);
        if path.exists() && !ours(&path) {
            done.push(format!(
                "{} is the project's own hook: run `{} journal merged ORIG_HEAD HEAD` after a pull",
                path.display(),
                quote(exe)
            ));
        } else {
            done.push(write_hook(&hooks, name, &tie(guard, start))?);
        }
    }
    done.push(format!(
        "search tools for the agents (MCP over stdio): {} journal mcp - e.g. `claude mcp add --scope local kyb-journal -- {} journal mcp`",
        quote(exe),
        quote(exe)
    ));
    Ok(done)
}
