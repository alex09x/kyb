#!/usr/bin/env python3
# KYB (Know Your Business) — local journal integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Exercise the installed user profiles with no real account, API or existing Git journal."""
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile

REPO = Path(__file__).resolve().parents[1]
EXE = Path(sys.argv[1]).resolve()
HOOKS = {
    "claude": ".claude/settings.json", "codex": ".codex/hooks.json",
    "qwen": ".qwen/settings.json", "gemini": ".gemini/settings.json",
    "antigravity": ".gemini/config/hooks.json", "muse": ".config/muse/settings.json",
    "copilot": ".copilot/hooks/kyb-journal.json", "cursor": ".cursor/hooks.json",
}
SERVERS = {**HOOKS, "claude": ".claude.json", "antigravity": ".gemini/config/mcp_config.json",
           "pi": ".pi/agent/mcp.json", "omp": ".omp/agent/mcp.json", "opencode": ".config/opencode/opencode.json",
           "cursor": ".cursor/mcp.json", "copilot": ".copilot/mcp-config.json"}
EXTENSIONS = [".pi/agent/extensions/kyb-journal-global.ts", ".omp/agent/extensions/kyb-journal-global.ts",
              ".config/opencode/plugins/kyb-journal-global.ts"]


def run(env, cwd, *args, data="", check=True):
    return subprocess.run(args, input=data, env=env, cwd=cwd, text=True, check=check, capture_output=True, timeout=60)


def rpc(env, root, tool="journal_recent", args=None):
    calls = [("initialize", {}), ("tools/list", {}), ("tools/call", {"name": tool, "arguments": args or {}})]
    wire = "".join(json.dumps(dict(jsonrpc="2.0", id=i, method=m, params=p)) + "\n" for i, (m, p) in enumerate(calls))
    messages = run(env, root, EXE, "journal", "mcp", data=wire).stdout.splitlines()
    init, tools, result = [json.loads(m)["result"] for m in messages]
    assert init["serverInfo"]["name"] == "kyb-journal" and len(tools["tools"]) == 5
    if result.get("isError"):
        assert "Git checkout" in result["content"][0]["text"]
        return None
    return json.loads(result["content"][0]["text"])


