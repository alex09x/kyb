/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A range of events in one answer.
//!
//! What was asked and answered in it is short and says the most, while the files a tool wrote and
//! the output it gave are long and say little. So the words stay whole, and what the tools were
//! given and gave back is cut, each text to the same length and no further than needed. An event
//! read alone is not cut.

use super::turns::{readable, window};
use serde_json::Value;

/// What a range takes in an answer, in characters.
pub const RANGE_CHARS: usize = 7000;
/// Shorter than this a text says nothing, so a range of very many tool calls takes more.
const LEAST: usize = 100;

/// Cuts what tools were given and gave back in `items`, the events of a range as
/// `commands::show` tells them, so that they take `budget` characters together. Of each text
/// the place stays that has the most of `words`, those last searched for. What is not cut
/// stays as it was recorded, but for empty fields and the id a provider gave the call: these
/// are left out. The agent is named where it is another one than before.
pub fn fit(items: &mut [Value], budget: usize, words: &[String]) {
    let mut long: Vec<usize> = vec![];
    let mut agent = Value::Null;
    for item in items.iter_mut() {
        if item["agent"] == agent {
            item.as_object_mut().expect("an event").remove("agent");
        } else {
            agent = item["agent"].clone();
        }
        if let Some(data) = item["data"].as_object_mut() {
            data.retain(|name, value| !value.is_null() && name != "tool_use_id");
        }
        long.extend(texts(item).iter().map(|text| told(text)));
    }
    let all: usize = items.iter().map(|item| item.to_string().chars().count()).sum();
    let rest = all.saturating_sub(long.iter().sum());
    let most = most(&mut long, budget.saturating_sub(rest));
    for item in items {
        let mut cut = false;
        for text in texts(item).into_iter().filter(|text| told(text) > most) {
            let most = (most * text.chars().count() / told(text)).max(LEAST);
            let low = text.to_lowercase();
            // a place in the text in lower case is one in the text itself only at equal length
            let sought = low.len() == text.len() && words.iter().any(|word| low.contains(word.as_str()));
            *text = if sought { window(text, words, most, None) } else { shorten(&readable(text), most) };
            cut = true;
        }
        if cut {
            item["clipped"] = Value::from(true);
        }
    }
}

