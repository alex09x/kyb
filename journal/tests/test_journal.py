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
from kyb_journal.install import ForeignHook, install  # noqa: E402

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
        # the tests exercise the redaction path explicitly; the prototype ships with it off
        self._redact = capture.REDACT
        capture.REDACT = True

    def tearDown(self):
        capture.REDACT = self._redact
        self.tmp.cleanup()

    def test_redaction_is_off_unless_asked_for(self):
        env = dict(os.environ)
        env.pop("KYB_JOURNAL_REDACT", None)
        r = subprocess.run([sys.executable, "-c", "import sys; sys.path.insert(0, sys.argv[1]); "
                            "from kyb_journal import capture; print(capture.REDACT)", str(Path(BIN).parents[1])],
                           capture_output=True, text=True, env=env)
        self.assertEqual(r.stdout.strip(), "False")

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
        capture.SNAPSHOTS = True
        try:
            reply = self._session()
        finally:
            capture.SNAPSHOTS = False
        ref = self.repo.ref_for("s-1")
        events = self.repo.events(ref)
        self.assertEqual([e["type"] for _, e in events], ["prompt", "edit", "reply"])
        self.assertEqual([e["seq"] for _, e in events], [1, 2, 3])
        self.assertEqual(events[1][1]["data"]["files"], ["app.py"])
        # the reply commit has the snapshot as second parent, holding the edited file
        parents = self.repo.jgit("rev-list", "--parents", "-n1", reply).split()
        self.assertEqual(len(parents), 3)
        self.assertIn("return 2", self.repo.jgit("show", f"{parents[2]}:app.py"))
        # the user's index and branch are untouched
        self.assertEqual(hashlib.sha256((self.dir / ".git" / "index").read_bytes()).hexdigest(), index_before)
        self.assertEqual(git(self.dir, "branch", "--list").stdout.strip(), "* main")
        # the planted token never reached git
        self.assertNotIn("ghp_" + "Z" * 36, self.repo.jgit("show", f"{ref}~2:event.json"))
        self.assertEqual(events[0][1]["redacted"], 1)

    def test_the_project_repository_holds_no_journal_refs_or_objects(self):
        reply = self._session()
        self.assertEqual(git(self.dir, "for-each-ref", "refs/kyb").stdout, "")
        self.assertNotEqual(git(self.dir, "cat-file", "-e", reply, check=False).returncode, 0)
        j = self.repo.journal_dir
        self.assertEqual(j.stat().st_mode & 0o077, 0, "the private store must be closed to group and others")
        self.assertEqual((j / "objects").stat().st_mode & 0o077, 0)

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

    def test_a_mirror_push_carries_no_journal_and_the_notes_are_refused(self):
        self._session()
        git(self.dir, "commit", "-q", "-am", "a returns two")
        capture.link_commit(self.repo)
        install(self.repo, BIN)
        remote = Path(self.tmp.name) / "remote.git"
        git(self.tmp.name, "init", "-q", "--bare", str(remote))
        git(self.dir, "remote", "add", "origin", str(remote))
        self.assertEqual(git(self.dir, "push", "-q", "origin", "main", check=False).returncode, 0)
        r = git(self.dir, "push", "origin", NOTES_REF, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("stays local", r.stderr)
        self.assertNotEqual(git(self.dir, "push", "--mirror", "origin", check=False).returncode, 0)
        self.assertEqual(git(str(remote), "for-each-ref", "refs/kyb", "refs/notes").stdout, "")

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

    def test_a_projects_own_hook_or_hook_manager_blocks_install(self):
        hooks = self.dir / ".git" / "hooks"
        own = hooks / "pre-push"
        own.write_text("#!/bin/sh\nexit 0\n")
        own.chmod(0o755)
        with self.assertRaises(ForeignHook):
            install(self.repo, BIN)
        self.assertEqual(own.read_text(), "#!/bin/sh\nexit 0\n")  # untouched
        self.assertFalse((self.dir / ".claude" / "settings.local.json").exists())  # capture not enabled
        own.unlink()
        git(self.dir, "config", "core.hooksPath", ".husky/_")
        with self.assertRaises(ForeignHook):
            install(self.repo, BIN)
        self.assertFalse((self.dir / ".claude" / "settings.local.json").exists())

    def test_snapshots_are_off_by_default_and_never_a_first_parent(self):
        reply = capture.record("claude", "Stop", {"session_id": "s-5", "cwd": str(self.dir)})
        self.assertEqual(len(self.repo.jgit("rev-list", "--parents", "-n1", reply).split()), 1)
        capture.SNAPSHOTS = True
        try:
            first = capture.record("claude", "Stop", {"session_id": "s-6", "cwd": str(self.dir)})
        finally:
            capture.SNAPSHOTS = False
        # the first event of a session has no parent at all, so events() never walks into project history
        self.assertEqual(len(self.repo.jgit("rev-list", "--parents", "-n1", first).split()), 1)
        self.assertEqual([e["type"] for _, e in self.repo.events(self.repo.ref_for("s-6"))], ["reply"])

    def test_a_second_commit_without_new_events_and_an_unrelated_session_are_not_linked(self):
        self._session()
        git(self.dir, "commit", "-q", "-am", "first")
        capture.link_commit(self.repo)
        (self.dir / "other.txt").write_text("x\n")
        git(self.dir, "add", "other.txt")
        git(self.dir, "commit", "-q", "-m", "second, by hand")
        self.assertIsNone(capture.link_commit(self.repo))
        # a session that worked on a different file does not claim the commit either
        capture.record("claude", "PostToolUse", {"session_id": "s-7", "cwd": str(self.dir), "tool_name": "Edit",
                                                 "tool_input": {"file_path": str(self.dir / "app.py")}})
        (self.dir / "third.txt").write_text("y\n")
        git(self.dir, "add", "third.txt")
        git(self.dir, "commit", "-q", "-m", "third")
        self.assertIsNone(capture.link_commit(self.repo))
        head = git(self.dir, "rev-parse", "HEAD").stdout.strip()
        self.assertEqual(commands.why(self.repo, "third.txt", 1)["session"], None)
        self.assertEqual(git(self.dir, "notes", "--ref", NOTES_REF, "show", head, check=False).returncode != 0, True)

    def test_pre_push_refuses_journal_commits_pushed_by_sha(self):
        self._session()
        install(self.repo, BIN)
        remote = Path(self.tmp.name) / "remote3.git"
        git(self.tmp.name, "init", "-q", "--bare", str(remote))
        git(self.dir, "remote", "add", "origin", str(remote))
        tip = self.repo.tip(self.repo.ref_for("s-1"))
        # the journal's objects are not in the project's repository, so a push by sha cannot find them
        r = git(self.dir, "push", "origin", f"{tip}:refs/heads/leaked", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(git(str(remote), "for-each-ref").stdout, "")
        # and a notes commit (authored by the journal) pushed under another name is refused by the guard
        git(self.dir, "commit", "-q", "--allow-empty", "-m", "x")
        (self.dir / "app.py").write_text("def a():\n    return 3\n")
        capture.record("claude", "PostToolUse", {"session_id": "s-1", "cwd": str(self.dir), "tool_name": "Edit",
                                                 "tool_input": {"file_path": str(self.dir / "app.py")}})
        git(self.dir, "commit", "-q", "-am", "three")
        capture.link_commit(self.repo)
        notes_tip = git(self.dir, "rev-parse", NOTES_REF).stdout.strip()
        r = git(self.dir, "push", "origin", f"{notes_tip}:refs/heads/notes-leak", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("carries session journal commits", r.stderr)

    def test_structured_secrets_paths_with_spaces_and_phrase_search(self):
        (self.dir / "my file.md").write_text("doc\n")
        capture.record("claude", "PostToolUse", {
            "session_id": "s-8", "cwd": str(self.dir), "tool_name": "Write",
            "tool_input": {"file_path": str(self.dir / "my file.md"), "content": '{"password": "hunter2"}',
                           "api_key": "abc"},
            "tool_response": {"config": {"client_secret": "zz9", "note": "lock order matters"}}})
        text = "".join(json.dumps(ev) for _, ev in self.repo.events(self.repo.ref_for("s-8")))
        for secret in ("hunter2", '"abc"', "zz9"):
            self.assertNotIn(secret, text)
        hits = commands.search(self.repo, '"lock order"')
        self.assertTrue(hits)
        self.assertEqual(hits[0]["files"], ["my file.md"])

    def test_review_round_three_secrets(self):
        pem = 'private_key="-----BEGIN RSA PRIVATE KEY-----\nQUJDREVG\n-----END RSA PRIVATE KEY-----"'
        capture.record("claude", "PostToolUse", {
            "session_id": "s-9", "cwd": str(self.dir), "tool_name": "Bash",
            "tool_input": {"command": "x", "headers": {"Authorization": "Basic dXNlcjpwYXNz"},
                           "password": {"value": "nested-secret"}, "tokens": ["t1-secret", "t2-secret"]},
            "tool_response": pem + "\ncurl -H 'Authorization: Basic YWxhZGRpbjpvcGVu' x"})
        text = "".join(json.dumps(ev) for _, ev in self.repo.events(self.repo.ref_for("s-9")))
        for secret in ("QUJDREVG", "dXNlcjpwYXNz", "YWxhZGRpbjpvcGVu", "nested-secret", "t1-secret"):
            self.assertNotIn(secret, text)
        self.assertNotIn(str(self.dir), text)  # the checkout path is stored as an opaque id

    def test_a_read_does_not_let_a_session_claim_a_manual_commit(self):
        capture.record("claude", "PostToolUse", {"session_id": "s-10", "cwd": str(self.dir), "tool_name": "Read",
                                                 "tool_input": {"file_path": str(self.dir / "app.py")}})
        (self.dir / "app.py").write_text("def a():\n    return 9\n")
        git(self.dir, "commit", "-q", "-am", "by hand")
        self.assertIsNone(capture.link_commit(self.repo))
        git(self.dir, "commit", "-q", "--allow-empty", "-m", "empty")
        self.assertIsNone(capture.link_commit(self.repo))

    def test_a_sha256_project_records_events(self):
        d = Path(self.tmp.name) / "sha256proj"
        d.mkdir()
        if git(d, "init", "-q", "--object-format=sha256", check=False).returncode != 0:
            self.skipTest("this git has no sha256 support")
        (d / "f.txt").write_text("x\n")
        git(d, "add", "f.txt")
        git(d, "commit", "-q", "-m", "init")
        c = capture.record("claude", "UserPromptSubmit", {"session_id": "s-256", "cwd": str(d), "prompt": "hi"})
        self.assertEqual(len(c), 64)
        self.assertEqual([e["type"] for _, e in Repo.find(d).events(Repo.find(d).ref_for("s-256"))], ["prompt"])

    def test_a_note_without_its_commit_event_is_completed_later(self):
        self._session()
        git(self.dir, "commit", "-q", "-am", "a returns two")
        head = git(self.dir, "rev-parse", "HEAD").stdout.strip()
        # the state a crash between the note and the commit event leaves behind
        self.repo.note(head, json.dumps({"kyb_journal": 1, "session": "s-1", "events": [1, 3]}))
        self.assertIsNotNone(capture.link_commit(self.repo))
        types = [e["type"] for _, e in self.repo.events(self.repo.ref_for("s-1"))]
        self.assertEqual(types.count("commit"), 1)
        self.assertIsNone(capture.link_commit(self.repo))  # and only once

    def test_hybrid_search_finds_a_paraphrase_with_no_shared_word(self):
        from kyb_journal import embed
        if embed.get() is None:
            self.skipTest("no embedding model (set KYB_JOURNAL_MODEL) or packages")
        for i, text in enumerate(["We switched the storage back to JSON because the target Python lacks sqlite3.",
                                  "Lunch order: two pizzas for the team on Friday.",
                                  "Rename the CLI flag --verbose to --debug."]):
            capture.record("claude", "UserPromptSubmit", {"session_id": f"h-{i}", "cwd": str(self.dir), "prompt": text})
        hits = commands.search(self.repo, "why did we abandon the database engine")
        self.assertEqual(hits[0]["session"], "h-0")

    def test_search_turns_returns_the_request_with_its_reply(self):
        self._session()  # prompt "make a() return two", an edit, reply "Done: a() returns 2 now."
        turns = commands.search_turns(self.repo, "returns")
        self.assertEqual(len(turns), 1)  # the reply and the prompt are one turn, given once
        t = turns[0]
        self.assertTrue(t["request"].startswith("make a() return two"))
        self.assertIn("returns 2", " ".join(e["text"] for e in t["events"] if e["type"] == "reply"))
        self.assertEqual(t["files_edited"], ["app.py"])
        self.assertEqual(t["turn_events"], [1, 3])

    def test_a_prompt_with_an_image_starts_a_new_reply(self):
        t = Path(self.tmp.name) / "img.jsonl"
        t.write_text("\n".join(json.dumps(x) for x in [
            {"message": {"role": "user", "content": "first"}},
            {"message": {"role": "assistant", "content": [{"type": "text", "text": "old answer"}]}},
            {"message": {"role": "user", "content": [{"type": "image", "source": {}}, {"type": "text", "text": "look"}]}},
            {"message": {"role": "assistant", "content": [{"type": "text", "text": "new answer"}]}},
        ]) + "\n")
        self.assertEqual(capture._last_reply(str(t)), "new answer")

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
