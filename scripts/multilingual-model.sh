#!/usr/bin/env bash
# KYB (Know Your Business) — pinned multilingual server model, for questions in any language
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
#   scripts/multilingual-model.sh DIR --fetch    then start the server with KYB_MULTILINGUAL_MODEL=DIR
#
# snowflake-arctic-embed-m-v2.0, int8, Apache-2.0, 311 MB. src/embed.rs knows these files by content.

set -euo pipefail
base='https://huggingface.co/Snowflake/snowflake-arctic-embed-m-v2.0/resolve/95c2741480856aa9666782eb4afe11959938017f'
dest="${1:?model directory required}"
verify() (
  cd "$1" || exit 1
  shasum -a 256 -c - <<'SUMS'
03d923bb1850ebdccb068e2f3abd8aa43fe81c50d07d037ef103fe3d0fb78e3b  model.onnx
f1cc44ad7faaeec47241864835473fd5403f2da94673f3f764a77ebcb0a803ec  tokenizer.json
SUMS
)
if [[ "${2:-}" == --fetch ]] && ! verify "$dest" >/dev/null 2>&1; then
  mkdir -p "$dest"
  tmp="$(mktemp -d "$dest/.fetch.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT
  curl --retry 3 -fsSL "$base/onnx/model_int8.onnx" -o "$tmp/model.onnx"
  curl --retry 3 -fsSL "$base/tokenizer.json" -o "$tmp/tokenizer.json"
  verify "$tmp"
  mv "$tmp/model.onnx" "$tmp/tokenizer.json" "$dest/"
else
  verify "$dest"
fi
