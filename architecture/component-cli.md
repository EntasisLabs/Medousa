# Component: CLI surfaces

## Dual-surface product model

| Surface | Audience | Job |
|---------|----------|-----|
| **Medousa Home** | Normie operators | Felt experience — chat, vault, settings without terminal |
| **`medousa` CLI** | Power users / headless | Run engine, diagnose, automate, script |
| **`medousa-cli`** | HTTP/script helpers | One-shot daemon API calls |

CLI is operator-first: honest framing, plain language, scriptable (`--json`). Curious normies are welcome — no gatekeeping — but the terminal is not the primary onboarding path.

## Entry points

- **`medousa`** — `crates/medousa-cli/src/medousa.rs` — launcher, package management, setup wizard, and workshop clients
- **`medousa_daemon`** — `src/bin/medousa_daemon.rs` — engine and local maintenance commands invoked by the launcher
- **`medousa_cli`** — `crates/medousa-cli/src/main.rs` — `daemon-ask`, `daemon-health`, etc.
- **`medousa_tui`** — terminal workspace (optional; not required for headless)

## Command taxonomy (`medousa --help`)

1. **Lifecycle** — `start`, `stop`, `status`, `daemon`
2. **Packages** — `pull`, `update`, `packages list|status` (CDN installs via `medousa-install-support`)
3. **Diagnose** — `doctor [--config] [--json]`, `models probe`
4. **Workshop** — `workspace`, `vault`, `pair`, `iroh`
5. **Configure** — `setup --yes`, `doctor --config`
6. **Extend** — identity, manuscripts, skills
7. **Channels** — discord, telegram, slack, whatsapp (secondary; slim adapter crates)

Engine release package includes `medousa`, `medousa_daemon`, `medousa_cli`, and `medousa_tui`. Adapters and MCP gateway are separate packages (`medousa pull …`):

| Binary | Crate |
|--------|-------|
| `medousa_telegram` | `adapters/medousa-telegram` |
| `medousa_discord` | `adapters/medousa-discord` |
| `medousa_slack` | `adapters/medousa-slack` |
| `medousa_whatsapp` | `adapters/medousa-whatsapp` |
| `medousa_mcp_gateway` | `adapters/medousa-mcp-gateway` |

Shared ingest helpers: `crates/medousa-adapter-common`.

## Headless operator path

```bash
./scripts/install.sh --profile headless-server --from-source
medousa setup --yes   # non-interactive when flags provided
medousa start daemon
medousa doctor --config --json
medousa status
```

Docker: `Dockerfile` + `docker-compose.yml`. systemd: `contrib/systemd/medousa-engine.service`.

## Related

- [cli-and-workspace.md](../docs/cookbook/cli-and-workspace.md)
- [road-to-production-plan.md](../architecture/road-to-production-plan.md)
