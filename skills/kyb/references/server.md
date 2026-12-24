# Shared server and CLI

Follow the [shared access rules](../SKILL.md#shared-mcp-tools). Skip writes with read-only access.

## Administration and client setup

The CLI reads the server address from `KYB_HOST`, `KYB_ADDR` or
`~/.config/kyb/host`. The default port is 9310.

```bash
kyb rm <key>       # knowledge: retract a wrong entry. incident/task: archive it
                   # (resolve/done is the normal path, rm is the manual override)
kyb reindex        # full index rebuild from git (the service also does it on every start)
kyb health         # {"ok","entries","open_incidents","open_tasks","index_docs","last_commit"}
                   # open_tasks = open + in_progress + blocked (every task still in flight)
```

Register the shared HTTP endpoint using the command for your client.

    claude mcp add --transport http kyb http://<host>:9310/mcp
    codex mcp add kyb --url http://<host>:9310/mcp
    agy mcp add -t http kyb http://<host>:9310/mcp
    gemini mcp add -t http kyb http://<host>:9310/mcp
    qwen mcp add -t http kyb http://<host>:9310/mcp

Refresh the tool list after upgrading the server. Some HTTP and CLI operations
have no MCP equivalent. If access is restricted, respect that restriction on every
interface. For an authorized operation outside MCP, use the documented interface.

### Operations outside the shared MCP tool list

| Need | Interface |
|---|---|
| Inspect the current identity, role and auth mode | `kyb whoami` or `GET /whoami`. Manage the CLI credential with `kyb login` and `kyb logout`. |
| Inspect inbound and outbound links | `GET /knowledge/{key}/related`. Follow the recorded link type to the supporting entry. |
| Find affected services or hosts | `GET /places`, then `GET /impact?service=NAME` or `GET /impact?host=NAME`. Use the Services view in the console for interactive browsing. |
| Inspect recorded changes and requests | The activity ledger uses `GET /api/activity`. The request log is `GET /api/audit`. Keep both private. |
| Check verification without writing | `kyb verify KEY --status` or `GET /knowledge/{key}/verification`. Use `kyb_verify` only to record a check. |
| Export a whole snapshot | `kyb export --out FILE` uses `GET /export`, includes archived and retracted entries, and checks pagination. Use a private destination. |
| Maintain shared data | `kyb rm KEY` and `kyb reindex` are privileged. Neither is a journal command. |
| Manage lessons and open decisions | `kyb confident lessons`, `lint`, `retire`, `get` and `abandon` have no dedicated MCP tool. See [lessons and decisions](decisions.md). |

## Exit codes

The CLI reports outcomes through deterministic exit codes:
- `0` — Success.
- `1` — The server rejected the request (`4xx`), or the command line was malformed.
- `2` — Server error (`5xx`).
- `3` — The server could not be reached (connection refused, timeout, DNS failure).

## When something breaks

- If the shared service is unavailable, the HTTP commands report the failure.
  The local journal still works when the host binary is installed.
  Diagnose or restart the server through that deployment's own operator runbook; the public
  client never opens SSH or attempts remote repair.
- Index drifted from hand-edited canon files → `kyb reindex`.
- Inspect canon history through `kyb history <key>` and `kyb get <key> --at <sha>`; do not
  bypass the service by guessing a deployment's filesystem layout.
- Upgrade or restart only through that deployment's documented operator workflow. The public
  skill deliberately contains no host-specific remote commands or credential plumbing.
- The skill is installed from one source — `skills/install.sh` in the kyb repo. Edit there and
  reinstall; never patch the agents' copies by hand.

## Access tokens

A server may ask for a token (`kyb whoami` shows `"auth": "required"` or `"compat"`). The CLI
sends the one in `KYB_TOKEN`, else the one `kyb login` stored in `~/.config/kyb/token`:

```bash
echo "$TOKEN" | kyb login     # checked against the server before it is kept
kyb whoami                    # your id, name and role: read | write | admin
```

Your role is the most you may do, within your instructions and what the owner allows: `read` searches and reads, `write` also adds, edits, files
and closes, `admin` also retracts knowledge and reindexes. When the service identifies
a token holder, Git history can show that author. A `401` indicates missing or
invalid credentials. Never invent or borrow a token. A `403` names the role the
action needs. Never put a token into an entry, a command line, a log or a message. A server
behind TLS is addressed whole with `KYB_URL=https://...`.

## Who wrote it: attribution

When the caller supplies attribution, Git trailers can identify an agent, session,
workspace and source. Empty fields are omitted. A write without context can have
no `by` record. A synthetic example from `kyb history <key>` follows.

```json
{"sha": "…", "change": "modified", "by": {"agent": "claude", "session": "example-session-001", "workspace": "example/scripts", "via": "cli"}}
```

- `via: cli` — the `kyb` command walks up the process tree from its parent to find the
  nearest agent ancestor (the inner agent) and records that agent and its own session
  variable. When an agent runs inside another agent's terminal, the inner agent decides attribution,
  and any outer agent is noted in `X-Kyb-Nested-In`. If no agent ancestor is found, it falls back
  to environment variables (`CODEX_*`, `ANTIGRAVITY_*`, `QWEN_CODE_*`, `CLAUDE_*`, `PROD_PROVIDER`). The workspace
  comes from the git repository the command ran in (`<repo>/<path inside it>`), never an absolute path.
- `via: hook` — Claude Code and Qwen Code call the kyb MCP tools over HTTP, so a PreToolUse hook
  (`~/.local/bin/kyb-hook`, registered by the installer in each one's `settings.json`) adds the
  same three to each call. It changes only the call's input; whether the call may run stays with
  your permission policy.
  In Claude Code's auto permission mode the hook leaves the call unchanged, because auto mode
  refuses a call whose input a hook changed after its review. Recognized metadata
  can still identify the client. A tool-use ID alone cannot identify a session.
- `via: meta` — the MCP client's own call metadata named the conversation (Antigravity, Codex).
- `via: headers` — a client that sent `X-Kyb-Agent` / `X-Kyb-Session` / `X-Kyb-Workspace` with its
  MCP requests. The first source naming an agent wins, in order of hook, metadata
  and then headers. A missing session can come from a source naming that same agent
  or no agent. Workspace takes the first available value. `via` reports the agent's
  source, without a separate source for each field.
- `kyb whoami` shows what a write from here would be attributed to. Override with `KYB_AGENT`,
  `KYB_SESSION`, `KYB_WORKSPACE` when the environment is not yours (a script acting for an agent,
  or an agent started from inside another agent's shell, which inherits the outer one's markers).

Treat `by` as caller-supplied context. It grants no permissions. Git `author`
identifies how a change was attributed and does not imply a cryptographic signature.
