/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The journal is a private bare git repository inside the project's git directory:
//!
//! ```text
//! <git-common-dir>/kyb/journal.git   mode 700; objects/info/alternates points at the project's
//!                                    objects, so it can name code commits
//!   refs/kyb/journal/<session>       one commit per event, first parent = the previous event
//! <project>/refs/notes/kyb           notes on code commits: session id and event numbers only
//! ```
//!
//! Journal refs and objects never enter the project's own repository, so no push from the
//! project can carry them. The user's index and work tree are never touched.
//!
//! Git is driven through its command line, not libgit2: libgit2 cannot open a SHA-256
//! repository, and the journal must work in every repository git itself can.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const JOURNAL_PREFIX: &str = "refs/kyb/journal/";
pub const NOTES_REF: &str = "refs/notes/kyb";
pub const AUTHOR: &str = "kyb-journal";
pub const AUTHOR_EMAIL: &str = "kyb-journal@localhost";

pub struct Repo {
    pub top: PathBuf,
    pub common: PathBuf,
}

/// Not inside a git work tree: hooks stay silent, commands say so.
#[derive(Debug)]
pub struct NotARepo;

impl std::fmt::Display for NotARepo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not inside a git repository")
    }
}

impl std::error::Error for NotARepo {}

const INHERITED_LOCATION: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
];

/// git with no repository location inherited from the caller.
fn isolated_git() -> Command {
    let mut cmd = Command::new("git");
    for k in INHERITED_LOCATION {
        cmd.env_remove(k);
    }
    cmd
}

impl Repo {
    pub fn find(cwd: &Path) -> Result<Repo> {
        // `cwd` alone picks the repository: an inherited GIT_DIR or GIT_WORK_TREE (a hook of
        // another checkout) never does
        let mut cmd = isolated_git();
        cmd.args(["rev-parse", "--show-toplevel", "--git-common-dir"]).current_dir(cwd);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let out = super::wait::git_output(&mut cmd, None).map_err(|_| anyhow!(NotARepo))?;
        if !out.status.success() {
            return Err(anyhow!(NotARepo));
        }
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut lines = text.lines();
        let top = PathBuf::from(lines.next().ok_or(NotARepo)?);
        let common = PathBuf::from(lines.next().ok_or(NotARepo)?);
        let common = if common.is_absolute() { common } else { cwd.join(common) };
        let common = common.canonicalize().unwrap_or(common);
        Ok(Repo { top, common })
    }

