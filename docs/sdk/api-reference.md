# Medousa SDK — API reference

**Audience:** integrator

Full overview: [README.md](README.md). HTTP routes: [../engine/http-api.md](../engine/http-api.md).

Declared-router publication: [`../../sdk-contract/openapi.json`](../../sdk-contract/openapi.json) (regenerated from `DeclaredRouter`; validated by `scripts/check-api-contract.sh`). SDK helpers expand generated operation IDs rather than embedding `/v1` paths.

Rust async methods require `medousa-sdk` feature `async` (default). SSE requires `sse` (default). Python is async-first with accessor-based sync client.

---

## `health()`

| Method | HTTP | Response type |
|--------|------|---------------|
| `get()` | `GET /v1/health` | `HealthResponse` |

`HealthResponse.runtime` is a required `DaemonRuntimeDescriptor` containing the
responder's workshop authority, build, contract/schema revisions, deployment
target, and capabilities. Rust, Python, and TypeScript clients use protected
`GET /v1/health` and return their typed compatibility error when the descriptor
is absent, reports schema revision zero, or uses a different daemon contract
revision.

---

## `http()`

Generic JSON escape hatch when no typed wrapper exists.

| Method | HTTP |
|--------|------|
| `get<T>(path)` | GET |
| `get_query<T>(path, query)` | GET with query |
| `post<T, B>(path, body)` | POST |
| `post_empty<T>(path)` | POST empty body |
| `put<T, B>(path, body)` | PUT |
| `patch<T, B>(path, body)` | PATCH |
| `delete<T>(path)` | DELETE |

