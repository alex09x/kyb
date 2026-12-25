#!/usr/bin/env bash
# KYB (Know Your Business) installer: the server, the kyb CLI and the agent skill.
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
#   curl -fsSL https://kybmemory.com/install.sh | bash
#
# It looks at the machine and picks one way to run the server:
#   macOS on Apple Silicon with Homebrew  -> brew install alex09x/apps/kyb + brew services
#   macOS on Apple Silicon without it      -> the release archive (SHA-256 checked) + launchd
#   anything with Docker (Linux, Intel Mac) -> ghcr.io/alex09x/kyb in ~/kyb via docker compose
#   Linux without Docker                   -> no server: the CLI and the local journal only
#   a server already answering :9310 here  -> leaves it alone (one this script
#                                             installed is upgraded instead)
# and then installs the kyb CLI (~/.local/bin/kyb) and the skill for Claude Code,
# Codex, Antigravity and Qwen Code (whichever are present), pointed at that server.
#
# Settings (environment, all optional):
#   KYB_MODE=auto|brew|native|docker|client
#                                      native = macOS release archive under launchd, no Homebrew;
#                                      client = CLI, skill and the local journal with its search
#                                      model (Apple Silicon, Linux amd64 and arm64). Starts no
#                                      service; KYB_SERVER is only for a server elsewhere
#   KYB_SERVER=your-server             where the CLI points (client mode; default this machine)
#   KYB_VERSION=v0.11.1                 release to install (default: the latest release)
#   KYB_DIR=~/kyb                      Docker and native: where the data (and compose files) live
#   KYB_PORT=9310                      Docker and native: port on 127.0.0.1
#   KYB_DRY_RUN=1                      print the plan and change nothing
#
# Pass them to bash, not to curl:  curl -fsSL .../install.sh | KYB_MODE=client KYB_SERVER=your-server bash
set -euo pipefail

# Everything runs from main, called on the last line, so a download cut short
# runs nothing at all instead of half an installer.
KYB_REPO="${KYB_REPO:-alex09x/kyb}"
KYB_SITE="${KYB_SITE:-https://kybmemory.com}"
KYB_MODE="${KYB_MODE:-auto}"
KYB_DIR="${KYB_DIR:-$HOME/kyb}"
KYB_PORT="${KYB_PORT:-9310}"
KYB_DRY_RUN="${KYB_DRY_RUN:-}"
KYB_PLIST="${KYB_PLIST:-$HOME/Library/LaunchAgents/com.kybmemory.kyb-server.plist}"
KYB_LABEL=com.kybmemory.kyb-server

say()  { printf '\033[1m==>\033[0m %s\n' "$*"; }
ok()   { printf '  \342\234\223 %s\n' "$*"; }
die()  { printf 'kyb install: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

detect_os() {
  case "${KYB_OS:-$(uname -s)}" in
    Darwin) echo macos ;;
    Linux)  echo linux ;;
    *)      echo other ;;
  esac
}

detect_arch() {
  case "${KYB_ARCH:-$(uname -m)}" in
    arm64|aarch64) echo arm64 ;;
    x86_64|amd64)  echo amd64 ;;
    *)             echo other ;;
  esac
}

# The Compose command this machine has, or nothing.
compose_cmd() {
  if docker compose version >/dev/null 2>&1; then echo "docker compose"
  elif have docker-compose; then echo "docker-compose"
  fi
}

# The release archive for this machine, or nothing.
release_target() {
  case "$1/$2" in
    macos/arm64) echo aarch64-apple-darwin ;;
    linux/arm64) echo aarch64-unknown-linux-gnu ;;
    linux/amd64) echo x86_64-unknown-linux-gnu ;;
  esac
}

# The oldest glibc the Linux archive starts on (scripts/build-linux-client.sh).
MIN_GLIBC=2.34

# Why the Linux archive cannot run here, or nothing when it can.
linux_archive_problem() {
  local glibc
  if [ -z "$(release_target linux "$1")" ]; then
    echo "there is no Linux archive for $(uname -m), only for x86_64 and aarch64"; return
  fi
  glibc="${KYB_GLIBC-$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}')}"
  if [ -z "$glibc" ]; then
    echo "this system has no glibc (Alpine and other musl systems)"
  elif awk -v have="$glibc" -v want="$MIN_GLIBC" \
      'BEGIN { split(have, h, "."); split(want, w, "."); exit !(h[1]+0 < w[1]+0 || (h[1]+0 == w[1]+0 && h[2]+0 < w[2]+0)) }'; then
    echo "glibc $glibc here is older than $MIN_GLIBC"
  fi
}