    pub(super) fn run(&self, args: &[&str], envs: &[(&str, String)], input: Option<&[u8]>) -> Result<(bool, String, String)> {
        // the checkout found by `find`, never one an inherited location names; the journal's
        // own commands set GIT_DIR again below
        let mut cmd = isolated_git();
        cmd.args(args)
            .current_dir(&self.top)
            .env("GIT_AUTHOR_NAME", AUTHOR)
            .env("GIT_AUTHOR_EMAIL", AUTHOR_EMAIL)
            .env("GIT_COMMITTER_NAME", AUTHOR)
            .env("GIT_COMMITTER_EMAIL", AUTHOR_EMAIL)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let out = super::wait::git_output(&mut cmd, input)?;
        Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string()))
    }

    pub(super) fn collect(mut child: std::process::Child, input: Option<&[u8]>) -> Result<std::process::Output> {
        // stdin is written from its own thread while the output is read: git answers some
        // commands (cat-file --batch-check) line by line, and two full pipes would block both
        let writer = match input {
            Some(data) => {
                let mut stdin = child.stdin.take().context("git stdin")?;
                let data = data.to_vec();
                Some(std::thread::spawn(move || stdin.write_all(&data)))
            }
            None => None,
        };
        let out = child.wait_with_output()?;
        if let Some(w) = writer {
            w.join().map_err(|_| anyhow::anyhow!("git stdin writer panicked"))??;
        }
        Ok(out)
    }

    fn checked(&self, args: &[&str], envs: &[(&str, String)], input: Option<&[u8]>) -> Result<String> {
        let (ok, out, err) = self.run(args, envs, input)?;
        if !ok {
            bail!("git {}: {}", args.iter().take(3).cloned().collect::<Vec<_>>().join(" "), err.trim());
        }
        Ok(out)
    }

    /// The project's own repository; an empty string when git fails.
    pub fn git(&self, args: &[&str]) -> String {
        self.run(args, &[], None).map(|(ok, out, _)| if ok { out } else { String::new() }).unwrap_or_default()
    }

    /// Like git, but a failure is an error with git's message.
    pub fn git_checked(&self, args: &[&str]) -> Result<String> {
        self.checked(args, &[], None)
    }

    /// Like git, with `input` on stdin.
    pub fn git_input(&self, args: &[&str], input: &str) -> String {
        self.run(args, &[], Some(input.as_bytes())).map(|(ok, out, _)| if ok { out } else { String::new() }).unwrap_or_default()
    }

    fn jenv(&self) -> Result<Vec<(&'static str, String)>> {
        self.ensure_journal()?;
        Ok(vec![("GIT_DIR", self.journal_dir().to_string_lossy().to_string()), ("GIT_WORK_TREE", self.top.to_string_lossy().to_string())])
    }

    /// The private journal repository (the project's objects are readable through alternates).
    pub fn jgit(&self, args: &[&str], input: Option<&[u8]>) -> Result<String> {
        let env = self.jenv()?;
        self.checked(args, &env, input)
    }

    /// Like jgit, but a failure gives an empty string (lookups of things that may not exist).
    pub fn jgit_soft(&self, args: &[&str]) -> String {
        match self.jenv() {
            Ok(env) => self.run(args, &env, None).map(|(ok, o, _)| if ok { o } else { String::new() }).unwrap_or_default(),
            Err(_) => String::new(),
        }
    }

    pub fn kyb_dir(&self) -> Result<PathBuf> {
        let d = self.common.join("kyb");
        private_dir(&d)?;
        Ok(d)
    }

    pub fn journal_dir(&self) -> PathBuf {
        self.common.join("kyb").join("journal.git")
    }

    /// Create the private store fully configured in a temporary directory, then move it into
    /// place in one rename, so a concurrent hook never sees a half-made repository. Same object
    /// format as the project (sha1 or sha256), so it can name the project's commits.
    fn ensure_journal(&self) -> Result<()> {
        let j = self.journal_dir();
        if j.join("HEAD").try_exists()? {
            return Ok(());
        }
        if let Err(err) = super::recovery::check_new(self) {
            if j.join("HEAD").try_exists()? {
                return Ok(());
            }
            return Err(err);
        }
        let kyb = self.kyb_dir()?;
        let fmt = self.git(&["rev-parse", "--show-object-format"]).trim().to_string();
        let fmt = if fmt.is_empty() { "sha1".to_string() } else { fmt };
        // unique per thread too: threads of one process may create the store at once
        let tmp = kyb.join(format!("journal.git.{}.{:?}.tmp", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let _ = std::fs::remove_dir_all(&tmp);
        let tmp_s = tmp.to_string_lossy().to_string();
        let ok = isolated_git()
            .args(["init", "-q", "--bare", &format!("--object-format={fmt}"), &tmp_s])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success()
            && isolated_git().args(["--git-dir", &tmp_s, "config", "core.sharedRepository", "0600"]).status()?.success();
        if !ok {
            let _ = std::fs::remove_dir_all(&tmp);
            bail!("could not create the journal store");
        }
        private_tree(&tmp)?;
        let info = tmp.join("objects").join("info");
        std::fs::create_dir_all(&info)?;
        let objects = self.common.join("objects");
        let objects = objects.canonicalize().unwrap_or(objects);
        std::fs::write(info.join("alternates"), format!("{}\n", objects.display()))?;
        if let Err(e) = std::fs::rename(&tmp, &j) {
            let _ = std::fs::remove_dir_all(&tmp);
            if !j.join("HEAD").exists() {
                return Err(e.into()); // nobody else won the race either
            }
        }
        Ok(())
    }

    /// The project's HEAD commit and branch (empty strings when there is none). The branch as
    /// the journal stores and compares it: a name in another script becomes a stable id.
    pub fn head(&self) -> (String, String) {
        let sha = self.git(&["rev-parse", "--verify", "-q", "HEAD"]).trim().to_string();
        let branch = self.git(&["symbolic-ref", "-q", "--short", "HEAD"]).trim().to_string();
        (sha, super::redact::ident(&branch))
    }

    /// A non-reversible id of this checkout (paths can hold anything, even credentials).
    pub fn worktree_id(&self) -> String {
        let p = self.top.canonicalize().unwrap_or_else(|_| self.top.clone());
        let digest = Sha256::digest(p.to_string_lossy().as_bytes());
        digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }

    /// The ref of a session id. Every id is encoded, one that looks like a ref name too, so
    /// two ids never share a ref.
    pub fn ref_for(session: &str) -> String {
        let mut clean = String::new();
        let mut dash = false;
        for c in session.chars() {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                clean.push(c);
                dash = false;
            } else if !dash {
                clean.push('-');
                dash = true;
            }
        }
        let mut clean: String = clean.chars().take(64).collect();
        while clean.contains("..") {
            clean = clean.replace("..", "-");
        }
        // git refuses ref components that start with a dot or end in a dot or .lock
        let mut clean = clean.trim_start_matches('.').to_string();
        while clean.ends_with('.') || clean.ends_with(".lock") {
            clean = clean.trim_end_matches('.').trim_end_matches(".lock").to_string();
        }
        if clean != session || clean.is_empty() {
            // any change could make two sessions share a ref: tell them apart by a hash (an
            // empty id too: `refs/kyb/journal/` is no ref)
            let digest = Sha256::digest(session.as_bytes());
            let tag: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
            // `=` never survives cleaning, so encoded names and ids kept as they are never meet
            clean = if clean.is_empty() { format!("={tag}") } else { format!("={clean}-{tag}") };
        }
        format!("{JOURNAL_PREFIX}{clean}")
    }

    pub fn tip(&self, refname: &str) -> String {
        self.jgit_soft(&["rev-parse", "--verify", "-q", refname]).trim().to_string()
    }

    #[cfg(test)]
    pub fn append(&self, session: &str, event: &mut Value) -> Result<String> {
        self.append_indexed(session, event, None)
    }

    /// Append one event; returns the new event commit. Compare-and-swap on the ref; the
    /// sequence number is taken from the parent of each attempt, so concurrent writers never
    /// share one.
    pub fn append_indexed(&self, session: &str, event: &mut Value, db: Option<&rusqlite::Connection>) -> Result<String> {
        let refname = Repo::ref_for(session);
        let cached = super::recovery::cached_tip(db, session);
        self.ensure_journal()?;
        if let Some(r) = super::fast::open(&self.journal_dir()) {
            return super::fast::append_event(&r, &refname, event, (AUTHOR, AUTHOR_EMAIL), cached.as_ref());
        }
        // the same retry policy as in process: random pauses until the deadline
        let started = std::time::Instant::now();
        for attempt in 0u32.. {
            if attempt > 0 {
                if started.elapsed() > super::fast::APPEND_DEADLINE {
                    break;
                }
                super::fast::pause(attempt);
            }
            let prev = self.tip(&refname);
            let seq = super::recovery::seq_after(self, &prev, &refname)?;
            super::recovery::check_parent(cached.as_ref(), &prev, seq, |p, k| {
                self.jgit(&["rev-parse", "--verify", "-q", &format!("{p}~{k}")], None).ok().map(|s| s.trim().to_string())
            })?;
            event["seq"] = Value::from(seq);
            let body = serde_json::to_string_pretty(event)?;
            let blob = self.jgit(&["hash-object", "-w", "--stdin"], Some(body.as_bytes()))?;
            let tree = self.jgit(&["mktree"], Some(format!("100644 blob {}\tevent.json\n", blob.trim()).as_bytes()))?;
            let title = format!("{} #{} {}", event["type"].as_str().unwrap_or(""), event["seq"], event["agent"].as_str().unwrap_or(""));
            let tree = tree.trim().to_string();
            let mut args = vec!["commit-tree", tree.as_str()];
            if !prev.is_empty() {
                args.extend(["-p", prev.as_str()]);
            }
            args.extend(["-m", title.trim()]);
            let commit = self.jgit(&args, None)?.trim().to_string();
            // compare-and-swap: an empty old value means "must not exist yet", sha1 and sha256 alike
            match self.jgit(&["update-ref", &refname, &commit, &prev], None) {
                Ok(_) => return Ok(commit),
                // another writer moved the ref or holds its lock: retry; anything else is final
                Err(e) if self.tip(&refname) != prev || format!("{e:#}").contains(".lock': File exists") => {}
                Err(e) => return Err(e),
            }
        }
        bail!("could not update {refname}: other writers kept moving it")
    }

    /// (commit, event) oldest first, following first parents and stopping at the first commit
    /// that is not a journal event.
    pub fn events(&self, refname: &str) -> Vec<(String, Value)> {
        if let Some(r) = self.journal_dir().join("HEAD").exists().then(|| super::fast::open(&self.journal_dir())).flatten() {
            return super::fast::events(&r, refname);
        }
        let mut out = vec![];
        for sha in self.jgit_soft(&["rev-list", "--first-parent", refname]).split_whitespace() {
            let raw = self.jgit_soft(&["cat-file", "blob", &format!("{sha}:event.json")]);
            match serde_json::from_str::<Value>(&raw) {
                Ok(ev) => out.push((sha.to_string(), ev)),
                Err(_) => break,
            }
        }
        out.reverse();
        out
    }

    /// A note on a project commit (ids only); `force` replaces an existing one.
    pub fn note(&self, commit: &str, text: &str, force: bool) -> Result<()> {
        let mut args = vec!["notes", "--ref", NOTES_REF, "add"];
        if force {
            args.push("-f");
        }
        args.extend(["-m", text, commit]);
        self.checked(&args, &[], None).map(|_| ())
    }

    pub fn read_note(&self, commit: &str) -> String {
        self.git(&["notes", "--ref", NOTES_REF, "show", commit]).trim().to_string()
    }
}

/// Create a directory closed to group and others (and close it if it exists).
pub fn private_dir(d: &Path) -> Result<()> {
    std::fs::create_dir_all(d)?;
    set_mode(d, 0o700)
}

fn private_tree(root: &Path) -> Result<()> {
    set_mode(root, 0o700)?;
    for entry in std::fs::read_dir(root)? {
        let p = entry?.path();
        if p.is_dir() {
            private_tree(&p)?;
        } else {
            set_mode(&p, 0o600)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
pub fn set_mode(p: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
pub fn set_mode(_p: &Path, _mode: u32) -> Result<()> {
    Ok(())
}
