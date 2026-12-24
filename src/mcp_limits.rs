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
//! for word and says what follows from it. Whether the line still sets a limit is for the agent
//! to read: "the freeze is over" is such a line too. It goes into no log and into no request to
//! the API behind the tools.

use serde_json::{json, Value};

/// The argument of `kyb_brief` that holds the line.
pub const OWNER_SAYS: &str = "owner_says";

/// So much of the line is said back: a whole paragraph, as the ban may stand at its end.
const LINE: usize = 2000;

pub fn schema() -> Value {
    json!({"type": "string", "description": "The line of your instructions that says KYB may not be used freely in this \
project, copied word for word in its own language. It may be an order (\"do not write to KYB\", \"ask me first\") or a plain \
statement of how things are (\"KYB: local only\", \"you have read-only access to KYB\", \"the shared base is for reading \
here\", \"others keep its entries up\", \"nobody writes to KYB from this project any more\"). Read through the project file, \
your global file and what the user said. \"none\" when there is no such line."})
}

/// Said to an agent that found no limit: one told as a fact is easily read over.
const LOOK_AGAIN: &str = "write, as you found no limit in your instructions. Look at them once more before your first write: a line \
that calls KYB or the shared base read-only, local only or not to be written to is a limit, also when it only states a fact";

/// `access` of the brief: `write` or `read`, or what a limit of the owner means here.
pub fn access(may_write: bool, args: &Value) -> String {
    let role = if may_write { "write" } else { "read" };
    match args.get(OWNER_SAYS).filter(|said| !said.is_null()) {
        None if may_write => "write, unless your instructions limit KYB in this project: look there for such a line before your next call".into(),
        None => role.into(),
        Some(said) => match line(said) {
            None if may_write => LOOK_AGAIN.into(),
            None => role.into(),
            Some(line) => {
                let (besides, free) = if may_write {
                    ("", ". None of these for this project, or a limit that is over? Then write as usual, and keep to whatever else it asks")
                } else {
                    ("read. Besides, ", "")
                };
                // told as questions: an agent took "KYB is only read here: make no write" for what its owner had said
                format!(
                    "{besides}your instructions say of KYB here: \"{line}\". This holds for the whole session, whatever the tools \
                     allow. Does it say, as an order or as a plain fact, that KYB is out or local only? Then use no other tool of \
                     this server, not even to read. That KYB is only read here, is frozen or is kept up by others? Then make no \
                     write, claims and verification included, and report what should change. That you have to ask first? Then \
                     say what you would write and ask, before you write{free}"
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
