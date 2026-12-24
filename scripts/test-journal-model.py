#!/usr/bin/env python3
# KYB (Know Your Business) — offline tests for the packaged session journal
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

"""Run the actual release archive, with a private home and temporary repositories."""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import json
import os
from pathlib import Path
import socket
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time


def check(archive, tmp):
    # Only unpack our own package, generated in the same CI job.
    subprocess.run(["tar", "-xzf", archive, "-C", tmp], check=True)
    package = next(tmp.glob("kyb-v*"))
    server = package / "bin/kyb-server"
    cli = package / "bin/kyb"
    home = tmp / "home"
    home.mkdir()
    cache = home / ".cache/kyb-vectors"
    repo = tmp / "repo"
    other = tmp / "other"
    env = dict(HOME=str(home), PATH="/usr/bin:/bin", GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="Tester", GIT_COMMITTER_NAME="Tester",
               GIT_AUTHOR_EMAIL="tester@example.org", GIT_COMMITTER_EMAIL="tester@example.org",
               KYB_JOURNAL_IDLE_SECS="3")

    def run(*args, cwd=repo, data=None):
        return subprocess.run(args, cwd=cwd, env=env, input=data, text=True,
                              capture_output=True, check=True, timeout=12).stdout

    for d in (repo, other):
        d.mkdir()
        run("git", "init", "-q", "-b", "main", cwd=d)
        run("git", "commit", "-q", "--allow-empty", "-m", "init", cwd=d)

    def rows(sql, cwd=repo):
        with sqlite3.connect(cwd / ".git/kyb/index.sqlite") as db:
            return db.execute(sql).fetchall()

    def counts(cwd=repo):
        return rows("SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM chunks), "
                    "(SELECT count(*) FROM vectors WHERE length(vec)=384)", cwd)[0]

    def hook(i, cwd=repo, text=None):
        payload = dict(session_id=f"fixture{i}", cwd=str(cwd),
                       prompt=text or f"Memory usage of the compiler in project {i}")
        then = time.monotonic()
        run(server, "journal", "hook", "claude", "UserPromptSubmit", cwd=cwd, data=json.dumps(payload))
        return round((time.monotonic() - then) * 1000, 1)

    def endpoint():
        sockets = list(cache.glob("*.sock"))
        assert len(sockets) == 1, sockets
        assert cache.stat().st_mode & 0o077 == 0
        return sockets[0]

    def daemon_pid():
        with socket.socket(socket.AF_UNIX) as conn:
            conn.connect(str(endpoint()))
            if sys.platform == "darwin":
                # SOL_LOCAL, LOCAL_PEERPID
                return conn.getsockopt(0, 2)
            peer = conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
            return struct.unpack("3i", peer)[0]

    # An unconfigured binary must not look inside the checked-out repository.
    model = package / "share/kyb/granite-97m-r2-int8"
    hidden = tmp / "disabled"
    model.rename(hidden)
    hook(0, text="Lexical first")
    assert counts() == (1, 1, 0) and not cache.exists()
    unavailable = subprocess.run([server, "journal", "wait"], cwd=repo, env=env, capture_output=True, timeout=5)
    assert unavailable.returncode and b"local embedding model" in unavailable.stderr
    assert json.loads(run(cli, "journal", "search", "--events", "Lexical"))[0]["session"] == "fixture0"
    hidden.rename(model)

    # Exercise discovery and catch-up independently. A timeout must reap Git.
    slow_git = tmp / "git"
    marker = tmp / "slow.pid"
    slow_git.write_text('#!/bin/sh\nif [ "$1" = "$STALL" ]; then echo $$ > "$MARKER"; exec /bin/sleep 8; fi\n'
                        'exec /usr/bin/git "$@"\n')
    slow_git.chmod(0o755)
    try:
        for command in ("rev-parse", "for-each-ref"):
            stalled_env = dict(env, PATH=str(tmp) + os.pathsep + env["PATH"], STALL=command, MARKER=str(marker))
            expired = subprocess.run([server, "journal", "wait", "--timeout", "1"], cwd=repo,
                                     env=stalled_env, capture_output=True, timeout=3)
            assert expired.returncode and b"timed out" in expired.stderr and not expired.stdout
            try:
                os.kill(int(marker.read_text()), 0)
            except ProcessLookupError:
                pass
            else:
                raise AssertionError("timed-out Git still running")
            marker.unlink()
    finally:
        slow_git.unlink()
    # A new checkout needs a write lock to initialize SQLite.
    journal = other / ".git/kyb"
    journal.mkdir(exist_ok=True)
    with sqlite3.connect(journal / "index.sqlite") as writer:
        writer.execute("CREATE TABLE sentinel(n INTEGER)")
        writer.execute("BEGIN EXCLUSIVE")
        expired = subprocess.run([server, "journal", "wait", "--timeout", "1"], cwd=other,
                                 env=env, capture_output=True, timeout=3)
        assert expired.returncode and not expired.stdout

    # Simultaneous starts must converge, and every writer must have its own vector before search.
    with ThreadPoolExecutor(max_workers=4) as pool:
        print("Parallel cold hooks (ms)", list(pool.map(hook, range(1, 5))))
    assert counts() == (5, 5, 4), counts()
    sock = endpoint()
    inode = sock.stat().st_ino
    pid = daemon_pid()
    print("Warm hooks (ms)", [hook(i) for i in range(5, 10)])
    assert counts() == (10, 10, 9)
    assert len(rows("SELECT DISTINCT vec FROM vectors")) == 9
    hook(20, cwd=other, text="An unrelated checkout")
    assert counts(other) == (1, 1, 1)
    assert counts() == (10, 10, 9) and endpoint().stat().st_ino == inode and daemon_pid() == pid

    # Semantic-only hit. The old text-only event is recovered on this search.
    assert json.loads(run(cli, "journal", "search", "--events", "RAM"))
    assert counts() == (10, 10, 10) and daemon_pid() == pid
    hook(21, text="large payload " * 200)
    assert counts() == (11, 13, 13), counts()
    packet = dict(jsonrpc="2.0", id=1, method="tools/call",
                  params=dict(name="journal_search", arguments={"q": "RAM"}))
    reply = json.loads(run(server, "journal", "mcp", data=json.dumps(packet)+"\n"))
    assert json.loads(reply["result"]["content"][0]["text"])
    assert endpoint().stat().st_ino == inode and daemon_pid() == pid
    print("One daemon PID across parallel hooks, two checkouts, CLI and MCP", pid)

    # Bulk recovery must finish without anyone repeating the search.
    batch = "".join(json.dumps(dict(session="batch", type="prompt",
                                   data={"prompt": f"Compiler example number {i}"}))+"\n"
                    for i in range(40))
    run(server, "journal", "import", cwd=other, data=batch)
    end = time.monotonic() + 15
    while counts(other)[2] < 41 and time.monotonic() < end:
        time.sleep(.1)
    assert counts(other) == (41, 41, 41), counts(other)
    found = json.loads(run(cli, "journal", "search", "--events", "--limit", "40",
                           "compiler session:batch", cwd=other))
    assert len(found) == 40

    # Let our own daemon exit. A local non-responding socket must not block
    # the hook indefinitely or keep its Git/FTS record from being committed.
    end = time.monotonic() + 8
    while sock.exists() and time.monotonic() < end:
        time.sleep(.1)
    assert not sock.exists(), "daemon outlived its idle limit"
    with sqlite3.connect(repo / ".git/kyb/index.sqlite") as db:
        db.execute("UPDATE meta SET value='previous-model' WHERE key='embedding'")
        db.execute("UPDATE vectors SET vec=zeroblob(768)")
    with socket.socket(socket.AF_UNIX) as stalled:
        stalled.bind(str(sock))
        stalled.listen()
        elapsed = hook(22, text="Survive unavailable inference")
        assert 2500 < elapsed < 8000, elapsed
        assert counts() == (12, 14, 0)
        expired = subprocess.run([server, "journal", "wait", "--timeout", "1"],
                                 cwd=repo, env=env, capture_output=True, timeout=5)
        assert expired.returncode and not expired.stdout
    # No search, import or manual wait is allowed to kick off the repair here.
    end = time.monotonic() + 20
    while counts()[2] != 14 and time.monotonic() < end:
        time.sleep(.1)
    assert counts() == (12, 14, 14), counts()
    with sqlite3.connect(repo / ".git/kyb/index.sqlite") as db:
        db.execute("DELETE FROM vectors")
    ready = json.loads(run(cli, "journal", "wait", "--timeout", "10"))
    assert ready == dict(ready=True, events=12, eligible_chunks=14, pending=0, skipped=0, vectors=14), ready
    assert counts() == (12, 14, 14)
    end = time.monotonic() + 8
    while sock.exists() and time.monotonic() < end:
        time.sleep(.1)
    assert not sock.exists()
    # The last moment of a daemon: no socket any more, the lock not yet released. A client
    # that starts then waits for the lock instead of giving up.
    with sqlite3.connect(repo / ".git/kyb/index.sqlite") as db:
        db.execute("DELETE FROM vectors")
    with sock.with_suffix(".lock").open("w") as leaving, ThreadPoolExecutor(max_workers=1) as pool:
        fcntl.flock(leaving, fcntl.LOCK_EX)
        job = pool.submit(run, cli, "journal", "wait", "--timeout", "10")
        time.sleep(1)
        fcntl.flock(leaving, fcntl.LOCK_UN)
        assert json.loads(job.result(timeout=12))["ready"]
    end = time.monotonic() + 8
    while sock.exists() and time.monotonic() < end:
        time.sleep(.1)
    # A worker stores the vectors that a hook left to it, and on a slow disk its lock on the index
    # lasts. Stand in for the daemon: the lock is taken before wait has an answer to store.
    writer = sqlite3.connect(repo / ".git/kyb/index.sqlite", isolation_level=None, timeout=10)
    kept = writer.execute("SELECT chunk,vec FROM vectors").fetchall()
    stamp = writer.execute("SELECT value FROM meta WHERE key='embedding'").fetchone()[0]
    writer.execute("DELETE FROM vectors")
    held = False
    with socket.socket(socket.AF_UNIX) as daemon, ThreadPoolExecutor(max_workers=1) as pool:
        daemon.bind(str(sock))
        daemon.listen()
        daemon.settimeout(.2)
        job = pool.submit(run, cli, "journal", "wait", "--timeout", "10")
        while not job.done():
            try:
                client, _ = daemon.accept()
            except socket.timeout:
                continue
            with client, client.makefile("rwb") as message:
                _, asked = json.loads(message.read(struct.unpack(">I", message.read(4))[0]))
                answer = asked
                if asked != "Profile":
                    answer = {"Passages": [[1] * 384 for _ in asked["Passages"]]}
                    if not held:
                        writer.execute("BEGIN IMMEDIATE")
                        held = True
                reply = json.dumps(dict(stamp=stamp, answer=answer)).encode()
                message.write(struct.pack(">I", len(reply)) + reply)
            if writer.in_transaction:
                time.sleep(1)
                writer.execute("COMMIT")
        assert held and json.loads(job.result())["ready"]
    sock.unlink()
    writer.execute("DELETE FROM vectors")
    writer.executemany("INSERT INTO vectors VALUES (?,?)", kept)
    writer.close()
    assert counts() == (12, 14, 14), counts()
    # Both search clients ask for the query vector before creating an index.
    # A failing daemon still leaves literal search available.
    probe = tmp / "empty"
    probe.mkdir()
    run("git", "init", "-q", "-b", "main", cwd=probe)
    with socket.socket(socket.AF_UNIX) as witness, ThreadPoolExecutor(max_workers=1) as pool:
        witness.bind(str(sock))
        witness.listen()
        witness.settimeout(6)
        for via_mcp in (False, True):
            if via_mcp:
                job = pool.submit(run, server, "journal", "mcp", data=json.dumps(packet)+"\n")
            else:
                job = pool.submit(run, cli, "journal", "search", "RAM file:guide.md", cwd=probe)
            client, _ = witness.accept()
            with client, client.makefile("rb") as message:
                size = struct.unpack(">I", message.read(4))[0]
                _, payload = json.loads(message.read(size))
                assert payload == {"Query": "RAM"}
                if not via_mcp:
                    assert not (probe/".git/kyb/index.sqlite").exists()
            job.result(timeout=8)

    # A stale socket left by a crashed daemon is safe to replace.
    hook(23)
    assert daemon_pid() != pid
    assert counts() == (13, 15, 15)
    assert json.loads(run(cli, "journal", "search", "--events", "Survive"))
    assert counts() == (13, 15, 15)
    check_client(archive, tmp, repo, env)
    # Simulate a BGE cache, then retrieve across languages without a shared word.
    cross = tmp / "multilingual"
    cross.mkdir()
    # A model for the shared server must not shadow the bundled journal.
    server_model = tmp / "server-model"
    server_model.mkdir()
    for file in ("model.onnx", "tokenizer.json"):
        (server_model / file).touch()
    env["KYB_MODEL"] = str(server_model)
    run("git", "init", "-q", "-b", "main", cwd=cross)
    run("git", "commit", "--allow-empty", "-qm", "init", cwd=cross)
    hook(30, cwd=cross, text="The application server listens for connections on port 8100.")
    hook(31, cwd=cross, text="Резервные копии хранятся в каталоге архива каждую ночь.")
    hook(32, cwd=cross, text="In spring plant the radishes.")
    hook(33, cwd=cross, text="При заваривании чая подождите пять минут.")
    assert counts(cross) == (4, 4, 4)
    with sqlite3.connect(cross / ".git/kyb/index.sqlite") as db:
        db.execute("UPDATE meta SET value='prior-bge' WHERE key='embedding'")
        db.execute("UPDATE vectors SET vec=zeroblob(768)")
    assert json.loads(run(server, "journal", "wait", cwd=cross))["vectors"] == 4
    assert counts(cross) == (4, 4, 4)
    with sqlite3.connect(cross / ".git/kyb/index.sqlite") as db:
        db.execute("UPDATE meta SET value='prior-bge' WHERE key='embedding'")
        db.execute("UPDATE vectors SET vec=zeroblob(768)")
    questions = [("На каком порту служба принимает подключения?", "fixture30"),
                 ("Where do we store nightly backups?", "fixture31")]
    for q, session in questions:
        found = json.loads(run(cli, "journal", "search", "--events", "--limit", "1", q, cwd=cross))
        assert found[0]["session"] == session, found
        packet["params"]["arguments"] = {"q": q, "limit": 1}
        answer = json.loads(run(server, "journal", "mcp", data=json.dumps(packet)+"\n", cwd=cross))
        assert json.loads(answer["result"]["content"][0]["text"])[0]["session"] == session
    assert counts(cross) == (4, 4, 4)
    assert "granite" in rows("SELECT value FROM meta WHERE key='embedding'", cross)[0][0]

    # Quantized inference depends on the other texts in the batch. Keep the
    # original live vectors as the oracle, including the short final batch.
    sample = tmp / "batch-recovery"
    sample.mkdir()
    run("git", "init", "-q", "-b", "main", cwd=sample)
    run("git", "commit", "--allow-empty", "-qm", "init", cwd=sample)
    phrases = ["A blue whale in the sea. ", "Сборка пакета завершена. ", "let timeout = 130; ",
               "Fresh bread and oranges. ", "Уменьшили окно. ", "Migration complete. "]
    hook(40, cwd=sample, text="".join((s * 110)[:1050] for s in phrases))
    snapshot = "SELECT chunk,vec FROM vectors ORDER BY chunk"
    live = rows(snapshot, sample)
    assert len(live) == 6
    with sqlite3.connect(sample / ".git/kyb/index.sqlite") as db:
        db.executemany("DELETE FROM vectors WHERE chunk=?", [(live[i][0],) for i in (1, 4, 5)])
    assert counts(sample) == (1, 6, 3)
    assert json.loads(run(cli, "journal", "wait", cwd=sample))["pending"] == 0
    assert rows(snapshot, sample) == live, "partial repair changed the live batch vectors"
    print("Granite repaired a middle chunk and a short tail byte for byte")
    print("Granite cross-language CLI/MCP and cache upgrade passed")
    print("Journal hooks, IPC, fallback, restart, CLI and MCP passed")


