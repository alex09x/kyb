/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What a search does beyond that of 0.10.11, each part on a switch of its own.
//!
//! `KYB_FEATURES` names the parts a server has on, `none` for the search of 0.10.11.
//! `features` in a request says the same for that request, so two ways of answering are
//! compared on one base, one part at a time.

use crate::asking;
use anyhow::{bail, Result};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Features {
    /// Hits are ordered by how strong their match is (fusion.rs), not by their places in
    /// the lists by words and by meaning.
    pub strength: bool,
    /// An entry another one took the place of leaves the answers about the present
    /// (supersede.rs).
    pub supersedes: bool,
    /// A hit is no answer when the question names something no entry has (names.rs), and
    /// the reply says whether it holds an answer, something near it or nothing (verdict.rs).
    pub unknown: bool,
    /// A code the question names and the base has weighs more than other words, and is found
    /// however it is written (codes.rs). A search by words alone stays as it is.
    pub codes: bool,
    /// Beside the hits the reply says what they said at the time a question asks about: on a
    /// day, before a change, while something changed (when.rs, then.rs).
    pub then: bool,
    /// The first hits are read together with the question and put in order by that, on a
    /// server with a model for it (rerank.rs).
    pub rerank: bool,
    /// Beside the hits the reply tells the entries that the first of them lead to, by a link
    /// or a name, when those say what the hits leave open (chains.rs).
    pub chains: bool,
    /// Marks in a question are punctuation, and only what is written as a query is read as one
    /// (query_text.rs).
    pub plain: bool,
    /// A question in another language than English is read by a model that knows it, and the
    /// reply says so on a server without one (meaning.rs).
    pub languages: bool,
}

type Switch = (&'static str, fn(&mut Features) -> &mut bool);
const SWITCHES: [Switch; 9] = [
    ("strength", |f| &mut f.strength),
    ("supersedes", |f| &mut f.supersedes),
    ("unknown", |f| &mut f.unknown),
    ("codes", |f| &mut f.codes),
    ("then", |f| &mut f.then),
    ("rerank", |f| &mut f.rerank),
    ("chains", |f| &mut f.chains),
    ("plain", |f| &mut f.plain),
    ("languages", |f| &mut f.languages),
];

impl Default for Features {
    /// What a server does when nobody says otherwise.
    fn default() -> Features {
        Features { strength: true, supersedes: true, unknown: true, codes: true, then: true, rerank: true, chains: true, plain: true, languages: true }
    }
}

impl Features {
    const NONE: Features =
        Features { strength: false, supersedes: false, unknown: false, codes: false, then: false, rerank: false, chains: false, plain: false, languages: false };

    pub fn from_env() -> Result<Features> {
        let named = std::env::var("KYB_FEATURES").unwrap_or_default();
        Ok(Self::parse(&named)?.unwrap_or_default())
    }

    /// The parts of a text by which hits are measured besides the whole of it (asking.rs).
    pub fn parts(self, text: &str) -> Vec<&str> {
        if self.strength { asking::parts(text) } else { vec![] }
    }

    /// The parts that are on.
    pub fn names(mut self) -> Vec<&'static str> {
        SWITCHES.iter().filter(|(_, switch)| *switch(&mut self)).map(|(name, _)| *name).collect()
    }

    /// The parts `raw` names, comma-separated; None when it is blank.
    pub fn parse(raw: &str) -> Result<Option<Features>> {
        let mut out = Self::NONE;
        let names: Vec<&str> = raw.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
        for name in &names {
            match SWITCHES.iter().find(|(known, _)| known == name) {
                Some((_, switch)) => *switch(&mut out) = true,
                None if names == ["none"] => {}
                None => {
                    let known: Vec<&str> = SWITCHES.iter().map(|(n, _)| *n).collect();
                    bail!("features: none, or some of {}, got '{name}'", known.join(","))
                }
            }
        }
        Ok((!names.is_empty()).then_some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_named_parts_are_on() {
        assert_eq!(Features::parse("none").unwrap(), Some(Features::NONE));
        assert_eq!(Features::parse(" strength, ").unwrap(), Some(Features { strength: true, ..Features::NONE }));
        assert_eq!(Features::parse("codes,strength").unwrap().unwrap().names(), ["strength", "codes"]);
        assert_eq!(Features::parse("").unwrap(), None, "says nothing, so the default stays");
        for wrong in ["strenth", "none,strength"] {
            let told = Features::parse(wrong).unwrap_err().to_string();
            assert!(told.contains("strength"), "the names there are: {told}");
        }
    }
}
