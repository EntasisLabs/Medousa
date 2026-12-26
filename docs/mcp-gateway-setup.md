# MCP gateway setup

The **MCP Client gateway** (`medousa_mcp_gateway`) is a separate process that runs MCP servers and exposes them to the Medousa daemon over HTTP. The main agent uses `cognition.mcp.*` tools, which call the gateway — not MCP directly.

## Quick start

```bash
# 1) Install starter config (if missing)
medousa setup   # wizard: enable "Start MCP gateway", or use --yes

# 2) Or start services manually in the background
medousa start daemon
medousa start mcp-gateway

# 3) Verify
medousa doctor
```

Default URLs:

| Service | URL |
|---------|-----|
| Daemon | `http://127.0.0.1:7419` |
| MCP gateway | `http://127.0.0.1:7420` |

Logs: `~/.local/share/medousa/logs/mcp-gateway.log` and `daemon.log`.

## Config file

Path: **`~/.config/medousa/mcp-gateway.toml`**

The setup wizard writes a starter file when none exists. To reset from the template in the repo, delete the file and run:

```bash
medousa setup --yes
# or copy from: medousa::mcp_gateway::STARTER_MCP_GATEWAY_TOML
# (adapters/medousa-mcp-gateway/src/mcp_gateway/starter_config.rs)
```

Install the binary from CDN if it is not already on PATH:

```bash
medousa pull mcp-gateway
```

### `[gateway]` section

| Field | Purpose |
|-------|---------|
| `bind` | Listen address (default `127.0.0.1:7420`) |
| `daemon_policy_url` | Daemon policy endpoint for invoke approval |
| `use_mock_fallback` | Synthetic tools when a server is down or `use_mock = true` |

### `[[servers]]` entries

Each server is one MCP connection the gateway manages.

| Field | Purpose |
|-------|---------|
| `id` | Stable id used in `cognition.mcp.invoke` (`server_id`) |
| `title` | Human label |
| `enabled` | `false` skips registration |
| `transport` | `stdio` (local command), `http` / `streamable` (Streamable HTTP), or `sse` (legacy SSE + POST endpoint) |
| `command` / `args` | Stdio MCP server launch line |
| `url` | Remote MCP endpoint. Internet endpoints require HTTPS; HTTP is limited to local/private development. |
| `bearer_token_configured` | Secret-free presence flag managed by Medousa. Do not edit it to configure a token. |
| `use_mock` | `true` = mock tools only (no subprocess) |
| `allowed_lanes` | `interactive`, `scheduled`, … |
| `allowed_effect_classes` | Permitted tool effects and approval rules (see below) |
| `tool_tags` | Per-tool capability ids and search aliases used by MCP discovery |
| `disabled_tools` | Tool names hidden from discovery and denied at invoke time |

### Server permissions

The gateway checks the tool’s catalog classification on every call. Each
`allowed_effect_classes` entry names an effect. Omitting an effect blocks it,
including when a caller supplies one-time approval. A plain name keeps daemon
policy. The suffix `:ask` requires approval even when the daemon would allow
the call. The suffix `:allow` satisfies an interactive approval prompt only.
Explicit denials and policy service failures still block execution.

