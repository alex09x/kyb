# KYB (Know Your Business) — local journal integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""MCP configuration shapes and safe upgrades of installer-owned records."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

HOME = Path.home()


def fingerprint(entry):
    return hashlib.sha256(json.dumps(entry, sort_keys=True).encode()).hexdigest()


def server_configs(agent, exe, url):
    entries = {}
    if exe:
        entries["kyb-journal"] = {"command": exe, "args": ["journal", "mcp"]}
    if url:
        entries["kyb"] = {"url": url}
    if agent == "opencode":
        if exe:
            entries["kyb-journal"] = {"type": "local", "command": [exe, "journal", "mcp"]}
        if url:
            entries["kyb"]["type"] = "remote"
    if agent in ("muse", "copilot"):
        if exe:
            entries["kyb-journal"]["type"] = "stdio" if agent == "muse" else "local"
        if url:
            entries["kyb"]["type"] = "streamable-http" if agent == "muse" else "http"
    if url and agent == "gemini":
        entries["kyb"]["type"] = "http"
    if url and agent == "antigravity":
        entries["kyb"] = {"serverUrl": url}
    if url and agent == "qwen":
        entries["kyb"] = {"httpUrl": url}
    return entries


def add_servers(data, agent, entries, owned):
    servers = data.setdefault("mcp" if agent == "opencode" else "mcpServers", {})
    for key, config in entries.items():
        if key not in servers or owned.get(key) == fingerprint(servers[key]):
            servers[key] = config
            owned[key] = fingerprint(config)
        else:
            owned.pop(key, None)
            if servers[key] != config:
                print(f"kyb: keeping existing {agent} MCP settings for {key}")


def codex_servers(entries, owned):
    if not shutil.which("codex"):
        print("kyb: Codex CLI unavailable. Hooks installed only with a local binary. Rerun setup for trust and MCP.")
        return False

    def run(*args):
        return subprocess.run(["codex", "mcp", *args], cwd=HOME, check=True, capture_output=True, timeout=25).stdout

    def current():
        return {item["name"]: item for item in json.loads(run("list", "--json"))}

    def settings(item):
        return {k: v for k, v in item.items() if k != "auth_status"}

    names = current()
    for key, data in entries.items():
        if key in names:
            item = settings(names[key])
            if not item.get("enabled") or owned.get(key) != fingerprint(item):
                owned.pop(key, None)
                continue
            if all(item["transport"].get(k) == v for k, v in data.items()):
                continue
        if "command" in data:
            run("add", key, "--", data["command"], *data["args"])
        else:
            run("add", key, "--url", data["url"])
        owned[key] = fingerprint(settings(current()[key]))
    return True
