#!/usr/bin/env bash
# KYB (Know Your Business) — check the installed skill and agent instructions
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/kyb-skill-install.XXXXXX")"
trap 'rm -rf "$TEST_ROOT"' EXIT
# the runner's own agent must not leak in: QWEN_HOME would point the installer at a
# real Qwen home, and QWEN_PROJECT_DIR / KYB_* change what the hook records
unset QWEN_HOME QWEN_PROJECT_DIR KYB_AGENT KYB_SESSION KYB_WORKSPACE
unset CODEX_HOME CLAUDE_CONFIG_DIR XDG_CONFIG_HOME PI_CODING_AGENT_DIR COPILOT_HOME CURSOR_CONFIG_DIR OPENCODE_CONFIG_DIR
unset KYB_SERVER KYB_JOURNAL_BINARY
mkdir "$TEST_ROOT/tools"
for name in codex kyb-server; do
  printf '#!/bin/sh\nexit 1\n' > "$TEST_ROOT/tools/$name"
  chmod +x "$TEST_ROOT/tools/$name"
done
export PATH="$TEST_ROOT/tools:$PATH"

# When an agent may write is one text, line breaks aside: what forbids it, and that nothing else does.
# As two bare labels ("Local only", "Read-only access") the limits were taken for the agent's own
# access, and rounds went unrecorded. A tool in the list must not pass for a permission either.
says_when_to_write() {
  local rule text
  text="$(tr -s '\n ' ' ' < "$1")"
  # shellcheck disable=SC2016
  for rule in 'your instructions come first: the project file, your global file and what the user says.' \
              '*Local only*: the shared server is out. Every `kyb_…` tool talks to it, so call none of them, not even to read.' \
              '*Read-only*, "do not write" or "ask me first": read, but make no shared write' \
              '`kyb_brief` says `access: read` or a write is refused with 403: the same.' \
              'No such limit: write what this guide asks for. You need not ask first.' \
              'A limit in your instructions holds although the writing tools are listed' \
              'Give that line to `kyb_brief` word for word as `owner_says`'; do
    case "$text" in
      *"$rule"*) ;;
      *) echo "missing in $1: $rule" >&2; exit 1 ;;
    esac
  done
}

make_home() {
  local home="$1"
  mkdir -p \
    "$home/.claude/skills" \
    "$home/.codex/skills" \
    "$home/.gemini/config/skills" \
    "$home/.qwen"
  : > "$home/.claude/CLAUDE.md"
  : > "$home/.codex/AGENTS.md"
  : > "$home/.gemini/GEMINI.md"
  : > "$home/.qwen/QWEN.md"
  # Qwen Code keeps its own settings in the same file the hook goes into ($version is its key)
  # shellcheck disable=SC2016
  printf '%s\n' '{"$version": 4, "mcpServers": {"kyb": {"httpUrl": "http://kyb.example:9310/mcp"}}}' > "$home/.qwen/settings.json"
}

stub="$TEST_ROOT/kyb"
printf '%s\n' '#!/usr/bin/env bash' 'exit 0' > "$stub"
chmod 755 "$stub"

valid_home="$TEST_ROOT/valid-home"
make_home "$valid_home"
HOME="$valid_home" KYB_INSTALL_BINARY="$stub" bash "$REPO/skills/install.sh" >/dev/null

for installed in \
  "$valid_home/.claude/skills/kyb/SKILL.md" \
  "$valid_home/.codex/skills/kyb/SKILL.md" \
  "$valid_home/.gemini/config/skills/kyb/SKILL.md" \
  "$valid_home/.qwen/skills/kyb/SKILL.md"; do
  cmp "$REPO/skills/kyb/SKILL.md" "$installed"
  for guide in "$REPO"/skills/kyb/references/*.md; do
    cmp "$guide" "${installed%/*}/references/${guide##*/}"
    grep -qF "(references/${guide##*/})" "$installed"
  done
  python3 "$REPO/skills/validate-frontmatter.py" --require-yaml-parser "$installed" >/dev/null
  grep -qF 'readOnlyHint: true' "$installed"
  grep -qF 'UserPromptSubmit --at' "$(dirname "$installed")/references/journal.md"
  for tool in journal_recent journal_search journal_show journal_why journal_digest; do
    grep -qF "$tool" "$installed" || { echo "missing $tool in $installed" >&2; exit 1; }
  done
  says_when_to_write "$installed"
