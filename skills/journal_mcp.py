# KYB (Know Your Business) — local journal integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""MCP configuration shapes and safe upgrades of installer-owned records."""
import hashlib
import json
import re
from pathlib import Path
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


def toml_change(raw, name, entry, previous, section, parser, expected):
    """Accept a candidate only if the parsed document changed exactly as requested."""
    def candidates():
        if previous is None:
            yield raw + ("" if not raw or raw.endswith("\n") else "\n") + section(name, entry)
            fields = ", ".join(f"{k} = {json.dumps(v, ensure_ascii=False)}" for k, v in entry.items())
            for match in re.finditer(r'(?m)^[ \t]*mcp_servers[ \t]*=[ \t]*\{(.*)$', raw):
                for end in re.finditer("}", match[1]):
                    pos = match.start(1) + end.start()
                    sep = ", " if raw[match.start(1):pos].strip() else ""
                    yield raw[:pos] + sep + name + " = { " + fields + " }" + raw[pos:]
        else:
            # Only the URL or the managed executable can change. Keep quoting
            # and comments elsewhere intact, including similarly named keys.
            field = "url" if "url" in entry else "command"
            pattern = rf"""(?<![\w-]){field}\s*=\s*("(?:\\.|[^"\\])*"|'[^']*')"""
            for match in re.finditer(pattern, raw):
                yield raw[:match.start(1)] + json.dumps(entry[field], ensure_ascii=False) + raw[match.end(1):]

    for candidate in candidates():
        try:
            if parser.loads(candidate) == expected:
                return candidate
        except ValueError:
            continue
    raise ValueError(f"cannot safely merge Codex MCP entry {name}")


def codex_file(before, entries, owned):
    """Append missing sections without reserializing unrelated TOML."""
    def section(name, entry):
        lines = [f"[mcp_servers.{name}]"]
        for key in ("command", "args", "url"):
            if key in entry:
                lines.append(f"{key} = {json.dumps(entry[key], ensure_ascii=False)}")
        return "\n".join(lines) + "\n"

    raw = before.decode("utf-8")
    try:
        import tomllib
    except ImportError:
        try:
            import tomli as tomllib
        except ImportError:
            try:
                from pip._vendor import tomli as tomllib
            except ImportError:
                tomllib = None
    if tomllib:
        parsed = tomllib.loads(raw)
        current = parsed.get("mcp_servers", {})
    else:
        # Match complete generated blocks in file order. Preserve unrelated
        # entries by refusing to guess at arbitrary TOML without a parser.
        current = {}
        lines = "".join(line for line in raw.splitlines(keepends=True)
                        if line.strip() and not line.lstrip().startswith("#"))
        while lines:
            for name in ("kyb", "kyb-journal"):
                saved = owned.get("generated:" + name, entries.get(name))
                if saved and name not in current and lines.startswith(section(name, saved)):
                    current[name] = saved
                    lines = lines[len(section(name, saved)):]
                    break
            else:
                raise RuntimeError("install Codex or a TOML parser to merge existing settings")
    expected = dict(current)
    for name, entry in entries.items():
        key = "headless:" + name
        previous = current.get(name)
        if name in current:
            if owned.get(key) != fingerprint(previous) and not (name in owned and previous == entry):
                if previous != entry:
                    print(f"kyb: preserving custom Codex entry for {name}")
                continue
        expected[name] = entry
        if previous != entry and tomllib:
            raw = toml_change(raw, name, entry, previous, section, tomllib, {**parsed, "mcp_servers": expected})
        elif previous is None:
            if raw and not raw.endswith("\n"):
                raw += "\n"
            raw += section(name, entry)
        elif previous != entry:
            if raw.count(section(name, previous)) != 1:
                raise ValueError(f"check modified Codex entry for {name}")
            raw = raw.replace(section(name, previous), section(name, entry))
        if previous != entry:
            owned.pop(name, None)
        owned[key] = fingerprint(entry)
        owned["generated:" + name] = entry
    if tomllib:
        parsed["mcp_servers"] = expected
        if tomllib.loads(raw) != parsed:
            raise ValueError("incomplete Codex MCP settings")
    return raw.encode("utf-8")


def codex_servers(entries, owned):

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
            previous = owned.get("headless:" + key)
            transport = item.get("transport") or {}
            saved = {k: transport.get(k) for k in data}
            if key not in owned and previous == fingerprint(saved) and all(
                not v for k, v in transport.items() if k not in data and k != "type"
            ):
                owned[key] = fingerprint(item)
            if not item.get("enabled") or owned.get(key) != fingerprint(item):
                owned.pop(key, None)
                owned.pop("headless:" + key, None)
                owned.pop("generated:" + key, None)
                continue
            if all(item["transport"].get(k) == v for k, v in data.items()):
                owned["headless:" + key] = fingerprint(data)
                owned["generated:" + key] = data
                continue
        if "command" in data:
            run("add", key, "--", data["command"], *data["args"])
        else:
            run("add", key, "--url", data["url"])
        owned[key] = fingerprint(settings(current()[key]))
        owned["headless:" + key] = fingerprint(data)
        owned["generated:" + key] = data
    return True
