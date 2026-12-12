# Runtime configuration

**Audience:** integrator, operator

Runtime settings control inference profiles, stage routing, TUI defaults, and verification policy.

## Coding runtime preferences

The existing workshop defaults API persists `codingRuntime` as
`{"preferred":"medousa","fallbacks":[]}`. Supported values are `medousa`,
`codex`, `cursor`, and `hermes`. Missing preferences default to Medousa Coder
with no implicit external fallback. Preferred and fallback entries must be
unique; fallbacks are ordered. Invalid preferences are rejected before saving.
This setting belongs to the connected workshop, alongside its other runtime
defaults. It does not choose an inference model or grant execution permission.

Local coder proposals may omit `runtime` to select the first ready runtime in
that saved order. An explicit runtime overrides the preference. Selection is
frozen into the immutable proposal; retries keep that executor, and a started
or uncertain assignment never switches runtimes. Discovery exposes unavailable
choices and the saved preferences. See [coordination](coordination.md) and the
[coding runtime guide](../guides/coding-runtimes.md).

---

## Execution lifetime and recovery

Interactive turns and delegated work have no implicit total execution deadline.
A build or other productive operation can continue for as long as it needs.
Explicit execution deadlines, permission expiry, permission revocation, and user
cancellation still apply. Tool rounds are unlimited by default; the optional
compatibility round limit is a separate operator setting.

Connection timeouts, stream idle detection, and tool observation windows bound
how long a caller waits for a response. They do not establish the lifetime of
accepted background work. A pending response is not a failure or permission to
repeat a mutation: retain its work handle and inspect the existing operation.
Reconnecting the app resumes observation of that operation.

The ChatGPT account transport retries transient connection failures, HTTP 429,
and HTTP 500/502/503/504 up to twice with short asynchronous backoff. It retries
the current model request only before any streaming output has been delivered;
it does not restart a worker or replay completed tools. Invalid request schemas
and permission errors require correction rather than an unchanged retry. The
existing single credential refresh on HTTP 401 remains separate.

Resource and authority checks remain in force, including filesystem and network
permissions, output and image memory budgets, workflow source and step limits,
and work-environment ownership. Repeated identical failed tool calls can produce
a recoverable failure checkpoint; successful or pending work does not trigger
that guard. See [agent tools](agent-tools.md).

Workspace recovery streams legacy activity feeds and generation journals; total
history size is not a read limit. Snapshots are parsed and atomically published
through buffered streams. Migration preserves the original legacy files and
retains the newest 4,096 activity events within the 8 MiB in-memory feed budget.
Worker and ask-job retention belongs to their domain stores; persistence does
not independently evict active work.

Daemon startup restores unfinished native worker jobs and undelivered host
continuations to the runtime queue without executing agent turns during platform
construction. The worker host resumes them after daemon services and delivery
bridges are registered. Completed worker effects are not rerun to deliver a
pending response; interrupted external agents are not automatically relaunched.

The 8 MiB journal threshold triggers compaction, not rejection. Each atomic
mutation record has an 8 MiB admission limit, shared with recovery, and the
writer queue has a 16 MiB serialized-payload budget plus 256 command slots.
Oversized mutations and full queues return errors before admission. Accepted
mutations retain their byte permits through writing. Acceptance alone does not
mean durable storage; a successful flush confirms a synced snapshot.

Recovery rejects malformed complete records, generation gaps, and filesystem
errors, while tolerating only an interrupted final journal record. Before new
appends, recovered state is synced to a snapshot and the old journal is retired.
A publication failure leaves the previous snapshot/journal recoverable. Startup
fails visibly if recovery cannot complete. A later writer failure is sticky:
new writes and every flush report failure, and the full daemon's health route
returns HTTP 503 with the persistence error. Restart recovery resolves any
uncertain append; the writer never blindly retries it. Existing execution is
not replayed because of a storage failure. Cancellation still stops live work
promptly after admission; if its subsequent flush fails, the caller receives an
explicit persistence error and the cancellation is not rolled back.

Grapheme workflows and native shell commands have no implicit total execution
deadline. On the full daemon, an operator may set
`MEDOUSA_GRAPHEME_EXECUTION_TIMEOUT_MS`; the
legacy `STASIS_GRAPHEME_EXECUTION_TIMEOUT_MS` and
`GRAPHEME_EXECUTION_TIMEOUT_MS` variables remain accepted as explicit workflow
deadlines. These request cancellation at the deadline and wait for the
interpreter to exit before reporting failure. A caller's observation window
does not request cancellation.

---

