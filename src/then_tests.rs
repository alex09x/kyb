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
use crate::then_past::{gaps, lives, Version};
use crate::api_tests::{app_with_tmp, call};
use axum::Router;

fn version(at: i64, said: &[&str]) -> Version {
    Version { sha: format!("v{at}"), at, said: said.iter().map(|s| s.to_string()).collect(), ..Default::default() }
}

#[test]
fn a_statement_stands_from_one_version_to_another() {
    let lives = lives(&[
        version(1, &["The relay listens on port 7410", "The owner is Ann"]),
        version(2, &["the relay listens on port 7410.", "The owner is Ann", "It runs on elm3"]),
        version(3, &["The relay listens on port 7420", "It runs on elm3"]),
        version(4, &[]),
        version(5, &["The relay listens on port 7410"]),
    ]);
    let told: Vec<_> = lives.iter().map(|l| (l.said.as_str(), l.from, l.until, l.became.as_deref(), l.sha.as_str())).collect();
    assert_eq!(told, [
        // another case and a full stop change nothing
        ("The relay listens on port 7410", 1, Some(3), Some("The relay listens on port 7420"), "v2"),
        ("The owner is Ann", 1, Some(3), None, "v2"),
        ("It runs on elm3", 2, Some(4), None, "v3"),
        ("The relay listens on port 7420", 3, Some(4), None, "v3"),
        // and one that comes back stands again
        ("The relay listens on port 7410", 5, None, None, "v5"),
    ]);
}

#[test]
fn an_entry_says_nothing_between_its_term_and_the_next_version() {
    let port = ["Port 7410"];
    let stood = |end| {
        let mut versions = [(10, 20), (30, 60), (40, 45), (50, 0), (70, 65), (80, 90)].map(|(at, term)| Version { term: Some(term), ..version(at, &port) });
        // it was written again after the first term and before the second, taken out after the third,
        // and the next one had run out when it was written
        versions[3] = version(50, &[]);
        let mut versions = Vec::from(versions);
        gaps(&mut versions, end);
        lives(&versions).iter().map(|l| (l.from, l.until)).collect::<Vec<_>>()
    };
    assert_eq!(stood(100), [(10, Some(20)), (30, Some(45)), (70, Some(70)), (80, Some(90))]);
    // in the second in which a term ends it is over, and until then it holds
    assert_eq!((stood(91)[3], stood(90)[3]), ((80, Some(90)), (80, None)));

    // written again, taken out or changed in that very second: the next version tells
    let next = |said: &[&str]| {
        let mut versions = vec![Version { term: Some(20), ..version(10, &port) }, version(20, said)];
        gaps(&mut versions, 100);
        let life = lives(&versions).remove(0);
        (life.until, life.taken_out, life.became)
    };
    assert_eq!(next(&port), (None, false, None));
    assert_eq!(next(&[]), (Some(20), true, None));
    assert_eq!(next(&["Port 7420"]), (Some(20), false, Some("Port 7420".into())));
}

/// What came in the time asked and is gone since belongs to it. One that took the place of
/// another is told with that one.
#[test]
fn what_came_then_and_is_gone_since_has_changed_then() {
    let versions = [version(10, &["Port 7410"]), version(20, &["Port 7420", "Backups go to oak1"]), version(40, &["Port 7430"])];
    let past = [Past { key: "relay".into(), place: 0, title: "Relay".into(), since: 10, cut: false, lives: lives(&versions), versions: vec![] }];
    let told = |from, to| {
        let mut said: Vec<_> = rows(What::Changed(from, to), &past, false, |_| 1.0).into_iter().map(|row| row.life.said).collect();
        said.sort();
        said
    };
    assert_eq!(told(15, 25), ["Backups go to oak1", "Port 7410"]);
    assert_eq!(told(35, 45), ["Backups go to oak1", "Port 7420"]);
    assert_eq!(told(25, 35), Vec::<String>::new());
}

