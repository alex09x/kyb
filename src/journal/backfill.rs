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

use super::{query::Query, vectors, vectors::Repair};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn all() -> Query {
    Query {
        all: true,
        ..Query::default()
    }
}

/// A hook may time out before it can activate a newly configured model.
/// The worker may switch only from the generation that hook observed.
pub(super) fn retry(db: &Connection, dir: &Path, before: Option<&str>) {
    launch(db, dir, before.unwrap_or_default(), true);
}

/// One deadline for the entire import, even if the daemon has stopped answering. Whatever
/// is left (more than one batch, or a daemon that did not answer in time) goes to a
/// background pass, so the vectors never wait for the next search.
pub(super) fn import(db: &Connection) {
    let Some(dir) = vectors::model_dir() else { return };
    let until = Instant::now() + Duration::from_secs(3);
    if !matches!(vectors::repair(db, &dir, Repair::Import, &all(), until, vectors::BRIEFLY), Ok(false)) {
        // An empty stamp does not authorize a later switch of the model.
        let stamp = vectors::current(db).ok().flatten().unwrap_or_default();
        schedule(db, &dir, &stamp);
    }
}

pub(super) fn schedule(db: &Connection, dir: &Path, stamp: &str) {
    launch(db, dir, stamp, false);
}

fn launch(db: &Connection, dir: &Path, stamp: &str, retry: bool) {
    let Some(path) = db.path() else { return };
    let Ok(exe) = super::install::own_exe() else { return };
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
    if retry {
        cmd.env("KYB_RETRY_HOOK", "1");
    }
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
    let stamp = (!stamp.is_empty()).then_some(stamp);
    let dir = vectors::model_dir().context("missing model")?;
    // A previous model can still be finishing a request when a hook switches
    // the index. Coalesce workers for the same model only. The transaction
    // in repair rejects any reply whose generation has since been replaced.
    let retry = std::env::var_os("KYB_RETRY_HOOK").is_some();
    let mut identity = Sha256::new();
    identity.update(stamp.as_deref().unwrap_or_default().as_bytes());
    identity.update([0, u8::from(retry)]);
    identity.update(dir.as_os_str().as_encoded_bytes());
    let generation = identity.finalize();
    let guard = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension(format!("backfill-{generation:x}.lock")))?;
    // At most one successor waits for a worker finishing its last batch.
    // It checks the queue again after the first worker releases the lock.
    let successor = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension(format!("backfill-{generation:x}.next")))?;
    if successor.try_lock().is_err() {
        return Ok(());
    }
    guard.lock()?;
    drop(successor);
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(2))?;
    // a daemon that is starting up again gets a few tries before the pass gives up
    let mut failures = 0;
    let mut active = stamp;
    let mut discover = retry;
    loop {
        let until = Instant::now() + Duration::from_secs(30);
        let mut step = || -> Result<bool> {
            if discover {
                super::derived::ensure(&db)?;
                let profile = vectors::profile(&dir, until)?;
                let tx = rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate)?;
                let now = vectors::current(&tx)?;
                if now != active && now.as_ref() != Some(&profile) {
                    return Ok(false);
                }
                vectors::activate(&tx, active.as_deref(), &profile)?;
                tx.commit()?;
                active = Some(profile);
                discover = false;
            }
            vectors::repair(&db, &dir, Repair::Pinned(active.as_deref()), &all(), until, vectors::BRIEFLY)
        };
        match step() {
            Ok(true) => failures = 0,
            Ok(false) => break,
            Err(_) if failures < 3 => {
                failures += 1;
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
