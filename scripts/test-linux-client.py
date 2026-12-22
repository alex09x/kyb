#!/usr/bin/env python3
# KYB (Know Your Business) — the Linux client archive, from install to removal
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Runs as an ordinary user with an empty home and no network (scripts/test-linux-client.sh).

  test-linux-client.py ARCHIVE       install ARCHIVE, use it, update it, remove it
  test-linux-client.py --installed   the same checks on what is already in this home
"""
import hashlib
import http.client
import json
import os
import platform
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HOME = Path.home()
CLI = HOME / ".local/bin/kyb"
PREFIX = HOME / ".local/libexec/kyb-journal"
MANAGED = HOME / ".local/libexec/kyb-agents/kyb-server"
MODEL = PREFIX / "share/kyb/granite-97m-r2-int8"
INSTALLER = Path(__file__).resolve().parents[1] / "docs/install.sh"
CONFIGS = {"claude": ".claude/settings.json", "codex": ".codex/hooks.json", "qwen": ".qwen/settings.json"}
WRITTEN = [*CONFIGS.values(), ".claude.json", ".codex/config.toml", ".claude/CLAUDE.md", ".codex/AGENTS.md"]
TOOLS = {"journal_recent", "journal_search", "journal_show", "journal_why", "journal_digest"}
ENV = {"HOME": str(HOME), "PATH": f"{HOME}/.local/bin:/usr/local/bin:/usr/bin:/bin", "KYB_JOURNAL_IDLE_SECS": "5",
       **{f"GIT_{role}_{k}": v for role in ("AUTHOR", "COMMITTER") for k, v in (("NAME", "Tester"), ("EMAIL", "tester@example.org"))}}


def run(*args, cwd=None, data=None, env=None, ok=True):
    p = subprocess.run(args, cwd=cwd or HOME, env={**ENV, **(env or {})}, input=data, text=True,
                       capture_output=True, timeout=150)
    assert (p.returncode == 0) == ok, (args, p.returncode, p.stdout[-2000:], p.stderr[-2000:])
    return p.stdout + ("" if ok else p.stderr)


def tree():
    return sorted(str(p) for p in HOME.rglob("*") if ".cache" not in p.parts)


class Installer:
    """docs/install.sh with GitHub answered from the archive: there is no network here."""

    def __init__(self, archive, tmp):
        self.version = archive.name.removeprefix("kyb-").split("-")[0]
        stub = tmp / "stub"
        stub.mkdir()
        (stub / "curl").write_text("""#!/bin/bash
