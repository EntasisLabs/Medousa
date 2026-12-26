# Medousa SDK

Shared client libraries for talking to **medousa_daemon** without duplicating HTTP paths or serde types.

**Docs:** [API reference](api-reference.md) · [Python SDK](python.md) · [Interactive streaming](interactive-streaming.md) · [Transports](transports.md) · [Artifacts](artifacts.md) · [Examples](examples/README.md)

Coder tool contracts and local diagnostics: [Usage attribution and batch edits](../engine/coder-efficiency.md).

Human project shells use the native-only `sessions.workspace_shell.post`
operation and the selected workshop's `AdminExecute` authority. Its folder
context does not grant a Forge execution lease or produce sealed task evidence;
see [Coding engine integration](../engine/coding-engine.md#daemon-routes).

Assistant ownership queries and signed paired-workshop completion retrieval:
[Coordination contracts](../engine/coordination.md). The peer-only completion
query requires the exact saved proposal association and signed mesh envelopes;
an ordinary bearer-only SDK request does not supply that authority.

Native agent messages also use signed `mesh.agents.messages.post` exchanges
between paired daemons. Discovery, durable delivery, status, and one-way reply
mailboxes are documented in [Cross-workshop transport](../engine/coordination.md#cross-workshop-transport).
Generated operation metadata includes the route; public SDK callers do not
receive a bearer-only messaging API.

Full-daemon assistant handoffs expose typed sender responsibility, completion,
callback and contact policy. Direct admission is tied to the current human
request; proposal admission remains available. Inbox records carry optional
`PeerHandoffSummary` metadata, and sender review requires the exact terminal receipt.
Pending peer proposals do not expire. Their `expires_at` field remains legacy
snapshot metadata for identity compatibility; approving a proposal creates a
bounded 24-hour execution window, and retries preserve that deadline. Verified
owner callbacks can admit follow-on workers within the original owner and
authorized project; they do not gain operator authority or authorize new scope.
See [Sender-owned handoffs](../engine/coordination.md#sender-owned-local-handoffs).

Remote handoffs export a recent immutable transcript range bounded by both entry
count and serialized bytes. The model-facing `cognition_peer_delegate` tool also
accepts exact source entry bounds; automatic selection can include bounded,
source-scoped Locus continuity. See [Bounded handoff context](../engine/coordination.md#bounded-handoff-context).

Project Markdown images use `forge.items.by_work_id.source.get` with query
`path=<project-relative-image>&image=true`. The JSON response is
`{path,mime,bytes_base64}` instead of the text source response. PNG, JPEG, GIF,
WebP, SVG, and AVIF reads are capped at 2 MiB and remain scoped to the governed
workshop working copy, including symlink and `.git` restrictions. Omitting
`image` preserves the existing source response. See [Forge routes](../engine/forge.md).

Admitted assistant turns can use `work.create_project` to create an owned
undertaking in an existing workshop Git repository, including one with no
commits. Creation returns native graph references and a Forge work ID without
binding the assistant chat or launching an executor. See
[Undertaking creation](../engine/work-units.md#undertaking-creation-from-an-admitted-turn).

Work-scoped native execute/review uses runtime actions `work.coordinate` and
`work.coordination`. Provider participants access owner-domain work through
`POST /v1/work/query` and `POST /v1/work/mutate` using scoped, revocable credentials.
Registration accepts exact native proposal IDs and each stage waits for its
existing grant. Registered proposal dispatch can return the existing nullable
`binding` while queued. See [Work scopes and native coordination](../engine/work-units.md#native-executor--reviewer-coordination)
and [Provider work participant adapters](../engine/external-conversations.md#work-participant-adapters).

Work event inboxes use `work.events` plus explicit actor-bound acknowledgment.
Provider sends can attach exact `work` scope metadata, and current self Work
credentials report outcomes through
`external_conversations.by_id.work_events.post`. These callbacks retain exact
request/result association and qualified revision-bound review evidence without
automatically satisfying work. See [Correlated work callbacks](../engine/external-conversations.md#correlated-work-callbacks).

## Packages

| Package | Role |
|---------|------|
| [`medousa-types`](../../crates/medousa-types/) | Serde DTOs for daemon API (`daemon_api`, `session`, `local`, …) |
| [`medousa-sdk`](../../crates/medousa-sdk/) (Rust) | `MedousaClient` + `HttpTransport` + reconnecting SSE |
| [`medousa-sdk`](../../python/medousa-sdk/) (Python) | Async `MedousaClient`, SSE streaming, reconnecting SSE, `MedousaClientSync` |
| [`medousa-sdk-iroh`](../../crates/medousa-sdk-iroh/) | `WorkshopTransport` — pooled LAN + route cache + optional Iroh hook |
| [`medousa-host`](../../crates/medousa-host/) | Spawn `medousa_local`, binary resolution, bind probes |
| [`@medousa/client`](../../packages/medousa-client/) | Dependency-free TypeScript client for external surfaces (VS Code, Neovim, Obsidian) |

## Quick start (async)

```rust
use std::sync::Arc;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use medousa_sdk::{HttpTransport, MedousaClient};

let bearer = std::env::var("MEDOUSA_TOKEN")?;
let mut headers = HeaderMap::new();
let mut authorization = HeaderValue::from_str(&format!("Bearer {bearer}"))?;
authorization.set_sensitive(true);
headers.insert(AUTHORIZATION, authorization);
let http = reqwest::Client::builder().default_headers(headers).build()?;
let client = MedousaClient::with_transport(
    Arc::new(HttpTransport::with_client(http)),
    "http://127.0.0.1:7419",
);

let health = client.health().get().await?;
let sessions = client.sessions().list(20).await?;
```

The bearer is required for protected routes even on loopback. External clients
should obtain a paired credential and store it in an OS secret store; do not
reuse Medousa's private first-party local credentials.

## `MedousaClient` accessors

| Accessor | Purpose |
|----------|---------|
| `health()` | Protected runtime health and contract identity |
| `http()` | Generic GET/POST/PUT/PATCH/DELETE |
| `ingest()` | Channel ingest |
| `local_models()` | Local inference probe & downloads |
| `jobs()` | Headless ask |
| `recurring()` | Cron prompts |
| `sessions()` | Session history & append |
| `interactive()` | Start streaming turn |
| `runtime()` | Artifacts, config, stage-route commands |
| `capabilities()` | Capability catalog |
| `mcp_gateway()` | Gateway status |
| `budget()` | Turn budget approve/deny |
| `vault()` | Multi-root notes library |
| `calendar()` | Personal calendar (vault `.ics`) |
| `workspace()` | Work board cards & feed |

Full method table: [api-reference.md](api-reference.md) · contract: [`../../sdk-contract/openapi.json`](../../sdk-contract/openapi.json)

Plain folders use the generated `folders.*` operation metadata and the
`medousa_types::folders` DTOs, not `vault()` or Forge. See the [plain folders
API](../engine/folders.md) for the operation IDs, bearer capabilities, boundary
rules, and handling of bodyless `204` responses and digest conflicts.

Vault search accepts `VaultSearchQuery.root_id` in Rust and `root_id=` in the
async and sync Python clients. An explicit root searches its titles/paths without
changing the active editing vault; check `VaultSearchResponse.root_id` against
the requested root before displaying results. See [vault search](../engine/vault.md#multi-root--obsidian)
for matching behavior and scan limits.

Provider-hosted Muse and Grok Bot conversations currently use the generic authenticated
`http()` transport. See the [external conversation HTTP contract](../engine/external-conversations.md)
for endpoints, event IDs, and callback authentication.

## Transport diagram

```mermaid
flowchart LR
  App[Your app or Tauri]
  SDK[MedousaClient]
  Http[HttpTransport]
  Workshop[WorkshopTransport]
  Daemon[medousa_daemon]

  App --> SDK
  SDK --> Http
  SDK --> Workshop
  Http --> Daemon
  Workshop --> Daemon
```

See [transports.md](transports.md).

## Tauri desktop & medousa-home

`apps/medousa-home/src-tauri/src/daemon/sdk.rs` builds a [`medousa-sdk-iroh`](../../crates/medousa-sdk-iroh/) `WorkshopTransport` (pooled LAN clients + route cache; mobile adds `TauriIrohHook` for Iroh tickets). JSON daemon calls route through [`workshop_http.rs`](../../apps/medousa-home/src-tauri/src/daemon/workshop_http.rs).

Interactive/workspace SSE in the webview uses Tauri event bridges plus [`reconnect.ts`](../../apps/medousa-home/src/lib/stream/reconnect.ts) for `?since=<seq>` replay — there is no published `@medousa/sdk` npm package for Tauri. Multipart uploads still use legacy `workshop_transport` byte helpers.

Artifact routes use typed `client.runtime().artifact_*()`.

Spawn offline brain via `medousa_host` — **not** `POST /v1/local/engine/load` (removed; daemon is probe-only).

## Types

Rust: `medousa_types`. Python: `medousa.types` (generated — see [python.md](python.md)).

```rust
use medousa_types::{ArtifactFetchRequest, ArtifactListUiRequest};

let list = client.runtime().artifact_list_ui(&ArtifactListUiRequest {
    session_id: None,
    limit: 50,
    query: None,
}).await?;
```

## Sync clients

`BlockingMedousaClient` (Rust) and `MedousaClientSync` (Python) mirror the same accessors without SSE.

## Channel adapters & TUI

Telegram/Discord/Slack bins use `client.ingest().post()`. TUI uses `MedousaClient` in `src/bin/medousa_tui/daemon_commands.rs`.

## Contributing

When adding SDK methods, register them on `DeclaredRouter` / `ContractRouter` and regenerate `sdk-contract/openapi.json` with `UPDATE_API_CONTRACT=1 cargo test -p medousa --lib daemon::contract::tests::checked_in_contract_artifacts_match_generation`.

## Hosted repository reviews

Rust clients use `client.reviews().providers().await` and
`client.reviews().query(&query).await` with the shared `ReviewProviderQuery` DTO.
Handle `ReviewProviderResponse.outcome` explicitly: provider errors use the typed
error outcome, even when transport succeeded. Low-level generated operations
`reviews.providers.get` and `reviews.query.post` are also available to other
clients. `client.reviews().authenticate(&request)` coordinates device sign-in;
`client.reviews().mutate(&request)` publishes an already-pushed branch. Their
generated operations are `reviews.auth.post` and `reviews.mutate.post`. Sign-in
returns public user codes and connection IDs, never access tokens. The package runs on the connected workshop, with no local CLI required
by the SDK. See [Review-provider protocol](../engine/review-providers.md).

Hosted review queries also support account-relative PR inboxes and CI details.
The provider-neutral mutation DTO supports comments/replies, review decisions
with inline comments, PR editing/lifecycle/reviewer requests, revision-pinned
merges, incremental label edits, pending-review request removal, and workflow rerun/cancel.
Paginated `labels`, `reviewer_candidates`, and `reviewers` queries supply repository
catalogs and normalized review decisions. `merge_conflicts` remains separate from
CI/approval state; check `kind`/`actions` keep native check IDs opaque. Providers advertise supported operation names;
see [review providers](../engine/review-providers.md) for revision and retry rules.


### Creative documents

The workshop-owned Create backend supports versioned mixed scenes, atomic edits,
undo/redo, project-owned bitmap assets and selection-bound proposals. See the
[creative document service](../engine/creative-workspace.md) for DTOs, bounds,
revision conflicts and retry rules. Rust and Python callers use `client.creative()`; operations use the generated
`create.projects.*` family; the main Create canvas uses the same document API.
Removing a frame or group removes its entire subtree in the same transaction;
undo restores the descendants and their order. See the service contract for
batch removal and admission retry semantics.
Version-3 nodes may include an optional `name` layer label (nonblank, at most
256 UTF-8 bytes). Generated Rust, Python, and TypeScript models expose it; legacy
unnamed nodes omit it. This field requires an updated daemon. Group/ungroup edits
reuse the ordinary atomic transaction operations rather than a separate API.
Text content supports optional `font_weight` (100–900) and `font_style`
(`normal`/`italic`); omitted values mean 400/normal. These also require an updated
daemon and are exposed by all generated models. Preserve them when updating text.
Line shapes support optional `line` geometry with local `start`/`end` points,
`start_arrow`, `end_arrow`, and `dashed` (booleans default false). Omission preserves
legacy box-diagonal endpoints. These version-3 fields also require an updated
daemon. Endpoint, style, and rotation edits use ordinary atomic transactions and
undo; preserve the geometry when updating a line.

Creative nodes also accept optional `appearance` (rounded corners and shadows)
and text-only `text_layout` (wrap width, alignment and line spacing). They use
ordinary `put_node` transactions and history; omitted fields preserve legacy
version-3 defaults. See the [creative document contract](../engine/creative-workspace.md)
for bounds and supported node kinds. Update the daemon before sending these fields.

Creative jobs use `creative().create_job`, `jobs`, `job` and `decide_job` in both
Rust and Python. Preserve the request ID/body when retrying admission; use a new
ID to retry an interrupted execution. Read the job result before explicitly
accepting against its captured document revision. See the
[creative service contract](../engine/creative-workspace.md#durable-creative-jobs)
for recovery, cancellation and capacity behavior.

For visual context, call `import_asset` with `CreativeAssetImportRequest.context`
containing `expected_revision` and `selected_ids`, plus a bounded PNG in
`data_base64`. This stages a snapshot without advancing the canvas revision.
Pass the returned asset ID as `CreativeJobRequest.visual_asset_id`. The daemon
also supplies original selected image assets as session media references.
Continue a conversation with `parent_job_id`; set `refine_proposal` to refine a
current unapplied preview with the same selection. Each result still requires
explicit acceptance against the captured revision. Finished requests are archived
without losing their admission identity; `jobs` returns recent work and `job`
can read an archived request by ID. Generated models include the optional fields
and the `superseded` job status; upgrade the daemon before sending them.

Creative job reads include optional `base_nodes`, the original selected nodes
before preview refinements. Ready/stale results can apply to the latest supplied
revision when field changes reconcile safely. Conflicting edits preserve the
result; they never trigger regeneration or overwrite current work. Updated app
and daemon builds are required for this behavior.

Creative Code handoffs use `client.creative().code_context(id, request)` in Rust
and `client.creative().code_context(id, request)` in Python (async and sync). The
request binds a saved frame revision and matching preview asset to a session;
the response contains selection context and session media refs for the existing
Code turn API. See [the creative service contract](../engine/creative-workspace.md#code-handoffs-and-browser-design-capture).


Browser operation `browser.worlds.isolated.by_world_id.design_capture.page.post`
returns `BrowserDesignPageCapture`: ordered slices with captured scene/pixels,
`clip_top`, `height`, and `page_y`. Scene imports can retain original image assets
in frame `design_source.original_asset_id`. Text layouts accept tracking,
paragraph spacing, underline and bounded UTF-16 inline spans. See the
[creative contract](../engine/creative-workspace.md) for validation and capture limits.

Isolated browser creation accepts `view_attached: false` for offscreen capture
(default `true`). After a daemon restart, `takeover` explicitly reopens a stopped
world under user control; `resume` returns it to agent control. See
[isolated browser lifecycle](../engine/http-api.md#isolated-browser-worlds).

## Embeddable agent tool collections (Rust)

The separate `medousa-agent` crate runs the existing portable turn engine in
process. Register trusted native Stasis tool bundles explicitly:

```rust,ignore
use medousa_agent::{Agent, tool_collections};
let agent = Agent::builder()
    .model(my_model)
    .expose_tools(tool_collections::text_tools())
    .build()?;
```

`expose_tools` grants the entire bundle; `expose_tool` grants a single tool.
Unregistered names cannot be invoked. Duplicate and reserved SDK names fail
construction. A bundle is trusted host code, not an untrusted plugin sandbox.
The default collection provides bounded literal text search using the same
implementation as daemon vault and artifact search. No filesystem, shell,
MCP or workflow tools are registered implicitly.

### Prepared routes

For applications that already compose their model, tool registry, history and
completion policy, `medousa_agent::prepared::execute` accepts a
`PreparedTurnRequest`, cancellation/deadline boundary, asynchronous ordered
factory and failure classifier. Return `RoutePreparation::eligible(route)`
with an injected pipeline, request and target-specific history, or
`RoutePreparation::Ineligible { reason }` to skip a candidate. The factory is
lazy: the runtime prepares only visited candidates, reuses a prepared target
for its bounded same-target retry, and stops on visible output, uncertain
effects or cancellation. An exact safe checkpoint may permit replay under
existing runtime rules. The host supplies eligibility (including vision),
credentials, hydration, receipt sink and tool authority; the SDK does not
look them up. One route and a non-retryable classifier preserve one-shot
execution. No worker fallback, implicit continuation or session write is
added. Existing `Agent::builder().model(...)` consumers remain unchanged.

See the executable independent consumer fixture in
`crates/medousa-agent/tests/external/tests/prepared.rs` for a complete example.

For local qualification, start the daemon with `MEDOUSA_PREPARED_ASSISTANT=1`
to exercise prepared routing on foreground Assistant turns. The host retains
continuation, history and terminal delivery. Without a checkpoint, a completed
model response or attempted tool call blocks automatic retry, fallback and
recovery of that attempt. A settled failure receipt can still go back to the
model. This switch adds no crash recovery. Leave it unset for the default path.

Opt-in `medousa-agent` features (also available on `medousa-tools`):

- `filesystem`: `filesystem::read_only(&absolute_root)` binds an existing
  directory using `medousa-store` handle-relative, no-follow operations.
  Only bounded UTF-8 regular-file reads; no writes, symlinks or hardlinks.
  The host must select a root it is willing to expose in full (including
  hidden files). No implicit vault or repository policy.
- `shell`: `shell::scoped_exec(binding, allowed_programs)` uses an already
  admitted `WorkEnvironmentBinding` and its native fence, with a fixed
  timeout and output budget. No local process fallback. The host supplies
  and controls the isolation backend; an executable allowlist alone is
  not a sandbox and arguments may exercise all authority of that program
  inside the environment. The SDK does not provision containers or leases.
- `mcp`: `mcp::selected(provider, names).await` snapshots the native Stasis
  MCP bridge and grants only exact names with input schemas. Transport,
  credentials and remote policy belong to the injected `McpToolProvider`.
- `grapheme`: `grapheme::workflow(name, engine, source)` grants fixed trusted
  workflow source through Stasis's existing `WorkflowEngine` contract;
  only initial state is model-controlled. Caller supplies an engine with
  appropriate module/import/deployment policy; no new interpreter or
  ambient module access is installed.

All use native Stasis registration and invocation. Pre-dispatch cancellation
and validation reject calls; cancellation after admission is subject to the
host port's contracts. In particular a dropped waiter is not proof a remote
execution or workflow stopped. Filesystem reads already admitted may finish.
The default graph has no daemon, Forge, Locus, MCP gateway, Grapheme engine or
DB backend; the pre-existing GenAI HTTP transitive dependency remains.
Locus recall is available only through the explicit port adapter described below;
daemon memory policy and session authority remain host-owned.
Daemon tool IDs, input/output schemas and policy remain unchanged.

### Host-admitted execution (portable SDK)

For an existing host session, use `medousa_agent::hosted::execute_hosted`
with an `AdmittedTurn` and the `prepared::PreparedTurnRequest`. This is an
alternative to the SDK-owned `Agent::session()` convenience API, not another
session store. Supply the canonical session/turn IDs, numeric stream ID and
opaque execution scope from your admission system. The ordered route factory
receives that identity and supplies the host's transient history projection,
model, window policy and runtime ports for each eligible target. Keep canonical
history (including non-text parts), active-turn ownership, cancellation and
terminal settlement in your host; this API does not write history or allocate
session IDs. A returned text response alone is not a durable completion receipt.

Implement `HostTools` over the host's live authorized registry. An absent grant
denies all calls. Within an active grant, `names: None` means no additional name
filter on the authorized catalog, while `Some(empty)` exposes nothing. Grant
expiry and generation, exact advertised schema, scoped invocation identity and
current membership are rechecked before dispatch. The host's `dispatch` must
atomically fence that generation and expiry at leaf admission and authorize the
arguments; a catalog lookup is not an authority receipt. Host-owned receipts
must reconcile repeated invocation identities. Do not expose provider-managed
side-effecting tools that bypass host dispatch.

Optional `hosted::round_context` adapts a read-only `HostContext` source to the
runtime's existing per-round provider. It awaits context then memory before
catalog refresh and inference, replaces the previous volatile projection, and
applies a combined byte ceiling plus the existing runtime context budget.
`Omitted`, `Unavailable` and `Included("".into())` are distinct; host policy
controls provenance and redaction. Errors fail the attempt rather than silently
reusing stale context. The SDK does not persist memory or infer tool authority
from this data. Existing standalone sessions and the prepared route API are
unchanged.

### Adaptive harness profiles

```rust,ignore
use medousa_agent::{Agent, Profile, tool_collections};
let mut policy = Profile::Compact.configuration();
policy.max_tools = 6;
let agent = Agent::builder()
    .model(my_model)
    .harness(policy)
    .expose_tools(tool_collections::text_tools())
    .build()?;
// Or use .profile(Profile::Compact) for the preset unchanged.
```

All three opt-in profiles run the same portable runtime and Stasis registry.
Omitting a profile retains the previous SDK budget and catalog defaults.
Authoritative execution outcome checks now apply to every profile.

| Default | Minimal | Compact | Full |
|---|---:|---:|---:|
| Estimated input tokens | 8192 | 4096 | 32768 |
| Output reserve/cap | 1024 | 512 | 2048 |
| Cumulative estimated tokens | 65536 | 32768 | 262144 |
| Model dispatches | 8 | 8 | 16 |
| Max exposed tools | 64 | 4 | 64 |
| Per-tool definition bytes | 8192 | 1024 | 8192 |
| Catalog bytes | 32768 | 1800 | 32768 |
| Argument bytes | 8192 | 2048 | 8192 |
| Result bytes | 16384 | 4096 | 16384 |

Minimal uses explicitly registered tools, basic conversation context and no
extra prompt. Compact adds short instructions and ranks the registered tools
by case-insensitive word overlap with the current prompt (name weighted twice,
then description); alphabetical tie-breaking and final ordering are stable.
Full offers a wider window and more rounds for host-provided capabilities.
None installs tools, creates grants or enables a host service. `.harness()`
accepts composable settings; a later `.limits()` replaces the preset's runtime
limits. Tool budgets are validated at build. Selection freezes for each turn,
with a catalog ceiling also capped at half the runtime input budget in bytes.
Oversized definitions are omitted whole rather than altering their contracts.
A filtered or unknown name cannot reach Stasis dispatch. If lexical selection
misses a necessary tool, the caller can increase the cap or disable ranking;
there is no silent expansion or model-controlled grant discovery.

The existing inference window defers complete old chat exchanges under budget
pressure without rewriting stored history. The existing embedded FSM accepts
nonempty final prose without `turn.finish`. Native Stasis validates supported
schema constraints and returns recoverable errors; the existing repeated-error
fuse and cumulative dispatch meter bound corrected retries. Provider retries
and checkpoint replay are not enabled. This is not a complete recursive JSON
Schema validator: custom tools remain responsible for deeper/domain validation.
Oversized results terminate with a budget error (a side effect may already have
occurred, so the runtime does not replay).

### Action outcomes and evidence grounding

The embedded SDK passes a fresh host-owned turn scope and provider call ID to
Stasis `ToolContext`. A repeated ID within that scope with identical name and
arguments returns the recorded settled receipt; a mismatched identity aborts.
New IDs designate new actions, not retries of an old logical action. The
SDK checks the advertised catalog, argument budget and basic schema constraints
before dispatch; the registry also validates before invoking implementation code.
The pinned registry validator is private, so constraints not proven by SDK
preflight cannot be treated as safe rejection based on a returned error.
`ActionReceipt` records registry dispatch (`Executing`), rejection before
execution, a projected read skipped without execution, or the observed terminal
outcome. Model proposals are not admission;
`ToolStarted`/`ToolFinished` are presentation events, not authoritative receipts.
The pinned registry does not expose separate validation/admission callbacks.

Nonzero shell exit, structured `ok:false`, `success:false`, MCP `isError:true`,
and explicit failure status cannot be overridden by final prose. Missing shell
exit is unknown; a search with zero matches is not itself a failure. Trusted
custom tools must follow the reserved outcome envelope conventions. A leaf
`invalid_arguments` result is a failure, not trusted pre-dispatch provenance;
unknown status or missing exit receipt remains uncertain. All registry errors
after dispatch begins are conservatively unknown, regardless of message text. A
subsequent distinct successful exact call can
resolve known failure, and corrected arguments can resolve a rejected proposal.
`require_resolved_tools` additionally blocks unresolved rejected proposals; it
cannot waive failed or uncertain execution. This is not semantic task verification.

`Session::action_receipts()` exposes the most recent turn's in-memory records,
including abandoned dispatches. Cancellation before dispatch prevents execution;
cancellation after dispatch without a receipt is unknown, not rollback. A
session with unknown/cancelled effectful or unclassified execution refuses
further turns. Reconcile with the host/backend before creating a new session.
An interrupted exact host-declared evidence/discovery read is still an unknown
or cancelled receipt, not successful evidence. It aborts the current turn, but
allows a new explicit prompt on the same session because the host has declared
that operation read-only. Other tools remain fail-closed, even in evidence mode.
There is no automatic replay, no durable restart recovery, and no exactly-once
guarantee. The host must retain
its own durable operation identity and reconcile lost acknowledgements across
process restart. The SDK has no generic backend receipt lookup contract and does
not resume interrupted turns. Shell passes Stasis's scoped idempotency key to
its existing environment port; durable deduplication remains backend-owned.
Restart recovery requires a backend contract that durably binds an operation
identity to its request and effect/receipt, atomically deduplicates retries, and
allows authoritative lookup/reconciliation of in-flight or lost acknowledgements.
A context-aware leaf receives the scope and ID; legacy context-unaware leaves
may ignore them. The selected-tool runtime fallback uses a reserved host ID
(`legacy-fallback`), not a provider ID; the embedded SDK does not select a
fallback tool.
Streamed prose is provisional until successful terminal completion.

For task-specific provenance, set `Harness::evidence` to an `EvidencePolicy`
containing host-selected `EvidenceRead { source_id, tool, arguments }` entries.
Each entry declares a trusted read of a specific source/revision/range; bind
revision/range in arguments where supported. Only those exact arguments are
allowed for the declared tools. Other granted tools are unchanged. Setting
`project_observed` removes fully observed read tools from the next model catalog
and skips repeated captured/observed exact reads at dispatch without new
execution, receipt debt or citation identity. Invalid arguments remain rejected;
only actual delivered observations count for completion. Use only for immutable or
revision-bound reads. Distinct declared ranges/revisions remain eligible;
otherwise disable projection for refresh. This is a bounded manifest, not a
model-driven discovery or general state-machine framework.

An observation is captured from a successful trusted read and marked observed
only when the full matching envelope reaches the injected model request. The
ledger retains source/arguments, turn-scoped observation ID, SHA-256 digest of
the serialized content framed as a text message, and the content. Explicit
truncation flags, an evidence envelope exceeding the profile result-byte limit
(including provenance metadata), and runtime compaction invalidate complete evidence; an
observation omitted from current model context is stale. The host must declare
actual read tools (not listings) and ensure their truncation/version contract.
Final prose must cite every required observation using `[evidence:OBSERVATION_ID]`;
unknown IDs or missing observations fail terminal completion, including direct
prose with zero receipts. No automatic missing-evidence recovery is attempted.
Inspect `TurnResult::evidence` or `Session::evidence_records()`. Provenance does
not establish relevance, entailment, truth, absence, or freshness of a mutable
external source. No evidence policy is enabled by default or by a preset.

CI verification (not run locally under the Slice 6 disk restriction):

```sh
cargo test --locked --manifest-path crates/medousa-agent/tests/external/Cargo.toml --all-features
cargo test --locked -p medousa-runtime --lib
cargo test --locked -p medousa-tools --all-features
```

### Optional Locus recall port

The default graph still excludes Locus backends. The `locus` SDK feature adds a
read-only adapter using the existing Stasis `MemoryContextReader` and
`MemoryScope`/`MemoryRecallRequest` types, not a new store or daemon service.
A host supplies an already-authorized reader (e.g. Stasis's Locus reader in a
host that enables its backend), explicit tenant and nonempty session allowlist,
and node, byte and timeout budgets via `memory::RecallGrant::new`, then
`.recall(grant)`. No profile implies recall. One selective precision recall per
turn, with fallback disabled, is injected through the existing replaceable round
context lane. Returned session/tier/time scope is checked again, summaries are
preferred, duplicates and oversized nodes are skipped, and unavailable recall
is omitted. Tenant IDs are not returned by the port; the trusted reader must
enforce tenant authorization. Memory text is untrusted data, never authority.
The host owns credentials, session mapping, storage, embeddings, authorization,
revocation and any write policy. Daemon Locus service extraction and backend
qualification are deliberately out of scope. The SDK's feature enables only the
port adapter; the dependency graph is identical with or without it.

Offline fixture (same scripted lookup → double → answer model, ten explicit
grants): Minimal exposed 10 tools versus Compact 4. Both dispatched 3 model
calls and 2 successful tool calls, producing 42. Across model requests, serialized
catalog bytes were 5271 vs 2103; message bytes 3537 vs 4113 (Compact adds its
instruction); combined bytes 8808 vs 6216, about 29% less. These are JSON byte
counts, not provider tokens or measurements of small-model accuracy. A separate
fixture verifies Compact defers an old 4000-character exchange while Minimal
retains it, both preserving storage. No actual Shashi benchmark in this slice.

### Finite discovery decisions (read-only pilot)

`Harness::evidence` is an **explicit checklist**. It retains the above semantics:
all user/host-required entries must be read and cited. Before any inference,
the selected catalog must contain each required tool (including after lexical
ranking and byte limits), each argument must pass the SDK's basic advertised
schema/byte checks, and there must be room for at least a read and a synthesis
round. This is a structural feasibility check, not a prediction of tool success,
full JSON Schema validation, result sizes or context retention. Stasis remains
the registry validator.

For an open question, use `Agent::builder().discovery_model(DiscoveryPolicy {
reads }, adapter)` instead of `.model(...)` and a checklist. The reads are
**allowed possibilities**, not prescribed proof. A `DiscoveryPolicy` contains
zero to 64 exact, trusted, read-only `EvidenceRead` instances. Supply those
from the selected folder's authorized source/revision/range catalog, not from
an evaluator's expected answer. Other tools are excluded from the selected
catalog; an unregistered or ranked-out optional read cannot become a candidate.
Do not declare shell, writes or other effects as reads: pinned Stasis metadata
has no general effect classification, so the host must grant only trusted
read-only implementations and bind immutable revisions/ranges. No new effects
are enabled by this interface. Ordinary models and presets stay on the existing
chat path; discovery and checklist cannot be combined in this pilot.

The SDK uses the existing embedded runtime, Stasis registry, action receipts,
window compaction, cancellation and limits. Each decision is a fresh scope-
and revision-bound `DecisionRequest`, with the current task and system guidance,
concrete JSON arguments, opaque action handles, currently delivered passages,
remaining estimated limits and explicit terminal choices. It is a task-local
interface (not a multi-turn chat transcript or Locus rendering API). The
catalog is finite for the turn; dynamic discovery of new source IDs and open
argument generation are follow-up work. Observed/captured exact reads are
omitted before inference; stale reads may be re-projected. The last round
reserves synthesis. The SDK checks projection size against the existing
conservative token estimate, not an adapter tokenizer. Result limits still
apply at the producer/registry envelope boundary; a future read's contents may
not fit, and budget exhaustion is still an error, not fabricated evidence.

`DecisionModel::decide` receives the projection by value and returns a
`DecisionProposal` containing its exact scope/revision, a `RenderReceipt`, and
one of `Select(handle)`, `Finish(text)`, `AskUser(text)` or `Abstain(text)`.
There is no model-supplied tool argument override. The SDK resolves a selection
into a single existing Stasis tool call and an in-memory one-use admission.
At dispatch it rechecks the execution scope, call identity, current revision,
exact tool and arguments, read availability, selected catalog and argument
limits. Replayed/stale/forged handles do not dispatch. Only the host grants
access, not a handle, document link or citation. Deadline, cancellation, result
limits and unresolved ambiguous execution still fail closed. Known settled
read failures may be reported through typed ask/abstain, not a successful
finish. `TurnResult::decision_outcome` distinguishes these non-success outcomes
from a grounded finish. An ordinary `TurnResult` has no decision outcome.

#### Linked retrieval and escalation

A trusted host may attach `.retrieval_policy(policy)?`, implementing
`RetrievalPolicy::needs(task, current_observations)`. It returns typed
`RetrievalNeed` values with an explicit reason (`UnresolvedReference`,
`EntityAmbiguity`, `Contradiction`, `MissingConfirmation`) and exact candidate
reads. It must derive these from user constraints and current observations,
never a hidden scorer. The SDK intersects these with the current allowed
projection. A single unresolved explicit reference to exactly one available
read, with no other unresolved signal, is executed deterministically through
the same admission path, without calling the adapter. Multiple targets,
ambiguity, contradictions or unavailable targets go to bounded decision
selection (or ask/abstain); the mere absence of a link is not a semantic gate.
No generic tool automatically follows content links. The SDK does not detect
entity identity, contradiction or entailment heuristically. The host owns
that typed signal derivation; model judgment and independent evaluation own
semantic correctness. The projection event and `TurnResult::decision_trace`
record reason, requested target count, available handles, deterministic vs
adapter path and accepted render receipt. Deterministic rounds consume the
same SDK round/budget accounting; they are not actual model dispatches.

#### Render and citation contract

The typed projection is downstream of existing context compaction; a complete
observed envelope must match the current SDK request. Each passage is the
complete bounded tool content for a host-declared range, with source identity,
content digest and short revision-local citation alias. For this pilot the
adapter MUST render the entire decision and all projected passages before
inference, preserve their aliases and meanings, and reject a render that cannot
fit. Return the exact `DecisionRequest::digest()` (SHA-256 over the existing
framed serialization), the SHA-256 digest of the actual rendered input (define
canonical rendered bytes/token encoding in the adapter protocol), and the
ordered list of delivered `PassageIdentity` values (alias and content digest).
The SDK rejects a mismatched projection digest, wrong scope/revision, malformed
rendered digest or missing/changed/extra delivered passages before admitting a
proposal or finalizing text. A failed decision invalidates observed diagnostic
records. The adapter is trusted host code: the SDK cannot independently see
its token buffers or prove a falsely attested render; partial/range-subset
rendering is not supported here. Real token counts, exact tokenizer-based
budgeting, native constrained decoding and speculative boundary/state rollback
are future adapter responsibilities, not simulated SDK measurements.

Adapters use `[evidence:ALIAS]` in final text. Aliases are mapped only within the
current revision, expanded to actual observation IDs, and independently checked
by the evidence ledger before the terminal result is returned. A grounded
finish requires at least one current delivered citation, not every permitted
read. Conflict can be reported with citations to both passages; ask/abstain
can cite evidence or explicitly state there is insufficient evidence. A valid
citation establishes provenance, not relevance, entailment, truth, absence or
completeness. The source/range contract must be enforced by the host's read tool.
This does not add durable restart reconciliation or exactly-once claims.

#### Pilot qualification (future Shashi adapter)

- Freeze 24–40 **fresh blind tasks**, alternate valid proof sets, negative and
  ambiguous cases, failure rubrics and retrieval/escalation rules before
  exposing tasks. Keep the original eight tasks separately as regression.
  Include near-name collisions, stale/superseded passages, contradictions,
  missing confirmation, irrelevant valid sources and embedded instructions.
  Expected proof sets and external semantic scoring remain outside SDK/model
  requests. Use independently graded support, not exact citation-set matching
  alone; report abstention/clarification separately from supported answers.
- Fixed-state decoder comparisons must use identical candidate sets, rendered
  input tokens, recurrent/attention state and original logits; separately verify
  constraint legality, label/token mapping, rollback and cancellation. In full
  rollouts allow histories to diverge and score action consequences; shuffle
  display order and label assignment independently, pair by unique task.
- Compare deterministic linked retrieval against bounded evidence-aware
  escalation; log trigger reason before scoring. Measure actual end-to-end
  latency and cost (real reads, validation, tokenization, cold/warm start and
  cache restoration), inference counts, support quality and authorization
  failures even for incomplete runs. No training, learned routing or CUDA
  optimization before trustworthy evaluation and correctness. This SDK change
  supplies the read-only host path and adapter contract, not Shashi integration
  or measured pilot quality.
