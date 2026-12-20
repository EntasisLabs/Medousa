# Agent SDK extraction — slice 1

## Baseline and dependency decision

Baseline `482b359fdf51c19536b31b998baf427b92109491` is the local dependencies-update tip (11 commits ahead of origin). Stasis main at `aefc94d61ecdaee548bb8e30e1662f96e91b9007` declares 0.19.0 and the official repository `https://github.com/EntasisLabs/stasis`. Pin that exact commit in workspace.dependencies; when released replace the git/rev with `version = "=0.19.0"` and regenerate the lock. No upstream patch. Reviewed upstream SDK runtime, typed identity example, typed contracts/handles, job stores, registry and scheduling source. Stasis now gates SQLite, filesystem environment and native Surreal connections explicitly; preserve full daemon capabilities. Runtime separately selects llm-genai and locus. SQLite 0.43 now resolves directly, removing the old rusqlite forwarding patch; verify existing SQLite files before deployment.

## Capability map and boundaries

| Area | Current implementation | Ownership / extraction boundary |
|---|---|---|
| Agent loop/model | `crates/medousa-runtime/src/{tool_loop,ports,credentialed_ai,windowed_client,loop_state,turn_control}.rs` | Portable engine, provider ports; daemon prompt assembly/streaming in `src/agent_runtime/{prompt_prep,turn_orchestrator,provider_stream,turn_services}.rs` remains adapter |
| Jobs/backend | `src/runtime/{platform,stasis_wire,stasis_surreal_schema}.rs`, `runtime_composition_ext.rs`, `runtime_job_spec.rs` | Stasis execution, storage, scheduling, retries, fencing; host selects backend; this slice delegates eight dispatch methods and worker pass to RuntimeSdk, four handler registrations use SDK |
| Governed admission | `crates/medousa-admission`, `src/daemon/{jobs,continuations}.rs`, `assistant_assignments.rs`, `runtime_stop.rs`, `workflow.rs` | Stasis atomic submission replaces check/insert race; retain event reservation, trusted provenance comparison, ownership and approvals, workflow semantics, host lifecycle |
| Tools | `src/typed_tools/{catalog,contract,stasis_adapter}.rs`, `tool_registration_groups.rs`, `crates/medousa-tool-macros` | Stasis registry/execution; retain stable Medousa IDs, normalized model schemas, policy and tool exposure. Dynamic names now checked against explicit governed IDs. No authority inferred from registration |
| Session/events | `crates/medousa-session`, `src/session_store.rs`, `session_lifecycle.rs`, `agent_runtime/turn_worker` | portable session state/event types, host owns durable session catalog, routing, delivery and identity |
| Memory | `src/runtime/{memory_bundle,persistent_locus}.rs`, `locus_service.rs`, `locus_memory.rs` | Locus owns memory representation/retrieval/storage; Medousa owns policy, identity and session scope; optional portable adapter |
| Optional capabilities | `src/{browser_tools,native_shell,grapheme_runtime,computer_tools,work_environment_tools}.rs`, Forge, MCP | explicit host grants and optional capability bundles; not dependencies of basic agents |

## Compatibility and remaining gates

Raw persisted jobs and recurring payload templates are unchanged. Stasis versioned consumers reject raw payloads and prohibit simultaneous raw/versioned consumer for the same name; output envelopes differ from existing diagnostics consumers. Do not switch these handlers in place without migration. Next migrate one job family using a distinct versioned name, drain or retain existing raw handlers, project status and diagnostics consistently, test pending/retry/dead-letter rows, rollback and recurring materialization. Typed handle fixture demonstrates submission, execution, idempotency and incarnation rejection; it is not yet production typed consumer migration. Remaining raw save/cancel sites in `runtime_tools.rs`, `workspace/actions.rs`, `delegation.rs`, `turn_continuation.rs` need explicit policy-preserving transitions: SDK cancel may also cancel running jobs whereas some callers only permit queued/leased. Fenced typed handles protect against reused IDs, but don't implement a product state predicate. Avoid a read/check/write race; use a transactional state predicate or upstream API when available. Remaining composition extension methods expose storage not covered by facade; migrate callers directly to RuntimeSdk rather than growing the adapter. Schema normalization and structured error vocabulary remain product contracts; compare before replacing with generic SDK helpers. No existing daemon data was opened or migrated.

