# Configuration reference

> **Status:** Active — operator reference (2026-06-07)  
> **Audience:** Power users, self-hosters, contributors  
> **Related:** [cookbook/install-and-self-host.md](cookbook/install-and-self-host.md), [mcp-gateway-setup.md](mcp-gateway-setup.md), [architecture/ROADMAP.md](../architecture/ROADMAP.md)

non-devs configure Medousa through the **app wizard and Settings**. This document lists **every environment override** the engine and app honor today. When a setting moves into the UI, it stays here for automation and CI.

**Check effective config:** `medousa doctor` (runtime health + paths). A dedicated `doctor --config` summary is planned ([ROADMAP.md](../architecture/ROADMAP.md)).

---

## Config files (preferred over env when possible)

| File | Purpose |
|------|---------|
| `~/.local/share/medousa/tui_defaults.json` | Provider, model, routing, tool policy, **work card retention** (shared with TUI + Home) |
| `~/.local/share/medousa/product_config.json` | Channels, runtime worker capacity, and product policy |
| `~/.config/medousa/capabilities.toml` | Capability bindings, web search prefs |
| `~/.config/medousa/mcp-gateway.toml` | MCP server launch config |
| `~/.config/medousa/manuscripts/` | Specialty YAML |
| `~/.local/share/medousa/secrets/` | API keys (preferred over raw env in production) |

Data dir override (wired): set `MEDOUSA_DATA_DIR` to an absolute path, or write that path as a single line to `{default_data_dir}/medousa/data_dir` (bootstrap redirect). Optional: `MEDOUSA_CONFIG_DIR` for `{config_dir}/medousa` overrides.

---

## LLM & providers (genai)

Medousa resolves LLM settings in order: **saved defaults → env → built-in defaults**.

| Variable | Purpose | Default / notes |
|----------|---------|-----------------|
| `MEDOUSA_LLM_PROVIDER` | Active provider id | From `tui_defaults.json` |
| `MEDOUSA_LLM_MODEL` | Model id | From defaults |
| `MEDOUSA_LLM_BASE_URL` | Generic API base | Provider-specific if unset |
| `MEDOUSA_<PROVIDER>_API_KEY` | Provider API key | e.g. `MEDOUSA_OPENAI_API_KEY` |
| `MEDOUSA_<PROVIDER>_BASE_URL` | Provider endpoint | e.g. `MEDOUSA_DEEPSEEK_BASE_URL` |
| `STASIS_LLM_PROVIDER` | Legacy alias | Same as `MEDOUSA_*` |
| `STASIS_LLM_MODEL` | Legacy alias | |
| `STASIS_LLM_BASE_URL` | Legacy alias | |
| `STASIS_<PROVIDER>_API_KEY` | Legacy alias | e.g. `STASIS_DEEPSEEK_API_KEY` |
| `STASIS_<PROVIDER>_BASE_URL` | Legacy alias | |
| `OLLAMA_HOST` | Ollama host | Default `http://127.0.0.1:11434` |
| `MEDOUSA_OLLAMA_BASE_URL` | Ollama OpenAI-compat base | |
| `STASIS_OLLAMA_BASE_URL` | Legacy alias | |

**Local embedded brain:**

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_LOCAL_ENGINE_BIND` | Inference engine listen | `127.0.0.1:7421` |
| `MEDOUSA_LOCAL_ENGINE_BASE_URL` | Client URL for `medousa-local` | `http://127.0.0.1:7421/v1` |
| `MEDOUSA_LOCAL_ENGINE_CPU` | Force CPU-only inference | unset |
| `MEDOUSA_LOCAL_ALLOW_UNESTIMATED` | Developer-only escape hatch for direct-repo benchmarks without catalog resource metadata; bypasses pre-load estimation, not critical-pressure termination | unset / off |
| `HF_TOKEN` | Hugging Face downloads (Gemma catalog) | unset |

