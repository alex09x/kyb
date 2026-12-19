# KYB (Know Your Business) — session journal prototype: events as commits in a private git store
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""The journal is a private bare git repository inside the project's git directory:

<git-common-dir>/kyb/journal.git   mode 700; objects/info/alternates points at the project's
                                   objects, so it can name code commits and snapshot the work tree
  refs/kyb/journal/<session>       one commit per event; first parent = previous event,
                                   second parent (end of a turn, opt-in) = a work-tree snapshot
<project>/refs/notes/kyb           notes on code commits: session id and event numbers only

Journal refs and objects never enter the project's own repository, so no push from the project
can carry them. The user's index and work tree are never touched.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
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
        except (subprocess.CalledProcessError, FileNotFoundError, NotADirectoryError) as e:
            raise NotARepo(str(cwd)) from e
        top = Path(out[0])
        common = Path(out[1]) if os.path.isabs(out[1]) else (Path(cwd) / out[1]).resolve()
        return cls(top, common)

    # -- plumbing ------------------------------------------------------------
    def _run(self, args: list[str], env: dict, input, check: bool) -> str:
        r = subprocess.run(["git", *args], cwd=self.top, input=input, capture_output=True,
                           text=not isinstance(input, bytes), env=dict(os.environ, **IDENT, **env))
        if check and r.returncode != 0:
            raise RuntimeError(f"git {' '.join(args[:3])}: {r.stderr.strip()[:300]}")
        return r.stdout if isinstance(r.stdout, str) else r.stdout.decode()

    def git(self, *args: str, input=None, env: dict | None = None, check: bool = True) -> str:
        """The project's own repository."""
        return self._run(list(args), env or {}, input, check)

    def jgit(self, *args: str, input=None, env: dict | None = None, check: bool = True) -> str:
        """The private journal repository (objects of the project readable through alternates)."""
        self._ensure_journal()
        e = {"GIT_DIR": str(self.journal_dir), "GIT_WORK_TREE": str(self.top), **(env or {})}
        return self._run(list(args), e, input, check)

    @property
    def kyb_dir(self) -> Path:
        d = self.common / "kyb"
        old = os.umask(0o077)
        try:
            d.mkdir(mode=0o700, exist_ok=True)
        finally:
            os.umask(old)
        d.chmod(0o700)
        return d

    @property
    def journal_dir(self) -> Path:
        return self.kyb_dir / "journal.git"

    def _ensure_journal(self) -> None:
        """Create the private store fully configured in a temporary directory, then move it into
        place in one rename, so a concurrent hook never sees a half-made repository. Same object
        format as the project (sha1 or sha256), so it can name the project's commits."""
        j = self.journal_dir
        if (j / "HEAD").exists():
            return
        fmt = self._run(["rev-parse", "--show-object-format"], {}, None, False).strip() or "sha1"
        old = os.umask(0o077)
        try:
            tmp = Path(tempfile.mkdtemp(prefix="journal.git.", dir=self.kyb_dir))
            subprocess.run(["git", "init", "-q", "--bare", f"--object-format={fmt}", str(tmp)], check=True, capture_output=True)
            subprocess.run(["git", "--git-dir", str(tmp), "config", "core.sharedRepository", "0600"], check=True)
            (tmp / "objects" / "info").mkdir(parents=True, exist_ok=True)
            (tmp / "objects" / "info" / "alternates").write_text(str((self.common / "objects").resolve()) + "\n")
            try:
                tmp.rename(j)
            except OSError:
                if not (j / "HEAD").exists():
                    raise
                shutil.rmtree(tmp, ignore_errors=True)  # another hook won the race; drop our copy
        finally:
            os.umask(old)

    # -- identity --------------------------------------------------------------
    def head(self) -> tuple[str, str]:
        sha = self.git("rev-parse", "--verify", "-q", "HEAD", check=False).strip()
        branch = self.git("symbolic-ref", "-q", "--short", "HEAD", check=False).strip()
        return sha, branch

    @property
    def worktree_id(self) -> str:
        """A non-reversible id of this checkout (paths can hold anything, even credentials)."""
        return hashlib.sha256(str(self.top.resolve()).encode()).hexdigest()[:16]

    def ref_for(self, session: str) -> str:
        return JOURNAL_PREFIX + (_SID.sub("-", session)[:80] or "unknown")

    def tip(self, ref: str) -> str:
        return self.jgit("rev-parse", "--verify", "-q", ref, check=False).strip()

    # -- writes ----------------------------------------------------------------
    def snapshot(self) -> str:
        """A commit of the work tree (tracked + untracked, .gitignore respected), written into the
        private store through a throwaway index; the user's index stays as it was."""
        with tempfile.TemporaryDirectory() as tmp:
            env = {"GIT_INDEX_FILE": str(Path(tmp) / "index")}
            head, _ = self.head()
            if head:
                self.jgit("read-tree", head, env=env)
            self.jgit("add", "-A", ".", env=env)
            tree = self.jgit("write-tree", env=env).strip()
        args = ["commit-tree", tree, "-m", "kyb-journal work tree snapshot"]
        if head:
            args[2:2] = ["-p", head]
        return self.jgit(*args).strip()

    def _seq_after(self, commit: str) -> int:
        if not commit:
            return 1
        raw = self.jgit("show", f"{commit}:event.json", check=False)
        return (json.loads(raw).get("seq", 0) + 1) if raw else 1

    def append(self, session: str, event: dict, with_snapshot: bool = False) -> str:
        """Append one event; returns the new event commit. Compare-and-swap on the ref; the
        sequence number is taken from the parent of each attempt, so concurrent writers never
        share one. A snapshot is only ever a second parent, never the first."""
        ref = self.ref_for(session)
        for _ in range(8):
            prev = self.tip(ref)
            event["seq"] = self._seq_after(prev)
            blob = self.jgit("hash-object", "-w", "--stdin", input=json.dumps(event, ensure_ascii=False, indent=1)).strip()
            tree = self.jgit("mktree", input=f"100644 blob {blob}\tevent.json\n").strip()
            args = ["commit-tree", tree]
            if prev:
                args += ["-p", prev]
                if with_snapshot:
                    args += ["-p", self.snapshot()]
            title = f"{event.get('type')} #{event.get('seq')} {event.get('agent', '')}".strip()
            commit = self.jgit(*args, "-m", title).strip()
            try:  # compare-and-swap: fails when another writer moved the ref since `prev`
                # an empty old value means "must not exist yet", for sha1 and sha256 alike
                self.jgit("update-ref", ref, commit, prev or "")
                return commit
            except RuntimeError:
                continue
        raise RuntimeError(f"could not update {ref}: concurrent writers")

    # -- reads -----------------------------------------------------------------
    def events(self, session_ref: str) -> list[tuple[str, dict]]:
        """(commit, event) oldest first, following first parents and stopping at the first
        commit that is not a journal event."""
        out = []
        for sha in self.jgit("rev-list", "--first-parent", session_ref, check=False).split():
            raw = self.jgit("show", f"{sha}:event.json", check=False)
            if not raw:
                break
            out.append((sha, json.loads(raw)))
        out.reverse()
        return out

    def sessions(self) -> list[str]:
        return [l for l in self.jgit("for-each-ref", "--format=%(refname)", JOURNAL_PREFIX).split() if l]

    # -- notes in the project repository (ids only) ----------------------------------
    def note(self, commit: str, text: str, force: bool = True) -> None:
        self.git("notes", "--ref", NOTES_REF, "add", *(["-f"] if force else []), "-m", text, commit)

    def read_note(self, commit: str) -> str:
        return self.git("notes", "--ref", NOTES_REF, "show", commit, check=False).strip()
