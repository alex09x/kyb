/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! The tool `kyb_edit`: the changes to an entry instead of the whole of it, see `edit_api.rs`.

use super::{key_segment, require, text_arg, whole_list, Call};
use serde_json::{json, Map, Value};

/// What a model may put beside `key` when it has one change and forgets the list around it.
const PARTS: [&str; 4] = ["old", "new", "append", "section"];

pub fn plan(args: &Value) -> Result<Call, String> {
    require(args, &["key", "base"])
        .map_err(|e| format!("{e}. base is the sha of the version you read, from kyb_get, kyb_query or your last write"))?;
    let mut body = json!({"base": text_arg(args, "base"), "edits": edits(args)?});
    for name in ["title", "event_date", "origin"] {
        match args.get(name) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => body[name] = json!(s),
            Some(_) => return Err(format!("`{name}` must be a string")),
        }
    }
    for name in ["tags", "refs"] {
        if args.get(name).is_some_and(|v| !v.is_null()) {
            body[name] = json!(whole_list(args, name)?);
        }
    }
    Ok(Call { method: "POST", path: format!("/knowledge/{}/edit", key_segment(args)), query: Vec::new(), body: Some(body) })
}

/// What a tool needs that takes a whole entry. A call cut short by the limit on an answer comes
/// without its last arguments, and the same call again would be cut short again.
pub fn require_whole(args: &Value, keys: &[&str]) -> Result<(), String> {
    require(args, keys).map_err(|e| match text_arg(args, "body") {
        Some(_) => e,
        None => format!(
            "{e}. Nothing was written. If your answer was cut short because the text is long, send a change with kyb_edit, \
             and a new entry in parts: the first with this tool, each further one with kyb_edit {{append}}"
        ),
    })
}

/// `base` of the tools that replace an incident or a task as a whole.
pub fn base() -> Value {
    json!({"type": "string", "description": "for a rewrite: the sha of the version you read. Refused if it has changed since"})
}

/// The list of changes, however a model wraps it: a list, one change, or either of them as text.
fn edits(args: &Value) -> Result<Value, String> {
    let given = match args.get("edits") {
        Some(Value::String(text)) if !text.trim().is_empty() => {
            serde_json::from_str(text).map_err(|e| format!("`edits` must be a list of changes, and as text it is no JSON: {e}"))?
        }
        None | Some(Value::Null | Value::String(_)) => {
            let one: Map<String, Value> = PARTS.iter().filter_map(|name| Some((name.to_string(), args.get(*name)?.clone()))).collect();
            json!(if one.is_empty() { vec![] } else { vec![one] })
        }
        Some(list) => list.clone(),
    };
    match given {
        Value::Array(_) => Ok(given),
        Value::Object(_) => Ok(json!([given])),
        _ => Err("`edits` must be a list of changes: {old, new}, {append} or {section, new}".into()),
    }
}

pub fn tool() -> Value {
    let list = |what: &str| json!({"type": "array", "items": {"type": "string"}, "description": what});
    let text = |what: &str| json!({"type": "string", "description": what});
    json!({
        "name": "kyb_edit",
        "description": "Change parts of an entry, incident or task you have read by sending only the \
changes: a value, a line to add, the text under a heading. Use it instead of kyb_add for every update that \
leaves most of the entry as it is, and for a long entry always. All edits are made or none. An entry says how \
things are now and is no log of sessions. Changed, right: {old: 'timeout 30 s', new: 'timeout 45 s: the provider \
answers slowly'}. Wrong: {append: '2026-07-02: the timeout was raised to 45 s'}, it leaves the reader with both. \
New, right: {append: 'Retries: five, 10 s apart.'}. Wrong: {append: '2026-07-02: the owner asked for retries, five \
were added'}. Leave the former value out: history keeps it, with its day and author. Only the timeline of an \
incident is made of dated lines. It is saved only when the answer has changed=true and a new sha. `now` shows \
the changed places, `old_value_still_in` where a value you replaced still stands. On HTTP 409 nothing was \
written, and the answer says what to do.",
        "inputSchema": {"type": "object", "required": ["key", "base", "edits"], "properties": {
            "key": {"type": "string"},
            "base": text("the sha of the version you read: from kyb_get, kyb_query or your last write to this key"),
            "edits": {"type": "array", "description": "each is {old, new}, {append} or {section, new}",
                "items": {"type": "object", "properties": {
                    "old": text("text as it stands in the entry, enough of it to stand there once"),
                    "new": text("what takes its place; empty takes it out"),
                    "append": text("text to add at the end, for what the entry does not cover yet"),
                    "section": text("a heading or label of the entry, such as Ports. With append or old: do it \
there. With new alone: rewrite the text under it"),
                }}},
            "title": text("a new headline, when the old one no longer holds"),
            "tags": list("the whole new list. Left out, the stored ones stay"),
            "refs": list("the whole new list. Left out, the stored ones stay"),
            "event_date": text("YYYY-MM-DD. Left out, the stored one stays; empty clears it"),
            "origin": {"type": "string", "enum": ["untrusted", "own"], "description": "as in kyb_add"},
        }},
    })
}

#[cfg(test)]
#[path = "mcp_edit_tests.rs"]
mod tests;
