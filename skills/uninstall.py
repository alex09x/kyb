#!/usr/bin/env python3
# KYB (Know Your Business) — remove the CLI, skill and local journal integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Undo skills/install.sh for this user. Recorded history stays where it is, in the
.git/kyb directory of each repository, and a later install finds it again."""
import hashlib
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

from global_journal import CLI, HOME, MARK, profiles, read, replace, root
from journal_mcp import codex_current, codex_mcp, fingerprint, toml_section

BIN = HOME / ".local/bin"
LIBEXEC = HOME / ".local/libexec"
MANAGED = LIBEXEC / "kyb-agents/kyb-server"
SECTION = re.compile(r"\n*<!-- kyb:begin -->.*?<!-- kyb:end -->\n?", re.S)
left = []


def ours(command):
    command = command if isinstance(command, str) else ""
    return command in (str(BIN / "kyb-hook"), str(BIN / "kyb-context-hook")) or (
        str(MANAGED) in command and "journal global-hook" in command)


def drop_hooks(data):
    """Take our handlers out of every event. A group or event left empty goes with them."""
    data.pop("kyb-journal-global", None)
    events = data.get("hooks")
    if not isinstance(events, dict):
        return
    for event, groups in list(events.items()):
        if not isinstance(groups, list):
            continue
        kept = []
        for group in groups:
            if isinstance(group.get("hooks"), list):
                handlers = [h for h in group["hooks"] if not ours(h.get("command"))]
                if group["hooks"] and not handlers:
                    continue
                group["hooks"] = handlers
            elif ours(group.get("command")):
                continue
            kept.append(group)
        if kept or not groups:
            events[event] = kept
        else:
            del events[event]
    if not events:
        del data["hooks"]


def drop_servers(data, agent, owned):
    key = "mcp" if agent == "opencode" else "mcpServers"
    servers = data.get(key)
    if not isinstance(servers, dict):
        return
    for name in ("kyb-journal", "kyb"):
        if name in servers and (owned.get(name) == fingerprint(servers[name]) or str(MANAGED) in json.dumps(servers[name])):
            del servers[name]
        elif name in servers:
            left.append(f"your own MCP server {name} for {agent}")
    if not servers:
        del data[key]


def edit(path, *changes):
    old = read(path)
    if old is None:
        return
    data = json.loads(old)
    for change in changes:
        change(data)
    if data == json.loads(old):
        return
    if data in ({}, {"version": 1}):
        path.unlink()
    else:
        replace(path, old, (json.dumps(data, indent=2, ensure_ascii=False) + "\n").encode())


def drop_codex_servers(directory, owned):
    path = directory / "config.toml"
    now = codex_current() if shutil.which("codex") and any(n in owned for n in ("kyb-journal", "kyb")) else {}
    for name in ("kyb-journal", "kyb"):
        if name in now:
            # the journal entry goes even if edited: the program it starts is removed too
            if owned.get(name) == fingerprint(now[name]) or str(MANAGED) in json.dumps(now[name]):
                codex_mcp("remove", name)
            else:
                left.append(f"your own MCP server {name} for codex")
        elif "generated:" + name in owned:
            old = read(path) or b""
            section = toml_section(name, owned["generated:" + name]).encode()
            if old.count(section) == 1:
                replace(path, old, old.replace(section, b""))
            elif name.encode() in old:
                left.append(f"the MCP server {name} in {path}")


def drop_extension(path):
    old = read(path)
    if old is None:
        return
    header, _, body = old.partition(b"\n")
    if header == (MARK + hashlib.sha256(body).hexdigest()).encode():
        path.unlink()
    else:
        left.append(f"the extension you changed, {path}")


def drop_skill(directory):
    """Only the files the installer writes. Anything else in the directory is the user's."""
    if directory.is_symlink():
        directory.unlink()
        return
    source = Path(__file__).resolve().parent / "kyb/references"
    for name in ["SKILL.md", ".kyb-managed", *(f"references/{p.name}" for p in source.glob("*.md"))]:
        (directory / name).unlink(missing_ok=True)
    for empty in (directory / "references", directory):
        if empty.is_dir() and not any(empty.iterdir()):
            empty.rmdir()


def drop_section(path):
    old = read(path)
    if old is None or not SECTION.search(old.decode()):
        return
    text = SECTION.sub("\n", old.decode()).strip("\n")
    if text:
        replace(path, old, (text + "\n").encode())
    else:
        path.unlink()


def main():
    failed = False
    found = list(profiles())
    for agent, directory, hooks, servers in found:
        try:
            tag = hashlib.sha256(str(directory).encode()).hexdigest()[:16]
            owned = json.loads(read(HOME / ".config/kyb/managed" / f"{agent}-{tag}.json") or b"{}")
            if hooks.suffix == ".ts":
                drop_extension(hooks)
            else:
                edit(hooks, drop_hooks)
            if agent == "codex":
                drop_codex_servers(directory, owned)
            else:
                if agent == "claude":
                    servers = next(p for p in (directory / ".claude.json", HOME / ".claude.json") if p.exists() or p.parent == HOME)
                edit(servers, lambda d: drop_servers(d, agent, owned))
            print(f"kyb: removed from {agent}")
        except (OSError, ValueError, RuntimeError, TypeError, AttributeError, subprocess.SubprocessError) as e:
            print(f"kyb: could not clean {agent} settings ({type(e).__name__}: {e})", file=sys.stderr)
            failed = True
    if failed:
        # the hooks still name the binary: leave it working and let the user retry
        sys.exit("kyb: nothing else was removed. Fix the settings above and run this again")

    shared = HOME / ".agents/skills/kyb"
    if shared.is_symlink() or (shared / ".kyb-managed").is_file():
        drop_skill(shared)
    for directory, notes in [(root("CLAUDE_CONFIG_DIR", HOME / ".claude"), "CLAUDE.md"),
                             (root("CODEX_HOME", HOME / ".codex"), "AGENTS.md"),
                             (HOME / ".gemini/config", "../GEMINI.md"),
                             (root("QWEN_HOME", HOME / ".qwen"), "QWEN.md")]:
        drop_skill(directory / "skills/kyb")
        drop_section(directory / notes)
    for name in ("kyb", "kyb-hook", "kyb-context-hook"):
        (BIN / name).unlink(missing_ok=True)
    shutil.rmtree(HOME / ".config/kyb/managed", ignore_errors=True)
    # MANAGED is a link: a server installed by Homebrew or launchd behind it stays
    MANAGED.unlink(missing_ok=True)
    shutil.rmtree(LIBEXEC / "kyb-agents", ignore_errors=True)
    shutil.rmtree(LIBEXEC / "kyb-journal", ignore_errors=True)
    if any((HOME / ".config/kyb" / name).exists() for name in ("host", "token")):
        left.append("the server address and token in ~/.config/kyb")
    print("kyb: removed the CLI, skill, hooks and local journal binary with its model")
    for item in left:
        print("kyb: kept " + item)
    print("kyb: kept recorded history: .git/kyb in each repository. Reinstall to search it again")


if __name__ == "__main__":
    main()
