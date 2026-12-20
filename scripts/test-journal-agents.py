#!/usr/bin/env python3
# KYB (Know Your Business) — exercise agent integrations from the local archive
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time


def check(archive, tmp):
    subprocess.run(["tar", "-xzf", archive, "-C", tmp], check=True)
    package = next(tmp.glob("kyb-*-apple-darwin"))
    target = tmp / "user's install"
    package.rename(target)
    cli = target / "bin/kyb"
    home = tmp / "home"
    repo = tmp / "project"
    repo.mkdir()
    env = dict(HOME=str(home), PATH="/usr/bin:/bin", GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="Fixture", GIT_COMMITTER_NAME="Fixture",
               GIT_AUTHOR_EMAIL="test@example.org", GIT_COMMITTER_EMAIL="test@example.org",
               KYB_JOURNAL_IDLE_SECS="2")
    if os.getenv("KYB_PI_SDK"):
        env["KYB_PI_SDK"] = os.environ["KYB_PI_SDK"]
    for folder in [".claude", ".codex", ".qwen", ".gemini/antigravity-cli", ".pi/agent",
                   ".config/muse", ".config/opencode", ".cursor", ".copilot"]:
        (home / folder).mkdir(parents=True, exist_ok=True)

    def run(*args, data=None, ok=True):
        p = subprocess.run(args, cwd=repo, env=env, input=data, text=True,
                           capture_output=True, timeout=30)
        assert (p.returncode == 0) == ok, (args[0], p.returncode, p.stderr[:500])
        return p.stdout

    run("git", "init", "-q", "-b", "main")
    run("git", "commit", "-q", "--allow-empty", "-m", "init")
    config = repo / ".agents/hooks.json"
    config.parent.mkdir()
    other = {"custom": {"enabled": False, "Stop": [{"command": "true"}]}}
    config.write_text(json.dumps(other))
    run(cli, "journal", "install", "--agent", ok=False)
    assert not (repo/".git/hooks/pre-push").exists()
    run(cli, "journal", "install")
    paths = [".claude/settings.local.json", ".codex/hooks.json", ".qwen/settings.json",
             ".agents/hooks.json", ".pi/extensions/kyb-journal.ts",
             ".muse/hooks.json", ".opencode/plugin/kyb-journal.ts",
             ".cursor/hooks.json", ".github/hooks/kyb-journal.json"]
    before = {f: (repo/f).read_bytes() for f in paths}
    run(cli, "journal", "install", "--agent", "agy", "--agent", "pi",
        "--agent", "muse", "--agent", "opencode", "--agent", "cursor", "--agent", "github-copilot")
    assert before == {f: (repo/f).read_bytes() for f in paths}
    assert not run("git", "status", "--porcelain")
    hooks = json.loads(config.read_text())
    assert hooks["custom"] == other["custom"]
    native = hooks["kyb-journal"]
    agy = "agy-example"
    transcript = home / ".gemini/antigravity-cli/brain" / agy / ".system_generated/logs/transcript.jsonl"
    transcript.parent.mkdir(parents=True)
    transcript.write_text("\n".join(map(json.dumps, [
        dict(type="PLANNER_RESPONSE", source="MODEL", content="prior reply"),
        dict(type="USER_INPUT", source="USER_EXPLICIT", content="Document orbit"),
        dict(type="PLANNER_RESPONSE", source="MODEL", content="Finished the orbit entry.",
             thinking="ignore-this-field"+"x"*1_100_000),
    ]))+"\n")

    def send(event, **fields):
        entry = native[event][0]
        command = entry["hooks"][0]["command"] if event == "PostToolUse" else entry["command"]
        msg = dict(cwd=str(repo), conversationId=agy, transcriptPath=str(transcript),
                   workspacePaths=[str(tmp), str(repo)], lastUserInput="Document orbit",
                   hookEventName=event, **fields)
        answer = json.loads(run("sh", "-c", command, data=json.dumps(msg)))
        assert answer == ({"decision": "stop"} if event == "Stop" else {})

    send("PreInvocation", invocationNum=0)
    send("PreInvocation", invocationNum=1)
    send("PostToolUse", toolCall=dict(id="agy-tool", name="edit_file",
                                     args=dict(Path=str(repo/"orbit.txt"), Target="old", Replacement="orbit entry")),
         result="Updated orbit.txt")
    send("Stop", fullyIdle=False)
    send("Stop", fullyIdle=True)
    script = Path(__file__).resolve().with_name("test-journal-pi.mjs")
    print(run(shutil.which("node"), script).strip())
    print(run(shutil.which("node"), script.with_name("test-journal-opencode.mjs")).strip())

    for agent, name in zip(("claude", "codex", "qwen", "muse"), paths[:3]+[paths[5]]):
        groups = json.loads((repo/name).read_text())["hooks"]
        for event, data in [
            ("UserPromptSubmit", dict(prompt="Document the comet")),
            ("PostToolUse", dict(tool_name="Write", tool_use_id="test",
                                 tool_input={"file_path":"comet.txt","content":"comet entry"}, tool_response="ok")),
            ("Stop", dict(last_assistant_message="Comet documented")),
        ]:
            assert len(groups[event]) == 1
            command = groups[event][0]["hooks"][0]["command"]
            assert f"journal hook {agent} {event}" in command
            msg = dict(session_id=agent+"-sample", cwd=str(repo), hook_event_name=event, **data)
            assert run("sh", "-c", command, data=json.dumps(msg)) == ""

    def read(session):
        return json.loads(run(cli, "journal", "show", session))

    def flat(agent, name, msg):
        cfg = json.loads((repo/paths[7 if agent=="cursor" else 8]).read_text())
        assert cfg["version"] == 1
        entry, = cfg["hooks"][name]
        assert f"journal hook {agent} {name}" in entry["command"]
        data = dict(msg, hook_event_name=name)
        result = run("sh", "-c", entry["command"], data=json.dumps(data))
        if agent == "cursor":
            assert json.loads(result) == ({"continue": True} if name=="beforeSubmitPrompt" else {})
        else:
            assert not result.strip()

    cursor = dict(conversation_id="cursor-example", workspace_roots=[str(repo)], generation_id="g1")
    flat("cursor", "beforeSubmitPrompt", dict(cursor, prompt="Summarize eclipse", user_email="ignore-this-email"))
    flat("cursor", "postToolUse", dict(cursor, cwd=str(repo), tool_name="Write",
                                     tool_input={"path":"orbit.txt","content":"eclipse"},
                                     tool_output=json.dumps({"success":True})))
    flat("cursor", "postToolUseFailure", dict(cursor, tool_name="Write", tool_input={"path":"bad.txt"},
                                            error_message="Denied"))
    flat("cursor", "afterAgentResponse", dict(cursor, text="Eclipse documented"))
    cursor_rows = read("cursor-example")
    assert [e["type"] for e in cursor_rows] == ["prompt","edit","tool","reply"]
    assert cursor_rows[1]["data"]["files"] == ["orbit.txt"]
    assert cursor_rows[-1]["data"]["reply"] == "Eclipse documented"
    for client in ("cli", "vscode"):
        sid = "copilot-"+client
        if client == "cli":
            log = home/".copilot/session-state"/sid/"events.jsonl"
            result = {"tool_result":{"result_type":"success","text_result_for_llm":"wrote guide"}}
        else:
            log = home/".config/Code/User/workspaceStorage/test/github.copilot-chat/transcripts"/(sid+".jsonl")
            result = {"tool_response":"wrote guide"}
        log.parent.mkdir(parents=True,exist_ok=True)
        messages = [dict(type="user.message", data={"content":"Document solar energy"}),
                    dict(type="assistant.message", data={"content":"Guide ready","reasoningText":"ignore-this-reasoning"}),
                    dict(type="assistant.turn_end",data={})]
        log.write_text("".join(json.dumps(m)+"\n" for m in messages))
        copilot = dict(session_id=sid, cwd=str(repo))
        flat("copilot","UserPromptSubmit",dict(copilot,prompt="Document solar energy"))
        flat("copilot","PostToolUse",dict(copilot,tool_name="edit",tool_input={"path":"guide.txt"},**result))
        flat("copilot","PostToolUseFailure",dict(copilot,tool_name="edit",tool_input={"path":"lost.txt"},error="denied"))
        flat("copilot","Stop",dict(copilot,transcript_path=str(log)))
        with log.open("a") as f:
            f.write(json.dumps(dict(type="user.message",data={"content":"Later"}))+"\n")
        flat("copilot","Stop",dict(copilot,transcript_path=str(log)))
        events = read(sid)
        assert [e["type"] for e in events] == ["prompt","edit","tool","reply"]
        assert events[1]["data"]["output"] == "wrote guide"
        assert events[-1]["data"]["reply"] == "Guide ready"
        if client == "vscode":
            edits = [{"filePath": name, "oldString": "old", "newString": "solar notes"}
                     for name in ("one.md", "two.md")]
            flat("copilot","PostToolUse",dict(copilot,tool_name="multi_replace_string_in_file",
                                             tool_input={"replacements":edits},tool_response="updated"))
            assert read(sid)[-1]["data"]["files"] == ["one.md","two.md"]
        else:
            for operation, status in [("view", "success"), ("str_replace", "failure")]:
                flat("copilot","PostToolUse",dict(copilot,tool_name="str_replace_editor",
                     tool_input={"path":"read.md","command":operation},tool_result={"result_type":status}))
            assert [event["type"] for event in read(sid)[-2:]] == ["tool","tool"]

    events = read(agy)
    assert [e["type"] for e in events] == ["prompt", "edit", "reply"]
    assert events[0]["data"]["prompt"] == "Document orbit"
    assert events[1]["data"]["files"] == ["orbit.txt"]
    assert json.loads(events[1]["data"]["input"])["new_string"] == "orbit entry"
    assert events[1]["data"]["output"] == "Updated orbit.txt"
    assert events[2]["data"]["reply"] == "Finished the orbit entry."
    pi = read("pi-example-one")
    assert [e["type"] for e in pi] == ["prompt", "edit", "reply"]
    assert pi[1]["data"]["files"] == ["sample.txt"]
    assert json.loads(pi[1]["data"]["input"])["edits"][0]["new_string"] == "meteor change"
    assert pi[2]["data"]["reply"] == "Finished the meteor report."
    assert [e["type"] for e in read("pi-example-two")] == ["prompt", "tool"]
    for version in ("legacy", "current", "v2"):
        events = read("opencode-"+version)
        if version == "current":
            assert [e["type"] for e in events[3:]] == ["reply", "prompt"]
            assert events[3]["data"]["reply"] == "Resumed reply"
            events = events[:3]
        if version == "v2":
            # the second prompt arrived before the first execution's success was read
            assert [e["type"] for e in events] == ["prompt", "edit", "prompt", "reply", "reply"]
            assert events[4]["data"]["reply"] == "Nebula checked"
            events = [events[0], events[1], events[3]]
        assert [e["type"] for e in events] == ["prompt", "edit", "reply"]
        assert events[1]["data"]["files"] == ["nebula.txt"]
        assert json.loads(events[1]["data"]["input"])["new_string"] == "updated"
        assert events[2]["data"]["reply"] == ("Nebula\nfinished" if version == "v2" else "Nebula finished")
    expected = dict(antigravity=3, pi=5, opencode=13, muse=3, claude=3, codex=3, qwen=3, cursor=4, copilot=11)
    for agent in expected:
        marker = {"pi":"meteor","antigravity":"orbit","opencode":"nebula","cursor":"eclipse","copilot":"solar"}.get(agent,"comet")
        found = json.loads(run(cli, "journal", "search", "--events", marker, "agent:"+agent))
        assert found and all(e["agent"] == agent for e in found)
    with sqlite3.connect(repo/".git/kyb/index.sqlite") as db:
        deadline = time.monotonic() + 10
        while True:
            counts = db.execute("SELECT agent,count(*) FROM events e JOIN chunks c ON c.event=e.rowid "
                                "JOIN vectors v ON v.chunk=c.id WHERE length(v.vec)=768 GROUP BY agent").fetchall()
            if dict(counts) == expected or time.monotonic() >= deadline:
                break
            time.sleep(.1)
        assert dict(counts) == expected, counts
        assert db.execute("SELECT count(*) FROM events WHERE text LIKE '%ignore-this-%'").fetchone()[0] == 0
    wt = tmp/"worktree"
    run("git", "worktree", "add", "-q", "-b", "topic", wt)
    assert all((wt/f).exists() for f in paths)
    assert not run("git", "-C", wt, "status", "--porcelain")
    print("Packaged agent hooks, worktree and CLI search passed. Vectors by client", dict(counts))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="kyb-hooks-") as work:
        check(Path(sys.argv[1]).resolve(), Path(work))
