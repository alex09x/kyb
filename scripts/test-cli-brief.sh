#!/usr/bin/env bash
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
# `kyb brief` through the CLI against a real server holding a large base: every
# news section capped with "+N more", the news under 40 lines, --json equal to
# GET /brief, filters, a retraction, a closed incident gone at once, and every
# lesson listed whole, this project's first.
#
#   mitts build --release --bin kyb-server && scripts/test-cli-brief.sh
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/skills/kyb/bin/kyb"
server="${KYB_SERVER:-$repo_root/target/release/kyb-server}"
port="${KYB_BRIEF_PORT:-9394}"
work="$(mktemp -d -t kyb-brief-test.XXXXXX)"

stop_server() {
  if [ -n "${server_pid:-}" ]; then kill "$server_pid" 2>/dev/null; wait "$server_pid" 2>/dev/null || true; server_pid=""; fi
}
cleanup() { stop_server; rm -rf "$work"; }
trap cleanup EXIT

KYB_DATA="$work/data" KYB_INDEX="$work/index" KYB_AUDIT="$work/audit.jsonl" KYB_MODEL="$work/no-model" \
  KYB_ADDR="127.0.0.1:$port" KYB_AUTH=off "$server" > "$work/server.log" 2>&1 &
server_pid=$!
for _ in $(seq 1 100); do curl -sf "http://127.0.0.1:$port/healthz" >/dev/null && break; sleep 0.1; done

export KYB_URL="http://127.0.0.1:$port" HOME="$work/home" KYB_TODAY=2026-03-10
mkdir -p "$HOME"
fail() { echo "FAIL: $*" >&2; exit 1; }

# a base with far more of everything than a brief shows
for n in $(seq -w 1 12); do
  echo "what happened" | "$cli" incident --key "inc-2026-03-01-svc$n" --title "Service $n is down" \
    --service "svc$n" --severity high --detection "curl /healthz -> ok" >/dev/null
done
for n in $(seq -w 1 20); do
  echo "doing it" | "$cli" task --key "task-doing-$n" --title "Work item $n" --status in_progress >/dev/null
done
for n in $(seq -w 1 8); do
  echo "late" | "$cli" task --key "task-late-$n" --title "Late item $n" --due 2026-03-01 >/dev/null
done
for n in $(seq -w 1 30); do
  echo "a fact" | "$cli" add --key "fact-$n" --title "Fact $n" --tags "$([ "$n" -le 3 ] && echo edge || echo misc)" >/dev/null
done
for n in $(seq -w 1 8); do
  echo "a wrong turn" | "$cli" add --key "rejected-$n" --title "Rejected approach $n" >/dev/null
  "$cli" rm "rejected-$n" >/dev/null
done

"$cli" brief > "$work/brief.txt" || fail "kyb brief failed"
lines=$(wc -l < "$work/brief.txt")
[ "$lines" -le 40 ] || fail "the brief is $lines lines: $(cat "$work/brief.txt")"
for want in "DEADLINES: 8 overdue" "OPEN INCIDENTS (12)" "ACTIVE WORK (20)" "RECENTLY RETRACTED (8)" \
            "RECENTLY CHANGED (30)" "+7 more: kyb incidents" "+13 more: kyb tasks" "+3 more: kyb deadlines" \
            "+25 more: kyb brief --limit N" "  Rejected approach " "Access: write, within"; do
  grep -qF -- "$want" "$work/brief.txt" || fail "no '$want' in: $(cat "$work/brief.txt")"
done
grep -q "what happened\|a wrong turn\|doing it" "$work/brief.txt" && fail "a body leaked into the brief"

# --json is the server's answer, unchanged
"$cli" brief --json > "$work/cli.json"
curl -sf -H "x-kyb-today: 2026-03-10" "$KYB_URL/brief" > "$work/http.json"
python3 - "$work/cli.json" "$work/http.json" <<'PY' || fail "--json differs from GET /brief"
import json, sys
a, b = (json.load(open(p)) for p in sys.argv[1:])
assert sorted(a) == sorted(b) == ["access", "changed", "deadlines", "incidents", "lessons", "retracted", "since", "today", "work"], (a, b)
for s in ("deadlines", "incidents", "work", "retracted", "changed", "lessons"):
    assert a[s]["count"] == b[s]["count"] and [i["key"] for i in a[s]["items"]] == [i["key"] for i in b[s]["items"]], s
PY

# what the owner said to limit KYB is said back with what it means, and the server never hears of it
"$cli" brief --owner-says '"KYB: local only"' > "$work/limited.txt"
grep -qF 'Access: your instructions say of KYB here: "KYB: local only". This holds' "$work/limited.txt" && grep -qF 'a limit that is over? Then write as usual' "$work/limited.txt" || fail "--owner-says: $(head -3 "$work/limited.txt")"
"$cli" brief --json --owner-says "Ask me first." | python3 -c 'import json, sys; assert "\"Ask me first.\"" in json.load(sys.stdin)["access"]' \
  || fail "--owner-says is lost in --json"
"$cli" brief | grep -qF "Access: write, within" || fail "without the flag the brief says what the token allows"
"$cli" brief --owner-says none | grep -qF "Access: write, as you found no limit" || fail "none is no limit, and what counts as one is said"
! grep -qi "local only\|ask me first" "$work/audit.jsonl" "$work/server.log" || fail "the owner's line reached the server"

