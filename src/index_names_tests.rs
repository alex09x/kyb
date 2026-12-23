/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::super::rank::tests::{entry, index, others};
use super::*;
use crate::index::SearchOpts;

/// Whether the entry `key` answers the question by its words.
fn answers(index: &SearchIndex, question: &str, key: &str) -> bool {
    let hits = index.search("", &SearchOpts { limit: 100, ..Default::default() }).unwrap();
    let hit: Vec<Hit> = hits.into_iter().filter(|h| h.key == key).collect();
    let named = index.named(question, true, true).unwrap();
    index.answers(&index.asked_of(question, &[], &named, &named.apart), &[0.0], &hit, None).unwrap()[0]
}

/// An English base has no word of a question in another script, whatever it holds.
#[test]
fn words_of_another_script_say_nothing_in_an_english_base() {
    let mut all = others();
    all.push(entry("quarn", "The quarn relay", "Listens on 7001.".into()));
    let (index, _dir) = index(&all);
    assert!(answers(&index, "Какой порт у quarn relay в проде?", "quarn"));
    assert!(!answers(&index, "Какой порт у quarn relay в проде?", "other-3"));
    assert!(!answers(&index, "Какой порт у шлюза в проде?", "quarn"), "nothing left to judge by");
}

/// An identifier nobody wrote that way may still stand in a hit: joined, taken apart or
/// with a slip in it. Its parts far from each other are not it.
#[test]
fn an_identifier_in_another_spelling_is_held() {
    let mut all = others();
    all.push(entry("joined", "Ports", "The zorbaxrelay listens on 7001.".into()));
    all.push(entry("apart", "Ports of today", "The zorbax relay listens on 7001.".into()));
    all.push(entry("far", "Ports of old", "The zorbax was replaced by another relay.".into()));
    let (index, _dir) = index(&all);
    let hits = index.search("", &SearchOpts { limit: 100, ..Default::default() }).unwrap();
    for (question, holders) in [
        ("which port does zorbaxx_relay use", vec!["apart", "joined"]),
        ("which port does zorbax_relays2 use", vec![]),
    ] {
        let unknown = index.named(question, true, true).unwrap().unknown;
        assert_eq!(unknown.len(), 1, "{question}");
        let mut held: Vec<&str> = hits.iter().filter(|h| index.lacks(h, &unknown).is_empty()).map(|h| h.key.as_str()).collect();
        held.sort();
        assert_eq!(held, holders, "{question}");
    }
}

/// Where entries are in that script, all the words of the question count.
#[test]
fn words_of_another_script_count_where_the_base_has_some() {
    let mut all = others();
    all.push(entry("lamp", "Лампа в коридоре", "Как и весной, горит жёлтым.".into()));
    let (index, _dir) = index(&all);
    assert!(answers(&index, "какая лампа горит в коридоре", "lamp"));
    assert!(!answers(&index, "как испечь ржаной хлеб", "lamp"));
}

/// People leave the joints of a code out or put them in, drop the `v` of a version and shorten
/// a commit. The entry is found by it as it writes it.
#[test]
fn a_code_is_known_however_it_is_written() {
    let mut all = others();
    all.push(entry("part", "Spare parts", "The pump takes AX-3343-C, never AX-3344-C.".into()));
    all.push(entry("fault", "Faults of the pump", "It stops with E4009 when the valve sticks.".into()));
    all.push(entry("release", "Pump firmware", "Version 4.6.11 went out, built from 1d9f0f5a1e30553a.".into()));
    let (index, _dir) = index(&all);
    // with the rule off a name is known side by side as it is asked, or as one word
    for (asked, written, anyway) in [
        ("AX-3343-C", "ax 3343 c", true),
        ("ax3343c", "ax 3343 c", false),
        ("e4009", "e4009", true),
        ("E-4009", "e4009", true),
        ("4.6.11", "4 6 11", true),
        ("v4.6.11", "4 6 11", false),
        ("1d9f0f5", "1d9f0f5a1e30553a", false),
        ("1d9f0f5a1e30553a10663d", "1d9f0f5a1e30553a", false),
    ] {
        let question = format!("what is known about {asked}?");
        let named = index.named(&question, true, true).unwrap();
        let rows: Vec<String> = named.codes.iter().flat_map(|code| &code.rows).map(|row| row.join(" ")).collect();
        assert_eq!((rows, named.unknown.len()), (vec![written.to_string()], 0), "{asked}");
        for alone in [false, true] {
            let hits = index.search(&named.spelled(&question, alone), &SearchOpts { limit: 3, ..Default::default() }).unwrap();
            assert!(!hits.is_empty() && ["part", "fault", "release"].contains(&hits[0].key.as_str()), "{asked}");
        }
        let plain = index.named(&question, true, false).unwrap();
        assert_eq!((plain.codes.len(), plain.unknown.is_empty()), (0, anyway), "{asked}");
    }
    for asked in ["AX-3345-C", "E4010", "4.61.1", "1d9f0f6"] {
        let named = index.named(&format!("what is known about {asked}?"), true, true).unwrap();
        assert_eq!((named.codes.len(), named.unknown.len()), (0, 1), "{asked}");
    }
}

