/*
 * KYB (Know Your Business) — bounded local hook transcript reader
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Read complete JSONL records backwards and stop at the first matching turn
/// boundary. Never skip a malformed tail to pick up a previous turn's reply.
pub(super) fn latest(path: &Path, accept: impl Fn(&Value) -> bool) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let mut end = f.metadata().ok()?.len();
    let mut buf = vec![0; 65536];
    let mut reversed = Vec::new();
    let floor = end.saturating_sub(32 * 1024 * 1024);
    while end > floor {
        let n = (end - floor).min(buf.len() as u64) as usize;
        end -= n as u64;
        f.seek(SeekFrom::Start(end)).ok()?;
        f.read_exact(&mut buf[..n]).ok()?;
        for byte in buf[..n].iter().rev().copied().chain((end == 0).then_some(b'\n')) {
            if byte != b'\n' {
                if reversed.len() >= 16 * 1024 * 1024 {
                    return None;
                }
                reversed.push(byte);
                continue;
            }
            if reversed.is_empty() {
                continue;
            }
            reversed.reverse();
            let row: Value = serde_json::from_slice(&reversed).ok()?;
            reversed.clear();
            if accept(&row) {
                return Some(row);
            }
        }
    }
    None
}
