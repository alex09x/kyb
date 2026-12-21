/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What gets embedded for an entry.
//!
//! The model reads at most 512 tokens, so one vector covers only the head of a long
//! entry, and a question about anything further down has words alone to go by. The body
//! is therefore cut into overlapping pieces, each under the title, and an entry is as
//! close to a question as its closest piece.

use crate::model::Entry;

/// Characters of body in the head, the first piece.
const HEAD: usize = 1200;
/// Characters of body in every later piece. A piece averages what it says, so a shorter one
/// is a sharper match: on handbooks of unrelated notes, pieces of 900 put the right entry in
/// the first five for 27 of 37 questions and pieces of 1200 for 19. Pieces of 300 to 600
/// found 26 to 30, at up to three times the vectors.
const PIECE: usize = 900;
/// Repeated from the piece before, so a sentence on the border is whole in one of them.
const OVERLAP: usize = 100;
/// Pieces per entry, about 19,000 characters. The rest is still found by its words.
const MAX_PIECES: usize = 24;

/// The texts to embed, never empty. The first is the head: the headline and the start of
/// the body, where an entry states what it is about. Incidents also carry their service
/// and hosts there, the words people will ask by.
pub fn of(e: &Entry) -> Vec<String> {
    let body: Vec<char> = e.body.chars().collect();
    let text = |from: usize, len: usize| -> String {
        body[from..body.len().min(from + len)].iter().collect()
    };
    let head = text(0, HEAD);
    let mut out = vec![if e.is_incident() {
        format!(
            "{}. Incident on {} ({}). {}",
            e.title,
            e.service,
            e.hosts.join(", "),
            head
        )
    } else {
        format!("{}. {}", e.title, head)
    }];
    let mut end = HEAD;
    while end < body.len() && out.len() < MAX_PIECES {
        out.push(format!("{}. {}", e.title, text(end - OVERLAP, PIECE)));
        end += PIECE - OVERLAP;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(body: String) -> Entry {
        Entry {
            key: "k".into(),
            title: "Title".into(),
            body,
            ..Default::default()
        }
    }

    #[test]
    fn a_short_entry_is_one_piece() {
        assert_eq!(of(&entry("Port 8080.".into())), ["Title. Port 8080."]);
        assert_eq!(of(&entry("x".repeat(HEAD))).len(), 1);
    }

    /// Every character is in some piece, borders are repeated, and a multi-byte character
    /// on a border does not panic.
    #[test]
    fn a_long_entry_is_covered_by_overlapping_pieces() {
        let body: String = (0..900).map(|i| format!("é{i:04} ")).collect();
        let pieces = of(&entry(body.clone()));
        let mut covered = String::new();
        for (i, p) in pieces.iter().enumerate() {
            let part = p.strip_prefix("Title. ").unwrap();
            assert!(part.chars().count() <= if i == 0 { HEAD } else { PIECE });
            let skip = if i == 0 { 0 } else { OVERLAP };
            covered.extend(part.chars().skip(skip));
        }
        assert_eq!(covered, body);
    }

    #[test]
    fn a_huge_entry_stops_at_the_cap() {
        assert_eq!(of(&entry("word ".repeat(100_000))).len(), MAX_PIECES);
    }
}
