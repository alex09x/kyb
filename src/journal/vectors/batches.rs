/*
 * KYB (Know Your Business) — reconstruct local journal embedding batches
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::{Query, BATCH};
use anyhow::{Context, Result};
use rusqlite::{params_from_iter, Connection};

pub(super) struct Group {
    pub texts: Vec<String>,
    // Already embedded neighbours participate in inference only.
    pub ids: Vec<Option<i64>>,
}

/// Quantized inference depends on the other texts in the batch. Pick work
/// from the filtered queue, but count ordinals over *all* chunks of the
/// event in byte order. Release the snapshot before contacting the daemon.
pub(super) fn pending(db: &Connection, filter: &Query) -> Result<(Vec<Group>, bool)> {
    let tx = db.unchecked_transaction()?;
    let (filters, mut args) = filter.filters();
    let mut pick = tx.prepare(&format!(
        "SELECT c.id,c.event FROM journal_pending p
         CROSS JOIN chunks c ON c.id=p.chunk CROSS JOIN events e ON e.rowid=c.event
         WHERE e.cold=0 AND e.text!='' {filters} ORDER BY p.chunk DESC LIMIT ?"
    ))?;
    args.push(((BATCH + 1) as i64).into());
    let todo = pick
        .query_map(params_from_iter(args), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut groups = Vec::new();
    let mut used = 0;
    let mut parts = tx.prepare("SELECT id,start,end FROM chunks WHERE event=?1 ORDER BY start")?;
    for &(id, event) in &todo {
        if groups.iter().any(|g: &Group| g.ids.contains(&Some(id))) {
            continue;
        }
        if used == BATCH {
            return Ok((groups, true));
        }
        let offsets = parts
            .query_map([event], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, usize>(1)?, row.get::<_, usize>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let batch = offsets
            .chunks(BATCH)
            .find(|b| b.iter().any(|x| x.0 == id))
            .context("missing journal chunk")?;
        // Keep the existing per-pass inference budget, even for sparse gaps.
        if used + batch.len() > BATCH {
            return Ok((groups, true));
        }
        let text: String = tx.query_row("SELECT text FROM events WHERE rowid=?1", [event], |r| r.get(0))?;
        let mut group = Group {
            ids: vec![],
            texts: vec![],
        };
        for &(chunk, start, end) in batch {
            group
                .texts
                .push(text.get(start..end).context("invalid journal chunk range")?.to_owned());
            group.ids.push(todo.contains(&(chunk, event)).then_some(chunk));
        }
        used += batch.len();
        groups.push(group);
    }
    Ok((groups, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{index, tests::setup};
    use serde_json::json;

    #[test]
    fn repair_restores_original_batches_in_byte_order_with_sparse_holes() {
        let t = setup();
        let db = index::connect(&t.repo).unwrap();
        let text = "абвгдежз".repeat(788);
        let offsets = index::chunks(&text);
        assert_eq!(offsets.len(), 6);
        for (session, text) in [("a", text.as_str()), ("b", "another event")] {
            let ev = json!({"session":session,"type":"prompt","seq":1,"data":{"prompt":text}});
            index::add(&db, session, &ev).unwrap();
        }
        // Hide an unrelated event and leave gaps in the first and last batches.
        db.execute_batch("INSERT INTO vectors SELECT id,X'01' FROM chunks WHERE id IN (1,3,4)")
            .unwrap();
        let query = Query {
            all: true,
            session: Some("a".into()),
            ..Query::default()
        };
        let (groups, more) = pending(&db, &query).unwrap();
        assert!(more);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].ids, [Some(5), Some(6)]);
        db.execute_batch("INSERT INTO vectors SELECT id,X'01' FROM chunks WHERE id IN (5,6)")
            .unwrap();
        let (groups, more) = pending(&db, &query).unwrap();
        assert!(!more);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].ids, [None, Some(2), None, None]);
        assert_eq!(groups[0].texts, offsets[..4].iter().map(|&(a, b)| &text[a..b]).collect::<Vec<_>>());
    }
}
