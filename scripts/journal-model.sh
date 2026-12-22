#!/usr/bin/env bash
# KYB (Know Your Business) — pinned journal model for packaging and CI
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

set -euo pipefail
base='https://huggingface.co/onnx-community/granite-embedding-97m-multilingual-r2-ONNX/resolve/536a9f241cb3f02a9c5995a1e708c784bd274859'
dest="${1:?model directory required}"
# a clean Linux has coreutils' sha256sum, macOS has shasum
if command -v sha256sum >/dev/null 2>&1; then sha256=(sha256sum); else sha256=(shasum -a 256); fi
verify() (
  cd "$1" || exit 1
  "${sha256[@]}" -c - <<'SUMS'
704c1ebca5fbb7cd83ced41827658ac4c9990c64f7f2874d22b78044e5022e22  model.onnx
8708349ea328efc08c7e69e646115ea5f3e2e04bbd45441d2a3649bb894d39f8  tokenizer.json
SUMS
)
if [[ "${2:-}" == --fetch ]] && ! verify "$dest" >/dev/null 2>&1; then
  command -v python3 >/dev/null 2>&1 || { echo 'Granite setup needs Python 3 to compact the tokenizer' >&2; exit 1; }
  mkdir -p "$dest"
  tmp="$(mktemp -d "$dest/.fetch.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT
  curl --retry 3 -fsSL "$base/onnx/model_int8.onnx" -o "$tmp/model.onnx"
  curl --retry 3 -fsSL "$base/tokenizer.json" -o "$tmp/upstream.json"
  # Remove only JSON formatting. No tokens or merge rules are changed.
  python3 - "$tmp" <<'PY'
import hashlib
import json
from pathlib import Path
import sys

directory = Path(sys.argv[1])
raw = (directory / "upstream.json").read_bytes()
if hashlib.sha256(raw).hexdigest() != "51947676cae1f991fa51c6b9a24e14ee5460e5f0b9f692f13bb3159829d1592a":
    sys.exit("unexpected Granite tokenizer checksum")
encoded = json.dumps(json.loads(raw), ensure_ascii=False, separators=(",", ":")).encode("utf-8")
(directory / "tokenizer.json").write_bytes(encoded)
PY
  verify "$tmp"
  mv "$tmp/model.onnx" "$tmp/tokenizer.json" "$dest/"
else
  verify "$dest"
fi