# No local journal and no server to point at: nothing useful is left to install.
no_journal() {
  die "the local journal cannot run here: $1.
Its archive needs glibc $MIN_GLIBC or newer on x86_64 or aarch64, for example Ubuntu 22.04, Debian 12 or RHEL 9.
Nothing was changed. What works instead:
  - run the agent and this installer in a container of such a system (debian:12, ubuntu:22.04)
  - use a KYB server on another machine, without the journal: KYB_MODE=client KYB_SERVER=<host>"
}

docker_usable() { have docker && docker info >/dev/null 2>&1 && [ -n "$(compose_cmd)" ]; }

# Rootless Docker maps container root to the host user and every other container
# uid to a subordinate one, so ./data is writable only as uid 0 inside.
docker_rootless() { docker info --format '{{.SecurityOptions}}' 2>/dev/null | grep -q rootless; }

server_answers() { curl -fsS --max-time 3 "http://127.0.0.1:$KYB_PORT/healthz" >/dev/null 2>&1; }

# Which way to run the server here. Prints brew, native, docker, existing or client.
choose_mode() {
  local os="$1" arch="$2"
  case "$KYB_MODE" in
    brew|native|docker|client) echo "$KYB_MODE"; return ;;
    auto) ;;
    *) die "KYB_MODE must be auto, brew, native, docker or client, not '$KYB_MODE'" ;;
  esac
  # A server this installer set up before is upgraded in place, even while it runs.
  if [ "$os" = macos ] && have brew && brew list --formula kyb >/dev/null 2>&1; then echo brew; return; fi
  if [ "$os" = macos ] && [ -f "$KYB_PLIST" ]; then echo native; return; fi
  if [ -f "$KYB_DIR/docker-compose.yml" ] && docker_usable; then echo docker; return; fi
  if server_answers; then echo existing; return; fi
  if [ "$os" = macos ] && [ "$arch" = arm64 ]; then
    if have brew; then echo brew; else echo native; fi
    return
  fi
  if docker_usable; then echo docker; return; fi
  if have docker; then
    die "Docker is installed but not usable here (try: docker info). Start Docker if it is stopped;
on Linux add yourself to the docker group (sudo usermod -aG docker \$USER, then log in again), or install Docker Compose v2, and run this again.
The local journal needs no Docker: KYB_MODE=client installs it with the CLI."
  fi
  case "$os" in
    macos)
      die "Intel macOS has no native build. Install Docker Desktop and run this again." ;;
    linux) echo client ;;
    *)
      die "unsupported system '$(uname -s)'. Run the server from Docker, or install only the CLI: KYB_MODE=client KYB_SERVER=<host>." ;;
  esac
}

# The release tag to install: KYB_VERSION, or the latest GitHub release.
resolve_version() {
  local v="${KYB_VERSION:-}"
  if [ -z "$v" ]; then
    # The /releases/latest page redirects to the tag; unlike the API it has no
    # per-address rate limit, which machines behind one NAT (or CI runners) hit.
    v="$(curl -fsSI -o /dev/null -w '%{redirect_url}' "https://github.com/$KYB_REPO/releases/latest" \
          | sed -n 's|.*/releases/tag/\([^/?#]*\).*|\1|p')" \
      || die "could not ask GitHub for the latest release; set KYB_VERSION=vX.Y.Z"
    [ -n "$v" ] || die "could not read the latest release; set KYB_VERSION=vX.Y.Z"
  fi
  case "$v" in v*) ;; *) v="v$v" ;; esac
  echo "$v"
}

wait_healthy() {
  for _ in $(seq 1 60); do
    server_answers && return 0
    sleep 1
  done
  return 1
}

install_brew() {
  say "server: Homebrew (alex09x/apps/kyb)"
  if brew list --formula kyb >/dev/null 2>&1; then
    brew upgrade kyb || true
  elif ! brew install alex09x/apps/kyb; then
    # Homebrew refuses every formula, bottles included, while Xcode or its
    # Command Line Tools lag behind macOS; the caller may fall back to the archive.
    return 1
  fi
  # install_brew runs as an `if` condition, where errexit is off: check each step
  brew services restart kyb >/dev/null || die "brew services could not restart kyb"
  wait_healthy || die "the kyb service did not answer on 127.0.0.1:$KYB_PORT; see $(brew --prefix)/var/log/kyb.log"
  ok "kyb-server $(brew list --versions kyb | awk '{print $2}') running as a Homebrew service"
}

