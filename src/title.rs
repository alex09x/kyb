/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What a title calls the thing its entry is about, so that the name is known when it stands
//! in the text of another entry (index_leads.rs).

use crate::names;
use regex::Regex;
use std::sync::OnceLock;

/// "Quarn relay (east): ports and owners" is about the quarn relay. None for a title that
/// begins with nothing that could be known again elsewhere: "Notes", "2026-12-22".
pub fn subject(title: &str) -> Option<&str> {
    static END: OnceLock<Regex> = OnceLock::new();
    let end = END.get_or_init(|| Regex::new(r"\s*(?: \(|:\s|,\s| [-–—] )").expect("the pattern of an end"));
    let mut rest = title.trim();
    // "Runbook: the quarn relay" is about the relay as well
    for _ in 0..2 {
        let Some(at) = end.find(rest) else { return distinct(plain(rest)) };
        let head = &rest[..at.start()];
        if let Some(name) = distinct(plain(head)) {
            return Some(name);
        }
        if !at.as_str().contains(':') {
            return None;
        }
        rest = &rest[at.end()..];
    }
    None
}

/// Without the article.
fn plain(name: &str) -> &str {
    let name = name.trim();
    match name.split_once(' ') {
        Some((first, rest)) if ["the", "a", "an"].contains(&first.to_lowercase().as_str()) => rest.trim_start(),
        _ => name,
    }
}

/// The name, if its words together can only mean one thing. One ordinary word does not
/// ("Monitoring"), nor does a date or a part of something ("Phase 2").
fn distinct(name: &str) -> Option<&str> {
    let words: Vec<String> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    let mut telling = words.iter().filter(|word| names::telling(word));
    let known = match (telling.next(), telling.next()) {
        (None, _) => false,
        (Some(word), None) => !names::ordinary(word) || words.len() > 1 && !names::counted_by(word),
        _ => true,
    };
    known.then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("Quarn relay (east): ports and owners", Some("Quarn relay"))]
    #[case("The orders relay runs on two hosts", Some("orders relay runs on two hosts"))]
    #[case("Tamarack - the backup host", Some("Tamarack"))]
    #[case("node-3: disks", Some("node-3"))]
    #[case("Runbook: the quarn relay", Some("quarn relay"))]
    #[case("Decision, taken in May", None)]
    #[case("Notes", None)]
    #[case("Phase 2: the move", None)]
    #[case("2026-12-22: release notes", Some("release notes"))]
    #[case("2026-12-22", None)]
    #[case("(draft)", None)]
    #[case("", None)]
    fn a_title_names_its_subject(#[case] title: &str, #[case] name: Option<&str>) {
        assert_eq!(subject(title), name);
    }
}