## HTTP routes

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/runtime/defaults` | Engine default config snapshot |
| GET/PUT | `/v1/runtime/tui-defaults` | Full `tui_defaults.json` blob |
| GET/PUT | `/v1/runtime/workers` | Worker capacity and preferred lane shares; restart required after PUT |
| PUT | `/v1/runtime/inference-profiles` | Inference profile matrix |
| POST | `/v1/runtime/config/command` | `RuntimeConfigCommandSpec` mutations |
| POST | `/v1/runtime/stage-route/command` | Stage routing matrix |

SDK: `runtime().config_command`, `runtime().stage_route_command`

---

## Config command (`RuntimeConfigCommandSpec`)

Used by TUI and automation to adjust runtime without editing files directly. Request/response types in `medousa_types::daemon_api`.

CLI/TUI: `src/bin/medousa_tui/daemon_commands.rs`

---

## Inference profiles

`PUT /v1/runtime/inference-profiles` sets provider/model/fallback chains for
`main`, `vision`, `image_generation`, and `stt`. Image generation is intentionally
separate from vision: vision consumes images as model input, while image
generation creates daemon-owned media. The initial adapter is OpenAI's Image API
and requires an OpenAI API key; `openai-codex` ChatGPT sign-in is not reused as
an Image API credential.

Env vars: [configuration-reference.md](../configuration-reference.md)  
Plan: [inference-profiles-and-model-catalog-plan.md](../../architecture/inference-profiles-and-model-catalog-plan.md)

---

## Stage routing

`POST /v1/runtime/stage-route/command` mutates which model/stage handles each turn phase. Types: `StageRouteCommandRequest`, `StageRouteCommandResponse`.

---

## Local engine

Daemon is **probe-only** for `medousa_local`. Spawn/load via:

- `medousa start daemon --inference`
- `medousa models engine-load`
- `medousa_host::spawn_medousa_local` (Rust)

Not via daemon `POST /v1/local/engine/load` (removed).

## Iroh relay configuration

When built with `iroh-transport`, the workshop gateway uses the Iroh default
relay set unless `MEDOUSA_IROH_RELAYS` is set. Operators can supply one to eight
comma-separated HTTPS root URLs, for example:

```bash
MEDOUSA_IROH_RELAYS=https://relay.example.com/,https://backup.example.com/ medousa_daemon
```

An explicit list replaces the default relay set; there is no implicit fallback
to public relays. Empty or invalid entries, credentials, query strings, and
fragments are rejected. Restart the daemon to apply a changed list. Gateway
relay registration waits up to ten seconds; direct connectivity and daemon
startup remain available if registration is slow. Invitations retain the
configured relay addresses so browsers can connect after registration recovers.
Restarting or reconnecting does not reset pairing trust or endpoint identity.
When moving to a different relay set, existing clients need its updated
invitation: scan the workshop's new QR code.

Deploy an Iroh-compatible relay with HTTPS and WebSocket support reachable from
both the workshop and its clients. This setting configures routing; it does not
install a relay or change pairing authentication. See the
[Iroh relay deployment guide](https://docs.iroh.computer/add-a-relay).

## Before upgrading SurrealDB 3.x workshops to 4.1

**Do not point the new build at the only copy of a workshop.** The previous
lock used SurrealDB 3.2.3 / SurrealKV 0.21.2; this build uses 4.1.0 / 1.4.0.
The [4.1 native adapter](https://docs.rs/crate/surrealdb-kvs-surrealkv/4.1.0/source/src/lib.rs)
refuses recognized legacy stores by default. Its experimental opt-in
(`SURREAL_EXPERIMENTAL_UPGRADE_FROM_3X=true`) converts files **in place**;
3.x cannot reopen them. Leave it unset. An open error is not permission to
clear locks, reset Detamu, replace a directory, or switch to memory.

1. Inventory every namespace/database, configured path and remote server.
   Include `runtime.surrealkv`, `detamu/store.surrealkv` (opened lazily),
   bindings, embedded/mobile stores, credentials and external vault files.
   Quiesce all writers and make a verified, restorable cold backup of the
   entire workshop including manifests and WALs. Retain the old binaries.
2. On **isolated copies**, use matching 3.x tools to export each database
   logically. Protect exports as secrets. Inventory schema, access definitions,
   users, indexes and other server metadata not covered by the export. Use
   separate, empty 4.1 destinations and import with matching 4.1 tools. Resolve
   SQL/schema differences before cutover. Budget space for backups, exports,
   imports and index rebuilds. Coordinate remote upgrades with the server owner;
   don't assume mixed-version protocol compatibility.
3. Compare counts, record IDs, relations, permissions and representative
   sessions, Locus recall, durable jobs/waits and Detamu snapshots. Test writes
   and reopen after shutdown, including the lazy index. Only switch paths after
   validation and a final consistent transfer. On failure stop; roll back with
   the old build and untouched 3.x backup, not converted files. Reconcile any
   post-cutover writes separately.

Browser workshops require a secure context, a dedicated worker, OPFS sync
handles and exclusive access (close other tabs). Back up the origin/profile
first. The `indxdb://medousa` alias now opens SurrealKV in OPFS; the adapter
attempts to copy the same-origin, same-name IndexedDB on first open only,
without deleting it. Existing OPFS stores skip import. Verify quota, import
logs (including skipped records), history and reload on a disposable profile
before rollout. A stale IndexedDB copy will not contain subsequent OPFS writes.
