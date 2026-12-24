/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::*;
use crate::index::SearchOpts;
use crate::model::Entry;

pub(in crate::index) fn entry(key: &str, title: &str, body: String) -> Entry {
    Entry { key: key.into(), title: title.into(), body, kind: "knowledge".into(), tags: vec!["infra".into()], ..Default::default() }
}

pub(in crate::index) fn index(entries: &[Entry]) -> (SearchIndex, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open_or_create(dir.path()).unwrap();
    let mut writer = index.index.writer(50_000_000).unwrap();
    for (i, e) in entries.iter().enumerate() {
        index.upsert_head(&mut writer, e, &format!("{i:040x}"), i as i64).unwrap();
        if i % 7 == 6 {
            // several segments: the places are read from each
            index.commit_and_reload(&mut writer).unwrap();
        }
    }
    index.commit_and_reload(&mut writer).unwrap();
    (index, dir)
}

fn held(index: &SearchIndex, question: &str) -> HashMap<String, Held> {
    let opts = SearchOpts { limit: 100, ..Default::default() };
    let hits = index.search("", &opts).unwrap();
    index.together(&index.asked(question), hits.iter(), 25).unwrap()
}

fn together(index: &SearchIndex, question: &str) -> HashMap<String, f64> {
    held(index, question).into_iter().map(|(key, held)| (key, held.shares[0])).collect()
}

/// Thirty entries that share no word with the questions below.
pub(in crate::index) fn others() -> Vec<Entry> {
    (0..30).map(|i| entry(&format!("other-{i}"), &format!("Entry number {i}"), format!("Plain text {i}."))).collect()
}

#[test]
fn words_count_only_where_they_stand_together() {
    let far = format!("The quarn relay moved. {} Its lamp is amber.", "Nothing else to say. ".repeat(20));
    let mut all = others();
    all.push(entry("near", "Notes", "Nothing here.\n\nThe quarn relay has an amber lamp.".into()));
    all.push(entry("far", "Notes", far));
    all.push(entry("named", "The quarn relay", "Its lamp is amber.".into()));
    all.push(entry("apart", "Notes", "The quarn relay moved.".into()));
    all.last_mut().unwrap().resolution = "The lamp is amber.".into();
    let (index, _dir) = index(&all);
    let share = together(&index, "What lamp does the quarn relay have, amber?");
    assert_eq!(share["near"], 1.0, "{share:?}");
    assert_eq!(share["named"], 1.0, "the headline counts wherever the rest stands");
    assert!(share["far"] < 0.8 && share["apart"] < 0.8, "{share:?}");
    assert_eq!(share["other-3"], 0.0);
}

/// The place is where most of them stand, in whichever text and however far down.
#[test]
fn the_place_of_the_words_is_told() {
    let mut all = others();
    all.push(entry("far", "Notes", format!("A quarn. {} Then the quarn relay got a lamp.", "Nothing else to say. ".repeat(50))));
    all.push(entry("solved", "Notes", "The quarn broke.".into()));
    all.last_mut().unwrap().resolution = "We gave the quarn relay a lamp.".into();
    all.push(entry("named", "The quarn relay lamp", "Amber.".into()));
    let (index, _dir) = index(&all);
    let held = held(&index, "quarn relay lamp");
    let place = |key: &str| {
        assert_eq!(held[key].shares, [1.0], "{key}");
        held[key].at.map(|at| (at.text, at.word))
    };
    assert_eq!(place("far"), Some((0, 2 + 200 + 2)));
    assert_eq!(place("solved"), Some((1, 3)));
    assert_eq!(place("named"), None, "what names it is always read");
    assert!(held["far"].at.unwrap().sure());

    let asked = index.asked("quarn relay lamp");
    assert_eq!(index.place_in(&asked, "Up there: the old Quarn relay's lamps.", 25), Some(4));
    assert_eq!(index.place_in(&asked, "Plain text.", 25), None);
}

/// One stray word of a question is a place, but no sure one.
#[test]
fn a_stray_word_is_no_sure_place() {
    let mut all = others();
    all.push(entry("stray", "The quarn relay", "It has a lamp.".into()));
    let (index, _dir) = index(&all);
    let held = &held(&index, "Which vost lamp does the quarn relay have in the tarp room?")["stray"];
    assert!(held.shares[0] >= WORDS, "the headline counts: {held:?}");
    assert!(!held.at.unwrap().sure(), "but it is no place to read: {held:?}");
}

/// A word said twice counts once, and an entry without a version of its own is passed over.
#[test]
fn a_repeated_word_counts_once() {
    let mut all = others();
    all.push(entry("twice", "Notes", "quarn quarn quarn relay relay".into()));
    all.push(entry("once", "Notes", "quarn relay".into()));
    let (index, _dir) = index(&all);
    let share = together(&index, "quarn relay lamp");
    assert_eq!(share["twice"], share["once"], "{share:?}");
    assert!(share["once"] > 0.5 && share["once"] < 1.0, "{share:?}");
    assert!(together(&index, "what is it").is_empty(), "nothing to go by");
}

