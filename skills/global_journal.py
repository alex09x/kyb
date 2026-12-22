#!/usr/bin/env python3
# KYB (Know Your Business) — local journal integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Configure existing user profiles. Never enroll, import or trust a checkout."""
import hashlib
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path
from urllib.parse import urlsplit

from trust_codex import codex_hooks
from journal_mcp import add_servers, codex_servers, server_configs

HOME = Path.home()
XDG = Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config")
CLI = HOME / ".local/bin/kyb"
MARK = "// KYB global journal sha256="
EVENTS = ("UserPromptSubmit", "PostToolUse", "Stop")


def root(name, default):
    return Path(os.environ.get(name) or default)


def profiles():
    for name, directory, hooks, mcp in [
        ("codex", root("CODEX_HOME", HOME / ".codex"), "hooks.json", None),
        ("claude", root("CLAUDE_CONFIG_DIR", HOME / ".claude"), "settings.json", None),
        ("qwen", root("QWEN_HOME", HOME / ".qwen"), "settings.json", "settings.json"),
        ("antigravity", HOME / ".gemini/config", "hooks.json", "mcp_config.json"),
        ("gemini", HOME / ".gemini", "settings.json", "settings.json"),
        ("muse", XDG / "muse", "settings.json", "settings.json"),
        ("cursor", root("CURSOR_CONFIG_DIR", HOME / ".cursor"), "hooks.json", "mcp.json"),
        ("copilot", root("COPILOT_HOME", HOME / ".copilot"), "hooks/kyb-journal.json", "mcp-config.json"),
        ("pi", root("PI_CODING_AGENT_DIR", HOME / ".pi/agent"), "extensions/kyb-journal-global.ts", "mcp.json"),
        ("omp", HOME / ".omp/agent", "extensions/kyb-journal-global.ts", "mcp.json"),
        ("opencode", root("OPENCODE_CONFIG_DIR", XDG / "opencode"), "plugins/kyb-journal-global.ts", "opencode.json"),
    ]:
        if name == "antigravity":
            if not (directory.is_dir() or any((directory.parent / sub).is_dir()
                    for sub in ("antigravity", "antigravity-cli", "antigravity-ide"))):
                continue
        elif name == "gemini":
            if not (directory / "settings.json").exists() and not (directory / "installation_id").is_file() and not (
                directory.is_dir() and shutil.which("gemini")
            ):
                continue
        elif name == "opencode" and (HOME / ".opencode").is_dir():
            pass
        elif not directory.is_dir():
            continue
        if not directory.is_absolute():
            raise ValueError("agent profile root must be absolute")
        yield name, directory, directory / hooks, directory / mcp if mcp else None


def read(path):
    if path.is_symlink() or path.parent.is_symlink():
        raise ValueError(f"refusing symlink at {path}")
    return path.read_bytes() if path.exists() else None


def replace(path, before, content):
    if content == before:
        return
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        tmp = Path(stream.name)
        stream.write(content)
    try:
        if read(path) != before:
            raise RuntimeError(f"concurrent edit of {path}, retry")
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def configure(path, update):
    old = read(path)
    data = json.loads(old) if old is not None else {}
    if not isinstance(data, dict):
        raise ValueError(f"expected an object in {path}")
    update(data)
    if old is None or data != json.loads(old):
        replace(path, old, (json.dumps(data, indent=2, ensure_ascii=False) + "\n").encode())