done

# Updating a managed block must replace old advice, keep unrelated text and
# explain both ways of reading session history on all four providers.
for instructions in "$valid_home/.claude/CLAUDE.md" "$valid_home/.codex/AGENTS.md" \
                    "$valid_home/.gemini/GEMINI.md" "$valid_home/.qwen/QWEN.md"; do
  cat > "$instructions" <<'OLD'
Keep the project instructions.
<!-- kyb:begin -->
Obsolete KYB guidance.
<!-- kyb:end -->
Keep the closing note.
OLD
done
HOME="$valid_home" KYB_INSTALL_BINARY="$stub" bash "$REPO/skills/install.sh" >/dev/null
for instructions in "$valid_home/.claude/CLAUDE.md" "$valid_home/.codex/AGENTS.md" \
                    "$valid_home/.gemini/GEMINI.md" "$valid_home/.qwen/QWEN.md"; do
  if grep -qF 'Obsolete KYB guidance.' "$instructions"; then
    echo "stale KYB section in $instructions" >&2
    exit 1
  fi
  for marker in 'kyb:begin' 'kyb:end' 'Keep the project instructions.' 'Keep the closing note.'; do
    [ "$(grep -cF "$marker" "$instructions")" = 1 ] || { echo "bad marker in $instructions" >&2; exit 1; }
  done
  for tool in 'kyb journal search' 'kyb journal mcp' journal_recent journal_search journal_show journal_why journal_digest kyb_brief \
              'skip the shared steps below' 'make no shared write'; do
    grep -qF "$tool" "$instructions" || { echo "missing $tool in $instructions" >&2; exit 1; }
  done
  says_when_to_write "$instructions"
done

# the Claude Code hook: installed, registered once, and other hooks left alone
[ -x "$valid_home/.local/bin/kyb-hook" ] || { echo "kyb-hook was not installed" >&2; exit 1; }
python3 - "$valid_home/.claude/settings.json" <<'PY'
import json, sys
pre = json.load(open(sys.argv[1]))["hooks"]["PreToolUse"]
mine = [h for h in pre if h.get("matcher") == "mcp__kyb__.*"]
assert len(mine) == 1, pre
assert mine[0]["hooks"][0]["command"].endswith("/.local/bin/kyb-hook"), mine
PY
# a settings file with somebody else's hook: ours is added beside it, and a second install changes nothing
python3 - "$valid_home/.claude/settings.json" <<'PY'
import json, sys
p = sys.argv[1]; s = json.load(open(p))
s["hooks"]["PreToolUse"].insert(0, {"matcher": "Bash", "hooks": [{"type": "command", "command": "/usr/bin/true"}]})
# ours moved by hand into a group with somebody else's handler, plus a look-alike that is not ours
mine = [h for h in s["hooks"]["PreToolUse"] if h["matcher"] == "mcp__kyb__.*"][0]
s["hooks"]["PreToolUse"] = [h for h in s["hooks"]["PreToolUse"] if h["matcher"] != "mcp__kyb__.*"]
s["hooks"]["PreToolUse"].append({"matcher": "mcp__.*", "hooks": [{"type": "command", "command": "/opt/other/kyb-hook-lookalike"}, mine["hooks"][0]]})
json.dump(s, open(p, "w"))
PY
HOME="$valid_home" KYB_INSTALL_BINARY="$stub" bash "$REPO/skills/install.sh" >/dev/null
python3 - "$valid_home/.claude/settings.json" <<'PY'
import json, sys
pre = json.load(open(sys.argv[1]))["hooks"]["PreToolUse"]
assert [h["matcher"] for h in pre] == ["Bash", "mcp__.*", "mcp__kyb__.*"], pre
assert [c["command"] for c in pre[1]["hooks"]] == ["/opt/other/kyb-hook-lookalike"], pre[1]
assert len(pre[2]["hooks"]) == 1, pre[2]
PY
# Qwen Code reads the same hook format from its own settings.json: ours is there once after
# two installs, beside Qwen's own settings, and the KYB section points at Qwen's copy
python3 - "$valid_home/.qwen/settings.json" <<'PY'
import json, sys
s = json.load(open(sys.argv[1]))
assert s["$version"] == 4 and s["mcpServers"]["kyb"]["httpUrl"] == "http://kyb.example:9310/mcp", s
mine = [h for h in s["hooks"]["PreToolUse"] if h.get("matcher") == "mcp__kyb__.*"]
assert len(mine) == 1 and len(mine[0]["hooks"]) == 1, s
h = mine[0]["hooks"][0]
assert h["command"].endswith("/.local/bin/kyb-hook") and h["type"] == "command" and h["timeout"] == 5, h
PY
[ "$(grep -c '<!-- kyb:begin -->' "$valid_home/.qwen/QWEN.md")" = 1 ] || { echo "QWEN.md: want one kyb section" >&2; exit 1; }
grep -qF 'Tool arguments and detailed workflows are in ~/.qwen/skills/kyb/SKILL.md' "$valid_home/.qwen/QWEN.md" \
  || { echo "QWEN.md: the section does not point at Qwen's skill" >&2; exit 1; }
