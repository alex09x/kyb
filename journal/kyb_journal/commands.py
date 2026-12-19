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
import os
import time
from contextlib import closing
from pathlib import Path

from . import index
from .gitstore import JOURNAL_PREFIX, Repo


def _when(t: int) -> str:
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(t))


def search(repo: Repo, q: str, limit: int = 10) -> list[dict]:
    with closing(index.connect(repo)) as db:
        rows = index.search(db, q, limit)
    # "event" is the journal's own record id; "code_commit" is the project commit, for commit events
    return [{"session": r["session"], "seq": r["seq"], "type": r["type"], "agent": r["agent"], "at": _when(r["at"]),
             "files": index.files_of(r["files"]), "snippet": r["snip"], "event": r["commit_sha"][:12],
             **({"code_commit": r["head"][:12]} if r["type"] == "commit" else {})} for r in rows]


# 12000 measured best on the private MemROI lab (4000 cut facts from the tail of long turns)
TURN_TEXT_LIMIT = int(os.environ.get("KYB_JOURNAL_TURN_CHARS") or 12000)


def search_turns(repo: Repo, q: str, limit: int = 5) -> list[dict]:
    """Search events, return whole turns: from the prompt that opened the turn of each hit up to
    the next prompt, with the request, the reply, the files edited and the commits made, so the
    reader gets the question and its answer together. Turns are ranked by their best hit."""
    out: list[dict] = []
    seen: set[tuple[str, int]] = set()
    with closing(index.connect(repo)) as db:
        for hit in index.search(db, q, max(limit * 4, 20)):
            session, seq = hit["session"], hit["seq"]
            start = db.execute("SELECT COALESCE(MAX(seq), 1) FROM events WHERE session = ? AND type = 'prompt' AND seq <= ?",
                               (session, seq)).fetchone()[0]
            if (session, start) in seen:
                continue
            seen.add((session, start))
            nxt = db.execute("SELECT MIN(seq) FROM events WHERE session = ? AND type = 'prompt' AND seq > ?",
                             (session, start)).fetchone()[0]
            rows = db.execute("SELECT seq, type, at, text, files FROM events WHERE session = ? AND seq >= ? AND seq < ? ORDER BY seq",
                              (session, start, nxt if nxt is not None else 10 ** 9)).fetchall()
            prompt = "\n\n".join(t for _, ty, _, t, _ in rows if ty == "prompt")
            reply = "\n\n".join(t for _, ty, _, t, _ in rows if ty == "reply")
            files = sorted({f for _, ty, _, _, fs in rows if ty == "edit" for f in index.files_of(fs)})
            commits = [t for _, ty, _, t, _ in rows if ty == "commit"]
            # tool results of the turn (already clipped when recorded); the hit's own event first
            tools = [(s, t) for s, ty, _, t, _ in rows if ty in ("tool", "edit")]
            tools.sort(key=lambda x: x[0] != seq)
            tool_text, used = [], 0
            for _, t in tools:
                if used + len(t) > TURN_TEXT_LIMIT:
                    break
                tool_text.append(t)
                used += len(t)
            out.append({"session": session, "turn_events": [rows[0][0], rows[-1][0]] if rows else [start, start],
                        "at": _when(rows[0][2] if rows else hit["at"]),
                        "request": prompt[:TURN_TEXT_LIMIT], "reply": reply[:TURN_TEXT_LIMIT],
                        "tool_results": tool_text, "files_edited": files, "commits": commits, "matched": hit["snip"]})
            if len(out) >= limit:
                break
    return out


def recent(repo: Repo, limit: int = 5) -> list[dict]:
    out = []
    with closing(index.connect(repo)) as db:
        for (session, start, end, n) in db.execute(
                "SELECT session, MIN(at), MAX(at), COUNT(*) FROM events GROUP BY session ORDER BY MAX(at) DESC LIMIT ?", (limit,)).fetchall():
            first = db.execute("SELECT text FROM events WHERE session = ? AND type = 'prompt' ORDER BY seq LIMIT 1", (session,)).fetchone()
            commits = [r[0] for r in db.execute("SELECT text FROM events WHERE session = ? AND type = 'commit' ORDER BY seq", (session,))]
            files = sorted({f for (fs,) in db.execute("SELECT files FROM events WHERE session = ? AND type = 'edit'", (session,))
                            for f in index.files_of(fs)})
            out.append({"session": session, "from": _when(start), "to": _when(end), "events": n,
                        "first_prompt": (first[0][:300] if first else ""), "commits": commits, "files_edited": files[:30]})
    return out


def show(repo: Repo, session: str, start: int = 1, end: int | None = None) -> list[dict]:
    ref = repo.ref_for(session) if not session.startswith(JOURNAL_PREFIX) else session
    return [dict(ev, event=sha[:12]) for sha, ev in repo.events(ref) if start <= ev["seq"] <= (end or 10 ** 9)]


def repo_path(repo: Repo, path: str, cwd: str | None = None) -> str:
    """A path given relative to the caller's directory, as a path from the repository root."""
    p = Path(cwd or os.getcwd(), path).resolve()
    top = repo.top.resolve()
    return str(p.relative_to(top)) if p.is_relative_to(top) else path


def why(repo: Repo, path: str, line: int) -> dict:
    """Line -> commit (git blame) -> note -> session events that produced it. `path` is
    relative to the repository root (see repo_path)."""
    blame = repo.git("blame", "-L", f"{line},{line}", "--porcelain", "--", path, check=False)
    if not blame:
        return {"error": f"cannot blame {path}:{line}"}
    commit = blame.split()[0]
    out: dict = {"file": path, "line": line, "commit": commit,
                 "subject": repo.git("log", "-1", "--format=%s", commit, check=False).strip(), "session": None}
    note = repo.read_note(commit)
    if not note:
        return out
    try:
        n = json.loads(note)
        first, last = n["events"]
    except (ValueError, KeyError, TypeError):
        out["note"] = note
        return out
    if not isinstance(first, int) or not isinstance(last, int):
        return out  # a link without a valid event range attributes nothing
    out["session"] = n["session"]
    evs = show(repo, n["session"], first, last)
    out["prompts"] = [e["data"].get("prompt", "")[:500] for e in evs if e["type"] == "prompt"]
    out["edits"] = [{"seq": e["seq"], "tool": e["data"].get("tool"), "files": e["data"].get("files")}
                    for e in evs if e["type"] == "edit" and path in (e["data"].get("files") or [])]
    return out