def shared_skill():
    """Use the shared catalog. Link to a managed copy to avoid duplicate Pi entries."""
    src = Path(__file__).resolve().parent / "kyb"
    dest = HOME / ".agents/skills/kyb"
    files = [Path("SKILL.md"), *(p.relative_to(src) for p in (src / "references").glob("*.md"))]
    managed = root("CLAUDE_CONFIG_DIR", HOME / ".claude") / "skills/kyb"
    if dest.is_symlink() and dest.resolve() == managed.resolve() and managed.is_dir():
        return
    if dest.is_symlink() or (dest.exists() and not dest.is_dir()):
        raise ValueError("custom shared skill path")
    if dest.exists() and not (dest / ".kyb-managed").is_file():
        lock = HOME / ".agents/.skill-lock.json"
        entry = json.loads(lock.read_text()).get("skills", {}).get("kyb", {}) if lock.exists() else {}
        codex = root("CODEX_HOME", HOME / ".codex") / "skills/kyb"
        if entry.get("sourceType") != "local" or entry.get("source") != str(codex):
            if all((dest / f).is_file() and (dest / f).read_bytes() == (src / f).read_bytes() for f in files):
                return
            print("kyb: preserving custom ~/.agents/skills/kyb. Check its source.", file=sys.stderr)
            return
    if not dest.exists() and managed.is_dir() and not managed.is_symlink():
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.symlink_to(managed, target_is_directory=True)
        return
    for f in files:
        replace(dest / f, read(dest / f), (src / f).read_bytes())
    replace(dest / ".kyb-managed", read(dest / ".kyb-managed"), b"1\n")


def install_extension(path, template):
    old = read(path)
    if old is not None:
        header, _, body = old.partition(b"\n")
        if header != (MARK + hashlib.sha256(body).hexdigest()).encode():
            raise ValueError(f"keep customized extension {path}")
    content = template.encode()
    tag = MARK + hashlib.sha256(content).hexdigest()
    replace(path, old, (tag + "\n").encode() + content)


def hook_commands(group):
    return [h.get("command") for h in group.get("hooks", [group])]


def hooks(data, agent, template):
    if agent == "antigravity":
        key = "kyb-journal-global"
        expected = template["kyb-journal"]
        previous = data.get(key, {})
        if "enabled" in previous:
            expected["enabled"] = previous["enabled"]
        if previous and previous != expected:
            raise ValueError("keep customized global journal hooks")
        data[key] = expected
        return
    if "version" in template and data.setdefault("version", 1) != 1:
        raise ValueError("unsupported hooks version")
    groups = data.setdefault("hooks", {})
    for event, (wanted,) in template["hooks"].items():
        entries = groups.setdefault(event, [])
        command, = hook_commands(wanted)
        if any(command in hook_commands(g) for g in entries):
            continue
        # The early Codex setup used a launcher at this path. Preserve group indices.
        previous = shlex.join([str(CLI.with_name("kyb-journal-hook")), agent, event])
        index = next((n for n, g in enumerate(entries) if hook_commands(g) == [previous]), None)
        if agent == "codex" and index is not None and entries[index] == {
                **wanted, "hooks": [{"command": previous, "type": "command", "timeout": 12}]}:
            entries[index] = wanted
        else:
            entries.append(wanted)


def setup(agent, directory, config, servers, exe, url):
    if exe:
        template = subprocess.run([exe, "journal", "global-template", agent, exe],
                                  cwd=HOME, check=True, capture_output=True, text=True, timeout=12).stdout
        if config.suffix == ".ts":
            install_extension(config, template)
        else:
            spec = json.loads(template)
            configure(config, lambda d: hooks(d, agent, spec))
            if agent == "codex" and shutil.which("codex"):
                commands = {ev: hook_commands(spec["hooks"][ev][0])[0] for ev in EVENTS}
                codex_hooks(directory, commands)
    entries = server_configs(agent, exe, url)
    if entries:
        tag = hashlib.sha256(str(directory).encode()).hexdigest()[:16]
        state = HOME / ".config/kyb/managed" / f"{agent}-{tag}.json"
        before = read(state)
        owned = json.loads(before or b"{}")
        if agent == "codex":
            if not shutil.which("codex"):
                # A headless profile can precede the CLI. Create only a new
                # config and never rewrite a user's TOML without Codex.
                path = directory / "config.toml"
                if read(path) is None:
                    lines = []
                    for key, entry in entries.items():
                        lines.append(f"[mcp_servers.{key}]")
                        lines.extend(f"{k} = {json.dumps(v, ensure_ascii=False)}" for k, v in entry.items())
                    with path.open("x", encoding="utf-8") as stream:
                        stream.write("\n".join(lines) + "\n")
                print("kyb: Codex CLI unavailable. Existing TOML is preserved. Rerun setup with Codex for hook trust.")
                return
            codex_servers(entries, owned)
        else:
            if agent == "claude":
                servers = directory / ".claude.json" if os.environ.get("CLAUDE_CONFIG_DIR") else HOME / ".claude.json"
                for name, entry in entries.items():
                    entry["type"] = "http" if name == "kyb" else "stdio"
            configure(servers, lambda d: add_servers(d, agent, entries, owned))
        replace(state, before, json.dumps(owned, sort_keys=True).encode())
    print(f"kyb: {agent} " + ("global hook, " if exe else "") + ", ".join(entries))


