/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! `kyb-server journal mcp`: newline-delimited JSON-RPC on stdin/stdout. The agent starts it
//! in its project directory; it serves only that project's journal and never writes events.

use super::git::Repo;
use super::{commands, index, search, turns};
use crate::embed::Embedder;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn tools() -> Value {
    json!([
        {"name": "journal_search", "description": "Search this project's local session journal (what agents asked, answered, ran and saw here) and get the matching turns back: the request, the matched events (replies, tool calls with their output, edits) with the events around them, the files edited and the commits made, with the date; the newest turns win ties. Long turns are cut to the part around the match; journal_show gives the whole turn. Words match whole words or prefixes, and meaning when the embedding model is installed; qualifiers: file:PATH agent:NAME after:2d session:ID type:prompt|reply|edit|tool|commit. A checkout sees its own branch's work, the default branch up to its HEAD and sessions whose commits its history holds; scope:all searches every worktree and branch. Search by exact identifiers too: flags, error messages, file names.",
         "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["q"]}},
        {"name": "journal_recent", "description": "The latest sessions in this project: first prompt, files edited, commits made.",
         "inputSchema": {"type": "object", "properties": {"limit": {"type": "integer"}}}},
        {"name": "journal_show", "description": "Events of one session in order, optionally a range of event numbers; a long answer stops early and says where to continue. Only the events this checkout sees; all:true for every branch's.",
         "inputSchema": {"type": "object", "properties": {"session": {"type": "string"}, "start": {"type": "integer"}, "end": {"type": "integer"}, "all": {"type": "boolean"}}, "required": ["session"]}},
        {"name": "journal_why", "description": "Why a line of code is what it is: git blame -> commit -> the session, prompts and edits that produced it. Only the events this checkout sees; all:true for every branch's.",
         "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}, "line": {"type": "integer"}, "all": {"type": "boolean"}}, "required": ["path", "line"]}},
        {"name": "journal_digest", "description": "One session condensed: its requests, final reply, commits, files edited and the errors it ran into - for deciding what verified fact is worth keeping in the shared KYB base.",
         "inputSchema": {"type": "object", "properties": {"session": {"type": "string"}, "all": {"type": "boolean"}}, "required": ["session"]}}
    ])
}

fn int(a: &Value, k: &str) -> Option<i64> {
    match &a[k] {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// `"all": true`: every branch's events, as `scope:all` in a search.
fn all(a: &Value) -> bool {
    a["all"].as_bool() == Some(true)
}

fn text(a: &Value, k: &str) -> Result<String> {
    a[k].as_str().map(String::from).ok_or_else(|| anyhow!("{k} is required"))
}

struct Server {
    repo: Repo,
    embedder: Option<Option<(Embedder, String)>>,
}

impl Server {
    fn call(&mut self, name: &str, a: &Value) -> Result<Value> {
        let db = index::open(&self.repo)?;
        Ok(match name {
            "journal_search" => {
                let emb = self.embedder.get_or_insert_with(search::load_embedder);
                let emb = emb.as_mut().map(|(e, s)| (e, s.as_str()));
                Value::from(turns::search_turns(&db, &text(a, "q")?, int(a, "limit").unwrap_or(5).max(1) as usize, emb)?)
            }
            "journal_recent" => Value::from(commands::recent(&db, int(a, "limit").unwrap_or(5).max(1) as usize)?),
            "journal_show" => {
                let session = text(a, "session")?;
                let seen = if all(a) { None } else { Some(commands::seen(&db, &session)?) };
                Value::from(commands::show(&self.repo, &session, int(a, "start").unwrap_or(1), int(a, "end"), seen.as_ref()))
            }
            "journal_why" => {
                let path = commands::repo_path(&self.repo, &text(a, "path")?, &self.repo.top);
                commands::why_in(&self.repo, &db, &path, int(a, "line").ok_or_else(|| anyhow!("line is required"))?.max(1) as u32, all(a))
            }
            "journal_digest" => commands::digest(&db, &text(a, "session")?, all(a))?,
            other => return Err(anyhow!("unknown tool {other}")),
        })
    }

    fn answer(&mut self, msg: &Value) -> Option<Value> {
        let id = msg.get("id")?.clone();
        if id.is_null() {
            return None; // notifications need no answer
        }
        let params = msg["params"].clone();
        let result = match msg["method"].as_str().unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "kyb-journal", "version": env!("CARGO_PKG_VERSION")}
            }),
            "tools/list" => json!({"tools": tools()}),
            "tools/call" => match self.call(params["name"].as_str().unwrap_or(""), &params["arguments"]) {
                // compact: the size the search budget counts is the size the agent reads
                Ok(data) => json!({"content": [{"type": "text", "text": serde_json::to_string(&data).unwrap_or_default()}]}),
                Err(e) => json!({"content": [{"type": "text", "text": format!("error: {e:#}")}], "isError": true}),
            },
            "ping" => json!({}),
            other => {
                return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("unknown method {other}")}}))
            }
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

pub fn serve(repo: Repo) -> Result<()> {
    let mut server = Server { repo, embedder: None };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) if msg.is_object() => server.answer(&msg),
            _ => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}})),
        };
        if let Some(r) = reply {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}
