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
use std::ops::Range;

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
    let name = |place: usize| match place {
        0 if e.is_incident() => format!("{}. Incident on {} ({})", e.title, e.service, e.hosts.join(", ")),
        _ => e.title.clone(),
    };
    let parts = parts(&e.body).into_iter().enumerate();
    parts.map(|(place, part)| format!("{}. {}", name(place), &e.body[part])).collect()
}

/// What each of those texts holds of the body, in their order.
pub fn parts(body: &str) -> Vec<Range<usize>> {
    let head = after(body, HEAD);
    let mut out = vec![Range { start: 0, end: head }];
    if head < body.len() {
        // the line the head breaks off in is repeated whole, unless it is a very long one
        let line = body[..head].rfind('\n').map(|i| i + 1).filter(|&i| i > after(body, HEAD / 2));
        let rest = line.unwrap_or_else(|| after(body, HEAD - OVERLAP));
        out.extend(pieces(&body[rest..]).into_iter().map(|p| rest + p.start..rest + p.end));
    }
    out
}

/// Where so many characters of `text` end, or where it ends itself.
fn after(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i)
}

fn pieces(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    // the piece so far, and how many characters it has
    let (mut cur, mut size) = (0..0, 0);
    for line in text.split_inclusive('\n') {
        let chars = line.chars().count();
        if size > 0 && size + chars > PIECE {
            out.push(cur.clone());
            (cur, size) = (cur.end..cur.end, 0);
        }
        cur.end += line.len();
        size += chars;
        while size > PIECE {
            let left = &text[cur.clone()];
            out.push(cur.start..cur.start + after(left, PIECE));
            cur.start += after(left, PIECE - OVERLAP);
            size -= PIECE - OVERLAP;
        }
        if line.trim().is_empty() && size >= PARAGRAPH {
            out.push(cur.clone());
            (cur, size) = (cur.end..cur.end, 0);
        }
    }
    out.push(cur);
    out.retain(|p| !text[p.clone()].trim().is_empty());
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
