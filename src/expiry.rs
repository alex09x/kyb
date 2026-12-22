/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Until when a knowledge entry holds, for the facts whose end is known when they are
//! written: a maintenance window, a temporary override, a token's rotation date.
//!
//! An entry without a term never expires. A past term takes the entry out of every
//! answer about the present; it stays in git, in `history`, in a read by key (marked
//! `expired`) and in an `as_of` question about a time when it still held.

use anyhow::{bail, Result};
use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};

/// The index value of an entry that never expires.
pub const NEVER: i64 = i64::MAX;
/// A longer term is a typo, and adding it to the clock could overflow.
const LONGEST_DAYS: i64 = 36_500;

fn instant(stored: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(stored).ok().map(|t| t.with_timezone(&Utc))
}

/// A term as a writer gives it, as the stored instant: `90m`, `12h`, `30d` from now, a
/// day (through its end, UTC) or an RFC3339 time. Empty means no term.
pub fn parse(raw: &str, now: DateTime<Utc>) -> Result<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    let after = || {
        let unit = raw.chars().last()?;
        let count = raw.strip_suffix(unit)?.parse::<i64>().ok()?;
        let term = match unit {
            's' => Duration::try_seconds(count),
            'm' => Duration::try_minutes(count),
            'h' => Duration::try_hours(count),
            'd' => Duration::try_days(count),
            _ => None,
        };
        term.filter(|d| d.num_days().abs() <= LONGEST_DAYS).and_then(|d| now.checked_add_signed(d))
    };
    let day = || {
        let day = NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok().filter(|_| raw.len() == 10)?;
        Some(day.succ_opt()?.and_hms_opt(0, 0, 0)?.and_utc())
    };
    let Some(at) = after().or_else(day).or_else(|| instant(raw)) else {
        bail!("expires: expected 90m, 12h or 30d from now, a YYYY-MM-DD day or an RFC3339 time, got '{raw}'");
    };
    if at <= now {
        bail!("expires: {raw} is already past. To take a fact back, retract the entry or write what replaced it");
    }
    // stored to the second, rounded up: a term must not end before the writer said
    let part = Duration::seconds((at.timestamp_subsec_nanos() > 0) as i64);
    Ok(at.checked_add_signed(part).unwrap_or(at).to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Whether a term as given counts from the moment of the write; a day or a time has a dash.
pub fn from_now(raw: &str) -> bool {
    !raw.trim().is_empty() && !raw.contains('-')
}

/// Whether `asked` is the term `held` counted again a few minutes later, by a repeated request.
pub fn shortly_before(held: &str, asked: &str) -> bool {
    let ends = instant(held).zip(instant(asked));
    ends.is_some_and(|(held, asked)| (0..=600).contains(&(asked - held).num_seconds()))
}

/// Whether a stored term is one: a file edited by hand must not hide an entry by a typo.
pub fn valid(stored: &str) -> bool {
    stored.is_empty() || instant(stored).is_some()
}

/// Unix seconds from which the entry no longer holds.
pub fn end(stored: &str) -> i64 {
    instant(stored).map_or(NEVER, |t| t.timestamp())
}

pub fn past(stored: &str) -> bool {
    end(stored) <= Utc::now().timestamp()
}

#[cfg(test)]
#[path = "expiry_tests.rs"]
mod tests;
