/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::named;
use crate::api_tests::{app_with_lesson_writers, app_with_tmp, call, call_as};
use crate::auth::Mode;
use crate::index::{SearchIndex, SearchOpts};
use crate::model::Entry;
use crate::trust::LessonWriters;
use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

const CONFLICT: StatusCode = StatusCode::CONFLICT;

async fn post(app: &Router, v: Value) -> (StatusCode, Value) {
    call(app, "POST", "/knowledge", Some(v)).await
}

fn port(key: &str, number: u32, more: Value) -> Value {
    let title = format!("The quarn relay listens on port {number}");
    let mut v = json!({"key": key, "title": title, "body": format!("{title}."), "tags": ["relay", "lesson"]});
    v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    v
}

/// Writes it and gives `key@sha`, the way another entry names it.
async fn put(app: &Router, v: Value) -> String {
    let (status, reply) = post(app, v).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    format!("{}@{}", reply["key"].as_str().unwrap(), reply["sha"].as_str().unwrap())
}

async fn found(app: &Router, uri: &str) -> Vec<String> {
    let (status, v) = call(app, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let mut keys: Vec<String> = v["hits"].as_array().unwrap().iter().map(|h| h["key"].as_str().unwrap().into()).collect();
    keys.sort();
    keys
}

#[test]
fn a_replaced_version_is_named_by_key_and_sha() {
    assert_eq!(named(" port-old@0a1b2c3 "), Some(("port-old", "0a1b2c3")));
    for wrong in ["port-old", "port-old@", "port-old@xyz1234", "Port@0a1b2c3", "@0a1b2c3"] {
        assert_eq!(named(wrong), None, "{wrong}");
    }
}

/// The old entry leaves every answer about the present and stays everywhere else.
#[tokio::test]
async fn a_replaced_entry_leaves_the_present_only() {
    let (app, _data, _idx) = app_with_tmp();
    let old = put(&app, port("port-old", 7001, json!({}))).await;
    let (status, reply) = post(&app, port("port-new", 7002, json!({"supersedes": [old], "mode": "create"}))).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["supersedes"][0]["key"], "port-old", "{reply}");
    assert_eq!(reply["supersedes"][0]["changed"], json!([{"was": "7001", "now": "7002"}]));

    for round in ["written", "rebuilt"] {
        for uri in ["/search?q=quarn%20relay", "/search?q=", "/search?q=&tag=relay", "/search?q=7001", "/search?q=port-old"] {
            assert!(!found(&app, uri).await.contains(&"port-old".to_string()), "{round} {uri}");
        }
        assert_eq!(found(&app, "/search?q=port-old").await, ["port-new"], "the old key leads to the new entry");
        for uri in ["/brief", "/context?workspace=relay&topic=quarn%20relay"] {
            let text = call(&app, "GET", uri, None).await.1.to_string();
            assert!(!text.contains("7001") && text.contains("7002"), "{round} {uri}: {text}");
        }
        let (_, read) = call(&app, "GET", "/knowledge/port-old", None).await;
        assert_eq!((&read["superseded"]["by"], read["body"].is_string()), (&json!("port-new"), true), "{read}");
        for uri in ["/search?q=quarn&superseded=true", "/search?q=quarn&history=true", "/search?q=quarn&features=none"] {
            assert_eq!(found(&app, uri).await, ["port-new", "port-old"], "{round} {uri}");
        }
        assert_eq!(call(&app, "POST", "/reindex", None).await.1["ok"], true);
    }
    let (_, v) = call(&app, "GET", "/search?q=quarn&superseded=true", None).await;
    let marked = |h: &&Value| h["superseded"]["by"] == "port-new";
    assert_eq!(v["hits"].as_array().unwrap().iter().filter(marked).count(), 1, "{v}");
}

/// The key of a replaced entry looks up the one in its place, whatever words that one has.
#[tokio::test]
async fn an_old_key_is_answered_by_the_entry_in_its_place() {
    let (app, _data, _idx) = app_with_tmp();
    let old = put(&app, json!({"key": "quarn-west", "title": "Where the lamps are kept", "body": "The lamps are kept in Vossborg."})).await;
    put(&app, json!({"key": "lamp-store", "title": "Where the lamps are kept", "body": "The lamps are kept in Tarnfield.", "supersedes": [old]})).await;
    for more in ["", "&weak=false"] {
        let (_, v) = call(&app, "GET", &format!("/search?q=quarn-west{more}"), None).await;
        assert_eq!((&v["hits"][0]["key"], &v["verdict"]), (&json!("lamp-store"), &json!("direct")), "{more} {v}");
    }
}

