# KYB Memory Provider for Hermes Agent

Connects [Hermes Agent](https://github.com/NousResearch/hermes-agent) directly to a [KYB (Know Your Business)](https://github.com/alex09x/kyb) server over HTTP using Python's standard library.

- **Tested with:** KYB `0.4.1`, Hermes Agent `v1.0.4`
- **Dependencies:** None (Python standard library only, no subprocesses)
- **License:** MIT

## Quick start

1. Run a KYB server (see [kybmemory.com](https://kybmemory.com), tested with `0.4.1`):
   ```bash
   # macOS (Apple Silicon)
   brew install alex09x/apps/kyb && brew services start kyb
   # or Docker
   curl -fsSLO https://kybmemory.com/docker-compose.yml
   KYB_UID=$(id -u) KYB_GID=$(id -g) docker compose up -d
   ```
2. Install and enable the plugin in Hermes directly from GitHub:
   ```bash
   hermes plugins install alex09x/kyb/plugins/hermes --enable
   hermes memory setup
   ```
   Once listed in the official Hermes plugin catalog, it can also be installed by name:
   ```bash
   hermes plugins install kyb --enable
   ```
   Or set `memory.provider: kyb` in `$HERMES_HOME/config.yaml` and configure `$HERMES_HOME/kyb/config.json`:
   ```json
   {
     "url": "http://127.0.0.1:9310",
     "shared": false
   }
   ```
3. If your KYB server requires authentication (`KYB_AUTH=required`), set `KYB_TOKEN` through `hermes memory setup` (stored in Hermes's profile `.env` and read via `agent.secret_scope.get_secret`).

## Profile isolation vs. shared store

- **Isolated by default (`"shared": false`):** Each Hermes profile gets a deterministic tag (`hermes-profile-<sha256(hermes_home)[:12]>`) and key prefix. Two profiles pointing at the same KYB server do not see each other's memories.
- **Explicit shared opt-in (`"shared": true`):** Set `"shared": true` (and optionally `"scope_tag": "my-team"`) in `$HERMES_HOME/kyb/config.json` to share KYB entries across profiles or with other KYB clients.

## Tools

- `kyb_search` — hybrid lexical + semantic search over KYB entries (scoped to the active profile unless `shared: true`).
- `kyb_get` — fetch a single entry by key (enforces profile scope when isolated).
- `kyb_remember` — explicitly save or update a durable fact, decision, or note (English text; updating an existing key appends a new git version).

No destructive tools (`delete`, `reindex`) or token-management tools are exposed.

## Configuration reference (`$HERMES_HOME/kyb/config.json`)

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `url` | string | `http://127.0.0.1:9310` | KYB server base URL (`http://` or `https://`, no embedded credentials). |
| `shared` | boolean | `false` | Share the KYB store across profiles instead of isolating each profile. |
| `scope_tag` | string | `""` | Optional explicit tag when `shared: true`. |
| `timeout_seconds` | number | `3.0` | HTTP timeout in seconds (`0.5`–`30.0`). |
| `prefetch_enabled` | boolean | `true` | Recall matching KYB notes before each non-trivial turn. |
| `prefetch_limit` | integer | `5` | Maximum recalled entries per turn (`1`–`20`). |

## Disclosure

- **Network:** Sends HTTP/HTTPS requests only to the configured KYB server `url` (default `http://127.0.0.1:9310`). No third-party endpoints, no telemetry, no self-updater.
- **No automatic transcript upload:** `sync_turn` is a no-op; conversations are never automatically sent to KYB. Writes happen only when `kyb_remember` is called explicitly. Non-trivial user prompts are sent as search queries to `GET /search` when `prefetch_enabled` is `true`.
- **Model context:** Recalled KYB snippets are injected into the turn context (`<kyb-memory>`) and therefore sent to the active LLM provider.
- **Credentials:** Optional `KYB_TOKEN` is read exclusively through `agent.secret_scope.get_secret("KYB_TOKEN")`. The plugin never reads `.env`, `~/.config/kyb/*`, or any other credential file directly.
- **Local storage:** Stores non-secret settings in `$HERMES_HOME/kyb/config.json` only. No subprocesses or background daemons are spawned; background prefetch uses Hermes's `spawn_context_thread`.
- **Failure mode:** When the KYB server is unreachable or returns an error, `prefetch` returns empty context and tool calls return structured JSON errors without crashing the session.
