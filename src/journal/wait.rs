/*
 * KYB (Know Your Business) — local journal embedding readiness
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{derived, git::Repo, index, query::Query, vectors};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn timeout(args: &[String]) -> Result<Duration> {
    let secs = match args {
        [] => 60,
        [flag, value] if flag == "--timeout" => value.parse::<u32>().context("expected timeout in whole seconds")?,
        _ => bail!("usage: journal wait [--timeout SECONDS]"),
    };
    ensure!(secs > 0 && secs <= 86400, "timeout must be between 1 and 86400 seconds");
    Ok(Duration::from_secs(secs.into()))
}

fn remaining(until: Instant) -> Result<Duration> {
    until.checked_duration_since(Instant::now()).context("journal wait timed out")
}

/// Read the counts and profile in the same SQLite snapshot. Older BGE models
/// use empty blobs for text outside their vocabulary. Report those separately.
fn status(db: &Connection, stamp: &str) -> Result<Value> {
    let tx = db.unchecked_transaction()?;
    ensure!(
        vectors::current(&tx)?.as_deref() == Some(stamp),
        "journal model changed while waiting"
    );
    let (eligible, pending, skipped): (i64, i64, i64) = tx.query_row(
        "SELECT count(*), count(*)-count(v.chunk), count(CASE WHEN length(v.vec)=0 THEN 1 END)
         FROM chunks c JOIN events e ON e.rowid=c.event LEFT JOIN vectors v ON v.chunk=c.id
         WHERE e.cold=0 AND e.text!=''",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let events: i64 = tx.query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
    tx.commit()?;
    Ok(json!({"ready": pending == 0, "events": events, "eligible_chunks": eligible,
        "vectors": eligible - pending - skipped, "skipped": skipped, "pending": pending}))
}

/// Git recovery and SQLite bootstrap include blocking calls without a deadline.
/// This is a one-shot CLI: main exits immediately on error, including a timeout.
/// Keep stdout exclusively with the caller so no late success can be printed.
pub(super) fn run(cwd: std::path::PathBuf, args: &[String]) -> Result<i32> {
    let until = Instant::now() + timeout(args)?;
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let handle = tokio::runtime::Handle::current();
    std::thread::Builder::new().name("journal-wait".into()).spawn(move || {
        let _entered = handle.enter();
        let _ = send.send(Repo::find(&cwd).and_then(|repo| finish(&repo, until)));
    })?;
    let value = match receive.recv_timeout(remaining(until)?) {
        Ok(result) => result?,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => bail!("journal wait timed out"),
        Err(_) => bail!("journal wait worker stopped"),
    };
    super::print(&value);
    Ok(0)
}

fn finish(repo: &Repo, until: Instant) -> Result<Value> {
    let dir = vectors::model_dir().context("journal wait needs a local embedding model")?;
    let mut db = index::connect_within(repo, remaining(until)?)?;
    derived::ensure(&db)?;
    index::catch_up(repo, &db)?;
    let before = vectors::current(&db)?;
    let stamp = vectors::profile(&dir, until).context("cannot contact the local embedding daemon")?;
    db.busy_timeout(remaining(until)?)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    vectors::activate(&tx, before.as_deref(), &stamp)?;
    // A missing vector row normally has a queue entry. Repair old or incomplete
    // queues as well. Granite always produces one 384-byte vector per chunk.
    if stamp.contains("|granite-r2|") {
        tx.execute("DELETE FROM vectors WHERE length(vec) != 384", [])?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO journal_pending SELECT c.id FROM chunks c JOIN events e ON e.rowid=c.event
         LEFT JOIN vectors v ON v.chunk=c.id WHERE e.cold=0 AND e.text!='' AND v.chunk IS NULL",
        [],
    )?;
    tx.commit()?;
    let all = Query {
        all: true,
        ..Query::default()
    };
    loop {
        db.busy_timeout(remaining(until)?)?;
        if vectors::repair(&db, &dir, vectors::Repair::Pinned(Some(&stamp)), &all, until)? {
            continue;
        }
        let result = status(&db, &stamp)?;
        remaining(until)?;
        if result["ready"] == true {
            return Ok(result);
        }
        // A writer may have committed after we took the last batch.
        ensure!(vectors::profile(&dir, until)? == stamp, "journal model changed while waiting");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_wait_checks_the_profile_and_only_counts_eligible_chunks() {
        let t = super::super::tests::setup();
        let db = index::connect(&t.repo).unwrap();
        db.execute("INSERT INTO meta VALUES('embedding','test')", []).unwrap();
        for (n, text) in ["sample", "", "old", "other"].iter().enumerate() {
            let ev = json!({"session":"s","seq":n+1,"type":"prompt","data":{"prompt":text}});
            index::add(&db, &n.to_string(), &ev).unwrap();
        }
        db.execute_batch("UPDATE events SET cold=1 WHERE seq=3; INSERT INTO vectors VALUES(1,X'01');")
            .unwrap();
        assert!(status(&db, "other").is_err());
        let first = status(&db, "test").unwrap();
        assert_eq!(first["pending"], 1);
        assert_eq!(first["ready"], false);
        db.execute("INSERT INTO vectors VALUES(4,X'')", []).unwrap();
        assert_eq!(
            status(&db, "test").unwrap(),
            json!({
                "ready":true, "events":4, "eligible_chunks":2, "vectors":1, "pending":0, "skipped":1
            })
        );
    }

    #[test]
    fn journal_wait_rejects_unbounded_or_invalid_timeouts() {
        for value in ["0", "-1", "86401", "not-a-number"] {
            assert!(timeout(&["--timeout".into(), value.into()]).is_err());
        }
        assert_eq!(timeout(&[]).unwrap().as_secs(), 60);
        assert!(remaining(Instant::now() - Duration::from_secs(1)).is_err());
    }
}