/// Taking the replacement back, or its claim, brings the old entry back. So does the end
/// of its term: that is how a value holds for the time of a sale.
#[tokio::test]
async fn the_old_entry_comes_back_with_the_end_of_the_new_one() {
    let (app, _data, _idx) = app_with_tmp();
    let old = put(&app, port("port-old", 7001, json!({}))).await;
    let current = || found(&app, "/search?q=quarn");
    let new = put(&app, port("port-new", 7002, json!({"supersedes": [old]}))).await;
    assert_eq!(current().await, ["port-new"]);
    // rewording keeps the claim, an empty list takes it back
    let (_, reply) = post(&app, port("port-new", 7003, json!({}))).await;
    assert_eq!(reply["still_supersedes"], json!(["port-old"]), "{reply}");
    assert_eq!(current().await, ["port-new"], "{new}");
    let (_, reply) = post(&app, port("port-new", 7002, json!({"supersedes": []}))).await;
    assert_eq!(reply["back"], json!(["port-old"]), "{reply}");
    assert_eq!(current().await, ["port-new", "port-old"]);

    put(&app, port("port-new", 7002, json!({"supersedes": [old]}))).await;
    let (_, reply) = call(&app, "DELETE", "/knowledge/port-new", None).await;
    assert_eq!(reply["back"], json!(["port-old"]), "{reply}");
    assert_eq!(current().await, ["port-old"]);

    put(&app, port("port-sale", 7009, json!({"supersedes": [old], "expires": "2s"}))).await;
    assert_eq!(current().await, ["port-sale"]);
    tokio::time::sleep(std::time::Duration::from_millis(3100)).await;
    assert_eq!(current().await, ["port-old"], "with no write in between");
}

/// The writer names the version that was read. When the base has moved on, nothing is
/// written and the answer says what to read.
#[tokio::test]
async fn a_replacement_of_something_else_than_was_read_is_refused() {
    let (app, _data, _idx) = app_with_tmp();
    let first = put(&app, port("port-old", 7001, json!({}))).await;
    let second = put(&app, port("port-old", 7004, json!({}))).await;
    let (status, v) = post(&app, port("port-new", 7002, json!({"supersedes": [first]}))).await;
    assert_eq!((status, &v["reason"]), (CONFLICT, &json!("supersedes_moved")), "{v}");
    assert!(v["error"].as_str().unwrap().contains(&second) && v["diff"].is_object(), "{v}");

    put(&app, port("port-new", 7002, json!({"supersedes": [second]}))).await;
    let (status, v) = post(&app, port("port-third", 7003, json!({"supersedes": [second]}))).await;
    assert_eq!((status, &v["reason"], &v["superseded"]["by"]), (CONFLICT, &json!("superseded"), &json!("port-new")), "{v}");
    assert_eq!(found(&app, "/search?q=quarn").await, ["port-new"], "nothing was written");

    // a later version of the old entry was written after the replacement
    let (_, v) = post(&app, port("port-old", 7005, json!({}))).await;
    assert!(v["warnings"].to_string().contains("port-new"), "{v}");
    assert_eq!(found(&app, "/search?q=quarn").await, ["port-new", "port-old"]);

    for wrong in [json!(["port-old"]), json!(["port-new@0000000"]), json!([format!("port-x@{}", "a".repeat(40))])] {
        let (status, _) = post(&app, port("port-x", 7006, json!({"supersedes": wrong}))).await;
        assert!(status.is_client_error());
    }
}

#[tokio::test]
async fn of_two_writers_replacing_one_entry_at_once_one_lands() {
    let (app, _data, _idx) = app_with_tmp();
    let old = put(&app, port("port-old", 7001, json!({}))).await;
    let writers = (0..6).map(|i| {
        let (app, v) = (app.clone(), port(&format!("port-{i}"), 7010 + i, json!({"supersedes": [old]})));
        tokio::spawn(async move { post(&app, v).await.0 })
    });
    let mut landed = 0;
    for writer in writers.collect::<Vec<_>>() {
        landed += (writer.await.unwrap() == StatusCode::OK) as usize;
    }
    assert_eq!((landed, found(&app, "/search?q=quarn").await.len()), (1, 1));
}

