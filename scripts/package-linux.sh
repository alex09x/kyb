#!/usr/bin/env bash
# KYB (Know Your Business) — Linux client archive with the local journal
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
# usage: scripts/package-linux.sh <tag> [output-dir]     (default: dist)
#
# Needs the output of scripts/build-linux-client.sh in target/linux-client and the
# journal model in target/journal-model (scripts/journal-model.sh --fetch).
#
# ARTIFACT CONTRACT (docs/install.sh reads it; package-macos-arm64.sh is its macOS twin)
#   asset   kyb-${TAG}-{x86_64,aarch64}-unknown-linux-gnu.tar.gz
#   layout  one top-level directory of the same name, holding
#             bin/kyb, bin/kyb-server          the CLI and the local journal binary
#             lib/libonnxruntime.so.1          Microsoft's build, found through $ORIGIN/../lib
#             share/kyb/granite-97m-r2-int8/   model, tokenizer, license and SHA256SUMS
#             share/licenses/onnxruntime/      its license and third-party notices
#             skills/                          agent setup and removal
#             LICENSE, README.md, MANIFEST.txt
#
# The same inputs give a byte-identical archive.
set -euo pipefail
die() { echo "package-linux: $*" >&2; exit 1; }

TAG="${1:-}"
OUT_DIR="${2:-dist}"
[[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "usage: package-linux.sh vMAJOR.MINOR.PATCH [output-dir]"
[ "$(uname -s)" = Linux ] || die "Linux is required, this host is $(uname -s)"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILT="$ROOT/target/linux-client"
MACHINE="$(uname -m)"
TARGET="$MACHINE-unknown-linux-gnu"
PKG="kyb-$TAG-$TARGET"
MODEL="share/kyb/granite-97m-r2-int8"

# e_machine of the ELF header: refuse a binary built for another architecture
case "$MACHINE" in x86_64) want=62 ;; aarch64) want=183 ;; *) die "no Linux client for $MACHINE" ;; esac
for file in bin/kyb-server lib/libonnxruntime.so.1; do
  [ -f "$BUILT/$file" ] || die "missing $BUILT/$file; run scripts/build-linux-client.sh"
  got="$(od -An -tu2 -j18 -N2 "$BUILT/$file" | tr -d ' ')"
  [ "$got" = "$want" ] || die "$file is not a $MACHINE binary"
done

STAGE_ROOT="$(mktemp -d)"
trap 'rm -rf "$STAGE_ROOT"' EXIT
STAGE="$STAGE_ROOT/$PKG"
mkdir -p "$STAGE/bin" "$STAGE/lib" "$STAGE/$MODEL" "$STAGE/share/licenses/onnxruntime"
install -m 755 "$BUILT/bin/kyb-server" "$ROOT/skills/kyb/bin/kyb" "$STAGE/bin/"
install -m 755 "$BUILT/lib/libonnxruntime.so.1" "$STAGE/lib/"
install -m 644 "$BUILT"/licenses/* "$STAGE/share/licenses/onnxruntime/"
install -m 644 "$ROOT"/target/journal-model/{model.onnx,tokenizer.json} "$STAGE/$MODEL/"
install -m 644 "$ROOT/packaging/GRANITE-LICENSE" "$STAGE/$MODEL/LICENSE"
bash "$ROOT/scripts/journal-model.sh" "$STAGE/$MODEL" --verify
(cd "$STAGE/$MODEL" && sha256sum model.onnx tokenizer.json > SHA256SUMS)
cp -R "$ROOT/skills" "$STAGE/skills"
find "$STAGE/skills" -name __pycache__ -prune -exec rm -rf {} +
install -m 644 "$ROOT/LICENSE" "$ROOT/README.md" "$STAGE/"
printf '%s\n' "name=kyb" "version=${TAG#v}" "tag=$TAG" "target=$TARGET" "archive=$PKG.tar.gz" > "$STAGE/MANIFEST.txt"
chmod -R u=rwX,go=rX "$STAGE"

mkdir -p "$OUT_DIR"
ARCHIVE="$(cd "$OUT_DIR" && pwd)/$PKG.tar.gz"
tar --sort=name --format=ustar --mtime="${KYB_PACKAGE_MTIME:-2020-01-01 00:00:00Z}" \
  --owner=0 --group=0 --numeric-owner -C "$STAGE_ROOT" -cf - "$PKG" | gzip -9 -n > "$ARCHIVE"

SHA256="$(sha256sum "$ARCHIVE" | cut -d' ' -f1)"
echo "archive: $ARCHIVE"
echo "sha256:  $SHA256"
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  printf '%s\n' "archive=$ARCHIVE" "asset_name=$PKG.tar.gz" "sha256=$SHA256" >> "$GITHUB_OUTPUT"
fi