sha256_of() {
  if have sha256sum; then sha256sum "$1"; else shasum -a 256 "$1"; fi | awk '{print $1}'
}

# The digest GitHub records for a release asset; empty when the release has no such asset.
asset_digest() {
  github_api "repos/$KYB_REPO/releases/tags/$1" | ASSET="$2" python3 -c '
import json, os, sys
for a in json.load(sys.stdin).get("assets", []):
    if a.get("name") == os.environ["ASSET"] and str(a.get("digest", "")).startswith("sha256:"):
        print(a["digest"].split(":", 1)[1])
' || die "could not read the $1 release from the GitHub API (rate limited? set GITHUB_TOKEN, or retry later)"
}

# Checks the files listed in SUMS, by the tool this system has, inside DIR.
sums_match() {
  local dir="$1" sums="$2" tool="sha256sum"
  have sha256sum || tool="shasum -a 256"
  (cd "$dir" && $tool -c "$sums") >/dev/null 2>&1
}

# Downloads an asset into the work directory, checks it against its digest and unpacks it.
fetch_archive() {
  local version="$1" asset="$2" want="$3" got
  curl -fsSL -o "$WORK/$asset" "https://github.com/$KYB_REPO/releases/download/$version/$asset" \
    || die "could not download $asset"
  got="$(sha256_of "$WORK/$asset")"
  [ "$got" = "$want" ] || die "$asset SHA-256 is $got, GitHub records $want; not installing"
  ok "$asset SHA-256 matches the release"
  tar -xzf "$WORK/$asset" -C "$WORK"
}

