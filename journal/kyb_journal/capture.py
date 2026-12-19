# KYB (Know Your Business) — session journal prototype: what the agent hooks record
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Turn agent hook payloads (Claude Code's UserPromptSubmit, PostToolUse, Stop) and git's
post-commit into journal events. Every string is redacted before it is written."""

from __future__ import annotations

import json
import time
from pathlib import Path

from . import index
from .gitstore import Repo
from .redact import redact_obj

TOOL_OUTPUT_LIMIT = 2000
EDIT_TOOLS = {"Edit", "Write", "MultiEdit", "NotebookEdit"}


def _next_seq(repo: Repo, session: str) -> int:
    tip = repo.tip(repo.ref_for(session))
    if not tip:
        return 1
    raw = repo.git("show", f"{tip}:event.json", check=False)
    return (json.loads(raw).get("seq", 0) + 1) if raw else 1


def _last_reply(transcript: str | None) -> str:
    """The assistant's text since the last user prompt, from a Claude Code transcript."""
    if not transcript or not Path(transcript).is_file():
        return ""
    texts: list[str] = []
    for line in Path(transcript).read_text(errors="replace").splitlines():
        try:
            d = json.loads(line)
        except json.JSONDecodeError:
            continue
        m = d.get("message") or {}
        c = m.get("content")
        if m.get("role") == "user" and isinstance(c, str):
            texts = []
        elif m.get("role") == "assistant" and isinstance(c, list):
            texts += [p.get("text", "") for p in c if isinstance(p, dict) and p.get("type") == "text"]
    return "\n\n".join(t for t in texts if t.strip())


def _clip(v, limit: int = TOOL_OUTPUT_LIMIT):
    s = v if isinstance(v, str) else json.dumps(v, ensure_ascii=False)
    return s if len(s) <= limit else s[:limit] + f"… [{len(s) - limit} more chars]"


def record(agent: str, hook: str, payload: dict) -> str | None:
    """Write one event for a hook payload; returns the event commit, or None when not in a repo."""
    repo = Repo.find(payload.get("cwd") or ".")
    session = str(payload.get("session_id") or "unknown")
    head, branch = repo.head()
    data: dict = {}
    if hook == "UserPromptSubmit":
        kind, data = "prompt", {"prompt": payload.get("prompt", "")}
    elif hook == "PostToolUse":
        tool = payload.get("tool_name", "")
        ti = payload.get("tool_input") or {}
        files = [ti[k] for k in ("file_path", "notebook_path") if isinstance(ti.get(k), str)]
        files = [str(Path(f).resolve().relative_to(repo.top)) if Path(f).is_absolute() and str(Path(f).resolve()).startswith(str(repo.top)) else f for f in files]
        kind = "edit" if tool in EDIT_TOOLS else "tool"
        # redact the whole input and output first, clip afterwards: clipping first could
        # cut a secret's end marker so the pattern no longer matches what is kept
        raw_in = ti if isinstance(ti, str) else json.dumps(ti, ensure_ascii=False)
        out = payload.get("tool_response", "")
        raw_out = out if isinstance(out, str) else json.dumps(out, ensure_ascii=False)
        data = {"tool": tool, "tool_use_id": payload.get("tool_use_id"), "files": files,
                "command": ti.get("command") if tool == "Bash" else None, "input": raw_in, "output": raw_out}
    elif hook == "Stop":
        kind, data = "reply", {"reply": _last_reply(payload.get("transcript_path"))}
    else:
        return None
    data, masked = redact_obj(data)
    if kind in ("edit", "tool"):
        data["input"], data["output"] = _clip(data["input"], 800), _clip(data["output"])
    branch, mb = redact_obj(branch)
    ev = {"v": 1, "type": kind, "session": session, "seq": _next_seq(repo, session), "agent": agent,
          "at": int(time.time()), "head": head, "branch": branch, "data": data, "redacted": masked + mb}
    commit = repo.append(session, ev, with_snapshot=(kind == "reply"))
    index.add(index.connect(repo), commit, ev)
    return commit


def link_commit(repo: Repo, window_s: int = 6 * 3600) -> str | None:
    """git post-commit: tie HEAD to the most recently active session's events since its last commit."""
    head, branch = repo.head()
    db = index.connect(repo)
    row = db.execute("SELECT session FROM events WHERE type != 'commit' AND at >= ? ORDER BY at DESC LIMIT 1",
                     (int(time.time()) - window_s,)).fetchone()
    if not row:
        return None
    session = row[0]
    since = db.execute("SELECT COALESCE(MAX(seq), 0) FROM events WHERE session = ? AND type = 'commit'", (session,)).fetchone()[0]
    first, last = db.execute("SELECT MIN(seq), MAX(seq) FROM events WHERE session = ? AND seq > ?", (session, since)).fetchone()
    files = repo.git("diff-tree", "--no-commit-id", "--name-only", "-r", head, check=False).split()
    data, masked = redact_obj({"commit": head, "files": files, "events": [first, last],
                               "summary": repo.git("log", "-1", "--format=%s", head).strip()})
    branch, mb = redact_obj(branch)
    ev = {"v": 1, "type": "commit", "session": session, "seq": _next_seq(repo, session), "agent": "git",
          "at": int(time.time()), "head": head, "branch": branch, "data": data, "redacted": masked + mb}
    commit = repo.append(session, ev)
    index.add(db, commit, ev)
    repo.note(head, json.dumps({"kyb_journal": 1, "session": session, "events": [first, last], "event_commit": commit}))
    return commit