/// The statements told of one entry with a port and an owner that changed.
fn told_of(what: What, share: impl Fn(&str) -> f64) -> Vec<String> {
    let versions = [
        version(10, &["Port 7410", "Owner Ann"]),
        version(20, &["Port 7420", "Owner Ann"]),
        version(30, &["Port 7420", "Owner Bob", "Backups go to oak1"]),
    ];
    let past = [Past { key: "relay".into(), place: 0, title: "Relay".into(), since: 10, cut: false, lives: lives(&versions), versions: vec![] }];
    let mut rows = rows(what, &past, false, share);
    cut(&mut rows);
    rows.into_iter().map(|row| row.life.said).collect()
}

#[test]
fn what_is_told_belongs_to_the_time_asked() {
    let even = |_: &str| 1.0;
    // what is so today and was then is in the hits already; what was not yet there is told
    assert_eq!(told_of(What::At(15, 15), even), ["Owner Ann", "Port 7410"]);
    assert_eq!(told_of(What::At(25, 25), even), ["Owner Ann"]);
    assert!(told_of(What::At(35, 35), even).is_empty());
    assert_eq!(told_of(What::At(5, 5), even), ["Owner Ann", "Port 7410"], "before the entry its first words come closest");
    // until a day: what was gone by then comes after what stood on it
    assert_eq!(told_of(What::Until(25), even), ["Owner Ann", "Port 7410"]);
    assert_eq!(told_of(What::Until(15), even), ["Owner Ann", "Port 7410"]);
    assert_eq!(told_of(What::Until(40), even), ["Owner Ann", "Port 7410"]);
    assert_eq!(told_of(What::Before, even), ["Owner Ann", "Port 7410"]);
    assert_eq!(told_of(What::Changed(15, 25), even), ["Port 7410"]);
    // what stands today is told when the question is about it: here it was not there yet
    let backups = |text: &str| if text.contains("Backups") { 1.0 } else { 0.0 };
    assert_eq!(told_of(What::At(15, 15), backups)[0], "Backups go to oak1");
    assert_eq!(told_of(What::Changed(0, 40), backups)[0], "Backups go to oak1");
}

#[test]
fn what_the_question_is_about_comes_first() {
    let port = |text: &str| if text.contains("Port") { 1.0 } else { 0.3 };
    assert_eq!(told_of(What::Before, port), ["Port 7410"]);
    let owner = |text: &str| if text.contains("Owner") { 1.0 } else { 0.6 };
    assert_eq!(told_of(What::Before, owner), ["Owner Ann", "Port 7410"]);
}

/// Something else in the entry has changed since, and the hits do not say that this has not.
#[test]
fn what_stands_as_it_did_is_told_when_the_question_is_about_it() {
    let port = |text: &str| if text.contains("Port") { 1.0 } else { 0.3 };
    assert_eq!(told_of(What::At(25, 25), port), ["Port 7420"]);
    let owner = |text: &str| if text.contains("Owner") { 1.0 } else { 0.3 };
    assert_eq!(told_of(What::At(25, 25), owner), ["Owner Ann", "Owner Bob"], "and here it has");
}

/// A question in Russian shares no word with the entry but its name: all that stood then goes to
/// the model, also what stands today, and it says which was meant.
#[test]
fn what_the_words_do_not_tell_apart_is_left_to_the_model() {
    let versions = [version(10, &["Port 7410", "Owner Ann"]), version(20, &["Port 7420", "Owner Ann"])];
    let past = [Past { key: "relay".into(), place: 0, title: "Relay".into(), since: 10, cut: false, lives: lives(&versions), versions: vec![] }];
    let name = |text: &str| if text.contains("Relay") { 1.0 } else { 0.0 };
    let read = |day: i64, deaf: bool| rows(What::At(day, day), &past, deaf, name).into_iter().map(|row| row.life.said).collect::<Vec<_>>();
    assert_eq!(read(15, true), ["Port 7410", "Port 7420", "Owner Ann"]);
    assert_eq!(read(15, false), ["Port 7410"]);
    assert_eq!(read(25, true), Vec::<String>::new(), "nothing has changed since: the hits say it");
}

