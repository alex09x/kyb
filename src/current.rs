/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What an entry says now, together with the version that says it.
//!
//! A writer names that version as `base`, so both have to come from one commit.

use crate::{model, AppState};
use anyhow::Result;

pub struct Current {
    pub entry: model::Entry,
    pub sha: String,
    /// It has left the tree: a closed incident or task.
    pub archived: bool,
}

impl AppState {
    /// The newest version of `key`; None for an entry that was never written or was retracted.
    pub fn current(&self, key: &str) -> Result<Option<Current>> {
        // everything below is read as of this one commit, whatever is written meanwhile
        let history = self.history_index()?;
        let Some(head) = history.head.as_deref() else { return Ok(None) };
        let versions = history.versions(key);
        let Some(newest) = versions.iter().find(|v| v.change != "deleted") else { return Ok(None) };
        let sha = newest.sha.clone();
        if let Some(entry) = self.store.get_at(key, head)? {
            return Ok(Some(Current { entry, sha, archived: false }));
        }
        let closed = self.store.get_at(key, &sha)?.filter(|e| e.kind != model::KIND_KNOWLEDGE);
        Ok(closed.map(|entry| Current { entry, sha, archived: true }))
    }
}

#[cfg(test)]
#[path = "current_tests.rs"]
mod tests;