def check_client(archive, tmp, repo, env):
    # Stand in for the GitHub API and asset download. No network or launchd.
    with archive.open("rb") as file:
        sha = hashlib.sha256(file.read()).hexdigest()
    metadata = dict(assets=[dict(name=archive.name, digest="sha256:"+sha)])
    fake = tmp / "stubs"
    fake.mkdir()
    curl = fake / "curl"
    curl.write_text("""#!/bin/bash
case "$*" in
  *api.github.com/*) echo "$RELEASE" ;;
  *releases/download/*) cp "$ARCHIVE" "$3" ;;
  *) exit 1 ;;
esac
""")
    curl.chmod(0o755)
    client = tmp.resolve() / "client"
    installer = Path(__file__).resolve().parents[1] / "docs/install.sh"
    version = archive.name.split("-")[1]
    settings = dict(env, HOME=str(client), KYB_MODE="client", KYB_VERSION=version,
                    KYB_SERVER="example.org", RELEASE=json.dumps(metadata), ARCHIVE=str(archive),
                    PATH=str(fake)+":"+env["PATH"])
    subprocess.run(["bash", installer], env=settings, cwd=repo, check=True, timeout=35)
    assert not (client/"Library/LaunchAgents").exists()
    assert (client/".config/kyb/host").read_text().strip() == "example.org"
    result = subprocess.check_output([client/".local/bin/kyb", "journal", "search", "RAM"],
                                     env=settings, cwd=repo, timeout=10)
    assert json.loads(result), "no semantic result after client installation"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="kyb-") as work:
        check(Path(sys.argv[1]).resolve(), Path(work))