def stable_binary(exe):
    """Keep hook commands, trust hashes and MCP registrations stable across upgrades."""
    link = HOME / ".local/libexec/kyb-agents/kyb-server"
    if not exe:
        if link.is_symlink():
            raise RuntimeError("The installed journal is unavailable. Restore the host binary and rerun setup.")
        return ""
    target = Path(exe).absolute()
    if link.parent.is_symlink() or (link.exists() and not link.is_symlink()):
        raise ValueError("refusing to overwrite a custom journal executable")
    path = target
    for _ in range(40):
        path = path.parent.resolve() / path.name
        if path == link.parent.resolve() / link.name:
            return str(link)
        if not path.is_symlink():
            break
        path = path.parent / os.readlink(path)
    else:
        raise ValueError("journal executable link chain is too deep")
    if link.is_symlink() and Path(os.readlink(link)) == target:
        return str(link)
    link.parent.mkdir(parents=True, exist_ok=True)
    tmp = link.with_name(uuid.uuid4().hex)
    tmp.symlink_to(target)
    try:
        os.replace(tmp, link)
    finally:
        tmp.unlink(missing_ok=True)
    return str(link)


def main():
    os.umask(0o077)
    exe = stable_binary(sys.argv[1])
    server = os.environ.get("KYB_SERVER", "")
    host_file = HOME / ".config/kyb/host"
    if not server and host_file.is_file():
        server = host_file.read_text().strip()
    url = ""
    if server:
        parsed = urlsplit(server if "://" in server else "//" + server)
        if (parsed.scheme not in ("", "http", "https") or not parsed.hostname or parsed.username is not None
                or parsed.query or parsed.fragment or parsed.path not in ("", "/")):
            raise ValueError("expected KYB_SERVER to be a host without credentials")
        port = parsed.port or int(os.environ.get("KYB_PORT") or 9310)
        host = f"[{parsed.hostname}]" if ":" in parsed.hostname else parsed.hostname
        url = f"{parsed.scheme or 'http'}://{host}:{port}/mcp"
    failed = []
    found = list(profiles())
    if found or (XDG / "zed").is_dir():
        try:
            shared_skill()
        except (OSError, ValueError, TypeError, AttributeError):
            print("kyb: could not install the shared skill. Check permissions and the skills lock file.", file=sys.stderr)
            failed.append("shared skill")
    for agent, directory, hook, servers in found:
        try:
            setup(agent, directory, hook, servers, exe, url)
        except (OSError, ValueError, RuntimeError, TypeError, KeyError, AttributeError, subprocess.SubprocessError) as e:
            print(f"kyb: check {agent} settings ({type(e).__name__})", file=sys.stderr)
            failed.append(agent)
    if failed:
        sys.exit("kyb: incomplete agent setup: " + ", ".join(failed))


if __name__ == "__main__":
    main()
