# KYB (Know Your Business) — session journal prototype: per-project install of the hooks
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Install into one project only:
- Claude Code hooks in <repo>/.claude/settings.local.json (git-ignored; merged, not replaced);
- git hooks post-commit (link the commit) and pre-push (refuse journal refs) in the repo's hooks dir.
An existing git hook is never overwritten: the journal hook is refused with a message instead."""

from __future__ import annotations

import json
import shlex
import subprocess
from pathlib import Path

from .gitstore import Repo

MARK = "# kyb-journal hook"
EVENTS = ("UserPromptSubmit", "PostToolUse", "Stop")

PRE_PUSH = f"""#!/bin/sh
{MARK}: refuse to push the local session journal or its notes, by name and by content
# (journal events, snapshots and notes commits are all authored by kyb-journal@localhost)
while read -r local_ref local_sha remote_ref remote_sha; do
  case "$local_ref $remote_ref" in
    *refs/kyb/*|*refs/notes/kyb*)
      echo "kyb-journal: refusing to push $local_ref -> $remote_ref (the session journal stays local)" >&2
      exit 1 ;;
  esac
  case "$local_sha" in *[!0]*) ;; *) continue ;; esac
  if [ -n "$(git rev-list -n1 --author='<kyb-journal@localhost>' "$local_sha" --not --remotes 2>/dev/null)" ]; then
    echo "kyb-journal: refusing to push $local_ref -> $remote_ref: it carries session journal commits" >&2
    exit 1
  fi
done
exit 0
"""

POST_COMMIT = """#!/bin/sh
{mark}: link the commit to the session that made it
{exe} link >/dev/null 2>&1 || true
"""


class ForeignHook(RuntimeError):
    """The project already has its own hook (or a hook manager such as Husky); the prototype
    refuses to touch it, and journal capture is not enabled."""


def _hooks_dir(repo: Repo) -> Path:
    if repo.git("config", "--get", "core.hooksPath", check=False).strip():
        raise ForeignHook("core.hooksPath is set (a hook manager such as Husky); install the journal hooks there by hand")
    hooks = Path(repo.git("rev-parse", "--git-path", "hooks").strip())
    return hooks if hooks.is_absolute() else repo.top / hooks


def _hook_file(repo: Repo, name: str, body: str) -> str:
    """Install our hook only where none exists or the existing one is ours. A project's own
    hook is never renamed or wrapped (hook managers find their scripts by name)."""
    hooks = _hooks_dir(repo)
    hooks.mkdir(parents=True, exist_ok=True)
    p = hooks / name
    if p.exists() and MARK not in p.read_text(errors="replace"):
        raise ForeignHook(f"{p} is the project's own hook; journal capture is not enabled")
    p.write_text(body)
    p.chmod(0o755)
    return f"installed {p}"


def install(repo: Repo, exe: str) -> list[str]:
    # refuse before writing anything when either git hook belongs to the project
    hooks = _hooks_dir(repo)
    for name in ("pre-push", "post-commit"):
        p = hooks / name
        if p.exists() and MARK not in p.read_text(errors="replace"):
            raise ForeignHook(f"{p} is the project's own hook; journal capture is not enabled")
    # the push guard goes in first: capture is enabled only once it is in place
    done = [_hook_file(repo, "pre-push", PRE_PUSH)]
    settings = repo.top / ".claude" / "settings.local.json"
    rel = str(settings.relative_to(repo.top))
    if subprocess.run(["git", "ls-files", "--error-unmatch", rel], cwd=repo.top, capture_output=True).returncode == 0:
        raise ForeignHook(f"{rel} is tracked by git; the journal's local hooks would be committed with it")
    if subprocess.run(["git", "check-ignore", "-q", rel], cwd=repo.top).returncode != 0:
        exclude = repo.common / "info" / "exclude"
        exclude.parent.mkdir(exist_ok=True)
        with open(exclude, "a") as f:
            f.write(f"\n# kyb-journal: local Claude Code hooks for this checkout\n/{rel}\n")
        done.append(f"added /{rel} to {exclude} (it was not ignored)")
    settings.parent.mkdir(exist_ok=True)
    cfg = json.loads(settings.read_text()) if settings.exists() else {}
    hooks = cfg.setdefault("hooks", {})
    for ev in EVENTS:
        cmd = f"{shlex.quote(exe)} hook claude {ev}"
        entries = hooks.setdefault(ev, [])
        if not any(cmd == h.get("command") for e in entries for h in e.get("hooks", [])):
            entry = {"hooks": [{"type": "command", "command": cmd, "timeout": 10}]}
            if ev == "PostToolUse":
                entry["matcher"] = ".*"
            entries.append(entry)
    settings.write_text(json.dumps(cfg, indent=2) + "\n")
    done.append(f"hooks in {settings}")
    done.append(_hook_file(repo, "post-commit", POST_COMMIT.format(mark=MARK, exe=shlex.quote(exe))))
    return done
