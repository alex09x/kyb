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
use crate::index::SearchIndex;
use rstest::rstest;

fn looked(old: &str, new: &str) -> Found {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open_or_create(dir.path()).unwrap();
    look(old, new, &Known { stems: &|word| index.terms(word).into_iter().collect(), worth: &|_| 1.0 })
}

fn changes(found: &Found) -> Vec<(&str, &str)> {
    found.changed.iter().map(|change| (change.was.as_str(), change.now.as_str())).collect()
}

#[rstest]
#[case("The quarn relay listens on port 7001.", "The quarn relay now listens on port 7002", "7001", "7002")]
#[case("The backup starts at 03:00 UTC.", "The backup starts at 04:30 UTC.", "03:00", "04:30")]
#[case("Logs go to /var/log/a", "Logs go to /srv/log/a", "/var/log/a", "/srv/log/a")]
#[case("The owner of the quarn relay is Mara", "The owner of the quarn relay is Jonas", "mara", "jonas")]
#[case("The release channel is beta", "The release channel is stable", "beta", "stable")]
#[case("The relay runs on the host 'alpha'.", "The relay runs on the host 'beta'.", "alpha", "beta")]
#[case("The backup runs every Monday at 02:00", "The backup runs every Tuesday at 02:00", "monday", "tuesday")]
#[case("The office is in Lisbon", "The office has moved to Porto", "lisbon", "porto")]
#[case("Night shift\nThe night shift prefers Slack", "Night shift\nThe night shift prefers Zulip", "slack", "zulip")]
#[case("The relay moved to port 7002", "Revert the relay back to port 7001", "7002", "7001")]
#[case("Mara was a student of the United States", "Mara was a student of the United Kingdom", "united states", "united kingdom")]
fn another_value_of_the_same_fact_is_no_doubt(#[case] old: &str, #[case] new: &str, #[case] was: &str, #[case] now: &str) {
    let found = looked(old, new);
    assert_eq!((changes(&found), &found.why, &found.unsaid), (vec![(was, now)], &vec![], &vec![]));
}

#[rstest]
#[case(
    "quarn relay: initial setup\nThe relay runs on port 7001, is owned by Mara, and has a limit of 5.",
    "quarn relay: updated port\nThe relay is owned by Mara, has a limit of 5, and operates on port 7002."
)]
#[case("Relay 'quarn' overview\nOwner: Mara, Port: 7001", "Updated relay 'quarn'\nPort: 7002, Owner: Mara")]
#[case("The port is 7001. The owner is Mara.", "It is owned by Mara. The port has been changed to 7002.")]
fn the_same_facts_in_other_words_and_order_are_said_again(#[case] old: &str, #[case] new: &str) {
    let found = looked(old, new);
    assert_eq!((changes(&found), &found.why), (vec![("7001", "7002")], &vec![]), "{found:?}");
}

#[rstest]
#[case("The staging relay listens on port 7001", "The production relay listens on port 7002", "'staging' where the new one says 'production'")]
#[case("The relay Tamarack listens on port 7001", "The relay Juniper listens on port 7002", "'tamarack' where the new one says 'juniper'")]
#[case("Relay 1 listens on port 7001", "Relay 2 listens on port 7002", "same thing")]
#[case("Relay Tamarack: setup\nPort: 7001. Owner: Mara", "Relay Juniper: setup\nPort: 7002. Owner: Mara", "of 'tamarack' and the new one of 'juniper'")]
#[case("The quarn relay was built by Mara Lind", "The quarn relay was built in the city of Porto", "same fact")]
#[case("The port of the quarn relay is 7001", "The metrics port of the quarn relay is 9100", "'port' where the new one says 'metrics port'")]
#[case("The quarn relay is on port 7001", "The quarn relay version is 1.2", "same fact")]
#[case("The relay listens on port 7001", "The relay also listens on port 7002", "says 'also', so both may hold")]
#[case("quarn relay\nThe port is 7001", "quarn relay: additional port\nThe port is 7002", "says 'additional', so both may hold")]
#[case("The gateway listens on ports 80 and 443", "The gateway listens on port 8443", "do all of them end?")]
#[case("The gateway listens on ports 80 and 443", "The gateway listens on port 80", "leaves out '443'")]
#[case("The gateway listens on ports 80 and 443", "The gateway listens on port 443", "leaves out '80'")]
#[case("The relay is owned by Mara and Jonas", "The relay is owned by Mara", "leaves out 'jonas'")]
#[case("The staging relay listens on port 7001", "The relay listens on port 7002", "does not say 'staging': is it the same thing?")]
#[case("The relay listens on port 7001", "The relay does not listen on port 7002", "says 'not', so both may hold")]
#[case("Backups run daily", "Backups", "leaves out 'daily'")]
#[case("Daily backups\nThey go to Tamarack", "Backups\nThey go to Tamarack", "'daily', which the new one leaves out")]
#[case("Production relay\nIt runs on port 7001", "Relay\nIt runs on port 7001", "'production', which the new one leaves out")]
fn what_may_be_something_else_is_asked_about(#[case] old: &str, #[case] new: &str, #[case] asked: &str) {
    let found = looked(old, new);
    assert!(found.why.iter().any(|why| why.contains(asked)), "{found:?}");
}

#[rstest]
#[case("The relay listens on port 7001. Its certificate is renewed by hand every spring.", "The relay listens on port 7002.", &["Its certificate is renewed by hand every spring"])]
#[case("The relay has a port of 7001 and an owner named Mara.", "The relay has a port of 7002.", &["an owner named Mara"])]
#[case("The relay is on Tamarack, uses 3 workers, and is watched by Mara.", "The relay is on Juniper and is watched by Mara.", &["uses 3 workers"])]
#[case("The relay listens on port 7001", "The relay does not listen on port 7001 any more", &[])]
#[case("The relay lead is Mara", "Handover done, Jonas is the relay lead now", &[])]
#[case("The relay is active", "The relay is not active", &[])]
#[case("The relay listens on port 7001. Its certificate is renewed by hand.", "The relay listens on port 7002, and the certificate is renewed by hand.", &[])]
fn what_the_new_text_leaves_out_is_listed(#[case] old: &str, #[case] new: &str, #[case] unsaid: &[&str]) {
    let found = looked(old, new);
    assert_eq!((found.unsaid.as_slice(), found.why.is_empty()), (&unsaid.iter().map(|s| s.to_string()).collect::<Vec<_>>()[..], unsaid.is_empty()), "{found:?}");
}

#[test]
fn long_statements_are_compared_where_they_differ() {
    let long = |port: usize| format!("The relay answers {} on port {port} and {}", "one request after another ".repeat(9), "keeps every one of them ".repeat(8));
    let found = looked(&long(7001), &long(7002));
    assert_eq!((changes(&found), &found.why), (vec![("7001", "7002")], &vec![]));
}

#[test]
fn a_statement_is_found_wherever_a_long_text_says_it() {
    let line = |n: usize, port: usize| format!("- node-{n} listens on port {port}\n");
    let old: String = (0..200).map(|n| line(n, 7000 + n)).collect();
    let new: String = (0..200).rev().map(|n| line(n, if n == 150 { 9150 } else { 7000 + n })).collect();
    let found = looked(&old, &new);
    assert_eq!((changes(&found), &found.why), (vec![("7150", "9150")], &vec![]));
}