case "$*" in
  *api.github.com/*) printf '%s' "$RELEASE" ;;
  *releases/download/*) cp "$ARCHIVE" "$3" ;;
  *) exec /usr/bin/curl "$@" ;;
esac
""")
        (stub / "curl").chmod(0o755)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        self.env = dict(PATH=f"{stub}:{ENV['PATH']}", KYB_VERSION=self.version, ARCHIVE=str(archive),
                        RELEASE=self.release(archive.name, digest))

    @staticmethod
    def release(name, digest):
        return json.dumps({"assets": [{"name": name, "digest": "sha256:" + digest}]})

    def __call__(self, ok=True, **env):
        # as `curl ... | bash` does: the script on stdin
        return run("bash", data=INSTALLER.read_text(), env={**self.env, **env}, ok=ok)


def hook_command(agent, event):
    groups = json.loads((HOME / CONFIGS[agent]).read_text())["hooks"][event]
    commands = [h["command"] for g in groups for h in g["hooks"] if str(MANAGED) in h["command"]]
    assert len(commands) == 1, (agent, event, groups)
    return commands[0]


def turn(repo, agent, session, prompt, edit, reply, at=None):
    """One turn: through the hooks the installer registered, or replayed with a given time."""
    path, text = edit
    for n, (event, fields) in enumerate([
        ("UserPromptSubmit", {"prompt": prompt}),
        ("PostToolUse", {"tool_name": "Write", "tool_use_id": session, "tool_response": "ok",
                         "tool_input": {"file_path": str(repo / path), "content": text}}),
        ("Stop", {"last_assistant_message": reply}),
    ]):
        payload = json.dumps({"session_id": session, "cwd": str(repo), "hook_event_name": event, **fields})
        if at is None:
            run("sh", "-c", hook_command(agent, event), cwd=repo, data=payload)
        else:
            run(CLI, "journal", "hook", agent, event, "--at", str(at + n), cwd=repo, data=payload)


def git(repo, *args):
    return run("git", *args, cwd=repo)


def wait(repo, events):
    state = json.loads(run(CLI, "journal", "wait", "--timeout", "60", cwd=repo))
    assert state["ready"] is True and state["pending"] == state["skipped"] == 0, state
    assert state["events"] == events and state["vectors"] == state["eligible_chunks"] >= events, (events, state)
    return state


def mcp(repo, *calls):
    """Speaks to the server exactly as registered for Claude Code."""
    server = json.loads((HOME / ".claude.json").read_text())["mcpServers"]["kyb-journal"]
    messages = [("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
                ("tools/list", {}), *(("tools/call", {"name": n, "arguments": a}) for n, a in calls)]
    wire = "".join(json.dumps({"jsonrpc": "2.0", "id": i, "method": m, "params": p}) + "\n" for i, (m, p) in enumerate(messages))
    init, tools, *results = [json.loads(line)["result"] for line in
                             run(server["command"], *server["args"], cwd=repo, data=wire).splitlines()]
    assert init["serverInfo"]["name"] == "kyb-journal"
    assert {t["name"] for t in tools["tools"]} == TOOLS and all(t["annotations"]["readOnlyHint"] for t in tools["tools"])
    assert not any(r.get("isError") for r in results), results
    return [json.loads(r["content"][0]["text"]) for r in results]


def find(repo, question):
    """The best hit, which the CLI and MCP must agree on."""
    cli = json.loads(run(CLI, "journal", "search", "--events", "--limit", "1", question, cwd=repo))
    tool, = mcp(repo, ("journal_search", {"q": question, "limit": 1}))
    assert cli[0]["session"] == tool[0]["session"], (question, cli, tool)
    return cli[0]["session"]


def new_repo(path):
    path.mkdir()
    git(path, "init", "-q", "-b", "main")
    git(path, "commit", "-q", "--allow-empty", "-m", "start")
    return path


QUESTIONS = [
    ("How many times do we try a failed payment again?", "retries"),
    ("Сколько раз мы повторяем неудавшийся платёж?", "retries"),
    ("Where do nightly backups go?", "backups"),
    ("Куда складываются ночные резервные копии?", "backups"),
]


def replay(tmp):
    """Recorded turns replayed with their original time, in a repository of their own."""
    repo = new_repo(tmp / "replay")
    turn(repo, "codex", "cache", "Keep the compiler cache under 37 gigabytes", ("cache.toml", "limit_gb = 37\n"),
         "The compiler cache limit is 37 GB.", at=1735689600)
    turn(repo, "claude", "garden", "In spring plant the radishes", ("garden.md", "radishes in April\n"),
         "Radishes go in the ground in April.", at=1735693200)
    state = wait(repo, 6)
    events = json.loads(run(CLI, "journal", "show", "cache", cwd=repo))
    assert [e["type"] for e in events] == ["prompt", "edit", "reply"]
    assert "2025-01-01" in json.dumps(events), events
    assert find(repo, "какое ограничение у кэша компилятора") == "cache"
    assert find(repo, "что сажать весной") == "garden"
    print(f"ok   replay with --at keeps the original time, wait {json.dumps(state)}")


def journal(tmp):
    replay(tmp)
    repo = new_repo(tmp / "project")
    line = "MAX_PAYMENT_RETRIES = 4"
    turn(repo, "claude", "retries", "Retry a declined card payment four times before giving up", ("billing.py", line + "\n"),
         "Payments are now retried four times.")
    turn(repo, "codex", "backups", "Резервные копии каждую ночь складывай в каталог архива", ("backup.sh", "cp data archive/\n"),
         "Ночное копирование в каталог архива настроено.")
    wait(repo, 6)

    # a commit tied to the session that wrote the line
    (repo / "billing.py").write_text(line + "\n")
    git(repo, "add", "billing.py")
    git(repo, "commit", "-qm", "Retry payments")
    run(CLI, "journal", "link", cwd=repo)
    state = wait(repo, 7)
    for question, session in QUESTIONS:
        assert find(repo, question) == session, question
    recent, search, show, why, digest = mcp(
        repo, ("journal_recent", {}), ("journal_search", {"q": "MAX_PAYMENT_RETRIES"}),
        ("journal_show", {"session": "retries"}), ("journal_why", {"path": "billing.py", "line": 1}),
        ("journal_digest", {"session": "retries"}))
    assert {s["session"] for s in recent} == {"retries", "backups"}
    assert search and "retries" in json.dumps(search)
    assert [e["type"] for e in show][:3] == ["prompt", "edit", "reply"]
    commit = git(repo, "rev-parse", "HEAD").strip()
    assert "retries" in json.dumps(why) and commit[:7] in json.dumps(why), why
    assert "four times" in json.dumps(digest), digest
    print(f"ok   installed hooks, wait {json.dumps(state)}, search in two languages, five MCP tools, commit link")
    return repo


def history(repo, events=7):
    wait(repo, events)
    assert find(repo, QUESTIONS[1][0]) == "retries"


class Remote:
    """A shared KYB server, and a proxy in front of it that keeps every request."""

    def __init__(self, tmp):
        self.data = tmp / "server"
        self.data.mkdir()
        self.seen = seen = []
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            backend = probe.getsockname()[1]
        env = {**ENV, "KYB_ADDR": f"127.0.0.1:{backend}", "KYB_DATA": str(self.data / "kyb-data"), "KYB_AUTH": "off",
               "KYB_INDEX": str(self.data / "index"), "KYB_AUDIT": str(self.data / "audit.jsonl")}
        self.process = subprocess.Popen([PREFIX / "bin/kyb-server"], cwd=self.data, env=env,
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        class Proxy(BaseHTTPRequestHandler):
            def forward(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                seen.append((self.command, self.path, body))
                upstream = http.client.HTTPConnection("127.0.0.1", backend, timeout=20)
                upstream.request(self.command, self.path, body, {k: v for k, v in self.headers.items() if k != "Host"})
                reply = upstream.getresponse()
                payload = reply.read()
                self.send_response(reply.status)
                for name in ("Content-Type", "Mcp-Session-Id"):
                    if reply.getheader(name):
                        self.send_header(name, reply.getheader(name))
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = forward

            def log_message(self, *_):
                pass

        self.proxy = ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
        threading.Thread(target=self.proxy.serve_forever, daemon=True).start()
        self.port = str(self.proxy.server_address[1])
        for _ in range(100):
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{backend}/healthz", timeout=2).read()
                return
            except OSError:
                time.sleep(.1)
        raise AssertionError("the test server did not start")

    def close(self):
        self.proxy.shutdown()
        self.process.terminate()
        self.process.wait(timeout=10)


def remote(tmp, install, repo):
    server = Remote(tmp)
    try:
        out = install(KYB_MODE="client", KYB_SERVER="127.0.0.1", KYB_PORT=server.port, KYB_ADDR=f"127.0.0.1:{server.port}")
        assert "kyb is responding" in out, out
        assert (HOME / ".config/kyb/host").read_text().strip() == "127.0.0.1"
        at = {"KYB_ADDR": f"127.0.0.1:{server.port}"}
        assert json.loads(run(CLI, "health", env=at))["ok"] is True
        run(CLI, "add", "--key", "client-check", "--title", "Shared entry", env=at, data="Written by the client\n")
        assert "client-check" in run(CLI, "query", "shared entry", env=at)
        url = json.loads((HOME / ".claude.json").read_text())["mcpServers"]["kyb"]["url"]
        request = urllib.request.Request(url, json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).encode(),
                                         {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"})
        assert b"kyb_query" in urllib.request.urlopen(request, timeout=20).read()
        assert len(server.seen) >= 4

        server.seen.clear()
        turn(repo, "claude", "private", "The cobalt heron plan stays on this machine", ("heron.txt", "cobalt heron\n"), "Cobalt heron noted.")
        history(repo, 10)
        assert find(repo, "cobalt heron") == "private"
        mcp(repo, ("journal_recent", {}), ("journal_show", {"session": "private"}), ("journal_digest", {"session": "private"}))
        assert not server.seen, server.seen
        assert not [p for p in server.data.rglob("*") if p.is_file() and b"heron" in p.read_bytes().lower()]
    finally:
        server.close()
    print("ok   shared server through CLI and MCP; journal use sent it 0 requests")


def snapshot():
    return {f: (HOME / f).read_bytes() for f in WRITTEN if (HOME / f).exists()}


def lifecycle(archive, tmp):
    install = Installer(archive, tmp)
    own_hook = {"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "true"}]}]}, "model": "example"}
    for folder in (".claude", ".codex", ".qwen"):
        (HOME / folder).mkdir()
    (HOME / CONFIGS["claude"]).write_text(json.dumps(own_hook))
    (HOME / ".claude/CLAUDE.md").write_text("# My rules\n\nBe brief.\n")
    (HOME / ".codex/config.toml").write_text('model = "example"\n')

    # refusals come before any change
    before = tree()
    assert "glibc 2.31 here is older" in install(ok=False, KYB_MODE="client", KYB_GLIBC="2.31")
    assert "not installing" in install(ok=False, KYB_MODE="client", RELEASE=install.release(archive.name, "0" * 64))
    assert "has no Linux archive" in install(ok=False, KYB_MODE="client", RELEASE='{"assets": []}')
    assert tree() == before
    print("ok   old glibc, wrong checksum and a release without the archive are refused, nothing changed")

    out = install()  # no mode and no Docker: one command, nothing to choose
    assert "server=client" in out and "searches by meaning" in out and "match their checksums" in out, out
    assert not (HOME / ".config/kyb/host").exists() and "warning" not in out, out
    first = snapshot()
    repo = journal(tmp)

    # an update over an old binary and a damaged model, then a plain rerun
    (PREFIX / "bin/kyb-server").unlink()  # it may still be running
    (PREFIX / "bin/kyb-server").write_text("#!/bin/sh\nexit 3\n")
    with (MODEL / "tokenizer.json").open("r+b") as f:
        f.write(b"damaged")
    assert "the installed model is damaged" in install(KYB_MODE="client")
    assert "keeping the installed model" in install(KYB_MODE="client")
    assert snapshot() == first, "a rerun changed the agent settings"
    history(repo)
    print("ok   update and rerun: settings unchanged, one hook per event, history kept")
    remote(tmp, install, repo)

    out = run("python3", PREFIX / "skills/uninstall.py")
    assert json.loads((HOME / CONFIGS["claude"]).read_text()) == own_hook
    assert (HOME / ".claude/CLAUDE.md").read_text() == "# My rules\n\nBe brief.\n"
    assert (HOME / ".codex/config.toml").read_text().strip() == 'model = "example"'
    leftovers = [p for p in tree() if "kyb" in p and ".config/kyb" not in p and not p.endswith(".bak-kyb")]
    assert not leftovers, leftovers
    assert (repo / ".git/kyb/journal.git").is_dir() and "kept recorded history" in out
    install(KYB_MODE="client", KYB_SERVER="")
    history(repo, 10)
    print("ok   removal restores the user's own settings and keeps history; a reinstall finds it")


def main():
    assert os.getuid() != 0, "run as an ordinary user"
    system = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    print("--  ", system["PRETTY_NAME"].strip('"'), platform.machine(), os.confstr("CS_GNU_LIBC_VERSION"), flush=True)
    # the socket path of the embedding process has a length limit: keep the scratch path short
    with tempfile.TemporaryDirectory(prefix="kyb-") as work:
        tmp = Path(work).resolve()
        if sys.argv[1] == "--installed":
            journal(tmp)
        else:
            lifecycle(Path(sys.argv[1]).resolve(), tmp)


if __name__ == "__main__":
    main()
