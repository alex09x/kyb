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
import os
import time
from contextlib import closing
from pathlib import Path

from . import index
from .gitstore import Repo
from .redact import redact_obj

TOOL_OUTPUT_LIMIT = int(os.environ.get("KYB_JOURNAL_TOOL_CHARS") or 2000)
EDIT_TOOLS = {"Edit", "Write", "MultiEdit", "NotebookEdit"}
# a work-tree snapshot writes file contents into git objects without redaction: opt-in only
SNAPSHOTS = os.environ.get("KYB_JOURNAL_SNAPSHOTS") == "1"
# redaction is off in the prototype (owner's call, 2026-12-18: test the journal as it is first);
# KYB_JOURNAL_REDACT=1 turns it on. The store is private and never pushed either way.
REDACT = os.environ.get("KYB_JOURNAL_REDACT") == "1"


def _redact(obj):
    return redact_obj(obj) if REDACT else (obj, 0)
LINK_WINDOW_S = 6 * 3600


def _is_prompt(m: dict) -> bool:
    """A user message that starts a turn: plain text, or content blocks with text/images,
    not the tool results Claude Code also sends with role user."""
    c = m.get("content")
    if isinstance(c, str):
        return True
    return isinstance(c, list) and any(isinstance(p, dict) and p.get("type") in ("text", "image") for p in c) \
        and not any(isinstance(p, dict) and p.get("type") == "tool_result" for p in c)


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
        if m.get("role") == "user" and _is_prompt(m):
            texts = []
        elif m.get("role") == "assistant" and isinstance(m.get("content"), list):
            texts += [p.get("text", "") for p in m["content"] if isinstance(p, dict) and p.get("type") == "text"]
    return "\n\n".join(t for t in texts if t.strip())


def _clip(v, limit: int = TOOL_OUTPUT_LIMIT):
    s = v if isinstance(v, str) else json.dumps(v, ensure_ascii=False)
    return s if len(s) <= limit else s[:limit] + f"… [{len(s) - limit} more chars]"


def _rel(repo: Repo, f: str) -> str:
    p = Path(f)
    if p.is_absolute():
        rp = p.resolve()
        if rp.is_relative_to(repo.top.resolve()):
            return str(rp.relative_to(repo.top.resolve()))
    return f


def record(agent: str, hook: str, payload: dict) -> str | None:
    """Write one event for a hook payload; returns the event commit, or None for other hooks."""
    repo = Repo.find(payload.get("cwd") or ".")
    session = str(payload.get("session_id") or "unknown")
    head, branch = repo.head()
    if hook == "UserPromptSubmit":
        kind, data = "prompt", {"prompt": payload.get("prompt", "")}
    elif hook == "PostToolUse":
        tool = payload.get("tool_name", "")
        ti = payload.get("tool_input") or {}
        files = [_rel(repo, ti[k]) for k in ("file_path", "notebook_path") if isinstance(ti, dict) and isinstance(ti.get(k), str)]
        kind = "edit" if tool in EDIT_TOOLS else "tool"
        # structured values are redacted as structures (credential-like keys masked whole),
        # then serialized and clipped: clipping first could cut a secret's end marker
        data = {"tool": tool, "tool_use_id": payload.get("tool_use_id"), "files": files,
                "command": ti.get("command") if isinstance(ti, dict) and tool == "Bash" else None,
                "input": ti, "output": payload.get("tool_response", "")}
    elif hook == "Stop":
        kind, data = "reply", {"reply": _last_reply(payload.get("transcript_path"))}
    else:
        return None
    data, masked = _redact(data)
    if kind in ("edit", "tool"):
        data["input"], data["output"] = _clip(data["input"], 800), _clip(data["output"])
    branch, mb = _redact(branch)
    ev = {"v": 1, "type": kind, "session": session, "seq": 0, "agent": agent, "at": int(time.time()),
          "head": head, "branch": branch, "worktree": repo.worktree_id, "data": data, "redacted": masked + mb}
    commit = repo.append(session, ev, with_snapshot=(kind == "reply" and SNAPSHOTS))
    with closing(index.connect(repo)) as db:
        index.add(db, commit, ev)
    return commit


def _commit_event(repo: Repo, session: str, head: str, branch: str, changed: set[str], first: int, last: int) -> dict:
    data, masked = _redact({"commit": head, "files": sorted(changed), "events": [first, last],
                            "summary": repo.git("log", "-1", "--format=%s", head).strip()})
    br, mb = _redact(branch)
    return {"v": 1, "type": "commit", "session": session, "seq": 0, "agent": "git", "at": int(time.time()),
            "head": head, "branch": br, "worktree": repo.worktree_id, "data": data, "redacted": masked + mb}


def _recover_commit_event(repo: Repo, head: str, branch: str, changed: set[str], note: str) -> str | None:
    try:
        n = json.loads(note)
        session, (first, last) = n["session"], n["events"]
    except (ValueError, KeyError, TypeError):
        return None
    with closing(index.connect(repo)) as db:
        if db.execute("SELECT 1 FROM events WHERE session = ? AND type = 'commit' AND head = ?", (session, head)).fetchone():
            return None
        ev = _commit_event(repo, session, head, branch, changed, first, last)
        commit = repo.append(session, ev)
        index.add(db, commit, ev)
        return commit


def link_commit(repo: Repo) -> str | None:
    """git post-commit: tie HEAD to the session that made it, or leave it unlinked.

    The session must have worked in this same worktree recently, have events since its last
    linked commit, and have edited at least one of the files this commit changes."""
    head, branch = repo.head()
    # -z: paths with spaces, tabs or non-ASCII characters come through unquoted
    changed = set(repo.git("diff-tree", "-z", "--root", "--no-commit-id", "--name-only", "-r", "-m", "--first-parent",
                           head, check=False).split("\0")) - {""}
    if not changed:
        return None  # an empty commit is attributed to nobody
    existing = repo.read_note(head)
    if existing:
        # already attributed: never overwrite, but finish a link whose commit event is missing
        # (the note is written first, so a crash in between leaves exactly this state)
        return _recover_commit_event(repo, head, branch, changed, existing)
    with closing(index.connect(repo)) as db:
        candidates = [r[0] for r in db.execute(
            "SELECT session FROM events WHERE worktree = ? AND type != 'commit' AND at >= ?"
            " GROUP BY session ORDER BY MAX(at) DESC", (repo.worktree_id, int(time.time()) - LINK_WINDOW_S))]
        for session in candidates:
            # the last commit this session is linked to, by its note (a failed note leaves no link)
            since = 0
            for (seq, txt) in db.execute("SELECT seq, head FROM events WHERE session = ? AND type = 'commit' ORDER BY seq DESC",
                                         (session,)):
                if repo.read_note(txt):
                    since = seq
                    break
            rows = db.execute("SELECT seq, type, files FROM events WHERE session = ? AND seq > ? AND type != 'commit'",
                              (session, since)).fetchall()
            edited = {f for _, t, fs in rows if t == "edit" for f in index.files_of(fs)}
            if not rows or not (edited & changed):
                continue  # only a session that edited one of this commit's files can claim it
            first, last = min(s for s, _, _ in rows), max(s for s, _, _ in rows)
            # the note first: if it fails, no commit event marks these events as linked
            repo.note(head, json.dumps({"kyb_journal": 1, "session": session, "events": [first, last]}), force=False)
            ev = _commit_event(repo, session, head, branch, changed, first, last)
            commit = repo.append(session, ev)
            index.add(db, commit, ev)
            return commit
    return None
