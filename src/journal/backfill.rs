/*
 * KYB (Know Your Business) — journal client for bulk imports and missing vectors
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A finite catch-up pass for an index with missing vectors. Just like the hook,
//! this client owns its SQLite writes. It never loads a model or starts a server.

use super::{query::Query, vectors};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn all() -> Query {
    Query { all: true, ..Query::default() }
}

/// One deadline for the entire import, even if the daemon has stopped answering.
pub(super) fn import(db: &Connection) {
    let Some(dir) = vectors::model_dir() else { return };
    let until = Instant::now() + Duration::from_secs(3);
    if let Ok(true) = vectors::repair(db, &dir, None, &all(), until) {
        if let Ok(Some(stamp)) = vectors::current(db) {
            schedule(db, &dir, &stamp);
        }
    }
}

pub(super) fn schedule(db: &Connection, dir: &Path, stamp: &str) {
    let Some(path) = db.path() else { return };
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = Command::new(exe);
    cmd.args(["journal", "embed-pending"])
        .current_dir("/")
        .env_clear()
        .env("KYB_PENDING_DB", path)
        .env("KYB_PENDING_STAMP", stamp)
        .env("KYB_JOURNAL_MODEL", dir)
        .env("TOKIO_WORKER_THREADS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in ["HOME", "KYB_EMBED_THREADS", "KYB_JOURNAL_IDLE_SECS"] {
        if let Some(s) = std::env::var_os(key) {
            cmd.env(key, s);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    if let Ok(mut child) = cmd.spawn() {
        let _ = std::thread::Builder::new().spawn(move || {
            let _ = child.wait();
        });
    }
}

pub(super) fn run() -> Result<()> {
    let path = std::env::var_os("KYB_PENDING_DB").context("missing journal index")?;
    let path = Path::new(&path);
    ensure!(path.is_absolute() && path.ends_with("kyb/index.sqlite"), "invalid journal path");
    let stamp = std::env::var("KYB_PENDING_STAMP")?;
    let dir = vectors::model_dir().context("missing model")?;
    let guard = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path.with_extension("backfill.lock"))?;
    if guard.try_lock().is_err() {
        return Ok(());
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    while vectors::repair(&db, &dir, Some(&stamp), &all(), Instant::now() + Duration::from_secs(30))? {}
    Ok(())
}
