#!/usr/bin/env bash
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
# End-to-end regression test for `kyb context`, `kyb-context-hook`, project
# isolation across two workspaces, undefined-workspace isolation, single-shot
# per-session dedup, subagent skip, offline fail-open, and opt-in installer
# registration (verifying SessionStart is NOT registered).
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CLI="$REPO/skills/kyb/bin/kyb"
HOOK="$REPO/skills/kyb/bin/kyb-context-hook"
SERVER_BIN="${KYB_TEST_SERVER:-$REPO/target/release/kyb-server}"

if [ ! -x "$SERVER_BIN" ]; then
  SERVER_BIN="$REPO/target/debug/kyb-server"
fi
if [ ! -x "$SERVER_BIN" ]; then
  echo "test-context-push: no compiled kyb-server binary found (set KYB_TEST_SERVER)" >&2
  exit 1
fi

TMP="$(mktemp -d)"
SERVER_PID=""
cleanup() {
  [ -n "$SERVER_PID" ] && kill "$SERVER_PID" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT

PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
BASE="http://127.0.0.1:$PORT"

KYB_ADDR="127.0.0.1:$PORT" \
KYB_DATA="$TMP/data" \
KYB_INDEX="$TMP/index" \
KYB_AUDIT="$TMP/audit.jsonl" \
KYB_AUTH="off" \
KYB_MODEL="$TMP/no-model" \
  "$SERVER_BIN" >/dev/null 2>"$TMP/server.log" &
SERVER_PID=$!

for _ in $(seq 1 50); do
  curl -sf "$BASE/healthz" >/dev/null && break
  sleep 0.1
done
curl -sf "$BASE/healthz" >/dev/null || { cat "$TMP/server.log" >&2; exit 1; }

export KYB_URL="$BASE"
export KYB_CONTEXT_STATE_DIR="$TMP/seen"

# Seed two separate projects in KYB ONLY (no local files in project dirs).
printf '%s\n' "Alpha checkout API listens on port 7741 behind internal TLS." \
  | "$CLI" add --key alpha-checkout-port --title "Alpha checkout port" --tags proj-alpha,infra >/dev/null
"$CLI" verify alpha-checkout-port --how "checked ss -tlnp on alpha-1" >/dev/null

printf '%s\n' "Beta ledger worker connects to NATS on port 4229." \
  | "$CLI" add --key beta-nats-port --title "Beta NATS port" --tags proj-beta,infra >/dev/null

printf '%s\n' "Always confirm before deleting production volumes." \
  | "$CLI" confident learn --key lesson-confirm-volume-delete --title "Confirm before deleting prod volumes" --scope all >/dev/null

mkdir -p "$TMP/work/proj-alpha" "$TMP/work/proj-beta"

# 1. CLI `kyb context` isolates proj-alpha from proj-beta and includes verification + source
ctx_a="$("$CLI" context --workspace "$TMP/work/proj-alpha" --topic "checkout port")"
printf '%s\n' "$ctx_a" | grep -q "alpha-checkout-port" || { echo "FAIL: missing alpha fact: $ctx_a" >&2; exit 1; }
printf '%s\n' "$ctx_a" | grep -q "(verified)" || { echo "FAIL: missing verified status: $ctx_a" >&2; exit 1; }
if printf '%s\n' "$ctx_a" | grep -q "beta-nats-port"; then
  echo "FAIL: proj-beta leaked into proj-alpha context" >&2; exit 1
fi

# 2. Undefined workspace returns NO project facts from either project
ctx_undef="$("$CLI" context --workspace "" --json)"
python3 - "$ctx_undef" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["workspace"] == "", d
assert d["facts"] == [], f"expected no facts for undefined workspace, got {d['facts']}"
assert len(d["lessons"]) == 1, d["lessons"]
PY

# 3. Real UserPromptSubmit hook flow: new session in proj-alpha gets fact automatically without manual search
hook_out1="$(printf '{"session_id":"sess-alpha-1","cwd":"%s","prompt":"What port does checkout listen on?"}' "$TMP/work/proj-alpha" | "$HOOK")"
python3 - "$hook_out1" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
ctx = d["hookSpecificOutput"]["additionalContext"]
assert d["hookSpecificOutput"]["hookEventName"] == "UserPromptSubmit"
assert "alpha-checkout-port" in ctx and "7741" in ctx, ctx
assert "beta-nats-port" not in ctx, ctx
PY

# 4. Second prompt in the SAME session emits NOTHING (no duplicate context)
hook_out2="$(printf '{"session_id":"sess-alpha-1","cwd":"%s","prompt":"Second turn in same session"}' "$TMP/work/proj-alpha" | "$HOOK")"
[ -z "$hook_out2" ] || { echo "FAIL: duplicate context emitted on second turn: $hook_out2" >&2; exit 1; }

# 5. New session in proj-beta gets ONLY proj-beta fact
hook_beta="$(printf '{"session_id":"sess-beta-1","cwd":"%s","prompt":"Which NATS port?"}' "$TMP/work/proj-beta" | "$HOOK")"
python3 - "$hook_beta" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
ctx = d["hookSpecificOutput"]["additionalContext"]
assert "beta-nats-port" in ctx and "4229" in ctx, ctx
assert "alpha-checkout-port" not in ctx, ctx
PY

# 6. Subagent invocation emits NOTHING
hook_sub="$(printf '{"session_id":"sess-sub-1","parent_session_id":"sess-alpha-1","cwd":"%s","prompt":"subagent task"}' "$TMP/work/proj-alpha" | "$HOOK")"
[ -z "$hook_sub" ] || { echo "FAIL: subagent received context: $hook_sub" >&2; exit 1; }

# 7. Offline KYB: hook and `kyb context --quiet-offline` fail open (exit 0, empty stdout)
kill "$SERVER_PID"; wait "$SERVER_PID" 2>/dev/null || true; SERVER_PID=""
hook_off="$(printf '{"session_id":"sess-offline-1","cwd":"%s","prompt":"offline check"}' "$TMP/work/proj-alpha" | "$HOOK")"
[ -z "$hook_off" ] || { echo "FAIL: offline hook produced output: $hook_off" >&2; exit 1; }
cli_off="$("$CLI" context --workspace "$TMP/work/proj-alpha" --quiet-offline)"
[ -z "$cli_off" ] || { echo "FAIL: offline quiet CLI produced output: $cli_off" >&2; exit 1; }

# 8. Installer default vs --enable-context-push (never registers SessionStart)
FAKE_HOME="$TMP/fake-home"
mkdir -p "$FAKE_HOME/.claude" "$FAKE_HOME/.qwen"
HOME="$FAKE_HOME" bash "$REPO/skills/install.sh" >/dev/null
python3 - "$FAKE_HOME/.claude/settings.json" <<'PY'
import json, sys
s = json.loads(open(sys.argv[1]).read())
hooks = s.get("hooks", {})
assert "SessionStart" not in hooks, hooks
assert "UserPromptSubmit" not in hooks, hooks
PY

HOME="$FAKE_HOME" bash "$REPO/skills/install.sh" --enable-context-push >/dev/null
HOME="$FAKE_HOME" bash "$REPO/skills/install.sh" --enable-context-push >/dev/null
python3 - "$FAKE_HOME/.claude/settings.json" "$FAKE_HOME/.qwen/settings.json" <<'PY'
import json, sys
for p in sys.argv[1:]:
    s = json.loads(open(p).read())
    hooks = s.get("hooks", {})
    assert "SessionStart" not in hooks, f"SessionStart must not be registered in {p}"
    ups = hooks.get("UserPromptSubmit", [])
    cmds = [h["command"] for g in ups for h in g.get("hooks", [])]
    assert cmds.count(cmds[0]) == 1 and cmds[0].endswith("/kyb-context-hook"), f"bad UserPromptSubmit in {p}: {cmds}"
PY

echo "test-context-push: all checks passed"
