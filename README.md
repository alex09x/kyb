<div align="center">

<img src="https://img.shields.io/badge/K-Y_B-00b3c4?style=for-the-badge&labelColor=1a1d24" alt="KYB" height="34"/>

# KYB — Know Your Business

**Find the session behind a code change. Share the decisions your team needs.**

Keep a searchable **local journal** in a Git repository without running a KYB server.
Use the **shared knowledge base** for decisions, incidents and tasks across machines.

<br/>

[**Website**](https://kybmemory.com) · By [Alexander Panasenko](https://prod.codes/about/)

<br/>

[![crates.io](https://img.shields.io/crates/v/knowyourbusiness?color=00b3c4&labelColor=1a1d24)](https://crates.io/crates/knowyourbusiness)
[![license](https://img.shields.io/badge/license-MIT-00b3c4?labelColor=1a1d24)](LICENSE)
[![tests](https://img.shields.io/badge/tests-704_passed-2ea043?labelColor=1a1d24)](#stack--tests)
[![build](https://img.shields.io/badge/build-passing-2ea043?labelColor=1a1d24)](#stack--tests)
[![rust](https://img.shields.io/badge/rust-edition_2021-dea584?labelColor=1a1d24)](Cargo.toml)
[![search](https://img.shields.io/badge/search-hybrid_·_~6ms-00b3c4?labelColor=1a1d24)](#search-quality)
[![skills.sh](https://skills.sh/b/alex09x/kyb/kyb)](https://skills.sh/alex09x/kyb/kyb)
[![alex09x/kyb MCP server](https://glama.ai/mcp/servers/alex09x/kyb/badges/score.svg)](https://glama.ai/mcp/servers/alex09x/kyb)

<br/>

[**Local journal**](#local-journal) · [**Shared server**](#quick-start) · [**How it works**](#how-it-works) · [**Incidents**](#incident-reports) · [**Agent skill**](#the-agent-skill) · [**MCP**](#mcp) · [**Web UI**](#web-ui-and-control-room) · [**HTTP API**](#http-api) · [**Citation**](#citation)

</div>

---

## Local journal

Yesterday an agent changed the retry delay. Today you want to know why. The journal
lets you search the conversation, inspect the edit and trace a line to a session.
It runs in your repository without a KYB account, HTTP service or Docker container.

On a Mac with Apple Silicon, install the binaries and model with Homebrew. The second
command configures the detected agents for all your Git checkouts.

```bash
brew install alex09x/apps/kyb
bash "$(brew --prefix kyb)/share/kyb/skills/install.sh"
```

On Linux (x86_64 or aarch64) one command does both, without root, Rust or Docker.

```bash
curl -fsSL https://kybmemory.com/install.sh | KYB_MODE=client bash
```

It needs glibc 2.34 or newer (Ubuntu 22.04, Debian 12 and later), Git, Python 3 and
curl. [Linux details](docs/install.md#linux) cover updates, diagnostics and removal.

Both record new prompts, tool calls and replies locally. Earlier conversations stay
untouched.

Reload your coding agent and follow its hook approval prompts. After a session, try

```bash
kyb journal recent
kyb journal search "retry delay"
kyb journal search "retry after:7d"
```

An empty journal is normal before the first recorded turn.
Use `kyb journal show SESSION` with an ID from `recent`, or `kyb journal why PATH:LINE`
with a committed line in your project. For a local MCP client, launch `kyb journal mcp`
over stdio with its working directory set to the repository.

**What stays local.** The repository's Git directory holds the session history and a
rebuildable SQLite index. Worktrees share that storage. Search follows the current
branch by default. The journal does not publish sessions to the shared KYB base.
An agent can send search results to its model provider, so treat the journal as sensitive.

For other systems, [install the host binary](docs/install.md#local-journal-only).
The [shared server setup](#quick-start) is optional. You can use both modes in the same checkout.

---

## How it works

- **The shared server keeps its records in Git.** One markdown file (YAML frontmatter + body)
  per entry — under `knowledge/`, `incidents/` or `tasks/` by kind, the owner's lessons under
  `confident/lessons/` — one commit per change,
  **a commit sha is a version id**. History, diff and rollback come for free; the canon can
  be read and edited with any text editor. (Flat pre-v2 canons migrate themselves on start.)
- **The tree holds only what is live.** Closing an incident or a task *archives* it: the
  file leaves the working tree, but the final version — resolution included — stays in the
  **default search**, in the listings and in `GET` (marked `archived`). Deleting plain
  knowledge is a *retraction* and drops it from the default search. Git keeps everything
  either way.
- **Tantivy is the index** — a disposable cache rebuilt from git on every start. It covers
  the latest version of every key *and every historical version*, so agents can search what
  the knowledge said before it changed (`--history`: "what moved where").
- **Search is hybrid** — BM25 with English stemming and vector search over every entry
  (bge-base-en-v1.5, int8 ONNX, runs locally on CPU in ~7 ms), in one order by how strong each
  match is. A question in words the entry never uses can still land. A code such as `ERR-4512` or
  `v1.22.3` is found however it is written and outweighs ordinary words. No model on disk → the
  service runs lexical-only.
- **A search says whether it found the answer** — `verdict` is `direct`, `near` or `none`. When
  the question names something no entry has, the reply lists that name, and the hits that only fit
  the rest of the question are marked.
- **A new entry can replace an old one** — it names the version it read in `supersedes`. The old
  entry leaves the answers about the present and stays in history. When the new text seems to lose a
  statement or to join two different things, the server writes nothing and lists what speaks
  against it, until the writer changes the text or confirms.
- **Questions about the past get its words** — ask "what was the retry limit in July" and `then`
  quotes what the entries said in July, each statement with its commit and the time it stood. The
  words of time are understood in English and in Russian.
- **Hits lead to what they mention** — `chains` adds up to two entries that the first hits link to
  or name, when those answer what the hits leave open, with the sentence that connects them.
- **Questions of several steps** — `kyb query --steps` also returns the statements that lead from
  one to the next by the names in them, up to twelve. It goes by the words alone.
- **Entries are English** — a write with a word in another script outside code is refused,
  and the answer names the word. One language is what lets every query reach every entry.
- **Writes are upserts by key** — a no-op when content did not change. Flat key space plus
  tags; no projects, no namespaces.
- **A change can be sent alone** — `kyb edit` puts a new text in the place of an old one, adds a
  line or rewrites a section, and the rest of the entry stays as it is. The change names the version
  it was written for. When the entry has moved since, nothing is written and the reply says what
  moved.
- **Secrets never enter the base** — writes are rejected if the body looks like a token, a
  private key or a password. Store pointers instead.

### Architecture

[![KYB architecture: AI agents, Rust server, Git history and derived BM25 plus optional vector search](docs/assets/kyb-architecture.png)](docs/assets/kyb-architecture.png)

[View the full-size diagram](docs/assets/kyb-architecture.png).

Agents use the `kyb` CLI over HTTP. The Rust/axum server stores Markdown and history in Git,
then builds search state from that history. Tantivy provides BM25 search; an optional
bge-base-en-v1.5 ONNX model supplies in-memory vectors, one for the start of an entry and one for
each paragraph after it. All search modules run inside the server. Without a model, lexical search
still works.

Both sides bring candidates, and one score puts them in order ([`src/fusion.rs`](src/fusion.rs)).
The words count 0.65: the share of the question's rare words that stand within 25 words of each
other in the entry, less the share that the eighth best entry has too. The similarity of the
vectors counts 0.35. So a long entry of many facts is found by the one sentence that answers, and
a question in other words is decided by the vectors. An optional second model reads the first 24
hits together with the question and reorders them (`KYB_RERANKER`).

---

## Incident reports

Incidents are first-class entries (`kind: incident`, keys prefixed `inc-`) with a lifecycle
`open → mitigated → resolved` and a rule: **closing requires a resolution** — an incident
that ends with "it just went away" teaches nobody anything. A report is a *control panel, not
a story*:

| Field | What it gives an agent |
|---|---|
| `detection` | an executable "is it still happening?" check, with the expected healthy result |
| `affected` | machine-readable poisoned windows `[{scope, from, to}]` — a backtest excludes them programmatically |
| `knowledge` | links to the knowledge entries the incident concerns |
| `resolution` | how it ended — searchable, so "how did we fix this last time" has an answer |
| timeline | `started/detected/mitigated/resolved_at`; the server stamps status transitions |
| follow-ups | `- [ ]` checkboxes in the body; the server counts them and warns when closing over them |

The server teaches structure instead of gating on it: a bare report is accepted but the
reply carries `hints` naming the missing actionable parts. `kyb incident --template` prints
the canonical skeleton.

Resolving archives the report: the canon stays clean (open things only), the record stays
searchable forever.

---

## Tasks

The third kind (`kind: task`, keys prefixed `task-`): short actionable notes and ideas with
the same close-with-an-outcome discipline and none of the incident ceremony.

- **Lifecycle** — `open → in_progress → blocked → done | dropped`. Only `done` and `dropped`
  are terminal: they require a resolution ("dropped: obsolete after the rewrite" is knowledge
  too) and archive the task. `in_progress` and `blocked` are work in flight — the task stays
  live in the canon, in `kyb tasks` and in `open_tasks`.
- **`priority`** — optional, `low | medium | high | critical`; empty means unranked and stays
  unranked, nothing infers one. Exact filter on `GET /tasks` and `/search`.
- **`blocked_reason`** — optional, what the task waits on. It belongs to `status: blocked`
  only: setting it on any other status is rejected, and moving off `blocked` clears it, so a
  task never reports a block it is no longer in.
- **`assignee`** — optional, who holds the task right now: a short public label (≤80 chars,
  single line, secret-scanned like every other field). Empty means unclaimed and stays
  unclaimed. Exact filter on `GET /tasks` and `/search`.
- **`parent_task`** — optional, the `task-` key this one hangs under; empty means top-level.
  Must be a valid `task-` key and cannot create a parent cycle. A parent that does not exist
  *yet* is allowed — a child can be filed before its parent — and is reported back as
  `unknown_parent`.
- **Partial transitions** — `POST /tasks/{key}/transition` (`kyb task-status`) moves a task
  between the live statuses and optionally changes its owner, parent or deadline **without
  resending title, body, tags, priority or links**. Leaving `blocked` clears the reason; the
  terminal statuses are refused with a pointer to `kyb done`, because closing demands an outcome.
- **Deadlines** — optional `due` (`YYYY-MM-DD`, or a date-time with its zone), `hard` (a miss
  has consequences outside the team: an expiry, a contract or a regulator), `remind_days` (how
  early to start surfacing it; default 14, or 30 when hard), and for a date that depends on an
  event, `waits_on` with a provisional `expected` date. A deadline field left out of a write
  keeps its stored value, so rewriting a task never drops its due date; moving one is a new
  version, visible in `kyb history` and `kyb diff`.
- **Deadlines surface on their own** — every read answer (`/search`, `/knowledge/{key}`,
  `/tasks`, `/incidents`, and so every CLI and MCP read) carries a `deadlines` block when an open
  task is late or inside its reminder window: up to five, the late ones first, then hard before
  soft and by date, with the days left — a distant hard deadline never pushes a late task out. Nothing due, no block. The CLI prints it as a short banner on stderr;
  `--no-deadlines` (`?deadlines=false`) leaves it off. `kyb deadlines` is the full calendar:
  overdue, this week, later. A bare date is judged by the caller's calendar (the CLI sends its
  own date as `X-KYB-Today`); otherwise by the server's `TZ`. KYB reminds, it never schedules:
  no notifications, no recurrence.
- **A brief before the work** — `kyb brief` (`GET /brief`, MCP `kyb_brief`) is what is live
  in the base, as pointers only: deadlines, open incidents by severity, active work (in progress,
  blocked, urgent), and knowledge retracted or changed in the last 7 days, with who wrote it. Each
  of these sections is capped with "+N more", so they fit in about 40 lines. The owner's lessons
  for the project and for all projects come first and are listed whole. The skill and the MCP tool tell
  an agent to call it before infrastructure work, as context for its task and never as a to-do
  list. Nothing calls it automatically, so sub-agents do not each load it into their context.
  The agent also gives it the line of its instructions that limits KYB in this project, or `none`,
  and is told what the limit means here. That line is not logged. A model can still overlook a
  limit. So the journal's MCP server, which runs in the project's folder, quotes what the project
  file says of KYB, and a read token or an endpoint registered with `?readonly=1` enforces the
  limit.
- **A decision journal** — `kyb confident` (`/confident`, MCP `kyb_confident_*`). When an agent
  asks its owner to decide something, it opens a record: the decision as one English line, the
  target, the options, what it checked. It then records who decided what, in which words, and
  later what came of it (kept, corrected, reverted, dropped, with a ref to the evidence). Before
  the next question, `kyb confident check` returns earlier decisions about the same thing from other
  sessions, hazards (the same kind of step on the same target that went wrong or was never
  answered) and lint on the draft question. Records are JSON files in the same git repository,
  matched by the same embedding model, and never ranked by ordinary search. A precedent is
  evidence for the agent to judge, not permission. Every field is English, the owner's words
  translated; the server refuses a record in another script and names the word it found.
Closing archives the task. `kyb tasks` and search keep the full record. Use
`kyb history <key>` and `kyb get <key> --at <sha>` to see who held a task and what its
status was at the time.

## Journal hooks and history

The standard installer configures user-level hooks or extensions when a compatible
host binary is present. It adds the five local MCP tools and, when given a server,
registers the shared endpoint. It keeps existing MCP settings. Reload clients after
installation. Use the checkout as the local MCP working directory.

Global capture does not import transcripts or change your Git hooks. To skip global
capture in one repository, create an empty `kyb/no-capture` file in its common Git
directory. Existing project hooks are independent. Choose the following project
setup only if you also want commit links and the transcript import.

`kyb journal install` detects Claude Code, Codex, Qwen Code, Antigravity, Pi, Muse Code,
OpenCode, Cursor and GitHub Copilot from their configuration directories. Use
`kyb journal install --agent codex` to choose a client for hook setup. The background
history import still checks both Claude Code and Codex transcripts for this checkout.
Run `kyb journal history` to repeat that import.

The installer sets up Git hooks, attempts to approve project hooks for Codex and registers
local search tools with Claude Code when those clients are selected. Check the install
output for trust prompts. Qwen Code and Pi need an interactive session in the project.
If you use a hook manager or already have a pre-push or post-commit hook, keep it and
review the conflict before proceeding.

The journal records prompts, replies, tool calls and edits reported by hooks. It links
commits to the turns that produced them. Git notes can follow an amend or rebase.
After a pull, KYB also tries to match squash and rebase merges and may use `gh` to
look up a pull request's commits. The pre-push hook guards journal references.
A branch normally sees its own sessions, earlier main history and the parts of other
sessions linked to merged commits. Use `kyb journal search "retry scope:all"` to include
all branches. Anyone with access to the journal can change that filter.

To replay a recorded event, pass its original Unix time in seconds on the command line.
For example, `kyb journal hook codex UserPromptSubmit --at 1735689600 < event.json`
records the prompt at midnight UTC on January 1, 2025. The usual hook payload goes
on stdin. Replay each event in order, with the same session ID and repository.
Live hooks use the system clock and ignore timestamps in the payload.
The override sets the event time only. Search still measures age against the
current clock. Replaying `Stop` skips automatic garbage collection. A subsequent
`journal gc` drops vectors for events older than 90 days by default.

When a hook runs out of time, KYB keeps the text and retries embedding in the
background. After the last hook exits, run `kyb journal wait --timeout 60` before
querying a replay. The command catches up with Git, fills missing vectors across
the repository and reports a JSON snapshot. It needs a local model and exits
with an error on timeout. The default timeout is 60 seconds.

When a vector is missing, KYB sends its original group of text fragments to the
model again and saves only the missing vectors. This preserves the batch context
that quantized models use during capture. Existing vectors stay in place.

Check `ready` and `pending`, and compare `events` with your expected count.
`eligible_chunks` excludes empty text and cold events. `vectors` counts embedded
chunks. `skipped` counts chunks the model deliberately left for text search only.
With Granite, expect both `pending` and `skipped` to be zero.

When two matching edits touch the same file in the same session, branch and
worktree, search can put the newer patch first if it explicitly replaces text
from the earlier edit. Quoted searches keep the usual relevance ordering.

## Journal model

The macOS and Linux archives bundle [IBM Granite Embedding 97M Multilingual R2](https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2).
You can search in Russian for a decision recorded in English or the other way around.
Hooks and searches send text over a local Unix socket to a process that keeps
the model in memory and exits after five idle minutes. The journal stores events
in Git and the search index in SQLite on your machine. This keeps private
conversations and large tool outputs off the shared KYB server. Your MCP client
can still send retrieved excerpts to its model provider.
Word and prefix search still work without a model.

For a source install, run the following in the KYB source checkout with Python 3 and
curl installed. Make the environment variable available to your agents and shell.

```bash
export KYB_JOURNAL_MODEL="$HOME/.local/share/kyb/granite-97m-r2-int8"
bash scripts/journal-model.sh "$KYB_JOURNAL_MODEL" --fetch
```

The journal checks `KYB_JOURNAL_MODEL`, bundled Granite, `KYB_MODEL`,
`~/.local/share/kyb/model` and the legacy bundled BGE directory in that order.
Other weights use the English BGE profile. The shared KYB server still uses BGE.
After a model change, search results can be incomplete while the new vectors are
computed. The Git records stay intact. Earlier language placeholders remain in older records.

---

## Quick start

This sets up the **shared KYB service**. For one repository without a service,
follow the [local journal instructions](#local-journal).

```bash
curl -fsSL https://kybmemory.com/install.sh | bash
```

Or let an agent do it. Paste this into Claude Code, Codex, Antigravity or Qwen Code:

```text
Install KYB on this machine: read https://kybmemory.com/install.md and follow it step by step. Show me the plan before you install, and report what you verified.
```

It walks the agent through [install.md](docs/install.md): show the plan, install, check the
server, the skill and a write, then report.

[`install.sh`](docs/install.sh) looks at the machine and picks how to run the server. Then it
installs the `kyb` CLI (`~/.local/bin/kyb`) and the agent skill for Claude Code, Codex,
Antigravity and Qwen Code, pointed at that server. Run it again to upgrade. `KYB_DRY_RUN=1` prints the plan and
changes nothing.

| Machine | Server | Also installed |
|---|---|---|
| macOS, Apple Silicon, Homebrew | `brew install alex09x/apps/kyb` + `brew services` (launchd) | CLI, skill |
| macOS, Apple Silicon, no Homebrew | the release archive, SHA-256 checked against GitHub's digest; a launchd agent `com.kybmemory.kyb-server`, data in `~/kyb/data` | CLI, skill |
| Linux (amd64, arm64), or an Intel Mac with Docker | `ghcr.io/alex09x/kyb` via Docker Compose in `~/kyb`, data in `~/kyb/data` | CLI, skill |
| A server already answers on `:9310` | left as it is | CLI, skill |
| Linux (x86_64, aarch64) without Docker, or `KYB_MODE=client` | none | CLI, skill, the local journal and its model |
| Existing server elsewhere, `KYB_MODE=client KYB_SERVER=<host>` | none | CLI and skill, plus the local journal and its model on Apple Silicon and Linux |

The settings are environment variables passed to `bash`: `KYB_MODE`, `KYB_SERVER`, `KYB_VERSION`,
`KYB_DIR` and `KYB_PORT`, documented at the top of the script. On Linux the shared server needs
Docker Engine with the Compose plugin, usable by your user; the CLI and the journal do not.
Rootless Docker is detected and handled. `KYB_MODE=native` uses the archive on a Mac that has Homebrew too.
CI runs every path for real on clean runners. It checks that the skill landed for Claude Code, Codex and Antigravity, and that a rerun upgrades from the previous release and sets up Qwen Code when it appeared in between.
The Linux archives are installed, used, updated and removed with the network off on Ubuntu 22.04 and 24.04, Debian 12 and 13 and AlmaLinux 9, on native x86_64 and aarch64 runners.

### By hand

```bash
# macOS, Apple Silicon
brew install alex09x/apps/kyb && brew services start kyb

# Docker: the server only, with the embedding model baked in (linux/amd64, linux/arm64)
mkdir kyb && cd kyb && curl -fsSLO https://kybmemory.com/docker-compose.yml
KYB_VERSION=v0.10.11 KYB_UID=$(id -u) KYB_GID=$(id -g) docker compose up -d

# crates.io via Mitts (https://mittsbuild.com): the kyb-server binary only, lexical search until KYB_MODEL is set
mitts install knowyourbusiness --locked && kyb-server
```

The [compose file](docs/docker-compose.yml) lists its settings. `mitts install` gives no `kyb` CLI
and no skill; add them with the installer in client mode or `bash skills/install.sh` from a
checkout (see [CLI](#cli), [The agent skill](#the-agent-skill) and
[Search quality](#search-quality)).

### From repository checkout

```bash
# build and run from source with Mitts (https://github.com/alex09x/mitts)
curl -fsSL https://mittsbuild.com/install.sh | sh
mitts run --release --bin kyb-server

# docker — data (git canon + index) lives in ./data
docker compose up -d

# remote private-network clients: bind one exact interface, never every NIC
KYB_PUBLISH_ADDR=10.0.0.10 docker compose up -d
```

<details>
<summary><b>Configuration</b> — env, all optional</summary>

| Variable | Default | Notes |
|---|---|---|
| `KYB_DATA` | `./kyb-data` | git canon directory |
| `KYB_INDEX` | `./index` | Tantivy cache (safe to delete) |
| `KYB_ADDR` | `127.0.0.1:9310` | where to listen; with `KYB_AUTH=off` anyone who can reach it can write, so an address other than loopback needs `KYB_AUTH` set |
| `KYB_AUTH` | `off` | `off` trusts the network, `compat` honours a token but does not ask for one (for rollout, on a trusted bind — it protects nothing), `required` refuses callers without one |
| `KYB_AUTH_FILE` | `./auth.json` (Docker: `/data/auth.json`) | the token book; keep it on persistent storage beside the data, never inside `kyb-data` |
| `KYB_WRITE_MODE` | `warn` | who must say whether a write is a new fact or a new version: `warn` nobody, the reply warns; `agents` calls of the MCP tool; `strict` everyone |
| `KYB_LESSON_WRITERS` | `write` | `admin`: only admin tokens write, change or retract lessons; the others propose drafts |
| `KYB_ANON` | *(unset)* | `read`: with `KYB_AUTH=required`, callers without a token may read (a public demo) |
| `KYB_PUBLISH_ADDR` | `127.0.0.1` | Docker Compose host interface; set one exact private IP for remote clients |
| `KYB_MODEL` | *(unset)* | dir with `model.onnx` + `tokenizer.json`; absent = lexical-only |
| `KYB_MULTILINGUAL_MODEL` | *(unset)* | dir with a second model that reads only the questions in other languages, see [Questions in other languages](#questions-in-other-languages) |
| `KYB_RERANKER` | *(unset)* | dir with a cross-encoder that reads the first 24 hits with the question, see [Reranking the first hits](#reranking-the-first-hits); needs `KYB_MODEL` |
| `KYB_FEATURES` | *(all)* | parts of the search to use, comma-separated: `strength`, `supersedes`, `unknown`, `codes`, `then`, `rerank`, `chains`, `plain`, `languages`. `none` searches the way 0.10.11 did. `/healthz` lists those that are on |
| `KYB_AUDIT` | `audit.jsonl` | JSONL request log |
| `TZ` | `UTC` (Docker Compose) | the server's time zone, e.g. `America/Los_Angeles`: whose "today" the deadline block uses for a caller that sends no `X-KYB-Today` (the CLI always sends its own) |

</details>

---

## CLI

`skills/kyb/bin/kyb` (installed to `~/.local/bin/kyb`; point it anywhere with `KYB_ADDR=host:port`):

```bash
kyb query "nats streams" [--tag infra] [--history] [--recent] [--kind incident] [--status open] [--service X]
kyb query "nats streams" --as-of 2026-08-01      # the base as it stood then: one version per key,
                                                 # the value that was current, not today's. The
                                                 # snapshot is chosen first and searched second: a
                                                 # superseded version never answers for its key,
                                                 # and knowledge deleted by then is absent
kyb query "" --changed-between 2026-08-01,2026-08-07   # what moved while you were away
kyb diff nats-streams [--from <rev>] [--to <rev>]      # what changed in it (defaults to the two newest)
kyb query "relay port" --superseded              # also the entries another one took the place of, marked
kyb query "relay port" --features none           # the search of 0.10.11, to compare; or name the parts to use

# The five above ask a server-version-dependent question, so the CLI checks
# /healthz first and refuses rather than let an older server answer a question
# about the past with today's data.  Plain queries are unaffected.
kyb tags                                    # which topics the base covers
kyb add --key nats-streams --title "..." --tags nats,infra <<< "body"    # upsert by key
kyb add --key nats-outage --title "..." --event-date 2026-08-01 <<< "body"  # the day it happened, not the day it is written
kyb add --create --key orders-timeout --title "..." <<< "body"   # refused if the base may hold this fact already; shows the entries
kyb add --update --base <sha> --key orders-timeout --title "..." <<< "body"  # refused if someone wrote it after you read it
kyb edit orders-timeout --base <sha> --old "30 s" --new "45 s"    # only the change; refused if the text is not there once
kyb edit orders-timeout --base <sha> --section Runbook --append "- drain first"   # at the end of the entry or of one part of it
kyb edit orders-timeout --base <sha> --edits changes.json         # several at once: all of them or none
kyb add --create --key sale-limit --title "..." --expires 3d <<< "body"      # leaves current answers in 3 days, stays in history
kyb add --create --key vendor-says --title "..." --origin untrusted <<< "body"  # a stranger's words: found marked, never a rule
kyb add --create --key relay-east --title "..." --supersedes relay-west@<sha> <<< "body"   # takes the place of that entry
kyb get nats-streams [--at <sha>]           # current or any historical version
kyb history nats-streams                    # the whole chain of changes
kyb export --out kyb.jsonl                  # every key as of one commit: active, archived and
                                            # retracted, one JSON line each, checked complete

kyb incident --template                     # print the report skeleton
kyb incident --key inc-2026-07-22-orders-api-oom --title "..." --service orders_api \
             --severity high [--hosts host-a] [--knowledge orders-api-architecture] \
             [--detection "check + healthy result"] \
             [--affected '[{"scope":"...","from":"...","to":"..."}]'] <<< "body"
kyb incidents [--status X] [--service X] [--open-followups] [--all]   # live by default, --all adds archived
kyb resolve inc-2026-07-22-orders-api-oom <<< "what fixed it"   # resolution is mandatory; closing archives

kyb task --key task-raise-log-retention --title "..." [--tags idea] \
         [--priority high] [--status in_progress] [--assignee agent-a] <<< "body"
kyb task --key task-swap-disk --title "..." --status blocked \
         --blocked-reason "waiting on the replacement disk" [--parent task-migrate-logs] <<< "body"
kyb task-status task-raise-log-retention --status in_progress --assignee agent-a   # partial: nothing resent
kyb task-status task-swap-disk --status blocked --blocked-reason "waiting on the disk"
kyb tasks [--status X] [--priority P] [--assignee A] [--parent K] [--open-followups] [--all]
kyb done task-raise-log-retention <<< "what came of it"         # or --status dropped + why

kyb task --key task-renew-api-cert --title "..." --due 2026-03-14 --hard [--remind-days 30] <<< "body"
kyb task --key task-answer-quote --title "..." --waits-on "the quote" --expected 2026-03-20 <<< "body"
kyb task-status task-renew-api-cert --due 2026-03-21    # move a deadline: a version, shown by kyb diff
kyb deadlines [--within 14d] [--overdue] [--hard] [--tag a,b] [--assignee A] [--json]
kyb brief [--tag a,b] [--service X] [--since 7d] [--limit N] [--json]   # what is live, as pointers
kyb brief --owner-says "KYB: local only"   # and what a limit in your instructions means here
kyb confident check "api: release patch vs minor after a fix" [--target api]   # before asking the owner
kyb confident ask --gist "..." [--options "a|b"] [--proposed a]   # when asking; prints the record id
kyb confident decided <id> --by owner --verdict choose_option [--quote "..."] [--ref <commit>]
kyb confident outcome <id> --result reverted --ref "PR #61"   # later, by anyone
# every read above prints overdue and nearly due tasks as a banner on stderr; --no-deadlines omits it
```

---

## The agent skill

`bash skills/install.sh` installs the CLI and hook helpers on PATH. It copies
[the skill](skills/kyb/SKILL.md) and its [reference guides](skills/kyb/references)
to each detected client in this table. A short section in the global instructions
points agents to the skill. The skill lists the tools and their required arguments.
Agents can open individual guides offline for examples and troubleshooting.
See [journal hooks](#journal-hooks-and-history) for user-level capture and project-specific Git integration.

| Agent | Skill path | Pointer |
|---|---|---|
| Claude Code | `~/.claude/skills/kyb` | `CLAUDE.md` |
| Codex | `~/.codex/skills/kyb` | `AGENTS.md` |
| Antigravity | `~/.gemini/config/skills/kyb` | `GEMINI.md` |
| Qwen Code | `~/.qwen/skills/kyb` (`$QWEN_HOME/skills/kyb` when set) | `QWEN.md` |

Idempotent: sections are delimited by markers and updated in place. The skill encodes the
governance that keeps a shared base alive — always query before adding, overwrite the same
key instead of inventing synonyms, only verified facts, English entries, file incidents when
something breaks and fold the lesson back into knowledge after resolving.

Alternatively, install the skill into any supported agent workspace using the open skills CLI:

```sh
npx skills add alex09x/kyb
```

---

## MCP

For **local sessions**, configure a stdio client to launch `kyb journal mcp` with
the repository as its working directory. It exposes five reads. Start with
`journal_recent` or `journal_search`, inspect a range with `journal_show`, trace a
line with `journal_why` or summarize a session with `journal_digest`. Its instructions
begin with what `AGENTS.md`, `CLAUDE.md` and the like say of KYB: the lines that name it and
those under a heading that does. So a limit such as "KYB is view only here" is seen before a write.

For **shared knowledge**, register the server's HTTP endpoint with your client.
Use `kyb_brief` for a workspace overview, `kyb_query` for an English search and
`kyb_get` to read the full entry. The [tool map](skills/kyb/SKILL.md#shared-mcp-tools)
lists all 24 shared tools, with arguments and examples.

```sh
claude mcp add --transport http kyb http://<host>:9310/mcp   # Claude Code
codex mcp add kyb --url http://<host>:9310/mcp              # Codex
agy mcp add -t http kyb http://<host>:9310/mcp              # Antigravity
gemini mcp add -t http kyb http://<host>:9310/mcp           # Gemini CLI
qwen mcp add -t http kyb http://<host>:9310/mcp             # Qwen Code
```

Cursor, Windsurf, VS Code and any other client that speaks MCP over HTTP take the same URL in
their own configuration file, in that client's schema (VS Code, for instance, lists it under
`servers` with `type: http`). That is the whole setup on the server side; attribution of writes
made over MCP depends on what the client sends. See [Attribution](#attribution-which-agent-wrote-what).
Refresh the tool list or reconnect after a server upgrade.

A tool call is replayed through the same router that serves the public API, so there is one
implementation of what `POST /knowledge` means, the audit log records MCP-driven writes like
any other write, and a route that changes changes here with it.

It is stateless: no sessions, no server-initiated stream, `GET` and `DELETE` answer `405` and
say so. Batches work. `?readonly=1` on the URL leaves 13 reads and drops the eleven write tools for that
registration, and so does a token that may only read. The URL is a guard rail for an agent, not a security boundary, since nothing stops a
caller from omitting it. The boundary is the token: `/mcp` passes the caller's
`Authorization` header to every tool call it replays, so a tool can do exactly what the same
token can do over REST.

`rm` and `reindex` are not exposed over MCP at all: retracting an entry and rebuilding the
index should not be something an agent reaches for mid-thought.

When authentication is off, anyone who can reach the shared endpoint can call its
write tools. Configure [access controls](#access-tokens-and-roles) before exposing it.

### It does not replace the CLI

A deploy script, an `ssh` one-liner on a fleet node, `cron` and a person at a terminal all
need the CLI, and MCP reaches none of them. Anything that cannot speak MCP uses `kyb`.

---

## Access: tokens and roles

Out of the box KYB asks nobody for anything (`KYB_AUTH=off`) and relies on the network it
listens on. To know who wrote what, and to let some callers only read, turn tokens on.

A server that listens on an address other hosts can reach (anything but loopback or
`localhost`) will not start with `KYB_AUTH` unset: choose `required`, or `off` to keep that
network open on purpose. The Docker image and the compose file set it, so containers start as
before; there the published port decides who can reach the server.

Tokens tell callers apart; they do not hide traffic. KYB itself speaks plain HTTP, and a
token sent over plain HTTP can be read and replayed by anyone who can watch the network. On a
network you trust against eavesdropping (loopback, a private LAN, a VPN) that is enough. To
serve anyone beyond it, put a TLS-terminating proxy in front and point clients at it with
`KYB_URL=https://kyb.example`.

With Docker Compose the three settings are passed through from `.env` (`KYB_AUTH`, `KYB_ANON`,
`KYB_AUTH_FILE`), and the book defaults to `/data/auth.json` - on the persistent volume, outside
the git canon (`data/` and `auth.json` are in `.gitignore`; the server refuses to start with a
book inside `KYB_DATA`). Issue tokens with `docker compose exec kyb kyb-server auth add ...`. The server
prints the mode in force when it starts (`kyb: auth required - 3 principals in ...`); check that
line, or `kyb whoami`, rather than assuming.

```bash
# on the server, next to the data (the book is the root of trust; it is not in git)
kyb-server auth add --id alex    --name "Alex"    --role admin
kyb-server auth add --id agent-a --name "Agent A" --role write --label build-box
kyb-server auth list                 # ids, roles, token ids — never tokens
kyb-server auth token  --id agent-a  # a second token: rotate with an overlap
kyb-server auth revoke --token t_1a2b3c4d      # or --id agent-a for the whole principal

# on each client
echo "$TOKEN" | kyb login            # checked against the server, then kept in ~/.config/kyb/token (0600)
kyb whoami
```

A token is 256 random bits, shown once; the book keeps its SHA-256. Changes to the book take
effect without a restart. Three roles, each including the one before:

| Role | May |
|---|---|
| `read` | search, read, history, diffs, relations |
| `write` | add and edit entries; file, resolve and archive incidents and tasks |
| `admin` | retract a knowledge entry (`kyb rm`), `reindex`, read the raw request log (`/api/audit`: client addresses and everyone's queries) |

The git commit a write produces is authored by the token's principal, so `kyb history` and the
Versions tab say who changed what. A commit made without a token (before tokens, or under
`off`/`compat`) names nobody. This is attribution, not proof: anyone with direct access to the
repository can write any author. Rolling out: start with `KYB_AUTH=compat` on the trusted bind,
give every agent a token, watch the `actor` field of the audit log until no `-` remains, then
switch to `required`. Never leave `compat` on an address reachable from outside: it lets a
caller through by leaving the token out. A public read-only demo is its own instance, with its
own synthetic data, started with `KYB_AUTH=required KYB_ANON=read`. The web UI asks for a token when the server does and hides what the
token's role would be refused.

## Attribution: which agent wrote what

Every write is committed with trailers (`Kyb-Agent`, `Kyb-Session`, `Kyb-Workspace`, `Kyb-Via`)
naming the agent, its session and the workspace it ran in, as far as the client could tell; the
history and activity endpoints return them as `by`, and the console shows them on each version.
The CLI reads them from the environment the agent runs it in; for the MCP endpoint a hook that the
installer registers for Claude Code and Qwen Code adds them to each call as `_ctx` (taken out of
the arguments before the API sees them), and
Antigravity's and Codex's own call metadata is read when there is no hook. Headers for any
client: `X-Kyb-Agent`, `X-Kyb-Session`, `X-Kyb-Workspace`, `X-Kyb-Via`. Workspaces are a
repository name and a path inside it, never an absolute path. Attribution is forensics, not
identity: it grants nothing (tokens do that) and `GET /whoami` echoes what a request claims.

## Workspace context push (`kyb context`)

`kyb brief` summarizes fleet-wide live state. For a short, bounded, **workspace-isolated**
context block scoped to the active project (with optional task-topic ranking, verification
status, explicit source keys, zero duplicates, and hard character budget):

```bash
kyb context --workspace /path/to/project --topic "deploy port" --limit 6 --max-chars 2400
```

- When `--workspace` is empty or undefined, zero project facts are returned (fail-closed isolation).
- Over MCP: `kyb_context`.
- **Automatic delivery at session start (opt-in):** run `bash skills/install.sh --enable-context-push`
  to register `~/.local/bin/kyb-context-hook` on `UserPromptSubmit` in Claude Code / Qwen Code
  (the disabled `SessionStart` hook is not restored). It injects context once per primary
  `session_id` using the first prompt as `topic`, skips subagents, and fails open when KYB is
  unreachable. Hermes Agent users get automatic per-turn recall via [plugins/hermes](plugins/hermes/README.md).
- **Promoting local notes to KYB:** distill verified, reusable facts into KYB via `kyb add` +
  `kyb verify --how "..."` and leave a short key pointer locally. Never upload private files,
  secrets, or raw conversations, and never bulk-migrate or delete local memory.

## Web UI and Control Room

`kyb-server` serves a zero-dependency, dark-mode web console at `http://<host>:9310/`, assembled
from `src/web/css` and `src/web/js` at compile time and driven end to end by a browser test in CI:

* **Queues, not boards**: incidents and tasks are attention queues — what needs a person now, with
  the reason in the row (blocked and why, open with no detection check, stale for how long).
* **Deadlines**: a strip under the header on every tab with what is late and nearly due, as the
  server's `deadlines` block lists it (late first); a "late or due soon" queue and a due column on
  Tasks; a by-date view with a 30-day ribbon; on a task card, how late it is with Move date and
  Done, or what a provisional date waits on; the due date, hard, the reminder window and the
  event in the task form. The console sends its own date as `X-KYB-Today`, like the CLI.
* **Versions**: an entry's own ledger — every version, newest first, with the whole of what it
  changed and, when the client supplied it, who wrote it (`by`: agent, session, workspace); any
  version readable as it was first written.
* **Ledger**: activity as a change ledger showing the whole change; each row names the author when
  tokens identify one, otherwise the agent and workspace when supplied, otherwise unknown.
* **Services and hosts**: for each service or host an incident names, what is open on it right
  now, the notes those incidents cite and the open tasks pointing at them. Every row says why it
  is listed.
* **Related entries**: each card lists what it refers to and what refers to it, taken only from
  typed fields (`knowledge`, `parent_task`) and internal links in the text (`[[key]]`,
  `[text](key)`). Shared tags are a filter, not a relation.
* **Knowledge explorer**: instant search, `#tag` filters, deep links, full Markdown rendering.
* **Tokens**: when the server asks for one, the console asks you and hides what your role cannot do.

---


## HTTP API

| Method | Path | What it does |
|---|---|---|
| `GET` | `/` | Web UI & Control Room (zero-dependency single-page application) |
| `GET` | `/api/audit` | `?limit=50` — recent operations from the JSONL audit log, newest first |
| `GET` | `/knowledge/{key}/diff` | `?from=<sha>&to=<sha>` — unified git diff between two revisions |
| `GET` | `/knowledge/{key}/related` | what the entry refers to and what refers to it, each with how (`knowledge`, `parent_task`, `link`) |
| `GET` | `/places` | services and hosts named by incidents, with open and total counts |
| `GET`, `POST` | `/lessons/drafts` | list proposals by workspace or submit an evidence-backed draft |
| `GET` | `/lessons/drafts/{key}` | fetch one proposal and the SHA needed for an update |
| `POST` | `/lessons/drafts/{key}/promote`, `/lessons/drafts/{key}/reject` | promote with owner approval and admin access, or record why the proposal was rejected |
| `GET`, `POST` | `/context/feedback` | list workspace feedback or record an outcome for a specific source revision |
| `GET` | `/impact` | `?service=<name>` or `?host=<name>` — incidents on it, the notes they cite, the open tasks pointing at them |
| `POST` | `/knowledge` | upsert by key. Body: `{key, title, body, tags?, refs?, supersedes?}` → `{key, sha, changed, action}`. Identical content = `changed:false`, no commit. `supersedes: ["old-key@sha"]` puts the entry in the place of others. A `409` with `supersedes_in_doubt` lists what speaks against it, and nothing is written; `supersedes_anyway: ["old-key"]` confirms |
| `POST` | `/knowledge/{key}/edit` | changes to parts of an entry, incident or task. Body: `{base, edits: [...], title?, tags?, refs?, event_date?, origin?}`, where an edit is `{old, new}`, `{append}` or `{section, new}`, and `section` also tells an `append` where to go → `{key, sha, changed, now, …}`: `now` shows the changed places, `old_value_still_in` the lines that still give a replaced value. All edits are made or none. A `409` says what moved since `base`, or which text is not there exactly once |
| `GET` | `/knowledge/{key}` | the entry (kind-specific fields included); archived incidents/tasks come back with `archived:true`; `?at=<sha>` returns a version from history |
| `GET` | `/knowledge/{key}/history` | `{key, versions:[{sha, committed_at, message, change}]}`, newest first |
| `POST` | `/incidents` | upsert a report; reply carries `unknown_knowledge` for dangling links and `hints` for missing structure. `status:resolved` requires `resolution` and archives |
| `GET` | `/incidents` | `?status=&service=&followups=open&all=true&limit=` — live reports by default, open first, freshest on top; `all=true`, an explicit `status=` or `followups=open` include archived ones |
| `POST` | `/incidents/{key}/resolve` | `{resolution, status?=resolved}` — flips status, records the outcome, stamps the timeline, archives on close |
| `POST` | `/tasks` | upsert a task: `{key, title, body, status?, priority?, blocked_reason?, assignee?, parent_task?, knowledge?, resolution?, tags?, refs?, due?, hard?, remind_days?, waits_on?, expected?}` (a deadline field left out keeps its stored value; `""`, `false` or `null` clears it); `status` is `open\|in_progress\|blocked\|done\|dropped`, `priority` is `""\|low\|medium\|high\|critical`, `blocked_reason` requires `status:blocked` (400 otherwise), `parent_task` must be `""` or another `task-` key and cannot create a cycle; the terminal statuses require `resolution` and archive |
| `GET` | `/tasks` | `?status=&priority=&assignee=&parent_task=&followups=open&all=true&limit=` — live tasks (`open`, `in_progress`, `blocked`) by default, freshest on top; same archive rules as `/incidents` |
| `POST` | `/tasks/{key}/transition` | partial update: `{status?, assignee?, parent_task?, blocked_reason?, due?, hard?, remind_days?, waits_on?, expected?}` — `status` is a **live** one (`open\|in_progress\|blocked`), and without it the task keeps its own; omitted fields keep their stored value, leaving `blocked` clears `blocked_reason`, and a terminal status is refused with a pointer to `/tasks/{key}/resolve` |
| `GET` | `/deadlines` | `?within=<days>&overdue=true&hard=true&tag=&assignee=` → `{today, count, deadlines:[{key, title, status, due, days_left, overdue, hard?, provisional?, waits_on?, bucket}]}` — every live task with a date, soonest first, `bucket` `overdue\|this_week\|later`. "Today" is the `X-KYB-Today: YYYY-MM-DD` header, or the server's date in its `TZ` |
| `GET` | `/brief` | `?tag=&service=&since=7d&limit=` → `{today, since, deadlines, incidents, work, retracted, changed}`, each section `{count, more, items}` of pointers (key, title, one fact; never a body). Incidents `open`/`mitigated` by severity; work `in_progress`, `blocked` and high/critical `open` tasks; retracted and changed knowledge within `since` (`7d`, `24h`, a date or an RFC3339 time), newest first, with `by`. `limit` (1-50) replaces the caps 5/5/7/5/5; `service` matches an incident's service or a tag |
| `GET` | `/confident/check` | `?gist=&target=&kind=&question=` → `{kind, matched_by, precedents, hazards, lint}`. `gist` is one English line; `kind` is derived from it when absent; records from the caller's own session younger than an hour are left out |
| `POST` | `/confident` | `{gist, target?, kind?, situation?, options?, proposed?, tradeoff?, checked?, unchecked?, question?}` → `{id, sha, check}` — opens a decision record |
| `POST` | `/confident/{id}/decided` | `{by: owner\|agent\|review, verdict, chosen?, quote?, ref?}`; a retry of the same answer commits nothing (`changed: false`) |
| `POST` | `/confident/{id}/outcome` | `{result: kept\|corrected\|reverted\|dropped, ref, why?}` — appended; `ref` is required |
| `POST` | `/confident/{id}/abandon` | `{why?}` — an open question nobody answered |
| `GET` | `/confident`, `/confident/{id}` | `?status=open\|decided\|abandoned&workspace=&limit=` → `{count, items}`; each record carries `stale` (open for over 48 hours) |
| `POST` | `/tasks/{key}/resolve` | `{resolution, status?=done}` — flips status, records the outcome; a non-`blocked` status clears `blocked_reason`; `done`/`dropped` archive |
| `GET` | `/search` | `?q=&tag=&limit=&sort=recent&history=&as_of=&changed_between=&semantic=&weak=&expired=&superseded=&steps=&features=&kind=&status=&service=&priority=&assignee=&parent_task=` → `{count, semantic, verdict, hits, …}`, ranked hits with full bodies; an empty `q` lists newest first. Beside the hits: `unknown` (names of the question that no entry has), `near` and `weak_left_out` (what `weak=false` took off the page), `then` (what the entries said at the time asked about), `chains` (entries the hits lead to), `steps` (with `steps=true`, statements that lead from one to the next), `codes`, `reranked`. The [search guide](skills/kyb/references/search.md) explains each |
| `GET` | `/export` | `?at=<rev>&after=<key>&limit=` → JSON lines: a `snapshot` line (the commit, `total`, `counts` per kind and state), one `entry` line per key in key order with `state` `active`\|`archived`\|`retracted` (a removed key as it was just before removal), an `end` line with `next_after` and `complete`. Pages that pass the same `at` read one commit, so writes made meanwhile change nothing; earlier versions stay in `/knowledge/{key}/history`. Needs the read role, like `/search` |
| `GET` | `/tags` | which topics the base covers, most used first |
| `DELETE` | `/knowledge/{key}` | knowledge: retract (drops from the default search); incident/task: archive (stays searchable) |
| `POST` | `/reindex` | full index rebuild from git |
| `GET` | `/healthz` | `{ok, entries, open_incidents, open_tasks, index_docs, vectors_pending, multilingual_vectors_pending, features, reranker, last_commit, version, capabilities}` — `vectors_pending` counts the entries still waiting for vectors after a start (null without a model), `multilingual_vectors_pending` does so for the second one; `open_tasks` counts every live status (`open`, `in_progress`, `blocked`); `features` lists the parts of the search that are on, `capabilities` what a client may ask for |

`GET /search`, `/knowledge/{key}`, `/tasks` and `/incidents` add a `deadlines` object to a
successful answer when an open task is late or inside its reminder window
(`{today, count, overdue, more, items:[...]}`, at most five items); `?deadlines=false` leaves
it off.

Every request except `/healthz` is appended to a JSONL audit log: timestamp, client ip,
method, path, query, status, duration.

---

## Search quality

`scripts/eval-search.sh` scores search on a base committed to this repository, so anyone can
rerun it. `eval/search/base.jsonl` holds 70 notes of an invented company, with deploy notes,
runbooks and hosts that are easy to confuse, and `eval/search/questions.tsv` holds 85
questions with the keys that answer them: 55 paraphrases that share few words with their
entry, 16 that name a rare term from it, and 14 that are an entry's key or whole title. The
script needs the model (`KYB_MODEL`, `./model` by default) and prints top-1 (the right entry
comes first) and recall@5 (it is among the first five).

0.11.0 puts hits in order by how strong each match is, where 0.10.11 joined two ranked lists by
place. A request with `features=none` is searched the way 0.10.11 did it, so one server can answer
your own questions both ways. The tables in this section describe the older order. They were
measured on the days they name, before 0.11.0.

Measured 2026-12-16 with the pinned bge-base-en-v1.5 int8, each cell top-1 / recall@5:

| search | paraphrase | keyword | exact | all 85 |
|---|:---:|:---:|:---:|:---:|
| lexical only (BM25) | 25 / 34 | 11 / 16 | 14 / 14 | 50 / 64 |
| vector only | 36 / 50 | 11 / 16 | 12 / 14 | 59 / 80 |
| fused, as shipped then | 35 / 51 | 12 / 16 | 14 / 14 | 61 / 81 |

A query equal to an entry's key or whole title puts that entry first. The rule protects against
a base where another entry repeats the key often enough to outscore it on words, and a test
covers that case.

The CI job that downloads the model runs the evaluation and fails when the shipped search
drops below 59 first or 78 in the top five.

`scripts/eval-search.sh --server ADDR QUESTIONS.tsv` asks your own questions, in the same TSV
format, of a running server and scores lexical against hybrid search. Numbers from one base
say little about another, so score your own before drawing conclusions about it.

bge-base-en-v1.5 ships in the Docker image (`MODEL_REPO` build arg to swap). Without a model on
disk the service degrades to lexical-only by design.

### Long entries

The model reads 512 tokens at a time, so an entry gets one vector for its first 1200 characters and
one for each paragraph after them, where short ones share a vector and long ones are cut at 900. An
entry ranks by its closest piece and appears once.

Measured 2026-12-21 on 150 long entries (whole chat sessions from the public LongMemEval-S set, half
of them over 13,000 characters) with 70 questions, each cell top-1 / recall@5:

| search | all 70 | 27 answered only past the first 1200 characters |
|---|:---:|:---:|
| lexical only | 55 / 67 | 20 / 26 |
| fused, one vector per entry (0.10.6 and before) | 43 / 58 | 8 / 16 |
| fused, a vector per piece | 56 / 67 | 20 / 25 |

A server that finds new or changed text at the start computes the missing vectors in the background,
20 to 35 ms per piece on a desktop CPU, and answers meanwhile with those it has. A write replies
within about half a second; the vectors of a very long entry follow in the background.

### Reranking the first hits

`KYB_RERANKER` names the directory of a cross-encoder. It reads the question together with the
title and about a hundred words of each of the first 24 hits, and reorders them. The pinned model
is [multilingual-reranker-small](https://huggingface.co/Horizon-Labs/multilingual-reranker-small)
(Apache-2.0, 268 MB):

```bash
scripts/reranker-model.sh "$HOME/kyb-reranker" --fetch   # checked against pinned SHA-256
KYB_RERANKER="$HOME/kyb-reranker" kyb-server             # beside KYB_MODEL
```

It runs inside the server, so no text leaves the machine, and the index stays the same. A search
takes many times as long with it, and the model stays in memory. For that reason it is off unless
you name a directory. When the model fails, or another search keeps it busy for two seconds, the
hits stay in the order they had.

### Questions in other languages

Entries are written in English, and the server refuses text in other scripts. Questions can come
in other languages if you give the server a multilingual model beside its main one:

```bash
scripts/multilingual-model.sh "$HOME/kyb-arctic" --fetch   # 311 MB, checked against pinned SHA-256
KYB_MULTILINGUAL_MODEL="$HOME/kyb-arctic" kyb-server       # beside KYB_MODEL
```

With Docker Compose, put the files under `./data/models/arctic` and set
`KYB_MULTILINGUAL_MODEL=/data/models/arctic` in `.env`.

This is Snowflake's
[arctic-embed-m-v2.0](https://huggingface.co/Snowflake/snowflake-arctic-embed-m-v2.0) (int8,
Apache-2.0). Granite R2, the journal's model, works here too and is three times smaller: point the
variable at a directory filled by `scripts/journal-model.sh`. The server recognises both by the
files' content and prepares queries the way each model expects.

Each question goes to one of the two models. The second one reads a question in another script or
with words of another language, and the main one reads everything else, so the reply to a question
in English is the same with and without it. A hit for a question in another language is not marked
`weak` for its distance in meaning: between languages that distance does not tell an answer from the
nearest entry of a base that has none. A server without such a model finds little for these questions.
Unless the words of the question lead to an entry, a name or a number for instance, its reply says that
the question should be asked again in English.

The first start with a second model computes its vectors in the background, and every write computes
them for the new text. The reply to a write does not wait for them. Both models stay in memory, so
check what the host has to spare before you add one. `/healthz` counts the entries that still wait
for the second model in `multilingual_vectors_pending`.

A multilingual model can also be the only one: name it in `KYB_MODEL`. Then it reads the questions in
English too, where it finds a little less. After a change of the main model the server computes all
vectors again in the background; the entries themselves do not change.

`eval/search/questions-languages.tsv` asks the same thirty questions in English and thirteen other
languages (Arabic, Chinese, French, German, Hindi, Italian, Japanese, Korean, Polish, Portuguese,
Russian, Spanish and Turkish) over 150 English entries. The table shows how often the right entry
was among the first five with each model as the only one, measured 2026-12-21, before 0.11.0:

| model | 85 English questions | 390 in other languages |
|---|:---:|:---:|
| bge-base-en-v1.5 (default) | 81 | 42 |
| Granite R2 97M | 72 | 256 |
| arctic-embed-m-v2.0 | 76 | 283 |

Turkish was the weakest language with Arctic, 13 of 30. The translations were written for this
test by a language model and no native speaker has checked them. CI runs the Arctic column and
fails when a language drops below its floor in `src/search_eval.rs`.

---

## Stack & tests

Rust: **axum** + **tantivy 0.22** + **git2** + **ort** (ONNX Runtime). A single write mutex
(Tantivy allows one `IndexWriter` and git commits are sequential anyway); reads are lock-free.

```bash
mitts test -c     # run each case in its own process
```

Builds and tests go through [Mitts](https://github.com/alex09x/mitts), in CI and in the Docker image.
CI builds the image and smoke-tests that the container starts and answers
`/healthz`, and runs the installer for real on clean Ubuntu (Docker) and macOS (Homebrew) runners.

---

## Citation

Cite the archived v0.10.11 release.

```bibtex
@misc{panasenko2026kyb,
  doi = {10.5281/zenodo.25543724},
  url = {https://zenodo.org/records/25543724},
  author = {Panasenko, Alexander},
  title = {KYB (Know Your Business): Git-backed knowledge base and incident tracker for AI agents},
  version = {0.10.11},
  publisher = {Zenodo},
  year = {2026}
}
```

- Alexander Panasenko. *KYB (Know Your Business): Git-backed knowledge base and incident tracker for AI agents* (v0.10.11). Zenodo. https://doi.org/10.5281/zenodo.25543724 ([concept DOI: 10.5281/zenodo.22850723](https://doi.org/10.5281/zenodo.22850723))

Slides: [*KYB: Shared Operational Memory for AI Agents*](https://zenodo.org/records/23911562) (12 slides, PDF, Zenodo).

---

## License

[MIT](LICENSE)
