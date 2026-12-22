#!/usr/bin/env bash
# KYB (Know Your Business) — build the Linux client binary for old and new glibc
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
# usage: scripts/build-linux-client.sh [output-dir]      (default: target/linux-client)
#
# Compiles in the manylinux_2_34 image of this machine's own architecture, never under
# emulation, so the binary starts on every distribution with glibc 2.34 or newer. The
# static ONNX Runtime that `ort` downloads needs glibc 2.38. Microsoft's own shared
# library needs 2.27, so the binary links to that one and the archive carries it in
# lib/ next to bin/.
#
# KYB_LINUX_CACHE keeps the toolchain and compiled dependencies between runs
# (default: target/linux-cache). KYB_BUILD_CPUS limits the build on a shared machine.
set -euo pipefail

MAX_GLIBC=2.34
ORT_VERSION=1.27.0
die() { echo "build-linux-client: $*" >&2; exit 1; }

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MACHINE="$(uname -m)"
case "$MACHINE" in
  x86_64)  ORT_ARCH=x64; ORT_SHA=547e40a48f1fe73e3f812d7c88a948612c23f896b91e4e2ee1e232d7b468246f ;;
  aarch64) ORT_ARCH=aarch64; ORT_SHA=3e4d83ac06924a32a07b6d7f91ce6f852876153fc0bbdf931bf517a140bfbe48 ;;
  *) die "no Linux client for $MACHINE" ;;
esac

# --- inside the build container ---
if [ "${1:-}" = --inside ]; then
  export HOME=/cache CARGO_HOME=/cache/cargo RUSTUP_HOME=/cache/rustup CARGO_TARGET_DIR=/cache/target
  export PATH="/cache/cargo/bin:$PATH"
  trap 'chown -R "$KYB_OWNER" /cache /out' EXIT
  # only the build script of `ort` links to OpenSSL; the check below keeps it out of the binary
  dnf -q -y install openssl-devel >/dev/null
  command -v cargo >/dev/null || curl --retry 3 -fsSL https://sh.rustup.rs | sh -s -- -q -y --profile minimal --default-toolchain stable
  command -v mitts >/dev/null || {
    curl --retry 3 -fsSL https://mittsbuild.com/install.sh -o /tmp/mitts-install.sh
    sh /tmp/mitts-install.sh # into $CARGO_HOME/bin
  }
  mitts --version; rustc --version
  tarball="/cache/onnxruntime-$ORT_VERSION.tgz"
  [ -f "$tarball" ] || curl --retry 3 -fsSL -o "$tarball" \
    "https://github.com/microsoft/onnxruntime/releases/download/v$ORT_VERSION/onnxruntime-linux-$ORT_ARCH-$ORT_VERSION.tgz"
  echo "$ORT_SHA  $tarball" | sha256sum -c -
  mkdir -p /tmp/ort
  tar -xzf "$tarball" -C /tmp/ort --strip-components 1
  export ORT_LIB_LOCATION=/tmp/ort/lib ORT_SKIP_DOWNLOAD=1 ORT_PREFER_DYNAMIC_LINK=1
  export LIBZ_SYS_STATIC=1 # not the image's libz.so, which slim systems may lack
  # shellcheck disable=SC2016 # $ORIGIN is for the dynamic loader
  export RUSTFLAGS='-C link-arg=-Wl,-rpath,$ORIGIN/../lib'
  # the image's compiler defaults to x86-64-v2; the C dependencies must not need more than Rust does
  [ "$MACHINE" != x86_64 ] || export CFLAGS='-march=x86-64 -mtune=generic' CXXFLAGS='-march=x86-64 -mtune=generic'
  cd /src
  mitts build --release --locked --bin kyb-server
  mkdir -p /out/bin /out/lib /out/licenses
  install -m 755 /cache/target/release/kyb-server /out/bin/kyb-server
  install -m 755 "/tmp/ort/lib/libonnxruntime.so.$ORT_VERSION" /out/lib/libonnxruntime.so.1
  install -m 644 /tmp/ort/LICENSE /tmp/ort/ThirdPartyNotices.txt /out/licenses/

  for file in /out/bin/kyb-server /out/lib/libonnxruntime.so.1; do
    objdump -p "$file" | awk '$1 == "NEEDED" {print $2}' | while read -r lib; do
      case "$lib" in
        libonnxruntime.so.1|libstdc++.so.6|libgcc_s.so.1|libc.so.6|libm.so.6|libdl.so.2|librt.so.1|libpthread.so.0|ld-linux-*) ;;
        *) die "$file needs $lib, which a clean system may not have" ;;
      esac
    done
    # the newest symbol version of each library this file asks for
    versions="$(objdump -T "$file" | grep -oE '(GLIBC|GLIBCXX|CXXABI)_[0-9.]+' | sort -Vu)"
    echo "$(basename "$file"): $(for p in GLIBC GLIBCXX CXXABI; do printf '%s\n' "$versions" | grep "^${p}_" | tail -n 1; done | tr '\n' ' ')"
    # GCC 11 of the oldest supported systems brings GLIBCXX 3.4.29 and CXXABI 1.3.13
    for limit in "GLIBC_$MAX_GLIBC" GLIBCXX_3.4.29 CXXABI_1.3.13; do
      newest="$(printf '%s\n' "$versions" | grep "^${limit%%_*}_" | tail -n 1 || true)"
      [ "$(printf '%s\n' "$newest" "$limit" | sort -V | tail -n 1)" = "$limit" ] \
        || die "$file needs $newest, more than $limit"
    done
  done
  exit 0
fi

# --- on the host ---
[ "$(uname -s)" = Linux ] || die "Linux is required, this host is $(uname -s)"
command -v docker >/dev/null || die "docker is required"
OUT="${1:-$ROOT/target/linux-client}"
CACHE="${KYB_LINUX_CACHE:-$ROOT/target/linux-cache}"
mkdir -p "$OUT" "$CACHE"
docker run --rm ${KYB_BUILD_CPUS:+--cpus "$KYB_BUILD_CPUS"} -e KYB_OWNER="$(id -u):$(id -g)" \
  -v "$ROOT:/src:ro" -v "$(cd "$OUT" && pwd):/out" -v "$(cd "$CACHE" && pwd):/cache" \
  "quay.io/pypa/manylinux_2_34_$MACHINE" bash /src/scripts/build-linux-client.sh --inside
echo "built: $OUT"
