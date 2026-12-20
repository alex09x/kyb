/*
 * KYB (Know Your Business) — import of agent sessions made before the journal was installed
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Sessions agents ran in this checkout before the journal was installed, read back from the
//! agents' own transcripts: Claude Code's `~/.claude/projects/<path>/*.jsonl` and Codex's
//! `~/.codex/sessions/**/rollout-*.jsonl`. Each becomes the hook payloads it would have sent
//! and goes through the same capture (redaction, files, event types) at its own time. A
//! session the journal holds already is left alone, so the import can run again. Then the
//! commits made since the oldest imported session are linked, oldest first.

use super::capture::{self, Past};
use super::git::{Repo, NOTES_REF};
use super::{index, link, redact};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

type Events = Vec<Past>;

/// One transcript: agent, session, the commit it started at when known, and its events.
struct Session {
    agent: &'static str,
    id: String,
    head: Option<String>,
    events: Events,
}

/// Run `journal history` in the background, its output in `.git/kyb/history.log`.
pub fn start(repo: &Repo, exe: &str) -> String {
    match background(repo, exe, "history") {
        Ok(log) => format!(
            "history: importing the sessions agents ran here before, in the background (result in {}); \
             `kyb journal recent` lists them as they arrive",
            log.display()
        ),
        Err(e) => format!("history: not started ({e:#}); run `kyb journal history` to import earlier sessions"),
    }
}

/// `exe journal <command>` started in the checkout, detached, its output appended to
/// `.git/kyb/<command>.log` (a run still going keeps its own lines).
pub(super) fn background(repo: &Repo, exe: &str, command: &str) -> Result<PathBuf> {
    let log = repo.kyb_dir()?.join(format!("{command}.log"));
    let out = std::fs::OpenOptions::new().create(true).append(true).open(&log)?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["journal", command]).current_dir(&repo.top).stdin(std::process::Stdio::null()).stdout(out.try_clone()?).stderr(out);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn()?;
    // reaped by a thread of its own when this process lives long enough; otherwise init does
    std::thread::spawn(move || child.wait());
    Ok(log)
}

/// `import`, one run at a time per repository: a second one finds the first still running.
pub fn import_once(repo: &Repo) -> Result<String> {
    let lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(repo.kyb_dir()?.join("history.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok("history: an import is running already".into()),
        Err(std::fs::TryLockError::Error(e)) => return Err(anyhow::Error::new(e).context("history.lock")),
    }
    import(repo)
}

/// From the transcripts under the user's home.
pub fn import(repo: &Repo) -> Result<String> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    // where each agent keeps its files, moved as agent detection finds them moved
    let dir = |var: &str, default: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map_or_else(|| home.join(default), PathBuf::from);
    import_from(repo, &dir("CLAUDE_CONFIG_DIR", ".claude").join("projects"), &dir("CODEX_HOME", ".codex").join("sessions"))
}

pub(super) fn import_from(repo: &Repo, claude: &Path, codex: &Path) -> Result<String> {
    let tops = tops(repo);
    let mut sessions: Vec<Session> = vec![];
    for dir in claude_dirs(claude, &tops) {
        sessions.extend(jsonl(&dir, false).iter().filter_map(|f| claude_session(f, &tops)));
    }
    sessions.extend(jsonl(codex, true).iter().filter_map(|f| codex_session(f, &tops)));
    let db = index::connect(repo)?;
    index::catch_up(repo, &db)?;
    let (mut n, mut events, mut oldest) = (0, 0, i64::MAX);
    // when and on which branch the work was done, imported now or before (a run cut short
    // links on the next): a commit is tried only on the branches with work in the window
    // before it. Work whose branch the transcript does not say links nothing.
    let mut work: Vec<(i64, String)> = vec![];
    for s in &mut sessions {
        work.extend(s.events.iter().filter(|e| e.1 == "PostToolUse").filter_map(|e| Some((e.0, e.3.clone()?))));
        oldest = oldest.min(s.events.first().map_or(i64::MAX, |e| e.0));
        // what the journal holds of it already (its hooks, an earlier import) stays as it is
        let known = repo.events(&Repo::ref_for(&redact::ident(&s.id)));
        s.events = fresh(std::mem::take(&mut s.events), known.into_iter().map(|(_, ev)| ev).collect(), s.agent == "claude");
        let Some(first) = s.events.first() else { continue };
        let at = first.0;
        let head = s.head.clone().filter(|h| !repo.git(&["rev-parse", "-q", "--verify", &format!("{h}^{{commit}}")]).trim().is_empty());
        let since = |r: &str| repo.git(&["rev-list", "-1", &format!("--before={at}"), r]).trim().to_string();
        let head = head.unwrap_or_else(|| first.3.as_deref().map(since).filter(|h| !h.is_empty()).unwrap_or_else(|| since("HEAD")));
        events += capture::replay(repo, s.agent, &head, &s.events)?;
        n += 1;
    }
    let mut linked = 0;
    // newest first: a commit goes to the branch worked on last before it (a merge lands where
    // the session that made it was working, not on a branch that only holds it by now)
    work.sort_by_key(|w| std::cmp::Reverse(w.0));
    if !work.is_empty() {
        index::catch_up(repo, &db)?;
        // commits linked already, read once: `git notes list` prints "<note> <commit>"
        let noted: HashSet<String> = repo
            .git(&["notes", "--ref", NOTES_REF, "list"])
            .lines()
            .filter_map(|l| l.split_whitespace().nth(1))
            .map(String::from)
            .collect();
        // every local branch: work on a branch not checked out has its commits there
        let since = format!("--since={}", oldest - link::LINK_WINDOW_S);
        let log = repo.git(&["log", "--reverse", "--format=%H %ct", &since, "--branches", "HEAD"]);
        // a commit is tried on a branch only when that branch holds it. A branch deleted since
        // (merged and gone) cannot be checked: its work is tried only on a commit made off every
        // live branch's own line, as a merged branch's commits are
        let mut holds: HashMap<String, Option<HashSet<String>>> = HashMap::new();
        let lines: HashSet<String> =
            repo.git(&["rev-list", "--first-parent", &since, "--branches", "HEAD"]).lines().map(String::from).collect();
        for (sha, at) in log.lines().filter_map(|l| l.split_once(' ')) {
            let at: i64 = at.trim().parse().unwrap_or(0);
            let mut tried: BTreeSet<&str> = BTreeSet::new();
            for (_, branch) in work.iter().filter(|(t, _)| *t <= at && *t >= at - link::LINK_WINDOW_S) {
                if !tried.insert(branch.as_str()) {
                    continue;
                }
                let held = holds.entry(branch.clone()).or_insert_with(|| {
                    let r = format!("refs/heads/{branch}");
                    let exists = !repo.git(&["rev-parse", "-q", "--verify", &r]).trim().is_empty();
                    exists.then(|| repo.git(&["rev-list", &since, &r]).lines().map(String::from).collect())
                });
                if held.as_ref().map_or(lines.contains(sha), |h| !h.contains(sha)) {
                    continue;
                }
                // a commit noted already goes through once more: a run cut short between its
                // note and its commit events finishes them there, on the branch the note names
                let was_noted = noted.contains(sha);
                // (a merge note's spans name the branches its sources were made on, not where it
                // landed: that one stays the transcript's)
                let note = if was_noted { repo.read_note(sha) } else { String::new() };
                let on = if was_noted && !link::is_merge_note(&note) {
                    let named = link::note_entries(&note).into_iter().flat_map(|(_, s)| s).find_map(|s| s.branch);
                    named.unwrap_or_else(|| redact::ident(branch))
                } else {
                    redact::ident(branch)
                };
                if link::link_at(repo, &db, sha, &on, at)?.is_some() && !was_noted {
                    linked += 1;
                }
                if was_noted || !repo.read_note(sha).is_empty() {
                    break;
                }
            }
        }
    }
    if !sessions.is_empty() {
        // a bulk write leaves the vectors to this pass, or the imported work is found by words
        // only; a rerun finishes what a run cut short left without them
        super::backfill::import(&db);
    }
    Ok(format!("history: {n} earlier session(s) imported ({events} events), {linked} commit(s) linked to them"))
}

/// The transcript events the journal does not hold yet. A journal event with the id of a
/// transcript tool call stands for that call; any other stands for one transcript event of its
/// kind, without an id the journal holds, within two seconds (a hook runs a moment after the
/// transcript line is written), matched in time order: the earliest one still free. With
/// `same_ids` (the agent's hook and transcript name a call alike: Claude Code; Codex's rollout
/// numbers its items its own way) two calls of different ids are never the same.
pub(super) fn fresh(events: Events, known: Vec<Value>, same_ids: bool) -> Events {
    let id = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
    let ids: HashSet<String> = events.iter().filter_map(|e| id(&e.2["tool_use_id"])).collect();
    let mut held: HashSet<String> = HashSet::new();
    let mut free: Vec<(i64, String, Option<String>)> = vec![];
    for ev in &known {
        let call = id(&ev["data"]["tool_use_id"]);
        match call.clone().filter(|i| ids.contains(i)) {
            Some(i) => _ = held.insert(i),
            None => free.push((ev["at"].as_i64().unwrap_or(0), ev["type"].as_str().unwrap_or("").to_string(), call)),
        }
    }
    free.sort_by_key(|f| f.0);
    let kind = |hook: &str| match hook {
        "UserPromptSubmit" => "prompt",
        "Stop" => "reply",
        _ => "tool",
    };
    let same = |k: &str, t: &str| k == t || (k == "tool" && t == "edit");
    let mut out = vec![];
    for e in events {
        if id(&e.2["tool_use_id"]).is_some_and(|i| held.contains(&i)) {
            continue;
        }
        let mine = id(&e.2["tool_use_id"]);
        let other = |c: &Option<String>| same_ids && mine.is_some() && c.is_some() && *c != mine;
        match free.iter().position(|(at, t, c)| (at - e.0).abs() <= 2 && same(kind(e.1), t) && !other(c)) {
            Some(i) => _ = free.remove(i),
            None => out.push(e),
        }
    }
    out
}

/// The checkout's path as given and as resolved: agents record either (`/tmp` and `/private/tmp`).
fn tops(repo: &Repo) -> Vec<String> {
    let mut t = vec![repo.top.to_string_lossy().to_string()];
    if let Ok(c) = repo.top.canonicalize() {
        t.push(c.to_string_lossy().to_string());
    }
    t.dedup();
    t
}

fn inside(cwd: &str, tops: &[String]) -> bool {
    let cwd = cwd.strip_prefix("file://").unwrap_or(cwd);
    tops.iter().any(|t| cwd == t || cwd.starts_with(&format!("{t}/")))
}

/// Claude Code's folders for the checkout and its subdirectories: a project folder is its path
/// with every other character a dash. A sibling with a longer name matches too; its lines are
/// left out by their cwd.
fn claude_dirs(claude: &Path, tops: &[String]) -> Vec<PathBuf> {
    let names: Vec<String> = tops.iter().map(|t| dir_name(t)).collect();
    let Ok(entries) = std::fs::read_dir(claude) else { return vec![] };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            names.iter().any(|m| n == *m || n.starts_with(&format!("{m}-")))
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn dir_name(top: &str) -> String {
    top.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

fn jsonl(dir: &Path, deep: bool) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() && deep {
            out.extend(jsonl(&p, true));
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn secs(v: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|t| t.timestamp())
}

fn texts(parts: &Value, kind: &str) -> String {
    let all = parts.as_array().into_iter().flatten().filter(|p| p["type"] == kind).filter_map(|p| p["text"].as_str());
    all.collect::<Vec<_>>().join("\n")
}

/// One Claude Code transcript: prompts, tool calls with their results, and each turn's reply.
fn claude_session(path: &Path, tops: &[String]) -> Option<Session> {
    let text = std::fs::read_to_string(path).ok()?;
    let (mut session, mut cwd, mut away) = (String::new(), String::new(), false);
    let mut branch: Option<String> = None;
    let mut out: Events = vec![];
    let mut calls: HashMap<String, (String, Value)> = HashMap::new();
    let mut reply: Vec<String> = vec![];
    let (mut last_at, mut last_branch) = (0, None);
    let base = |s: &str, c: &str| json!({"session_id": s, "cwd": c});
    for line in text.lines() {
        let Ok(d) = serde_json::from_str::<Value>(line) else { continue };
        if d["isSidechain"] == true || d["isMeta"] == true || d["isCompactSummary"] == true {
            continue;
        }
        let Some(at) = secs(&d["timestamp"]) else { continue };
        // a line without a cwd is where the last one with a cwd was: outside, it is skipped too
        if let Some(c) = d["cwd"].as_str() {
            away = !inside(c, tops);
            if !away {
                cwd = c.to_string();
            }
        }
        if away || cwd.is_empty() {
            continue;
        }
        if let Some(s) = d["sessionId"].as_str() {
            session = s.to_string();
        }
        if let Some(b) = d["gitBranch"].as_str() {
            // "HEAD" is how Claude Code names a detached HEAD; the journal stores it as ""
            branch = Some(if b == "HEAD" { String::new() } else { b.to_string() });
        }
        let m = &d["message"];
        match d["type"].as_str() {
            Some("assistant") => {
                for b in m["content"].as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => reply.extend(b["text"].as_str().map(String::from)),
                        Some("tool_use") => {
                            let id = b["id"].as_str().unwrap_or_default().to_string();
                            calls.insert(id, (b["name"].as_str().unwrap_or_default().to_string(), b["input"].clone()));
                        }
                        _ => {}
                    }
                }
            }
            Some("user") => {
                let prompt = match &m["content"] {
                    Value::String(s) => s.clone(),
                    parts => texts(parts, "text"),
                };
                for b in m["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
                    let Some((name, input)) = b["tool_use_id"].as_str().and_then(|id| calls.remove(id)) else { continue };
                    let response = if d["toolUseResult"].is_null() { b["content"].clone() } else { d["toolUseResult"].clone() };
                    let mut p = base(&session, &cwd);
                    for (k, v) in [
                        ("tool_name", json!(name)),
                        ("tool_input", input),
                        ("tool_response", response),
                        ("tool_use_id", b["tool_use_id"].clone()),
                    ] {
                        p[k] = v;
                    }
                    p["is_error"] = json!(b["is_error"] == true);
                    out.push((at, "PostToolUse", p, branch.clone()));
                }
                if !prompt.trim().is_empty() && !prompt.starts_with("<local-command") && !prompt.starts_with("<command-") {
                    flush_reply(&mut out, &mut reply, &session, &cwd, (last_at, &last_branch));
                    let mut p = base(&session, &cwd);
                    p["prompt"] = json!(prompt);
                    out.push((at, "UserPromptSubmit", p, branch.clone()));
                }
            }
            _ => continue,
        }
        last_at = at;
        last_branch = branch.clone();
    }
    flush_reply(&mut out, &mut reply, &session, &cwd, (last_at, &last_branch));
    (!session.is_empty()).then_some(Session { agent: "claude", id: session, head: None, events: out })
}

fn flush_reply(out: &mut Events, reply: &mut Vec<String>, session: &str, cwd: &str, (at, branch): (i64, &Option<String>)) {
    let text: Vec<String> = reply.drain(..).filter(|t| !t.trim().is_empty()).collect();
    if !text.is_empty() {
        let p = json!({"session_id": session, "cwd": cwd, "last_assistant_message": text.join("\n\n")});
        out.push((at, "Stop", p, branch.clone()));
    }
}

/// One Codex rollout: the items it completed (prompts, commands, MCP calls, file changes and
/// final answers), when it ran in this checkout.
fn codex_session(path: &Path, tops: &[String]) -> Option<Session> {
    use std::io::BufRead;
    let mut lines = std::io::BufReader::new(std::fs::File::open(path).ok()?).lines();
    let meta: Value = serde_json::from_str(&lines.next()?.ok()?).ok()?;
    let (session, cwd) = (meta["payload"]["id"].as_str()?.to_string(), meta["payload"]["cwd"].as_str()?.to_string());
    if meta["type"] != "session_meta" || !inside(&cwd, tops) {
        return None;
    }
    // where the session started, as Codex recorded it
    let git = &meta["payload"]["git"];
    let mut branch = git["branch"].as_str().map(String::from);
    let head = git["commit_hash"].as_str().map(String::from);
    let mut out: Events = vec![];
    for line in lines.map_while(Result::ok) {
        let Ok(d) = serde_json::from_str::<Value>(&line) else { continue };
        let item = &d["payload"]["item"];
        if d["payload"]["type"] != "item_completed" {
            continue;
        }
        let Some(at) = secs(&d["timestamp"]) else { continue };
        let mut p = json!({"session_id": session, "cwd": cwd});
        let tool = |p: &mut Value, name: String, input: Value, response: Value, error: bool| {
            for (k, v) in
                [("tool_name", json!(name)), ("tool_input", input), ("tool_response", response), ("tool_use_id", item["id"].clone())]
            {
                p[k] = v;
            }
            p["is_error"] = json!(error);
        };
        let hook = match item["type"].as_str() {
            Some("UserMessage") => {
                p["prompt"] = json!(texts(&item["content"], "text"));
                "UserPromptSubmit"
            }
            Some("AgentMessage") if item["phase"] == "final_answer" => {
                p["last_assistant_message"] = json!(texts(&item["content"], "Text"));
                "Stop"
            }
            Some("CommandExecution") => {
                let command = item["command"].as_array().and_then(|c| c.last()).cloned().unwrap_or_else(|| item["command"].clone());
                let failed = item["exit_code"].as_i64().is_some_and(|c| c != 0);
                tool(&mut p, "Bash".into(), json!({"command": command}), item["aggregated_output"].clone(), failed);
                "PostToolUse"
            }
            Some("McpToolCall") => {
                let name = format!("mcp__{}__{}", item["server"].as_str().unwrap_or("mcp"), item["tool"].as_str().unwrap_or("tool"));
                tool(&mut p, name, item["arguments"].clone(), item["result"].clone(), item["result"]["isError"] == true);
                "PostToolUse"
            }
            Some("FileChange") => {
                let text = patch(&item["changes"], &cwd, tops);
                tool(&mut p, "apply_patch".into(), json!({"command": text}), item["stdout"].clone(), item["status"] != "completed");
                "PostToolUse"
            }
            _ => continue,
        };
        out.push((at, hook, p, branch.clone()));
        // the rollout names only the branch it started on: after a command that switched it,
        // the branch is not known (and that work links no commit). Only a command that is
        // nothing but a checkout of files (`git checkout -- path`) leaves it as it was: the
        // exit code of a longer command does not say whether its switch worked
        let last = &out[out.len() - 1].2;
        let switched = last["tool_input"]["command"].as_str().is_some_and(|c| {
            let files_only = c.trim_start().starts_with("git checkout -- ") && !c.contains(['&', ';', '|', '\n', '`', '$']);
            (c.contains("git switch") || c.contains("git checkout")) && !files_only
        });
        if item["type"] == "CommandExecution" && switched {
            branch = None;
        }
    }
    Some(Session { agent: "codex", id: session, head, events: out })
}