/// Two live entries never replace each other, and going back is said in so many words.
#[tokio::test]
async fn going_back_to_the_old_entry_names_what_it_replaces() {
    let (app, _data, _idx) = app_with_tmp();
    let old = put(&app, port("port-old", 7001, json!({}))).await;
    let new = put(&app, port("port-new", 7002, json!({"supersedes": [old]}))).await;
    let base = old.split_once('@').unwrap().1;
    let back = |more: Value| {
        let mut v = port("port-old", 7001, json!({"mode": "update", "base": base, "body": "Port 7001 again: the quarn relay listens on port 7001."}));
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    };
    let (status, v) = post(&app, back(json!({}))).await;
    assert_eq!((status, &v["reason"]), (CONFLICT, &json!("superseded")), "{v}");
    assert!(v["error"].as_str().unwrap().contains(&new), "{v}");
    let (status, v) = post(&app, back(json!({"supersedes": [new]}))).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(found(&app, "/search?q=quarn").await, ["port-old"]);
}

/// Of a chain only the newest shows, whichever link is taken out later.
#[tokio::test]
async fn a_chain_shows_its_newest_entry_only() {
    let (app, _data, _idx) = app_with_tmp();
    let a = put(&app, port("port-a", 7001, json!({}))).await;
    let b = put(&app, port("port-b", 7002, json!({"supersedes": [a]}))).await;
    put(&app, port("port-c", 7003, json!({"supersedes": [b]}))).await;
    let (_, c) = call(&app, "GET", "/knowledge/port-c", None).await;
    assert_eq!(c["supersedes"], json!([b, a]));
    let (_, gone) = call(&app, "DELETE", "/knowledge/port-b", None).await;
    assert_eq!((&gone["back"], found(&app, "/search?q=quarn").await), (&Value::Null, vec!["port-c".to_string()]));
    let (_, gone) = call(&app, "DELETE", "/knowledge/port-c", None).await;
    assert_eq!((&gone["back"], found(&app, "/search?q=quarn").await), (&json!(["port-a"]), vec!["port-a".to_string()]));
}

/// What would get lost, or is no replacement at all, is shown and not written.
/// Where only an admin writes lessons, an entry of someone else does not keep one hidden:
/// it takes the place of the admin's entry, not of the lesson behind it.
#[tokio::test]
async fn a_lesson_stays_replaced_only_by_those_who_may_replace_it() {
    let (app, [_, write, admin], _data, _idx) = app_with_lesson_writers(Mode::Required, None, LessonWriters::Admin);
    let put = |token: String, key: &'static str, number: u32, tags: Value, old: Vec<String>| {
        let app = app.clone();
        async move {
            let more = json!({"tags": tags, "supersedes": old, "supersedes_anyway": ["port-lesson"]});
            let (status, v) = call_as(&app, Some(&token), "POST", "/knowledge", Some(port(key, number, more))).await;
            assert_eq!(status, StatusCode::OK, "{v}");
            format!("{key}@{}", v["sha"].as_str().unwrap())
        }
    };
    let lesson = put(admin.clone(), "port-lesson", 7001, json!(["lesson"]), vec![]).await;
    let first = put(admin.clone(), "port-first", 7002, json!(["relay"]), vec![lesson]).await;
    put(write, "port-second", 7003, json!(["relay"]), vec![first]).await;
    let current = || async { call_as(&app, Some(&admin), "GET", "/search?q=quarn", None).await.1.to_string() };
    let now = current().await;
    assert!(now.contains("port-second") && !now.contains("port-lesson") && !now.contains("\"port-first\""), "{now}");
    call_as(&app, Some(&admin), "DELETE", "/knowledge/port-first", None).await;
    let now = current().await;
    assert!(now.contains("port-second") && now.contains("port-lesson"), "{now}");
}