#[test]
fn the_oldest_version_read_may_not_be_the_first() {
    let lives = lives(&[version(YEAR, &["Port 7410", "Owner Ann"]), version(2 * YEAR, &["Port 7420", "Owner Ann"])]);
    let mut past = Past { key: "relay".into(), place: 0, title: "Relay".into(), since: YEAR, cut: false, lives, versions: vec![] };
    let long_ago = What::At(-YEAR, -YEAR);
    let told = |past: &Past| past.lives.iter().filter_map(|life| part(long_ago, life, past)).collect::<Vec<_>>();
    assert_eq!(told(&past), [], "nobody wrote of that time");
    past.cut = true;
    assert_eq!(told(&past), [Part::Before, Part::Still]);
    let rows = rows(long_ago, &[past], false, |text| if text.contains("Port") { 1.0 } else { 0.3 });
    assert_eq!(row(&rows[0])["or_earlier"], true);
}

#[tokio::test]
async fn a_statement_of_the_past_keeps_the_origin_it_had() {
    let (app, _data, _idx) = app_with_tmp();
    put(&app, "relay", "The relay", "The relay listens on port 7410.", json!({"origin": "untrusted"})).await;
    put(&app, "relay", "The relay", "The relay listens on port 7420.", json!({"origin": "own"})).await;
    put(&app, "relay", "The relay", "The relay listens on port 7430.", json!({"origin": "own"})).await;
    let v = call(&app, "GET", "/search?weak=false&q=which+port+did+the+relay+listen+on+before", None).await.1;
    let origin = |port: &str| {
        let rows = v["then"]["statements"].as_array().unwrap();
        rows.iter().find(|row| row["said"].as_str().unwrap().contains(port)).unwrap()["origin"].clone()
    };
    assert_eq!((origin("7410"), origin("7420")), (json!("untrusted"), Value::Null), "{v}");
    assert!(v["hits"][0]["origin"] != "untrusted" && v["untrusted"].is_string(), "{v}");
}

async fn put(app: &Router, key: &str, title: &str, body: &str, more: Value) -> String {
    let mut entry = json!({"key": key, "title": title, "body": body});
    entry.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let (st, v) = call(app, "POST", "/knowledge", Some(entry)).await;
    assert!(st.is_success(), "{v}");
    v["sha"].as_str().unwrap().to_string()
}

async fn then(app: &Router, query: &str) -> Value {
    call(app, "GET", &format!("/search?weak=false&{query}"), None).await.1["then"].clone()
}

#[tokio::test]
async fn a_question_about_the_past_is_answered_beside_the_hits() {
    let (app, _data, _idx) = app_with_tmp();
    let first = put(&app, "relay", "The relay", "The relay listens on port 7410. Restart it by hand.", json!({})).await;
    put(&app, "relay", "The relay", "The relay listens on port 7420. Restart it by hand.", json!({})).await;
    put(&app, "ledger", "The ledger", "The ledger listens on port 9000.", json!({})).await;
    let v = then(&app, "q=which+port+did+the+relay+listen+on+before+the+move").await;
    let row = &v["statements"][0];
    assert_eq!((&row["key"], &row["sha"], &row["said"]), (&json!("relay"), &json!(first), &json!("The relay listens on port 7410")), "{v}");
    assert_eq!((&row["became"], &v["asked"]), (&json!("The relay listens on port 7420"), &json!("before")), "{v}");
    assert_eq!(v["statements"].as_array().unwrap().len(), 1, "the rest did not change: {v}");

    // the whole entry as it was is one call away
    let today = chrono::Utc::now().format("%Y-%m-%d");
    let v = then(&app, &format!("q=which+port+did+the+relay+listen+on+from+2020-01-01+to+{today}")).await;
    assert_eq!(v["whole"][0]["key"], "relay", "{v}");
    assert_eq!(v["statements"][0]["said"], "The relay listens on port 7410", "{v}");

    // no time in the question, the switch off, another moment asked for outright
    let plain = ["q=which+port+does+the+relay+listen+on", "q=the+previous+port+of+the+relay&features=codes", "q=the+previous+port+of+the+relay&as_of=2999-01-01"];
    for query in plain {
        assert_eq!(then(&app, query).await, Value::Null, "{query}");
    }
    // an entry that never changed has nothing to tell
    assert_eq!(then(&app, "q=the+previous+port+of+the+ledger").await["statements"][0]["key"], Value::Null);
    assert_eq!(then(&app, "q=when+did+the+ledger+get+its+port").await, Value::Null);
    assert_eq!(then(&app, "q=when+did+the+relay+get+its+port").await["statements"][0]["key"], "relay");
}

