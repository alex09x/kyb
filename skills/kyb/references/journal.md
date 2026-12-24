# Local journal setup and recovery

Use [local reads](../SKILL.md#local-project-history) to answer questions. The agent
installer configures global hooks for new events when a compatible host binary is
available. Reload your client. Start local MCP in the checkout. Never import past
conversations unless explicitly requested. Keep sessions private.

The five local MCP tools read history. They cannot record a turn. Hooks and search
share a local embedding process over a Unix socket. The hook saves the returned
vectors in SQLite. If embedding times out, the Git event survives and a background
worker retries. A successful hook alone does not prove index readiness.

The instructions of `kyb journal mcp` begin with what the project file says of KYB: the paragraphs
and list items that name it, or stand under a heading or an item that does, in `AGENTS.md`,
`CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, `GEMINI.md` and `QWEN.md` of the checkout, up
to 1,000 characters. Code, comments, the installer's section and known forms of secrets are left
out. The lines are quoted and not judged. They are read when the client starts the server, from
the folder it starts it in. A client that names its folder only later finds them in the
description of `journal_search`. When that is another folder than the one the server was started
in, the description also says that the lines quoted in the instructions do not hold there.

## Replay a recorded event

Only on explicit request, run `kyb journal hook codex UserPromptSubmit --at 1735689600 < event.json`
in the intended checkout. Use the original hook payload with its `cwd` set to that
checkout and keep the session ID. Replay prompts, `PostToolUse` results and `Stop`
replies in order. Each invocation writes an event. Pass Unix seconds, never milliseconds.
Live hooks use the system clock. Replay preserves the event time, while search and
garbage collection still use today's clock. Keep replay separate from live capture.

After the last hook exits, run `kyb journal wait --timeout 60` in that checkout.
This CLI command updates the local index across branches. It can start the local
model. Check for a successful exit, `ready: true` and `pending: 0`. Compare
`events` with the expected count in a fresh repository. For complete vector
coverage also require `skipped: 0`. The timeout is in seconds. A missing model
or a failed wait means you cannot assume semantic search is complete.

## Capture and import

- In a trusted checkout, `kyb journal install` detects supported clients and installs
  Git and project hooks. To select one, use e.g. `kyb journal install --agent codex`.
  Supported names are `claude`, `codex`, `qwen`, `antigravity`, `pi`, `muse`, `opencode`,
  `cursor` and `copilot`. Selecting hook targets does not limit transcript import.
  Leave existing hooks in place when installation reports a conflict. Read the client's
  trust prompts. Installation attempts to register local MCP for Claude Code. Other
  clients may need a stdio entry that runs `kyb journal mcp` in this repository.
- `kyb journal clients` retries client setup. `kyb journal history` imports available
  Claude Code and Codex transcripts again. `kyb journal import` writes JSON lines
  from stdin. These commands have side effects. None is a read-only MCP tool.

## Search and recovery

- Filter by `file:`, `agent:`, `type:`, `session:` or `after:`. Only expand to
  other branches when the request covers them. Use `scope:all` inside the search
  query or `all: true` on the show, why and digest tools.
- `kyb journal search --events --limit 10 "retry agent:codex"` returns event snippets.
  The default turn view returns up to five turns, or up to eight if requested.
  A search result includes `session`, `turn_events` and excerpts. For example, given
  `turn_events: [10, 18]`, call `journal_show` with the same `session`, `start: 10`
  and `end: 18`. Bounds are inclusive. If `journal_why` or `journal_digest` returns
  an `error` field, report that limitation instead of inventing a reason.
  `after:7d` uses a rolling window. `after:2026-01-01` starts at midnight UTC.
  `show` of several events shortens long tool data and marks the event `clipped`, around the
  words of your last search where the text has them. Read one event alone, with the same start
  and end, to see up to 40,000 characters of it, or pass `full: true` (`--full`). A partial
  answer is not a complete transcript. Check timestamps and branches when two runs disagree.
  Among matching edits, a patch replacing earlier text in the same file and
  session can rank first. Quote an exact phrase to look for the earlier wording.
- A new checkout can be empty while history imports. During a model switch or
  index rebuild, semantic results can be incomplete. Try literal identifiers too.
  The journal stores events in Git and indexes them in SQLite. `kyb journal rebuild`
  rebuilds the local index. `kyb journal gc` packs the store and removes vectors for
  old events (90 days by default). These maintenance commands modify local state.
  Do not use shared `kyb reindex` to repair a local checkout.
