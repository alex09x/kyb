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
//! entry, and a question about anything further down has words alone to go by. The rest
//! of the body is therefore cut into pieces, each under the title, and an entry is as
//! close to a question as its closest piece.

use crate::model::Entry;

/// Characters of body in the head, the first piece.
const HEAD: usize = 1200;
/// The most characters of body in a later piece.
const PIECE: usize = 900;
/// A later piece ends at the first blank line once it holds this much. A vector averages
/// what its text says, so a paragraph beside unrelated ones is lost in them: of 45 questions
/// to handbooks of unrelated notes, cutting here found 41 in the first five and cutting
/// blindly every 900 characters 28, for a third more vectors on a base of real notes.
const PARAGRAPH: usize = 200;
/// Repeated from the piece before where a long run of text is cut in the middle.
const OVERLAP: usize = 100;

/// The texts to embed, never empty. The first is the head: the headline and the start of
/// the body, where an entry states what it is about. Incidents also carry their service
/// and hosts there, the words people will ask by.
pub fn of(e: &Entry) -> Vec<String> {
    let at = |chars: usize| {
        e.body
            .char_indices()
            .nth(chars)
            .map_or(e.body.len(), |(i, _)| i)
    };
    let head = &e.body[..at(HEAD)];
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
    if head.len() < e.body.len() {
        // the line the head breaks off in is repeated whole, unless it is a very long one
        let line = head
            .rfind('\n')
            .map(|i| i + 1)
            .filter(|&i| i > at(HEAD / 2));
        let rest = &e.body[line.unwrap_or_else(|| at(HEAD - OVERLAP))..];
        out.extend(pieces(rest).iter().map(|p| format!("{}. {p}", e.title)));
    }
    out
}

fn pieces(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur: Vec<char> = vec![];
    for line in text.split_inclusive('\n') {
        let line: Vec<char> = line.chars().collect();
        if !cur.is_empty() && cur.len() + line.len() > PIECE {
            out.push(std::mem::take(&mut cur));
        }
        let blank = line.iter().all(|c| c.is_whitespace());
        cur.extend(line);
        while cur.len() > PIECE {
            let rest = cur.split_off(PIECE - OVERLAP);
            cur.extend(&rest[..OVERLAP]);
            out.push(std::mem::replace(&mut cur, rest));
        }
        if blank && cur.len() >= PARAGRAPH {
            out.push(std::mem::take(&mut cur));
        }
    }
    out.push(cur);
    out.iter()
        .map(|p| p.iter().collect::<String>())
        .filter(|p| !p.trim().is_empty())
        .collect()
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

    /// Every word is whole in some piece whatever the text looks like, no piece is too
    /// long for the model, and a multi-byte character on a border does not panic.
    #[test]
    fn a_long_entry_is_covered() {
        for (every, gap) in [(usize::MAX, ""), (7, "\n"), (40, "\n\n"), (300, "\n")] {
            let mut body = String::new();
            for i in 1..3000 {
                body.push_str(&format!("é{i:04} "));
                if i % every == 0 {
                    body.push_str(gap);
                }
            }
            let pieces = of(&entry(body.clone()));
            for (i, p) in pieces.iter().enumerate() {
                let part = p.strip_prefix("Title. ").unwrap();
                assert!(part.chars().count() <= if i == 0 { HEAD } else { PIECE });
            }
            for word in body.split_whitespace() {
                assert!(
                    pieces.iter().any(|p| p.contains(word)),
                    "{word} is lost, every {every}"
                );
            }
        }
    }

    /// The last note of a diary gets a vector of its own, not one shared with its neighbours.
    #[test]
    fn a_paragraph_is_a_piece_of_its_own() {
        let note = |i: usize| format!("Note {i}. {}\n\n", "Some sentence of it. ".repeat(12));
        let body: String = (0..20).map(note).collect();
        let pieces = of(&entry(body));
        assert_eq!(
            pieces.last().unwrap().trim(),
            format!("Title. {}", note(19)).trim()
        );
        assert!(pieces[2..].iter().all(|p| p.matches("Note ").count() == 1));
    }
}