#[tokio::test]
async fn the_past_goes_on_in_the_entry_that_was_replaced() {
    let (app, _data, _idx) = app_with_tmp();
    let old = put(&app, "relay-port", "Port of the relay", "The relay listens on port 7410.", json!({"tags": ["net"]})).await;
    let new = json!({"supersedes": [format!("relay-port@{old}")], "tags": ["net"]});
    put(&app, "relay-listens", "Port of the relay", "The relay listens on port 7420.", new).await;
    let v = then(&app, "q=the+previous+port+of+the+relay").await;
    let row = &v["statements"][0];
    let (was, now) = ("The relay listens on port 7410", "The relay listens on port 7420");
    assert_eq!((&row["key"], &row["said"], &row["became"]), (&json!("relay-port"), &json!(was), &json!(now)), "{v}");

    // the new one was written once, and when it was is when the port changed
    let v = then(&app, "q=when+did+the+relay+get+port+7420").await;
    let rows = v["statements"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["key"] == "relay-listens" && row["said"] == now), "{v}");

    // also once the old one is deleted, but not to who may not see it
    assert!(call(&app, "DELETE", "/knowledge/relay-port", None).await.0.is_success());
    let again = then(&app, "q=the+previous+port+of+the+relay&tag=net").await;
    assert_eq!((&again["statements"][0]["key"], &again["statements"][0]["said"]), (&row["key"], &row["said"]), "{again}");
}

/// A time in a reply, as the second it names.
fn second(time: &Value) -> i64 {
    chrono::DateTime::parse_from_rfc3339(time.as_str().unwrap_or_default()).unwrap_or_else(|e| panic!("{time}: {e}")).timestamp()
}

/// The second in which an entry was written last, or taken out.
async fn written(app: &Router, key: &str) -> i64 {
    second(&call(app, "GET", &format!("/knowledge/{key}/history"), None).await.1["versions"][0]["committed_at"])
}

