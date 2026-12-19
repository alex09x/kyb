# KYB (Know Your Business) — session journal prototype: end-to-end in a throwaway repository
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from kyb_journal import capture, commands  # noqa: E402
from kyb_journal.gitstore import NOTES_REF, Repo  # noqa: E402
from kyb_journal.install import install  # noqa: E402

BIN = str(Path(__file__).resolve().parents[1] / "bin" / "kyb-journal")


def git(cwd, *args, check=True):
    env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.com",
               GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.com")
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, env=env, check=check)


class JournalTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name) / "proj"
        self.dir.mkdir()
        git(self.dir, "init", "-q", "-b", "main")
        (self.dir / "app.py").write_text("def a():\n    return 1\n")
        git(self.dir, "add", "app.py")
        git(self.dir, "commit", "-q", "-m", "init")
        self.repo = Repo.find(self.dir)

    def tearDown(self):
        self.tmp.cleanup()

    def _session(self, sid="s-1"):
        transcript = Path(self.tmp.name) / "t.jsonl"
        transcript.write_text("\n".join(json.dumps(x) for x in [
            {"message": {"role": "user", "content": "make a() return two"}},
            {"message": {"role": "assistant", "content": [{"type": "text", "text": "Done: a() returns 2 now."}]}},
        ]) + "\n")
        base = {"session_id": sid, "cwd": str(self.dir), "transcript_path": str(transcript)}
        capture.record("claude", "UserPromptSubmit", dict(base, prompt="make a() return two, token=ghp_" + "Z" * 36))
        (self.dir / "app.py").write_text("def a():\n    return 2\n")
        capture.record("claude", "PostToolUse", dict(base, tool_name="Edit", tool_use_id="tu1",
                                                     tool_input={"file_path": str(self.dir / "app.py")}, tool_response="ok"))
        return capture.record("claude", "Stop", base)

    def test_events_chain_in_a_local_ref_with_a_snapshot(self):
        index_before = hashlib.sha256((self.dir / ".git" / "index").read_bytes()).hexdigest()
        reply = self._session()
        ref = self.repo.ref_for("s-1")
        events = self.repo.events(ref)
        self.assertEqual([e["type"] for _, e in events], ["prompt", "edit", "reply"])
        self.assertEqual([e["seq"] for _, e in events], [1, 2, 3])
        self.assertEqual(events[1][1]["data"]["files"], ["app.py"])
        # the reply commit has the snapshot as second parent, holding the edited file
        parents = git(self.dir, "rev-list", "--parents", "-n1", reply).stdout.split()
        self.assertEqual(len(parents), 3)
        self.assertIn("return 2", git(self.dir, "show", f"{parents[2]}:app.py").stdout)
        # the user's index and branch are untouched
        self.assertEqual(hashlib.sha256((self.dir / ".git" / "index").read_bytes()).hexdigest(), index_before)
        self.assertEqual(git(self.dir, "branch", "--list").stdout.strip(), "* main")
        # the planted token never reached git
        all_objects = git(self.dir, "log", "--all", "-p", "--format=%B").stdout + git(self.dir, "show", f"{ref}~2:event.json").stdout
        self.assertNotIn("ghp_" + "Z" * 36, all_objects)
        self.assertEqual(events[0][1]["redacted"], 1)

    def test_commit_link_why_and_search(self):
        self._session()
        git(self.dir, "commit", "-q", "-am", "a returns two")
        capture.link_commit(self.repo)
        head = git(self.dir, "rev-parse", "HEAD").stdout.strip()
        note = json.loads(git(self.dir, "notes", "--ref", NOTES_REF, "show", head).stdout)
        self.assertEqual(note["session"], "s-1")
        self.assertEqual(note["events"], [1, 3])
        w = commands.why(self.repo, "app.py", 2)
        self.assertEqual(w["commit"], head)
        self.assertEqual(w["session"], "s-1")
        self.assertTrue(w["prompts"][0].startswith("make a() return two"))
        self.assertEqual([e["seq"] for e in w["edits"]], [2])
        hits = commands.search(self.repo, "returns")
        self.assertTrue(any(h["type"] == "reply" for h in hits))
        self.assertTrue(commands.search(self.repo, "file:app.py type:edit"))
        recent = commands.recent(self.repo)
        self.assertEqual(recent[0]["commits"], ["a returns two"])

    def test_pre_push_refuses_journal_refs(self):
        self._session()
        install(self.repo, BIN)
        remote = Path(self.tmp.name) / "remote.git"
        git(self.tmp.name, "init", "-q", "--bare", str(remote))
        git(self.dir, "remote", "add", "origin", str(remote))
        self.assertEqual(git(self.dir, "push", "-q", "origin", "main", check=False).returncode, 0)
        r = git(self.dir, "push", "origin", "refs/kyb/journal/s-1", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("stays local", r.stderr)
        r = git(self.dir, "push", "--mirror", "origin", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(git(str(remote), "for-each-ref", "refs/kyb").stdout, "")

    def _objects(self) -> str:
        """The text of every event the journal holds, plus all refs' history."""
        out = git(self.dir, "log", "--all", "-p", "--format=%B").stdout
        for ref in self.repo.sessions():
            for sha, ev in self.repo.events(ref):
                out += json.dumps(ev)
        return out

    def test_a_long_output_is_redacted_before_it_is_clipped(self):
        key = "-----BEGIN RSA PRIVATE KEY-----\n" + "QUJD" * 1000 + "\n-----END RSA PRIVATE KEY-----"
        capture.record("claude", "PostToolUse", {"session_id": "s-2", "cwd": str(self.dir), "tool_name": "Bash",
                                                 "tool_input": {"command": "cat id_rsa"}, "tool_response": key})
        self.assertNotIn("QUJDQUJD", self._objects())

    def test_commit_subject_and_branch_are_redacted(self):
        token = "ghp_" + "Y" * 36
        git(self.dir, "switch", "-q", "-c", f"feature/{token}")
        self._session("s-3")
        git(self.dir, "commit", "-q", "-am", f"fix login, password=hunter2-real")
        capture.link_commit(self.repo)
        # only the journal's own events count: the code commit's message is the user's
        journal_text = "".join(json.dumps(ev) for ref in self.repo.sessions() for _, ev in self.repo.events(ref))
        self.assertNotIn(token, journal_text)
        self.assertNotIn("hunter2-real", journal_text)

    def test_an_existing_pre_push_hook_is_kept_and_the_guard_still_runs(self):
        hooks = self.dir / ".git" / "hooks"
        own = hooks / "pre-push"
        marker = Path(self.tmp.name) / "own-hook-ran"
        own.write_text(f"#!/bin/sh\ncat > /dev/null\ntouch {marker}\nexit 0\n")
        own.chmod(0o755)
        self._session("s-4")
        install(self.repo, BIN)
        self.assertTrue((hooks / "pre-push.pre-kyb").exists())
        remote = Path(self.tmp.name) / "remote2.git"
        git(self.tmp.name, "init", "-q", "--bare", str(remote))
        git(self.dir, "remote", "add", "origin", str(remote))
        self.assertEqual(git(self.dir, "push", "-q", "origin", "main", check=False).returncode, 0)
        self.assertTrue(marker.exists(), "the project's own pre-push hook must still run")
        self.assertNotEqual(git(self.dir, "push", "--mirror", "origin", check=False).returncode, 0)
        self.assertEqual(git(str(remote), "for-each-ref", "refs/kyb", "refs/notes").stdout, "")

    def test_install_merges_claude_settings(self):
        settings = self.dir / ".claude" / "settings.local.json"
        settings.parent.mkdir()
        settings.write_text(json.dumps({"permissions": {"allow": ["Bash(ls)"]}}))
        install(self.repo, BIN)
        install(self.repo, BIN)  # idempotent
        cfg = json.loads(settings.read_text())
        self.assertEqual(cfg["permissions"], {"allow": ["Bash(ls)"]})
        self.assertEqual(len(cfg["hooks"]["Stop"]), 1)


if __name__ == "__main__":
    unittest.main()