# the hook itself: a kyb tool call gets its context, any other tool is left alone
out="$(printf '%s' '{"session_id":"s1","cwd":"/","tool_name":"mcp__kyb__kyb_add","tool_input":{"key":"k"}}' | python3 "$valid_home/.local/bin/kyb-hook")"
python3 - "$out" <<'PY'
import json, sys
o = json.loads(sys.argv[1])["hookSpecificOutput"]
assert o["updatedInput"]["key"] == "k" and o["updatedInput"]["_ctx"]["session"] == "s1" and o["updatedInput"]["_ctx"]["agent"] == "claude", o
assert "permissionDecision" not in o, "the hook must not decide permissions: " + str(o)
PY
[ -z "$(printf '%s' '{"tool_name":"Bash","tool_input":{}}' | python3 "$valid_home/.local/bin/kyb-hook")" ] || { echo "the hook touched a foreign tool" >&2; exit 1; }
# run by Qwen Code (which sets QWEN_PROJECT_DIR for hooks): the agent is qwen, and Qwen's
# auto mode takes the changed input, so the context goes in there too
for mode in yolo auto; do
  out="$(printf '{"session_id":"q1","cwd":"/","permission_mode":"%s","tool_name":"mcp__kyb__kyb_add","tool_input":{"key":"k"}}' "$mode" \
    | env QWEN_PROJECT_DIR=/ python3 "$valid_home/.local/bin/kyb-hook")"
  python3 - "$out" "$mode" <<'PY'
import json, sys
o = json.loads(sys.argv[1])["hookSpecificOutput"]
ctx = o["updatedInput"]["_ctx"]
assert ctx["agent"] == "qwen" and ctx["session"] == "q1" and o["updatedInput"]["key"] == "k", (sys.argv[2], o)
assert "permissionDecision" not in o, o
PY
done
# KYB_AGENT still names the agent under Qwen, and Qwen's auto mode is still Qwen's
out="$(printf '%s' '{"session_id":"q1","cwd":"/","permission_mode":"auto","tool_name":"mcp__kyb__kyb_add","tool_input":{}}' \
  | env QWEN_PROJECT_DIR=/ KYB_AGENT=qwen-reviewer python3 "$valid_home/.local/bin/kyb-hook")"
python3 -c 'import json,sys; assert json.loads(sys.argv[1])["hookSpecificOutput"]["updatedInput"]["_ctx"]["agent"] == "qwen-reviewer"' "$out"
# auto mode reviews the call before the hook runs and refuses one whose input a hook changed
# afterwards, so there the hook leaves the call as it is
[ -z "$(printf '%s' '{"session_id":"s1","cwd":"/","permission_mode":"auto","tool_name":"mcp__kyb__kyb_brief","tool_input":{"limit":5}}' | python3 "$valid_home/.local/bin/kyb-hook")" ] \
  || { echo "the hook changed a call in auto mode" >&2; exit 1; }
# a call that already carries the same context is not changed again
[ -z "$(printf '%s' '{"session_id":"s1","cwd":"/","tool_name":"mcp__kyb__kyb_brief","tool_input":{"limit":5,"_ctx":{"agent":"claude","session":"s1","workspace":"demo"}}}' \
  | env KYB_AGENT=claude KYB_SESSION= KYB_WORKSPACE=demo python3 "$valid_home/.local/bin/kyb-hook")" ] \
  || { echo "the hook changed a call that already had its context" >&2; exit 1; }

