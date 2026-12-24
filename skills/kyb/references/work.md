# Incidents, tasks and deadlines

Follow the [shared access rules](../SKILL.md#shared-mcp-tools). Skip writes with read-only access.

## Incident reports

An incident is an operational event, not a fact: *X broke, here is the effect, how to live
with it, how it ended.* Same mechanics, own kind, tied to the knowledge entries it concerns.

**File one** when something broke or degraded and it cost you (or will cost the next agent)
time. **Before infra work**, triage: `kyb incidents` + `kyb tasks` — an open incident on the
service you are about to touch changes what you do.

A report is a **control panel, not a story**: everything the next agent should be able to DO,
in executable form. `kyb incident --template` prints the skeleton; a bare report is accepted
but the reply lists `hints` for the missing parts — empty `hints` = structurally complete.

```bash
kyb incident --key inc-2026-07-22-orders-api-oom --title "orders_api OOM-killed every ~2h on host-a" \
        --service orders_api --hosts host-a --severity high \
        --detection "docker inspect orders_api --format '{{.RestartCount}}' growing; healthy = stable" \
        --affected '[{"scope":"orders-writes","from":"2026-07-22T06:00:00Z","to":"2026-07-22T09:30:00Z"}]' \
        --knowledge orders-api-architecture,host-a-services <<'EOF'
Symptom: client writes stall every ~2h, container restarts on its own.
Impact: write buffer grows and flushes late during each restart window.
Root cause (suspected, not verified): leak in the batch flush path.
Cure / runbook:
  1. docker restart orders_api          # SAFE — agent may do this alone
  2. verify: detection returns healthy
  3. raise memory limit in compose      # APPROVAL — only with a human
Follow-ups:
- [ ] find the leak in the write buffer flush path
EOF
```

| Field | Meaning |
|---|---|
| `--key` | `inc-<yyyy-mm-dd>-<slug>`; the `inc-` prefix is enforced in both directions |
| `--service` | required; what broke — exact filter + searchable |
| `--severity` | required: `low` `medium` `high` `critical` |
| `--status` | `open` (default) → `mitigated` → `resolved` |
| `--hosts` | where it runs/broke |
| `--knowledge` | related knowledge keys; dangling links allowed, reported back as `unknown_knowledge` |
| `--detection` | **the most actionable field**: command/query + expected healthy result — "is it still happening?" in 30 s |
| `--affected` | machine-readable poisoned windows `[{scope,from,to}]` UTC — consumers exclude them programmatically |
| `--started`/`--detected` | RFC3339; `detected_at` defaults to filing time, `mitigated_at`/`resolved_at` stamped by the server |

Body sections — each answers "what can the next agent DO": **Symptom** (verbatim, the search
anchor) · **Impact** · **Root cause** with confidence `verified|suspected|unknown` ·
**Cure/runbook** as numbered steps marked `SAFE` (agent alone) or `APPROVAL` (human required) ·
**Actions log** (action + its verification) · **Follow-ups** as `- [ ]` checkboxes (the server
counts open ones). Same rules as knowledge: canonical language, verified facts, no secrets.

**Updating** a part, such as the root cause or a line of the actions log, is
[`kyb edit`](entries.md#write-and-update). The same `kyb incident` with the same key replaces all
of it (server-stamped timeline fields are inherited): give the version you read with `--base`, or
a change made since is lost. The whole timeline stays in `kyb history <key>`.

### Lifecycle: open → mitigated → resolved

```bash
kyb incidents                     # LIVE reports (open + mitigated), freshest on top
kyb incidents --all               # + archived (resolved), at the bottom
kyb incidents --status resolved   # an explicit status looks into the archive by itself
kyb incidents --open-followups    # loose ends worth picking up, archived included
kyb resolve inc-2026-07-22-orders-api-oom <<< "Raised the limit to 2G; fixed the flush leak."
kyb resolve inc-2026-07-22-orders-api-oom --status mitigated --resolution "Hourly restart cron while the fix bakes."
```

`kyb resolve` flips the status and records **how it ended**; everything else stays as stored.
**Closing requires a resolution** — "it just went away" teaches nobody anything — and
**archives the report** (see [data model](entries.md#data-model)). Closing over unfinished `- [ ]` succeeds with a warning — finish
or reassign them. Amend a closed report with another `kyb resolve`; re-filing the same key or
parking it with `--status mitigated` reopens it.

**After resolving, fold the durable lesson back into knowledge** (`kyb get` →
`kyb edit`): knowledge is *what is true now*, an incident is *what happened*.

Incidents show up in plain `kyb query` (hits carry `kind`/`status`/`resolution`); narrow with
`--kind incident [--status open] [--service X]`. **Resolutions are searchable** — "how did we
fix this last time" is one query away. `kyb health` reports `open_incidents`.

## Tasks and ideas

A task is a short actionable note — "do X", "look into Y", an idea worth keeping — with
the same close-with-an-outcome discipline and none of the ceremony (no service, severity or
detection). Keys start with `task-`, no date; an idea is a task tagged `idea`.

```bash
kyb task --key task-raise-log-retention --title "Raise container log retention to 72h" \
         --tags observability --priority high [--knowledge web-app-architecture] <<'EOF'
Short retention loses evidence during incidents.
- [ ] measure current log volume first
EOF

kyb task-status task-raise-log-retention --status in_progress --assignee agent-a   # picked it up
kyb task-status task-swap-disk --status blocked --blocked-reason "waiting on the replacement disk"

kyb tasks                          # LIVE tasks (open + in_progress + blocked), freshest on top
kyb tasks --priority critical      # exact rank filter
kyb tasks --status blocked         # what is stuck, and on what
kyb tasks --assignee agent-a       # what one owner is holding
kyb tasks --parent task-migrate-logs   # the children of one task
kyb tasks --all                    # + archived (done/dropped), at the bottom
kyb tasks --open-followups         # loose ends inside tasks, archived included
kyb done task-raise-log-retention <<< "Raised to 72h with a 2G disk budget."
kyb done task-try-foo --status dropped <<< "Obsolete after the rewrite."
```

### Agent workflow — mandatory

A shared task list only works if it says who is doing what **right now**. Whenever you touch a
task from this base:

| Moment | Do exactly this |
|---|---|
| **You pick a task up** | `kyb task-status <key> --status in_progress --assignee <your label>` — *before* you start, so no second agent picks up the same work |
| **You get stuck** | `kyb task-status <key> --status blocked --blocked-reason "<what it waits on>"` |
| **You get unstuck** | `kyb task-status <key> --status in_progress` — the stale reason clears itself |
| **You hand it back** | `kyb task-status <key> --status open --assignee ""` |
| **You finish it** | `kyb done <key> <<< "what came of it"` — **never** `task-status`: closing demands an outcome |
| **You split work off** | file the child with `--parent <parent-key>`, so the tree shows what belongs to what |

`kyb task-status` is a **partial** update: it sends the status and nothing else. Title, body,
tags, priority, `--knowledge` links and refs stay exactly as stored — you never have to fetch,
re-paraphrase or resend the task you are claiming (which is how bodies get silently truncated).
To change its text, tick off a step for example, use [`kyb edit`](entries.md#write-and-update).

**The assignee label**: short, stable and reused across sessions (`agent-a`, `codex-cli`,
`ops-rotation`, or your organization's ordinary responsible-person/team label). It must answer
"who owns this work?" without embedding an email, host name, ephemeral session id, filesystem
path or other sensitive identifier. The base is shared and version-controlled forever;
secret-looking values are rejected (400).

**Every update is git-versioned.** A re-assignment overwrites nothing: `kyb history <key>` lists
every version and `kyb get <key> --at <sha>` replays the entry as it stood at that commit — who
held it, in which status, with which reason. "Who had this before me, and where did they stop"
is always answerable.

**Lifecycle `open → in_progress → blocked → done | dropped`.** Only `done` and `dropped` are
terminal: they **require a resolution** — what came of it, or why it was dropped ("dropped:
obsolete" is knowledge too) — and archive the task (see [data model](entries.md#data-model)); the server stamps `resolved_at`.
`in_progress` and `blocked` are work in flight: no resolution, no archive, still listed and
still counted by `kyb health` (`open_tasks` = all three live statuses).

| Field | Meaning |
|---|---|
| `--priority` | optional rank: `low` `medium` `high` `critical`. Empty = unranked, and it stays unranked — nothing infers one. Exact filter: `kyb tasks --priority high` (the HTTP API takes the same `?priority=` on `/search`). |
| `--blocked-reason` | optional: what the task waits on. **Only with `--status blocked`** — setting it on any other status is rejected (400), and moving off `blocked` clears it, so a task never advertises a block it is no longer in. |
| `--assignee` | optional: who holds it now — a short public label (≤80 chars, single line, no secrets). Empty = unclaimed, and it stays unclaimed; nothing infers an owner. Exact filter: `kyb tasks --assignee agent-a` (`?assignee=` on `/tasks` and `/search`). |
| `--parent` | optional: the `task-` key this one hangs under; empty = top-level. Must be a valid `task-` key and cannot create a parent cycle (400). A parent that does not exist **yet** is allowed — a child may be filed first — and comes back as `unknown_parent` in the reply. Exact filter: `kyb tasks --parent <key>`. |

The same `kyb task` with the same key replaces all of the task: give the version you read with
`--base`, and resend `--priority`, `--assignee`, `--knowledge` and `--refs`, or they are wiped.
Tags and the deadline fields below are kept when left out. The answer names what a rewrite dropped.
Moving a task between live statuses is `kyb task-status`, which resends nothing.
Follow-ups from a resolved incident that deserve their own life → file them as tasks linked
via `--knowledge`.

### Deadlines

A date written into a title as prose ("renew before 03/14") can be neither sorted nor noticed.
Give the task a due date and the server surfaces it on its own — in **every** read answer.

```bash
kyb task --key task-renew-api-cert --title "Renew the api.example.com certificate" \
         --due 2026-03-14 --hard [--remind-days 30] <<< "Expires on the 14th."
kyb task-status task-renew-api-cert --due 2026-03-21      # move it: a new version, `kyb diff` shows it
kyb task --key task-answer-quote --title "Answer the vendor's quote" \
         --waits-on "the vendor's quote arrives" --expected 2026-03-20 <<< "Within 10 business days."
kyb task-status task-answer-quote --due 2026-03-24 --expected ""   # the quote came: the real date

kyb deadlines                      # open tasks with a date: OVERDUE / THIS WEEK / LATER
kyb deadlines --within 14d         # due within 14 days (late ones always count)
kyb deadlines --overdue | --hard | --tag tls | --assignee agent-a | --json
```

| Field | Meaning |
|---|---|
| `--due` | `YYYY-MM-DD`, or a date-time with its zone (`2026-03-14T17:00:00-07:00`). A bare date is due on that day **on the caller's calendar**; a date-time counts by its own day the same way, and is also late once its instant has passed. A time without a zone is rejected. `""` clears it. |
| `--hard` / `--no-hard` | a miss has consequences outside the team: an expiry, a contractual or regulatory date, a third party's cut-off. Hard deadlines come first and are surfaced earlier. |
| `--remind-days N` | how many days ahead it starts being surfaced. Default 14, or 30 for a hard deadline; `""` returns it to the default. |
| `--waits-on` + `--expected` | the real date depends on an event. `expected` is a provisional date, reminded on (and marked provisional) until you set `--due`. |

Deadline fields belong to tasks only. **A flag left out keeps what the task already says** —
on `kyb task` too — so rewriting a task to fix its body never drops its due date; pass the flag
with `""` to clear it. `kyb task-status --due ...` needs no `--status`: the task keeps its own.

**The block in every answer.** `query`, `get`, `tasks` and `incidents` — over the CLI, HTTP and
MCP alike — carry a `deadlines` object when an open task is late or inside its reminder window:
`today`, `count`, `overdue`, `more`, and up to 5 `items` (key, title, due, `days_left` — negative
is late — `overdue`, `hard`, `provisional`, `waits_on`). The late ones always come first (hard
before soft, the latest first), then what is coming (hard before soft, the nearest first), so the
cap never hides a late task behind a distant one; a query with `--tag` puts that area first
within each part. Nothing late or near = no block at all. The CLI
prints it as a short banner on **stderr**, so stdout stays the server's JSON:

```
kyb deadlines, today 2026-03-16: 1 overdue, 1 due soon
  2d late    HARD task-renew-api-cert  Renew the api.example.com certificate  (due 2026-03-14)
  in 4d      task-answer-quote  Answer the vendor's quote  (expected 2026-03-20, waits on the vendor's quote arrives)
```

Flag relevant deadlines to the owner. Only act within your assigned scope. `--no-deadlines` on any
read leaves it off (scripts, bulk reads); over HTTP that is `?deadlines=false`, over MCP
`"deadlines": false`. Closing the task removes it from every deadline answer at once.

**Whose "today".** The CLI sends the date of the machine it runs on (`X-KYB-Today`; `KYB_TODAY`
overrides it). A caller that sends none — an MCP client, a script — gets the server's date in
its own time zone (`TZ` in the server's environment).
