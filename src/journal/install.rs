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
//!   Qwen Code in `.qwen/settings.json`, Antigravity in `.agents/hooks.json`, Pi in
//!   `.pi/extensions/kyb-journal.ts`, Muse Code in `.muse/hooks.json` and OpenCode in
//!   `.opencode/plugin/kyb-journal.ts`, Cursor in `.cursor/hooks.json` and GitHub Copilot
//!   in `.github/hooks/kyb-journal.json` (project-local, kept out of git through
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

use super::{agent_hooks, git::Repo};
use anyhow::{bail, ensure, Result};
use std::path::{Path, PathBuf};

const MARK: &str = "# kyb-journal hook";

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

const SIGNED: &str = "# kyb-journal sha256 ";

/// A hook body with a last line that fingerprints it, so a later install can tell the hook
/// as written from one someone added lines to.
fn signed(body: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(body.as_bytes());
    format!("{body}{SIGNED}{}\n", h.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Our hook with lines changed since it was written (a project check added to pre-push): a
/// reinstall must not drop them. A hook from before fingerprints is taken as written.
fn customized(p: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(p) else { return false };
    if !text.contains(MARK) {
        return false;
    }
    let Some(at) = text.rfind(SIGNED) else { return false };
    signed(&text[..at]) != text
}

fn write_hook(dir: &Path, name: &str, body: &str) -> Result<String> {
    std::fs::create_dir_all(dir)?;
    let p = dir.join(name);
    if customized(&p) {
        bail!(
            "{} has lines added to the journal hook; move them to a hook of the project's own or remove the file, then install again",
            p.display()
        );
    }
    let body = signed(body);
    let same = std::fs::read_to_string(&p).ok().as_deref() == Some(body.as_str());
    if !same {
        std::fs::write(&p, &body)?;
    }
    // the mode too: git ignores a hook that is not executable, and pre-push is the guard
    super::git::set_mode(&p, 0o755)?;
    Ok(format!("{} {}", if same { "up to date" } else { "installed" }, p.display()))
}

pub fn default_agents() -> Vec<String> {
    agent_hooks::defaults()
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

/// This program, to be run again in the background. A test binary would take the arguments for
/// names of tests and run every test of the journal, each of which starts the next ones: with a
/// model at hand a whole test run filled the memory of its host.
pub(super) fn own_exe() -> Result<PathBuf> {
    ensure!(!cfg!(test), "a test binary cannot stand in for the program");
    Ok(std::env::current_exe()?)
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
    let agents: Vec<String> = list.split_whitespace().map(String::from).collect();
    for agent in &agents {
        match agent_hooks::install(repo, exe, agent) {
            Ok(note) => done.push(note),
            Err(e) => done.push(format!("skipped {agent}: {e}")),
        }
    }
    // Codex and Claude Code can take seconds to answer, or hang: git waits for this hook, so
    // they are set up in the background
    if agents.iter().any(|a| a == "codex" || a == "claude") {
        done.push(match super::history::background(repo, exe, "clients") {
            Ok(log) => format!("codex/claude setup for this checkout runs in the background (result in {})", log.display()),
            Err(e) => format!("codex/claude setup not started ({e:#}); run `kyb journal clients` here"),
        });
    }
    Ok(done)
}

/// `journal clients`: what `clients` sets up, for the agents the project was installed with.
pub fn clients_here(repo: &Repo, exe: &str) -> Result<Vec<String>> {
    let Ok(list) = std::fs::read_to_string(agents_file(repo)?) else { return Ok(vec![]) };
    let agents: Vec<String> = list.split_whitespace().map(String::from).collect();
    Ok(clients(repo, exe, &agents))
}

/// What a client keeps outside the project's files, for this checkout: Codex's trust in the
/// project and our hooks, and the journal's search tools in Claude Code. Neither stops the
/// install; a failure says what to do by hand.
fn clients(repo: &Repo, exe: &str, agents: &[String]) -> Vec<String> {
    let mut done = vec![];
    if agents.iter().any(|a| a == "codex") {
        done.push(match super::codex_trust::trust(&repo.top, exe) {
            Ok(note) => note,
            Err(e) => format!(
                "codex: could not approve the journal hooks ({e:#}); start codex here, trust the project and answer \
                 'Trust all and continue' when it asks to review hooks: until then codex records nothing"
            ),
        });
    }
    if agents.iter().any(|a| a == "claude") {
        let bin = std::env::var("KYB_CLAUDE_BIN").unwrap_or_else(|_| "claude".into());
        done.push(claude_mcp(&bin, &repo.top, exe));
    }
    // these two decide in their own first interactive session here; until then, and in a
    // headless run (-p) before it, they load no project hooks and record nothing
    if agents.iter().any(|a| a == "qwen") {
        done.push("qwen: start qwen here once and choose 'Approve these hooks'; until then qwen records nothing".into());
    }
    if agents.iter().any(|a| a == "pi") {
        done.push("pi: start pi here once and trust the project when it asks; until then pi records nothing".into());
    }
    done
}

/// Register the journal's search tools in Claude Code for this checkout, with `bin` as `claude`.
pub(super) fn claude_mcp(bin: &str, top: &Path, exe: &str) -> String {
    let claude = |args: &[&str]| {
        let mut cmd = std::process::Command::new(bin);
        cmd.args(args).current_dir(top);
        bounded(cmd, std::time::Duration::from_secs(30))
    };
    let add = ["mcp", "add", "--scope", "local", "kyb-journal", "--", exe, "journal", "mcp"];
    let added = claude(&add);
    // registered before: kept when it runs this binary, otherwise registered again for it (an
    // install from another place would leave the search tools on a binary that may be gone)
    let exists = added.as_ref().is_ok_and(|o| String::from_utf8_lossy(&o.stderr).contains("already exists"));
    // the command it runs now, when `claude mcp get` says so
    let current = || {
        let shown = claude(&["mcp", "get", "kyb-journal"]).ok().filter(|o| o.status.success())?;
        String::from_utf8_lossy(&shown.stdout)
            .lines()
            .find_map(|l| l.trim().strip_prefix("Command:").map(|c| c.trim().to_string()))
            .filter(|c| !c.is_empty())
    };
    let again = || {
        let _ = claude(&["mcp", "remove", "--scope", "local", "kyb-journal"]);
        claude(&add)
    };
    let registered = if exists { Some(current()) } else { None };
    match (registered, added) {
        (Some(Some(c)), _) if c == exe => "claude: MCP kyb-journal already registered".into(),
        // a registration whose command is not known is left as it is
        (Some(None), _) => "claude: MCP kyb-journal already registered (check its command: claude mcp get kyb-journal)".into(),
        (Some(Some(_)), _) if again().is_ok_and(|o| o.status.success()) => {
            "claude: MCP kyb-journal registered again, for this binary".into()
        }
        (None, Ok(o)) if o.status.success() => "claude: journal search tools registered (MCP kyb-journal)".into(),
        _ => format!("claude: register the search tools by hand: claude mcp add --scope local kyb-journal -- {} journal mcp", quote(exe)),
    }
}

/// A client command's output, or an error when it has not finished within `limit` (then it is
/// killed: a client that hangs must not hold the install).
pub(super) fn bounded(mut cmd: std::process::Command, limit: std::time::Duration) -> Result<std::process::Output> {
    use std::process::Stdio;
    // a group of its own: on a timeout everything it started goes too, and with it the pipes
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // read as it comes: a full pipe would stop the client before it exits
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = vec![];
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            let _ = tx.send(buf);
        });
        rx
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as _));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as _));
    let until = std::time::Instant::now() + limit;
    let pid = child.id();
    // past the limit: the whole group goes (what the client started may hold the pipes open
    // after the client itself is gone)
    let stop = |child: &mut std::process::Child| -> anyhow::Error {
        // SAFETY: killpg only sends a signal; the group is the child's own (process_group(0)
        // above), so its id is the child's pid and nothing outside it is signalled
        #[cfg(unix)]
        let group = unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) } == 0;
        #[cfg(not(unix))]
        let group = false;
        let _ = child.kill();
        let _ = child.wait();
        let left = if group { "" } else { "; what it started may still run" };
        anyhow::anyhow!("no answer in {}s{left}", limit.as_secs())
    };
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if std::time::Instant::now() >= until {
            return Err(stop(&mut child));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let mut read = |rx: std::sync::mpsc::Receiver<Vec<u8>>| {
        rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())).map_err(|_| stop(&mut child))
    };
    let stdout = read(out)?;
    let stderr = read(err)?;
    Ok(std::process::Output { status, stdout, stderr })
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
    for name in ["pre-push", "post-commit", "post-checkout", "post-merge", "post-rewrite"] {
        let p = hooks.join(name);
        if customized(&p) {
            bail!(
                "{} has lines added to the journal hook; move them to a hook of the project's own or remove the file, then install again",
                p.display()
            );
        }
    }
    // and when an agent's file cannot take the hooks, so no agent is half set up
    for agent in agents {
        agent_hooks::check(repo, agent, exe)?;
    }
    let mut done = vec![];
    // rebase and amend carry the links over to the rewritten commits (a squash merge cannot)
    if !repo.git(&["config", "--get-all", "notes.rewriteRef"]).lines().any(|l| l.trim() == super::git::NOTES_REF) {
        repo.git_checked(&["config", "--add", "notes.rewriteRef", super::git::NOTES_REF])?;
        done.push(format!("notes.rewriteRef {} (links follow rebase and amend)", super::git::NOTES_REF));
    }
    done.push(write_hook(&hooks, "pre-push", PRE_PUSH)?);
    let post =
        format!("#!/bin/sh\n{MARK}: link the commit to the session that made it\n{} journal link >/dev/null 2>&1 || true\n", quote(exe));
    done.push(write_hook(&hooks, "post-commit", &post)?);
    for agent in agents {
        done.push(agent_hooks::install(repo, exe, agent)?);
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
        // only a new worktree (no previous HEAD: all zeros): an ordinary checkout never puts
        // back an agent hook someone removed to stop capture
        let body = format!(
            "#!/bin/sh\n{MARK}: agent hooks for a new worktree\ncase \"$1\" in *[!0]*) exit 0 ;; esac\n{} journal checkout >/dev/null 2>&1 || true\n",
            quote(exe)
        );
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
    done.extend(clients(repo, exe, agents));
    done.push(format!("search tools for other agents (MCP over stdio): {} journal mcp", quote(exe)));
    Ok(done)
}
