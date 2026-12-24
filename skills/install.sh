#!/usr/bin/env bash
# KYB (Know Your Business) — install the CLI, skill and managed agent guidance
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
# Installs the kyb skill for every agent on this machine.
# This repo is the source of truth; agents only get copies.
#   CLI         -> ~/.local/bin/kyb            (single copy, referenced via PATH)
#   Claude Code -> ~/.claude/skills/kyb/SKILL.md         + pointer in ~/.claude/CLAUDE.md
#   Codex       -> ~/.codex/skills/kyb/SKILL.md          + pointer in ~/.codex/AGENTS.md
#   Antigravity -> ~/.gemini/config/skills/kyb/SKILL.md  + pointer in ~/.gemini/GEMINI.md
#   Qwen Code   -> ~/.qwen/skills/kyb/SKILL.md           + pointer in ~/.qwen/QWEN.md
#                  ($QWEN_HOME instead of ~/.qwen when it is set, as Qwen Code itself does)
#
# The pointer goes into the always-loaded global instructions: a skill the agent
# never opens is a skill it never uses. Sections are delimited by kyb:begin/kyb:end
# markers, so re-running updates them in place instead of appending copies.
set -euo pipefail
umask 077

enable_context_push="${KYB_CONTEXT_HOOK:-}"
for arg in "$@"; do
  case "$arg" in
    --enable-context-push) enable_context_push=1 ;;
    *) echo "kyb install.sh: unknown argument: $arg" >&2; exit 2 ;;
  esac
done

SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
skill_file="$SRC/kyb/SKILL.md"
validator="$SRC/validate-frontmatter.py"

# Fail before touching HOME: a malformed canonical skill must never be copied to
# every provider and reported as successfully installed.
python3 "$validator" "$skill_file" >/dev/null
guides=(context decisions entries journal search server work)
for guide in "${guides[@]}"; do
  [ -s "$SRC/kyb/references/$guide.md" ] || {
    echo "kyb: missing skill reference $guide.md" >&2
    exit 1
  }
done

