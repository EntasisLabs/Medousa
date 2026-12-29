# HTTP API reference (Medousa Engine)

**Audience:** integrator

Base URL default: `http://127.0.0.1:7419`  
Override: `MEDOUSA_DAEMON_URL`

Types: [`medousa-types`](../../crates/medousa-types/) (`daemon_api`, `session`, `local`, …).  
SDK: [`docs/sdk/api-reference.md`](../sdk/api-reference.md).  
Generated publication: [`sdk-contract/openapi.json`](../../sdk-contract/openapi.json) (operation IDs from the declared router; regenerate with `UPDATE_API_CONTRACT=1 cargo test -p medousa --lib daemon::contract::tests::checked_in_contract_artifacts_match_generation`). Rust/Python helpers and Home transports expand those generated operation tables. Endpoint-shaped Tauri command names remain shims; their paths come from generated ops.  
Component notes: [component-daemon.md](../../architecture/component-daemon.md).

Subsystem guides: [interactive-streaming](interactive-streaming.md) · [artifacts](artifacts.md) · [vault](vault.md) · [plain folders](folders.md) · [calendar](calendar.md) · [workspace](workspace.md) · [forge](forge.md) · [coordination](coordination.md) · [external conversations](external-conversations.md) · [agent-tools](agent-tools.md) · [runtime-config](runtime-config.md) · [extensions](extensions.md)

---

## Plain folders

