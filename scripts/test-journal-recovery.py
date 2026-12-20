#!/usr/bin/env python3
# KYB (Know Your Business) — recovery of a packaged local journal with real embeddings
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

import fcntl
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time


def check(archive, root):
    subprocess.run(["tar", "-xzf", archive, "-C", root], check=True)
    package = next(root.glob("kyb-*-apple-darwin"))
    server = package / "bin/kyb-server"
    home, repo, other = root/"home", root/"repo", root/"side"
    home.mkdir()
    repo.mkdir()
    env = dict(HOME=str(home), PATH="/usr/bin:/bin", GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="Fixture", GIT_COMMITTER_NAME="Fixture",
               GIT_AUTHOR_EMAIL="test@example.org", GIT_COMMITTER_EMAIL="test@example.org",
               KYB_JOURNAL_IDLE_SECS="2")
    journal = repo/".git/kyb/journal.git"
    index = repo/".git/kyb/index.sqlite"

    def run(*args, cwd=repo, data=None, ok=True):
        p = subprocess.run(args, cwd=cwd, env=env, input=data, text=True,
                           capture_output=True, timeout=20)
        assert (p.returncode == 0) == ok, (args[:3], p.returncode, p.stderr[:350])
        return p.stdout.strip()

    def git(*args):
        return run("git", *args)

    def j(*args, **kwargs):
        return run(server, "journal", *args, **kwargs)

    def sql(stmt):
        with sqlite3.connect(index) as db:
            return db.execute(stmt).fetchall()

    def hook(session, prompt, cwd=repo):
        j("hook", "codex", "UserPromptSubmit", cwd=cwd,
          data=json.dumps(dict(cwd=str(cwd), session_id=session, prompt=prompt)))

    def lookup(q):
        return json.loads(j("search", "--events", "--limit", "100", q))

    def mcp(q):
        msg = dict(jsonrpc="2.0", id=1, method="tools/call", params=dict(name="journal_search", arguments=dict(q=q)))
        result = json.loads(j("mcp", data=json.dumps(msg)+"\n"))["result"]
        assert not result.get("isError")
        return json.loads(result["content"][0]["text"])

    def counts():
        return sql("SELECT (SELECT count(*) FROM events),(SELECT count(*) FROM chunks),"
                   "(SELECT count(*) FROM vectors WHERE length(vec)=384)")[0]

    def complete(n):
        end = time.monotonic()+15
        while counts()[2] != n and time.monotonic() < end:
            time.sleep(.1)
        assert counts()[2] == n, counts()

    git("init", "-q", "-b", "main")
    git("commit", "-q", "--allow-empty", "-m", "init")
    hook("compiler", "Memory consumption of the compiler")
    hook("space", "The moon revolves around the earth")
    git("worktree", "add", "-qb", "feature", str(other))
    hook("private", "Unmerged draft about CPU RAM", other)
    assert counts() == (3, 3, 3)
    for search in [lookup, mcp]:
        assert search("RAM")[0]["session"] == "compiler"
        assert not search("RAM session:private")
        assert search("RAM session:private scope:all")[0]["session"] == "private"
    j("hook", "codex", "PostToolUse", data=json.dumps(dict(session_id="compiler", cwd=str(repo),
      tool_name="apply_patch", tool_input=dict(input="*** Begin Patch\n*** Add File: test.txt\n+compiler speed\n*** End Patch"),
      tool_response="ok")))
    (repo/"test.txt").write_text("compiler speed\n")
    git("add", "test.txt")
    git("commit", "-qm", "record speed")
    j("link")
    assert counts() == (5, 5, 5)
    assert sql("SELECT count(*) FROM events WHERE type='commit'") == [(1,)]

    # A gap inside the chain must leave the existing cache (including the
    # exact vector bytes) untouched. Restore the object before any later check.
    snapshot = "SELECT e.commit_sha,c.start,v.vec FROM events e JOIN chunks c ON c.event=e.rowid " \
               "JOIN vectors v ON v.chunk=c.id ORDER BY 1,2"
    before = sql(snapshot)
    oid = git("--git-dir="+str(journal), "rev-parse", "refs/kyb/journal/compiler^:event.json")
    blob = journal/"objects"/oid[:2]/oid[2:]
    held = root/"held"
    blob.rename(held)
    j("rebuild", ok=False)
    assert sql(snapshot) == before
    held.rename(blob)
    journal.rename(held)
    j("rebuild", ok=False)
    j("search", "RAM", ok=False)
    j("import", data=json.dumps(dict(session="new", type="prompt", data=dict(prompt="Missing journal")))+"\n", ok=False)
    assert not journal.exists() and sql(snapshot) == before
    held.rename(journal)
    env["GIT_TRACE"] = "1"
    j("rebuild")
    del env["GIT_TRACE"]
    assert counts() == (5, 5, 0)
    assert len(lookup("compiler session:compiler")) == 3
    assert counts() == (5, 5, 3)
    assert len(lookup("RAM scope:all")) == 5
    assert counts() == (5, 5, 5)
    assert [x[:2] for x in sql(snapshot)] == [x[:2] for x in before]

    # Test a vector-only hit after Git recovery, GC and a change to the
    # model files that preserves their size and modification time.
    sql("UPDATE events SET at=1 WHERE session='space'")
    j("gc")
    assert counts() == (5, 5, 4)
    assert lookup("moon session:space") and not lookup("RAM session:space")
    j("rebuild")
    assert lookup("RAM session:compiler")
    lookup("RAM scope:all")
    assert counts() == (5, 5, 4)
    stamp = "SELECT value FROM meta WHERE key='embedding'"
    previous = sql(stamp)
    tokenizer = package/"share/kyb/granite-97m-r2-int8/tokenizer.json"
    st = tokenizer.stat()
    raw = tokenizer.read_bytes()
    # Change the bytes, keeping both the model semantics and the file size.
    obj = json.loads(raw)
    keys = list(obj)
    keys[:2] = reversed(keys[:2])
    changed = json.dumps({k: obj[k] for k in keys}, separators=(",", ":"), ensure_ascii=False).encode()
    assert changed != raw and len(changed) == len(raw)
    tokenizer.write_bytes(changed)
    os.utime(tokenizer, ns=(st.st_atime_ns, st.st_mtime_ns))
    # Neither an old binary nor a retiring model may suppress the new pass.
    generation = hashlib.sha256(previous[0][0].encode()).hexdigest()
    with index.with_suffix(".backfill.lock").open("a") as legacy, \
            index.with_suffix(f".backfill-{generation}.lock").open("a") as retiring:
        for lock in (legacy, retiring):
            fcntl.flock(lock, fcntl.LOCK_EX)
        hook("fresh", "Refresh the model")
        assert sql(stamp) != previous and counts()[:2] == (6, 6)
        complete(5)
    assert not lookup("RAM session:private")
    # An import that started without a model stamp must not overwrite one
    # published before its worker ran, even if there is work left to do.
    sql("UPDATE meta SET value='newer-profile' WHERE key='embedding'")
    sql("DELETE FROM vectors WHERE chunk=(SELECT min(chunk) FROM vectors)")
    before = sql(snapshot)
    subprocess.run([server, "journal", "embed-pending"], cwd=repo, check=True, timeout=12,
                   env=dict(env, KYB_PENDING_DB=str(index), KYB_PENDING_STAMP=""))
    assert sql(stamp) == [("newer-profile",)] and sql(snapshot) == before
    print("Git recovery, rollback, hook link, vector scope, GC and model change passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="kyb-recovery-") as tmp:
        check(Path(sys.argv[1]).resolve(), Path(tmp))