| [App setting](guides/packages.md#manage-mcp-tools) | `allowed_effect_classes` |
|---|---|
| Default | `["external_read", "external_write", "external_side_effect"]` |
| Read only | `["external_read"]` |
| Ask before changes | `["external_read", "external_write:ask", "external_side_effect:ask"]` |
| Full access | `["external_read:allow", "external_write:allow", "external_side_effect:allow"]` |

Restart the gateway after editing the file. Older gateway builds reject effects
with suffixes. Upgrade the gateway before selecting these presets.

## Example servers

### Mock (wizard default)

Good for local smoke tests without installing Node/Python MCP packages:

```toml
[[servers]]
id = "notion"
title = "Notion MCP (mock)"
enabled = true
transport = "stdio"
use_mock = true
allowed_lanes = ["interactive", "scheduled"]
allowed_effect_classes = ["external_read", "external_write", "external_side_effect"]
```

### Filesystem (real stdio)

```toml
[[servers]]
id = "filesystem"
title = "Filesystem MCP"
enabled = true
transport = "stdio"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/home/you/projects"]
allowed_lanes = ["interactive", "scheduled"]
allowed_effect_classes = ["external_read", "external_write"]
```

### Fetch (read-only web)

```toml
[[servers]]
id = "fetch"
title = "Fetch MCP"
enabled = true
transport = "stdio"
command = "uvx"
args = ["mcp-server-fetch"]
allowed_lanes = ["interactive"]
allowed_effect_classes = ["external_read"]
disabled_tools = []

[servers.tool_tags]
"fetch" = ["web_research", "web", "internet"]
```

`tool_tags` augments Medousa's inferred tags. In the example above, asking to
“search the internet” can resolve the `fetch` tool through either direct MCP
discovery or the `web_research` capability. `disabled_tools` is a denylist, so
new tools exposed by a server remain enabled until you explicitly switch them
off.

### Remote HTTP (hosted MCP gateway)

```toml
[[servers]]
id = "hosted"
title = "Hosted MCP"
enabled = true
transport = "http"
url = "https://mcp.example.com/mcp"
allowed_lanes = ["interactive", "scheduled"]
allowed_effect_classes = ["external_read", "external_write"]
```

Add bearer credentials from **Settings → MCP → Add server**. Medousa stores the
token in its typed secret store and writes only `bearer_token_configured = true`
to the config. Existing plaintext `bearer_token` values are migrated and removed
when Medousa next loads the MCP configuration. OAuth-enabled servers can instead
use **Sign in**.

Bearer and OAuth credentials require HTTPS, except for loopback development
servers such as `http://127.0.0.1:8000/mcp`. Unauthenticated private-network
endpoints may use HTTP for development.

Use `transport = "sse"` for legacy MCP servers that expose an SSE stream plus a separate message POST endpoint (common in older reference servers).

```toml
[[servers]]
id = "legacy"
title = "Legacy SSE MCP"
enabled = true
transport = "sse"
url = "https://mcp.example.com/sse"
allowed_lanes = ["interactive"]
allowed_effect_classes = ["external_read"]
```

Medousa keeps one live connection per enabled server and shares it between tool
discovery and invocation. This preserves server-side session state and avoids a
new handshake for every tool call. Connections are discarded when credentials
change and reconnect with bounded backoff after transport failures. Catalog
refresh still runs periodically, and servers that advertise
`notifications/tools/list_changed` can request an earlier refresh.

Tool-call failures are not automatically replayed because a write may have
reached the server before the connection failed. Discovery results include the
server's idempotence and open-world annotations as explicitly untrusted planning
guidance, along with Medousa's conservative effect classification.

After editing config, restart the gateway:

```bash
medousa start mcp-gateway
```

## Environment variables

| Variable | Used by |
|----------|---------|
| `MEDOUSA_MCP_GATEWAY_URL` | Daemon / TUI (default `http://127.0.0.1:7420`) |
| `MEDOUSA_MCP_GATEWAY_TOKEN` | Bearer on daemon → gateway requests |
| `MEDOUSA_MCP_GATEWAY_ADMIN_TOKEN` | Admin routes (catalog refresh, invoke kill-switch) |
| `MEDOUSA_MCP_POLICY_TOKEN` | Optional override for gateway → daemon policy authentication |
| `MEDOUSA_MCP_TURN_TOKEN_SECRET` | Turn-scoped invoke tokens (required for real invokes) |
| `MEDOUSA_MCP_GATEWAY_BIN` | Override path to `medousa_mcp_gateway` binary |

For the local policy callback, daemon startup creates an installation-scoped
credential in Medousa's secret store. A gateway using the same data directory
loads it automatically for a loopback IP URL at `/v1/mcp/policy/evaluate`.
Discovery does not call this endpoint; successful discovery alone does not prove
that invocation is authorized. Policy evaluation remains authenticated and the
credential grants only the local policy capability.

An explicit `MEDOUSA_MCP_POLICY_TOKEN` takes precedence. The daemon persists its
configured value for local gateways launched by Medousa without shell environment
variables. For separately configured gateways, set the same override on both
processes. Automatic credential loading is restricted to the local policy URL,
and policy requests do not follow redirects. A gateway refreshes its stored
credential once on a 401; it never retries a remote tool as part of that refresh.

Set matching gateway/admin and turn-token secrets on **daemon** and **gateway**
when configuring those optional authentication layers.

## Background services (`medousa start`)

Foreground commands (`medousa daemon`, `medousa mcp` via binary) block the shell. For production-style local runs:

```bash
medousa start daemon [--backend surreal-mem] [--bind 127.0.0.1:7419]
medousa start mcp-gateway
medousa start discord|telegram|slack|whatsapp   # needs tokens in keyring / setup
medousa start all    # daemon + mcp-gateway + enabled adapters
```

Processes detach into a new session (no `nohup` required) and append logs under `~/.local/share/medousa/logs/`.

## Setup wizard notes

- **Install MCP gateway config** — writes `mcp-gateway.toml` only if the file is missing.
- **Start MCP gateway** — independent of install; if config is missing, setup creates it before start.
- If you already have a config file, leave "Install" off and keep **Start** on.

## Troubleshooting

| Symptom | Check |
|---------|--------|
| `cognition.mcp.*` fails | `medousa doctor` — gateway reachable? |
| Wizard says started but not reachable | `tail -f ~/.local/share/medousa/logs/mcp-gateway.log` |
| Spawn uses `cargo run` and dies | Install release binaries next to `medousa`, or set `MEDOUSA_MCP_GATEWAY_BIN` |
| No servers in catalog | `enabled = true` in TOML; mock servers need `use_mock = true` |
| `mcp_authentication_required` | Sign in again or replace the saved bearer token in **Settings → MCP servers**. |
| `mcp_scope_denied` | Reconnect and grant the scopes required by the selected tool. |
| `mcp_protocol_incompatible` | Verify the endpoint is an MCP endpoint and that its selected transport matches. |
| `mcp_timeout` / `mcp_transport_unavailable` | Check server/network availability; Medousa reconnects with bounded backoff. |
| Discovery works, invocation returns policy 401 | Upgrade and restart the daemon and gateway together; verify they use the same data directory. Check explicit policy-token overrides if configured. |
| Editing MCP tools or servers exits Medousa | Upgrade Medousa. Gateway restart now targets only the verified listener, excluding connected client processes. |

An unrecovered policy 401 is reported as `policy_authentication_failed` with
`retryable: false`, rather than a transient `policy_unreachable` error. On Unix,
Medousa serializes gateway restarts, verifies listener ownership, and waits for
the port to be released. It refuses to stop an unrelated or ambiguous listener.

Architecture: [architecture/component-mcp-gateway.md](../architecture/component-mcp-gateway.md).
