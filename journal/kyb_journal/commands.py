# KYB (Know Your Business) — session journal prototype: read commands (search, recent, show, why)
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Read side shared by the CLI and the MCP server. Every function returns plain data."""

from __future__ import annotations

import json
import time

from . import index
from .gitstore import JOURNAL_PREFIX, Repo


def search(repo: Repo, q: str, limit: int = 10) -> list[dict]:
    rows = index.search(index.connect(repo), q, limit)
    return [{"session": r["session"], "seq": r["seq"], "type": r["type"], "agent": r["agent"],
             "at": time.strftime("%Y-%m-%d %H:%M", time.localtime(r["at"])), "files": r["files"],
             "snippet": r["snip"], "commit": r["commit_sha"][:12]} for r in rows]


def recent(repo: Repo, limit: int = 5) -> list[dict]:
    db = index.connect(repo)
    out = []
    for (session, start, end, n) in db.execute(
            "SELECT session, MIN(at), MAX(at), COUNT(*) FROM events GROUP BY session ORDER BY MAX(at) DESC LIMIT ?", (limit,)):
        first = db.execute("SELECT text FROM events WHERE session = ? AND type = 'prompt' ORDER BY seq LIMIT 1", (session,)).fetchone()
        commits = [r[0] for r in db.execute("SELECT text FROM events WHERE session = ? AND type = 'commit' ORDER BY seq", (session,))]
        files = sorted({f for (fs,) in db.execute("SELECT files FROM events WHERE session = ? AND type = 'edit'", (session,)) for f in (fs or "").split()})
        out.append({"session": session, "from": time.strftime("%Y-%m-%d %H:%M", time.localtime(start)),
                    "to": time.strftime("%Y-%m-%d %H:%M", time.localtime(end)), "events": n,
                    "first_prompt": (first[0][:300] if first else ""), "commits": commits, "files_edited": files[:30]})
    return out


def show(repo: Repo, session: str, start: int = 1, end: int | None = None) -> list[dict]:
    ref = repo.ref_for(session) if not session.startswith(JOURNAL_PREFIX) else session
    return [dict(ev, commit=sha[:12]) for sha, ev in repo.events(ref) if start <= ev["seq"] <= (end or 10 ** 9)]


def why(repo: Repo, path: str, line: int) -> dict:
    """Line -> commit (git blame) -> note -> session events; plus the last edit event for the file."""
    blame = repo.git("blame", "-L", f"{line},{line}", "--porcelain", "--", path, check=False)
    if not blame:
        return {"error": f"cannot blame {path}:{line}"}
    commit = blame.split()[0]
    out: dict = {"file": path, "line": line, "commit": commit,
                 "subject": repo.git("log", "-1", "--format=%s", commit, check=False).strip()}
    note = repo.read_note(commit)
    if note:
        try:
            n = json.loads(note)
            out["session"] = n["session"]
            first, last = n["events"]
            evs = show(repo, n["session"], first or 1, last)
            out["prompts"] = [e["data"].get("prompt", "")[:500] for e in evs if e["type"] == "prompt"]
            out["edits"] = [{"seq": e["seq"], "tool": e["data"].get("tool"), "files": e["data"].get("files")}
                            for e in evs if e["type"] == "edit" and path in (e["data"].get("files") or [])]
        except (ValueError, KeyError):
            out["note"] = note
    else:
        out["session"] = None
    return out
