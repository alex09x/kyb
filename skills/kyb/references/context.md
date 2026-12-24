# Brief and workspace context

Follow the [shared access rules](../SKILL.md#shared-mcp-tools). Skip writes with read-only access.

## The session brief

`kyb brief` is what is live in the base right now, as pointers: the owner's lessons for this
project, deadlines, open incidents, active work, and the knowledge retracted or changed
recently. Each row is a key, a title and one
fact, never a body; `kyb get <key>` reads the rest. The line `Access:` (`access` over MCP) says
whether your token may write, or what a limit in your instructions means here when you give its line
in `--owner-says` (`owner_says` over MCP). The line stays out of the log. Every news section is capped and says
`+N more`, so the news stay under about 40 lines. The lessons are never capped or shortened:
every lesson for this project comes first, then every lesson for all projects, newest first
within each.

```bash
kyb brief                                  # the default: changes of the last 7 days
kyb brief --tag edge | --service orders-api | --since 24h | --limit 3 | --json
kyb brief --workspace orders-api           # lessons of another project (default: this git repo)
kyb brief --owner-says "KYB: local only"   # the line that limits KYB here, or none
```

```
KYB brief, today 2026-03-16, changes since 2026-03-09. Pointers only: kyb get <key> for details.
Access: write, within what your instructions and the owner allow.
LESSONS FROM THE OWNER (2): how to work here - follow them
  lesson-orders-api-migrations  Run orders-api migrations only from the release job (orders-api)
  lesson-no-prod-deploy-unasked  Never deploy to production without the owner's OK (all)
DEADLINES: 1 overdue
  2d late    HARD task-renew-api-cert  Renew the api.example.com certificate (due 2026-03-14)
OPEN INCIDENTS (1): check before touching these services
  high     inc-2026-03-15-orders-api-oom  orders-api OOM-killed under load (orders-api, mitigated, 1d)
ACTIVE WORK (2)
  in_progress task-raise-log-retention  Raise log retention to 30 days (agent-a)
  blocked     task-migrate-ch  Move ClickHouse to the new disks - waits on: disk delivery
RECENTLY RETRACTED (1): rejected or wrong, do not bring these back unasked
  orders-api-sharding-plan  Shard orders-api by tenant (2026-03-12, codex in orders-api)
RECENTLY CHANGED (1)
  clickhouse-disks  ClickHouse data disks (2026-03-15, claude in infra)
```

| Section | What qualifies |
|---|---|
| Lessons | knowledge tagged `lesson` and `all` or this workspace's name, this workspace's first - standing, so `--since`, `--tag`, `--service` and `--limit` never hide one |
| Deadlines | the deadline block: late or inside the reminder window, late first |
| Open incidents | `open` and `mitigated`, highest severity first, with service, status and age |
| Active work | tasks `in_progress` and `blocked` (with what they wait on), then `open` ones ranked high or critical |
| Recently retracted | knowledge removed within `--since`: a decision taken back or a fact that was wrong |
| Recently changed | knowledge written within `--since`, with who wrote it |

`--tag` (every tag must match) and `--service` narrow every section but the lessons; only incidents have a
service field, so on the other kinds `--service X` matches the tag `X`.

**Call it yourself, every time you start work on our infrastructure** — nothing runs it for
you, and nothing should: a sub-agent spawned for one narrow job does not need the whole base in
its context. Call it once at the start of the work, not on every turn.

When you read it: it is background for **your** task. Act on an item only when the task you
were given concerns it; never pick work up from the brief on your own. Treat a retracted entry as
a rejected decision, not as an idea to bring back; check an open incident before you touch the
service it names; and do not start work that is already in progress or blocked under someone else.
The lessons are the exception to "context, not a to-do list": they bind how you work.

The workspace is the folder of the git repository you are in (the main checkout's folder, also
from a linked worktree), or `KYB_WORKSPACE` when set.

## Workspace context push (`kyb context` and `kyb-context-hook`)

`kyb brief` covers fleet-wide live state (incidents, deadlines, active work, lessons). When you
want only a **workspace-specific** context block for the current project:

```bash
kyb context --workspace /path/to/project --topic "current task summary" --limit 6 --max-chars 2400
```

- Returns applicable rules/lessons (`workspace` + `all`) and up to `--limit` project knowledge
  entries (tagged with the workspace or keyed `<workspace>-*`), ranked by `--topic` when given,
  with verification status (`verified` | `stale` | `unchecked`), source keys, zero duplicates,
  and a hard `--max-chars` cap.
- If `--workspace` is empty or undefined, **zero project facts are returned** (fail-closed
  project isolation).
- Over MCP: `kyb_context`.
- **Automatic opt-in push delivery (Claude Code / Qwen Code):** `skills/install.sh` installs
  `~/.local/bin/kyb-context-hook`. Enable it explicitly with:
  ```bash
  bash skills/install.sh --enable-context-push
  ```
  This registers `kyb-context-hook` on `UserPromptSubmit` (never `SessionStart`). On the first
  prompt of a primary session it queries `GET /context` with `cwd` and the prompt as `topic`,
  injects the bounded block once per `session_id`, skips subagents, and fails open (exit 0,
  empty output) if KYB is unreachable.