25+ providers are supported via [rust-genai](https://github.com/jeremychone/rust-genai). The Home wizard currently surfaces OpenAI, Anthropic, Google, and Ollama only — see [ROADMAP.md](../architecture/ROADMAP.md).

---

## Engine & clients

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_DAEMON_URL` | Engine base URL for clients | `http://127.0.0.1:7419` |
| `STASIS_DAEMON_URL` | Legacy alias | |
| `MEDOUSA_DAEMON_PUBLIC_URL` | Advertised URL for SSE/stream during non-loopback development; does not secure the daemon | Auto with `--public` |
| `MEDOUSA_ALLOWED_HOSTS` | Additional exact daemon `Host` names/IP literals, comma-separated; ports and URLs are rejected | Listener address, loopback names, and detected LAN IPv4 |
| `MEDOUSA_BROWSER_ORIGINS` | Additional exact browser origins, comma-separated; wildcards, `null`, paths, query strings, and fragments are rejected | Medousa Tauri/dev origins only |
| `MEDOUSA_DEV_HOST` | Dev Vite host → daemon URL hint | unset |
| `MEDOUSA_MEDOUSA_DAEMON_BIN` | Explicit path to `medousa_daemon` | Tauri sidecar or PATH |
| `MEDOUSA_PROJECT_ROOT` | Vault / project root override | unset |
| `MEDOUSA_SYSTEM_ONE_MODE` | Turn-perception rollout mode: `shadow`, `active`, or `disabled` | `shadow`; records typed recommendations without changing execution |
| `MEDOUSA_SYSTEM_ONE_EVALUATION` | Local System 1 comparison-record collection; set `disabled`, `off`, `false`, or `0` to opt out | enabled; bounded classifier inputs and weak heuristic labels append to `{data_dir}/system_one/evaluations.jsonl` |
| `MEDOUSA_SYSTEM_ONE_ENGINE` | System 1 decision engine: `host` or `laya`; Laya failures fall back to the host engine and then the existing heuristic | `host` |
| `MEDOUSA_LAYA_BASE_URL` | Base URL for a local `laya-serve` process or compatible Laya Studio endpoint; `/v1/systemone` is appended when absent | `http://127.0.0.1:8000` |
| `MEDOUSA_LAYA_API_KEY` | Optional bearer token for the configured Laya endpoint | unset |
| `MEDOUSA_LAYA_MODEL` | Laya model selector sent with typed decision requests; use a Medousa-tuned checkpoint only after calibration | `english` |
| `MEDOUSA_LAYA_TIMEOUT_MS` | Laya request timeout in milliseconds, clamped to 100–10,000 | `2000` |
| `MEDOUSA_LAYA_SERVE_BIN` | Explicit path to a packaged local `laya-serve` binary | sibling, `{dataDir}/bin`, then PATH |
| `MEDOUSA_LAYA_MANAGED` | Let Medousa supervise installed Laya on loopback; disable with `0`, `false`, `off`, or `no` | enabled when `laya-serve` is installed |

Laya remains perception, not authority: the adapter uses the typed `choice` response and calibrated `answer_confidence`, ignores Laya's action recommendation, and leaves admission, permissions, and tool policy with Medousa. Installing **Laya System One** from Settings → Packages starts the English checkpoint on `127.0.0.1:7422` with shadow mode; an explicitly configured endpoint remains supported. Keep `MEDOUSA_SYSTEM_ONE_MODE=shadow` while calibrating a checkpoint for Medousa's labels. The generic `typed-decisions` checkpoint targets unrelated workflows and is not the default.

The same Laya endpoint answers the Locus memory reflex (`cognition_memory_query action=memory.reflex` and `workflow.stasis.memory.reflex`). Medousa posts that catalog to `/v1/systemone` and passes the body through. When the engine is `host`, or the forward pass fails, the offline heuristic decides. A supplied `system1_response` is applied as-is. The reflex does not read or write memory.

There is no `no_auth` or loopback bypass setting. Except for constant liveness,
an active pairing ceremony, and scoped preview URLs, daemon routes require a
named local-app or paired bearer. First-party native clients load their own
credential from an owner-only file under the daemon's data directory.

Provider API keys, OAuth tokens, messaging service credentials, and MCP server
bearers keep their OS Keychain/keyring storage. First-party local credentials,
pairing session tokens, the MCP gateway's local policy token, and the SurrealDB
password use private files instead. On Unix, the directories are mode `0700`
and secret files are mode `0600`. Existing local credentials with private
mirrors keep their tokens. At daemon startup, local tokens stored only in
Keychain are reissued into files with the same credential ID and a newer
generation, which native clients reload automatically. This requires no
Keychain unlock. The local MCP policy token is likewise provisioned directly into a file.
Existing pairing and database credentials are
imported once without changing their value; that import can require access
to the old item. Later reads, writes, rotations, and deletions use files.
Legacy Keychain copies are not deleted during routine background operations.

The daemon authenticates its internal HTTP/WebSocket calls with a fresh
process-owned credential held in memory. Opening or polling a Coder shell
does not retrieve a CLI credential from Keychain. External HTTP clients still
require their own bearer. On Linux hosts without an activatable Secret Service,
external service credentials retain the existing private-file fallback.

**Tauri app (desktop dev):**

| Variable | Purpose |
|----------|---------|
| `MEDOUSA_DAEMON_URL` | Default at desktop launch |
| `MEDOUSA_MEDOUSA_DAEMON_BIN` | Sidecar missing → PATH fallback |

**Channel adapter binaries:**

| Variable | Purpose |
|----------|---------|
| `MEDOUSA_MEDOUSA_TELEGRAM_BIN` | Explicit telegram adapter path |
| `MEDOUSA_MEDOUSA_DISCORD_BIN` | Discord |
| `MEDOUSA_MEDOUSA_SLACK_BIN` | Slack |

---

## Storage (Surreal / Stasis)

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_SURREALKV_PATH` | Local SurrealKV database directory | `runtime.surrealkv` under the workshop data directory |
| `MEDOUSA_KEEP_FILE_STORES` | Set to `1` to keep existing file-backed chats, catalog, artifacts and integrations when switching the scheduler to local SurrealKV | unset |
| `STASIS_SURREALKV_PATH` | Legacy alias | |
| `MEDOUSA_SURREAL_ENDPOINT` | Remote Surreal endpoint | file backend default |
| `STASIS_SURREAL_ENDPOINT` | Legacy alias | |

---

## MCP gateway

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_MCP_GATEWAY_URL` | Gateway base URL | `http://127.0.0.1:7420` |
| `MEDOUSA_MCP_GATEWAY_TOKEN` | Daemon → gateway auth | open if unset |
| `MEDOUSA_MCP_GATEWAY_ADMIN_TOKEN` | Admin API auth | open if unset |
| `MEDOUSA_MCP_POLICY_TOKEN` | Gateway → daemon policy | optional override; local daemon creates a credential in its secret store when unset |
| `MEDOUSA_MCP_TURN_TOKEN_SECRET` | Turn-scoped invoke HMAC | open if unset |

Config file: `~/.config/medousa/mcp-gateway.toml` — see [mcp-gateway-setup.md](mcp-gateway-setup.md).

---

## Capabilities & web search

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_WEB_SEARCH_PROVIDER` | Override `[web_search].preferred_provider` | from `capabilities.toml` |

File: `~/.config/medousa/capabilities.toml` — bindings for grapheme ops and MCP tools.

---

## Turn loop & execution

The daemon worker pool is configured in `product_config.json`. Shares are preferred,
work-conserving lanes: an idle lane may consume another queue, then returns to its
preferred queue after the borrowed job completes.

```json
{
  "runtime": {
    "workers": {
      "max_in_flight": 8,
      "agents": 2,
      "scheduled": 2,
      "delivery": 1,
      "maintenance": 1
    }
  }
}
```

The four shares may total less than `max_in_flight` (the remainder is flexible),
but may not exceed it. Existing `default` queue jobs are consumed by the scheduled
lane; new delegated agent work uses the `agents` queue. These values are available
in **Settings → Runtime Controls → Worker capacity**; restart the engine after saving.

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_TURN_HOST_BUS` | Host bus tool profile | runtime default |
| `MEDOUSA_HOST_BUS_MAX_TOOL_ROUNDS` | Host round ceiling | policy default |
| `MEDOUSA_TOOL_ROUND_LIMIT_ENABLED` | Enforce configured tool-round ceilings (`1`, `true`, `yes`, or `on`); disabled by default. Cancellation, deadlines, stuck-text detection, and the repeated-tool-error lock remain active. | `false` |
| `MEDOUSA_TURN_BUDGET_OPERATOR_GATE` | Require operator approve for budget extend | `0` / off |
| `MEDOUSA_PARALLEL_TOOL_CALLS_ENABLED` | Parallel tool invocations | policy default |
| `MEDOUSA_ALLOW_MUTATING_PARALLEL` | Parallel mutating tools | policy default |
| `MEDOUSA_LANE_SAFETY_BLOCK_RECURRING_ON_INTERACTIVE` | Block recurring jobs on chat lane | `false` |

---

## Grapheme & memory

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_GRAPHEME_COMPACTION_TRIGGER_BYTES` | Grapheme payload compaction threshold | runtime default |
| `MEDOUSA_GRAPHEME_COMPACTION_INLINE_NOTICE` | Inline notice when compacting | runtime default |
| `MEDOUSA_MEMORY_INGEST_PROFILE` | Memory ingest profile | unset |
| `MEDOUSA_IDENTITY_USER_TIMEZONE` | User timezone for ambient context | `TZ` or UTC |

**Locus graph (daemon startup):**

| Variable | Purpose |
|----------|---------|
| `MEDOUSA_SKIP_LOCUS_INIT_ON_DAEMON` | Skip Locus schema init (large DB) |
| `MEDOUSA_FORCE_LOCUS_INIT_ON_DAEMON` | Force init even if tables exist |
| `MEDOUSA_SURREAL_STEP_TIMEOUT_SECS` | Per-step Surreal startup timeout (default 30) |
| `LOCUS_MCP_PARSE_PROFILE` | Locus MCP parse profile |

---

## Pairing & LAN (mobile)

| Variable | Purpose |
|----------|---------|
| `MEDOUSA_PEER_NAME` | mDNS / pairing display name |
| `MEDOUSA_MDNS_DISABLE` | Disable Bonjour advertise |
| `MEDOUSA_PAIRING_DISABLE` | Disable pairing endpoints |
| `MEDOUSA_PAIRING_ADVERTISE` | Force mDNS when not `--public` |
| `MEDOUSA_PAIRING_DISABLE_TLS` | Dev only — plaintext pairing |

`--public` binds the complete daemon router, but protected routes require
local-app or paired credentials exactly as they do on loopback. Pair initiation
and verification are the only
anonymous ceremony routes; invite generation, status, codes, and Iroh tickets
remain authenticated. Host and browser-origin checks are exact. Prefer Iroh and
do not expose port 7419 directly to the internet; use a trusted LAN for compact
invites. See [Mobile & LAN](cookbook/mobile-and-lan.md) and [hardening
H01](../architecture/hardening/README.md).

Historical design context:
[first-run-and-lan-pairing-plan.md](../architecture/archive/first-run-and-lan-pairing-plan.md).

---

## Channels & delivery

| Variable | Purpose |
|----------|---------|
| `MEDOUSA_TELEGRAM_BOT_TOKEN` | Telegram bot token (also `TELOXIDE_TOKEN`) |
| `MEDOUSA_TELEGRAM_TOKEN` | Alias |
| `MEDOUSA_TELEGRAM_HEARTBEAT_NUDGES_ENABLED` | Heartbeat nudges |
| `MEDOUSA_TELEGRAM_HEARTBEAT_CHAT_IDS` | Chat IDs for nudges |
| `MEDOUSA_DISCORD_COMMAND_PREFIX` | Discord prefix |
| `MEDOUSA_DISCORD_HEARTBEAT_*` | Discord heartbeat |
| `MEDOUSA_SLACK_HEARTBEAT_*` | Slack heartbeat |
| `MEDOUSA_DELIVER_WEBHOOK_TOKEN` | Internal deliver webhook auth |
| `MEDOUSA_WHATSAPP_DELIVER_URL` | WhatsApp deliver endpoint |
| `MEDOUSA_WHATSAPP_DELIVER_BIND` | WhatsApp deliver bind |

Channel tokens belong in `product_config.json` for the Home app flow; env vars remain for headless adapters.

---

## Heartbeat & dashboard (daemon)

| Variable | Purpose |
|----------|---------|
| `MEDOUSA_HEARTBEAT_WEBHOOK_URL` | Outbound heartbeat webhook |
| `MEDOUSA_HEARTBEAT_JSONL` | JSONL heartbeat log path |
| `MEDOUSA_HEARTBEAT_AGENT_TURN_ENABLED` | Agent turn on heartbeat |
| `MEDOUSA_HEARTBEAT_MIN_SIGNIFICANCE` | Min score to notify |
| `MEDOUSA_HEARTBEAT_*_WEIGHT` | Scoring weights |
| `MEDOUSA_HEARTBEAT_MIN_NOTIFY_INTERVAL_SECS` | Notify throttle |
| `MEDOUSA_HEARTBEAT_QUIET_START_HOUR_UTC` | Quiet hours |
| `MEDOUSA_HEARTBEAT_QUIET_END_HOUR_UTC` | Quiet hours |
| `MEDOUSA_DASHBOARD_ACTION_BEARER_TOKEN` | Dashboard actions |
| `MEDOUSA_DASHBOARD_ACTION_REQUIRED_ROLE` | RBAC role |
| `MEDOUSA_DASHBOARD_ACTION_ROLE_CLAIM_HEADER` | Role claim header |

---

## Workspace retention

Controls when terminal work cards disappear from the board and when archived ask jobs / turn workers are purged from disk.

| Source | Key | Default | Range |
|--------|-----|---------|-------|
| `tui_defaults.json` | `work_card_hide_after_hours` | `24` | 1–168 |
| `tui_defaults.json` | `work_card_wipe_after_days` | `7` | 1–90 |
| Env override | `MEDOUSA_WORK_CARD_HIDE_AFTER_HOURS` | — | 1–168 |
| Env override | `MEDOUSA_WORK_CARD_WIPE_AFTER_DAYS` | — | 1–90 |

**Hide** applies to terminal done, failed, stopped, and cancelled cards in workspace projections. **Wipe** applies to archived rows in `workspace/ask_jobs.json` and `workspace/turn_workers.json`.

Home Settings → Rhythm writes these fields to `tui_defaults.json` on Mac desktop. Mobile reads live values from `GET /v1/runtime/defaults` after connecting to the daemon.

---

## OpenShell & observability

| Variable | Purpose |
|----------|---------|
| `OPENSHELL_GATEWAY` | OpenShell gateway name |
| `MEDOUSA_LOG` | Tracing filter (default `medousa=info,stasis=warn` when unset; takes precedence over `RUST_LOG` when set) |
| `RUST_LOG` | Fallback tracing filter when `MEDOUSA_LOG` unset |
| `MEDOUSA_LOG_ROTATE_MAX_BYTES` | Per-file byte limit (default 50 MiB; invalid/zero values use the default) |
| `MEDOUSA_LOG_ROTATE_MAX_BACKUPS` | Retained rotated log files (default 3, clamped to 1–10) |
| `MEDOUSA_DEAD_LETTER_CAP` | Max concurrently retained dead-letter jobs |
| `MEDOUSA_OTEL_ENABLED` | Enable OTLP export (`true`/`1`) — requires daemon built with `otel-export` feature |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | OpenTelemetry export endpoint |
| `OTEL_SERVICE_NAME` | Service name |
| `STASIS_OTEL_SERVICE_NAME` | Legacy alias |

On macOS/Linux, when **both stdout and stderr** are redirected to
`{dataDir}/logs/daemon.log`, the daemon takes over those descriptors before
starting its runtime. A single writer bounds tracing, raw stderr warnings, and
inherited child output, rotating through `daemon.log.1` … `.3` by default.
The default steady-state budget is 200 MiB (one active file plus three backups).
A single long line may span files. Foreground terminals, unrelated files,
service-manager journals, and Windows output are not captured by this mechanism.
Heartbeat JSONL continues using the same policy through its separate sink.

When the daemon starts against an oversized legacy log, it preserves only the
last configured per-file limit as `.1`, then releases the oversized inode's
blocks. Recovery needs space for that bounded tail before discarding old data.
Install the rebuilt daemon and **stop the old process before starting it**;
restarting an old binary does not acquire this fix, and concurrent daemons
must not share this output file. To retain more history, copy it elsewhere
before restart. Do not rename a running daemon's log as a cleanup strategy:
open descriptors can keep writing into the renamed inode.

Rotation settings must be in the daemon process environment at launch (capture
runs before the daemon loads configuration overlays). Normal shutdown drains
pending output; forced termination can lose output still buffered in memory.

---

## Forge / Coder (H06)

These are compile-time caps in `medousa-forge::execution` and
`medousa-forge::observation`. There is no shared queued-byte budget;
`MEDOUSA_FORGE_QUEUED_BYTE_BUDGET` is no longer used. Per-command data limits
and the command-count cap bound retained-data estimates without rejecting
unrelated jobs because one command reserves its output capture allowance.

| Cap | Starting value |
|-----|----------------|
| Queued / admitted Forge commands | 64 (hard reject when full) |
| Blocking workers | 8 (wait inside the 64-command queue) |
| Network Git processes | 2 (wait inside the queue) |
| Observation jobs | 2 (wait inside the queue) |
| Work-environment jobs | 4 (wait inside the queue) |
| Per-command metadata / store / capture | 256 KiB / 1 MiB / 8 MiB (reject when estimate exceeds class budget; no under-reserve) |
| Git stdout+stderr capture | 8 MiB combined; truncated output is incomplete; excess bytes are drained |
| Compaction trigger / buffer | 1,000 events or 8 MiB |
| Owner handles / projection bytes / idle TTL | 10,000 / 64 MiB / 15 minutes |
| Repository lanes | 1,024, idle TTL 15 minutes (exclusive lane waits; idle lanes evict) |
| Observation cache | 10,000 path digests, 64 MiB, 10 minute TTL |
| Resume untracked hash | 100k entries / 1 GiB per file / 4 GiB / 30s |
| Ordinary observation | 5s / 512 MiB |
| Coder checkpoint snapshot | 512 KiB after one serialize |
| Network Git deadline | 120s (`supervise_git`; timeout kills process tree) |
| P04 / P05 harness size | `MEDOUSA_P04_EVENTS`, `MEDOUSA_P05_FILES` |

Queue-full (global admit slots) returns HTTP `503` / `overloaded`.
Class and repository-lane contention waits under the global cap. Per-operation
data limits apply to retained application data, not subprocess memory or
repository size. Do not add a
setting that falls back to inline blocking on a Tokio worker.

---

## Daemon resource limits

| Variable / behavior | Purpose |
|---------------------|---------|
| `MEDOUSA_DAEMON_MAX_CONCURRENCY` | Global HTTP concurrency cap (tower `GlobalConcurrencyLimitLayer`) |
| `RLIMIT_NOFILE` at startup | Daemon attempts to raise soft FD limit when OS permits (common macOS default 256 is insufficient for many SSE clients) — not env-configurable |

Comms/gateway pooling and circuit breakers are internal (`src/comms/`, `src/iroh_transport/gateway.rs`) — contributor docs: [daemon-modules.md](architecture/daemon-modules.md).

---

## TUI

| Variable | Purpose |
|----------|---------|

---

## Wasmer workshop guest

Read by `medousa-workshop` (`wasmer run` / `workshop.wasm`). Portal’s `MEDOUSA_WASMER_PACKAGE` and `MEDOUSA_WASMER_ARGS` are host command-line settings and are not read inside the guest. Full behavior: [cookbook/wasmer-workshop.md](cookbook/wasmer-workshop.md).

| Variable | Purpose | Default |
|----------|---------|---------|
| `MEDOUSA_SANDBOX_ID` | Sandbox id copied into the ready line | unset (JSON null) |
| `MEDOUSA_KIND` | Must be `workshop` when set | `workshop` |
| `MEDOUSA_CONNECT_URL` | `http://` daemon origin, `https://` origin (reported unsupported), or `medousa://` invite (Iroh stays on the host) | unset |
| `MEDOUSA_VCPU_MILLI` | Shape hint echoed to the supervisor. Does not apply a CPU quota | unset |
| `MEDOUSA_MEMORY_MIB` | Shape hint echoed to the supervisor. Does not apply a memory quota | unset |
| `MEDOUSA_SESSION_TOKEN` | Optional bearer for `GET /pair/heartbeat` only. Not sent on `GET /health` | unset |
| `MEDOUSA_WORKSHOP_ONCE` | Exit after the ready line (`1`, `true`, `yes`, `on`) | off |
| `MEDOUSA_WORKSHOP_REQUIRE_CONNECT` | Exit 1 when the connect attempt does not succeed | off |

Recommended host settings for Portal:

```text
MEDOUSA_WASMER_PACKAGE=/opt/medousa/workshop.wasm
MEDOUSA_WASMER_ARGS=--net --no-tty
```

## Stasis legacy prefix

Many variables accept **`STASIS_*`** as an alias for **`MEDOUSA_*`**. New deployments should prefer `MEDOUSA_*`. `workshop_env.rs` mirrors provider keys into both prefixes when loading secrets.

---

## Changelog

| Date | Change |
|------|--------|
| 2026-09-29 | Wasmer workshop guest env (`MEDOUSA_SANDBOX_ID`, connect URL, shape hints) |
| 2026-08-15 | H06 Forge/Coder caps (admission, observation, P04/P05 harness env) |
| 2026-06-07 | Initial catalog — grouped from codebase grep + cookbook |
