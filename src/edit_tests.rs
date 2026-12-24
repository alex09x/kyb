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
use serde_json::{json, Value};

fn try_edit(body: &str, edits: Value) -> Result<Edited, Vec<Misfit>> {
    apply(body, &serde_json::from_value::<Vec<Change>>(edits).unwrap())
}

fn edited(body: &str, edits: Value) -> String {
    try_edit(body, edits).unwrap_or_else(|unfit| panic!("{unfit:?}")).body
}

fn refused(body: &str, edits: Value) -> Misfit {
    try_edit(body, edits).unwrap_err().remove(0)
}

const RELAY: &str = "\
The quarn relay listens on port 7001 of oak-a.

## Ports

- data: 7001
- metrics: 9100

### Old ones

None are open.

## Restart

```sh
# stop it first
relay stop
```

Then `relay start`.";

#[test]
fn a_quoted_text_gives_way_to_the_new_one() {
    for (edits, line) in [
        (json!([{"old": "port 7001 of", "new": "port 7002 of"}]), "The quarn relay listens on port 7002 of oak-a."),
        // where another tool names the fields so
        (json!([{"old_string": "oak-a", "new_string": "oak-b"}]), "The quarn relay listens on port 7001 of oak-b."),
        (json!([{"old": "- data: 7001\n", "new": "- data: 7002, 7003"}]), "- data: 7002, 7003"),
        (json!([{"section": "Ports", "old": "7001", "new": "7002"}]), "- data: 7002"),
        (json!([{"old": "relay stop", "new": "relay stop --wait"}]), "relay stop --wait"),
    ] {
        let new = edited(RELAY, edits.clone());
        assert!(new.lines().any(|l| l == line), "{edits}: {new}");
        assert_eq!(new.lines().count(), RELAY.lines().count(), "nothing else moves: {edits}");
    }
}

/// A text copied out of an answer has its lines broken elsewhere.
#[test]
fn line_breaks_and_spaces_do_not_make_it_another_text() {
    let body = "The relay reads its\n  configuration from /etc/quarn\nand nothing else.";
    let new = edited(body, json!([{"old": "its configuration from /etc/quarn and", "new": "its flags and"}]));
    assert_eq!(new, "The relay reads its flags and nothing else.");
}

#[test]
fn a_match_inside_a_word_or_a_number_is_none() {
    for (body, old) in [
        ("It listens on port 8080.", "port 80"),
        ("Version 1.2.3 is out.", "1.2"),
        ("The host is oak-a10.", "oak-a1"),
        ("It moves 1,500 rows.", "500"),
        ("Set max_retries to 3.", "retries"),
        ("The café is closed.", "caf"),
        ("The cafe\u{301} is closed.", "cafe"),
        ("Ask in ti\u{1ebf}ng.", "ti"),
    ] {
        let unfit = refused(body, json!([{"old": old, "new": "x"}]));
        assert_eq!(unfit.reason, "not_found", "{old}");
        assert!(unfit.error.contains("inside a longer word") && unfit.lines[0].text == body, "{unfit:?}");
    }
    // the whole one is meant where both stand
    assert_eq!(edited("port 8080, then port 80.", json!([{"old": "port 80", "new": "port 81"}])), "port 8080, then port 81.");
    assert_eq!(edited("It runs on oak-a:8080.", json!([{"old": "8080", "new": "9090"}])), "It runs on oak-a:9090.");
    // where words stand without a space between them, any place may be the end of one
    assert_eq!(edited("`部署后重启服务`", json!([{"old": "重启", "new": "停止"}])), "`部署后停止服务`");
}

#[test]
fn a_place_that_is_missing_or_not_the_only_one_is_refused() {
    let twice = refused(RELAY, json!([{"old": "7001", "new": "7002"}]));
    assert_eq!((twice.reason, twice.lines.len()), ("ambiguous", 2));
    assert_eq!((twice.lines[1].line, twice.lines[1].text.as_str()), (5, "- data: 7001"));

    let none = refused(RELAY, json!([{"old": "The quarn relay is listening on port 7001", "new": "It moved"}]));
    assert_eq!((none.reason, none.lines[0].line), ("not_found", 1), "it names the line that comes closest");

    let done = refused(RELAY, json!([{"old": "metrics: 9000", "new": "metrics: 9100"}]));
    assert!(done.error.contains("stands there already") && done.lines[0].text == "- metrics: 9100", "{done:?}");

    let no_part = refused(RELAY, json!([{"section": "Hosts", "append": "- oak-b"}]));
    assert!(no_part.reason == "no_section" && no_part.error.contains("Ports, Old ones, Restart"), "{no_part:?}");
    let two = refused("## A\n\nx\n\n## a\n\ny", json!([{"section": "A", "new": "z"}]));
    assert_eq!((two.reason, two.lines.len()), ("ambiguous", 2));
}

