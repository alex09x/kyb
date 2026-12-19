# KYB (Know Your Business) — session journal prototype: command line
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""kyb-journal hook <agent> <event> | link | search Q | recent | show SESSION [START END]
             | why PATH:LINE | rebuild | install | mcp"""

from __future__ import annotations

import json
import os
import sys

from . import capture, commands, index, install as inst, mcp
from .gitstore import NotARepo, Repo


def _print(obj) -> None:
    print(json.dumps(obj, ensure_ascii=False, indent=1))


def main(argv: list[str] | None = None) -> int:
    a = list(sys.argv[1:] if argv is None else argv)
    if not a or a[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    cmd, rest = a[0], a[1:]
    if cmd == "hook":
        # never break the agent: any failure is logged and the hook exits 0
        try:
            payload = json.load(sys.stdin)
            capture.record(rest[0], rest[1], payload)
        except NotARepo:
            pass
        except Exception as e:  # noqa: BLE001
            try:  # logging is best effort too: the hook must exit 0 whatever happens
                log = os.path.expanduser("~/.cache/kyb-journal.log")
                os.makedirs(os.path.dirname(log), exist_ok=True)
                with open(log, "a") as f:
                    f.write(f"{type(e).__name__}: {e}\n")
            except Exception:  # noqa: BLE001
                pass
        return 0
    try:
        repo = Repo.find(os.getcwd())
    except NotARepo:
        print("kyb-journal: not inside a git repository", file=sys.stderr)
        return 2
    if cmd == "link":
        capture.link_commit(repo)
    elif cmd == "search":
        _print(commands.search(repo, " ".join(rest)))
    elif cmd == "recent":
        _print(commands.recent(repo, int(rest[0]) if rest else 5))
    elif cmd == "show":
        if not rest:
            print("usage: kyb-journal show SESSION [START END]", file=sys.stderr)
            return 2
        _print(commands.show(repo, rest[0], int(rest[1]) if len(rest) > 1 else 1, int(rest[2]) if len(rest) > 2 else None))
    elif cmd == "why":
        path, _, line = (rest[0] if rest else "").rpartition(":")
        if not path or not line.isdigit():
            print("usage: kyb-journal why PATH:LINE", file=sys.stderr)
            return 2
        _print(commands.why(repo, commands.repo_path(repo, path), int(line)))
    elif cmd == "rebuild":
        print(index.rebuild(repo), "events indexed")
    elif cmd == "install":
        exe = os.path.abspath(sys.argv[0])
        for line in inst.install(repo, exe):
            print(line)
    elif cmd == "mcp":
        mcp.serve(os.getcwd())
    else:
        print(__doc__, file=sys.stderr)
        return 2
    return 0