/// A Codex file change as the apply_patch text its hook sends: a header per file with its
/// path from the session's cwd (as the hook's paths are; absolute when outside it), then the
/// diff (an added file's content as added lines).
fn patch(changes: &Value, cwd: &str, tops: &[String]) -> String {
    // the cwd under each spelling of the checkout's root (`/tmp` and `/private/tmp`)
    let sub = tops.iter().find_map(|t| cwd.strip_prefix(t.as_str())).unwrap_or("");
    let bases: Vec<String> = tops.iter().map(|t| format!("{t}{sub}/")).chain([format!("{cwd}/")]).collect();
    let mut out = String::from("*** Begin Patch\n");
    for (file, ch) in changes.as_object().into_iter().flatten() {
        let file = bases.iter().find_map(|b| file.strip_prefix(b.as_str())).unwrap_or(file);
        let head = match ch["type"].as_str() {
            Some("add") => "*** Add File: ",
            Some("delete") => "*** Delete File: ",
            _ => "*** Update File: ",
        };
        out.push_str(&format!("{head}{file}\n"));
        let body = match ch["unified_diff"].as_str() {
            Some(d) => d.to_string(),
            None => ch["content"].as_str().unwrap_or_default().lines().map(|l| format!("+{l}\n")).collect(),
        };
        out.push_str(&body);
        if !body.is_empty() && !body.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str("*** End Patch\n");
    out
}