#[tokio::test]
async fn a_doubtful_replacement_is_refused_with_the_reasons() {
    let (app, _data, _idx) = app_with_tmp();
    let more = "The quarn relay listens on port 7001. Its certificate is renewed by hand every spring.";
    let full = put(&app, port("port-old", 7001, json!({"body": more}))).await;
    let plain = put(&app, port("port-plain", 7000, json!({}))).await;
    let staging = put(&app, json!({"key": "staging", "title": "The staging relay listens on port 9001", "body": "", "tags": ["relay"]})).await;
    let cases = [
        (json!({"supersedes": [full]}), "renewed by hand"),
        (json!({"supersedes": [staging]}), "staging"),
        (json!({"supersedes": [plain], "body": "The quarn relay also listens on port 7002.", "title": "Second port"}), "also"),
        (json!({"supersedes": [full], "tags": ["relay"]}), "lesson"),
    ];
    for (more, word) in cases {
        for mode in [json!({}), json!({"mode": "create"}), json!({"mode": "check"})] {
            let mut v = port("port-new", 7002, more.clone());
            v.as_object_mut().unwrap().extend(mode.as_object().unwrap().clone());
            let (status, v) = post(&app, v).await;
            assert_eq!((status, &v["reason"]), (CONFLICT, &json!("supersedes_in_doubt")), "{v}");
            assert!(v["doubts"].to_string().contains(word), "{word}: {v}");
        }
    }
    assert_eq!(call(&app, "GET", "/knowledge/port-new", None).await.0, StatusCode::NOT_FOUND);
    put(&app, port("port-new", 7002, json!({"supersedes": [full, plain], "supersedes_anyway": ["port-old"]}))).await;
    assert_eq!(found(&app, "/search?q=quarn").await, ["port-new"]);
}

#[tokio::test]
async fn a_strangers_words_replace_nothing_someone_vouched_for() {
    let (app, _data, _idx) = app_with_tmp();
    let note = |key: &str, n: u32, more: Value| port(key, n, [json!({"tags": ["relay"]}), more].iter().fold(json!({}), |mut all, m| {
        all.as_object_mut().unwrap().extend(m.as_object().unwrap().clone());
        all
    }));
    let old = put(&app, note("port-old", 7001, json!({}))).await;
    let (status, v) = post(&app, note("port-web", 7002, json!({"supersedes": [old], "origin": "untrusted"}))).await;
    assert_eq!((status, &v["reason"]), (CONFLICT, &json!("untrusted_update")), "{v}");
    let web = put(&app, note("port-web", 7002, json!({"origin": "untrusted"}))).await;
    put(&app, note("port-new", 7003, json!({"supersedes": [web]}))).await;
    assert_eq!(found(&app, "/search?q=quarn").await, ["port-new", "port-old"]);
}

fn entry(key: &str, supersedes: &[String], expires: &str) -> Entry {
    let supersedes = supersedes.to_vec();
    Entry { key: key.into(), title: "The quarn relay port".into(), supersedes, expires: expires.into(), ..Default::default() }
}

/// What was replaced is judged for the moment asked about, by the versions of that moment.
#[test]
fn as_of_shows_the_entry_that_held_then() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open_or_create(dir.path()).unwrap();
    let mut w = index.writer().unwrap();
    let sha = |c: char| c.to_string().repeat(40);
    let first = [format!("old@{}", sha('a'))];
    index.upsert_head(&mut w, &entry("old", &[], ""), &sha('a'), 100).unwrap();
    index.upsert_head(&mut w, &entry("new", &first, "1970-01-01T00:08:20Z"), &sha('b'), 200).unwrap(); // holds until 500
    index.upsert_head(&mut w, &entry("old", &[], "2999-01-01T00:00:00Z"), &sha('c'), 300).unwrap();
    index.upsert_head(&mut w, &entry("new", &[format!("old@{}", sha('c'))], "1970-01-01T00:08:20Z"), &sha('d'), 400).unwrap();
    index.commit_and_reload(&mut w).unwrap();
    let at = |t: i64, superseded: bool| {
        let opts = SearchOpts { as_of: Some(t), superseded, limit: 10, ..Default::default() };
        let mut keys: Vec<String> = index.search("quarn", &opts).unwrap().into_iter().map(|h| h.key).collect();
        keys.sort();
        keys
    };
    assert_eq!(at(150, false), ["old"]);
    assert_eq!(at(250, false), ["new"], "replaced from the moment the new one was written");
    assert_eq!(at(350, false), ["new", "old"], "the old one got a version nobody had replaced");
    assert_eq!(at(450, false), ["new"]);
    assert_eq!(at(550, false), ["old"], "the replacement held for a time");
    assert_eq!(at(250, true), ["new", "old"]);
}
