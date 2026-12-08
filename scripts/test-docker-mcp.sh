#!/usr/bin/env bash
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
# The Docker MCP Toolkit image (packaging/docker-mcp) over stdio, as the Toolkit
# runs it: initialize, tools/list, a read-only call, a write that survives into
# the next container through the named volume, a clean exit when stdin closes,
# and a prompt exit on docker stop. Every run uses a new, empty volume.
#
#   scripts/test-docker-mcp.sh             # builds the image first
#   KYB_MCP_IMAGE=kyb-mcp scripts/test-docker-mcp.sh   # an image already built
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
image="${KYB_MCP_IMAGE:-}"
if [ -z "$image" ]; then
  image="kyb-mcp-test:$$"
  docker build -q -f "$repo_root/packaging/docker-mcp/Dockerfile" -t "$image" "$repo_root" >/dev/null
fi
volume="kyb-mcp-test-$$-$RANDOM"
work="$(mktemp -d -t kyb-docker-mcp.XXXXXX)"
cleanup() {
  docker rm -f "kyb-mcp-stop-$$" >/dev/null 2>&1 || true
  docker volume rm -f "$volume" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

session() { # the MCP lines on stdin, the answers on stdout, the log in $work/stderr
  # a proxy in the environment, as some hosts inject one: loopback calls must not use it
  docker run -i --rm --network none -v "$volume:/data" \
    -e HTTP_PROXY=http://proxy.invalid:3128 -e http_proxy=http://proxy.invalid:3128 \
    -e ALL_PROXY=http://proxy.invalid:3128 "$image" 2> "$work/stderr"
}
init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}'
inited='{"jsonrpc":"2.0","method":"notifications/initialized"}'

{
  echo "$init"; echo "$inited"
  echo '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
  echo '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kyb_health","arguments":{}}}'
  echo '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kyb_add","arguments":{"key":"docker-mcp-check","title":"Written through the Docker MCP image","body":"a fact"}}}'
} | session > "$work/first.jsonl" || fail "first session exited $?: $(cat "$work/stderr")"

python3 - "$work/first.jsonl" <<'PY' || fail "first session: $(cat "$work/first.jsonl") / $(cat "$work/stderr")"
import json, sys
msgs = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
assert [m["id"] for m in msgs] == [1, 2, 3, 4], "one answer per request, none for the notification: %r" % msgs
assert msgs[0]["result"]["serverInfo"]["name"] == "kyb", msgs[0]
names = [t["name"] for t in msgs[1]["result"]["tools"]]
assert "kyb_health" in names and "kyb_brief" in names and "kyb_add" in names, names
assert not msgs[2]["result"].get("isError"), msgs[2]
assert not msgs[3]["result"].get("isError"), msgs[3]
print("tools: %d" % len(names))
PY

# the write is in the volume: a new container reads it back
{
  echo "$init"; echo "$inited"
  echo '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kyb_get","arguments":{"key":"docker-mcp-check"}}}'
} | session > "$work/second.jsonl" || fail "second session exited $?: $(cat "$work/stderr")"
grep -q 'Written through the Docker MCP image' "$work/second.jsonl" || fail "the write did not survive: $(cat "$work/second.jsonl")"

# docker stop while the client is still connected: out at once, not after the 10s kill
docker run -d -i --name "kyb-mcp-stop-$$" --network none -v "$volume:/data" "$image" >/dev/null
for _ in $(seq 1 600); do
  docker logs "kyb-mcp-stop-$$" 2>&1 | grep -q "listening on" && break
  sleep 0.1
done
start=$(date +%s)
docker stop -t 10 "kyb-mcp-stop-$$" >/dev/null
took=$(( $(date +%s) - start ))
code=$(docker inspect -f '{{.State.ExitCode}}' "kyb-mcp-stop-$$")
[ "$took" -lt 5 ] || fail "docker stop took ${took}s: the signal was not handled"
[ "$code" = 143 ] || fail "docker stop: exit code $code, want 143"

echo "docker MCP image tests passed"
