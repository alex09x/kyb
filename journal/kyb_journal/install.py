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
from pathlib import Path

from .gitstore import Repo

MARK = "# kyb-journal hook"
EVENTS = ("UserPromptSubmit", "PostToolUse", "Stop")

PRE_PUSH = f"""#!/bin/sh
{MARK}: refuse to push the local session journal or its notes, then run the project's own hook
refs_in="$(mktemp)"; trap 'rm -f "$refs_in"' EXIT
cat > "$refs_in"
while read -r local_ref local_sha remote_ref remote_sha; do
  case "$local_ref $remote_ref" in
    *refs/kyb/*|*refs/notes/kyb*)
      echo "kyb-journal: refusing to push $local_ref -> $remote_ref (the session journal stays local)" >&2
      exit 1 ;;
  esac
done < "$refs_in"
if [ -x "@CHAIN@" ]; then "@CHAIN@" "$@" < "$refs_in" || exit $?; fi
exit 0
"""

POST_COMMIT = """#!/bin/sh
{mark}: run the project's own hook, then link the commit to the session that made it
if [ -x "@CHAIN@" ]; then "@CHAIN@" "$@"; fi
{exe} link >/dev/null 2>&1 || true
"""


def _hook_file(repo: Repo, name: str, body: str) -> str:
    """Install our hook; a project's own hook is kept as <name>.pre-kyb and run from ours,
    with the same arguments and stdin, so the guard is never skipped."""
    hooks = Path(repo.git("rev-parse", "--git-path", "hooks").strip())
    hooks = hooks if hooks.is_absolute() else repo.top / hooks
    hooks.mkdir(parents=True, exist_ok=True)
    p = hooks / name
    kept = hooks / f"{name}.pre-kyb"
    note = ""
    if p.exists() and MARK not in p.read_text(errors="replace"):
        if kept.exists():
            raise RuntimeError(f"{kept} already exists; resolve the hooks in {hooks} by hand")
        p.rename(kept)
        note = f" (the project's own hook kept as {kept.name} and still run)"
    p.write_text(body.replace("@CHAIN@", str(kept)))
    p.chmod(0o755)
    return f"installed {p}{note}"


def install(repo: Repo, exe: str) -> list[str]:
    # the push guard goes in first: capture is enabled only once it is in place
    done = [_hook_file(repo, "pre-push", PRE_PUSH)]
    settings = repo.top / ".claude" / "settings.local.json"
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
