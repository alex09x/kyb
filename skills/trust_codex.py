# KYB (Know Your Business) — local journal integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Inspect Codex's user-level event handlers and trust only exact KYB commands."""
import json
import subprocess
import signal
from pathlib import Path


def codex_hooks(home, commands):
    cwd = Path.home()
    source = str(home / "hooks.json")
    events = {"UserPromptSubmit": "user_prompt_submit", "PostToolUse": "post_tool_use", "Stop": "stop"}
    exact = {commands[k]: source + ":" + v + ":" for k, v in events.items()}
    server = subprocess.Popen(["codex", "app-server"], cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, text=True)
    def timeout(*_):
        raise TimeoutError("Codex did not return hook status")
    original = signal.signal(signal.SIGALRM, timeout)
    signal.alarm(15)
    seq = 0
    def call(method, params):
        nonlocal seq
        seq += 1
        print(json.dumps(dict(id=seq, method=method, params=params)), file=server.stdin, flush=True)
        for line in server.stdout:
            msg = json.loads(line)
            if msg.get("id") == seq:
                if msg.get("error"):
                    raise RuntimeError("Codex rejected " + method)
                return msg["result"]
        raise RuntimeError("Codex closed while reading " + method)

    def current():
        data = call("hooks/list", {"cwds": [str(cwd)]})["data"]
        return [h for group in data for h in group["hooks"] if h.get("sourcePath") == source
                and h.get("command") in exact and h["key"].startswith(exact[h["command"]])]

    try:
        call("initialize", {"clientInfo": {"name": "kyb-journal", "version": "1"}})
        print('{"method":"initialized"}', file=server.stdin, flush=True)
        hooks = current()
        if len(hooks) != 3 or {h["command"] for h in hooks} != set(exact):
            raise RuntimeError(f"Codex listed {len(hooks)} matching global hooks, expected three")
        pending = {h["key"]: {"trusted_hash": h["currentHash"]} for h in hooks if h["trustStatus"] != "trusted"}
        if pending:
            edit = {"keyPath": "hooks.state", "value": pending, "mergeStrategy": "upsert"}
            call("config/batchWrite", {"edits": [edit], "reloadUserConfig": True})
            hooks = current()
        if len(hooks) != 3 or any(h["trustStatus"] != "trusted" or not h.get("enabled", True) for h in hooks):
            raise RuntimeError("check the three KYB hooks in Codex /hooks")
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, original)
        server.terminate()
        try:
            server.wait(timeout=3)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