# a fresh machine: agents installed but no instruction files yet. Each present agent gets
# its file with one kyb section (twice-run safe, no backup of a file that did not exist);
# an absent agent gets nothing.
fresh_home="$TEST_ROOT/fresh-home"
mkdir -p "$fresh_home/.claude" "$fresh_home/.codex"
for _ in 1 2; do HOME="$fresh_home" KYB_INSTALL_BINARY="$stub" bash "$REPO/skills/install.sh" >/dev/null; done
for f in "$fresh_home/.claude/CLAUDE.md" "$fresh_home/.codex/AGENTS.md"; do
  [ "$(grep -c '<!-- kyb:begin -->' "$f")" = 1 ] || { echo "$f: want one kyb section" >&2; exit 1; }
  [ "$(head -1 "$f")" = '<!-- kyb:begin -->' ] || { echo "$f: section not at the top of a new file" >&2; exit 1; }
  [ ! -e "$f.bak-kyb" ] || { echo "$f: backup of a file that did not exist" >&2; exit 1; }
done
[ ! -e "$fresh_home/.gemini" ] || { echo "created ~/.gemini for an agent that is not installed" >&2; exit 1; }
[ ! -e "$fresh_home/.qwen" ] || { echo "created ~/.qwen for an agent that is not installed" >&2; exit 1; }

# QWEN_HOME moves Qwen Code's home, as it does for Qwen itself: everything goes there and
# the section names that path; ~/.qwen is not created
moved_home="$TEST_ROOT/moved-home"
moved_qwen="$TEST_ROOT/qwen-elsewhere"
mkdir -p "$moved_home" "$moved_qwen"
for _ in 1 2; do HOME="$moved_home" QWEN_HOME="$moved_qwen" KYB_INSTALL_BINARY="$stub" bash "$REPO/skills/install.sh" >/dev/null; done
cmp "$REPO/skills/kyb/SKILL.md" "$moved_qwen/skills/kyb/SKILL.md"
[ "$(grep -c '<!-- kyb:begin -->' "$moved_qwen/QWEN.md")" = 1 ] || { echo "QWEN_HOME: want one kyb section" >&2; exit 1; }
grep -qF "Tool arguments and detailed workflows are in $moved_qwen/skills/kyb/SKILL.md" "$moved_qwen/QWEN.md" \
  || { echo "QWEN_HOME: the section does not point at the moved skill" >&2; exit 1; }
python3 - "$moved_qwen/settings.json" <<'PY'
import json, sys
pre = json.load(open(sys.argv[1]))["hooks"]["PreToolUse"]
assert [h["matcher"] for h in pre] == ["mcp__kyb__.*"] and len(pre[0]["hooks"]) == 1, pre
PY
[ ! -e "$moved_home/.qwen" ] || { echo "QWEN_HOME set, but ~/.qwen was created" >&2; exit 1; }

cp -R "$REPO/skills" "$TEST_ROOT/invalid-skills"
mv "$TEST_ROOT/invalid-skills/kyb/references/search.md" "$TEST_ROOT/search.md"
if HOME="$TEST_ROOT/incomplete-home" KYB_INSTALL_BINARY="$stub" \
    bash "$TEST_ROOT/invalid-skills/install.sh" >/dev/null 2>&1; then
  echo "skill with a missing reference unexpectedly installed" >&2
  exit 1
fi
[ ! -e "$TEST_ROOT/incomplete-home" ] || { echo "incomplete skill touched HOME" >&2; exit 1; }
mv "$TEST_ROOT/search.md" "$TEST_ROOT/invalid-skills/kyb/references/search.md"
python3 - "$TEST_ROOT/invalid-skills/kyb/SKILL.md" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
text = path.read_text()
start = text.index("description: >-")
end = text.index("\n---", start)
text = text[:start] + "description: invalid plain scalar with Triggers: broken\n" + text[end + 1:]
path.write_text(text)
PY

invalid_home="$TEST_ROOT/invalid-home"
make_home "$invalid_home"
if HOME="$invalid_home" KYB_INSTALL_BINARY="$stub" \
    bash "$TEST_ROOT/invalid-skills/install.sh" >/dev/null 2>&1; then
  echo "invalid frontmatter unexpectedly installed" >&2
  exit 1
fi
[ ! -e "$invalid_home/.local/bin/kyb" ] || {
  echo "installer mutated HOME before rejecting invalid frontmatter" >&2
  exit 1
}

echo "skill installer frontmatter tests passed"