/// Half of a correction is an entry that contradicts itself.
/// In a row of equal cells the text that is asked for begins at the first and at the second.
#[test]
fn places_that_overlap_are_two_places() {
    let unfit = apply("| a | 0 | 0 | 0 |", &[Change { old: Some("0 | 0".into()), new: Some("1 | 0".into()), ..Change::default() }]).unwrap_err();
    assert_eq!((unfit[0].reason, unfit[0].lines.len()), ("ambiguous", 2));
    assert_eq!(super::whole("a a a", "a a").len(), 2);
    assert_eq!(super::whole("é é é", "é é").len(), 2);
}

#[test]
fn changes_are_made_together_or_not_at_all() {
    let edits = json!([
        {"old": "port 7001 of", "new": "port 7002 of"}, {"old": "nowhere", "new": "x"}, {"old": "- data: 7001", "new": "- data: 7002"}, {"section": "Gone", "new": "x"}
    ]);
    let unfit = try_edit(RELAY, edits).unwrap_err();
    assert_eq!(unfit.iter().map(|m| (m.change, m.reason)).collect::<Vec<_>>(), [(1, "not_found"), (3, "no_section")], "all of them are told of");

    let new = edited(RELAY, json!([{"old": "- data: 7001", "new": "- data: 7002"}, {"old": "port 7001 of", "new": "port 7002 of"}]));
    assert!(!new.contains("7001") && new.matches("7002").count() == 2, "{new}");
    // each speaks of the text as it was read, not of what another change left
    assert_eq!(edited("a b", json!([{"old": "a", "new": "b"}, {"old": "b", "new": "a"}])), "b a");
    let same = refused(RELAY, json!([{"section": "Ports", "new": "- data: 7002"}, {"old": "- data: 7001", "new": "- data: 7003"}]));
    assert_eq!((same.reason, same.change), ("overlap", 1));
    for wrong in [json!({"old": "a"}), json!({"new": "a"}), json!({"section": "Ports"}), json!({"old": "a", "new": "b", "append": "c"}), json!({"old": "", "new": "b"}), json!({"append": " "})] {
        assert_eq!(refused(RELAY, json!([wrong.clone()])).reason, "invalid", "{wrong}");
    }
}

#[test]
fn a_text_that_is_taken_out_leaves_no_gap() {
    for (body, old, new) in [
        ("- a\n- b\n- c", "- b", "- a\n- c"),
        ("- a\n- b\n- c", "b", "- a\n- c"),
        ("- a\n- b", "- b\n", "- a"),
        ("1. a\n2. b", "a", "2. b"),
        ("One.\n\nTwo.\n\nThree.", "Two.", "One.\n\nThree."),
        ("One.\n\nTwo.", "Two.", "One."),
        ("One.\n\nTwo.", "One.", "Two."),
        ("The relay (old) runs.", "(old)", "The relay runs."),
        ("The relay runs (old).", "(old)", "The relay runs."),
        ("It runs on oak-a and oak-b.", " and oak-b", "It runs on oak-a."),
    ] {
        assert_eq!(edited(body, json!([{"old": old, "new": ""}])), new, "{old:?} out of {body:?}");
    }
}