/// What the question demands of its words holds with the other spellings in it.
#[test]
fn another_spelling_stands_where_the_code_does() {
    let mut all = others();
    all.push(entry("part", "Spare parts", "The pump takes AX-3343-C.".into()));
    all.push(entry("shelf", "Shelves", "AX-3343-C is on the upper one.".into()));
    let (index, _dir) = index(&all);
    let spelled = |question: &str, alone: bool| index.named(question, true, true).unwrap().spelled(question, alone);
    let both = "pump AND (ax3343c \"ax 3343 c\")";
    assert_eq!(spelled("pump AND ax3343c", false), both);
    for (asked, own) in [
        ("\"ax3343c\" pump", "\"ax3343c\" pump"),
        ("is ax3343c in stock?", "is (ax3343c \"ax 3343 c\") in stock?"),
        ("ax3343c or no ax3343c", "(ax3343c \"ax 3343 c\") or no (ax3343c \"ax 3343 c\")"),
        ("the pump takes AX-3343-C.", "the pump takes AX-3343-C."),
    ] {
        assert_eq!(spelled(asked, false), own);
    }
    assert_eq!(spelled("AX-3343-C, please", true), "(AX-3343-C \"ax 3343 c\"^2.0), please");
    // a colon in a code is gone once the question is read (query_text.rs)
    let code = Code { text: "host-17:9310".into(), words: BTreeSet::new(), rows: vec![vec!["host".into(), "17".into(), "9310".into()]], rarity: 1.0 };
    let named = Named { codes: vec![code], ..Named::default() };
    for (question, own) in [("on host-17 9310", "host-17 9310"), ("on AND host-17-9310", "host-17-9310"), ("on host-17:9310", "host-17:9310")] {
        assert_eq!(named.spelled(question, false), question.replace(own, &format!("({own} \"host 17 9310\")")));
    }
    let found = |question: &str| -> Vec<String> {
        let hits = index.search(question, &SearchOpts { limit: 5, ..Default::default() }).unwrap();
        hits.into_iter().map(|h| h.key).collect()
    };
    assert_eq!(found(both), ["part"]);
    assert_eq!(found(&spelled("pump AND AX-3343-C", true)), ["part"]);
    assert_eq!(found(&spelled("spare shelves -pump", false)), ["shelf"]);
    assert!(found(&spelled("spare shelves -ax3343c", false)).is_empty(), "both have it");
}

/// Of many commits with the same beginning it names none.
#[test]
fn a_beginning_of_many_commits_is_no_code() {
    let mut all = others();
    all.push(entry("few", "Builds", "Built from 1d9f0f5a1 and 1d9f0f5b2.".into()));
    all.push(entry("many", "Older builds", "From 2c8e0f5a1, 2c8e0f5b2, 2c8e0f5c3 and 2c8e0f5d4.".into()));
    all.push(entry("board", "Boards", "The panel is 3d7f0f5xq.".into()));
    let (index, _dir) = index(&all);
    let codes = |question: &str| index.named(question, true, true).unwrap().codes.len();
    assert_eq!((codes("what was built from 1d9f0f5"), codes("what was built from 2c8e0f5")), (1, 0));
    assert_eq!(codes("what was built from 3d7f0f5"), 0, "that is no commit");
}
