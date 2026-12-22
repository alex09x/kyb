# Install KYB on this machine (instructions for an AI coding agent)

Follow the path the user requested. For local session history in a single Git repository,
use [Local journal only](#local-journal-only). For a shared service or a client connected
to one, skip to [the server installer](#1-find-out-what-the-installer-will-do).

## Local journal only

Work in the intended Git checkout. This path needs no KYB HTTP service, access token
or database server. The journal keeps a private Git store and a SQLite search index
inside the repository's common Git directory.

On Apple Silicon with Homebrew, install the CLI, host binary and Granite model together.
Skip the installation if the current package is already present.

```bash
brew install alex09x/apps/kyb
kyb journal help
```

There is no need to start a Homebrew service. Alternatively, extract the [Apple Silicon archive](https://github.com/alex09x/kyb/releases/latest)
and put its `bin` directory on PATH. Keep the adjacent `share` directory in place.

### Linux

One command installs the CLI, the local journal, the Granite model, the agent hooks and
the local MCP server. It detects x86_64 or aarch64 and works for an ordinary user in a
terminal or on a server without a desktop. It needs no root, Rust, Docker or running service.

```bash
curl -fsSL https://kybmemory.com/install.sh | KYB_MODE=client bash
```

| Needs | Detail |
|---|---|
| glibc 2.34 or newer | Ubuntu 22.04 and 24.04, Debian 12 and 13 and AlmaLinux 9 are tested on both architectures |
| `git`, `python3`, `curl`, `tar`, `gzip` | on Debian and Ubuntu: `sudo apt-get install -y git python3 curl` |
| About 160 MB in the home directory | binary, ONNX Runtime and model, in `~/.local/libexec/kyb-journal` |

The installer checks glibc, the architecture and the tools before it downloads anything.
It compares the archive with the SHA-256 digest GitHub records for it and the model with
its own checksums, then records and searches one test event in a temporary repository.
After that the journal works without a network.

Alpine and other musl systems, glibc older than 2.34 (Debian 11, Ubuntu 20.04) and other
architectures have no local journal: the installer says so and changes nothing. Run the
agent in a `debian:12` container there, or add `KYB_SERVER=<host>` to install only the CLI
and the skill for a KYB server on another machine. A server inside Docker cannot serve
as the host executable for repository hooks.

#### Update

Run the same command again. It replaces the binary, keeps a model that passes
its checksums and leaves one hook per event. History stays in place. `KYB_VERSION=vX.Y.Z`
selects a release.

#### Add an agent

An agent installed later needs its hooks. This adds them without a download:
`bash ~/.local/libexec/kyb-journal/skills/install.sh`.

#### Diagnostics

Run these in a Git checkout that has recorded turns.

```bash
kyb journal recent                 # sessions recorded here
kyb journal wait --timeout 60      # "ready": true and "pending": 0 mean every event has its vectors
tail ~/.cache/kyb-journal.log      # what a hook could not do; a hook never stops the agent
```

`needs a local embedding model` means that search works by words only. Run the install
command again to restore the model. If `kyb` is not found, add `~/.local/bin` to PATH.

#### Removal

This takes out the CLI, skill, hooks, MCP entries, binary and model, and
leaves your own agent settings as they were.

```bash
python3 ~/.local/libexec/kyb-journal/skills/uninstall.py
```

Recorded history stays in the `.git/kyb` directory of each repository, and a later install
finds it. Hooks that `kyb journal install` added to a single project stay in that project.

### Fleet updates

For a published release, `bash scripts/deploy.sh --skills` updates client machines
without restarting the shared service. It installs the CLI, local journal, Granite,
skills and agent integration. It verifies a new event and local MCP search in a
temporary repository on each host. The command reports unreachable hosts separately
and exits nonzero if any machine missed the update.

Run from the release checkout with GitHub CLI access. Define `SERVER` and the
`FLEET` array in the ignored `scripts/fleet.local.sh`. Every machine gets the
published archive for its platform. Run setup again after installing Codex if its CLI
was unavailable during deployment, so Codex can verify hook trust.

### Agent setup

The agent installer configures new-event capture in Git checkouts across this user
account. It also installs the skill and registers local MCP. With Homebrew, run
`bash "$(brew --prefix kyb)/share/kyb/skills/install.sh"`. From source, run
`bash skills/install.sh` with the current host binary on PATH. Earlier conversations
are left alone. To also install Git hooks and import past Claude Code and Codex
transcripts for one trusted project, explicitly run `kyb journal install` there.

The five local MCP tools advertise `readOnlyHint: true`. They read the checkout's
journal over stdio. To [replay a recorded hook with its original timestamp](https://github.com/alex09x/kyb#journal-hooks-and-history),
use the CLI in a separate checkout. Replay writes to local history.

```bash
kyb journal recent
```

Follow the client's trust prompts and reload the agent. After a session, search for a
phrase from it with `kyb journal search "retry delay"`, replacing the example phrase.
A new project can have no sessions yet. Journal commands do not write to the shared
knowledge base. Treat results as sensitive when passing them to a model.

**Stop here for local use.** The rest of this guide installs or connects to a shared service.

## 1. Find out what the installer will do

```bash
curl -fsSL https://kybmemory.com/install.sh | KYB_DRY_RUN=1 bash
```

It prints one `plan:` line and changes nothing. Tell the user what it means:

- `server=brew`: Homebrew on Apple Silicon (`brew install alex09x/apps/kyb`, then a brew service).
- `server=native`: macOS without Homebrew. The release archive is checked against its SHA-256
  and runs as a launchd agent; the data lives in `~/kyb/data`.
- `server=docker`: the `ghcr.io/alex09x/kyb` image via Docker Compose in `~/kyb`, data in `~/kyb/data`.
- `server=existing`: a KYB server already answers on port 9310; it is left alone.
- `server=client` starts no server. It installs the CLI, the skill and the local journal
  with its model under `~/.local/libexec/kyb-journal` (Apple Silicon, Linux), and connects
  to the server named in `KYB_SERVER`, if any. Linux without Docker gets this plan. If the
  user asked for a shared server on this machine, tell them it needs Docker Engine.

If it printed an error instead (for example "Docker is installed but not usable here"), relay
it, say what the user has to do, and stop.

If the user already runs a KYB server on another machine, ask for its host, and use client mode
in step 2.

## 2. Install

Ask the user to confirm the plan, then run one of these:

```bash
curl -fsSL https://kybmemory.com/install.sh | bash
# or, for a server elsewhere:
curl -fsSL https://kybmemory.com/install.sh | KYB_MODE=client KYB_SERVER=<host> bash
```

Depending on the selected mode, the installer can update the following locations.

- User hooks and MCP settings for existing Claude Code, Codex, Antigravity, Qwen Code,
  Gemini CLI, Muse Code, Pi, Oh My Pi, OpenCode, Cursor and Copilot CLI profiles.
  A compatible host binary enables capture of new events across Git checkouts.
  The shared MCP endpoint is registered when a server is configured.
- The shared skill catalog in `~/.agents/skills/kyb`.
- `~/.local/bin/kyb` and `~/.local/bin/kyb-hook`;
- the local journal and its model under `~/.local/libexec/kyb-journal`;
- `~/.config/kyb/host`;
- the skill in `~/.claude/skills/kyb`, `~/.codex/skills/kyb`, `~/.gemini/config/skills/kyb` and
  `~/.qwen/skills/kyb`, for each agent present;
- a marked kyb section in `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`, `~/.gemini/GEMINI.md` and
  `~/.qwen/QWEN.md`. It keeps a backup of each file as `<file>.bak-kyb`;
- a PreToolUse hook in `~/.claude/settings.json` and `~/.qwen/settings.json`;
- the server: a brew service, the launchd agent `com.kybmemory.kyb-server`, or a container in `~/kyb`.

It does not use sudo. If it fails, show the last lines of output and stop. Do not try a different
install method on your own.

## 3. Verify

```bash
export PATH="$HOME/.local/bin:$PATH"
kyb health
printf 'Installed by an agent on %s.\n' "$(date -u +%F)" | kyb add --key kyb-install-check --title "KYB install check"
kyb query "install check"
```

`kyb health` must print JSON whose `ok` is `true`, and the query must return `kyb-install-check`.
Then check the skill for each agent:

```bash
for f in ~/.claude/skills/kyb/SKILL.md ~/.codex/skills/kyb/SKILL.md ~/.gemini/config/skills/kyb/SKILL.md ~/.qwen/skills/kyb/SKILL.md; do
  [ -f "$f" ] && echo "skill: $f"
done
grep -l 'kyb:begin' ~/.claude/CLAUDE.md ~/.codex/AGENTS.md ~/.gemini/GEMINI.md ~/.qwen/QWEN.md 2>/dev/null
```

## 4. Report to the user

Tell the user:

- which plan ran and which version is installed (`kyb health` prints `version`);
- where the data lives;
- which agents got the skill;
- that agents load the skill in their next session, so you and any other agent should be
  restarted to use `kyb`;
- how to update: run the same `curl ... | bash` again, which upgrades in place and keeps the data;
- the web console: http://127.0.0.1:9310 on the machine that runs the server.

Never print or store tokens or passwords. KYB starts with auth off and listens on 127.0.0.1
only. Before exposing it to a network, read the Access section of
https://github.com/alex09x/kyb#access-tokens-and-roles.