For `POST /v1/sessions/shell/{id}/signal`, a 404 with matching
`details.session_id`, `details.signal: "interrupt"` and
`details.signal_sent: false` confirms that this interrupt was skipped.
Check process status separately before assuming the command has exited.
See [terminal controls](../engine/coding-engine.md#turn-owned-coder-ptys-sidecar-revision-8).

Forge undertaking custody and governed source/workspace operations currently use
this generic HTTP client rather than a dedicated typed SDK accessor. See the
[Forge engine guide](../engine/forge.md) and the
[HTTP route index](../engine/http-api.md#forge-undertakings).
`POST /v1/forge/projects` creates and provisions a blank or existing-repository
project without a chat session. `GET /v1/forge/items` and
`GET /v1/forge/items/{work_id}` list and inspect projects. The product CLI
exposes these as `medousa project create|list|inspect` on the workshop daemon.

Native computer-driver discovery, observation, and semantic actions also
use this generic client for now. Call `GET /v1/computer/drivers`, preflight the
selected driver, then pass the returned `preflight.session_id` to its `observe`
route. An action must echo the observation generation, revision, and element
reference from that latest snapshot, and the node must advertise that action.
Supported semantics are press, focus, set value, show menu, increment,
decrement, and scroll to visible. `set_value` alone takes a bounded `value`.
Set `allow_high_risk=true` only when the operator explicitly requested an
action on a target classified as sensitive or effectful. The daemon derives the
governed desktop resource, rejects stale or disabled targets, consumes the
snapshot fence before dispatch, and never retries an ambiguous action. Observe
again before the next mutation. Native clients may use `watch` for one bounded,
redacted focused-window frame and `control` to take or return a generation-fenced
human lease; neither route talks to the sidecar directly.
See [Native computer drivers](../engine/http-api.md#native-computer-drivers).

Daemon worker pairing uses generated operations `workers.get`,
`workers.pair.post`, `workers.by_id.put`, `workers.default.put`, and
`workers.by_id.delete`. These
local-admin operations intentionally have no typed SDK accessor yet; native
hosts may call them through `http()` while keeping pairing credentials inside
the daemon. Home portal pairing is a separate identity and transport.

Daemon delegation uses the generated native-only operation
`mesh.tasks.post`. Application clients should not construct it directly: the
daemon owns Stasis turn identity, bounded context, retries, and provenance,
while the native host supplies the paired signed transport. The operation is a
replay-safe submit-or-observe exchange: it returns immediately with remote
worker state plus parent/requested/resolved runtime provenance, and the daemon's
durable Stasis job repeats it until terminal. The destination validates that the
resolved runtime identity names itself before admission.
The model-facing workshop tools return a source-owned `work_id` immediately;
status and cancellation address that same durable ticket. Completion rejoins
the initiating session through the daemon's chronological worker handoff and
synthesis events, not through an application-client polling contract.

---

## Governed-world review

Generated operation ids `worlds.timeline.get`, `worlds.evidence.get`,
`worlds.recipes.derive.get`, and `worlds.recipes.run.post` expose the
authenticated causal review and governed execution surface. Until dedicated
accessors land, use `http().get_query(...)` or `http().post(...)` with the
generated path template. `WorldEvidenceResponse` is a bounded metadata-only
projection of failures and sensitive effects; consult the timeline sequence it
references for the separately redacted summary. Recipe derivation returns
`WorldRecipeDeriveResponse` only for a fully confirmed trace. Its operations
are semantic templates and carry neither action values nor reusable world
authority.

`WorldRecipeRunRequest` binds that server-derived identity to exact destination
worlds, a durable run id, explicit operator approval, fresh per-operation
inputs, and any required confirmations. `WorldRecipeRunResponse` returns only
confirmed step provenance or a typed stop; it never returns supplied values or
resolved driver refs. Every step re-observes, resolves exact semantics, and
obtains fresh admission at the destination.

---

## `ingest()`

| Method | HTTP | Types |
|--------|------|-------|
| `post(request)` | `POST /v1/ingest` | `IngestRequest` → `IngestResponse` |

---

## `local_models()`

| Method | HTTP | Types |
|--------|------|-------|
| `hardware()` | `GET /v1/local/hardware` | `LocalHardwareResponse` |
| `catalog()` | `GET /v1/local/catalog` | `LocalCatalogResponse` |
| `list()` | `GET /v1/local/models` | `LocalModelsResponse` |
| `engine_status()` | `GET /v1/local/engine/status` | `LocalEngineStatus` |
| `start_download(model_id)` | `POST /v1/local/models/download` | `LocalModelDownloadResponse` |
| `remove_model(model_id)` | `DELETE /v1/local/models/{id}` | JSON |
| `download_status(job_id)` | `GET /v1/local/models/download/{job_id}` | `ModelDownloadProgress` |
| `download_events(job_id)` | SSE `GET .../events` | `ModelDownloadProgress` stream |

---

## `jobs()`

| Method | HTTP | Types |
|--------|------|-------|
| `enqueue_ask(request)` | `POST /v1/jobs/ask` | `EnqueueAskRequest` → `EnqueueResponse` |
| `result(job_id)` | `GET /v1/jobs/{id}/result` | `JobResultResponse` |
| `report(job_id)` | `GET /v1/jobs/{id}/report` | `JobReportResponse` |
| `enqueue_report(request)` | `POST /v1/jobs/report` | `EnqueueReportRequest` |
| `enqueue_prompt(request)` | `POST /v1/jobs/prompt` | `EnqueuePromptRequest` |
| `complete_actions(job_id, request)` | `POST .../complete-actions` | `AskJobCompleteActionsRequest` |
| `archive(job_id, request)` | `POST .../archive` | `ArchiveAskJobRequest` |

Set `EnqueueAskRequest.idempotency_key` and reuse it for retries of the same
request. A matching retry returns the original job ID while its record is
retained; a changed request with the same key returns `409 Conflict`. The key is
scoped to the authenticated principal on the connected workshop.

---

## `recurring()`

| Method | HTTP | Types |
|--------|------|-------|
| `register_prompt(request)` | `POST /v1/recurring/prompt` | `RegisterRecurringPromptRequest` |
| `list()` | `GET /v1/recurring` | `RecurringListResponse` |
| `update(recurring_id, request)` | `PATCH /v1/recurring/{id}` | `UpdateRecurringRequest` |
| `delete(recurring_id)` | `DELETE /v1/recurring/{id}` | `DeleteRecurringResponse` |
| `runs(recurring_id)` | `GET .../runs` | `RecurringRunsResponse` |
| `delivery_status(recurring_id)` | `GET .../delivery` | `RecurringDeliveryResponse` |

---

## `sessions()`

| Method | HTTP | Types |
|--------|------|-------|
| `create(request)` | `POST /v1/sessions` | `CreateSessionRequest` → `CreateSessionResponse` |
| `list(limit)` | `GET /v1/sessions?limit=` | `SessionHistoryListResponse` |
| `list_page(request)` | `GET /v1/sessions?include_sidebar=true&q=&cursor=` | Rust async and blocking. Python accepts `include_sidebar=True` on `list`. TypeScript accepts `includeSidebar: true` on `sessions` and `sessionsPage`. |
| `search_transcripts(query, limit)` | `GET /v1/sessions/search?q=&limit=` | `SessionTranscriptSearchResponse` |
| `derive(request, idempotency_key)` | `POST /v1/sessions/derive` | `DeriveSessionResponse` |
| `history(session_id)` | `GET /v1/sessions/{id}/history` | `SessionHistoryResponse` |
| `history_page(session_id, limit, cursor)` | `GET /v1/sessions/{id}/history?limit=&cursor=` | `SessionHistoryResponse` |
| `set_display_name(session_id, name)` | `PUT /v1/sessions/{id}/name` | `SessionSetDisplayNameRequest` |
| `agent_mode(session_id)` | `GET /v1/sessions/{id}/agent-mode` | `SessionAgentModeResponse` |
| `set_agent_mode(session_id, request)` | `PUT /v1/sessions/{id}/agent-mode` | Persist a session selection or task lease |
| `clear_agent_mode(session_id, scope)` | `DELETE /v1/sessions/{id}/agent-mode` | Clear a session selection or task lease |
| `agent_mode_proposals(session_id)` | `GET /v1/sessions/{id}/agent-mode/proposals` | List pending and resolved mode suggestions |
| `decide_agent_mode_proposal(session_id, proposal_id, accept)` | `PUT /v1/sessions/{id}/agent-mode/proposals/{proposal_id}` | Accept or deny a pending suggestion |
| `code_binding(session_id)` | `GET /v1/sessions/{id}/code-binding` | Read the conversation's shared Forge undertaking |
| `set_code_binding(session_id, work_id)` | `PUT /v1/sessions/{id}/code-binding` | Bind Home and editor surfaces to the same undertaking |
| `clear_code_binding(session_id)` | `DELETE /v1/sessions/{id}/code-binding` | Remove the shared undertaking binding |
| `start_code_project(session_id, request)` | `POST /v1/sessions/{id}/code-project` | Create, provision, and bind a repository-backed or blank project |
| `append_turn(session_id, request)` | `POST /v1/sessions/{id}/turns` | `SessionAppendTurnRequest` |
| `delete(session_id)` | `DELETE /v1/sessions/{id}` | `SessionDeleteResponse` |
| `list_turns(session_id)` | `GET /v1/sessions/{id}/turns` | `SessionHistoryResponse` |
| `active_turn(session_id)` | `GET .../active-turn` | active turn ticket |
| `cancel_active_turn(session_id)` | `POST .../active-turn` | cancel |

History methods return `TranscriptEntry` items in
`SessionHistoryResponse.turns`. Role, content, timestamp, parts, and other
legacy turn fields remain top-level. `entry_id` and one-based `entry_seq`
provide durable transcript coordinates; `caused_by` and `source` carry
execution and derivation provenance when known.
`history` retains the complete-history behavior. `history_page` returns the
latest page in chronological order; continue with `next_cursor` to request
older pages until the cursor is absent.
`CreateSessionResponse.authority_id` and
`SessionHistoryResponse.authority_id` are required. If either is absent, the
async SDK probes canonical health on that same transport and returns a typed
compatibility error naming the responder build when available.

`derive` is the generic context-materialization primitive used by fork, bounded
worker context, and future work-context flows. Source ranges are ordered and
contain committed transcript coordinates. The SDK sends `idempotency_key` as
the required `Idempotency-Key` header; retain the same key when retrying an
uncertain request outcome.

`delete` is complete only when `response.status == "complete"` and
`response.deleted` is true. Retry the same session ID for
`retryable_partial`; the daemon reuses `deletion_id` and replaces successful
per-surface results. Raw HTTP clients can query
`GET /v1/session-deletions/{deletion_id}`.

---

## `bots()`

| Method | HTTP | Types |
|--------|------|-------|
| `list()` | `GET /v1/bots` | `BotListResponse` |
| `create(request)` | `POST /v1/bots` | `CreateBotRequest` -> `BotOpenResponse` |
| `get(bot_id)` | `GET /v1/bots/{id}` | `BotProfile` |
| `update(bot_id, request)` | `PUT /v1/bots/{id}` | `UpdateBotRequest` -> `BotProfile` |
| `set_archived(bot_id, request)` | `PUT /v1/bots/{id}/archive` | `SetBotArchivedRequest` -> `BotProfile` |
| `duplicate(bot_id, request)` | `POST /v1/bots/{id}/duplicate` | `DuplicateBotRequest` -> `BotOpenResponse` |
| `open(bot_id)` | `POST /v1/bots/{id}/open` | `BotOpenResponse` |
| `session(session_id)` | `GET /v1/sessions/{id}/bot` | `SessionBotResponse` |
| `bind_session(session_id, request)` | `PUT /v1/sessions/{id}/bot` | `SetSessionBotRequest` -> `SessionBotResponse` |
| `unbind_session(session_id)` | `DELETE /v1/sessions/{id}/bot` | `SessionBotResponse` |

The accessor is available on Rust async and blocking clients and on Python
async and sync clients. Bot updates and archive transitions require the current
profile revision. `open` returns the durable primary conversation, creating a
replacement only when the previous primary binding was explicitly removed.

The external-agent Bot job path is exposed by the app and
product CLI: `medousa ask "prompt" --bot NAME`. Its local daemon endpoints are
`POST /v1/bots/ask`, `GET /v1/bots/ask/{job_id}`, and
`POST /v1/bots/ask/{job_id}/cancel`; the SDK `bots()` accessor does not wrap
this job workflow. `request_id` is scoped to the authenticated profile, and a
retry with the same ID must carry the same payload. `agent` accepts `codex`,
`cursor`, and `hermes`. An optional `session_id` attaches the request to an
owned conversation bound to the selected Bot; results remain in that transcript.

---

## `prompt_stashes()`

| Method | HTTP | Types |
|--------|------|-------|
| `list()` | `GET /v1/prompt-stashes` | `PromptStashListResponse` |
| `create(request)` | `POST /v1/prompt-stashes` | `CreatePromptStashRequest` → `PromptStash` |
| `delete(stash_id)` | `DELETE /v1/prompt-stashes/{id}` | `DeletePromptStashResponse` |

These methods manage user-created composer stashes on the workshop authority.
They do not expose or replace a client's automatic local draft recovery.
Structured draft content may include media and mode/model hints; optional
context references remain subject to session and manifest authorization when
applied.

---

## `interactive()`

| Method | HTTP | Types |
|--------|------|-------|
| `start_turn(request)` | `POST /v1/interactive/turn` | `InteractiveTurnRequest` → `InteractiveTurnResponse` |
| `stream(stream_url)` | SSE from `stream_url` | `InteractiveTurnStreamEvent` stream |
| `stream_v3(stream_url)` | native chronological SSE from `stream_url` | `TurnStreamEnvelopeV3` stream |
| `stream_v2(stream_url)` | negotiated SSE from `stream_url` | `TurnStreamEnvelopeV2` stream |
| `stream_turn(request)` | start + SSE | combined helper |
| `stream_reconnecting_v3(stream_url)` | native chronological SSE with `?since=` replay | `TurnStreamEnvelopeV3` stream (recommended) |
| `stream_reconnecting_v3_with_policy(stream_url, policy)` | native chronological SSE with custom `ReconnectPolicy` | `TurnStreamEnvelopeV3` stream |
| `stream_turn_reconnecting_v3(request)` | start + native chronological reconnecting SSE | combined helper (recommended) |
| `stream_reconnecting_v2(stream_url)` | negotiated compatibility SSE with `?since=` replay | `TurnStreamEnvelopeV2` stream |
| `stream_reconnecting_v2_with_policy(stream_url, policy)` | negotiated SSE with custom `ReconnectPolicy` | `TurnStreamEnvelopeV2` stream |
| `stream_turn_reconnecting_v2(request)` | start + typed reconnecting SSE | combined compatibility helper |
| `stream_reconnecting*`, `stream_turn_reconnecting` | legacy SSE replay | frozen `InteractiveTurnStreamEvent` compatibility helpers |
| `cancel(session_id)` | `POST /v1/sessions/{id}/active-turn` | cancel active turn |

Set `InteractiveTurnRequest.code_project_setup_authorized` only after the
principal explicitly chooses a client action that allows unbound Coder to
choose, bind, or create a project. It does not expand authority on bound or
non-Coder turns, and it is stored separately from the human prompt.

**Client helpers** (`stream_reconnecting*`, `stream_turn_reconnecting*`) are not separate HTTP routes — they track `event.seq`, reconnect with `?since=<last_seq>`, and apply bounded backoff + overlap guard. See `medousa_sdk::ReconnectPolicy` and `medousa_sdk::stream_path_with_since`.

Both Rust (`sse` feature) and Python ship built-in SSE clients — [interactive-streaming.md](interactive-streaming.md).

The dependency-free TypeScript `@medousa/client` exposes
`streamTurnV2(response, options)` as its recommended start-response +
reconnecting stream helper. It negotiates the v2 media type and yields
`TurnStreamEnvelopeV2`. Conversation surfaces should use
`createTurnStreamProjectionState()` with `projectTurnStreamEvent()` for the
shared exhaustive projection, and may use `isTurnStreamTerminal()` or
`isBackgroundHandoffEvent()` for control flow. The older `streamTurn()` method
is a frozen v1 compatibility adapter for the support window, not a first-party
extension point.

---

## External-surface client tools

Browser, editor, and vault hosts can register tools that remain implemented in
their native runtime while the daemon owns the agent turn. The dependency-free
TypeScript adapter exposes these helpers directly; other SDKs can use the HTTP
routes below.

| Method | HTTP | Purpose |
|--------|------|---------|
| `registerClient(request)` | `POST /v1/clients/register` | Advertise surface-scoped tool definitions |
| `nextClientToolRequest(client_id, wait_ms)` | `GET /v1/clients/{client_id}/tools/next` | Long-poll an invocation |
| `completeClientToolRequest(client_id, request_id, result)` | `POST /v1/clients/{client_id}/tools/{request_id}/result` | Return output or an error |

The client-pull bridge is designed for hosts that cannot accept inbound
connections. Registrations and pending calls are bounded; only read-only
browser snapshot support is currently shipped.

---

## `agents()`

Hot-swappable external agent runtimes: Cursor, Codex, Hermes, Claude Code, Devin, Pi, Muse Code, and Hades. Native Medousa turns stay on `interactive()` / turn tickets. See [ADR-008](../architecture/decisions/adr-008-hot-swappable-agent-runtime.md).

| Method | HTTP | Types |
|--------|------|-------|
| `list_runtimes()` | `GET /v1/agents/runtimes` | `AgentRuntimeListResponse` |
| `create_session(request)` | `POST /v1/agents/sessions` | `CreateAgentSessionRequest` → `CreateAgentSessionResponse` |
| `prompt(id, request)` | `POST /v1/agents/sessions/{id}/prompt` | `AgentSessionPromptRequest` → `AgentSessionPromptResponse` |
| `stream(stream_url)` | `GET …/stream` (SSE) | `InteractiveTurnStreamEvent` |
| `stream_session(request)` | create + SSE | combined helper |
| `cancel(id)` | `POST /v1/agents/sessions/{id}/cancel` | `CancelAgentSessionResponse` |
| `list_permission_requests(status?, limit?)` | `GET /v1/agents/permission-requests` | `AgentPermissionRequestListResponse` |
| `approve_permission(id, request)` | `POST …/approve` | `AgentPermissionResolveResponse` |
| `deny_permission(id, request)` | `POST …/deny` | `AgentPermissionResolveResponse` |
| `list_secret_requests(status?, limit?)` | `GET /v1/agents/secret-requests` | `AgentSecretRequestListResponse` |
| `fulfill_secret_request(id, request)` (Rust) / `fulfill_secret_request(id, value, resolved_by=…)` (Python) | `POST …/fulfill` | write-only value → `AgentSecretResolveResponse` |
| `deny_secret_request(id, request)` (Rust) / `deny_secret_request(id, resolved_by=…)` (Python) | `POST …/deny` | `AgentSecretDenyRequest` → `AgentSecretResolveResponse` |

Session responses expose negotiated, supported `capabilities` and runtime
`config_options`. Image/audio flags remain false while prompts are text-only.
For an agent's exact permission/selection choice, set `option_id` on
`AgentPermissionResolveRequest` and use `approve_permission`; the ID is forwarded
unchanged, including rejection options. Use `deny_permission` to cancel the
request. Omit `option_id` only for legacy binary approval. Runtime availability
and authentication refer to the connected workshop, not the SDK client's host.

`AgentSecretFulfillRequest.value` is write-only credential material. Move it
directly into the request and do not log, clone, cache, or add it to a chat
turn. Only native trusted clients can call these routes. Inspect
`AgentSecretRequestRecord.backend` and `allowed_hosts` when presenting the
approval: OpenShell values are provisioned into a provider, while Grapheme
values authorize one in-memory run against the listed exact HTTPS authorities.

`CreateAgentSessionRequest` and `AgentSessionPromptRequest` accept an optional
`CodeIntentContext`. Prefer it over embedding workspace paths, selections, or
diagnostics into provider-specific prompt text.

For a conversation in Coder mode, `create_session` requires the bound Forge
`work_id` and returns `409 Conflict` when it is absent. General-mode external
agent chats may remain unbound.

### Native ChatGPT account connection

The generated operations expose the native-only, service-admin account surface:

| HTTP | Types |
|------|-------|
| `GET /v1/auth/chatgpt` | `ChatGptOAuthStatusResponse` |
| `POST /v1/auth/chatgpt/begin` | `BeginChatGptOAuthRequest` → `BeginChatGptOAuthResponse` |
| `POST /v1/auth/chatgpt/complete` | `CompleteChatGptOAuthRequest` → `CompleteChatGptOAuthResponse` |
| `POST /v1/auth/chatgpt/select` | `SelectChatGptAccountRequest` → `ChatGptOAuthStatusResponse` |
| `POST /v1/auth/chatgpt/refresh` | `ChatGptOAuthStatusResponse` |
| `GET /v1/auth/chatgpt/models` | `ChatGptModelListResponse` |
| `DELETE /v1/auth/chatgpt` | `DisconnectChatGptOAuthResponse` |

A native host chooses `auth_method`: `codex_legacy` (the app's default for new
connections) or `registered`. Omission preserves a saved connection's method,
or registered OAuth for existing HTTP clients. Legacy requires a listener at
`http://127.0.0.1:1455/auth/callback` or port 1457; registered OAuth uses
`127.0.0.1` with an explicit port and `/oauth/callback`. Pass the
exact `redirect_uri` to `begin`, open the authorization URL in the system
browser, and submits the callback URL to `complete` once. Keep URLs out of logs
and browser JavaScript. The daemon owns PKCE, verified identity, protected
credentials, and serialized token refresh. Select saved connections by their
opaque `client_id`; each retains its `auth_method`, and metadata contains no
tokens. Existing registered connections stay registered. To use legacy, create
another connection instead of reusing a registered token. Check `plan_usage_enabled` before using
account models. See [HTTP authentication details](../engine/http-api.md#native-chatgpt-account-authentication)
for recovery, retained registrations, and migration behavior.

---

## `runtime()`

The generated `execution_targets.get` operation returns the sanitized target
inventory. Capability values beginning with `world.browser.` or
`world.computer.` describe destination-local driver mechanics; callers must
not treat them as grants. Signed peer inventory is already filtered by the
destination's current execution policy.

| Method | HTTP | Types |
|--------|------|-------|
| `agent_modes()` | `GET /v1/agent-modes` | `AgentModeListResponse` |
| `agent_mode_transition_policy()` | `GET /v1/agent-modes/policy` | Read proposal timeout and auto-accept policy |
| `set_agent_mode_transition_policy(policy)` | `PUT /v1/agent-modes/policy` | Update proposal timeout and auto-accept policy |
| `artifact_command(request)` | `POST /v1/runtime/artifact/command` | `ArtifactCommandRequest` |
| `artifact_fetch(request)` | `POST /v1/runtime/artifact/fetch` | `ArtifactFetchRequest` |
| `artifact_write(request)` | `POST /v1/runtime/artifact/write` | `ArtifactWriteRequest` |
| `artifact_delete(request)` | `POST /v1/runtime/artifact/delete` | `ArtifactDeleteRequest` |
| `artifact_list_ui(request)` | `POST /v1/runtime/artifact/list-ui` | `ArtifactListUiRequest` |
| `config_command(request)` | `POST /v1/runtime/config/command` | `RuntimeConfigCommandRequest` |
| `stage_route_command(request)` | `POST /v1/runtime/stage-route/command` | `StageRouteCommandRequest` |

---

## `capabilities()`

| Method | HTTP | Types |
|--------|------|-------|
| `list()` | `GET /v1/capabilities` | `CapabilityListResponse` |
| `get(capability_id)` | `GET /v1/capabilities/{id}` | `CapabilityResolveResponse` |
| `reindex()` | `POST /v1/capabilities/reindex` | JSON |

---

## `mcp_gateway()`

| Method | HTTP |
|--------|------|
| `status()` | `GET /v1/mcp/gateway/status` |

---

## `budget()`

| Method | HTTP | Types |
|--------|------|-------|
| `list(pending_only)` | `GET /v1/turns/budget-requests?...` | `TurnBudgetRequestListResponse` |
| `get(request_id)` | `GET /v1/turns/budget-requests/{id}` | `TurnBudgetRequestResponse` |
| `approve(request_id, body)` | `POST .../approve` | `TurnBudgetApproveRequest` |
| `deny(request_id, body)` | `POST .../deny` | `TurnBudgetDenyRequest` |

---

## `vault()`

| Method | HTTP | Types |
|--------|------|-------|
| `list_roots()` | `GET /v1/vault/roots` | `VaultRootsResponse` |
| `add_root(request)` | `POST /v1/vault/roots` | `VaultAddRootRequest` |
| `set_active_root(request)` | `PUT /v1/vault/active` | `VaultSetActiveRootRequest` |
| `list_notes(query)` | `GET /v1/vault/notes` | `VaultNotesListResponse` |
| `create_note(request)` | `POST /v1/vault/notes` | `VaultWriteRequest` |
| `move_note(request)` | `POST /v1/vault/move` | `VaultMoveRequest` → `VaultWriteResponse`; root-qualified journaled rename/move |
| `get_note(path)` | `GET /v1/vault/notes/{path}` | `VaultNoteContentResponse` |
| `update_note(path, request)` | `PUT /v1/vault/notes/{path}` | `VaultWriteRequest` |
| `delete_note(path)` | `DELETE /v1/vault/notes/{path}` | `VaultDeleteResponse` |
| `list_tags(query)` | `GET /v1/vault/tags` | `VaultTagsListResponse` |
| `search(query)` | `GET /v1/vault/search` | `VaultSearchResponse` |
| `list_changes(query)` | `GET /v1/vault/changes` | `VaultChangesResponse` |
| `backlinks(query)` | `GET /v1/vault/backlinks` | `VaultBacklinksResponse` |

---

## `data()`

| Rust method | HTTP | Response type |
|-------------|------|---------------|
| `connections()` | `GET /v1/data/connections` | `DataConnections` |
| `register(&request)` | `POST /v1/data/connections` | `DataConnection` |
| `register_sql_server(&request)` | `POST /v1/data/connections` | `DataConnection` |
| `register_postgres(request)` | `POST /v1/data/connections` | `DataConnection` |
| `run(&request)` | `POST /v1/data/run` | `DataResult` |
| `cancel(&request)` | `POST /v1/data/cancel` | `DataChanged` |
| `set_agent_grant(&grant)` | `POST /v1/data/agent-grant` | `DataChanged` |
| `revoke(id)` | `DELETE /v1/data/connections/{id}` | `DataChanged` |

Pass a `DataRegisterRequest` with the absolute path of a SQLite file on the
workshop; it is read in place and read-only. Pass a `DataSqlServerRegisterRequest` or `DataPostgresRegisterRequest` over the
local workshop connection. Set `trust_server_certificate` to `true` for a
self-signed development server you control. Use the returned connection ID for
operations and a fresh UUID per run. The
[Data Workbench guide](../guides/data-workbench.md) covers login, TLS, and result
limits.

## `calendar()`

| Method | HTTP | Types |
|--------|------|-------|
| `list_events(query)` | `GET /v1/calendar/events` | `CalendarListResponse` |
| `create_event(request)` | `POST /v1/calendar/events` | `CalendarWriteRequest` → `CalendarWriteResponse` |
| `update_event(uid, request)` | `PUT /v1/calendar/events/{uid}` | `CalendarWriteRequest` → `CalendarWriteResponse` |
| `delete_event(uid, query?)` | `DELETE /v1/calendar/events/{uid}` | `CalendarDeleteResponse` |
| `import_ics(request)` | `POST /v1/calendar/import` | `CalendarImportRequest` → `CalendarImportResponse` |
| `export(query?)` | `GET /v1/calendar/export` | `CalendarExportResponse` |

---

## `environment()`

| Method | HTTP | Types |
|--------|------|-------|
| `get_spec(profile_id?)` | `GET /v1/environment/spec` | `EnvironmentSpecResponse` |
| `put_spec(request)` | `PUT /v1/environment/spec` | `EnvironmentSpecPutRequest` |
| `get_status(...)` | `GET /v1/environment/status` | `EnvironmentStatusResponse` |
| `validate_spec(request)` | `POST /v1/environment/spec/validate` | `EnvironmentValidateRequest` |
| `propose_spec(request)` | `POST /v1/environment/spec/propose` | `EnvironmentSpecPutRequest` |
| `get_pending(profile_id?)` | `GET /v1/environment/spec/pending` | `EnvironmentPendingResponse` |
| `dismiss_pending(profile_id?)` | `DELETE /v1/environment/spec/pending` | — |
| `apply_pending(profile_id?)` | `POST /v1/environment/spec/pending/apply` | `EnvironmentSpecResponse` |
| `stream_spec(...)` | SSE `GET /v1/environment/spec/stream` | `EnvironmentStreamEvent` |

`EnvironmentSpec.nav` is optional `EnvironmentNavigation` metadata shared by shells:
ordered `botPins`, hex-color `botAccents`, and optional `nativeOrder`/`nativeHidden`
for native-only rail destinations. Preserve it when replacing unrelated canvas
configuration. See [the navigation contract](../engine/http-api.md#environment-canvas)
for limits, profile/workshop scope, and the full-spec PUT concurrency caveat.

Incremental patch ops (`remove_custom_surface`, `remove_component`, etc.) are agent-internal via `cognition_environment_patch`. SDK integrators use `put_spec` for full spec replace.

---

## `components()`

| Method | HTTP | Types |
|--------|------|-------|
| `liquid_state_get(session_id, message_id, node_id, instance_id)` | `GET /v1/sessions/{session_id}/liquid-state/{message_id}/{node_id}/{instance_id}` | `LiquidComponentStateResponse` |
| `liquid_state_put(session_id, message_id, node_id, instance_id, request)` | `PUT /v1/sessions/{session_id}/liquid-state/{message_id}/{node_id}/{instance_id}` | `PutLiquidComponentStateRequest` → `LiquidComponentStateResponse` |
| `store_get(component_id, ...)` | `GET /v1/components/{id}/store` | `ComponentStoreGetResponse` |
| `store_set(component_id, key, request)` | `PUT /v1/components/{id}/store?key=` | `ComponentStoreSetRequest` |
| `store_list_keys(component_id, ...)` | `GET /v1/components/{id}/store/keys` | `ComponentStoreListResponse` |
| `store_get_key(component_id, key, ...)` | `GET /v1/components/{id}/store/{key}` | `ComponentStoreGetResponse` |
| `store_put_key(component_id, key, request)` | `PUT /v1/components/{id}/store/{key}` | `ComponentStoreSetRequest` |
| `store_delete_key(component_id, key, ...)` | `DELETE /v1/components/{id}/store/{key}` | `ComponentStoreDeleteResponse` |
| `runtime_tail_events(component_id, ...)` | `GET /v1/components/{id}/runtime/events` | `ComponentRuntimeEventsTailResponse` |
| `runtime_append_events(component_id, request)` | `POST /v1/components/{id}/runtime/events` | `ComponentRuntimeEventsRequest` |
| `runtime_complete_probe(component_id, probe_id, request)` | `POST .../probe/{probe_id}/result` | `ComponentRuntimeProbeResult` |

Liquid instance writes use optimistic revisions. Create with
`expected_revision: 0`; subsequent writes must supply the last returned
revision. A stale write receives `409 Conflict` and should reload before retrying.

---

## `feeds()`

| Method | HTTP | Types |
|--------|------|-------|
| `list(profile_id?)` | `GET /v1/feeds` | `FeedListResponse` |
| `tail(feed_id, query)` | `GET /v1/feeds/{feed_id}/tail` | `FeedTailQuery` |
| `latest_good(feed_id, query)` | `GET /v1/feeds/{feed_id}/latest-good` | `FeedLatestGoodQuery` |
| `mark_read(feed_id, request)` | `POST /v1/feeds/{feed_id}/read` | `FeedReadRequest` |
| `stream(profile_id?)` | SSE `GET /v1/feeds/stream` | `FeedStreamEvent` |

---

## `workspace()`

| Method | HTTP | Types |
|--------|------|-------|
| `list_cards()` | `GET /v1/workspace/cards` | JSON |
| `get_card(card_id)` | `GET /v1/workspace/cards/{id}` | JSON |
| `cancel_card(card_id)` | `POST .../cancel` | `WorkspaceCardActionResponse` |
| `archive_card(card_id)` | `POST .../archive` | `WorkspaceCardActionResponse` |
| `retry_card(card_id)` | `POST .../retry` | `WorkspaceCardActionResponse` |
| `link_vault(card_id, request)` | `POST .../link-vault` | `WorkspaceLinkVaultRequest` |
| HTTP GET | `/v1/workspace/message-board` | [Group messages](../engine/workspace.md#message-board) |
| `feed()` | `GET /v1/workspace/feed` | JSON |
| `snapshot()` | `GET /v1/workspace/snapshot` | JSON |
| `stream()` | SSE `GET /v1/workspace/stream` | planned |

---

## Sync clients

| Rust | Python |
|------|--------|
| `BlockingMedousaClient` — same accessors, blocking reqwest | `MedousaClientSync` — `client.health().get()` pattern |

SSE streaming is async-only on both SDKs.

---

## Types parity

| Rust | Python |
|------|--------|
| `medousa_types::*` | `medousa.types.*` (generated from JSON Schema) |

`InteractiveTurnRequest.surface` advertises independent rendering capabilities.
Use `supports_liquid_markdown` for clients that hydrate Liquid embeds; do not set
`supports_ui_artifacts` unless the client also implements HTML/scene artifact presentation.

Regenerate Python types after Rust DTO changes:

```bash
cargo run -p medousa-types-schema
python scripts/gen-python-types.py
```

See [python.md](python.md).

---

## Remaining gaps (use `http()`)

- WhatsApp pairing QR status for Muse setup (`external_conversations.whatsapp.pairing.get`, requires `admin.execute`). The local adapter publishes updates through the corresponding POST operation; client apps only read the short-lived status.
- Dots Slack inbound claim (`external_conversations.slack.inbound.post`, local adapter only). The SDK operation is generated for the adapter; ordinary clients use `external_conversations.post` and `external_conversations.by_id.messages.post` to register and message a dot.
- Runtime worker capacity (`GET/PUT /v1/runtime/workers`)
- [Code Mode and signed deliveries](../guides/event-scripts.md): `grapheme.run.post` takes `source`; `grapheme.hooks.by_work.by_source.post` requires the original signed bytes and `X-Hub-Signature-256`, not a reserialized JSON object.
- [Event subscriptions, inbox and replay](../guides/event-scripts.md): `grapheme.automation.post` (native loopback operator only).
- [Static script preview](../guides/grapheme-preview.md): `grapheme.catalog.get`, `grapheme.preview.validate.post`, `grapheme.preview.dry_run.post` (native only).
- Identity, grapheme, workflows (full surface)
- Ingest SSE stream
- Environment patch semantics (`cognition_environment_patch` ops — no HTTP patch route; use `environment().put_spec`)
- Tauri app uses bridge commands for SSE when `WorkshopTransport` cannot stream directly

Track new wrappers in PRs that regenerate `sdk-contract/openapi.json` from the declared router.

### Chat review Git actions

The generated operation catalog includes Forge `changes/git` (GET),
`changes/commit` (POST), and `changes/pull-request` (POST). These require native
Forge authority; mutations additionally require a live human editing lease and
the snapshot returned by `changes/git`. See [Forge](../engine/forge.md#explicit-git-actions-from-chat-review)
for request fields, stale-snapshot behavior, and partial-success handling.
## Native coordination approval preview

A direct external handoff can report `not_started` when the host confirms
no assignment prompt was sent after the claim. Its assignment is terminal
(`failed`) with no worker receipt. An unbound claim alone remains unresolved.
Repeated acceptance of the same receipt by the same sender returns the original
review. See [handoff recovery](../engine/coordination.md).

Local `PeerHandoffIntent` and `PeerProposalIntent` accept optional `model` and
`reasoning_effort` strings. Both are part of the immutable assignment request.
Omitted fields preserve the previous serialized form. Use the runtime's exact
IDs from [peer discovery](../engine/coordination.md). External session adoption
does not allow either override. Read the launch settings from `inference` in
the direct handoff response or `assignment.get`. Allow absent or null values
for older assignments and adapters without a reported setting.

The coordination wire runtime enum now includes `medousa` for native Medousa
Coder alongside `codex`, `cursor`, and `hermes`. `PeerProposalIntent.runtime`
is optional on local intake: omission uses the connected workshop's saved
`TuiDefaults.codingRuntime` (`CodingRuntimePreferences`), defaulting to Medousa
with no implicit fallback. `forge_work_id` may name an owned project independently
of the source chat binding. An immutable proposal retains its selected runtime
on retries. Explicit runtime requests take priority over preferences.
Remote delegation still names an exact runtime; discovery exposes destination
preferences and availability. Preferences do not issue execution grants. See
[runtime configuration](../engine/runtime-config.md) and
[coding runtime preferences](../guides/coding-runtimes.md).

Generated operation tables include `coordination.proposals.get` and
`coordination.channels.by_channel_id.proposals.by_proposal_id.{approve,deny,dispatch}.post`.
Use the SDK's low-level generated-operation request path; dedicated convenience
helpers are not yet exposed. POST bodies are `{}` and must not contain mutable
instructions or caller-selected identities. The inbox query requires
`session_id` and optionally `after` and `selected_proposal_id`; response DTOs are `PeerProposalInboxResponse`
and `PeerProposalActionResponse` in `medousa-types::coordination` (and generated
Python/TypeScript mirrors). These are native operator operations, not model
approval tools. See [Coordination](../engine/coordination.md) for limits and
ownership checks.

`tracked_proposal` is an optional exact, owner/session-scoped record that can
retain a selected terminal result after it leaves the pending inbox. Assigned
records may include optional `progress` (`PeerAssignmentProgress`), with
execution state, observation/activity times, and bounded current/previous
actions. Treat missing progress as unavailable. An activity failure or stale
observation does not establish an assignment outcome or authorize a retry;
the immutable `receipt` remains authoritative.

Provider work callbacks now admit deterministic runtime stage intake for new
request associations. `advance_provider_stage` is a native-only journal command;
model and Work-credential mutations cannot use it. Publication commits qualified
state, evidence and acknowledgment together. Execution completion waits for an
admitted review; strict approval of the current native revision can satisfy work.
See [work units](../engine/work-units.md#runtime-owned-provider-intake) for
restart, scope, custody and silence behavior.

`ExternalConversationSendRequest.after_native_completion` saves one native
executor → provider reviewer send when set to `true`. It requires `work.review_of`
and native operator admission; omitted/false retains immediate-send behavior.
`provider_dispatches` is the bounded work graph collection for saved handoffs.
`register_provider_dispatch` and `close_provider_dispatch` are native-only
commands, unavailable to model or provider Work-credential mutations. See
[handoff admission and recovery](../engine/work-units.md#native-executor-to-provider-reviewer-handoff).

`ExternalConversationSendRequest.coordinator_wake` separately admits one internal
result-only model turn for the exact provider work request. It requires native
operator authority and `work` metadata, defaults to false and is retained by a
saved handoff. `coordinator_wakes` exposes admission, attempt, decision reference
and blocked reason. `register_coordinator_wake`, `claim_coordinator_wake`,
`complete_coordinator_wake` and `block_coordinator_wake` are native-only commands;
model or provider Work-credential mutations cannot manufacture them. See
[admitted model wakes](../engine/work-units.md#admitted-coordinator-model-wakes)
for frozen routing, restart reconciliation and the empty tool ceiling.

`ExternalConversationSendRequest.after_provider_completion` optionally names a
`WorkProviderRequestRef` for one saved provider successor. Omission preserves the
ordinary send path. It requires native operator admission and ordinary exact
`work` metadata, and cannot be combined with the native completion trigger or
revision-review source. `WorkProviderDispatch.after_provider_completion` stores
the derived source destination pin; `WorkProviderRequest.predecessor` stores the
exact native-derived terminal reference/digest. These additive fields default to
absent so retained ordinary/native requests keep their previous wire identities.
See [provider chains](../engine/work-units.md#provider-to-provider-chains) for the
eight-stage bound, deadline/scope restrictions and restart/unknown-send behavior.


`ExternalConversationSendRequest.provider_chain` optionally supplies future linear
stages with a provider handoff. It defaults to empty; native admission derives
`WorkProviderDispatch.remaining_stages` with frozen destination pins. Stages
inherit work scope/deadline and cannot mint execution or contact authority.
`WorkCoordinationInput.fix_review_rounds` optionally supplies up to three exact
future native proposal pairs. Every pair needs its own execution grants and the
fix/review data contracts; no execution grant is issued by registration. Query
results expose distinct round pins/results and the active/final result. See
[whole plans and fix/review](../engine/work-units.md#whole-provider-plans-and-bounded-native-fixreview).

### Managed SSH file transfer policy

The Rust SDK exposes `client.runtime().set_ssh_transfer_policy(target_id, &request)`
for operator-only updates using `medousa_types::ssh_transfer::TransferPolicyUpdate` (required `expected_revision`
from `transfer_policy_revision` in the target listing, plus the flattened policy).
HTTP 409 means refresh and reconfirm the edit, not an automatic retry.
`set_ssh_access` is independent terminal access on policy-aware daemons.
Transfer actions use the shared `TransferInput` and `TransferQuery`
wire types through the native runtime tool surface. Use an absolute POSIX
`local_path` on the workshop. A `remote_path` such as `C:/Users/Alex/file`
selects the Windows helper. A path beginning with `/` selects the POSIX helper.
The same distinction applies to remote whitelist rules. For an uncertain command
or transfer, the agent queries `ssh.execution` and `ssh.transfer_status` return
`status: observed`, `remote_outcome_unknown: true` and `remote.status: unknown`.
Verify remote state before taking further action. See
[managed file transfers](../engine/agent-tools.md#managed-file-transfers) for the
full authorization and receipt semantics.
