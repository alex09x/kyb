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

On Linux with a Rust toolchain and Mitts, install the host binary with
`mitts install knowyourbusiness --locked`. Use `kyb-server journal` in place of
`kyb journal` throughout this section. The binary alone supports word and prefix
search. For multilingual search, follow the [model setup instructions](https://github.com/alex09x/kyb#journal-model).
A server inside Docker cannot serve as the host executable for repository hooks.

### Fleet updates

For a published release, `bash scripts/deploy.sh --skills` updates client machines
without restarting the shared service. It installs the CLI, local journal, Granite,
skills and agent integration. It verifies a new event and local MCP search in a
temporary repository on each host. The command reports unreachable hosts separately
and exits nonzero if any machine missed the update.

Run from the release checkout with GitHub CLI access. Define `SERVER` and the
`FLEET` array in the ignored `scripts/fleet.local.sh`. Apple Silicon uses the
published archive. For Linux x86-64, set `KYB_LINUX_NODE` to a compatible
prod-code build node and `KYB_LINUX_ORT` to the ONNX Runtime directory on that
node. The client ships with its runtime libraries. Check the build node's glibc
against the oldest target. Run setup again after installing Codex if its CLI
was unavailable during deployment, so Codex can verify hook trust.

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
- `server=client` connects the CLI and skill to an existing server. On Apple Silicon
  it also installs the journal helper and model under `~/.local/libexec/kyb-journal`.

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
- the client helper and model under `~/.local/libexec/kyb-journal` on Apple Silicon;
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
