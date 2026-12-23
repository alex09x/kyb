/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What the query parser of the index is given for a question.
//!
//! [`safe`] stands before it and bounds the work that one question can ask of it.

use std::sync::OnceLock;

/// A text with more opening brackets or more NOT than this is no query. Their number bounds the
/// depth, wherever a quotation ends.
const GROUPS: usize = 10;
const DENIALS: usize = 50;
/// So many words of a question are read.
const WORDS: usize = 1000;

/// `question` within the bounds of what the parser is given.
pub fn safe(question: &str) -> String {
    static WEIGHT: OnceLock<regex::Regex> = OnceLock::new();
    static DENIAL: OnceLock<regex::Regex> = OnceLock::new();
    let pattern = |raw: &str| regex::Regex::new(raw).expect("a pattern of the query parser");
    // these four are white space to the parser, any other kind becomes a space
    let known = |c: char| !c.is_whitespace() || matches!(c, ' ' | '\t' | '\r' | '\n');
    let mut out: String = first_words(question).chars().map(|c| if known(c) { c } else { ' ' }).collect();
    // a weight is left out where brackets follow a field name. Where those end only the parser can
    // tell, so none stays
    if out.match_indices(':').any(|(at, _)| out[at + 1..].trim_start().starts_with('(')) {
        out = WEIGHT.get_or_init(|| pattern(r"\^[0-9.]*")).replace_all(&out, " ").into_owned();
    }
    if out.matches('(').count() > GROUPS {
        out = out.replace(['(', ')'], " ");
    }
    let denial = DENIAL.get_or_init(|| pattern(r"\bNOT\b"));
    if denial.find_iter(&out).count() > DENIALS {
        out = denial.replace_all(&out, " ").into_owned();
    }
    out
}

/// `question` up to the last word that is read.
fn first_words(question: &str) -> &str {
    let starts = |(at, c): &(usize, char)| c.is_alphanumeric() && !question[..*at].ends_with(char::is_alphanumeric);
    question.char_indices().filter(starts).nth(WORDS).map_or(question, |(at, _)| &question[..at])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_stays_within_its_bounds() {
        for same in ["", "relay^2 AND (port -staging)", "a: b (c^2)", "NOT NOT a", "\"a b\"~2", "((a) (b))"] {
            assert_eq!(safe(same), same);
        }
        assert_eq!(safe("a: (b^2.5 c)"), "a: (b  c)");
        assert_eq!(safe("a\u{a0}b\u{2003}c\u{b}d"), "a b c d");
        assert_eq!(safe(&"a,b ".repeat(WORDS)), "a,b ".repeat(WORDS / 2));
        // a bracket in quotes closes nothing, and only the parser knows where quotes end
        for (many, most) in [("(", GROUPS), ("(\")\" ", GROUPS), ("a:(", GROUPS), ("NOT ", DENIALS)] {
            let few = many.repeat(most) + "relay";
            assert_eq!(safe(&few), few);
            let read = safe(&(many.repeat(most + 1) + "relay"));
            assert!(read.ends_with("relay") && !read.contains('(') && !read.contains("NOT"), "{read}");
        }
    }
}