See the [plain folders API](folders.md#routes-and-permissions) for the
`/v1/folders` route table and the root, directory browse, tree, and file
operations. These endpoints edit the daemon's filesystem without a Forge
undertaking or vault indexing.

## Data Workbench

Workshop owners can list and register connections with `GET /v1/data/connections` and
`POST /v1/data/connections`. The registration body uses `path` and `label` for a
SQLite database file on the workshop, read in place and read-only, or `host`, `port`, `database`, `username`, `password`, and `label`
for SQL Server. PostgreSQL uses the same network fields plus `"dialect": "postgresql"`.
Use the local workshop connection to submit network database credentials.
The optional `trust_server_certificate` defaults to `false`. Setting it to `true`
keeps encryption required and skips certificate verification for that connection.
Responses identify the connection with an opaque ID, label, and dialect.

Use `POST /v1/data/run` for objects, columns, preview, or a read-only query. For
SQL Server and PostgreSQL, use the schema-qualified name returned by the objects operation when
requesting columns or preview. Use `POST /v1/data/cancel` with the same connection
and run IDs, or `DELETE /v1/data/connections/{id}` to remove a connection.
`POST /v1/data/agent-grant` lets one workshop Bot run read-only queries on a
connection of any dialect; the Bot sees completion status, never rows. Send
`query` and `result_context` as `false` for that Bot to clear it.
`GET /v1/data/connections` reports the current grant to the owner as
`agent_grant`; the field is absent when no Bot has access.

## Authentication

Protected requests must send exactly one `Authorization: Bearer <credential>`
header. This is required on loopback as well as LAN/Iroh: a loopback socket is
not caller identity. Missing credentials return `401 authentication_required`;
malformed, expired, revoked, or unknown credentials return `401
invalid_credential`; insufficient capability returns `403 forbidden`.
`401` responses include `WWW-Authenticate: Bearer realm="medousa"`.

Declared `/v1` failures use JSON `ApiErrorEnvelope` (`schema_version`, `code`,
`message`, `request_id`, `details`). Send `x-request-id` to correlate; otherwise
`request_id` is `unassigned`. Handler plaintext 4xx/5xx on declared routes are
wrapped into the same envelope. SSE and binary bodies are left unchanged.

Medousa, `medousa`, and `medousa tui` provision and load independent
`home-local`, `medousa-cli`, and `medousa-tui` credentials in owner-only files without exposing the
secrets to webview state or command-line arguments. External integrations must
pair, retain the issued bearer in an OS secret store, and configure their SDK
transport with it. Existing private mirrors preserve their local token;
Keychain-only local tokens are reissued at startup with the same credential
ID and a newer generation, without unlocking Keychain. Internal daemon calls use a
separate process-owned bearer held in memory, including Coder shell calls.

Anonymous access is limited to constant `/health` liveness, the bounded
`/pair/init` + `/pair/verify` ceremony while an operator pairing window is
active, proof-authenticated `/pair/session/challenge` +
`/pair/session/refresh`, and scoped preview URLs carrying their own short-lived
grant. A supplied but invalid bearer never falls back to anonymous access.

---

## Health & ops

| Method | Path | Types / response | SDK | CLI |
|--------|------|------------------|-----|-----|
| GET | `/health` | Constant liveness JSON (`status`, `apiVersion`) | — | readiness probes |
| GET | `/v1/health` | `HealthResponse` (protected) | `health().get()` | `medousa doctor` |
| GET | `/v1/stats` | `DaemonStatsResponse` | `http().get` | — |
| GET | `/v1/heartbeat/status` | `HeartbeatStatusResponse` | `http().get` | — |
| GET | `/v1/delivery/status` | `DeliveryHealthResponse` | `http().get` | — |
| GET | `/v1/continuations/status` | `ContinuationStatusResponse` | `http().get` | — |
| GET | `/v1/continuations/lineage/{turn_correlation_id}` | `TurnContinuationLineageResponse` | `http().get` | — |
| POST | `/v1/jobs/{job_id}/replay-and-resume` | `ReplayAndResumeResponse` | `http().post` | — |

Protected health includes a required `DaemonRuntimeDescriptor`: workshop
`authority_id`, product/build revision, daemon contract revision, base schema
revision, deployment profile/target, and advertised capabilities. Direct
in-process clients and HTTP/Iroh clients receive the same descriptor. A client
must treat a missing or incompatible descriptor as a contract error, not infer
identity from its configured URL.

Continuation replay is single-claim and reauthorizes the recorded profile
against the current session catalog. Records from older unversioned authority
formats, profiles that no longer have access, and delivery targets for another
session are abandoned rather than resumed. An accepted replay runs as a new
bounded execution with its own cancellation root and deadline.

`DaemonStatsResponse` also reports `active_turn_executions`, its process
high-water mark, and `missing_turn_context_invocations`. The final counter is a
fail-closed invariant signal: any non-zero increase means a provider or tool
leaf reached the runtime without admission context and was rejected before the
leaf future was polled.

Stasis dashboard mounted at `/dashboard` (HTML UI).

---

## Interactive chat (two-step)

`GET /v1/agent-modes` returns the registered modes and their runtime-derived
availability. Clients should disable unavailable modes and show the returned
reason instead of assuming that a protocol enum is ready to enter.

`GET`/`PUT /v1/agent-modes/policy` reads or updates the user's proposal policy.
`proposal_ttl_seconds` accepts 5–86,400 seconds. `auto_accept` is `never`,
`task`, or `all`; the default is `never` with a 30-second timeout.

| Method | Path | Types | SDK |
|--------|------|-------|-----|
| POST | `/v1/interactive/turn` | `InteractiveTurnRequest` → `InteractiveTurnResponse` (includes `stream_url`) | `interactive().start_turn` |
| GET | `/v1/interactive/turn/{turn_id}/stream` | SSE: `InteractiveTurnStreamEvent` | `interactive().stream` / `stream_reconnecting` |

**Stream query:** `GET …/stream?since=<seq>` (optional `u64`, default `0`). Replays events with `seq > since` from the **durable turn journal** on disk, then tails live events. Each SSE payload includes monotonic **`seq`** per turn — clients track the last seen `seq` and reconnect with `?since=` after drops.

See [interactive-streaming.md](interactive-streaming.md). **Do not** expect SSE on the POST itself.
An admitted interactive turn has no implicit whole-turn wall-clock deadline;
the session-scoped cancel route remains available while it runs. Provider
transport timeouts are separate from the turn lifetime.

`InteractiveTurnRequest.host_context` carries a typed, bounded editor, note, or
page snapshot separately from `prompt`. The daemon persists the human prompt as
written, stores host context as structured turn metadata, and projects that
metadata into model context. Clients must not append prompt wrappers. Host
context is advisory and never grants filesystem or vault authority.

`InteractiveTurnRequest.agent_mode` is a per-turn behavioral override,
independent of interactive/background ticket delivery. When omitted, the
daemon checks the active task lease, then the session selection, then a bound
Bot's default, and finally defaults to `general`. `instant` uses the General
execution path with a smaller recent history and tool context; it does not
change provider or generation behavior. `assistant` uses General's host lane,
identity, memory, context, and completion scheduler with an ownership policy for
durable coordination; selecting it does not create execution grants or bypass
target policy and approval boundaries. `coder` additionally requires an active
Forge undertaking and its turn-scoped authority for file, shell, and engineering
tools; without a binding it enters the restricted project-setup phase.
Resolution is deterministic and does not require an additional model call.

`InteractiveTurnRequest.code_project_setup_authorized` (also accepted by
`POST /v1/turns`) records that the principal explicitly selected a surface
action allowing unbound Coder to choose, bind, or create a project. The daemon
honors it only during Coder setup, projects it separately into runtime context,
and keeps the persisted human prompt unchanged. Omit it or send `false` for
ordinary turns.

### Registered client tools

Host integrations can register tools that execute in the host process while
the daemon owns the model turn. See [agent-tools.md](agent-tools.md#registered-client-tools)
for the protocol and surface-scoping rules.

| Method | Path | Types |
|--------|------|-------|
| POST | `/v1/clients/register` | `RegisterClientRequest` → `RegisterClientResponse` |
| GET | `/v1/clients/{client_id}/tools/next?wait_ms=…` | `ClientToolRequest` or `null` |
| POST | `/v1/clients/{client_id}/tools/{request_id}/result` | `ClientToolResultRequest` → `ClientToolResultResponse` |

### Sessions & turns

| Method | Path | Types | SDK |
|--------|------|-------|-----|
| POST | `/v1/sessions` | `CreateSessionRequest` → `CreateSessionResponse` | `sessions().create` / `MedousaClient.createSession` (TypeScript) |
| GET | `/v1/sessions` | `SessionHistoryListResponse` (`origin_surface`, `has_code_work` on each summary) | `sessions().list` |
| GET | `/v1/sessions/search?q=&limit=` | Profile-scoped transcript matches with role, timestamp, and excerpt | `sessions().search_transcripts` |
| GET | `/v1/sessions?include_sidebar=true` | Optional operator-scoped runtime, role, governed project/branch/worktree, parent session, observed activity, child counts and Work Unit state. Supports the same search and cursor as the ordinary catalog. | `sessions().list_page` |
| POST | `/v1/sessions/derive` | `DeriveSessionRequest` → `DeriveSessionResponse` | `sessions().derive` |
| GET | `/v1/sessions/{session_id}/history?limit=&cursor=` | `SessionHistoryResponse` | `sessions().history` / `sessions().history_page` |
| PUT | `/v1/sessions/{session_id}/name` | `SessionSetDisplayNameRequest` | `sessions().set_display_name` |
| GET | `/v1/sessions/{session_id}/agent-mode` | Effective selection and source | `sessions().agent_mode` |
| PUT | `/v1/sessions/{session_id}/agent-mode` | `SetSessionAgentModeRequest` | `sessions().set_agent_mode` |
| DELETE | `/v1/sessions/{session_id}/agent-mode?scope=session\|task` | Clear selection or lease | `sessions().clear_agent_mode` |
| GET | `/v1/sessions/{session_id}/agent-mode/proposals` | `AgentModeProposalListResponse` | `sessions().agent_mode_proposals` |
| PUT | `/v1/sessions/{session_id}/agent-mode/proposals/{proposal_id}` | `DecideAgentModeProposalRequest` | `sessions().decide_agent_mode_proposal` |
| GET | `/v1/sessions/{session_id}/code-binding` | Shared Forge undertaking binding | `sessions().code_binding` |
| PUT | `/v1/sessions/{session_id}/code-binding` | `SetSessionCodeBindingRequest` | `sessions().set_code_binding` |
| DELETE | `/v1/sessions/{session_id}/code-binding` | Clear shared undertaking binding | `sessions().clear_code_binding` |
| POST | `/v1/sessions/{session_id}/code-project` | `StartSessionCodeProjectRequest` → create, provision, and bind | `sessions().start_code_project` |
| DELETE | `/v1/sessions/{session_id}` | `SessionDeleteResponse` | `sessions().delete` |
| GET | `/v1/sessions/{session_id}/liquid-state/{message_id}/{node_id}/{instance_id}` | `LiquidComponentStateResponse` | `components().liquid_state_get` |
| PUT | `/v1/sessions/{session_id}/liquid-state/{message_id}/{node_id}/{instance_id}` | `PutLiquidComponentStateRequest` → `LiquidComponentStateResponse` | `components().liquid_state_put` |
| GET | `/v1/session-deletions/{deletion_id}` | `SessionDeleteResponse` | `http().get` |
| POST | `/v1/sessions/{session_id}/turns` | `SessionAppendTurnRequest` | `sessions().append_turn` |

`SessionHistoryResponse.turns` contains `TranscriptEntry` records. Existing
turn fields remain flat for compatible renderers; each record also carries a
durable `entry_id`, one-based session `entry_seq`, `content_digest`, and
optional execution/source provenance. Use `(authority_id, session_id,
entry_id, entry_seq)` when addressing a committed transcript occurrence.
When either pagination parameter is present, the daemon returns the newest
matching page in chronological order (`limit` defaults to 40) and includes
`next_cursor` when older entries remain. Pass that opaque cursor back to walk
toward the beginning of the conversation. Omitting both pagination parameters
preserves the complete-history response for existing clients.
`authority_id` is required in both `CreateSessionResponse` and
`SessionHistoryResponse`; clients must not substitute the selected connection
or another workshop when it is absent.

### Bots

Bots are daemon-owned durable teammate profiles. A Bot references existing
Specialist Manuscripts and owns a stable memory scope plus explicit conversation
bindings; it does not grant tools, credentials, or execution authority.

| Method | Path | Types | SDK |
|--------|------|-------|-----|
| GET | `/v1/bots` | `BotListResponse` | `bots().list` |
| POST | `/v1/bots` | `CreateBotRequest` -> `BotOpenResponse` | `bots().create` |
| GET | `/v1/bots/{bot_id}` | `BotProfile` | `bots().get` |
| PUT | `/v1/bots/{bot_id}` | `UpdateBotRequest` -> `BotProfile` | `bots().update` |
| PUT | `/v1/bots/{bot_id}/archive` | `SetBotArchivedRequest` -> `BotProfile` | `bots().set_archived` |
| POST | `/v1/bots/{bot_id}/duplicate` | `DuplicateBotRequest` -> `BotOpenResponse` | `bots().duplicate` |
| POST | `/v1/bots/{bot_id}/open` | `BotOpenResponse` | `bots().open` |
| GET | `/v1/sessions/{session_id}/bot` | `SessionBotResponse` | `bots().session` |
| PUT | `/v1/sessions/{session_id}/bot` | `SetSessionBotRequest` -> `SessionBotResponse` | `bots().bind_session` |
| DELETE | `/v1/sessions/{session_id}/bot` | `SessionBotResponse` | `bots().unbind_session` |
| POST | `/v1/bots/ask` | `{prompt, request_id, bot?, agent?, workshop?, session_id?}` -> `{request_id, ticket}` | CLI `medousa ask` |
| GET | `/v1/bots/ask/{job_id}` | durable status, result, destination, runtime, Forge IDs, terminal evidence | CLI `medousa ask --resume` |
| POST | `/v1/bots/ask/{job_id}/cancel` | explicit owner-scoped cancellation | CLI `medousa ask --cancel` |

`agent` accepts `codex`, `cursor`, or `hermes`. External executors pin that
runtime, a home workshop, a provisioned Forge work and repository, and a
`fresh_per_job` session contract. Configuration requires `admin.execute`.
When `session_id` is supplied to `/v1/bots/ask`, it must be bound to the selected
Bot and owned by the caller. Admission and terminal results are appended to
that conversation; CLI requests without it use a private job conversation.
The session is part of the request fingerprint, so retries cannot retarget it.

All operations are scoped to the authenticated workshop profile. Create and
duplicate allocate a fresh primary conversation on the daemon. Duplicate copies
configuration and Specialist references, but never transcript or learned
memory. Archive preserves both memory and conversation bindings. Updates use
`expected_revision` for optimistic concurrency.

At turn admission the daemon resolves the session binding once and snapshots
the Bot id and profile revision. The snapshot supplies the Bot's primary and
additional Specialists, default mode fallback, role context, and Bot-scoped
Locus continuity. It never contributes authority. Transcript and artifact
operations remain scoped to the real conversation, and the turn ledger records
the admitted Bot id and revision for provenance.

`POST /v1/sessions/derive` requires an `Idempotency-Key` header. Its ordered
`sources` select committed ranges with an exclusive `after_entry_seq` and
inclusive `through_entry_seq`; omitting the lower bound selects from entry 1.
The daemon freezes each range in a `ContextManifest`, binds the immutable entry
payloads into a new session, and records source coordinates in the target
history. Reusing the key with the same request returns the original derivation;
reusing it with different input returns a conflict. The initial contract allows
single-user targets only.

### Explicit prompt stashes

| Method | Path | Types | SDK |
|--------|------|-------|-----|
| GET | `/v1/prompt-stashes` | `PromptStashListResponse` | `prompt_stashes().list` |
| POST | `/v1/prompt-stashes` | `CreatePromptStashRequest` → `PromptStash` | `prompt_stashes().create` |
| DELETE | `/v1/prompt-stashes/{stash_id}` | `DeletePromptStashResponse` | `prompt_stashes().delete` |

Prompt stashes are explicit, profile-scoped, daemon-owned composer state. They
are separate from Home's private automatic crash-recovery drafts. A stash can
carry text, uploaded media references, mode/model hints, a source-session
navigation hint, and an optional context-manifest reference. A manifest or
source-session reference never grants access by itself.
| GET | `/v1/sessions/{session_id}/turns` | turn list | `http().get` |
| GET | `/v1/sessions/{session_id}/active-turn` | active turn ticket | `http().get` |
| POST | `/v1/sessions/{session_id}/active-turn` | cancel active turn | `http().post` |
| POST | `/v1/sessions/{session_id}/workshop/steer` | steer one exact bound-workshop generation (`work_id`, `message`) | `http().post` |
| POST | `/v1/turns` | create turn ticket | `http().post` |
| GET | `/v1/turns/{turn_id}` | turn ticket | `http().get` |

Liquid component state is daemon-owned and deleted with its session. Writes
use `expected_revision` optimistic concurrency: creation expects revision `0`,
and updates must match the latest returned revision. Turn creation can carry a
bounded `liquid_interactions` array. These typed, message-associated events are
advisory context only; local-state events do not create a turn, and privileged
events are rejected from this context lane.

Transcript search is scoped to sessions visible to the authenticated profile. It indexes
user/assistant-visible prose only; reasoning traces and raw tool receipts are excluded.

Workshop steering requires the exact `work_id` returned by the bound-workshop
handoff. A stale generation receives `409 Conflict` and cannot steer a newer
workshop for the same session.

`POST /v1/sessions` is the authority for new chat identifiers. Omit
`session_id`; current daemons return a `ses_` identifier with 128 bits of
randomness and reject caller-selected identifiers. Existing valid legacy IDs
remain usable on read, turn, and deletion routes during migration.

Deletion first persists a durable tombstone, then cancels active work and runs
the registered storage-surface inventory. `SessionDeleteResponse.status` is
`complete`, `retryable_partial`, `blocked`, or `deleting`; the compatibility
`deleted` field is true only for `complete`. Each surface reports only a bounded
reason class—never a raw path. Retry the same session DELETE after a partial
result; it reuses the returned `deletion_id`. The status can also be read from
`GET /v1/session-deletions/{deletion_id}`. Tombstoned sessions reject new
turns and other session-owned mutations.

---

## Ingest & channels

| Method | Path | Types | SDK |
|--------|------|-------|-----|
| POST | `/v1/ingest` | `IngestRequest` → `IngestResponse` | `ingest().post` |
| GET | `/v1/ingest/{stream_id}/stream` | ingest SSE (`?since=<seq>` same as interactive) | `http().get` |
| POST | `/v1/deliver/outbox` | webhook delivery | `http().post` |
| GET | `/v1/deliver/poll/{job_id}` | `DeliverPollResponse` | `http().get` |

---

## Jobs & recurring

The daemon defaults to `surreal-kv` in the workshop data directory
(`runtime.surrealkv`). Check `backend` in `GET /v1/health`. The daemon
normalizes the legacy spelling `surrealkv` and rejects unknown backend flags
at startup. The explicit `in-memory` and `surreal-mem` modes lose jobs on exit.
For upgrades from file-backed chat storage, set `MEDOUSA_KEEP_FILE_STORES=1`
on each local SurrealKV launch to keep using existing chat, catalog, artifact
and integration files alongside the persistent scheduler. This setting does
not import jobs from a running daemon.

| Method | Path | Types | SDK |
|--------|------|-------|-----|
| POST | `/v1/jobs/ask` | `EnqueueAskRequest` → `EnqueueResponse` | `jobs().enqueue_ask` |
| GET | `/v1/jobs/{job_id}/result` | `JobResultResponse` | `http().get` |
| GET | `/v1/jobs/{job_id}/report` | `JobReportResponse` | `http().get` |
| POST | `/v1/jobs/{job_id}/complete-actions` | `AskJobCompleteActionsRequest` | `http().post` |
| POST | `/v1/jobs/{job_id}/archive` | `ArchiveAskJobRequest` | `http().post` |
| POST | `/v1/jobs/report` | `EnqueueReportRequest` | `http().post` |
| POST | `/v1/jobs/prompt` | `EnqueuePromptRequest` | `http().post` |
| GET | `/v1/recurring` | list definitions | `http().get` |
| POST | `/v1/recurring/prompt` | `RegisterRecurringPromptRequest` | `recurring().register_prompt` |
| PATCH | `/v1/recurring/{recurring_id}` | update | `http().patch` |
| DELETE | `/v1/recurring/{recurring_id}` | delete | `http().delete` |
| GET | `/v1/recurring/{recurring_id}/runs` | runs | `http().get` |
| GET | `/v1/recurring/{recurring_id}/delivery` | delivery status | `http().get` |

For `POST /v1/recurring/prompt` with `execution_mode` set to `agent_turn`,
omit `model_hint` or use `auto` to follow the workshop's main inference profile
at each run. Use `provider:model` to pin both. A bare hint matching the main
model keeps its configured provider. Existing agent payloads with an explicit
provider and model keep that pair.

For retry-safe `POST /v1/jobs/ask` admission, set `idempotency_key` to a stable
value for one intended request. The workshop scopes it to the authenticated
principal and returns the same job ID after a lost response or restart while the
job record is retained.
Reusing the key with different request content returns `409 Conflict`. Without
a key, each admission receives a new unique job ID.

---

## Runtime commands & artifacts

| Method | Path | Types | SDK |
|--------|------|-------|-----|
| GET | `/v1/runtime/defaults` | runtime defaults | `http().get` |
| GET/PUT | `/v1/runtime/tui-defaults` | JSON defaults blob | `http().get/put` |
| GET/PUT | `/v1/runtime/workers` | Worker capacity and preferred lane shares | `http().get/put` |
| PUT | `/v1/runtime/inference-profiles` | inference profiles | `http().put` |
| POST | `/v1/runtime/config/command` | `RuntimeConfigCommandRequest` | `runtime().config_command` |
| POST | `/v1/runtime/stage-route/command` | `StageRouteCommandRequest` | `runtime().stage_route_command` |
| POST | `/v1/runtime/artifact/command` | `ArtifactCommandRequest` | `runtime().artifact_command` |
| POST | `/v1/runtime/artifact/fetch` | `ArtifactFetchRequest` | `runtime().artifact_fetch` |
| POST | `/v1/runtime/artifact/write` | `ArtifactWriteRequest` | `runtime().artifact_write` |
| POST | `/v1/runtime/artifact/delete` | `ArtifactDeleteRequest` | `runtime().artifact_delete` |
| POST | `/v1/runtime/artifact/list-ui` | `ArtifactListUiRequest` | `runtime().artifact_list_ui` |

See [artifacts.md](artifacts.md), [runtime-config.md](runtime-config.md).

---

## Environment (canvas)

| Method | Path | SDK |
|--------|------|-----|
| GET/PUT | `/v1/environment/spec` | `environment().get_spec` / `put_spec` |
| GET | `/v1/environment/status` | `environment().get_status` |
| POST | `/v1/environment/spec/validate` | `environment().validate_spec` |
| POST | `/v1/environment/spec/propose` | `environment().propose_spec` |
| GET/DELETE | `/v1/environment/spec/pending` | `environment().get_pending` / `dismiss_pending` |
| POST | `/v1/environment/spec/pending/apply` | `environment().apply_pending` |
| GET (SSE) | `/v1/environment/spec/stream` | `environment().stream_spec` |

Navigation preferences live in the optional profile-scoped `EnvironmentSpec.nav`
object, persisted and streamed with the spec, not in a device-local preference file:

```json
{"nav":{"botPins":["bot-id"],"botAccents":{"bot-id":"#6588CC"},"nativeOrder":["home","terminal","chat"],"nativeHidden":["reviews"]}}
```

`botPins` is an ordered list of daemon Bot IDs (off by default); shells resolve
current names/avatars through the Bot service and open the Bot's canonical session.
`botAccents` contains optional `#RRGGBB` colors, retained when a Bot is unpinned.
Both collections are limited to 256 entries. Shared app destination visibility/order
continues to use the active layout preset's `surfaces` list. `nativeOrder` is an
optional native-shell order override; `nativeHidden` may hide native-only Create,
Reviews, and Terminal destinations where no shared surface exists. These fields do
not register fictitious shared surfaces or components. Web shells preserve them.

Clients should read the current spec before editing and preserve unrelated fields.
The full-spec PUT has **no compare-and-swap precondition**; simultaneous writers can
still conflict. Serialize local mutations per workshop/profile and refresh before
retrying a save whose acknowledgment was lost. Never carry an asynchronous result
across workshop/profile switches.

Patch ops (`remove_custom_surface`, `remove_component`, etc.) are **agent-tool only** via `cognition_environment_patch`. Integrators replace the full spec with `PUT /v1/environment/spec` (same as Home).

---

## Components (canvas)

| Method | Path | SDK |
|--------|------|-----|
| GET/PUT | `/v1/components/{id}/store` | `components().store_get` / `store_set` |
| GET | `/v1/components/{id}/store/keys` | `components().store_list_keys` |
| GET/PUT/DELETE | `/v1/components/{id}/store/{key}` | `components().store_get_key` / `store_put_key` / `store_delete_key` |
| GET/POST | `/v1/components/{id}/runtime/events` | `components().runtime_tail_events` / `runtime_append_events` |
| POST | `/v1/components/{id}/runtime/probe/{probe_id}/result` | `components().runtime_complete_probe` |

---

## Feeds (canvas)

| Method | Path | SDK |
|--------|------|-----|
| GET | `/v1/feeds` | `feeds().list` |
| GET | `/v1/feeds/{feed_id}/tail` | `feeds().tail` |
| GET | `/v1/feeds/{feed_id}/latest-good` | `feeds().latest_good` |
| POST | `/v1/feeds/{feed_id}/read` | `feeds().mark_read` |
| GET (SSE) | `/v1/feeds/stream` | `feeds().stream` |

Each `(profile, feed)` has an independent ordered persistence owner. Appends
write one framed record before publication; mark-read writes a synced cursor
whose event generation cannot exceed the committed log. Recovery ignores only
an incomplete final JSONL record and migrates legacy feed paths on the next
append.

The retained tail is capped at 200 events and 4 MiB, and one event may not
exceed 256 KiB. Logs compact after 400 records or 8 MiB and are read with a
16 MiB hard limit. These fixed limits make `tail` a recent-view API, not an
archive. Independent feeds may progress concurrently; disk work is globally
limited to 16 operations.

---

## Turn budget

| Method | Path | SDK |
|--------|------|-----|
| GET | `/v1/turns/budget-requests` | `budget().list` |
| GET | `/v1/turns/budget-requests/{request_id}` | `http().get` |
| POST | `/v1/turns/budget-requests/{request_id}/approve` | `budget().approve` |
| POST | `/v1/turns/budget-requests/{request_id}/deny` | `budget().deny` |

---

## Isolated browser worlds

These routes manage Chromium worlds owned by the workshop daemon. They use the
same bearer authentication and exact-origin boundary as other portal routes,
and every result is scoped to the authenticated profile. `WorkshopRead` can
list, inspect, observe, and capture; `WorkshopInteract` is required to create,
navigate, change lifecycle state, or clean up a world. Direct human navigate,
observe, and screenshot requests enter the same world-permit and audit path as
agent-driven operations.

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/browser/worlds/isolated` | List this profile's isolated worlds |
| POST | `/v1/browser/worlds/isolated` | Create and start an ephemeral or persistent-profile world |
| GET | `/v1/browser/worlds/isolated/{world_id}` | Read state, driver identity, profile, URL, and control owner |
| POST | `/v1/browser/worlds/isolated/{world_id}/lifecycle` | `pause`, `resume`, `takeover`, `return_to_agent`, `attach_view`, `detach_view`, or `stop` |
| POST | `/v1/browser/worlds/isolated/{world_id}/navigate` | Navigate under human control to `http`, `https`, or `about:blank` |
| POST | `/v1/browser/worlds/isolated/{world_id}/observe` | Capture a bounded semantic observation, optionally after a known revision |
| GET | `/v1/browser/worlds/isolated/{world_id}/presentation` | Stream changed semantic fences paired with size-capped redacted viewport artifacts |
| POST | `/v1/browser/worlds/isolated/{world_id}/screenshot` | Capture redacted pixels bound to an exact document and observation revision |
| DELETE | `/v1/browser/worlds/isolated/{world_id}?delete_profile=false` | Stop and remove the world; ephemeral data is always deleted |

Create with `profile: { "kind": "ephemeral" }` or
`profile: { "kind": "persistent", "profile_id": "work" }`. Persistent
profile ids are explicit safe identifiers, not filesystem paths. Creation accepts
`view_attached: false` for offscreen consumers such as Create imports (default
`true`); capturing does not itself request presentation. The response's
`world.driver.driver_id` selects this exact browser in a subsequent
`InteractiveTurnRequest.surface.browser_driver_id`; the daemon does not fall
back to a shared browser if that instance is unavailable. A detached view does
not stop execution. After daemon restart, previously active worlds recover as
`stopped` with presentation detached. Human views require explicit `resume` or
`takeover`; takeover can reopen a stopped/failed world directly under user
control. Startup reclaims an orphaned Chromium process only for the exact owned
profile and OS user, and refuses to terminate one with a live parent. A Bot with an explicitly
saved persistent-world binding may rehydrate that exact world at its next
authorized action boundary.

The presentation stream accepts optional `since_revision`, `max_width`, and
`interval_ms` query parameters. It emits only when the semantic revision
changes. Each event contains one observation and its matching redacted JPEG;
the daemon reduces dimensions until the encoded artifact fits the stream's
bounded frame budget.

To make a resolved world eligible for a Bot or worker, an authenticated client
may also include it in `InteractiveTurnRequest.surface.selected_worlds` as an
exact `{ world_id, execution_runtime_id }` binding. Admission bounds,
normalizes, and freezes the list. Models see and request only opaque world ids;
the daemon keeps placement and rejects ids outside the admitted set or assigned
to another runtime. A durable Bot binding remains opt-in and never propagates
when the Bot is duplicated.

---

## Native computer drivers

Native computer drivers are colocated workshop sidecars. Clients never connect
to a sidecar directly: discovery, permission preflight, observation, viewing,
control handoff, and action remain behind daemon bearer authentication and the
exact-origin boundary.

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/computer/drivers` | List native drivers registered by this workshop |
| GET | `/v1/computer/drivers/{driver_id}/preflight` | Read permission state and the exact desktop session without prompting |
| POST | `/v1/computer/drivers/{driver_id}/observe` | Capture a bounded semantic snapshot through world authority |
| POST | `/v1/computer/drivers/{driver_id}/watch` | Return one bounded, redacted frame of the exact focused window |
| POST | `/v1/computer/drivers/{driver_id}/act` | Perform one advertised action from the latest exact semantic snapshot |
| POST | `/v1/computer/drivers/{driver_id}/control` | Take human control or return the desktop to Medousa |

The observation body accepts `session_id`, optional `after_revision`, and
optional `max_nodes` (default 2,048; maximum 4,096). The session must exactly
match the latest preflight result. The daemon derives the desktop resource;
clients cannot choose one. Observation requires `admin.execute`, while inventory
and preflight require `WorkshopRead`. Preflight also returns the daemon's
current control generation and a client-safe holder state; it never returns a
different principal's identity.

The watch body accepts `session_id` and optional `max_width` (default 1,280;
minimum 320; maximum 1,600). The daemon reuses the latest exact semantic fence
when one exists, so watching does not replace an agent's observation. If no
fence exists and a non-human operation is between observations, the route
returns `409` and the client should retain its last bounded frame and retry.
Raw PNG data is returned only to the authenticated native client, which keeps a
single replaceable frame; it is not copied into the turn transcript or durable
world provenance.

The control body accepts the exact `session_id` plus `action` set to
`take_control` or `return_to_medousa`. Taking control acquires an indefinite
human lease, increments the canonical control generation, and clears the old
observation fence. Queued non-human work therefore fails at its next governed
action boundary. Returning control increments the generation again; Medousa
must observe and acquire a fresh lease before acting. Both watch and control
require `admin.execute`.

The action body accepts `session_id`, `observation_generation`,
`observation_revision`, `element_ref`, `action`, optional `value`, and optional
`allow_high_risk` (default `false`). Actions are `press`, `focus`, `set_value`,
`show_menu`, `increment`, `decrement`, `scroll_to_visible`, and the guarded
`foreground_click` fallback; `value` is required only for `set_value` and capped
at 8 KiB. All four identity fields must match the driver's latest snapshot, and
the target node must advertise the requested action in that exact snapshot.
Disabled elements are rejected.
Secure text fields never advertise `set_value` because secret injection needs
an opaque credential path rather than model-visible text.
Sensitive or effectful-looking targets require the caller to set
`allow_high_risk=true` only after explicit operator intent.

`foreground_click` is only advertised for a bounded, enabled, non-sensitive
element in the exact focused window when macOS exposes no semantic `press`.
It never accepts caller coordinates. The sidecar recomputes the element center,
revalidates the focused app, window, frame, element identity, geometry, and hit
test, and requires input-control permission immediately before posting one
mouse down/up pair. Any HID activity during target resolution preempts the
action. Because this fallback moves the physical pointer, it always requires
`allow_high_risk=true` backed by explicit operator intent.

An admitted mutation consumes its observation fence before native dispatch, so
the same snapshot cannot be replayed for a second action; observe again after
every admitted action, including a failed or indeterminate dispatch. The action
crosses world authority with an exact resource grant and control lease, then is
dispatched as a background accessibility operation unless the exact node only
advertised `foreground_click`. Action transport is never retried after dispatch
ambiguity. `set_value` text is not copied into receipts or provenance. This
slice exposes no arbitrary pointer coordinates. The watch endpoint only emits
the redacted focused-window capture and does not accept interaction coordinates.

---

## Governed-world timeline

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/worlds/timeline?after_sequence=…&limit=…` | Page through the workshop's bounded browser/computer causal ledger |
| GET | `/v1/worlds/evidence?after_sequence=…&limit=…` | Page through durable metadata-only evidence promoted around failures and sensitive effects |
| GET | `/v1/worlds/recipes/derive?trace_id=…` | Derive an inert semantic recipe from one fully confirmed trace |
| POST | `/v1/worlds/recipes/run` | Run a server-derived recipe through fresh governed world boundaries |

`after_sequence` is an exclusive daemon-wide cursor. `limit` defaults to 100
and is capped at 200. Set `tail=true` to receive the newest bounded page in
chronological order without walking the ledger from its oldest retained event;
in that form `has_more` means older records were omitted. The response returns
`events`, `next_sequence`, and `has_more`. The projection includes stable
world, authority, driver, principal, resource, intent, trace, effect, revision,
checkpoint, and recovery metadata. It does not expose action idempotency keys,
capability-grant ids, page bodies, credentials, or native handles.

The daemon syncs an admission before its driver receives the action permit. On
restart, an admission without a terminal receipt is recorded as
`action_interrupted`: observations require re-observation, local mutations
require fresh-state reconciliation, and external or irreversible effects
require operator review. Recovery always requires a fresh admission; timeline
records are evidence and never executable authority.

Recovery also carries an explicit compensation boundary. Observation-only work
needs no compensation; reversible local effects may be reconciled before a new
domain action; other local or external effects require an operator-directed new
action; and irreversible effects advertise no compensation. Compensation is
never dispatched automatically or with the interrupted permit. Legacy records
without this metadata remain readable and fail closed without inventing a
rollback guarantee.

The daemon also keeps a bounded process-local telemetry ring for every world
event and promotes only high-value records to a separate durable evidence
sidecar. Promotion covers failures, interrupted or uncertain outcomes,
external or irreversible effects, and actions requiring explicit operator
confirmation. Evidence records contain causal ids, classified status,
checkpoint/recovery metadata, and bounded timing measurements. They never
contain page text, action values, selectors, coordinates, screenshots, driver
errors, capability grants, permits, or other reusable authority. The timeline
remains the source for its separately redacted human-readable summary.

Recipe derivation is deliberately stricter than timeline review. Every
effectful admission in the selected trace must have a matching `confirmed`
receipt and daemon-authored semantic recipe metadata. Failed, interrupted,
indeterminate, truncated, legacy, or selector-based traces return `409` rather
than producing a partial recipe. A missing trace returns `404`.

The derive response contains semantic verbs, optional target role/name hints,
and the kind of value that a future run must ask for. It never copies typed or
selected values, selectors, coordinates, element/native handles, idempotency
keys, grants, control leases, or permits. Recipe steps explicitly require a
fresh observation and fresh world admission; sensitive-looking targets retain
an operator-confirmation requirement. Derivation produces reviewable guidance
only and cannot dispatch it.

Recipe execution requires `admin.execute` plus exact-origin browser policy. The
request names `source_trace_id`, the matching `recipe_id`, a bounded unique
`run_id`, `operator_approved: true`, and one exact `world_id` target for every
step. Values are supplied separately as operation-indexed `inputs`; operations
flagged by the source or by the freshly observed destination also require an
operation-indexed confirmation. The daemon re-derives the recipe from its own
ledger, so the request cannot add or alter verbs, semantic targets, effects, or
authority.

The runner supports local reversible and local mutation steps only. Before
each step it obtains a new bounded full observation and requires an exact,
unique role/name match on the selected world. Truncated state, ambiguity,
sensitive nodes, changed control, stale bindings, and missing fresh input stop
the run without guessing. Browser steps cross the existing shared or isolated
browser admission path; desktop/application/composite steps cross the native
computer broker. No source ref, revision, permit, grant, or value is reused.

The response is `completed` or `stopped`, includes only confirmed step
provenance, and reports whether a stopped step may have applied. It contains no
fresh values or native refs. A run is bounded to 32 operations and stops on the
first failure. Once `world-recipe-run:{run_id}` has any durable boundary, reuse
returns `409`; inspect that trace instead of retrying an uncertain effect.

---

## Vault

| Method | Path | Purpose |
|--------|------|---------|
| GET/POST | `/v1/vault/roots` | List / add vault roots |
| PUT | `/v1/vault/active` | Set active root |
| GET/POST | `/v1/vault/notes` | List (`VaultNoteSummary[]`) / create notes |
| GET/PUT/DELETE | `/v1/vault/notes/{*note_path}` | Read / write / delete note |
| GET | `/v1/vault/tags` | List tags |
| GET | `/v1/vault/search` | Full-text search |
| GET | `/v1/vault/changes` | Note deltas since a vault generation |
| GET | `/v1/vault/backlinks` | Backlinks for path |

See [vault.md](vault.md).

---

## Native ChatGPT account authentication

These native-only, service-admin endpoints connect a ChatGPT account to the
workshop's Medousa runtime. Both `codex_legacy` and `registered` authentication
are supported. Before calling `begin`, the native app must bind an HTTP listener:
legacy uses `http://127.0.0.1:1455/auth/callback` (or registered fallback port 1457),
while registered OAuth uses `127.0.0.1` with an explicit port and path
`/oauth/callback`. The app presents
the returned authorization URL in the system browser, then forwards the callback
to `complete` through the authenticated workshop connection. Do not pass either
URL into browser JavaScript or logs; they may contain credentials or a one-time
code. Access and refresh tokens remain in the workshop's protected secret store.

| Method | Path | Types / purpose |
|--------|------|-----------------|
| GET | `/v1/auth/chatgpt` | `ChatGptOAuthStatusResponse`, including safe profile metadata |
| POST | `/v1/auth/chatgpt/begin` | `BeginChatGptOAuthRequest` → `BeginChatGptOAuthResponse` |
| POST | `/v1/auth/chatgpt/complete` | `CompleteChatGptOAuthRequest` → `CompleteChatGptOAuthResponse` |
| POST | `/v1/auth/chatgpt/select` | `SelectChatGptAccountRequest` → `ChatGptOAuthStatusResponse` |
| POST | `/v1/auth/chatgpt/refresh` | Refresh now → `ChatGptOAuthStatusResponse` |
| GET | `/v1/auth/chatgpt/models` | `ChatGptModelListResponse`; slugs in server order and display names |
| DELETE | `/v1/auth/chatgpt` | Revoke selected session and clear its tokens → `DisconnectChatGptOAuthResponse` |

`begin` takes `redirect_uri`, an optional saved `client_id`, optional
`auth_method` (`codex_legacy` or `registered`), and explicit `enable_plan_usage`
to request registered-OAuth consent again. The native app defaults new connections
to legacy and passes the method explicitly. Omitting `auth_method` retains a
saved connection's method, or defaults to registered OAuth for compatibility
with existing HTTP clients. A saved
connection cannot change methods: create another connection instead.
`client_id` is the opaque saved connection identifier used by `select`; for
registered OAuth it is also the issued OAuth client ID. Status and profile
metadata include `auth_method`. `complete` takes `login_id` and the
native callback URL, consumes the pending attempt once, validates state, exchanges
PKCE using the method's OAuth client ID, and validates the ID-token signature, issuer,
audience, expiry, and nonce before activating the registration. Registration and
host identifiers survive sign-out; sessions remain separate per client and
verified identity. Returning sign-in must match that identity.

For registered OAuth, `plan_usage_disabled` means identity sign-in succeeded
without the direct-use scope. It cannot authorize model discovery or inference.
Legacy connections use the verified `chatgpt_account_id` claim and do not request
the public direct-use scope. Refreshes are serialized,
and unusable refresh-token errors clear tokens while retaining registration for
reauthorization. Temporary failures preserve credentials. `revoked: false` on
sign-out means remote revocation was not confirmed; tell the user to disconnect
the registered app in ChatGPT Settings. Existing registered credentials retain
their method. Complete stored credentials from the earlier Codex-compatible
flow are imported as legacy connections; otherwise, complete a new legacy sign-in.

The legacy configuration provider ID `openai-codex` continues to identify native
ChatGPT account inference. Legacy connections use
`GET https://chatgpt.com/backend-api/codex/models` and
`POST https://chatgpt.com/backend-api/codex/responses`, with Codex compatibility
headers, the verified account ID, and flat function tools. Registered connections
use `GET https://api.openai.com/v1/models` and
`POST https://api.openai.com/v1/responses`, without Codex identity headers, with
namespaced local tools. Tokens are never reused across methods. Requests carry
full history, `store: false`, and `stream: true`.
Only `response.completed` succeeds; failures retain their status, body,
code/param, and request ID and never silently fall back to API-key billing.

Legacy catalog discovery sends `client_version` aligned with the `Version` and
`User-Agent` headers on inference requests. The adapter follows the pinned
[Codex 0.177.1 contract](https://github.com/openai/codex/releases/tag/rust-v0.177.1);
older compatibility versions can omit or reject newer models even when the
account has access. The selected connection's live catalog remains authoritative.

---

## Agents (hot-swappable runtimes)

External coding agents use the Medousa SDK `agents()` accessor. Runtime IDs are `cursor`, `codex`, `hermes`, `claude`, `devin`, `pi`, `muse_code`, and `hades`. ACP and Muse Code MSP transports stay inside the workshop daemon. Native Medousa turns remain on `/v1/turns` + interactive.

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/agents/runtimes` | List runtimes + availability |
| POST | `/v1/agents/sessions` | Create external agent session (bind Medousa `session_id`) |
| POST | `/v1/agents/sessions/{id}/prompt` | Send prompt |
| GET | `/v1/agents/sessions/{id}/stream` | SSE (same event shape as interactive) |
| POST | `/v1/agents/sessions/{id}/cancel` | Cancel session |
| GET | `/v1/agents/permission-requests` | List pending ACP permissions |
| POST | `/v1/agents/permission-requests/{id}/approve` | Approve |
| POST | `/v1/agents/permission-requests/{id}/deny` | Deny |
| GET | `/v1/agents/secret-requests` | List credential-request metadata (never values) |
| POST | `/v1/agents/secret-requests/{id}/fulfill` | Deliver a write-only value to the request's workshop backend |
| POST | `/v1/agents/secret-requests/{id}/deny` | Deny secure credential handoff |

Session creation returns negotiated, supported `capabilities` and `config_options`. Native
resume support is independent of Medousa's saved transcript: an agent that cannot
load sessions is restarted rather than given an invented resume guarantee.
The prompt contract currently accepts text and code context; image/audio inputs
are not transported through this endpoint, so its image/audio capability flags
remain false even when the provider advertises support.

Permission records include the provider's opaque `options` (`option_id`, `name`,
`kind`). To select one, POST `{ "option_id": "<offered-id>" }` to the existing
`approve` route. This also forwards an explicitly selected rejection choice.
A generic cancellation uses `deny`. Legacy approval without an option ID remains
valid for a single unambiguous allow choice; multi-choice questions require an
explicit ID. SSE permission events include optional `permission_options`.

Secret-request routes are native-only administration routes. The fulfill body
is write-only: responses, list records, stream frames, and transcripts contain
request metadata but never the submitted value.
`AgentSecretRequestRecord.backend` distinguishes persistent
`openshell_provider` handoff from ephemeral `grapheme_runtime` handoff;
`allowed_hosts` contains the exact Grapheme HTTPS authorities approved in the
trusted UI.

Session creation and prompt requests may include `code_context`, a typed,
bounded snapshot of the user's active Code workspace (outcome, file,
cursor/selection, open files, diagnostics, and last verification). The daemon
formats this for the selected ACP provider; clients should not construct
provider-specific prompt wrappers.

When the Medousa conversation's effective mode is `coder`, session creation
must include its Forge `work_id`; otherwise the daemon returns `409 Conflict`.
The daemon resolves that id and forces the ACP process into the governed
worktree. General-mode ACP sessions may omit `work_id` for plain chat.

Native interactive turn and turn-ticket requests also accept `code_context`.
For Coder mode it is advisory editor state only: the daemon re-resolves the
undertaking, worktree, branch, baseline, dirty paths, and repository
instructions from Forge. UI-provided paths cannot select or escape the
governed worktree. Coder requires an active Forge undertaking. Each Coder turn
acquires a fenced Forge attempt, exposes only its mode-scoped coding tools,
records compact command receipts, interrupts turn-owned shell work on exit,
and releases the attempt without discarding worktree changes.

See [ADR-008](../architecture/decisions/adr-008-hot-swappable-agent-runtime.md) and [acp-external-agents](../cookbook/acp-external-agents.md).

---

## Calendar

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/calendar/events` | List events in range (RRULE expanded) |
| POST | `/v1/calendar/events` | Create event |
| PUT/DELETE | `/v1/calendar/events/{uid}` | Update / delete event |
| POST | `/v1/calendar/import` | Merge ICS into vault calendar |
| GET | `/v1/calendar/export` | Export raw ICS |

---

## Workspace

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/workspace/cards` | List cards |
| GET | `/v1/workspace/cards/{card_id}` | Card detail |
| POST | `/v1/workspace/cards/{card_id}/cancel` | Cancel |
| POST | `/v1/workspace/cards/{card_id}/archive` | Archive |
| POST | `/v1/workspace/cards/{card_id}/retry` | Retry |
| POST | `/v1/workspace/cards/{card_id}/link-vault` | Link vault note |
| GET | `/v1/workspace/message-board` | Profile-scoped channel list and read-only group messages |
| GET | `/v1/workspace/feed` | Activity feed |
| GET | `/v1/workspace/snapshot` | Board snapshot |
| POST | `/v1/workspace/rebuild` | Rebuild projector |
| GET | `/v1/workspace/stream` | SSE feed |

Guide: [workspace.md](workspace.md).

---

## Forge (undertakings)

Custody of intentional work episodes over a git target (vault or any repo). Distinct from workspace cards and vault Versions.

| Method | Path | Purpose |
|--------|------|---------|
| POST | `/v1/forge/items` | Register |
| POST | `/v1/forge/items/start` | Register and provision in one operation |
| POST | `/v1/forge/projects` | Create and provision a blank or existing-repository project without binding a chat session; accepts `StartSessionCodeProjectRequest`, returns a Forge item projection. Local execution administration required. |
| POST | `/v1/forge/repositories/inspect` | Inspect a repository path, commit readiness, and starting branch (`has_commits`, nullable `suggested_base_ref`) |
| GET, PUT | `/v1/forge/repositories` | Workshop repository recents and pins |
| GET | `/v1/forge/repositories/browse?path=…` | Scoped workshop directory/repository browser |
| GET, POST | `/v1/forge/repositories/provider` | Discover optional provider adapters or clone on the workshop |
| GET | `/v1/forge/items` | List. Unparameterized response is still a JSON array (compatibility window, catalog-backed, capped at 256). `?limit=&cursor=` returns `{ items, next_cursor, truncated }`. Queue-full Forge/Git work returns `503` / `overloaded`. |
| GET | `/v1/forge/items/{id}` | Get |
| POST | `/v1/forge/items/{id}/provision` | Provision env |
| POST | `/v1/forge/items/{id}/attempts` | Begin isolated attempt → lease plus exact `attempt_id`, `worktree`, and `branch` |
| GET | `/v1/forge/items/{id}/review?attempt_id=…` | Review all sealed candidates or select one exact attempt |
| GET | `/v1/forge/items/{id}/review/file?path=…&attempt_id=…` | Compare one file from the selected sealed attempt |
| POST | `/v1/forge/items/{id}/handoff` | Release the current executor while preserving its worktree |
| GET, POST | `/v1/forge/items/{id}/provider` | Discover or perform external repository review handoff |
| PUT | `/v1/forge/items/{id}/provider/context` | Attach HTTPS issue, PR, or ticket context |
| GET, POST | `/v1/forge/items/{id}/provider/comments` | Read review feedback or register a follow-up item |
| POST | `/v1/forge/leases/{lease_id}/heartbeat` | Heartbeat |
| POST | `/v1/forge/leases/{lease_id}/complete` | Seal |
| POST | `/v1/forge/leases/{lease_id}/interrupt` | Interrupt |
| POST | `/v1/forge/leases/{lease_id}/fail` | Fail |
| POST | `/v1/forge/items/{id}/decisions` | Review decision |
| POST | `/v1/forge/items/{id}/apply` | Apply disposition |
| POST | `/v1/forge/items/{id}/discard` | Discard |
| POST | `/v1/forge/items/{id}/run-script` | Script adapter |
| POST | `/v1/forge/items/{id}/export` | Export bundle |
| GET | `/v1/forge/items/{id}/tree` | Browse governed source tree |
| GET | `/v1/forge/items/{id}/changes` | Working-copy Changes (branch, upstream, conflict, file statuses) |
| GET, POST | `/v1/forge/items/{id}/changes/file` | Bounded per-file working-copy vs baseline diff (`include_content=false` omits duplicate full-file bodies), or lease-fenced restore to baseline |
| POST | `/v1/forge/items/{id}/changes/file/hunk` | Lease-fenced single-hunk revert |
| POST | `/v1/forge/items/{id}/changes/fetch` | Fetch remotes |
| POST | `/v1/forge/items/{id}/changes/pull` | Fast-forward-only pull |
| POST | `/v1/forge/items/{id}/changes/push` | Non-force push of the Forge branch |
| POST | `/v1/forge/items/{id}/changes/sync` | Fetch → ff-only pull when behind → push when ahead |
| POST | `/v1/forge/items/{id}/changes/checkpoint` | Seal active lease for Review |
| GET | `/v1/forge/items/{id}/changes/history` | Commit history since baseline |
| GET | `/v1/forge/items/{id}/changes/blame` | Blame hunks for a path |
| POST | `/v1/forge/items/{id}/changes/conflict` | Resolve unmerged path (`ours`/`theirs`/`baseline`) |
| GET | `/v1/forge/items/{id}/search` | Repository search (`query`, optional `mode`, `case_sensitive`, `whole_word`, `include`, `exclude`, `include_ignored`, `scope`, `limit`, `cursor`; response may include `next_cursor`) |
| POST | `/v1/forge/items/{id}/search/replace` | Preview or apply digest-fenced repository replace (`dry_run`, `replacement`, search options, optional `paths`/`preconditions`/`lease_id`/`generation`) |
| GET | `/v1/forge/items/{id}/source?path=…` | Read governed source (full UTF-8, or read-only preview for binary/large/lossy with `encoding`/`preview`/`truncated`) |
| POST | `/v1/forge/items/{id}/source` | Create a governed source file or directory (`kind=directory` seeds `.gitkeep`) |
| PUT | `/v1/forge/items/{id}/source` | Save with digest conflict fencing |
| PATCH | `/v1/forge/items/{id}/source` | Rename with digest conflict fencing |
| DELETE | `/v1/forge/items/{id}/source` | Delete with digest conflict fencing |
| GET (SSE) | `/v1/forge/items/{id}/project-events?since=…` | Resumable path-aware source/Git events (`seq` cursor) |
| GET (SSE) | `/v1/forge/stream` | Undertaking list freshness |
| GET | `/v1/forge/items/{id}/workspace-state` | Restore editor tabs, drafts, and groups |
| PUT | `/v1/forge/items/{id}/workspace-state` | Persist lease-bound editor recovery state |
| GET | `/v1/forge/items/{id}/review` | Structured review synthesis, attribution, timeline, and comments |
| GET | `/v1/forge/items/{id}/review/file?path=…` | Compare one file between exact baseline and reviewed revisions; hunks carry optional `provenance` (turn, tool call, or `unknown`) — see [Forge](forge.md#why-this-change-per-hunk-edit-provenance) |
| POST | `/v1/forge/items/{id}/review/file` | Reopen and restore one baseline text file while preserving reviewed evidence |
| GET, POST | `/v1/forge/items/{id}/review/comments` | List or add line-anchored review comments |
| PATCH, DELETE | `/v1/forge/items/{id}/review/comments/{comment_id}` | Resolve/edit or delete a review comment |
| POST | `/v1/forge/items/{id}/review/request-changes` | Request changes, reopen for another attempt, retain revision brief |
| GET | `/v1/forge/items/{id}/tasks` | Detect project commands (manifest + thin tasks.json) |
| POST | `/v1/forge/items/{id}/tasks/{task_id}/run` | Run a detected command and record its result |
| POST | `/v1/forge/items/{id}/tasks/{task_id}/runs` | Start a named, cancellable project run |
| GET | `/v1/forge/items/{id}/task-runs?limit=…` | List active/recent project-run summaries for reconnect |
| GET/DELETE | `/v1/forge/items/{id}/task-runs/{run_id}` | Poll or gracefully stop a project run (live bounded output + locations); repeat DELETE with `?force=true` to force stop |
| GET (SSE) | `/v1/forge/items/{id}/task-runs/{run_id}/events?since=…` | Stream task output, locations, readiness, and terminal state |
| POST | `/v1/forge/items/{id}/task-runs/{run_id}/preview` | Mint tokenized private preview path |
| ANY | `/v1/forge/preview/{token}/…` | Proxy to workshop loopback port |
| GET | `/v1/forge/evidence/{evidence_id}/patch` | Read a bounded page of the sealed patch |
| GET | `/v1/forge/evidence/{evidence_id}/commands` | Read a bounded page of the sealed command log |
| GET | `/v1/forge/evidence/{evidence_id}/receipts` | Read typed compact evidence provenance; raw payloads are excluded |

Guide: [forge.md](forge.md).

---

## Identity

| Method | Path |
|--------|------|
| POST | `/v1/identity/context` |
| POST | `/v1/identity/remember` |
| POST | `/v1/identity/digest-preview` |
| POST | `/v1/identity/export-markdown` |
| GET/POST | `/v1/identity/profiles` |
| PUT | `/v1/identity/profiles/active` |
| POST | `/v1/identity/profiles/export` |
| POST | `/v1/identity/profiles/import` |
| POST | `/v1/identity/update/propose` |
| POST | `/v1/identity/update/commit` |
| POST | `/v1/identity/history` |
| POST | `/v1/identity/rollback` |

CLI: `medousa-cli daemon-identity-*`

---

## Local inference (probe-only daemon)

The daemon **probes** `medousa_local` on `:7421`. Loading models uses `medousa models engine-load` or [`medousa-host`](../../crates/medousa-host/) — **not** a daemon `engine/load` route.

| Method | Path | SDK |
|--------|------|-----|
| GET | `/v1/local/hardware` | `local_models().hardware` |
| GET | `/v1/local/catalog` | `local_models().catalog` |
| GET | `/v1/local/models` | `local_models().list` |
| POST | `/v1/local/models/download` | `local_models().start_download` |
| GET | `/v1/local/models/download/{job_id}` | blocking `download_status` |
| GET | `/v1/local/models/download/{job_id}/events` | SSE progress |
| DELETE | `/v1/local/models/{model_id}` | `local_models().remove_model` |
| GET | `/v1/local/engine/status` | `local_models().engine_status` |

`LocalEngineStatus.phase` is the lifecycle signal. It is one of
`unavailable`, `cold`, `startingWorker`, `loading`, `ready`, `busy`,
`draining`, `unloading`, or `failed`; `loaded` remains for compatibility.
Older status payloads without `phase` are inferred as unavailable, cold, or
ready by current clients.

Current workers expose a private loopback handshake at `/_medousa/status`.
`LocalEngineStatus.worker` records the protocol version, generation ID, PID,
start time, exact model, aggregate verified-artifact digest, recipe revision,
worker-binary digest, runtime identity, and compiled backends. A listening port
is not readiness: supervisors accept only a compatible `ready` or `busy`
handshake, verify the spawned/tracked PID and requested model, and report an
occupied or incompatible listener as `failed`. Normal workers refuse model
allocation when the installed artifact or worker binary cannot be identified by
SHA-256. Unload targets the confirmed generation, waits up to ten seconds, and
uses forced process termination as the final memory-reclamation fallback.

`LocalResourceAdmission` is the shared pre-load decision record: current and
total host memory, system reserve, hardware-tier cap, steady/conversion/peak
estimates, critical-pressure threshold, and the explicit context/batch recipe.
It also records the selected accelerator backend, device index/UUID/name,
telemetry source, total/available device memory, device reserve, admissible
device memory, dynamic device budget, estimated device peak, and whether the
device envelope was enforced. Dynamic WDDM/Vulkan/working-set budgets include
current process usage, so their remaining headroom is `budget - processUsage`;
they outrank physical free-memory counters. Medousa reads WDDM budget and usage
from DXGI on Windows and Vulkan heap budget and estimated usage from
`VK_EXT_memory_budget`. Vulkan evidence remains scoped to Vulkan allocations
and is not substituted for CUDA or HIP process memory. Native vendor APIs then
outrank CLI fallbacks for the same device. An authoritative budget with missing
process usage fails closed while keeping the missing value nullable. The final
`admissibleMb` is the smaller of the host and enforced
device envelopes. Missing device counters stay nullable and produce an explicit
host-only decision rather than a fabricated device capacity. NVIDIA admission
dynamically loads the driver-provided NVML library—without a
CUDA toolkit dependency—to identify the device and read physical and
current-process memory. `nvidia-smi` remains a lower-priority fallback. Under
Windows WDDM, NVML's unavailable process-memory sentinel remains `null`; it is
never converted into capacity. Linux AMD admission follows the same native-first
rule with AMD SMI. Its ABI major is validated before any versioned structure is
read, and incompatible libraries fall back to `amd-smi` JSON rather than risking
misinterpreted telemetry. Before allocating,
the worker converts an admitted decision into a short-lived cross-process
activation lease; concurrent loads cannot spend the same host or device
headroom, and dead-process leases are reclaimed. The current safe baseline is
4K context, batch/concurrency 1. When a matching content-free benchmark
calibration exists, the record also exposes its sample count, observed host and
device peaks, static estimate, and margin. Calibrated high-water marks may raise
the enforced peak but never lower the static estimate. The worker exits after
five idle minutes and terminates under critical host-memory pressure.

Provider id: `medousa-local` → `http://127.0.0.1:7421/v1`

---

## Capabilities & MCP

| Method | Path | SDK |
|--------|------|-----|
| GET | `/v1/capabilities` | `capabilities().list` |
| GET | `/v1/capabilities/{capability_id}` | `capabilities().get` |
| POST | `/v1/capabilities/reindex` | `capabilities().reindex` |
| GET | `/v1/mcp/gateway/status` | `mcp_gateway().status` |
| POST | `/v1/mcp/policy/evaluate` | `http().post` |

Setup: [mcp-gateway-setup.md](../mcp-gateway-setup.md)

---

## Manuscripts, models catalog, media, STT

| Method | Path |
|--------|------|
| GET/POST | `/v1/manuscripts` |
| GET/PATCH | `/v1/manuscripts/{manuscript_id}` |
| GET | `/v1/models/catalog` |
| GET | `/v1/models/capabilities` |
| POST | `/v1/models/catalog/refresh` |
| POST | `/v1/media/upload` |
| GET | `/v1/media/{media_id}` |
| GET | `/v1/stt/status` |
| POST | `/v1/stt/transcribe` |

Model capability records optionally include `reasoning`: `kind` (`effort`,
`budget`, `unsupported`, or `unknown`), `levels`, nullable `budgetMin`/`budgetMax`,
nullable `defaultLevel`, and `source`. These describe controls supported by the
selected provider/model and the daemon's installed adapter. ChatGPT account
catalog reasoning metadata takes precedence over verified fallback profiles.
Older cached records and unknown routes resolve conservatively to model default.
Interactive `reasoningEffort: "default"` omits the override; `"none"` means explicit
Off when supported; `"budget:N"` supplies an integer thinking budget. The daemon
omits incompatible inherited overrides before native inference.


See [extensions.md](extensions.md).

---

## Workflows & tool history

| Method | Path |
|--------|------|
| GET/POST | `/v1/workflows` |
| POST | `/v1/workflows/plan` |
| POST | `/v1/workflows/schedule` |
| GET | `/v1/workflows/{workflow_id}` |
| GET | `/v1/workflows/{workflow_id}/runs` |
| GET | `/v1/tool-history/slices` |
| POST | `/v1/workflows/from-slice` |

---

## Grapheme & Locus

| Method | Path |
|--------|------|
| POST | `/v1/grapheme/hooks/{work}/{source}` ([signed delivery](../guides/event-scripts.md); native workshop.interact, approved source, raw body up to 256 KiB) |
| POST | `/v1/grapheme/automation` ([local owner commands](../guides/event-scripts.md); native loopback, admin.execute, content.read and workspace.write) |
| GET | `/v1/grapheme/catalog` |
| POST | `/v1/grapheme/preview/validate` |
| POST | `/v1/grapheme/preview/dry-run` ([static preview](../guides/grapheme-preview.md)) |
| GET | `/v1/grapheme/modules` |
| GET | `/v1/grapheme/modules/{module_id}` |
| GET | `/v1/grapheme/modules/{module_id}/ops` |
| GET/PUT | `/v1/grapheme/allowlist` |
| GET/POST | `/v1/grapheme/scripts` |
| GET | `/v1/grapheme/scripts/{script_id}` |
| POST | `/v1/grapheme/compile` |
| POST | `/v1/grapheme/modules/load` |
| GET | `/v1/grapheme/lifecycle` |
| GET | `/v1/grapheme/lsp/workspace` |
| GET | `/v1/grapheme/lsp` (WebSocket) |
| POST | `/v1/grapheme/run` |
| GET | `/v1/locus/nodes` |
| GET | `/v1/locus/nodes/{sync_key}` |
| GET | `/v1/locus/tags` |

---

## Pairing (LAN / phone)

Invite generation and inspection routes require a local-app or paired bearer.
`POST /pair/init` and `POST /pair/verify` are the invite ceremony. The two
session-renewal routes are also bearer-free so an expired bearer can recover,
but require a bounded one-time challenge signed with the already-paired device
key. Pairing trust remains valid until revoked or its administrator-configured
hard/inactivity policy expires; access sessions are short-lived and rotate.

| Method | Path |
|--------|------|
| GET | `/qr` |
| GET | `/qr/image` |
| GET | `/qr.png` |
| POST | `/qr/rotate` |
| GET | `/pair/status` |
| GET | `/pair/iroh-ticket` |
| GET | `/pair/code` |
| POST | `/pair/init` |
| POST | `/pair/verify` |
| POST | `/pair/session/challenge` — begin proof-based session renewal |
| POST | `/pair/session/refresh` — rotate a short-lived bearer after device-key proof |
| GET | `/pair/heartbeat` |
| POST | `/pair/heartbeat` |
| PUT | `/pair/{pairing_id}/policy` — `admin.identity`; replace hard/inactivity expiration and expire the current access session |
| DELETE | `/pair/{pairing_id}` — `admin.identity`, or the paired bearer revoking itself |

Outbound daemon worker queries, mesh messages and pairing removal also renew an
expired paired bearer through the existing challenge/refresh routes. Renewal
proves the saved device key, verifies the issued credential with the pinned
workshop key, persists it privately, and retries the same rejected request once.
Only `401` with `code: "invalid_credential"` starts this flow; permission denials
are not renewed. Concurrent renewals share a rotation, and removed or revoked
pairings are never recreated automatically.

`POST /qr/rotate` accepts `profileId` or `profile_id`. That owner stays on the
active invite: `GET /qr`, `GET /qr/image`, `GET /qr.png`, and `medousa pair qr`
keep the `p` parameter when a used or expired invite is replaced. A completed
pairing stores the same profile on the device record. An explicit rotate that
omits the profile mints an unbound invite.

Cookbook: [mobile-and-lan.md](../cookbook/mobile-and-lan.md)

### Imported peer attachment locators

Successful inbound auto-imports on `POST /v1/peer/messages` clear the raw
`attachment` and retain an `attachmentResult` with recipient-local `artifactIds`
and vault-relative `vaultPaths`. These arrays contain only successfully written
items, using the actual IDs and paths returned by import (including renamed
collision targets), not the source bundle identifiers or paths mentioned in the
message body. Counts and the human-readable `summary` remain available. A
partially successful import exposes only its successful items. Failed imports
and outbound copies expose empty locator arrays. Older inbox records without
these additive fields deserialize as empty arrays; clients must not reconstruct
locators from their summary or body.

`ShareImportResult` also serializes `vaultNotePathMap` as source/recipient path
pairs and `artifactIdMap` as source/recipient ID pairs. Both include every
successful write, including unchanged identities; skipped or failed items have
no mapping. Reading a locator still requires the normal authenticated access to
the recipient workshop; it is not an additional filesystem or execution grant.

### Daemon-owned peer connections

Native clients send peer commands only to their selected daemon. The daemon owns
its canonical signing identity, outbound pairing credentials, session refresh,
LAN/Iroh transport, signed envelopes and local message history. Embedding that
daemon in a mobile application changes packaging, not authority. These routes
are native-only and require `admin.identity`; a paired peer cannot administer
another daemon's connections. Responses never expose outbound session tokens.

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/peers/connections` | Public connection summaries and inbound trust state |
| GET | `/v1/peers/snapshot` | Daemon-local peer conversations and imported attachment locators |
| POST | `/v1/peers/pair` | Pair outward using `{invite,url,name}`; requires a signed Medousa invite, uses daemon identity and peer role |
| POST | `/v1/peers/send` | Send `{workshopId,body}` through the daemon's authenticated connection |
| POST | `/v1/peers/share` | Export and send `{id,item,artifact,mode}` (`share`, `ask`, `bring`); optional `device` and `pairing` fence stale selections |
| POST | `/v1/peers/forget` | Remove exact `{id,device,pairing}` outbound credentials or revoke exact inbound trust |
| POST | `/v1/peers/policy` | Update exact inbound `{device,pairing,expires,idle}` trust; null clears a limit |
| POST | `/v1/peers/attachment` | Read a text preview using `{messageId,sinkKind,workshopId,item,artifact}`; validates stored recipient-local import locators |
| POST | `/v1/peers/read` | Mark a stored message read using `{messageId,sinkKind,workshopId}` |
| GET | `/pair/discover` | Owner-only LAN discovery alias; `/v1/lan/workshops` remains the canonical client route |

Snapshot messages use `sinkKind: "host"`; source selectors must have an empty or
omitted `workshopId`. Remote message selectors and client-supplied attachment
claims are rejected. A lost mutation acknowledgement is an unknown outcome and
is not retried automatically on another transport. Forgetting an outbound
connection does not revoke trust retained by the destination daemon. Existing
client-only portal credentials are not silently copied: pair outward from the
daemon explicitly. Unified browsing of remote daemon resources remains separate
from this connection ownership foundation.

### Peer execution policy administration

These native-only routes require `admin.execute` on the workshop whose inbound
authority is being edited. Execution policies scope `peer` pairings; a `portal`
uses its direct workshop role and does not have a peer execution policy to
configure:

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/peers/execution-policies` | List peer pairings and this workshop's effective inbound policy for each |
| GET | `/v1/peers/{device_id}/execution-policy` | Read one peer policy, including whether it is stored, a safe legacy mapping, or default-deny |
| PUT | `/v1/peers/{device_id}/execution-policy` | Replace one peer's preset/scopes/expiry and increment its policy revision |
| GET | `/v1/peers/execution-policy-audit?limit=100` | Read bounded policy-update and task-admission audit events |

`PUT` accepts `connected_only`, `assistant_work`, `sandboxed_work`,
`approved_projects`, or `custom` plus the corresponding optional scope fields.
The daemon synchronizes the coarse `task.request` transport bit only while at
least one execution scope is enabled; that bit still does not choose or grant a
particular lane. Reducing or revoking a scope cancels active remote workers that
require the removed authority; completed results retain the grant and policy
revision under which they ran.

The daemon rejects policy updates for portal pairings. Their role grants task
transport and direct worker admission without per-tool, per-project, or
agent-targeting allowlists. Peer pairings continue to use the configured
destination policy.

The `custom` policy keeps governed browser/computer tools in an explicit
`world` tool domain. Ordinary web search remains in `web`; granting Assistant
work or web access does not silently grant browser identity or desktop
control.

## Explicit daemon delegation

Daemon-owned outbound worker connections are managed separately from Home
portal pairings:

| Method | Route | Purpose |
|---|---|---|
| GET | `/v1/workers` | List worker identities owned by this daemon |
| POST | `/v1/workers/pair` | Redeem a destination pairing link as a new daemon identity |
| PUT | `/v1/workers/{id}` | Change this daemon's local name for a paired worker (`label`) |
| PUT | `/v1/workers/default` | Select a paired runtime, or clear it with a null `runtimeId` |
| DELETE | `/v1/workers/{id}` | Revoke the destination credential and remove the local worker |

These are local-admin operations. Credentials remain in the daemon's private
data directory; callers receive only sanitized connection metadata. Removing a
worker also clears a matching default delegation binding.

`GET /v1/execution-targets` returns the local authorized execution inventory.
The signed `POST /v1/mesh/execution-target` probe supplies the same sanitized
target entry for a paired destination. In addition to worker capabilities,
entries may advertise mechanical world-driver capability strings under
`world.browser.*` and `world.computer.*`. Those values describe colocated
drivers and never constitute authority. A peer destination includes them only
when its current directional policy admits Assistant or Coder work and the
explicit `world` tool domain. A portal destination advertises its available
worker and world capabilities from the direct portal role and local drivers.

`POST /v1/mesh/tasks` is a native-only daemon-to-daemon route. It requires an
authenticated pairing bearer and a signed mesh envelope whose sender and
recipient exactly match the paired identities. Peer pairings also require an
explicit `task.request` grant and are intersected with the destination's
directional peer-execution policy. A full portal receives task transport from
its pairing role and receives a destination-issued grant for the exact tools
and worlds in that worker request; peer allowlists do not apply. For legacy
peer installations with `task.request` but no stored execution policy, the
compatibility mapping still grants only the historical safe assistant domains
(`turn`, utility, and web).

The body carries a bounded Stasis `TurnGranted` request and versioned
`worker` specification. That specification preserves the local worker's intent,
task and acknowledgement, resolved Specialist snapshot, stage/model hints,
parent mode, Bot identity, route, placement, tool-round budget, and exact
requested tool names. The operation is idempotent under that Stasis turn
identity: the first exchange admits the canonical remote worker and later
exchanges observe the same work. Admission compiles an immutable, expiring
`taskExecutionGrant` that binds the pairing, origin/destination runtimes, parent
session, work/correlation identity, intent, exact effective tools, and tool
domains. Peer grants also carry the destination policy revision; portal grants
carry portal-role provenance. That grant is stored with the worker and returned
in the signed observation and terminal result. A Coder worker may carry either
an existing destination-owned project reference or an explicit `codeProjectSetup`
request with a title, brief, optional repository URL, and base ref. Only a portal
may admit projectless Coder setup. The destination creates or clones the project
on its own disk, binds it to the derived worker session, and adds the resulting
project identity to the durable task grant before starting the Coder worker.
Every response is an immediate signed `task.result` observation with `pending`,
`running`, or terminal state plus the remote execution, requested/resolved
runtime placement, parent runtime, task grant, and session-derivation
provenance. The destination rejects a request whose resolved runtime identity
does not name itself. The HTTP request is never held open for the lifetime of
the worker.

The source daemon keeps the bounded request, exact destination, and observation
schedule in its Stasis job. A suspended client can therefore replay the
identical exchange after restart and complete the original durable turn wait;
it does not create a new remote worker or a second task registry. Clearing the
default delegation binding affects later omitted-target spawns, not work that
already captured an exact destination.

`POST /v1/mesh/tasks/{work_id}/control` carries a signed, correlated `cancel`
or `steer` mutation. The destination verifies the original peer, pairing,
runtime, parent session, correlation, and task grant before touching the worker.
Steering is accepted only while the grant and worker are active. Its stable
`controlId` is durably deduplicated even after the worker drains the message;
cancellation is itself terminal and idempotent. Responses are signed
`task.result` observations from the exact destination runtime.

The model uses the same `cognition_workshop_query` and
`cognition_workshop_mutate` contract for local and bound-remote execution. A
remote `workshop.spawn` returns the source daemon's durable `work_id`
immediately and ends the foreground turn with a worker handoff receipt. On a
mobile source that must discover a bound remote target, the source first stores
the request and parent context locally, then returns `status: "queued"`,
`worker_queued: true`, `worker_spawned: false`, the `work_id`, and the requested
target; resolved placement remains `null` until discovery completes. A fresh
authenticated inventory pass resolves and authorizes one destination, and the
source checkpoints that exact route before dispatch. Retry uses the checkpointed
route, while the destination independently enforces its policy. Queued status is
available through `workshop.status`; canceling before dispatch prevents startup.
Remote discovery and worker startup do not hold the foreground request open.
An unavailable exact target on a local desktop still fails before enqueue; a
mobile remote request instead remains queued for bounded retry and eventually
reports failure if placement cannot be completed.
`workshop.status` observes that same source ticket. Terminal output is committed
once to the initiating session and emitted as worker synthesis on the original
chronological turn stream; Home does not own a polling or result-merging loop.

Pairing does not enable this route. The source daemon also needs a separate,
revocable delegation binding created by an explicit user action. Binding sends
no traffic, does not select a portal, and does not merge either workshop's
session catalog. During the single-binding migration, an omitted execution
target is translated at workshop ingress into an exact bound-runtime selection;
the transport adapter no longer chooses a hidden default.

## Local credential operations

These native-only administration routes require `admin.identity`. They never
return bearer secrets.

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/admin/local-credentials` | Credential ids/generations/status plus bounded lifecycle diagnostics |
| POST | `/v1/admin/local-credentials/{name}/rotate` | Install the next generation and revoke the old one |
| DELETE | `/v1/admin/local-credentials/{name}` | Revoke one first-party client credential |

Supported names are `home-local`, `medousa-cli`, and `medousa-tui`. Successful
rotation/revocation affects new requests immediately and closes matching
long-lived daemon streams.

---

## Integration patterns

**Sync ask:**

```bash
medousa-cli daemon-ask "Summarize open risks" --daemon-url http://127.0.0.1:7419
```

**Async job:**

1. `POST /v1/jobs/ask`
2. Poll `GET /v1/jobs/{id}/result`

**Streaming chat:**

1. `POST /v1/interactive/turn`
2. `GET` the returned `stream_url` as SSE. Use
   `Accept: text/event-stream; medousa-version=3` for native chronological
   facts, `medousa-version=2` for the typed compatibility envelope, or the
   unversioned media type for v1. All retain `?since=<seq>` replay semantics.

More: [integrate-without-the-app.md](../cookbook/integrate-without-the-app.md)

### Resource reference context

`HostTurnContext.references` is an optional list of typed `TurnResourceReference`
values: `vault_note` (exact `root_id`, `path`, title, optional captured selection),
`code_project` (`work_id`, title), or `creative_selection` (document ID, title,
selected IDs, optional immutable `snapshot_id`). References belong to the
receiving workshop, remain advisory, and neither grant access nor establish a
Code binding. Use the existing binding endpoint for an explicit binding action.
The daemon bounds this context and preserves it as a separate turn part; the
current runtime projects its guidance independently from the human prompt.

`EnqueueAskRequest.host_context` carries the same metadata for background Work
requests. `cognition_store_read` actions `vault.read` and `vault.search` accept
`root_id` to read or search that configured vault without changing the active
editing root. Qualified reads enforce vault-relative paths and no-follow file
access; a stale or unknown root fails instead of falling back to another vault.
The `vault.write`, `vault.move`, and `vault.delete` store actions accept the same
`root_id`. When omitted, an exact note reference supplies its root; references to
the same path in multiple vaults require an explicit root. Reads return
`note_version` for write `if_match` checks. Mutations use the existing durable
vault transaction service and never change the active editing root.

Engines supporting these references advertise `turn.resource_references.v1` in
the health runtime descriptor. Home checks this before submitting resource-bound
turns or Work requests: older engines would otherwise ignore new fields and
could read the active vault instead of the referenced one.