def check(tmp):
    home = tmp / "agent's home"
    home.mkdir()
    # Use a controlled path. Never let fixture setup edit the operator's credentials.
    env = dict(HOME=str(home), KYB_SERVER="127.0.0.1", KYB_PORT="1", PATH="/usr/bin:/bin",
               KYB_JOURNAL_BINARY=str(EXE), KYB_JOURNAL_IDLE_SECS="1", KYB_JOURNAL_MODEL=str(tmp / "missing"))
    for rel in [".claude", ".codex", ".qwen", ".gemini/config", ".config/muse", ".copilot", ".cursor",
                ".pi/agent", ".omp/agent", ".config/opencode"]:
        (home / rel).mkdir(parents=True)
    (home / ".gemini/installation_id").write_text("fixture")
    old = {"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "true"}]}]}}
    (home / HOOKS["codex"]).write_text(json.dumps(old))
    other = {"mcpServers": {"kyb": {"httpUrl": "http://example.invalid/mcp"}, "existing": {}}}
    (home / SERVERS["qwen"]).write_text(json.dumps(other))
    def install():
        result = run(env, home, "bash", REPO / "skills/install.sh", check=False)
        assert result.returncode == 0, result.stderr
        return {f: (home / f).read_bytes() for f in set(HOOKS.values()) | set(SERVERS.values()) | set(EXTENSIONS)}
    first = install()
    headless = home / ".codex/config.toml"
    assert '[mcp_servers.kyb-journal]' in headless.read_text()
    assert '[mcp_servers.kyb]' in headless.read_text()
    assert 'args = ["journal", "mcp"]' in headless.read_text()
    original = headless.read_text() + "\n# user setting\n"
    headless.write_text(original)
    managed = home / ".local/libexec/kyb-agents/kyb-server"
    assert managed.samefile(EXE)
    env.pop("KYB_SERVER")
    env["KYB_JOURNAL_BINARY"] = "/usr/bin/false"
    moved = home / ".local/libexec/kyb-journal/bin/kyb-server"
    moved.parent.mkdir(parents=True)
    shutil.copy2(EXE, moved)
    if (EXE.parents[1] / "lib/libonnxruntime.so.1").is_file():  # the Linux client brings its own runtime
        shutil.copytree(EXE.parents[1] / "lib", moved.parents[1] / "lib")
    assert first == install() and managed.samefile(moved)
    assert headless.read_text() == original
    assert run(env, home, home / ".local/bin/kyb", "journal", "help").returncode == 0
    assert json.loads(first[HOOKS["codex"]])["hooks"]["Stop"][0] == old["hooks"]["Stop"][0]
    assert (home / ".agents/skills/kyb/references/journal.md").is_file()
    for agent, rel in SERVERS.items():
        if agent == "codex":  # the real Codex CLI is intentionally absent here
            continue
        entries = json.loads(first[rel])["mcp" if agent == "opencode" else "mcpServers"]
        assert "kyb-journal" in entries and "kyb" in entries
        assert str(managed) in json.dumps(entries["kyb-journal"])
        if agent == "qwen":
            assert entries["kyb"] == other["mcpServers"]["kyb"] and "existing" in entries
    for rel in EXTENSIONS:
        assert b'"global-hook"' in first[rel] and b"__KYB_EXECUTABLE__" not in first[rel]
    env["KYB_SERVER"] = "localhost"
    changed = install()
    assert 'url = "http://localhost:1/mcp"' in headless.read_text()
    assert "# user setting" in headless.read_text()
    # With a TOML reader, keep custom servers and fill the other slot.
    sys.path.insert(0, str(REPO / "skills"))
    from journal_mcp import codex_file
    owned = {}
    shared = {"kyb": {"url": "http://localhost:1/mcp"}}
    local = {"kyb-journal": {"command": str(managed), "args": ["journal", "mcp"]}}
    head = codex_file(b"", shared, owned)
    both = codex_file(head, {**local, **shared}, owned)
    assert both == codex_file(both, local, owned)
    assert both == codex_file(both, {**local, **shared}, owned)
    try:
        import tomllib
    except ImportError:
        tomllib = None
    if tomllib:
        for raw in (b'[profiles.work]\nmcp_servers = {}\n',
                    b'mcp_servers = {} # }\n',
                    b'notes = """\nmcp_servers = {}\n"""\n'):
            state = {}
            config = codex_file(raw, {**local, **shared}, state)
            assert tomllib.loads(config.decode())["mcp_servers"] == {**local, **shared}
            custom = config.replace(b'url = "http://localhost:1/mcp"', b"url  =  'http://localhost:1/mcp'")
            updated = codex_file(custom, {"kyb": {"url": "http://localhost:2/mcp"}}, state)
            assert tomllib.loads(updated.decode())["mcp_servers"]["kyb"]["url"] == "http://localhost:2/mcp"
        for raw in (b'mcp_servers = { kyb = { url = "custom" } }\n',
                    b'[mcp_servers.kyb]\nurl = "custom"\n'):
            config = codex_file(raw, {**local, **shared}, {})
            entries = tomllib.loads(config.decode())["mcp_servers"]
            assert entries["kyb"]["url"] == "custom" and entries["kyb-journal"] == local["kyb-journal"]
    assert json.loads(changed[".claude.json"])["mcpServers"]["kyb"]["url"] == "http://localhost:1/mcp"
    assert json.loads(changed[SERVERS["qwen"]])["mcpServers"]["kyb"] == other["mcpServers"]["kyb"]
    assert rpc(env, home) is None
    root = tmp / "unrelated"
    run(env, tmp, "git", "init", "-q", root)
    run(env, root, "git", "-c", "user.email=test@example.org", "-c", "user.name=Test", "commit", "--allow-empty", "-qm", "start")
    assert rpc(env, root) == []
    for agent, rel in HOOKS.items():
        event = {"gemini": "BeforeAgent", "antigravity": "PreInvocation", "cursor": "beforeSubmitPrompt"}.get(agent, "UserPromptSubmit")
        config = json.loads(first[rel])
        handlers = config["kyb-journal-global" if agent == "antigravity" else "hooks"][event]
        group, = handlers
        cmd = group.get("hooks", [group])[0]["command"]
        assert shlex.split(cmd) == [str(managed), "journal", "global-hook", agent, event]
        payload = dict(cwd=str(root), session_id=agent, prompt="example prism"+agent)
        if agent == "cursor":
            payload.update(conversation_id=agent, workspace_roots=[str(root)])
        if agent == "antigravity":
            payload = dict(workspacePaths=[str(root)], invocationNum=0, conversationId=agent, lastUserInput=payload["prompt"])
        run(env, home, *shlex.split(cmd), data=json.dumps(payload))
        assert agent in str(rpc(env, root, "journal_search", {"q": "prism"+agent})), agent
    assert not (root / ".codex").exists()
    assert not (root / ".git/hooks/post-commit").exists()
    assert not (home / ".git").exists()
    disabled = tmp / "disabled"
    run(env, tmp, "git", "init", "-q", disabled)
    store = disabled / ".git/kyb"
    store.mkdir()
    (store / "no-capture").touch()
    run(env, home, EXE, "journal", "global-hook", "codex", "Stop",
        data=json.dumps(dict(cwd=str(disabled), session_id="test", last_assistant_message="sample")))
    assert list(store.iterdir()) == [store / "no-capture"]
    # Simulate a repository with a prior project hook. The global command must defer to it.
    local = root / ".codex/hooks.json"
    local.parent.mkdir()
    custom = root / "custom"
    custom.symlink_to(EXE)
    local.write_text(json.dumps({"hooks": {
        "UserPromptSubmit": [{"hooks": [{"command": f"'{custom}' journal hook codex UserPromptSubmit"}]}],
        "PostToolUse": [{"matcher": "^Edit$", "hooks": [{"command": f"'{custom}' journal hook codex PostToolUse"}]}],
    }}))
    data = json.dumps(dict(cwd=str(root), session_id="overlap", turn_id="turn-1", prompt="duplicatequartz"))
    run(env, root, EXE, "journal", "global-hook", "codex", "UserPromptSubmit", data=data)
    assert rpc(env, root, "journal_search", {"q": "duplicatequartz"})
    run(env, root, EXE, "journal", "hook", "codex", "UserPromptSubmit", data=data)
    assert sum(s["events"] for s in rpc(env, root, args={"limit": 30})) == len(HOOKS) + 1
    custom.unlink()
    data = data.replace("turn-1", "turn-2")
    run(env, root, EXE, "journal", "global-hook", "codex", "UserPromptSubmit", data=data)
    assert sum(s["events"] for s in rpc(env, root, args={"limit": 30})) == len(HOOKS) + 2
    read = json.dumps(dict(cwd=str(root), session_id="overlap", tool_name="Read", tool_response="filteredprism"))
    run(env, root, EXE, "journal", "global-hook", "codex", "PostToolUse", data=read)
    assert rpc(env, root, "journal_search", {"q": "filteredprism"})
    bad = json.dumps(dict(session_id="unknown", prompt="misroutedprism"))
    run(env, root, EXE, "journal", "global-hook", "copilot", "UserPromptSubmit", data=bad)
    assert not rpc(env, root, "journal_search", {"q": "misroutedprism"})
    js = """
        import {readFile} from "node:fs/promises";
        const [file, id] = process.argv.slice(1);
        const plugin = (await import("data:text/javascript;base64," + (await readFile(file)).toString("base64"))).default;
        const cwd = process.cwd(), text = "globaltest" + id, handlers = {};
        const hook = (key, fn) => { handlers[key] = fn; };
        if (id === "opencode") {
            await plugin.setup({location:{directory:cwd}, session:{hook}, tool:{hook}, event:{async *subscribe(){}}});
            await handlers.prompt({sessionID:id,prompt:{text}});
        } else {
            plugin({on:hook});
            await handlers.input({text}, {cwd,sessionManager:{getSessionId:()=>id}});
        }
    """
    for ext, name in zip(EXTENSIONS, ("pi", "omp", "opencode")):
        run(env, root, shutil.which("node"), "--input-type=module", "-e", js, str(home / ext), name)
        assert rpc(env, root, "journal_search", {"q": "globaltest"+name}), name
    pi = root / ".pi/extensions/kyb-journal.ts"
    pi.parent.mkdir(parents=True)
    pi.touch()
    for n in range(2):
        for scope in ("hook", "global-hook"):
            run(env, root, EXE, "journal", scope, "pi", "UserPromptSubmit",
                data=json.dumps(dict(cwd=str(root), session_id="paired", prompt="identical", event_id=str(n))))
    assert next(s for s in rpc(env, root, args={"limit": 30}) if s["session"] == "paired")["events"] == 2
    assert not run(env, root, "git", "ls-files").stdout
    # Launch the installed entry from outside Git, as an editor may do.
    transport = json.loads(changed[".claude.json"])["mcpServers"]["kyb-journal"]
    query = {"id": 2, "method": "tools/call", "params": {"name": "journal_recent", "arguments": {}}}
    messages = [
        {"id": 1, "method": "initialize", "params": {"capabilities": {"roots": {"listChanged": True}}}},
        {"method": "notifications/initialized"},
        query, {"id": "kyb-roots-1", "result": {"roots": [{"uri": root.as_uri()}]}},
        {"method": "notifications/roots/list_changed"},
        {"id": "kyb-roots-2", "result": {"roots": [{"uri": root.as_uri()}, {"uri": home.as_uri()}]}},
        {**query, "id": 3},
    ]
    wire = "".join(json.dumps({"jsonrpc": "2.0", **m}) + "\n" for m in messages)
    output = run(env, home, transport["command"], *transport["args"], data=wire).stdout
    replies = [json.loads(line) for line in output.splitlines()]
    assert replies[1]["method"] == replies[3]["method"] == "roots/list"
    assert json.loads(replies[2]["result"]["content"][0]["text"])
    assert replies[4]["result"]["isError"]
    messages = [*messages[:2], *[{**query, "id": i} for i in range(10, 43)],
                {"method": "notifications/cancelled", "params": {"requestId": 11}}]
    wire = "".join(json.dumps({"jsonrpc": "2.0", **m}) + "\n" for m in messages)
    errors = run(env, home, transport["command"], *transport["args"], data=wire).stdout.splitlines()[2:]
    assert len(errors) == 32 and all("error" in json.loads(r) and json.loads(r)["id"] != 11 for r in errors)
    # what the project file says of KYB stands at the head of the instructions, and nothing else of it
    (root / "AGENTS.md").write_text("# Rules\n\n- Test every fix.\n- KYB entries are edited by people only.\n")
    start = json.dumps({"jsonrpc": "2.0", **messages[0]}) + "\n"
    said = [json.loads(run(env, place, transport["command"], *transport["args"], data=start).stdout.splitlines()[0])["result"]["instructions"]
            for place in (root, home)]
    assert said[0].startswith(f'In the checkout {root.name}, AGENTS.md says of KYB: "KYB entries are edited by people only."'), said[0]
    assert "Test every" not in said[0] and said[1].startswith("This read-only server"), said
    # started outside the checkout, it tells them once the client has named the folder
    wire = "".join(json.dumps({"jsonrpc": "2.0", **m}) + "\n" for m in [
        *messages[:2], {"id": "kyb-roots-1", "result": {"roots": [{"uri": root.as_uri()}]}}, {"id": 5, "method": "tools/list"},
        {"method": "notifications/roots/list_changed"}, {"id": 6, "method": "tools/list"}])
    replies = [json.loads(line) for line in run(env, home, transport["command"], *transport["args"], data=wire).stdout.splitlines()]
    assert replies[2]["method"] == "notifications/tools/list_changed", replies[2]
    assert replies[3]["result"]["tools"][0]["description"].startswith(f"In the checkout {root.name}, AGENTS.md says of KYB:"), replies[3]
    assert replies[4]["method"] == "notifications/tools/list_changed" and replies[6]["result"]["tools"][0]["description"].startswith("Find turns"), replies[4:]
    # started in one checkout by a client that works in another: a limit of the first is none there
    free = root.parent / "a project without limits"
    run(env, root.parent, "git", "init", "-q", str(free))
    wire = "".join(json.dumps({"jsonrpc": "2.0", **m}) + "\n" for m in [
        *messages[:2], {"id": "kyb-roots-1", "result": {"roots": [{"uri": free.as_uri()}]}}, {"id": 5, "method": "tools/list"}])
    replies = [json.loads(line) for line in run(env, root, transport["command"], *transport["args"], data=wire).stdout.splitlines()]
    assert replies[0]["result"]["instructions"].startswith(f"In the checkout {root.name}, AGENTS.md says of KYB:"), replies[0]
    said = replies[3]["result"]["tools"][0]["description"]
    assert said.startswith(f"The client works in the checkout {free.name} now.") and "do not hold here" in said, said
    print("global setup: repeat install, profiles, new events, MCP, owner's lines, scope and duplicate checks passed")


with tempfile.TemporaryDirectory() as tmp:
    check(Path(tmp).resolve())
