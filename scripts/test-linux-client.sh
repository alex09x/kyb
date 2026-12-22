#!/usr/bin/env bash
# KYB (Know Your Business) — the Linux client archive on clean distributions
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
#   scripts/test-linux-client.sh <archive.tar.gz>    the archive, with no network at all
#   scripts/test-linux-client.sh --public [vX.Y.Z]   the published release: installed from the
#                                                    internet by the public command, then used
#                                                    with the network off
#
# Containers of this machine's own architecture, an ordinary user, no sudo, no GUI, no
# Docker inside. KYB_TEST_IMAGES replaces the list of distributions.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[ $# -ge 1 ] || { sed -n '9,16p' "$0"; exit 2; }
read -r -a IMAGES <<< "${KYB_TEST_IMAGES:-ubuntu:22.04 ubuntu:24.04 debian:12 debian:13 almalinux:9}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

prepare() { # a clean image plus the tools the install guide asks for
  docker build -q --pull -t "$2" --build-arg "BASE=$1" - <<'EOF'
ARG BASE
FROM $BASE
RUN if command -v apt-get >/dev/null; then \
      apt-get update -q && apt-get install -qy --no-install-recommends ca-certificates curl git python3; \
    else dnf install -qy git python3 tar gzip; fi \
    && useradd -m tester
USER tester
WORKDIR /home/tester
EOF
}

one() {
  local image="$1" tag volume
  tag="kyb-client-test:$(echo "$image" | tr ':/' '--')"
  prepare "$image" "$tag" >/dev/null
  if [ "$MODE" = archive ]; then
    docker run --rm --network none -v "$ROOT:/src:ro" -v "$ARCHIVE:/pkg/$(basename "$ARCHIVE"):ro" \
      "$tag" python3 -B /src/scripts/test-linux-client.py "/pkg/$(basename "$ARCHIVE")"
    return
  fi
  volume="kyb-client-test-$$-${tag##*:}"
  docker volume create "$volume" >/dev/null
  local rc=0
  # the only step with a network: the command from the documentation
  docker run --rm -e KYB_VERSION="$VERSION" -e GITHUB_TOKEN -v "$volume:/home/tester" "$tag" bash -c \
    'mkdir -p ~/.claude ~/.codex ~/.qwen && curl -fsSL https://kybmemory.com/install.sh | KYB_MODE=client bash' \
    && docker run --rm --network none -v "$ROOT:/src:ro" -v "$volume:/home/tester" \
      "$tag" python3 -B /src/scripts/test-linux-client.py --installed || rc=$?
  docker volume rm "$volume" >/dev/null
  return "$rc"
}

if [ "$1" = --public ]; then MODE=public VERSION="${2:-}" ARCHIVE=""
else MODE=archive VERSION="" ARCHIVE="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"; fi
pids=()
for i in "${!IMAGES[@]}"; do
  one "${IMAGES[$i]}" > "$WORK/$i.log" 2>&1 &
  pids+=("$!")
done
failed=0
for i in "${!IMAGES[@]}"; do
  if wait "${pids[$i]}"; then result=PASS; else result=FAIL; failed=1; fi
  echo "== $result ${IMAGES[$i]} ($(uname -m), native)"
  cat "$WORK/$i.log"
done
exit "$failed"