/// The words of the request around a question do not take from what the question names.
#[test]
fn a_request_around_the_question_changes_little() {
    let mut all = others();
    all.push(entry("lamp", "Notes", "The quarn relay by the vost bridge has an amber lamp.".into()));
    let (index, _dir) = index(&all);
    let question = "Which lamp does the quarn relay by the vost bridge have?";
    let wrapped = format!("Please look carefully through everything we saved earlier, compare what several people wrote, and tell me briefly: {question}");
    assert_eq!(together(&index, question)["lamp"], 1.0);
    let share = together(&index, &wrapped)["lamp"];
    assert!(share > 0.9, "sixteen words that name nothing against five that do: {share}");
}

/// Behind "Based on the team archive," an entry is measured by the question itself as well.
#[test]
fn a_part_of_the_text_is_measured_on_its_own() {
    let mut all = others();
    all.push(entry("lamp", "Notes", "The quarn relay has an amber lamp.".into()));
    all.push(entry("spread", "Notes", format!("The team archive holds quarn papers. {} The quarn relay has an amber lamp.", "Nothing else to say. ".repeat(20))));
    let (index, _dir) = index(&all);
    let question = "which amber lamp does the quarn relay have?";
    let held = held(&index, &format!("Based on the vost team archive, {question}"));
    let shares = &held["lamp"].shares;
    assert!(shares[0] < 0.8 && shares[1] == 1.0, "{shares:?}");
    // the words of the part stand elsewhere than most of those around it
    assert_eq!(held["spread"].shares[1], 1.0, "{:?}", held["spread"]);
    assert_eq!(held["spread"].at.map(|at| at.word), Some(6 + 80 + 1), "and that is the place to read");
    assert_eq!(held["other-3"].shares, [0.0, 0.0]);
    assert_eq!(self::held(&index, question)["lamp"].shares, [1.0], "a question alone has no parts");
}

/// "Thanks a lot!" is a sentence of its own, but no question an entry could answer.
#[test]
fn a_part_of_few_words_is_no_question() {
    let mut all = others();
    all.push(entry("thanks", "Notes", "Thanks, vost.".into()));
    let (index, _dir) = index(&all);
    let hits = index.search("", &SearchOpts { limit: 100, ..Default::default() }).unwrap();
    let asked = index.asked("The quarn relay lost its amber lamp near the tarp bridge. Thanks, vost!");
    let shares = &index.together(&asked, hits.iter(), 25).unwrap()["thanks"].shares;
    assert!(shares.iter().all(|share| *share < 1.0), "{shares:?}");
}

/// What holds enough of the question behind the words around it can be its answer, but text
/// that nobody asked for has to fit all of what is said.
#[test]
fn an_answer_to_a_part_is_an_answer() {
    let mut all = others();
    all.push(entry("lamp", "Notes", "The relay has a lamp.".into()));
    let (index, _dir) = index(&all);
    let hit = index.get_live("lamp", &SearchOpts::default()).unwrap().unwrap();
    let asked = index.asked("Going by the vost archive the tarp team keeps on amber paper, which lamp does the quarn relay have?");
    let hits = [hit];
    assert_eq!(index.answers(&asked, &[0.0], &hits, None).unwrap(), [true]);
    assert_eq!(index.on_topic(&asked, &hits, None).unwrap(), [false]);
}

/// An entry on paying suppliers shares more words with the question than the one that has the
/// invoice it asks about.
#[test]
fn a_code_outweighs_the_words_around_it() {
    let mut all = others();
    all.push(entry("ledger", "Ledger", "INV-00595 waits for the quarn bridge.".into()));
    all.push(entry("joined", "Ledger", "Settled: inv00595.".into()));
    all.push(entry("other", "Ledger", "INV-00596 waits for the quarn bridge.".into()));
    all.push(entry("talk", "Suppliers", "We pay what was approved.".into()));
    let (index, _dir) = index(&all);
    let hits = index.search("", &SearchOpts { limit: 100, ..Default::default() }).unwrap();
    let question = "When do we pay INV-00595, and was it approved?";
    let share = |codes: bool| {
        let named = index.named(question, false, codes).unwrap();
        let held = index.together(&index.asked_of(question, &[], &named, &named.apart), hits.iter(), 25).unwrap();
        held.into_iter().map(|(key, held)| (key, (held.shares[0], held.at))).collect::<HashMap<_, _>>()
    };
    let (plain, weighed) = (share(false), share(true));
    assert!(plain["talk"].0 > plain["ledger"].0 && plain["joined"].0 == 0.0, "{plain:?}");
    assert!(weighed["ledger"].0 > weighed["talk"].0, "{weighed:?}");
    assert_eq!(weighed["ledger"].0, weighed["joined"].0, "however it is written");
    assert!(weighed["other"].0 < weighed["talk"].0, "another number is another invoice: {weighed:?}");
    assert_eq!(weighed["joined"].1.map(|at| at.word), Some(1));
}
