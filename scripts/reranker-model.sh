#!/usr/bin/env bash
# KYB (Know Your Business) — pinned model that reads the first hits together with the question
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
#   scripts/reranker-model.sh DIR --fetch    then start the server with KYB_RERANKER=DIR
#
# Horizon-Labs/multilingual-reranker-small with int8 embeddings, Apache-2.0, 268 MB. Without
# --fetch it only checks the files that are there. src/rerank.rs says what the model is for.

set -euo pipefail
base='https://huggingface.co/Horizon-Labs/multilingual-reranker-small/resolve/71cee4be46041e0d204350b57189e5903fe735e1'
dest="${1:?model directory required}"
verify() (
  cd "$1" || exit 1
  shasum -a 256 -c - <<'SUMS'
f913154682468bfe92d6a7e02ed4e994e548c112fddc74452b573b17c949046e  model.onnx
7925f638b5444897efe3b4608eed56c1652f0ed39c2662c8302de1bc264c6088  tokenizer.json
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