/// What a tool was given and gave back in an event: every text in its data, which may be one or
/// may hold more of them.
fn texts(item: &mut Value) -> Vec<&mut String> {
    fn within<'a>(value: &'a mut Value, out: &mut Vec<&'a mut String>) {
        match value {
            Value::String(text) => out.push(text),
            Value::Array(values) => values.iter_mut().for_each(|value| within(value, out)),
            Value::Object(values) => values.values_mut().for_each(|value| within(value, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    if ["tool", "edit"].contains(&item["type"].as_str().unwrap_or_default()) {
        within(&mut item["data"], &mut out);
    }
    out
}

/// How long a text is in an answer, where each quote and end of a line takes two characters.
fn told(text: &str) -> usize {
    Value::from(text).to_string().chars().count()
}

/// How long each of texts so `long` may be to take `room` together.
fn most(long: &mut [usize], room: usize) -> usize {
    long.sort_unstable();
    let mut left = room;
    for (nth, len) in long.iter().enumerate() {
        let share = left / (long.len() - nth);
        if *len > share {
            return share.max(LEAST);
        }
        left -= len;
    }
    usize::MAX
}

/// The beginning and the end of a text: an error stands last.
fn shorten(text: &str, most: usize) -> String {
    let (all, tail) = (text.chars().count(), most / 4);
    if all <= most {
        return text.to_string();
    }
    let head: String = text.chars().take(most - tail).collect();
    let end: String = text.chars().skip(all - tail).collect();
    format!("{head}… [{} more chars] …{end}", all - most)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde_json::json;

    #[rstest]
    #[case(&[10, 20, 30], 60, usize::MAX)]
    #[case(&[1000, 10, 2000], 1010, 500)]
    #[case(&[5000, 5000], 100, LEAST)]
    #[case(&[], 0, usize::MAX)]
    fn the_room_is_shared_by_the_long_ones(#[case] long: &[usize], #[case] room: usize, #[case] each: usize) {
        assert_eq!(most(&mut long.to_vec(), room), each);
    }

    #[test]
    fn words_stay_whole_and_what_tools_said_is_cut_as_far_as_needed() {
        let words = "why does the lamp flicker ".repeat(20);
        let event = |seq: i64, kind: &str, data: Value| json!({"seq": seq, "agent": "codex", "type": kind, "data": data});
        let output = format!("begin {} the last error", "x ".repeat(5000));
        let mut items = vec![
            event(1, "prompt", json!({"prompt": words})),
            event(2, "tool", json!({"tool": "shell", "command": null, "input": "ls", "output": output, "tool_use_id": "call_1", "files": ["a.rs"]})),
            event(3, "edit", json!({"tool": "patch", "input": "{\"path\": \"b.rs\", \"text\": \"one\\ntwo\"}", "output": output})),
            event(4, "reply", json!({"reply": words})),
        ];
        items[3]["agent"] = json!("claude");
        fit(&mut items, 4000, &[]);
        let size: usize = items.iter().map(|item| item.to_string().chars().count()).sum();
        assert!((3500..4100).contains(&size), "{size}");
        assert_eq!((&items[0]["data"]["prompt"], &items[3]["data"]["reply"]), (&json!(words), &json!(words)));
        assert_eq!(items[1]["data"].as_object().unwrap().keys().collect::<Vec<_>>(), ["files", "input", "output", "tool"]);
        let cut = items[1]["data"]["output"].as_str().unwrap();
        assert!(cut.starts_with("begin x") && cut.ends_with("the last error") && cut.contains("more chars] …"), "{cut}");
        assert_eq!(items[2]["data"]["input"], "{\"path\": \"b.rs\", \"text\": \"one\\ntwo\"}", "a short text stays as it is");
        assert_eq!(items.iter().map(|item| item["clipped"] == true).collect::<Vec<_>>(), [false, true, true, false]);
        assert_eq!(items.iter().map(|item| item["agent"].as_str()).collect::<Vec<_>>(), [Some("codex"), None, None, Some("claude")]);
    }

    #[test]
    fn tool_data_keeps_its_structure_and_commits_are_left_alone() {
        let long = "line ".repeat(3000);
        let mut items = vec![
            json!({"seq": 1, "type": "edit", "data": {"tool": "Write", "input": {"file_path": "a.rs", "content": long, "edits": [{"new": long}]}, "output": {"ok": true}}}),
            json!({"seq": 2, "type": "commit", "data": {"sha": "abc", "summary": long}}),
        ];
        fit(&mut items, 20_000, &[]);
        let input = &items[0]["data"]["input"];
        assert_eq!((&input["file_path"], &items[0]["data"]["output"]["ok"]), (&json!("a.rs"), &json!(true)));
        for text in [&input["content"], &input["edits"][0]["new"]] {
            assert!((1000..3000).contains(&text.as_str().unwrap().len()), "{}", text.as_str().unwrap().len());
        }
        assert_eq!((&items[1]["data"]["summary"], &items[1]["clipped"]), (&json!(long), &Value::Null));
    }

    #[test]
    fn escapes_count_as_a_part_of_the_text() {
        let output = "\"\n".repeat(5000);
        let mut items = vec![json!({"seq": 1, "type": "tool", "data": {"tool": "shell", "output": output}})];
        fit(&mut items, 4000, &[]);
        let size = items[0].to_string().chars().count();
        assert!((3500..4200).contains(&size), "{size}");
    }

    #[test]
    fn a_long_text_is_cut_around_what_was_searched_for() {
        let output = format!("begin {} the valve stood at 17 degrees {} end", "x ".repeat(4000), "y ".repeat(4000));
        let mut items = vec![json!({"seq": 1, "type": "prompt", "data": {"prompt": "go"}}), json!({"seq": 2, "type": "tool", "data": {"tool": "shell", "output": output}})];
        fit(&mut items, 1000, &["valve".to_string(), "degrees".to_string()]);
        let cut = items[1]["data"]["output"].as_str().unwrap();
        assert!(cut.contains("the valve stood at 17 degrees") && cut.chars().count() < 1000, "{cut}");
        assert_eq!(items[1]["clipped"], true);
    }
}