/// Waits until this second is over. Times are whole seconds, so what comes next is later by the
/// clock of the server too, however long a write takes.
async fn over(at: i64) {
    while chrono::Utc::now().timestamp() <= at {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The entry of a day may be found by itself, and then it ends where it was replaced.
#[tokio::test]
async fn an_entry_ends_where_it_was_replaced_or_its_term_ran_out() {
    let (app, _data, _idx) = app_with_tmp();
    let beacon = put(&app, "beacon", "The beacon", "It blinks.", json!({})).await;
    let old = put(&app, "relay-port", "Port of the relay", "The relay listens on port 7410.", json!({})).await;
    let mut entries = vec![];
    for (name, port) in [("ledger", 7500), ("gauge", 7600), ("valve", 7700)] {
        let (key, asked) = (format!("{name}-port"), chrono::Utc::now().timestamp());
        let sha = put(&app, &key, &format!("Port of the {name}"), &format!("The {name} listens on port {port}."), json!({"expires": "1s"})).await;
        // a second from the request, rounded up to a whole one
        let term = second(&call(&app, "GET", &format!("/knowledge/{key}"), None).await.1["expires"]);
        assert!((asked + 1..=chrono::Utc::now().timestamp() + 2).contains(&term), "{key}: asked {asked}, ends {term}");
        // a slow write may be done after that
        let from = written(&app, &key).await;
        entries.push((name, port, sha, from, term.max(from)));
    }
    let ended = entries.iter().map(|(.., until)| *until).max().unwrap();
    over(ended).await;

    put(&app, "beacon", "The beacon", "It blinks. Backups go to oak1.", json!({})).await;
    let from = written(&app, "relay-port").await;
    let new = json!({"supersedes": [format!("relay-port@{old}")]});
    put(&app, "relay-listens", "Port of the relay", "The relay listens on port 7420.", new).await;
    let replaced = written(&app, "relay-listens").await;
    // the term of this one had run out before it was replaced
    let new = json!({"supersedes": [format!("gauge-port@{}", entries[1].2)]});
    put(&app, "gauge-listens", "Port of the gauge", "The gauge listens on port 7610.", new).await;
    // and of this one before it was deleted
    assert!(call(&app, "DELETE", "/knowledge/valve-port", None).await.0.is_success());
    let deleted = written(&app, "valve-port").await;
    assert!(ended < replaced && replaced <= deleted, "{ended} {replaced} {deleted}");
    over(deleted).await;

    let ends = entries.iter().map(|(name, port, _, from, until)| (*name, *port, *from, *until, false));
    for (q, port, from, until, became) in std::iter::once(("relay", 7410, from, replaced, true)).chain(ends) {
        // nothing was written a minute ago: what came first is told, with its own time
        let v = then(&app, &format!("q=which+port+did+the+{q}+listen+on+a+minute+ago")).await;
        assert!(v["statements"][0]["from"].as_str() > v["to"].as_str(), "{v}");
        let v = then(&app, &format!("q=which+port+did+the+{q}+listen+on+today+or+in+{}", chrono::Utc::now().format("%Y"))).await;
        let row = &v["statements"][0];
        assert!(row["said"].as_str().unwrap_or_default().contains(&port.to_string()), "{q}: {v}");
        assert_eq!((second(&row["from"]), second(&row["until"])), (from, until), "{q}: {v}");
        assert_eq!((row["became"].is_string(), row["taken_out"] == true), (became, !became), "{q}: {v}");
        // by now it is no version to read
        let whole = v["whole"].as_array().cloned().unwrap_or_default();
        assert!(whole.iter().all(|w| w["key"] != row["key"]), "{q}: {v}");
    }
    // written once, but its term has ended since
    let v = then(&app, "q=when+did+the+ledger+have+port+7500&expired=true").await;
    assert_eq!((&v["statements"][0]["key"], second(&v["statements"][0]["until"])), (&json!("ledger-port"), entries[0].4), "{v}");
    // a question that names nothing but the entry is answered with its version
    let v = then(&app, &format!("q=how+was+the+beacon+at+{}", crate::iso_secs(ended).replace("+00:00", "Z"))).await;
    assert_eq!((&v["whole"], &v["statements"]), (&json!([{"key": "beacon", "at": beacon}]), &Value::Null), "{v}");
    assert!(v["note"].as_str().unwrap().contains("whole"), "{v}");
}

/// What a filter keeps out of the hits does not come back through the past.
#[tokio::test]
async fn a_filter_holds_for_the_past_too() {
    let (app, _data, _idx) = app_with_tmp();
    let old = put(&app, "relay-port", "Port of the relay", "The relay listens on port 7410.", json!({"tags": ["private"]})).await;
    let new = json!({"supersedes": [format!("relay-port@{old}")], "tags": ["net"]});
    put(&app, "relay-listens", "Port of the relay", "The relay listens on port 7420.", new).await;
    assert_eq!(then(&app, "q=the+previous+port+of+the+relay&tag=net").await, Value::Null);
    assert_eq!(then(&app, "q=the+previous+port+of+the+relay").await["statements"][0]["key"], "relay-port");
}
