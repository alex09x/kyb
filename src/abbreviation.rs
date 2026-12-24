/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! An abbreviation that the question itself explains: "coronary artery bypass graft (CABG)".
//!
//! An entry that writes the words out has what is asked about, though the abbreviation stands
//! nowhere in the base. Reading the entry for the words instead, without the question saying so,
//! took "increasing the pressure of" for IPO, so only the question's own word counts.

use std::ops::Range;

/// "National Institutes of Health (NIH)" passes over them, and "Department of Energy (DOE)" does not.
const SMALL: [&str; 14] = ["of", "the", "and", "for", "in", "to", "on", "a", "an", "by", "with", "or", "at", "from"];

/// Whether the abbreviation at `at` stands in brackets right after the words whose first letters
/// it is made of, or right before them.
pub fn explained(question: &str, at: Range<usize>) -> bool {
    let name = &question[at.clone()];
    // "modulating agents (EMAs)"
    let short = name.strip_suffix('s').filter(|short| short.len() > 2).unwrap_or(name);
    if short.len() < 2 || !short.bytes().all(|b| b.is_ascii_uppercase()) {
        return false;
    }
    let letters = short.to_ascii_lowercase();
    let (before, after) = (question[..at.start].trim_end(), question[at.end..].trim_start());
    if let (Some(before), true) = (before.strip_suffix('('), after.starts_with(')')) {
        let words = words(before);
        return (0..words.len()).any(|from| spell(&words[from..], &letters));
    }
    let Some((inside, _)) = after.strip_prefix('(').and_then(|after| after.split_once(')')) else { return false };
    let words = words(inside);
    (1..=words.len()).any(|to| spell(&words[..to], &letters))
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Whether the first letters of `words`, all of them in a row, are `letters`.
fn spell(words: &[String], letters: &str) -> bool {
    let mut left = letters.chars().peekable();
    for (nth, word) in words.iter().enumerate() {
        match left.peek() {
            Some(letter) if word.starts_with(*letter) => _ = left.next(),
            _ if nth > 0 && nth + 1 < words.len() && SMALL.contains(&word.as_str()) => {}
            _ => return false,
        }
    }
    left.peek().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("is CRP a risk after coronary artery bypass graft (CABG) surgery", "CABG", true)]
    #[case("which epigenetic modulating agents (EMAs) are there", "EMAs", true)]
    #[case("who runs the National Institutes of Health (NIH) mirror", "NIH", true)]
    #[case("who runs the Department of Energy (DOE) mirror", "DOE", true)]
    #[case("what does CABG (coronary artery bypass graft) need", "CABG", true)]
    #[case("what does CABG (coronary artery bypass graft surgery) need", "CABG", true)]
    #[case("Schimmelpenning-Feuerstein-Mims syndrome ( SFMS )", "SFMS", true)]
    // a name beside the thing is one of many
    #[case("which port does the staging host (QLMX) use", "QLMX", false)]
    #[case("which port does the billing relay (ZORB) use", "ZORB", false)]
    #[case("which port does the billing relay (BR2) use", "BR2", false)]
    #[case("which port does the billing relay (host) use", "host", false)]
    #[case("the relay of billing (RB", "RB", false)]
    #[case("the relay of billing, RB", "RB", false)]
    #[case("the relay of the (RO) billing", "RO", false)]
    #[case("(RB) the relay of billing", "RB", false)]
    #[case("RB () billing", "RB", false)]
    fn only_the_words_beside_it_explain_an_abbreviation(#[case] question: &str, #[case] name: &str, #[case] told: bool) {
        let from = question.find(name).unwrap();
        assert_eq!(explained(question, from..from + name.len()), told, "{question}");
    }
}
