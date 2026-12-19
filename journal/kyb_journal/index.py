# KYB (Know Your Business) — session journal prototype: local full-text index over the journal refs
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""SQLite FTS5 index at <git-common-dir>/kyb/index.sqlite. It is a cache: `rebuild`
recreates it from the refs, so losing it loses nothing."""

from __future__ import annotations

import json
import re
import sqlite3
import time
from contextlib import closing

from . import embed
from .gitstore import Repo

SCHEMA = """
CREATE TABLE IF NOT EXISTS events (
  commit_sha TEXT PRIMARY KEY, session TEXT NOT NULL, seq INTEGER NOT NULL, type TEXT NOT NULL,
  agent TEXT, at INTEGER NOT NULL, head TEXT, branch TEXT, files TEXT, text TEXT, worktree TEXT);
CREATE INDEX IF NOT EXISTS events_session ON events(session, seq);
CREATE INDEX IF NOT EXISTS events_at ON events(at);
CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(text, files, content='events', content_rowid='rowid',
  tokenize='unicode61 remove_diacritics 2');
CREATE TABLE IF NOT EXISTS vectors (rowid INTEGER PRIMARY KEY, vec BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TRIGGER IF NOT EXISTS events_ai AFTER INSERT ON events BEGIN
  INSERT INTO events_fts(rowid, text, files) VALUES (new.rowid, new.text, new.files); END;
"""


def connect(repo: Repo) -> sqlite3.Connection:
    """Callers close it (use `with closing(connect(repo)) as db`)."""
    path = repo.kyb_dir / "index.sqlite"
    db = sqlite3.connect(path, timeout=10)
    path.chmod(0o600)
    db.execute("PRAGMA journal_mode=WAL")
    db.executescript(SCHEMA)
    return db


def event_text(ev: dict) -> str:
    d = ev.get("data") or {}
    parts = [d.get("prompt"), d.get("reply"), d.get("tool"), d.get("command"), d.get("summary"),
             d.get("input"), d.get("output")]
    return "\n".join(str(p) for p in parts if p)


def files_of(row_files: str | None) -> list[str]:
    """The stored file list (JSON); older rows used spaces."""
    if not row_files:
        return []
    try:
        v = json.loads(row_files)
        return [str(x) for x in v] if isinstance(v, list) else []
    except ValueError:
        return row_files.split()


def add(db: sqlite3.Connection, commit: str, ev: dict) -> None:
    files = json.dumps((ev.get("data") or {}).get("files") or [], ensure_ascii=False)
    db.execute("INSERT OR IGNORE INTO events(commit_sha, session, seq, type, agent, at, head, branch, files, text, worktree)"
               " VALUES (?,?,?,?,?,?,?,?,?,?,?)",
               (commit, ev["session"], ev["seq"], ev["type"], ev.get("agent"), ev["at"], ev.get("head"),
                ev.get("branch"), files, event_text(ev), ev.get("worktree")))
    db.commit()


def rebuild(repo: Repo) -> int:
    with closing(connect(repo)) as db:
        db.executescript("DELETE FROM events; DELETE FROM vectors; INSERT INTO events_fts(events_fts) VALUES('rebuild');")
        n = 0
        for ref in repo.sessions():
            for sha, ev in repo.events(ref):
                add(db, sha, ev)
                n += 1
    return n


_AGE = re.compile(r"^(\d+)([hdw])$")


def parse_query(q: str) -> tuple[str, dict]:
    """Free words go to FTS; qualifiers file:, agent:, after:, session:, type: become filters."""
    filters: dict = {}
    words = []
    for tok in re.findall(r'"[^"]+"|\S+', q):
        key, _, val = tok.partition(":")
        if val and key in ("file", "agent", "after", "session", "type"):
            filters[key] = val
        else:
            words.append(tok)
    return " ".join(words), filters


BUDGET = 24
RRF_K = 5.0
W_SEM = 0.8


def _ensure_vectors(db: sqlite3.Connection, emb) -> None:
    """Embed the events that have no vector yet (search time, in batches).

    Vectors are computed outside any transaction and written one short transaction per batch, so
    hooks are never kept waiting behind the model. A vector is stored only while its event still
    has the same text (a concurrent rebuild may renumber rows). Vectors of another model are
    dropped first."""
    db.commit()
    stamp = emb.fingerprint
    row = db.execute("SELECT value FROM meta WHERE key = 'embedding'").fetchone()
    if not row or row[0] != stamp:
        with db:
            db.execute("DELETE FROM vectors")
            db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('embedding', ?)", (stamp,))
    missing = db.execute("SELECT e.rowid, e.text FROM events e LEFT JOIN vectors v ON v.rowid = e.rowid"
                         " WHERE v.rowid IS NULL AND e.text != ''").fetchall()
    db.commit()  # end the read before the slow part
    for i in range(0, len(missing), 256):
        part = missing[i:i + 256]
        vecs = emb.passages([t for _, t in part])
        with db:
            db.executemany("INSERT OR REPLACE INTO vectors(rowid, vec) SELECT rowid, ? FROM events WHERE rowid = ? AND text = ?",
                           [(v.tobytes(), rid, t) for (rid, t), v in zip(part, vecs)])


def _vector_candidates(db: sqlite3.Connection, emb, text: str, where: list[str], args: list) -> list[dict]:
    """The BUDGET events nearest to the query among those passing the filters."""
    _ensure_vectors(db, emb)
    np = emb.np
    sql = ("SELECT e.*, substr(e.text, 1, 160) AS snip, v.vec FROM events e JOIN vectors v ON v.rowid = e.rowid"
           + (" WHERE " + " AND ".join(where) if where else ""))
    cur = db.execute(sql, args)
    cols = [c[0] for c in cur.description]
    rows = [dict(zip(cols, r)) for r in cur]
    if not rows:
        return []
    mat = np.frombuffer(b"".join(r.pop("vec") for r in rows), dtype=np.float32).reshape(len(rows), -1)
    sims = mat @ emb.query(text)
    return [rows[i] for i in np.argsort(-sims)[:BUDGET]]


def search(db: sqlite3.Connection, q: str, limit: int = 10) -> list[dict]:
    text, f = parse_query(q)
    where, args = [], []
    if f.get("file"):
        # the same encoding as the stored list (ensure_ascii=False), so non-ASCII paths match
        where.append("e.files LIKE ?"); args.append("%" + json.dumps(f["file"], ensure_ascii=False)[1:-1] + "%")
    if f.get("agent"):
        where.append("e.agent = ?"); args.append(f["agent"])
    if f.get("session"):
        where.append("e.session LIKE ?"); args.append(f"{f['session']}%")
    if f.get("type"):
        where.append("e.type = ?"); args.append(f["type"])
    if f.get("after") and (m := _AGE.match(f["after"])):
        secs = int(m.group(1)) * {"h": 3600, "d": 86400, "w": 604800}[m.group(2)]
        where.append("e.at >= ?"); args.append(int(time.time()) - secs)
    if text:
        # each word as a prefix term, a "quoted phrase" as a phrase, OR-ed; bm25 ranks events
        # matching more of them first
        terms = []
        for t in re.findall(r'"[^"]+"|\S+', text):
            body = t.strip('"').replace('"', "")
            if body:
                terms.append(f'"{body}"' if t.startswith('"') else f'"{body}"*')
        if not terms:
            return []
        sql = ("SELECT e.*, snippet(events_fts, 0, '[', ']', '…', 12) AS snip FROM events_fts f JOIN events e ON e.rowid = f.rowid"
               " WHERE events_fts MATCH ?" + "".join(f" AND {w}" for w in where) + " ORDER BY bm25(events_fts) LIMIT ?")
        emb = embed.get()
        if emb is None:
            rows = db.execute(sql, [" OR ".join(terms), *args, limit])
        else:
            # hybrid, as the KYB server does it: the lexical and the vector rankings fused with
            # reciprocal rank fusion (k=5, vector weight 0.8), each side taking BUDGET candidates
            cur = db.execute(sql, [" OR ".join(terms), *args, BUDGET])
            cols = [c[0] for c in cur.description]
            lexical = [dict(zip(cols, r)) for r in cur]
            semantic = _vector_candidates(db, emb, text, where, args)
            scores: dict[str, float] = {}
            by_key: dict[str, dict] = {}
            for i, r in enumerate(lexical):
                scores[r["commit_sha"]] = scores.get(r["commit_sha"], 0.0) + (1 - W_SEM) / (RRF_K + i + 1)
                by_key[r["commit_sha"]] = r
            for i, r in enumerate(semantic):
                scores[r["commit_sha"]] = scores.get(r["commit_sha"], 0.0) + W_SEM / (RRF_K + i + 1)
                by_key.setdefault(r["commit_sha"], r)
            # equal scores: the newer event first, so a later value outranks the one it replaced
            order = sorted(scores, key=lambda k: (-scores[k], -by_key[k]["at"]))[:limit]
            return [by_key[k] for k in order]
    else:
        sql = "SELECT e.*, substr(e.text, 1, 160) AS snip FROM events e" + (" WHERE " + " AND ".join(where) if where else "") + " ORDER BY e.at DESC LIMIT ?"
        rows = db.execute(sql, [*args, limit])
    cols = [c[0] for c in rows.description]
    return [dict(zip(cols, r)) for r in rows]