# The journal's model, next to the binary that uses it. A model already there stays,
# unless the archive carries checksums and the installed copy fails them.
install_model() {
  local src="$1" prefix="$2" model="share/kyb/granite-97m-r2-int8" staging
  # Older releases lack the journal. Leave any manually configured model alone.
  [ -d "$src/$model" ] || model="share/kyb/bge-base-en-v1.5-int8"
  [ -d "$src/$model" ] || return 0
  if [ -e "$prefix/$model" ] || [ -L "$prefix/$model" ]; then
    if [ ! -f "$src/$model/SHA256SUMS" ] || sums_match "$prefix/$model" "$src/$model/SHA256SUMS"; then
      ok "keeping the installed model in $prefix/$model"
      return 0
    fi
    say "the installed model is damaged; replacing it"
  fi
  install -d "$prefix/share/kyb"
  staging="$(mktemp -d "$prefix/share/kyb/.model.XXXXXX")"
  install -m 644 "$src/$model"/* "$staging/"
  if [ -f "$staging/SHA256SUMS" ]; then
    sums_match "$staging" SHA256SUMS || { rm -rf "$staging"; die "the model does not match its checksums"; }
    ok "Granite model and tokenizer match their checksums"
  fi
  if [ -e "$prefix/$model" ] || [ -L "$prefix/$model" ]; then mv "$prefix/$model" "$WORK/damaged-model"; fi
  mv "$staging" "$prefix/$model"
}

# Linux: the binary and the ONNX Runtime beside it. Both run once from the target disk
# before they replace a working version, so a failure here leaves that one in place.
install_linux_binary() {
  local src="$1" prefix="$2" staging
  staging="$(mktemp -d "$prefix/.new.XXXXXX")"
  install -d "$staging/bin" "$staging/lib" "$prefix/lib"
  install -m 755 "$src/bin/kyb-server" "$staging/bin/"
  install -m 755 "$src/lib/libonnxruntime.so.1" "$staging/lib/"
  if ! "$staging/bin/kyb-server" journal help >"$WORK/probe" 2>&1; then
    cat "$WORK/probe" >&2
    ldd "$staging/bin/kyb-server" 2>/dev/null | grep 'not found' >&2 || true
    rm -rf "$staging"
    die "kyb-server does not start on this system; the lines above say what is missing. The previous version, if any, still works"
  fi
  # by rename, library first: a hook that fires in between always finds a pair that works
  mv -f "$staging/lib/libonnxruntime.so.1" "$prefix/lib/libonnxruntime.so.1"
  mv -f "$staging/bin/kyb-server" "$prefix/bin/kyb-server"
  rm -rf "$staging"
}

# One event in a throwaway repository, embedded by the installed model: the proof that
# search by meaning works here. Without it the journal quietly falls back to words.
check_journal() {
  local exe="$1" probe="$WORK/journal-check" out
  mkdir "$probe"
  out="$(cd "$probe" && git init -q . \
    && printf '{"session_id":"check","cwd":"%s","prompt":"KYB installation check"}' "$probe" \
      | KYB_JOURNAL_IDLE_SECS=1 "$exe" journal hook claude UserPromptSubmit \
    && KYB_JOURNAL_IDLE_SECS=1 "$exe" journal wait --timeout 60 2>&1)" || true
  case "$(printf '%s' "$out" | tr -d ' \n')" in
    *'"ready":true'*'"vectors":1'*) ok "the local journal records and searches by meaning on this machine" ;;
    # the answer names the reason, and the model is only one of them
    *) die "the journal is installed, but the check of its search by meaning failed: ${out:-no answer}
Search by words works. Details: ~/.cache/kyb-journal.log" ;;
  esac
}

# The release archive, checked against the SHA-256 digest GitHub records for the asset.
#   native  macOS without Homebrew: binaries in ~/.local/bin, the server under launchd
#   client  macOS and Linux: the local journal in ~/.local/libexec/kyb-journal, no service
install_archive() {
  local version="$1" mode="$2" remote="$3" target="$4" want="${5:-}" asset src uid
  local prefix="$HOME/.local"
  asset="kyb-$version-$target.tar.gz"
  if ! { have python3 && python3 -c 1 >/dev/null 2>&1; }; then
    die "the kyb CLI needs python3 (xcode-select --install); install it and run this again"
  fi
  if [ "$mode" = client ]; then
    say "local journal, CLI and skill from $asset"
    prefix="$HOME/.local/libexec/kyb-journal"
  else
    say "server: release archive $asset under launchd"
  fi
  [ -n "$want" ] || want="$(asset_digest "$version" "$asset")"
  [ -n "$want" ] || die "the $version release has no $asset with a SHA-256 digest"
  fetch_archive "$version" "$asset" "$want"
  src="$WORK/${asset%.tar.gz}"
  install -d "$prefix/bin"
  # The Linux program is tried first: one that does not start leaves the old model in place.
  if [ -f "$src/lib/libonnxruntime.so.1" ]; then install_linux_binary "$src" "$prefix"; fi
  install_model "$src" "$prefix"
  if [ "$mode" = client ]; then
    if [ -f "$src/lib/libonnxruntime.so.1" ]; then
      check_journal "$prefix/bin/kyb-server"
    elif [ -d "$src/share/kyb" ]; then
      install -m 755 "$src/bin/kyb-server" "$prefix/bin/kyb-server"
    fi
    local setup="$src/skills"
    if [ -f "$src/skills/uninstall.py" ]; then
      # kept for later: set up a new agent, or remove everything, without a download
      rm -rf "$prefix/skills"
      cp -R "$src/skills" "$prefix/skills"
      setup="$prefix/skills"
    fi
    KYB_SERVER="$remote" KYB_JOURNAL_BINARY="$prefix/bin/kyb-server" KYB_INSTALL_BINARY="$src/bin/kyb" bash "$setup/install.sh" \
      || die "skills/install.sh failed"
    return
  fi
  install -d "$KYB_DIR/data" "$(dirname "$KYB_PLIST")"
  install -m 755 "$src/bin/kyb-server" "$prefix/bin/kyb-server"
  cat > "$KYB_PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$KYB_LABEL</string>
  <key>ProgramArguments</key><array><string>$HOME/.local/bin/kyb-server</string></array>
  <key>WorkingDirectory</key><string>$KYB_DIR</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>KYB_DATA</key><string>$KYB_DIR/data/kyb-data</string>
    <key>KYB_INDEX</key><string>$KYB_DIR/data/index</string>
    <key>KYB_AUDIT</key><string>$KYB_DIR/data/audit.jsonl</string>
    <key>KYB_AUTH_FILE</key><string>$KYB_DIR/data/auth.json</string>
    <key>KYB_ADDR</key><string>127.0.0.1:$KYB_PORT</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$KYB_DIR/kyb.log</string>
  <key>StandardErrorPath</key><string>$KYB_DIR/kyb.log</string>
</dict>
</plist>
PLIST
  uid="$(id -u)"
  # bootout ends the running server (an upgrade), then bootstrap starts the new binary.
  launchctl bootout "gui/$uid/$KYB_LABEL" >/dev/null 2>&1 || true
  launchctl bootstrap "gui/$uid" "$KYB_PLIST" || die "launchctl could not load $KYB_PLIST"
  if ! wait_healthy; then
    tail -n 20 "$KYB_DIR/kyb.log" >&2 || true
    die "kyb-server did not answer on 127.0.0.1:$KYB_PORT; log above ($KYB_DIR/kyb.log)"
  fi
  ok "kyb-server $version running under launchd ($KYB_LABEL); data in $KYB_DIR/data"
  say "CLI and agent skill ($version, from the same archive)"
  KYB_SETUP_AGAIN="curl -fsSL $KYB_SITE/install.sh | bash" KYB_SERVER="127.0.0.1" KYB_JOURNAL_BINARY="$prefix/bin/kyb-server" KYB_INSTALL_BINARY="$src/bin/kyb" bash "$src/skills/install.sh" \
    || die "skills/install.sh failed"
}

# GitHub API, with a token when the environment has one (GH_TOKEN or GITHUB_TOKEN):
# without it GitHub allows 60 requests an hour per address.
github_api() {
  local token="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
  if [ -n "$token" ]; then
    curl -fsSL -H "Authorization: Bearer $token" "https://api.github.com/$1"
  else
    curl -fsSL "https://api.github.com/$1"
  fi
}

# Sets KEY=VALUE in an env file, keeping every other line as the user left it.
set_env() {
  local file="$1" key="$2" value="$3" tmp
  tmp="$(mktemp)"
  : > "$tmp"
  if [ -f "$file" ]; then grep -v "^$key=" "$file" > "$tmp" || true; fi
  printf '%s=%s\n' "$key" "$value" >> "$tmp"
  mv "$tmp" "$file"
}

install_docker() {
  local version="$1" compose
  compose="$(compose_cmd)"
  say "server: Docker (ghcr.io/alex09x/kyb:$version) in $KYB_DIR"
  mkdir -p "$KYB_DIR/data"
  curl -fsSL "$KYB_SITE/docker-compose.yml" -o "$KYB_DIR/docker-compose.yml.new" \
    || die "could not download $KYB_SITE/docker-compose.yml"
  mv "$KYB_DIR/docker-compose.yml.new" "$KYB_DIR/docker-compose.yml"
  set_env "$KYB_DIR/.env" KYB_VERSION "$version"
  if docker_rootless; then
    set_env "$KYB_DIR/.env" KYB_UID 0
    set_env "$KYB_DIR/.env" KYB_GID 0
  else
    set_env "$KYB_DIR/.env" KYB_UID "$(id -u)"
    set_env "$KYB_DIR/.env" KYB_GID "$(id -g)"
  fi
  set_env "$KYB_DIR/.env" KYB_PORT "$KYB_PORT"
  ok "$KYB_DIR/docker-compose.yml and .env (your other .env lines are kept)"
  (cd "$KYB_DIR" && $compose pull --quiet && $compose up -d) || die "docker compose could not start the server"
  if ! wait_healthy; then
    (cd "$KYB_DIR" && $compose logs --tail 20) >&2 || true
    die "the container did not answer on 127.0.0.1:$KYB_PORT; logs above (cd $KYB_DIR && $compose logs)"
  fi
  ok "kyb-server $version running; data in $KYB_DIR/data"
}

# What the journal needs besides the archive, checked before anything is downloaded.
need_linux_tools() {
  local tool missing=""
  for tool in git python3 gzip; do have "$tool" || missing="$missing $tool"; done
  [ -z "$missing" ] || die "missing:$missing. Install them and run this again (Debian, Ubuntu: sudo apt-get install -y$missing)"
}

# The CLI, the skill and the local journal from the release archive for this machine.
# Where the archive cannot run, a KYB server elsewhere still gets its CLI and skill,
# from the release's source archive: skills/install.sh puts the CLI in ~/.local/bin
# and the skill into every agent found.
install_client() {
  local version="$1" server="${2:-}" os arch target src problem="" want=""
  os="$(detect_os)"; arch="$(detect_arch)"; target="$(release_target "$os" "$arch")"
  if [ "$os" = linux ]; then
    problem="$(linux_archive_problem "$arch")"
    if [ -z "$problem" ]; then
      need_linux_tools
      want="$(asset_digest "$version" "kyb-$version-$target.tar.gz")"
      [ -n "$want" ] || problem="the $version release has no Linux archive"
    fi
    if [ -n "$problem" ]; then
      [ -n "$server" ] || no_journal "$problem"
      say "no local journal: $problem"
      target=""
    fi
  fi
  if [ -n "$target" ]; then
    install_archive "$version" client "$server" "$target" "$want"
    return
  fi
  have python3 || die "the kyb CLI needs python3; install it and run this again"
  say "CLI and agent skill ($version)"
  mkdir "$WORK/source"
  curl -fsSL "https://github.com/$KYB_REPO/archive/refs/tags/$version.tar.gz" | tar -xz -C "$WORK/source" --strip-components 1 \
    || die "could not download the $version source archive"
  src="$WORK/source"
  [ -f "$src/skills/install.sh" ] || die "the $version archive has no skills/install.sh"
  KYB_SETUP_AGAIN="curl -fsSL $KYB_SITE/install.sh | KYB_MODE=client KYB_SERVER=$server bash" \
    KYB_SERVER="$server" bash "$src/skills/install.sh" || die "skills/install.sh failed"
}

install_brew_client() {
  say "CLI and agent skill (from Homebrew)"
  local prefix
  prefix="$(brew --prefix)"
  KYB_SERVER="$1" KYB_JOURNAL_BINARY="$prefix/bin/kyb-server" KYB_INSTALL_BINARY="$prefix/bin/kyb" bash "$prefix/share/kyb/skills/install.sh"
}

main() {
  have curl || die "curl is required"
  have tar  || die "tar is required"
  local os arch mode version="" server="" problem=""
  os="$(detect_os)"; arch="$(detect_arch)"
  mode="$(choose_mode "$os" "$arch")"
  if [ "$mode" = client ] && [ "$os" = linux ] && [ -z "${KYB_SERVER:-}" ]; then
    problem="$(linux_archive_problem "$arch")"
    [ -z "$problem" ] || no_journal "$problem"
  fi
  if [ "$mode" = docker ] || [ "$mode" = native ] || [ "$mode" = client ] || [ "$mode" = existing ]; then
    version="$(resolve_version)"
  fi
  # The CLI points at the server this run installed or found. A host file left
  # by an earlier install (another machine's address) would otherwise win.
  if [ "$mode" = client ]; then server="${KYB_SERVER:-}"; else server=127.0.0.1; fi

  export KYB_PORT
  say "plan: os=$os arch=$arch server=$mode${version:+ version=$version}${server:+ cli->$server}"
  if [ "$KYB_MODE" = auto ] && [ "$mode" = client ]; then
    say "no Docker here, so no server: the CLI and the local journal only. For the shared server install Docker Engine with the Compose plugin and run this again"
  fi
  say "agent setup: with a local journal binary, record new events in Git checkouts on this machine. No history import."
  [ -z "$KYB_DRY_RUN" ] || exit 0

  WORK="$(mktemp -d)"
  trap 'rm -rf "$WORK"' EXIT

  case "$mode" in
    brew)
      if install_brew; then
        install_brew_client "$server"
      elif [ "$KYB_MODE" = auto ]; then
        say "Homebrew could not install kyb (see above); using the release archive instead"
        install_archive "$(resolve_version)" native "" "$(release_target macos arm64)"
      else
        die "brew install alex09x/apps/kyb failed (see above); KYB_MODE=native installs the release archive without Homebrew"
      fi ;;
    native)   install_archive "$version" native "" "$(release_target macos arm64)" ;;
    docker)   install_docker "$version"; install_client "$version" "$server" ;;
    existing) ok "a kyb server already answers on 127.0.0.1:$KYB_PORT; leaving it as it is"
              install_client "$version" "$server" ;;
    client)   install_client "$version" "$server" ;;
  esac

  echo
  case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) say "add ~/.local/bin to PATH:  export PATH=\"\$HOME/.local/bin:\$PATH\"" ;;
  esac
  if [ "$mode" != client ] && [ "$KYB_PORT" != 9310 ]; then
    say "the server listens on port $KYB_PORT: export KYB_ADDR=127.0.0.1:$KYB_PORT for the CLI"
  fi
  if [ "$mode" = client ] && [ -z "$server" ]; then
    say "done"
  else
    say "done. Try:  kyb health   then   kyb query \"what do we know\""
  fi
  if [ -e "$HOME/.local/libexec/kyb-agents/kyb-server" ]; then
    say "reload detected agents for new global hooks and local MCP tools. Check new sessions with kyb journal recent"
  fi
}

main "$@"
