#!/usr/bin/env bash
# KYB — read-only MCP adapter for Claude Code.
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

set -euo pipefail

base_url="${KYB_SEARCH_BASE_URL%/}"
token="${KYB_SEARCH_TOKEN:-}"
loopback='^http://(localhost|127\.0\.0\.1|\[::1\])(:[0-9]+)?$'

if [[ "$base_url" == *\?* || "$base_url" == *\#* || "$base_url" == *@* ]]; then
  printf 'KYB Search needs a server URL without credentials, a query or a fragment.\n' >&2
  exit 1
fi

if [[ "$base_url" != https://* && ! "$base_url" =~ $loopback ]]; then
  printf 'KYB Search needs HTTPS, or HTTP on a loopback address.\n' >&2
  exit 1
fi

if [[ -n "$token" && ! "$token" =~ ^[A-Za-z0-9._~+/=-]+$ ]]; then
  printf 'KYB Search received an invalid access token.\n' >&2
  exit 1
fi

while IFS= read -r request; do
  [[ -n "$request" ]] || continue

  {
    printf '%s' "$request" | jq -Rrs '"data-binary = " + @json'
    if [[ -n "$token" ]]; then
      printf '%s' "$token" | jq -Rrs '"header = " + (("Authorization: Bearer " + .) | @json)'
    fi
  } | curl -q --silent --show-error --fail --max-time 15 --config - \
      --header 'Content-Type: application/json' \
      --header 'Accept: application/json, text/event-stream' \
      "$base_url/mcp?readonly=1" | jq -c .
done
