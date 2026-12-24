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
use crate::model::Entry;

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

/// Entries that share the common words of a question can fill the list. The one that has the
/// code it names comes after them, unless the question or a filter leaves it out.
#[test]
fn an_entry_with_the_code_follows_those_with_the_other_words() {
    let mut all = others();
    all.extend((0..30).map(|i| entry(&format!("talk-{i}"), "What the compiler means", format!("Pumps and lamps, part {i}."))));
    let long = "Nothing else to say about it here. ".repeat(40);
    for says in ["printed", "prints"] {
        all.push(entry("fault", "A valve was left open", format!("The pump {says} AX-4009-C. {long}")));
    }
    all.push(entry("joined", "Old faults", format!("The pump printed ax4009c. {long}")));
    for says in ["AX-4009-C.", "Pumps."] {
        all.push(entry("talk-of-old", "What the compiler means", says.into()));
    }
    let (index, _dir) = index(&all);
    let keys = |question: &str, tag: &str| -> Vec<String> {
        let named = index.named(question, true, true).unwrap();
        let tags = Some(tag).filter(|t| !t.is_empty()).map(str::to_string).into_iter().collect();
        let hits = index.search_named(question, &named, false, &SearchOpts { limit: 24, tags, ..Default::default() }).unwrap();
        hits.into_iter().map(|h| h.key).collect()
    };
    let asked = "what does the compiler mean by AX-4009-C";
    let plain = index.search(asked, &SearchOpts { limit: 24, ..Default::default() }).unwrap();
    assert!(plain.len() == 24 && plain.iter().all(|h| h.key.starts_with("talk-")), "too few places for all that match");
    let found = keys(asked, "infra");
    assert_eq!(found[..24], plain.iter().map(|h| h.key.clone()).collect::<Vec<_>>(), "the list itself stays");
    assert_eq!(BTreeSet::from(["fault".to_string(), "joined".into()]), found[24..].iter().cloned().collect());
    assert_eq!(keys("what does the compiler mean by AX-4009-C -valve", "")[24..], ["joined"], "the question leaves the other out");
    assert!(keys(asked, "home").is_empty());
    let versions = SearchOpts { limit: 24, history: true, ..Default::default() };
    let hits = index.search_named(asked, &index.named(asked, true, true).unwrap(), false, &versions).unwrap();
    assert_eq!(hits[24..].iter().filter(|h| h.key == "fault").count(), 2, "a version is a hit of its own");
    let window = SearchOpts { limit: 24, changed_between: Some((0, i64::MAX / 2)), ..Default::default() };
    let hits = index.search_named(asked, &index.named(asked, true, true).unwrap(), false, &window).unwrap();
    let once: BTreeSet<&str> = hits.iter().map(|h| h.key.as_str()).collect();
    assert!(once.contains("talk-of-old") && once.len() == hits.len(), "of an entry that lost the code a window has one version");
}

/// Entries that mention a code may write it in another way than the one it belongs to.
#[test]
fn a_code_written_in_two_ways_is_one_code() {
    let mut all = others();
    all.push(entry("own", "Messages", "RFC 2616: the text of a request.".into()));
    all.push(entry("later", "Later messages", "Obsoletes RFC2616 in three parts.".into()));
    all.push(entry("old", "Pump firmware", "Version 4.6.11 leaks.".into()));
    all.push(entry("tag", "Pump releases", "The tag is v4.6.11.".into()));
    let of_two = |all: &[Entry]| index(all).0.named("is rfc2616 still valid", true, true).unwrap().codes[0].rarity;
    let mut both = all.clone();
    both[others().len()].body += " Others write RFC2616.";
    assert_eq!(of_two(&both), of_two(&all), "an entry that has both is one entry");
    // one has it in its headline: two entries all the same, as when both have it in the text
    let beside = |title: &str, body: &str| {
        let more = [entry("one", "Valves", "AX-7001-K sticks.".into()), entry("two", title, body.into())];
        index(&[others(), more.to_vec()].concat()).0.named("where is ax-7001-k", true, true).unwrap().codes[0].rarity
    };
    assert_eq!(beside("The valve AX-7001-K", "It sticks."), beside("The other valve", "AX-7001-K sticks."));
    let (index, _dir) = index(&all);
    for (question, holders) in [("is rfc2616 still valid", ["later", "own"]), ("what is wrong with v4.6.11", ["old", "tag"]), ("what is wrong with 4.6.11", ["old", "tag"])] {
        let named = index.named(question, true, true).unwrap();
        let hits = index.search_named(question, &named, false, &SearchOpts { limit: 2, ..Default::default() }).unwrap();
        let found: BTreeSet<&str> = hits.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(found, holders.into(), "{question}");
        let held = index.together(&index.asked_of(question, &[], &named, &named.apart), hits.iter(), 25).unwrap();
        assert_eq!(held[holders[0]].shares[0], held[holders[1]].shares[0], "{question}");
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
    assert_eq!(spelled("AX-3343-C, please", true), format!("(AX-3343-C \"ax 3343 c\"^{ALONE:.1}), please"));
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