#[test]
fn an_added_text_joins_what_it_follows() {
    let table = "| host | port |\n|---|---|\n| oak-a | 7001 |";
    for (body, edit, new) in [
        ("One.", json!({"append": "Two."}), "One.\n\nTwo."),
        ("Hosts:\n- oak-a", json!({"append": "- oak-b\n"}), "Hosts:\n- oak-a\n- oak-b"),
        ("Hosts:\n- oak-a\n  in the office", json!({"append": "- oak-b"}), "Hosts:\n- oak-a\n  in the office\n- oak-b"),
        ("One.", json!({"append": "- two"}), "One.\n\n- two"),
        (table, json!({"append": "| oak-b | 7002 |"}), &format!("{table}\n| oak-b | 7002 |")),
        ("", json!({"append": "One."}), "One."),
        ("## A\n\none\n\n## B\n\ntwo", json!({"section": "A", "append": "more"}), "## A\n\none\n\nmore\n\n## B\n\ntwo"),
        ("## A\n\n## B\n\ntwo", json!({"section": "## A", "append": "one"}), "## A\n\none\n\n## B\n\ntwo"),
        // under a heading its own text comes before the headings below it, and a new one after them
        ("## A\n\none\n\n### B\n\ntwo", json!({"section": "A", "append": "more"}), "## A\n\none\n\nmore\n\n### B\n\ntwo"),
        // the same line below another heading is not the one that was asked for
        ("## A\n\n- one\n\n### B\n\n- two", json!({"section": "A", "append": "- two"}), "## A\n\n- one\n- two\n\n### B\n\n- two"),
        ("## A\n\none\n\n### B\n\ntwo", json!({"section": "A", "append": "### C\n\nthree"}), "## A\n\none\n\n### B\n\ntwo\n\n### C\n\nthree"),
        ("Hosts:\n- oak-a\n\nThe rest.", json!({"section": "Hosts", "append": "- oak-b"}), "Hosts:\n- oak-a\n- oak-b\n\nThe rest."),
        ("Hosts:\n\nPorts:\n- 7001", json!({"section": "hosts", "append": "- oak-b"}), "Hosts:\n- oak-b\n\nPorts:\n- 7001"),
    ] {
        assert_eq!(edited(body, json!([edit.clone()])), new, "{edit}");
    }
    let two = edited("One.", json!([{"append": "- a"}, {"append": "- b"}]));
    assert_eq!(two, "One.\n\n- a\n- b");
}

/// A request repeated for the newest version adds nothing twice.
#[test]
fn a_text_that_is_there_is_not_added_again() {
    let once = try_edit(RELAY, json!([{"section": "Ports", "append": "- admin: 7003"}])).unwrap();
    let again = try_edit(&once.body, json!([{"section": "Ports", "append": "- admin: 7003"}, {"append": "- admin: 7003"}])).unwrap();
    assert_eq!((again.body, again.held), (once.body, vec![0, 1]));
    // only whole lines are the same text
    assert!(edited("- oak-a10", json!([{"append": "- oak-a1"}])).ends_with("\n- oak-a1"));
}

#[test]
fn the_text_under_a_heading_is_written_anew() {
    let new = edited(RELAY, json!([{"section": "ports", "new": "## Ports\n\n- data: 7002"}]));
    assert!(new.contains("oak-a.\n\n## Ports\n\n- data: 7002\n\n## Restart\n"), "what stood below it went too: {new}");
    let new = edited(RELAY, json!([{"section": "Restart", "new": "It restarts itself."}]));
    assert!(new.ends_with("None are open.\n\n## Restart\n\nIt restarts itself."), "a # in code is no heading: {new}");
    for (body, section, text, new) in [
        ("Fix: restart it\nby hand.\n\nLater.", "Fix", "wait.", "Fix: wait.\n\nLater."),
        ("**Why.** It is old.\n**Cost:** none", "Why", "It leaks.", "**Why.** It leaks.\n**Cost:** none"),
        ("Fix: two steps:\n\n- a\n- b\n\nLater.", "Fix", "Fix: none.", "Fix: none.\n\nLater."),
        ("**Ports**\n\n- 7001\n- 7002\n\nLater.", "**Ports**", "- 7003", "**Ports**\n\n- 7003\n\nLater."),
        ("History:\n- a\n- b\n\nNow: c", "History", "", "Now: c"),
        ("## A\n\none\n\n## B\n\ntwo", "A", "", "## B\n\ntwo"),
    ] {
        assert_eq!(edited(body, json!([{"section": section, "new": text}])), new, "{section}");
    }
}

#[test]
fn a_long_line_is_shown_around_the_place() {
    let body = format!("{}the port is 7001{}", "before ".repeat(100), " after".repeat(100));
    let place = shown(&body, body.find("7001").unwrap());
    assert!(place.text.contains("the port is 7001 after") && place.text.starts_with('…') && place.text.ends_with('…'), "{place:?}");
    assert!(place.text.chars().count() <= CLIPPED + 2);
}