## Target dependency DAG (arrows mean depends on)

- `medousa-agent` (future ergonomic library) -> portable `medousa-runtime` engine + portable types/session + optional tools and Locus adapter.
- Portable engine -> Stasis core + model/session/tool/event ports; portable tools -> types and Stasis tool contracts; Locus adapter -> Locus + portable ports. No edges to daemon, Forge, transport or storage implementations by default.
- Daemon -> same agent engine + governance, transport, storage and capability adapters. Existing `medousa-sdk` remains daemon HTTP client, not the embeddable agent facade.
- Basic offline agent: injected local/mock model, in-memory execution/session, cancellation and bounded event stream, no cloud/daemon/database. Optional features for genai, persistent SQLite, Surreal, Locus, Grapheme, browser, shell, computer and remote transport; keep default dependency tree and memory budget measurable.

## Extraction sequence and regression gates

1. Finish contract/lifecycle migration above; verify backend parity with disposable memory/SQLite/Surreal, cancellation/recovery races and schema/authority snapshots; no durability switch.
2. Move daemon-free turn orchestration from `src/agent_runtime/{turn_orchestrator,turn_services,provider_stream}` into existing runtime, inject host services via `ports.rs`; golden turn, streaming, cancellation and tool authorization tests must pass on both daemon and headless caller.
3. Build ergonomic agent builder/model/session/tool/event/cancel API atop that runtime, no second engine. External offline smoke test, dependency tree and bounded queue/token/deadline budgets.
4. Extract portable tools and optional Locus adapter from files above; test default feature exclusion and opt-in behavior. Compose harness profiles as policy and capability selection, not separate engines.
5. Verify external consumer(s), including Shashi as constrained deployment example, using resource budgets and offline tests; converge daemon onto identical runtime. No facade/harness/Shashi implementation in slice 1.

## Verification receipts (Mac, Rust 1.100)

- Baseline `cargo check --locked -p medousa-runtime`: passed.
- `cargo check --locked -p medousa --lib`: passed after migration.
- `cargo check --locked -p medousa --tests`: passed (typecheck only).
- `cargo test --locked -p medousa-runtime --lib`: 174 passed.
- `cargo test --locked -p medousa-admission --lib`: 3 passed (durable lost acknowledgment/reopen, concurrent admission, Forge projection).
- `cargo test --locked -p medousa-tool-macros`: trybuild passed.
- `cargo test --locked -p medousa-runtime --test stasis_execution`: 1 passed (stale incarnation reports error, not false).
- `cargo clippy --locked -p medousa-runtime -p medousa-tool-macros -p medousa-admission --all-targets -- -D warnings`: blocked by existing `medousa-forge/src/automation.rs:171` type_complexity in unchanged code.
- `cargo clippy --locked -p medousa-runtime -p medousa-tool-macros --all-targets -- -D warnings`: passed.
- `cargo fmt --all` applied to affected files only (unrelated formatting reverted); `git diff --check` clean.
- `cargo tree --locked -p medousa-runtime -e features -i stasis-rs`: single pinned 0.19, llm-genai/genai/http-client/llm-chat/locus; no Stasis persistent backend on isolated runtime. `cargo tree --locked -p medousa -i rusqlite`: direct registry dependency shared with Stasis.
- Full workspace test/lint, existing persisted SQLite migration fixture and daemon behavioral suite not established here; remaining disk ~19 GiB. Do not treat compile checks as behavioral parity.
