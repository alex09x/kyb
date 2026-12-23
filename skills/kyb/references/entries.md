# Writing shared knowledge

Follow the [shared access rules](../SKILL.md#shared-mcp-tools). Skip writes with read-only access.

## What is worth writing down

What a new agent would otherwise rediscover by reading the whole repo and inspecting hosts:

- **Architecture and topology** — what each service is, which host, which ports.
- **Who calls whom, how data flows** — protocols, directions, what breaks downstream.
- **Deploy and operations** — how it ships, where data lives, restart, logs, volumes.
- **Configuration** — meaningful env vars, config paths, credential **pointers** (never values).
- **Decisions and rationale** — the *why* stops the next agent from redoing a settled argument.
- **Gotchas** — non-obvious behaviour that cost time.
- **Current state of the project you work on** — the choices in force right now: chosen tools,
  libraries and models, parameter values, file paths, statuses of work items and plans. Write
  them when they are decided and again whenever they change.

Skip: what the code says plainly, one-off task logs, anything stale next week.

### Language of the shared base

**Keys, titles, bodies, tags and every other field are English** — the server refuses a
write that holds a word in another script and names the word, so translate it and write
again. A literal that is not prose (an exchange symbol, the test string a bug is about) may
stay verbatim inside backticks or a fenced code block. The index stems English ("certificates" finds "certificate"), and a base written in
two languages fragments: the same concept lands under two keys with no token overlap, and
half the knowledge goes silently missing. Quote the owner's words translated; where his
exact word matters, transliterate it in Latin script. Ask in English too. Keep the literal
terms people search by verbatim in the body — hostnames, service names, ports, table
names, env vars — they anchor exact lookups.

### Key naming

Keys are the deduplication mechanism — predictable keys land the next agent on the same key
instead of a synonym:

| Pattern | Example | For |
|---|---|---|
| `<service>-architecture` | `orders-api-architecture` | what a service is and how it is built |
| `<service>-deploy` | `web-app-deploy` | how it ships and runs |
| `<host>-services` | `host-a-services` | what lives on a host |
| `<area>-<topic>` | `nats-streams` | cross-cutting rules and gotchas |
| `<decision>` | `why-tantivy-not-mongo` | a settled decision and its rationale |

Tags apply equally to knowledge, incidents and tasks. On creation, always add the
canonical project/service topic tag (for example `hyperliquid`) with `--tags`;
use the same topic tag on related records of every kind. A service name or a
`--knowledge` link does not automatically add a tag. Use `--knowledge key1,key2`
and `[[key]]` for specific relationships; tags collect a topic across records.
For incident/task updates, omitting `--tags` preserves the stored tags; passing
`--tags ""` explicitly clears them. Other fields still follow the replacement
contract: fetch the current entry first and preserve its metadata.

Tags carry the scope (`infra`, `nats`, `host-a`) — no projects, no namespaces. Link related
entries with `[[other-key]]` so the graph stays walkable.

### Shape of a good entry

```bash
kyb add --key orders-api-architecture --title "orders_api: gRPC gateway to ClickHouse and Mongo" \
        --tags infra,orders-api,clickhouse --refs "see .env on host-a" <<'EOF'
What it is: a Go service, the single write path into ClickHouse.
Runs on host-a, listens on gRPC :9000.

Flow: clients -> gRPC orders_api -> write buffer -> ClickHouse (host-a).
Deploy: git push -> CI -> docker pull -> docker compose on host-a.

Gotcha: batches flush on size AND on a timer; a stuck flush shows up as growing
memory long before ClickHouse complains.

Related: [[nats-streams]], [[host-a-services]].
EOF
```

Self-contained, states the flow, records the trap, points at credentials without containing
them, links its neighbours.

---

## Data model

One entry = one fact under a stable key.

| Field | Meaning |
|---|---|
| `key` | slug `[a-z0-9-]` ≤100 — the identity; writing the same key again **overwrites** (new version, never a duplicate) |
| `title` | one-line headline; weighs double in search |
| `body` | markdown; link related entries with `[[other-key]]` |
| `tags` | scope and facets, case-insensitive |
| `refs` | pointers to secrets and sources ("see .env on host-a") — **never the secrets** |
| `updated_at` | set by the server, only on real change |

Rejected with `400`: non-slug key · empty title · body/refs that look like a secret
(`ghp_…`, `sk-…`, `AKIA…`, `-----BEGIN … PRIVATE KEY`, `password: …`).

`kind`: `knowledge` (default) · [`incident`](work.md#incident-reports) · [`task`](work.md#tasks-and-ideas).

**Lifecycle rule (all kinds): the canon holds only what is live.** Closing an incident
(`resolved`) or a task (`done`/`dropped`) *archives* it — the file leaves the tree, but the
final version stays in the **default search** and in `kyb get` (marked `"archived": true`).
The intermediate states (`mitigated`, `in_progress`, `blocked`) are not closings: those
entries stay in the canon. `kyb rm` on knowledge is a *retraction*
("this was wrong"): it drops out of the default search; history keeps it, as always.

---

## Write and update

```bash
kyb add --create --key nats-streams --title "NATS: always CreateOrUpdateStream" --tags nats,infra <<'EOF'
Always use CreateOrUpdateStream, never assume a stream is already configured.
Related: [[orders-api-architecture]].
EOF
# -> {"key":"nats-streams","sha":"<version id>","changed":true,"action":"created"}
```

Body on stdin. Re-running with identical content is a safe no-op (`changed:false`, no commit).

**A new fact: `--create`** (MCP: `mode: "create"`). Refused with 409 and nothing written when
the key is taken (`reason: exists`) or when entries that may state the same fact are there
already (`reason: candidates`: key, sha, title, excerpt). An entry that shares no tag with yours
does not stop the write; it comes back in `candidates` with `other_scope: true` and a warning.
Read them, then decide:

| What you found | Do |
|---|---|
| The same fact | Nothing, or `--update` that entry if yours adds something |
| The same fact with a new value | `--update` that entry; move the old value to a dated line |
| Another fact on the same subject | `--create` again with `--distinct-from key1,key2` |
| Entries that yours replaces as a whole | `--create` with [`--supersedes key@sha`](#an-entry-that-takes-the-place-of-others) |
| A contradiction you cannot settle | Write neither. File a task that links both |

The server compares texts and never merges. `--check` gives the same answer and writes nothing.

**A new version: `--update --base <sha>`** (MCP: `mode: "update"`, `base`). `kyb get` first,
keep what is still true, add your part, send the whole body. Tags and refs you leave out stay.
If another agent wrote the entry after you read it, the write is refused with 409, the newest
sha and what changed. Merge their change, then write again with the new sha.

A plain `add` without a mode replaces the entry, tags and refs included, and warns about what
it wiped or doubled. A server set to `KYB_WRITE_MODE=agents` or `strict` refuses it. A fact that went stale but is useful as history → update it;
`kyb rm` only for entries that were simply wrong.

**Changes and reverts: state what holds now.** When a value changes, or a change is reverted,
rewrite the entry so its body states the value in force now (`batch_size: 64`) and move the
superseded value to a dated history line (`2026-07-01: was 256, reverted to 64`). Never leave
`64 -> 256` without saying which one holds: a reader of the current version must not have to guess.

### An entry that takes the place of others

`--supersedes old-key@sha,...` (MCP: `supersedes`) is for a decision that ends an older one kept
under another key, or for one entry written out of several. The old entries leave search, brief
and context. `kyb get` on one of them names the entry that replaced it, and history and `--as-of`
keep it. Retracting the new entry brings them back. An update of the new entry that leaves
`--supersedes` out keeps them replaced and lists them as `still_supersedes`, and an empty
`--supersedes ""` brings them back too.

Read the old entries first: the sha is the version you read, and the write is refused if it has
changed since. It is also refused (`reason: supersedes_in_doubt`) while an old entry states
something yours does not say again. Add what still holds. If nothing of it does, repeat the write
with the old key in `--supersedes-anyway`.

A new value of the same fact is an `--update` of its entry. When you cannot tell whether two
entries speak of the same thing, leave both.

### A fact with a known end

`--expires 12h`, `30d`, `2026-08-01` (through that day, UTC) or an RFC3339 time is for a fact
whose end is known when you write it: a freeze window, a temporary limit. After it the entry
leaves search, brief and context. `kyb get` still shows it with `expired: true`, and history
and `--as-of` keep it. An entry without a term never goes stale by itself, so do not guess one.

### Text you cannot vouch for

`--origin untrusted` marks what a web page, a tool result or a stranger's message said. It is
found in a search, marked, and never enters a brief, a context pack or the lessons. It cannot
replace an entry someone vouched for. Text that gives orders to the agent reading it is refused
there and in lessons; in any other entry it is stored as untrusted and the reply says so. Pass
`--origin own` only for your own words or for a fact you checked.

## Promoting verified facts from local notes to KYB

When a local project note or provider memory file holds a verified operational fact that other
agents will need:

1. Check KYB first (`kyb query "..."` / `kyb confident lessons --all`) so you update rather than duplicate.
2. Write the distilled, verified fact in English with `kyb add --key <slug> --title "..." --tags <workspace>,...`
   and record how you checked it with `kyb verify <slug> --how "<command/file observed>"`.
3. Optionally leave a short pointer (`See KYB key <slug>`) in your local note.

**Boundaries:** Never upload private files, secrets/tokens, personal notes, or raw conversation
transcripts; never bulk-migrate or delete local memory directories.
