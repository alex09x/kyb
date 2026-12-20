#!/usr/bin/env bash
# KYB (Know Your Business) — pinned journal model for packaging and CI
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

set -euo pipefail
# Keep the pins in sync with the two Dockerfiles.
base='https://huggingface.co/Xenova/bge-base-en-v1.5/resolve/4d6cd88e18e51a5e020c2c305726d76ada9c03cf'
dest="${1:?model directory required}"
verify() (
  cd "$1" || exit 1
  shasum -a 256 -c - <<'SUMS'
c9729cc84cbd0e9fecc759505d2be65916c9fe05222d7ea26c65fcb3382af38d  model.onnx
d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66  tokenizer.json
SUMS
)
if [[ "${2:-}" == --fetch ]] && ! verify "$dest" >/dev/null 2>&1; then
  mkdir -p "$dest"
  tmp="$(mktemp -d "$dest/.fetch.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT
  curl --retry 3 -fsSL "$base/onnx/model_quantized.onnx" -o "$tmp/model.onnx"
  curl --retry 3 -fsSL "$base/tokenizer.json" -o "$tmp/tokenizer.json"
  verify "$tmp"
  mv "$tmp/model.onnx" "$tmp/tokenizer.json" "$dest/"
else
  verify "$dest"
fi
