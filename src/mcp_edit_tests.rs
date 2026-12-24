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
use crate::api_tests::{app_with_tmp, call};
use axum::Router;

fn sent(args: Value) -> Value {
    let call = plan(&args).unwrap_or_else(|e| panic!("{args}: {e}"));
    assert_eq!((call.method, call.path.as_str()), ("POST", "/knowledge/relay/edit"));
    call.body.unwrap()
}

/// The list is what the schema asks for, and models also send one change bare, or as text.
#[test]
fn a_change_arrives_however_it_is_wrapped() {
    let one = json!({"old": "7001", "new": ""});
    let whole = json!({"key": "relay", "base": "0123456", "edits": [one]});
    assert_eq!(sent(whole.clone()), json!({"base": "0123456", "edits": [one]}));
    for args in [
        json!({"key": "relay", "base": "0123456", "edits": one}),
        json!({"key": "relay", "base": "0123456", "edits": json!([one]).to_string()}),
        json!({"key": "relay", "base": "0123456", "old": "7001", "new": ""}),
    ] {
        assert_eq!(sent(args.clone()), sent(whole.clone()), "{args}");
    }
    let more = sent(json!({"key": "relay", "base": "0123456", "edits": [], "title": "T", "tags": "a, b", "event_date": "", "refs": null}));
    assert_eq!(more, json!({"base": "0123456", "edits": [], "title": "T", "tags": ["a", "b"], "event_date": ""}));
    for (wrong, says) in [
        (json!({"key": "relay", "edits": [one]}), "base is the sha"),
        (json!({"key": "relay", "base": "0123456", "edits": "change 7001"}), "no JSON"),
        (json!({"key": "relay", "base": "0123456", "edits": 7}), "must be a list"),
        (json!({"key": "relay", "base": "0123456", "edits": [one], "tags": [7]}), "`tags`"),
    ] {
        assert!(plan(&wrong).is_err_and(|e| e.contains(says)), "{wrong}");
    }
}

async fn tool(app: &Router, name: &str, args: Value) -> (bool, String) {
    let payload = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let reply = call(app, "POST", "/mcp", Some(payload)).await.1;
    (reply["result"]["isError"] == true, reply["result"]["content"][0]["text"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn a_client_edits_what_a_search_showed_it() {
    let (app, _data, _idx) = app_with_tmp();
    let long: String = (0..60).map(|i| format!("Line {i} of what is known about the relay and stays as it is.\n")).collect();
    let body = format!("It listens on port 7001.\n\n{long}");
    let entry = |body: &str| json!({"key": "relay", "title": "The quarn relay", "body": body, "mode": "create"});
    tool(&app, "kyb_add", entry(&body)).await;
    let found: Value = serde_json::from_str(&tool(&app, "kyb_query", json!({"q": "quarn relay"})).await.1).unwrap();
    let edit = |base: &Value, old: &str| json!({"key": "relay", "base": base, "edits": [{"old": old, "new": "port 7002"}]});
    let (failed, said) = tool(&app, "kyb_edit", edit(&found["hits"][0]["sha"], "port 7001")).await;
    let said: Value = serde_json::from_str(&said).unwrap();
    assert!(!failed && said["changed"] == true && said["now"][0]["text"] == "It listens on port 7002.", "{said}");
    let (failed, text) = tool(&app, "kyb_edit", edit(&said["sha"], "port 7001")).await;
    assert!(failed && text.starts_with("kyb answered HTTP 409") && text.contains("Nothing was written"), "{text}");

    // the whole entry again for one new line: it lands, and the answer names the cheaper way
    let mut again = entry(&format!("{}\nOne more.", body.replace("7001", "7002")));
    again["mode"] = json!("update");
    again["base"] = said["sha"].clone();
    let (failed, text) = tool(&app, "kyb_add", again).await;
    assert!(!failed && text.contains("kyb_edit takes only the changes"), "{text}");
    let (failed, text) = tool(&app, "kyb_add", json!({"key": "relay"})).await;
    assert!(failed && text.contains("missing required argument(s): title, body") && text.contains("kyb_edit"), "{text}");
}

/// A task written again for an older version is refused over MCP too, and a call without its
/// text hears how a long one is sent.
#[tokio::test]
async fn a_task_is_replaced_only_from_the_version_that_was_read() {
    let (app, _data, _idx) = app_with_tmp();
    let task = |more: Value| {
        let mut args = json!({"key": "task-move", "title": "Move the relay", "body": "- [ ] copy"});
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        args
    };
    let first: Value = serde_json::from_str(&tool(&app, "kyb_task", task(json!({}))).await.1).unwrap();
    assert!(first.get("warnings").is_none(), "{first}");
    let (failed, _) = tool(&app, "kyb_task", task(json!({"body": "- [x] copy", "base": first["sha"]}))).await;
    assert!(!failed);
    let (failed, said) = tool(&app, "kyb_task", task(json!({"body": "- [ ] copy both", "base": first["sha"]}))).await;
    assert!(failed && said.contains("changed after version"), "{said}");
    for (name, args) in [
        ("kyb_task", json!({"key": "task-move", "title": "Move the relay"})),
        ("kyb_incident", json!({"key": "inc-relay", "title": "Down", "service": "relay", "severity": "low"})),
    ] {
        let (failed, said) = tool(&app, name, args).await;
        assert!(failed && said.contains("missing required argument(s): body") && said.contains("{append}"), "{said}");
    }
    let (_, said) = tool(&app, "kyb_task", json!({"key": "task-move", "body": "x"})).await;
    assert!(said.contains("title") && !said.contains("cut short"), "{said}");
}
