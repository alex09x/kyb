/*
 * KYB (Know Your Business) — local journal search indexes
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

// These structures can be derived entirely from a 0.10.5 index. Persistent triggers
// keep older hook binaries and the standalone backfill connection in sync too.
use anyhow::Result;
use rusqlite::{Connection, TransactionBehavior};

const INSTALL: &str = "
CREATE INDEX journal_visible ON events(session,seq,at,worktree,branch,head,type);
CREATE INDEX journal_prefix ON events(session COLLATE NOCASE);
CREATE INDEX journal_commits ON events(head,commit_sha,session) WHERE type='commit';

CREATE TABLE journal_sessions(session TEXT PRIMARY KEY, n INTEGER NOT NULL) WITHOUT ROWID;
INSERT INTO journal_sessions SELECT session,COUNT(*) FROM events GROUP BY session;

-- Many events share one HEAD. Keep the distinct scope inputs, not a second
-- copy of the text or a list of sessions approved by some other checkout.
CREATE TABLE journal_heads(
    head TEXT, branch TEXT, worktree TEXT, linked INTEGER, n INTEGER NOT NULL,
    PRIMARY KEY(head,branch,worktree,linked)
) WITHOUT ROWID;
INSERT INTO journal_heads
SELECT head, COALESCE(branch,''), COALESCE(worktree,''), type='commit', COUNT(*)
FROM events WHERE head IS NOT NULL AND head!='' GROUP BY 1,2,3,4;

CREATE TRIGGER journal_add_event AFTER INSERT ON events BEGIN
    INSERT INTO journal_sessions VALUES(NEW.session,1)
        ON CONFLICT(session) DO UPDATE SET n=n+1;
    INSERT INTO journal_heads
        SELECT NEW.head, COALESCE(NEW.branch,''), COALESCE(NEW.worktree,''), NEW.type='commit', 1
        WHERE NEW.head IS NOT NULL AND NEW.head!=''
        ON CONFLICT DO UPDATE SET n=n+1;
END;
CREATE TRIGGER journal_drop_event AFTER DELETE ON events BEGIN
    UPDATE journal_sessions SET n=n-1 WHERE session=OLD.session;
    DELETE FROM journal_sessions WHERE session=OLD.session AND n=0;
    UPDATE journal_heads SET n=n-1 WHERE head=OLD.head AND branch=COALESCE(OLD.branch,'')
        AND worktree=COALESCE(OLD.worktree,'') AND linked=(OLD.type='commit');
    DELETE FROM journal_heads WHERE head=OLD.head AND branch=COALESCE(OLD.branch,'')
        AND worktree=COALESCE(OLD.worktree,'') AND linked=(OLD.type='commit') AND n=0;
END;

CREATE TABLE journal_pending(chunk INTEGER PRIMARY KEY);
INSERT INTO journal_pending
SELECT c.id FROM chunks c LEFT JOIN vectors v ON v.chunk=c.id
CROSS JOIN events e ON e.rowid=c.event
WHERE v.chunk IS NULL AND e.cold=0 AND e.text!='';

CREATE TRIGGER journal_need_vector AFTER INSERT ON chunks BEGIN
    INSERT OR IGNORE INTO journal_pending SELECT NEW.id FROM events
        WHERE rowid=NEW.event AND cold=0 AND text!='';
END;
CREATE TRIGGER journal_drop_chunk AFTER DELETE ON chunks BEGIN
    DELETE FROM journal_pending WHERE chunk=OLD.id;
END;
CREATE TRIGGER journal_have_vector AFTER INSERT ON vectors BEGIN
    DELETE FROM journal_pending WHERE chunk=NEW.chunk;
END;
CREATE TRIGGER journal_lost_vector AFTER DELETE ON vectors BEGIN
    INSERT OR IGNORE INTO journal_pending
        SELECT c.id FROM chunks c JOIN events e ON e.rowid=c.event
        WHERE c.id=OLD.chunk AND e.cold=0 AND e.text!='';
END;
CREATE TRIGGER journal_cold AFTER UPDATE OF cold ON events WHEN NEW.cold=1 BEGIN
    DELETE FROM journal_pending WHERE chunk IN (SELECT id FROM chunks WHERE event=NEW.rowid);
END;
";

// One last-row lookup per session, even for a long session. Count is independent
// of max(seq): a writer killed between the Git append and SQLite still leaves a gap.
pub(super) const TIPS: &str = "
SELECT s.session, e.commit_sha, e.seq, s.n FROM journal_sessions s
CROSS JOIN events e ON e.rowid=(
    SELECT rowid FROM events WHERE session=s.session ORDER BY seq DESC LIMIT 1
)";

pub(super) fn ensure(db: &Connection) -> Result<()> {
    fn ready(db: &Connection) -> rusqlite::Result<bool> {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='journal_pending')",
            [],
            |r| r.get(0),
        )
    }
    if ready(db)? {
        return Ok(());
    }
    // Serialize concurrent first opens and publish bootstrap + triggers together.
    let tx = rusqlite::Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    if !ready(&tx)? {
        tx.execute_batch(INSTALL)?;
    }
    tx.commit()?;
    Ok(())
}
