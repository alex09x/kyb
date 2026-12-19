# KYB (Know Your Business) — session journal prototype: events as commits in local git refs
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""The journal lives in the project's own git, under refs that are never pushed.

refs/kyb/journal/<session>   one commit per event; first parent = previous event,
                             second parent (end of a turn) = a snapshot of the work tree
refs/notes/kyb               notes on code commits: which session and events made them

Everything goes through git plumbing; the user's index and work tree are never touched.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

JOURNAL_PREFIX = "refs/kyb/journal/"
NOTES_REF = "refs/notes/kyb"
_SID = re.compile(r"[^A-Za-z0-9._-]+")
IDENT = {"GIT_AUTHOR_NAME": "kyb-journal", "GIT_AUTHOR_EMAIL": "kyb-journal@localhost",
         "GIT_COMMITTER_NAME": "kyb-journal", "GIT_COMMITTER_EMAIL": "kyb-journal@localhost"}


class NotARepo(Exception):
    pass


@dataclass
class Repo:
    top: Path
    common: Path

    @classmethod
    def find(cls, cwd: str | os.PathLike) -> "Repo":
        try:
            out = subprocess.run(["git", "rev-parse", "--show-toplevel", "--git-common-dir"], cwd=cwd,
                                 capture_output=True, text=True, check=True).stdout.split("\n")
        except (subprocess.CalledProcessError, FileNotFoundError) as e:
            raise NotARepo(str(cwd)) from e
        top = Path(out[0])
        common = Path(out[1]) if os.path.isabs(out[1]) else (Path(cwd) / out[1]).resolve()
        return cls(top, common)

    def git(self, *args: str, input: str | bytes | None = None, env: dict | None = None,
            check: bool = True) -> str:
        e = dict(os.environ, **IDENT, **(env or {}))
        r = subprocess.run(["git", *args], cwd=self.top, input=input, capture_output=True,
                           text=not isinstance(input, bytes), env=e)
        if check and r.returncode != 0:
            raise RuntimeError(f"git {' '.join(args[:3])}: {r.stderr.strip()[:300]}")
        return r.stdout if isinstance(r.stdout, str) else r.stdout.decode()

    @property
    def kyb_dir(self) -> Path:
        d = self.common / "kyb"
        d.mkdir(mode=0o700, exist_ok=True)
        return d

    def head(self) -> tuple[str, str]:
        sha = self.git("rev-parse", "--verify", "-q", "HEAD", check=False).strip()
        branch = self.git("symbolic-ref", "-q", "--short", "HEAD", check=False).strip()
        return sha, branch

    def ref_for(self, session: str) -> str:
        return JOURNAL_PREFIX + (_SID.sub("-", session)[:80] or "unknown")

    def tip(self, ref: str) -> str:
        return self.git("rev-parse", "--verify", "-q", ref, check=False).strip()

    def snapshot(self) -> str:
        """A commit of the current work tree (tracked + untracked, .gitignore respected),
        built through a throwaway index so the user's index stays as it was."""
        with tempfile.TemporaryDirectory() as tmp:
            env = {"GIT_INDEX_FILE": str(Path(tmp) / "index")}
            head, _ = self.head()
            if head:
                self.git("read-tree", head, env=env)
            self.git("add", "-A", ".", env=env)
            tree = self.git("write-tree", env=env).strip()
        args = ["commit-tree", tree, "-m", "kyb-journal work tree snapshot"]
        if head:
            args[2:2] = ["-p", head]
        return self.git(*args).strip()

    def _seq_after(self, commit: str) -> int:
        if not commit:
            return 1
        raw = self.git("show", f"{commit}:event.json", check=False)
        return (json.loads(raw).get("seq", 0) + 1) if raw else 1

    def append(self, session: str, event: dict, with_snapshot: bool = False) -> str:
        """Append one event; returns the new event commit. Compare-and-swap on the ref; the
        sequence number is taken from the parent of each attempt, so concurrent writers never
        share one. A snapshot is only ever a second parent, never the first."""
        ref = self.ref_for(session)
        for _ in range(8):
            prev = self.tip(ref)
            event["seq"] = self._seq_after(prev)
            blob = self.git("hash-object", "-w", "--stdin", input=json.dumps(event, ensure_ascii=False, indent=1)).strip()
            tree = self.git("mktree", input=f"100644 blob {blob}\tevent.json\n").strip()
            args = ["commit-tree", tree]
            if prev:
                args += ["-p", prev]
                if with_snapshot:
                    args += ["-p", self.snapshot()]
            title = f"{event.get('type')} #{event.get('seq')} {event.get('agent', '')}".strip()
            commit = self.git(*args, "-m", title).strip()
            r = subprocess.run(["git", "update-ref", ref, commit, prev or "0" * 40], cwd=self.top,
                               capture_output=True, text=True)
            if r.returncode == 0:
                return commit
        raise RuntimeError(f"could not update {ref}: concurrent writers")

    def events(self, session_ref: str) -> list[tuple[str, dict]]:
        """(commit, event) oldest first, following first parents and stopping at the first
        commit that is not a journal event (so project history is never read as events)."""
        out = []
        for sha in self.git("rev-list", "--first-parent", session_ref).split():
            meta = self.git("log", "-1", "--format=%ae", sha, check=False).strip()
            raw = self.git("show", f"{sha}:event.json", check=False) if meta == IDENT["GIT_AUTHOR_EMAIL"] else ""
            if not raw:
                break
            out.append((sha, json.loads(raw)))
        out.reverse()
        return out

    def sessions(self) -> list[str]:
        return [l for l in self.git("for-each-ref", "--format=%(refname)", JOURNAL_PREFIX).split() if l]

    def note(self, commit: str, text: str) -> None:
        self.git("notes", "--ref", NOTES_REF, "add", "-f", "-m", text, commit)

    def read_note(self, commit: str) -> str:
        return self.git("notes", "--ref", NOTES_REF, "show", commit, check=False).strip()
