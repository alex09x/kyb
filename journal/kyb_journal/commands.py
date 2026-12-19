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
import re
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


# What one search hands the reader, all turns together. The probe tool and MCP clients cut a
# longer answer blindly, so the turns are fitted inside it instead.
SEARCH_CHARS = int(os.environ.get("KYB_JOURNAL_SEARCH_CHARS") or 18000)
REQUEST_CHARS = 800
FOCUS_CHARS = 2400
NEIGHBOUR_CHARS = 700


def _terms(q: str) -> list[str]:
    return [w for w in re.findall(r"\w+", q.lower()) if len(w) >= 3]


def _readable(text: str) -> str:
    """Tool calls and outputs often hold JSON inside JSON; layers of escaping (\\\\\\\\n, \\\\\\")
    hide the words and eat the budget, so runs of backslashes before n, t and quotes are undone."""
    text = re.sub(r"\\+n", "\n", text)
    text = re.sub(r"\\+t", "\t", text)
    return re.sub(r"\\+([\"'/])", r"\1", text)


def _window(text: str, terms: list[str], size: int) -> str:
    """At most size characters of text, where the most different query words occur together."""
    text = _readable(text)
    if len(text) <= size:
        return text
    low = text.lower()
    hits = sorted((m.start(), w) for w in terms for m in re.finditer(re.escape(w), low))[:2000]
    best, start = 0, 0
    for i, (pos, _) in enumerate(hits):
        seen = set()
        for p, w in hits[i:]:
            if p >= pos + size * 2 // 3:
                break
            seen.add(w)
        if len(seen) > best:
            best, start = len(seen), max(0, pos - size // 3)
    start = min(start, len(text) - size)
    return ("…" if start else "") + text[start:start + size] + ("…" if start + size < len(text) else "")


def _turn(db, session: str, start: int, focus: list[int], terms: list[str], budget: int) -> dict:
    """One turn fitted into budget characters: its request, the events that matched, then the
    events nearest to them, kept in the order they happened."""
    nxt = db.execute("SELECT MIN(seq) FROM events WHERE session = ? AND type = 'prompt' AND seq > ?",
                     (session, start)).fetchone()[0]
    rows = db.execute("SELECT seq, type, at, text, files FROM events WHERE session = ? AND seq >= ? AND seq < ? ORDER BY seq",
                      (session, start, nxt if nxt is not None else 10 ** 9)).fetchall()
    request = _window("\n\n".join(r[3] for r in rows if r[1] == "prompt"), terms, min(REQUEST_CHARS, budget // 4))
    left = budget - len(request)
    picked: dict[int, str] = {}
    body = [r for r in rows if r[1] != "prompt"]
    for seq in focus:  # the matched events first, each around its match
        row = next((r for r in body if r[0] == seq), None)
        if row is None or seq in picked or left <= 0:
            continue
        picked[seq] = _window(row[3], terms, min(FOCUS_CHARS, max(left // 2, 300)))
        left -= len(picked[seq])
    near = sorted((r for r in body if r[0] not in picked),
                  key=lambda r: min((abs(r[0] - f) for f in focus), default=0))
    for row in near:  # then their neighbours, nearest first, while the budget lasts
        if left < 200:
            break
        picked[row[0]] = _window(row[3], terms, min(NEIGHBOUR_CHARS, left))
        left -= len(picked[row[0]])
    events = [{"seq": r[0], "type": r[1], "text": picked[r[0]]} for r in body if r[0] in picked]
    return {"session": session, "turn_events": [rows[0][0], rows[-1][0]] if rows else [start, start],
            "at": _when(rows[0][2]) if rows else "", "request": request, "events": events,
            "events_left_out": len(body) - len(events),
            "files_edited": sorted({f for r in rows if r[1] == "edit" for f in index.files_of(r[4])}),
            "commits": [r[3] for r in rows if r[1] == "commit"]}


def search_turns(repo: Repo, q: str, limit: int = 5) -> list[dict]:
    """Search events and return the turns they belong to (a turn runs from a prompt to the next
    one), best turn first. Long agent turns hold dozens of replies and tool results, so each turn
    is cut to the events that matched and the ones around them; all turns together fit in
    SEARCH_CHARS. journal_show gives a whole turn when more is needed."""
    limit = max(1, min(int(limit), 8))
    terms = _terms(q)
    order: list[tuple[str, int]] = []
    focus: dict[tuple[str, int], list[int]] = {}
    with closing(index.connect(repo)) as db:
        for hit in index.search(db, q, max(limit * 4, 20)):
            session, seq = hit["session"], hit["seq"]
            start = db.execute("SELECT COALESCE(MAX(seq), 1) FROM events WHERE session = ? AND type = 'prompt' AND seq <= ?",
                               (session, seq)).fetchone()[0]
            key = (session, start)
            if key not in focus:
                if len(order) >= limit:
                    continue
                order.append(key)
                focus[key] = []
            focus[key].append(seq)
        out: list[dict] = []
        left = SEARCH_CHARS
        for i, key in enumerate(order):
            turn = _turn(db, key[0], key[1], focus[key], terms, left // (len(order) - i))
            left -= len(json.dumps(turn, ensure_ascii=False))
            out.append(turn)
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
