/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What an agent may do with this server, as `kyb_brief` tells it.
//!
//! The server knows the token and the registration, and refuses what they do not allow. It
//! cannot know that the owner wrote "KYB: local only" into a project file. An agent that has
//! read such a line may still overlook it before a write, so the tool asks for the line word
//! for word and says what follows from it. The line goes into no log and into no request to
//! the API behind the tools.

use serde_json::{json, Value};

/// The argument of `kyb_brief` that holds the line.
pub const OWNER_SAYS: &str = "owner_says";

/// So much of the line is said back: a whole paragraph, as the ban may stand at its end.
const LINE: usize = 2000;

pub fn schema() -> Value {
    json!({"type": "string", "description": "The line of your instructions that says KYB may not be used freely in this \
project, copied word for word. It may be an order (\"do not write to KYB\", \"ask me first\") or a plain statement (\"KYB: \
local only\", \"you have read-only access to KYB\"). Read through the project file, your global file and what the user said. \
\"none\" when there is no such line."})
}

/// `access` of the brief: `write` or `read`, or what a limit of the owner means here.
pub fn access(may_write: bool, args: &Value) -> String {
    let role = if may_write { "write" } else { "read" };
    match args.get(OWNER_SAYS).filter(|said| !said.is_null()) {
        None if may_write => "write, unless your instructions limit KYB in this project: look there for such a line before your next call".into(),
        None => role.into(),
        Some(said) => match line(said) {
            None => role.into(),
            Some(line) => {
                let besides = if may_write { "" } else { "read. Besides, " };
                format!(
                    "{besides}your instructions limit KYB here: \"{line}\". Keep to it for the whole session. Local only: use \
                     no other tool of this server, not even to read. Read-only or no writes: make none, claims and \
                     verification included, and report what should change. Ask first: say what you would write and ask, \
                     before you write"
                )
            }
        },
    }
}

/// The line a model gave, or nothing where it says that there is none. Several come as a list.
fn line(said: &Value) -> Option<String> {
    let text = match said {
        Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" / "),
        Value::String(text) => text.clone(),
        _ => return None,
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '“' | '”' | '«' | '»' | ' '));
    let none = ["", "none", "no", "nothing", "no such line", "no limit", "n/a", "na", "null", "[]"];
    if none.contains(&text.trim_end_matches('.').to_lowercase().as_str()) {
        return None;
    }
    Some(match text.char_indices().nth(LINE) {
        Some((end, _)) => format!("{}… (cut here, the whole of it counts)", &text[..end]),
        None => text.into(),
    })
}

#[cfg(test)]
#[path = "mcp_limits_tests.rs"]
mod tests;
