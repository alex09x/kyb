/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Keeping the store small. Vectors are most of the index (an int8 vector per chunk), so
//! events older than KYB_JOURNAL_COLD_DAYS (90) turn cold: their vectors go and full-text
//! search still finds them. The git store packs its loose objects. A Stop hook starts this in
//! the background at most once a week; `kyb-server journal gc` runs it by hand.

use super::git::Repo;
use super::index;
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};

const AUTO_EVERY_S: i64 = 7 * 86400;

pub(super) fn cold_days() -> i64 {
    std::env::var("KYB_JOURNAL_COLD_DAYS").ok().and_then(|v| v.parse().ok()).unwrap_or(90)
}

fn size_of(p: &Path) -> u64 {
    if p.is_file() {
        return p.metadata().map(|m| m.len()).unwrap_or(0);
    }
    std::fs::read_dir(p).map(|d| d.flatten().map(|e| size_of(&e.path())).sum()).unwrap_or(0)
}

/// Turn old events cold, drop their vectors, compact the index and pack the git store.
pub fn gc(repo: &Repo) -> Result<Value> {
    let kyb = repo.kyb_dir()?;
    let before = size_of(&kyb);
    let db = index::connect(repo)?;
    let now = chrono::Utc::now().timestamp();
    let cold = db.execute("UPDATE events SET cold = 1 WHERE cold = 0 AND at < ?1", [now - cold_days() * 86400])?;
    let dropped = db.execute(
        "DELETE FROM vectors WHERE chunk IN (SELECT c.id FROM chunks c JOIN events e ON e.rowid = c.event WHERE e.cold = 1)",
        [],
    )?;
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
    repo.jgit(&["gc", "--quiet"], None)?;
    // stamped only when every step went through, so a failed run is tried again
    db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('last_gc', ?1)", [now.to_string()])?;
    Ok(json!({"cold_events": cold, "vectors_dropped": dropped, "bytes_before": before, "bytes_after": size_of(&kyb)}))
}

/// Claim the right to start gc: true for exactly one caller when the last successful run is
/// a week old and no other start was claimed in the last day.
pub(super) fn claim(db: &Connection, now: i64) -> Result<bool> {
    // a store that never ran gc starts its clock now instead of packing on the first reply
    if db.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('last_gc', ?1)", [now.to_string()])? == 1 {
        return Ok(false);
    }
    db.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('gc_claim', '0')", [])?;
    let won = db.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'gc_claim' AND CAST(value AS INTEGER) <= ?1 - 86400
           AND ?1 - (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'last_gc') >= ?2",
        [now, AUTO_EVERY_S],
    )?;
    Ok(won == 1)
}

/// From a hook: start `gc` in the background when the last run is a week old. The hook never
/// waits for it; the claim is one conditional update, so concurrent hooks start it once.
pub fn maybe_gc(repo: &Repo) -> Result<()> {
    // Stop hooks should never run the one-time read-index bootstrap.
    let db = index::connect_within(repo, std::time::Duration::from_secs(1))?;
    if !claim(&db, chrono::Utc::now().timestamp())? {
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    Command::new(exe)
        .args(["journal", "gc"])
        .current_dir(&repo.top)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}