# filters reach every section
"$cli" brief --tag edge --limit 2 > "$work/edge.txt"
grep -qF "RECENTLY CHANGED (3)" "$work/edge.txt" || fail "--tag: $(cat "$work/edge.txt")"
grep -qF "+1 more" "$work/edge.txt" || fail "--limit: $(cat "$work/edge.txt")"
! grep -q "OPEN INCIDENTS\|ACTIVE WORK" "$work/edge.txt" || fail "--tag left other sections in: $(cat "$work/edge.txt")"
"$cli" brief --service svc03 > "$work/svc.txt"
grep -qF "OPEN INCIDENTS (1)" "$work/svc.txt" || fail "--service: $(cat "$work/svc.txt")"
"$cli" brief --since 0x 2> "$work/err.txt" && fail "a malformed --since was accepted"
grep -q "since" "$work/err.txt" || fail "--since: the refusal does not say why: $(cat "$work/err.txt")"

# a closed incident leaves at once
"$cli" resolve inc-2026-03-01-svc03 --resolution "restarted" >/dev/null
"$cli" brief --service svc03 > "$work/svc.txt"
! grep -q "OPEN INCIDENTS" "$work/svc.txt" || fail "a resolved incident is still in the brief"

# the owner's lessons: in every brief of their scope, whatever it is narrowed to
echo "The owner asked for this on 2026-03-01." | "$cli" confident learn --key lesson-e2e-everywhere \
  --title "Ask before any production deploy" --scope all >/dev/null || fail "confident learn --scope all"
echo "Only from the release job." | "$cli" confident learn --key lesson-e2e-elsewhere \
  --title "Run migrations from the release job" --scope other-project >/dev/null || fail "confident learn"
"$cli" confident learn --key e2e-no-prefix --title x --scope all </dev/null 2>/dev/null && fail "a lesson key without lesson- was accepted"
"$cli" brief --service svc01 > "$work/lessons.txt"
grep -qF "LESSONS FROM THE OWNER (1)" "$work/lessons.txt" || fail "lessons: $(cat "$work/lessons.txt")"
grep -qF "lesson-e2e-everywhere" "$work/lessons.txt" || fail "the lesson for all is missing"
! grep -q "lesson-e2e-elsewhere" "$work/lessons.txt" || fail "another project's lesson leaked in"
KYB_WORKSPACE=/some/path/other-project "$cli" confident lessons > "$work/other.txt"
grep -qF "2 lessons from the owner" "$work/other.txt" || fail "lessons of other-project: $(cat "$work/other.txt")"
"$cli" confident lessons --all | grep -qF "2 lessons from the owner" || fail "confident lessons --all"

# more lessons for every project than any cap: each one is listed, this project's first,
# and a long title is printed whole
for n in $(seq -w 1 34); do
  echo "x" | "$cli" confident learn --key "lesson-e2e-general-$n" --title "General rule $n" --scope all >/dev/null \
    || fail "confident learn general $n"
done
long="Never pop a stash after a failed stash push, because the pop then applies somebody else's older stash on top of your work"
echo "x" | KYB_WORKSPACE=other-project "$cli" confident learn --key lesson-e2e-long --title "$long" --scope here >/dev/null \
  || fail "confident learn --scope here"
KYB_WORKSPACE=other-project "$cli" brief > "$work/many.txt"
grep -qF "LESSONS FROM THE OWNER (37)" "$work/many.txt" || fail "lessons: $(cat "$work/many.txt")"
! grep -q "more: kyb confident lessons" "$work/many.txt" || fail "a lesson was left out: $(cat "$work/many.txt")"
# the rows of the lessons section only: new lessons are also in RECENTLY CHANGED
lesson_rows() { awk '/^LESSONS FROM THE OWNER/ {on = 1; next} on && /^  / {n++; next} {on = 0} END {print n + 0}' "$1"; }
[ "$(lesson_rows "$work/many.txt")" = 37 ] || fail "not every lesson is listed: $(cat "$work/many.txt")"
grep -A2 "LESSONS FROM THE OWNER" "$work/many.txt" | tail -2 | grep -q "(all)" \
  && fail "the project's lessons do not lead: $(cat "$work/many.txt")"
grep -qF "  lesson-e2e-long  $long (other-project)" "$work/many.txt" || fail "a long title was cut: $(cat "$work/many.txt")"

KYB_WORKSPACE=other-project "$cli" brief --limit 1 | grep -qF "LESSONS FROM THE OWNER (37)" || fail "--limit shortened the lessons"
KYB_WORKSPACE=other-project "$cli" confident lessons > "$work/other.txt"
[ "$(grep -c '^  lesson-' "$work/other.txt")" = 37 ] || fail "confident lessons left some out: $(cat "$work/other.txt")"

# a lesson that names what enforces it is marked, and the header counts it; the count is not a row
echo "The hook refuses a merge from the web." | "$cli" add --key hook-no-web-merge --title "Hook: refuse gh pr merge" >/dev/null \
  || fail "add the hook entry"
echo "x" | "$cli" confident learn --key lesson-e2e-enforced --title "Merge locally" --scope all --enforced-by hook-no-web-merge >/dev/null \
  || fail "confident learn --enforced-by"
KYB_WORKSPACE=other-project "$cli" brief > "$work/enforced.txt"
grep -qF "LESSONS FROM THE OWNER (38): how to work here - follow them; 1 enforced by a hook or check, the other 37 advice" "$work/enforced.txt" \
  || fail "the header does not count the enforced lesson: $(cat "$work/enforced.txt")"
grep -qF "  lesson-e2e-enforced  Merge locally (all) [enforced: hook-no-web-merge]" "$work/enforced.txt" \
  || fail "the enforced lesson is not marked: $(cat "$work/enforced.txt")"
[ "$(lesson_rows "$work/enforced.txt")" = 38 ] || fail "a line under the header is not a lesson: $(cat "$work/enforced.txt")"

echo "kyb brief CLI tests passed"
