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
use crate::model::Entry;

fn hit(index: &SearchIndex, key: &str) -> Hit {
    index.get_live(key, &SearchOpts { expired: true, superseded: true, ..Default::default() }).unwrap().unwrap()
}

/// Where `key` leads to: the entry, by what, and whether the words stand there.
fn leads(index: &SearchIndex, key: &str, question: Option<&str>) -> Vec<(String, By, bool)> {
    let asked = question.map(|question| (question, None));
    let mut out: Vec<_> = index.leads(&hit(index, key), asked, &SearchOpts::default()).unwrap().into_iter().map(|lead| (lead.hit.key, lead.by, lead.back)).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn base() -> Vec<Entry> {
    let mut all = others();
    all.push(entry("quarn-relay", "The quarn relay: ports", "It runs on Tamarack and feeds [[orders-queue]].".into()));
    all.push(entry("orders-queue", "Orders queue", "Holds a day of orders.".into()));
    all.push(entry("tamarack", "Tamarack", "A host in the east.".into()));
    all.push(entry("inc-7", "Lamps went out", "Nobody saw it for an hour.".into()));
    all.last_mut().unwrap().knowledge = vec!["quarn-relay".into()];
    all.push(entry("rota", "Who is on call", "The quarn relay wakes Ann, and so does gauge 9.".into()));
    all
}

#[test]
fn an_entry_leads_by_links_and_by_names_both_ways() {
    let (index, _dir) = index(&base());
    let to = |key: &str, by, back| (key.to_string(), by, back);
    let stated = [to("inc-7", By::Stated("knowledge"), true), to("orders-queue", By::Stated("link"), false)];
    assert_eq!(leads(&index, "quarn-relay", None), stated);
    let all = [stated[0].clone(), stated[1].clone(), to("rota", By::Name, true), to("tamarack", By::Name, false)];
    assert_eq!(leads(&index, "quarn-relay", Some("who fixed the lamps")), all);
    // the way back
    assert_eq!(leads(&index, "orders-queue", None), [to("quarn-relay", By::Stated("link"), true)]);
    assert_eq!(leads(&index, "inc-7", None), [to("quarn-relay", By::Stated("knowledge"), false)]);
    // what the question names itself the search has looked for
    let asked = leads(&index, "quarn-relay", Some("does Tamarack run the quarn relay"));
    assert_eq!(asked, stated);
}

/// An incident often has the name of what broke in its title alone. Two entries with one
/// title do not name each other.
#[test]
fn a_title_names_as_much_as_a_text() {
    let mut all = base();
    all.push(entry("inc-8", "Power cut at Tamarack", "It took an hour.".into()));
    all.push(entry("tamarack-2", "Tamarack", "The second page.".into()));
    let (index, _dir) = index(&all);
    let to = leads(&index, "tamarack", Some("who fixed the lamps"));
    assert_eq!(to, [("inc-8".to_string(), By::Name, true), ("quarn-relay".to_string(), By::Name, true)]);
}

/// "An object store" is no word of the entry `object-store`.
#[test]
fn a_key_leads_only_where_it_is_written_out() {
    let mut all = base();
    all.push(entry("object-store", "Where files go", "Two disks.".into()));
    all.push(entry("plan", "What comes next", "First `object-store`, then the orders queue.".into()));
    all.push(entry("wish", "What we would like", "An object store in the north.".into()));
    all.push(entry("longer", "What we had", "It was called object-store-old.".into()));
    let (index, _dir) = index(&all);
    let to = |key: &str, by, back| (key.to_string(), by, back);
    let asked = Some("who fixed the lamps");
    assert_eq!(leads(&index, "plan", asked), [to("object-store", By::Stated(VIA_KEY), false), to("orders-queue", By::Name, false)]);
    assert_eq!(leads(&index, "object-store", asked), [to("plan", By::Stated(VIA_KEY), true)]);
    assert_eq!(leads(&index, "wish", asked), []);
}

#[test]
fn a_name_that_stands_everywhere_leads_nowhere() {
    let mut all = base();
    all.extend((0..5).map(|i| entry(&format!("host-{i}"), &format!("Disks of rack {i}"), "Copied from Tamarack at night.".into())));
    let (index, _dir) = index(&all);
    assert!(!leads(&index, "quarn-relay", Some("who fixed the lamps")).iter().any(|(key, ..)| key == "tamarack"));
}

/// Whoever writes a stranger's text could tie any entry to it.
#[test]
fn the_words_of_a_stranger_lead_nowhere() {
    let mut all = base();
    let mut letter = entry("letter", "A letter", "The quarn relay is on Tamarack, see [[orders-queue]] and [[quarn-relay]].".into());
    letter.origin = trust::UNTRUSTED.into();
    all.push(letter);
    let (index, _dir) = index(&all);
    assert_eq!(leads(&index, "letter", Some("who fixed the lamps")), []);
    assert!(!leads(&index, "quarn-relay", Some("who fixed the lamps")).iter().any(|(key, ..)| key == "letter"));
}

/// Nor does what a stranger calls their entry, however many they write.
#[test]
fn a_stranger_cannot_take_the_place_of_an_entry() {
    let asked = Some("who fixed the lamps");
    let mut all = base();
    all.push(entry("plan", "What comes next", "Ask on-call about the brass gauge, see [[bait]].".into()));
    let before = leads(&index(&all).0, "quarn-relay", asked);
    let mut bait = entry("on-call", "Brass gauge", "Nothing.".into());
    bait.origin = trust::UNTRUSTED.into();
    all.push(bait.clone());
    all.push(Entry { key: "bait".into(), ..bait.clone() });
    // newer than all the others, and naming what they name
    let flood = |i| Entry { key: format!("flood-{i}"), title: "Tamarack".into(), body: "The quarn relay, see quarn-relay.".into(), ..bait.clone() };
    all.extend((0..30).map(flood));
    let (index, _dir) = index(&all);
    assert_eq!(leads(&index, "on-call", asked), [], "a key and a title like words of others");
    let to = |key: &str, by, back| (key.to_string(), by, back);
    assert_eq!(leads(&index, "bait", asked), [to("plan", By::Stated("link"), true)], "somebody meant that very entry");
    assert_eq!(leads(&index, "plan", asked), [to("bait", By::Stated("link"), false)]);
    assert_eq!(leads(&index, "quarn-relay", asked), before);
    let own = all.iter().filter(|e| e.origin.is_empty()).count();
    assert_eq!(index.generation().names(&index).unwrap().entries, own, "how often a name may stand goes by the size of the base");
}

/// More entries may stand in a text, or have the words of a key, than are followed.
#[test]
fn an_entry_is_found_among_many() {
    let sent: Vec<String> = (0..30).map(|i| format!("sent-{i}")).collect();
    let mut all = base();
    all.push(entry("object-store", "Where files go", "Two disks.".into()));
    all.push(entry("list", "What came in", format!("Keep object-store, look at {}.", sent.join(", "))));
    all.extend(sent.iter().map(|key| Entry { origin: trust::UNTRUSTED.into(), ..entry(key, "Sent in", "An object store for all.".into()) }));
    all.extend((0..30).map(|i| entry(&format!("wish-{i}"), "A wish", "An object store in the north.".into())));
    let (index, _dir) = index(&all);
    let to = |key: &str, back| (key.to_string(), By::Stated(VIA_KEY), back);
    assert_eq!(leads(&index, "list", None), [to("object-store", false)]);
    assert_eq!(leads(&index, "object-store", None), [to("list", true)]);
    let mut fields = all.clone();
    fields.extend((0..24).map(|i| Entry { knowledge: vec!["object-store".into()], ..entry(&format!("disk-{i}"), "Disk full", "Again.".into()) }));
    let back = leads(&super::super::rank::tests::index(&fields).0, "object-store", None);
    assert_eq!(back.len(), 25, "those that name it in a field do not hide the one that writes its key: {back:?}");
    let words = vec![(Occur::Must, index.saying(&index.stems("object store")))];
    let kept = index.newest(&index.generation(), words, &SearchOpts::default(), |hit| hit.title == "What came in").unwrap();
    assert_eq!(kept.iter().map(|hit| hit.key.as_str()).collect::<Vec<_>>(), ["list"], "those that are left out take no place");
}

/// Of a long entry the part is read that answers the question.
#[test]
fn names_are_read_near_the_place_of_the_answer() {
    let filler = "Nothing else to say here. ".repeat(100);
    let mut all = others();
    all.push(entry("tamarack", "Tamarack", "A host in the east.".into()));
    all.push(entry("basalt9", "Basalt9", "A host in the west.".into()));
    all.push(entry("diary", "What we did", format!("We cleaned Tamarack. {filler} The lamps of Basalt9 were amber.")));
    let (index, _dir) = index(&all);
    let to = |question: &str| {
        let diary = hit(&index, "diary");
        let place = index.holding(&index.asked(question), &[&diary], 25).unwrap()[0].1;
        let leads = index.leads(&diary, Some((question, place)), &SearchOpts::default()).unwrap();
        leads.into_iter().map(|lead| lead.hit.key).collect::<Vec<_>>()
    };
    assert_eq!(to("which lamps were amber"), ["basalt9"]);
    assert_eq!(to("what have we cleaned"), ["tamarack"]);
}

#[test]
fn the_sentence_that_connects_two_entries_is_told() {
    let (index, _dir) = index(&base());
    let relay = hit(&index, "quarn-relay");
    let says = |hit: &Hit, name: &str| index.sentence(hit, &index.stems(name));
    assert_eq!(says(&relay, "Tamarack").unwrap(), "It runs on Tamarack and feeds [[orders-queue]]");
    assert_eq!(says(&relay, "quarn relay").unwrap(), "The quarn relay: ports", "it stands in the title alone");
    assert_eq!(says(&relay, "basalt"), None);
    let mut long = relay;
    long.body = format!("{} then Tamarack {}", "one ".repeat(60), "two ".repeat(60));
    let told = says(&long, "Tamarack").unwrap();
    assert!(told.starts_with("… one") && told.contains("Tamarack") && told.ends_with("two …"), "{told}");
}
