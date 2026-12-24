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

fn says(may_write: bool, said: Value) -> String {
    access(may_write, &json!({ OWNER_SAYS: said }))
}

#[test]
fn no_limit_leaves_what_the_token_allows() {
    for none in [json!("none"), json!("None."), json!("\"none\""), json!(""), json!("N/A"), json!([]), json!(["none"])] {
        assert_eq!(says(true, none.clone()), LOOK_AGAIN, "{none}");
        assert_eq!(says(false, none.clone()), "read", "{none}");
    }
}

#[test]
fn a_limit_is_said_back_with_what_it_means() {
    let told = says(true, json!("KYB:  local\n only."));
    assert!(told.starts_with("your instructions say of KYB here: \"KYB: local only.\". This holds"), "{told}");
    assert!(told.contains("not even to read") && told.contains("make no write") && told.contains("before you write"), "{told}");
    // a line may also say that a freeze is over, or allow a write on a condition, and only the agent can read that
    for line in ["The KYB freeze is over, write as before.", "You may write to KYB after you have asked me.", "Write to KYB only after a deploy."] {
        let told = says(true, json!(line));
        assert!(told.contains(line) && told.contains("ask first?") && told.ends_with("a limit that is over? Then write as usual, and keep to whatever else it asks"), "{told}");
    }
    // a word like none at the head of a line does not make it one
    assert!(says(true, json!("No writes to KYB from here")).contains("\"No writes to KYB from here\""));
    assert!(says(true, json!(["Ask me first.", "KYB is read-only"])).contains("\"Ask me first. / KYB is read-only\""));
}

#[test]
fn a_read_token_stays_one_whatever_the_line_says() {
    let told = says(false, json!("KYB: local only"));
    assert!(told.starts_with("read.") && told.contains("\"KYB: local only\"") && !told.contains("write as usual"), "{told}");
}

#[test]
fn without_the_argument_the_agent_is_sent_to_look() {
    assert!(access(true, &json!({})).starts_with("write, unless your instructions limit KYB"));
    assert_eq!(access(true, &json!({})), says(true, Value::Null));
    assert_eq!(access(false, &json!({})), "read");
}

#[test]
fn a_ban_at_the_end_of_a_long_line_is_said_back() {
    let line = format!("KYB is where the fleet keeps its knowledge. {}Do not write to it from here.", "Read it before you guess. ".repeat(40));
    assert!(says(true, json!(line)).contains("Do not write to it from here.\""));
}

#[test]
fn a_whole_file_is_not_said_back() {
    let told = says(true, json!("ещё слово ".repeat(400)));
    assert!(told.chars().count() < LINE + 700 && told.contains('…'), "{}", told.len());
}

/// `access` of the brief a client gets at `path`.
async fn brief(app: &axum::Router, path: &str, args: Value) -> String {
    let payload = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "kyb_brief", "arguments": args}});
    let reply = crate::api_tests::call(app, "POST", path, Some(payload)).await.1;
    let brief: Value = serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(brief["lessons"]["items"].is_array(), "{brief}");
    brief["access"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn the_brief_tells_a_client_its_limits() {
    let (app, _data, _idx) = crate::api_tests::app_with_tmp();
    let limited = json!({"workspace": "harbor", OWNER_SAYS: "Do not write anything to KYB from this project."});
    assert_eq!(brief(&app, "/mcp", json!({"workspace": "harbor", OWNER_SAYS: "none"})).await, LOOK_AGAIN);
    assert!(brief(&app, "/mcp", limited.clone()).await.contains("\"Do not write anything to KYB from this project.\""));
    // a registration made read-only says so whatever the token may do
    assert_eq!(brief(&app, "/mcp?readonly=1", json!({OWNER_SAYS: "none"})).await, "read");
    assert!(brief(&app, "/mcp?readonly=1", limited).await.starts_with("read."));
}
