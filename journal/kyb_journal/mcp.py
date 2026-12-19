# KYB (Know Your Business) — session journal prototype: read-only MCP server over stdio
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""`kyb-journal mcp`: newline-delimited JSON-RPC on stdin/stdout. The agent starts it in its
project directory; it serves only that project's journal and never writes."""

from __future__ import annotations

import json
import sys

from . import commands
from .gitstore import Repo

TOOLS = [
    {"name": "journal_search", "description": "Search this project's local session journal and get the matching turns back: the request, the matched events (replies, tool results, edits) with the events around them, the files edited and the commits made, with the date; the newest turns win ties. Long turns are cut to the part around the match; journal_show gives the whole turn. Words match whole words or prefixes, and meaning when the embedding model is installed; qualifiers: file:PATH agent:NAME after:2d session:ID type:prompt|reply|edit|tool|commit. Search in the language the conversation was held in, and by exact identifiers.",
     "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["q"]}},
    {"name": "journal_recent", "description": "The latest sessions in this project: first prompt, files edited, commits made.",
     "inputSchema": {"type": "object", "properties": {"limit": {"type": "integer"}}}},
    {"name": "journal_show", "description": "Events of one session in order, optionally a range of event numbers.",
     "inputSchema": {"type": "object", "properties": {"session": {"type": "string"}, "start": {"type": "integer"}, "end": {"type": "integer"}}, "required": ["session"]}},
    {"name": "journal_why", "description": "Why a line of code is what it is: git blame -> commit -> the session, prompts and edits that produced it.",
     "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}, "line": {"type": "integer"}}, "required": ["path", "line"]}},
]


def _call(repo: Repo, name: str, a: dict):
    if name == "journal_search":
        return commands.search_turns(repo, a["q"], int(a.get("limit") or 5))
    if name == "journal_recent":
        return commands.recent(repo, int(a.get("limit") or 5))
    if name == "journal_show":
        return commands.show(repo, a["session"], int(a.get("start") or 1), a.get("end"))
    if name == "journal_why":
        return commands.why(repo, commands.repo_path(repo, a["path"], str(repo.top)), int(a["line"]))
    raise KeyError(name)


def serve(cwd: str = ".") -> None:
    repo = Repo.find(cwd)
    for line in sys.stdin:
        if not line.strip():
            continue
        try:
            msg = json.loads(line)
        except (ValueError, RecursionError):
            msg = None
        if not isinstance(msg, dict):
            sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "parse error"}}) + "\n")
            sys.stdout.flush()
            continue
        mid, method, params = msg.get("id"), msg.get("method"), msg.get("params")
        params = params if isinstance(params, dict) else {}
        if mid is None:
            continue  # notifications need no answer
        if method == "initialize":
            result = {"protocolVersion": params.get("protocolVersion", "2025-06-18"), "capabilities": {"tools": {}},
                      "serverInfo": {"name": "kyb-journal", "version": "0.1.0-prototype"}}
        elif method == "tools/list":
            result = {"tools": TOOLS}
        elif method == "tools/call":
            try:
                data = _call(repo, params.get("name", ""), params.get("arguments") or {})
                result = {"content": [{"type": "text", "text": json.dumps(data, ensure_ascii=False, indent=1)}]}
            except Exception as e:  # noqa: BLE001 - reported to the agent as a tool error
                result = {"content": [{"type": "text", "text": f"error: {e}"}], "isError": True}
        else:
            sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": f"unknown method {method}"}}) + "\n")
            sys.stdout.flush()
            continue
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": result}, ensure_ascii=False) + "\n")
        sys.stdout.flush()