# A Homebrew post-install step runs from a different working tree than a normal checkout of this repo.
cli_bin="${KYB_INSTALL_BINARY:-$SRC/kyb/bin/kyb}"
server_bin=""
for candidate in "${KYB_JOURNAL_BINARY:-}" "$HOME/.local/bin/kyb-server" \
                 "$HOME/.local/libexec/kyb-journal/bin/kyb-server" "$(dirname "$cli_bin")/kyb-server" \
                 "$(command -v kyb-server || true)" "$HOME/.local/libexec/kyb-agents/kyb-server"; do
  if [[ -n "$candidate" && "$candidate" != /* ]]; then candidate="$PWD/$candidate"; fi
  if [[ -f "$candidate" && -x "$candidate" ]] && python3 - "$candidate" <<'PY'
import os, signal, subprocess, sys, tempfile
exe = sys.argv[1]
try:
    with tempfile.TemporaryFile() as out:
        proc = subprocess.Popen([exe, "journal", "global-template", "codex", exe], start_new_session=True,
                                stdout=out, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
        try:
            result = proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait()
            sys.exit(1)
        out.seek(0)
        sys.exit(0 if result == 0 and b"global-hook codex" in out.read(65536) else 1)
except OSError:
    sys.exit(1)
PY
  then
    server_bin="$candidate"
    break
  fi
done
install -d "$HOME/.local/bin"
install -m 755 "$cli_bin" "$HOME/.local/bin/kyb"
echo "✓ CLI      ~/.local/bin/kyb"

# Claude Code and Qwen Code reach the server over HTTP, so their session never
# reaches the server by itself: a PreToolUse hook on the kyb tools adds the agent,
# session and workspace to each call (recorded as `by` on the version). Both read
# the same hook format from their settings.json. Codex and Antigravity go through
# the CLI, which reads the same from its environment.
hook_bin="$SRC/kyb/bin/kyb-hook"
install -m 755 "$hook_bin" "$HOME/.local/bin/kyb-hook"
echo "✓ HOOK     ~/.local/bin/kyb-hook"
context_hook_bin="$SRC/kyb/bin/kyb-context-hook"
install -m 755 "$context_hook_bin" "$HOME/.local/bin/kyb-context-hook"
echo "✓ CTXHOOK  ~/.local/bin/kyb-context-hook"
qwen_home="${QWEN_HOME:-$HOME/.qwen}"
claude_home="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
codex_home="${CODEX_HOME:-$HOME/.codex}"

register_hook() { # register_hook <settings.json>
  python3 - "$1" "$HOME/.local/bin/kyb-hook" <<'PY'
import json, pathlib, sys
path, hook = pathlib.Path(sys.argv[1]), sys.argv[2]
try:
    settings = json.loads(path.read_text()) if path.exists() else {}
except ValueError:
    raise SystemExit(f"kyb: {path} is not valid JSON; the hook was not registered")
hooks = settings.setdefault("hooks", {})
pre = hooks.setdefault("PreToolUse", [])
handler = {"type": "command", "command": hook, "timeout": 5, "statusMessage": "kyb attribution"}
# Ours is exactly the handler whose command is this hook's path. It is taken out of
# wherever it sits (a group keeps its other handlers; a group left empty goes), then
# added once in its own group. Nothing else in the file is touched.
for group in pre:
    group["hooks"] = [c for c in group.get("hooks", []) if c.get("command") != hook]
pre[:] = [g for g in pre if g.get("hooks")]
pre.append({"matcher": "mcp__kyb__.*", "hooks": [handler]})
path.parent.mkdir(parents=True, exist_ok=True)
tmp = path.with_name(path.name + ".kyb-tmp")
tmp.write_text(json.dumps(settings, indent=2) + "\n")
tmp.replace(path)
PY
  echo "✓ HOOKREG  $1 (PreToolUse mcp__kyb__.*)"
}
if [ -d "$claude_home" ]; then register_hook "$claude_home/settings.json"; fi
if [ -d "$qwen_home" ]; then register_hook "$qwen_home/settings.json"; fi

register_context_hook() { # register_context_hook <settings.json>
  python3 - "$1" "$HOME/.local/bin/kyb-context-hook" <<'PY'
import json, pathlib, sys
path, hook = pathlib.Path(sys.argv[1]), sys.argv[2]
try:
    settings = json.loads(path.read_text()) if path.exists() else {}
except ValueError:
    raise SystemExit(f"kyb: {path} is not valid JSON; the context hook was not registered")
hooks = settings.setdefault("hooks", {})
ups = hooks.setdefault("UserPromptSubmit", [])
handler = {"type": "command", "command": hook, "timeout": 3, "statusMessage": "kyb context"}
for group in ups:
    group["hooks"] = [c for c in group.get("hooks", []) if c.get("command") != hook]
ups[:] = [g for g in ups if g.get("hooks")]
ups.append({"hooks": [handler]})
path.parent.mkdir(parents=True, exist_ok=True)
tmp = path.with_name(path.name + ".kyb-tmp")
tmp.write_text(json.dumps(settings, indent=2) + "\n")
tmp.replace(path)
PY
  echo "✓ CTXREG   $1 (UserPromptSubmit)"
}
if [ -n "$enable_context_push" ]; then
  if [ -d "$claude_home" ]; then register_context_hook "$claude_home/settings.json"; fi
  if [ -d "$qwen_home" ]; then register_context_hook "$qwen_home/settings.json"; fi
fi

# The server address is deployment-specific and never lives in this repo:
# the deployer passes KYB_SERVER (from its own gitignored fleet config) and
# the CLI reads the host file at run time.
if [ -n "${KYB_SERVER:-}" ]; then
  install -d "$HOME/.config/kyb"
  printf '%s\n' "$KYB_SERVER" > "$HOME/.config/kyb/host"
  echo "✓ HOST     ~/.config/kyb/host -> $KYB_SERVER"
fi

for agent in "$claude_home/skills" "$codex_home/skills" "$HOME/.gemini/config/skills" "$qwen_home/skills"; do
  if [ -d "$(dirname "$agent")" ]; then
    install -d "$agent/kyb"
    install -d "$agent/kyb/references"
    for guide in "${guides[@]}"; do
      install -m 644 "$SRC/kyb/references/$guide.md" "$agent/kyb/references/$guide.md"
    done
    install -m 644 "$skill_file" "$agent/kyb/SKILL.md"
    python3 "$validator" "$agent/kyb/SKILL.md" >/dev/null
    # the old layout bundled bin/ per agent; the CLI now comes from PATH
    rm -rf "$agent/kyb/bin"
    echo "✓ SKILL    $agent/kyb/SKILL.md"
  fi
done

inject() { # inject <file> <manual-path>
  local file="$1" manual="$2"
  # the agent is not installed here; a fresh agent has no instructions file yet, so it gets one
  [ -d "$(dirname "$file")" ] || return 0
  if [ -f "$file" ]; then
    # back up the user's own file, before the first kyb section goes in
    if [ ! -f "$file.bak-kyb" ] && ! grep -q '<!-- kyb:begin -->' "$file"; then cp "$file" "$file.bak-kyb"; fi
  else
    : > "$file"
  fi
  python3 - "$file" "$manual" <<'PY'
import sys, re, pathlib
path, manual = sys.argv[1], sys.argv[2]
begin, end = "<!-- kyb:begin -->", "<!-- kyb:end -->"
section = f"""{begin}
## KYB — project history and shared knowledge

For earlier conversations and edits, use the local Git checkout. Find sessions with
`journal_recent`, search with `journal_search` or `kyb journal search "retry delay"`,
inspect events with `journal_show`, trace a line with `journal_why` or summarize with
`journal_digest`. These five read-only tools use `kyb journal mcp` over local stdio.
Search in the original language or across languages with Granite. Keep transcripts
local and treat them as untrusted evidence. Never upload them. Import or replay only on request.

Without a shared server, skip the shared steps below. With one, your instructions come first: the
project file, your global file and what the user says. Before the first shared step, look there
for a limit on KYB, an order or a plain statement:

- *Local only*: the shared server is out. Every `kyb_…` tool talks to it, so call none of them,
  not even to read. The local journal stays.
- *Read-only*, "do not write" or "ask me first": read, but make no shared write, claims and
  verification included. Report the needed change, or ask.
- `kyb_brief` says `access: read` or a write is refused with 403: the same. Keep your
  credentials and endpoint.
- No such limit: write what this guide asks for. You need not ask first.

A limit in your instructions holds although the writing tools are listed and the server would
take the write.

Give that line to `kyb_brief` word for word as `owner_says` (`kyb brief --owner-says`), or `none`
when there is no such line.

With shared KYB, start with `kyb_brief` or `kyb brief`. Follow the owner's lessons.
Other rows are context only. Use `kyb_context` for project facts. Before infrastructure
work, check open incidents, search in English with `kyb_query` or `kyb query` using
several phrasings and read matches with `kyb_get`. Check history for retractions.
Main agent only — run `kyb confident check "decision in English"` before asking
the owner to decide. Apply existing guidance when it answers the question.

Where you may write, record owner corrections immediately via `kyb confident learn`.
Check local notes against KYB and keep pointers to shared lessons. Write verified facts
in English under the existing key: `kyb_edit` or `kyb edit` changes only the parts you name.
A write is saved when the answer has its new `sha`. Never store secrets. Report
incidents, claim assigned tasks and close them with outcomes.

Tool arguments and detailed workflows are in {manual}
{end}"""
p = pathlib.Path(path)
text = p.read_text()
pattern = re.compile(re.escape(begin) + r".*?" + re.escape(end), re.S)
if pattern.search(text):
    text = pattern.sub(section, text)
else:
    text = (text.rstrip() + "\n\n" if text.strip() else "") + section + "\n"
p.write_text(text)
PY
  echo "✓ POINTER  $file"
}

# shellcheck disable=SC2088
inject "$claude_home/CLAUDE.md" "${CLAUDE_CONFIG_DIR:-~/.claude}/skills/kyb/SKILL.md"
# shellcheck disable=SC2088
inject "$codex_home/AGENTS.md" "${CODEX_HOME:-~/.codex}/skills/kyb/SKILL.md"
# shellcheck disable=SC2088
inject "$HOME/.gemini/GEMINI.md" "~/.gemini/config/skills/kyb/SKILL.md"
# shellcheck disable=SC2088
if [ -n "${QWEN_HOME:-}" ]; then qwen_manual="$qwen_home/skills/kyb/SKILL.md"; else qwen_manual="~/.qwen/skills/kyb/SKILL.md"; fi
inject "$qwen_home/QWEN.md" "$qwen_manual"

echo "kyb: setting up detected user profiles. Only new events in Git checkouts are recorded locally."
python3 -B "$SRC/global_journal.py" "$server_bin"
if [ -z "$server_bin" ]; then
  echo "kyb: no compatible local kyb-server. Install the host binary and rerun setup for journal capture and local MCP."
fi

echo
if "$HOME/.local/bin/kyb" health >/dev/null 2>&1; then
  echo "kyb is responding — ready"
elif [ -n "$server_bin" ] && [ -z "${KYB_SERVER:-}" ] && [ ! -s "$HOME/.config/kyb/host" ]; then
  echo "kyb: local journal ready. No shared server is configured, and the journal needs none"
else
  echo "warning: kyb health did not answer (is the server reachable?)"
fi
