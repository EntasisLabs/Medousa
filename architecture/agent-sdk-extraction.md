# Agent SDK extraction — slice 1

> Reconciliation onto main `25a154f5`: the receipts and baseline below are historical SDK-branch evidence, not verification of the reconciled head. Main #199 replaced the inert `medousa-admission` and script-preview crates with direct governed Bot dispatch and event-script execution; those retired crates are deliberately not restored. The current qualification includes the existing Grapheme automation and runtime suites plus the independent agent consumer CI job.

## Baseline and dependency decision

Baseline `482b359fdf51c19536b31b998baf427b92109491` is the local dependencies-update tip (11 commits ahead of origin). Stasis main at `aefc94d61ecdaee548bb8e30e1662f96e91b9007` declares 0.19.0 and the official repository `https://github.com/EntasisLabs/stasis`. Pin that exact commit in workspace.dependencies; when released replace the git/rev with `version = "=0.19.0"` and regenerate the lock. No upstream patch. Reviewed upstream SDK runtime, typed identity example, typed contracts/handles, job stores, registry and scheduling source. Stasis now gates SQLite, filesystem environment and native Surreal connections explicitly; preserve full daemon capabilities. Runtime separately selects llm-genai and locus. SQLite 0.43 now resolves directly, removing the old rusqlite forwarding patch; verify existing SQLite files before deployment.

## Capability map and boundaries

| Area | Current implementation | Ownership / extraction boundary |
|---|---|---|
| Agent loop/model | `crates/medousa-runtime/src/{tool_loop,ports,credentialed_ai,windowed_client,loop_state,turn_control,turn_orchestration,provider_stream}.rs` | Portable prepared-turn execution, bounded streaming and per-target retry; daemon prompt assembly, routing and delivery remain adapters in `src/agent_runtime/{prompt_prep,turn_orchestrator,turn_services,turn_worker}.rs` |
| Jobs/backend | `src/runtime/{platform,stasis_wire,stasis_surreal_schema}.rs`, `runtime_composition_ext.rs`, `runtime_job_spec.rs` | Stasis execution, storage, scheduling, retries, fencing; host selects backend; this slice delegates eight dispatch methods and worker pass to RuntimeSdk, four handler registrations use SDK |
| Governed admission | `crates/medousa-admission`, `src/daemon/{jobs,continuations}.rs`, `assistant_assignments.rs`, `runtime_stop.rs`, `workflow.rs` | Stasis atomic submission replaces check/insert race; retain event reservation, trusted provenance comparison, ownership and approvals, workflow semantics, host lifecycle |
| Tools | `src/typed_tools/{catalog,contract,stasis_adapter}.rs`, `tool_registration_groups.rs`, `crates/medousa-tool-macros` | Stasis registry/execution; retain stable Medousa IDs, normalized model schemas, policy and tool exposure. Dynamic names now checked against explicit governed IDs. No authority inferred from registration |
| Session/events | `crates/medousa-session`, `src/session_store.rs`, `session_lifecycle.rs`, `agent_runtime/turn_worker` | portable session state/event types, host owns durable session catalog, routing, delivery and identity |
| Memory | `src/runtime/{memory_bundle,persistent_locus}.rs`, `locus_service.rs`, `locus_memory.rs` | Locus owns memory representation/retrieval/storage; Medousa owns policy, identity and session scope; optional portable adapter |
| Optional capabilities | `src/{browser_tools,native_shell,grapheme_runtime,computer_tools,work_environment_tools}.rs`, Forge, MCP | explicit host grants and optional capability bundles; not dependencies of basic agents |

## Compatibility and remaining gates

The current dependency is Stasis 0.19.0 at exact remote revision `c84276a5e8cec30e632547f1f32a1f31b343c69d` ([PR 60](https://github.com/EntasisLabs/stasis/pull/60)), pending upstream merge and release. Replace the pin only with a release containing both fixes. The historical findings below describe the previous pin, not the current API.

Artifact maintenance now uses one logical job name, explicit legacy registration and a v1 typed consumer sharing the same maintenance implementation. New schedule templates use the typed envelope; previously materialized raw jobs remain readable. External labels and schedule metadata project the logical payload and check the version before interpreting or modifying it. No existing daemon data was opened. The typed success diagnostics are `{status, output}` rather than bare report fields; raw jobs keep their original diagnostics. Maintenance reports contain counts/settings, not chat output or citations. Text-producing jobs remain raw (their existing diagnostics and execution provenance are observable by channel delivery, report endpoints and continuation handling). Other raw adapters remain intentionally exclusive: delegation and work-environment jobs checkpoint execution and carry host governance data; turn workers, recurring turns, sandbox and portable handoffs depend on raw payload readers and existing delivery contracts; workflow jobs expose their raw plans. Arbitrary user-defined recurring payloads are not automatically promoted. The `version` and `payload` keys are reserved at the envelope root for mixed consumers; do not register arbitrary raw handlers as legacy without checking their wire shape. Maintenance has neither reserved key at its root. Other protocol versions such as `schema_version` and `lifetime_policy_version` are distinct, and nested protocol fields are not envelope markers.

Pending-only runtime job/workflow and workspace card cancellation now call native `cancel_if` (which delegates to `cancel_execution_if`) with the observed incarnation and exactly Enqueued/Leased. Missing/stale observations do not authorize replacement jobs, disallowed states preserve the not-cancelable response. Delegation is different: the owner explicitly authorizes stopping discovery/remote work, so Running remains permitted only on the delegation cancellation path after existing ownership and delivery checks. Correlation metadata patching is not terminal publication and retains its existing storage adapter. No new scheduler or store transaction layer was introduced.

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

### Phase 1 review follow-up (Stasis aefc94d61ecdaee548bb8e30e1662f96e91b9007)

The artifact-maintenance family is a concrete compatibility gate. Its persisted
schedule and jobs use `workflow.medousa.artifact_maintenance`, a bare JSON
payload with top-level `display_name` and defaulted retention fields. The
recurring materializer copies the payload unchanged. The daemon exposes the job
name and reads the label from that raw payload. A distinct versioned name is
therefore not a transparent migration; routing only at registration is also
insufficient. The regression in `artifact_maintenance_job.rs` uses the actual
schedule producer and payload, with a harmless probe instead of deleting
artifacts. It demonstrates raw dispatch and duplicate materialization prevention
in memory, SQLite reopen and SurrealKV process restart, as well as the failure
of typed-only dispatch. A typed envelope passed to the raw serde decoder even
silently substitutes default retention values. Keep the raw handler for now.

Bounded upstream proposal (no upstream changes in this undertaking): allow
explicit registration of a legacy raw decoder alongside versioned consumers
under the same logical job name, selecting by validated envelope/identity rather
than name alone (`application/runtime/job_registry.rs`, `store_runtime.rs`,
`typed_job.rs`). Expose a typed submission/schedule constructor that can preserve
legacy payload representation during a mixed-version rollout, or specify a
stable external projection of the envelope. Reject malformed envelopes rather
than treating them as legacy raw input. First qualify old schedule materialization,
old jobs, new jobs, retry identity, diagnostics and external label projection;
then migrate one producer/consumer pair, leaving raw support through the replay
horizon. Do not create a second scheduler or job registry.

Cancellation is a separate **blocking** gate. The 0.19 `JobStore::save` rejects
terminal publication; the 0.16 memory implementation already rejected terminal
saves too. The existing pending-only product paths (`runtime_tools.rs` job and
workflow cancel, `workspace/actions.rs`) therefore fail closed, not successfully
cancel. `runtime_tools::tests::jobs_cancel_marks_job_canceled` now has an observed
failure, not a parity claim. `cancel_execution_fenced` in
`ports/outbound/runtime/job_store.rs` fences name/version/incarnation but not
state. `application/runtime/in_memory_runtime.rs::cancel_execution_locked`,
`infrastructure/runtime/surreal_job_store.rs::cancel_execution_internal` and
`infrastructure/sqlite/safety_stores.rs::cancel_execution_fenced` implement native
terminal publication; the in-memory state lock is private. A get/check followed
by fenced cancel is not atomic: the worker may enter Running between them.
The portable regression demonstrates exactly this interleaving. No safe
cross-backend adapter using the public APIs has been established. Do not replace
this with a process-local mutex, direct SQL terminal update, or an unrestricted
cancel. Those would bypass distributed execution or native receipt/outbox safety.

Propose adding an allowed-state predicate (or observed revision plus state) to
native fenced cancellation, checked in the same transaction/lock as terminal
publication. Return distinct missing, stale incarnation, disallowed state,
already canceled and committed outcomes. Keep existing unrestricted cancellation
for callers that actually authorize Running. Test worker-claim races, stale IDs,
repeat calls and receipt/outbox/cleanup atomicity on all three backends. Then
replace pending-only terminal saves, separately reconcile delegation's remote
control and delivery ordering, and verify full lease-expiry recovery before SDK
extraction. No duplicate execution infrastructure is justified.

Review verification: machine had 16 GiB RAM, 10 CPUs, 16 GiB available disk
before full codegen, 12 GiB afterward. All fixtures were disposable; no live
runtime was started. Commands/results:

- `CARGO_INCREMENTAL=0 cargo test --locked -j 3 -p medousa-runtime --test stasis_execution`: 3 passed (typed identity/idempotency, raw collision, cancellation gap).
- `CARGO_INCREMENTAL=0 cargo test --locked -j 2 -p medousa --lib typed_tools::tests -- --test-threads=1`: 12 passed, including mismatched governed ID rejection.
- `CARGO_INCREMENTAL=0 cargo test --locked -j 2 -p medousa --lib artifact_maintenance_job::compatibility_tests -- --test-threads=1`: final run 4 passed; initial runs identified missing schema bootstrap and retained embedded Surreal lock (resolved in fixture by using daemon schema initializer and separate test process).
- Against the compiled daemon lib-test binary, `daemon::router::tests --test-threads=1`: 16 passed; `daemon::request_boundary::tests --test-threads=1`: 9 passed; `runtime::stasis_surreal_schema::tests --test-threads=1`: 1 passed; `runtime_tools::tests::jobs_cancel_marks_job_canceled --test-threads=1`: 1 failed (terminal save requires native commit).
- Full daemon link succeeded with macOS compact unwind size warning. Full backend cancellation/lease-expiry recovery parity remains unverified. Phase 1 is not closed.

### PR 60 integration verification

The historical blocker above is superseded by the pinned API. Disposable memory, SQLite reopen and SurrealKV process restart fixtures exercise raw materialization, mixed dispatch, typed submission and retry with non-default retention values, idempotency, queued/leased cancellation, running rejection, stale incarnation, repeated cancellation and lease recovery. The fixture uses a harmless probe instead of deleting real artifacts. The production consumer shares the existing maintenance function.

Build commands use `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`, `--locked -j 2` and the existing shared build cache. `cargo tree --locked -p medousa-runtime -i stasis-rs --depth 1` confirms the exact Git revision. No publication, merge or deployment.

Final targeted results (current pin):

- `cargo check --locked -j 2 -p medousa --tests`: passed during integration; subsequent full lib-test build passed on the final source.
- `cargo test --locked -j 2 -p medousa-runtime --lib --test stasis_execution`: 174 library + 3 integration tests passed.
- `cargo test --locked -j 2 -p medousa --lib delegation::async_spawn_tests -- --test-threads=1`: 7 passed. The old fixture attempted to save into an empty store; the corrected fixture admits a job before restoring its checkpoint, preserving a valid local incarnation/version. SQLite delegation remains unsupported by product policy.
- On that final daemon test binary, with `--test-threads=1`: `artifact_maintenance_job::compatibility_tests` 4; `runtime_tools::tests` 11; `daemon::router::tests` 16; `peer_scope::tests` 20; `daemon::request_boundary::tests` 9; `runtime::stasis_surreal_schema::tests` 1; `recurring_handlers::tests` 3; `workspace::actions::tests` 3. All passed (74 daemon tests including delegation, 251 total including portable tests).
- macOS linker compact-unwind warning remains. Full workspace CI and live daemon deployment were not run. Historical strict Clippy blocker remains outside this change.


### Slice 2 — portable routed-turn execution (baseline 8c820683; follow-up from 6604a333)

`TurnOrchestration::run_routed_turn` now owns the foreground tool-turn route iteration, same-target retry, fallback, continuation, legacy recovery, terminal outcome selection and stream drain. Production `turn_orchestrator` and the offline golden harness invoke this entry. Route preparation supplies a model-specific pipeline, request and gate; failure classification, route notices, primary publication and continuation prompt preparation are narrow host inputs, not callbacks that execute the loop. `run_target` is called only by the shared routed entry; worker execution and prompt-only activation retain the shared prepared-attempt primitives. No second tool loop was introduced.

Ownership after extraction:

- `prompt_prep` and `turn_services`: host prompt assembly, activation, model eligibility/ordering, credentials, exposed registry and policy composition.
- `turn_orchestrator`: host route construction, continuation eligibility and prompt preparation, checkpoint/session routing, governance and final delivery. No foreground tool-route iteration or recovery attempt loop remains here.
- `turn_orchestration`, `provider_stream`, runtime ports, budget, completion FSM, windowing and tool loop: portable execution and transitions. Checkpoint persistence and session events are injected. A failed checkpoint boundary write fences replay from a stale snapshot within the target attempt; missing required safe resume or read failure terminates instead of retrying. Cancellation/deadline stops retry and fallback.
- `turn_worker`: host job lifecycle, admission, governance and worker routing; prepared execution uses shared stream/attempt path.

Verification on shared target with `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`, `--locked -j 2`:

- `cargo check --locked -j 2 -p medousa --lib`: passed during extraction; final source compiled by both test runs below.
- `cargo test --locked -j 2 -p medousa-runtime --lib`: **191 passed** (1.01s). Seven routed fixtures cover same-target retry/fallback and route exhaustion, continuation and legacy recovery, recovery exhaustion and visible failure, completed-tool checkpoint replay, checkpoint read/write failure, and in-flight cancellation. Existing streaming golden harness uses the routed entry, including denied-tool recovery. Assertions include route notice order, session receive sequence, model dispatch counts, publication, checkpoint status and tool replay count.
- `cargo test --locked -j 2 -p medousa --lib agent_runtime:: -- --test-threads=1`: **391 passed**, 1924 filtered (29.85s). The production completion adapter fixture runs the routed entry with both actual daemon ports and an in-memory model-completion port and compares the recorded event vector exactly; terminal drain assertions remain. macOS linker warned about compact unwind table size.
- `cargo tree --locked -p medousa-runtime --no-default-features -e normal --prefix none` and `cargo tree --locked -p medousa-runtime -i rusqlite`: no manifest/lock changes, exact Stasis pin `c84276a5e8cec30e632547f1f32a1f31b343c69d`. Existing Stasis `locus` feature pulls `locus-sqlite-adapter -> rusqlite`; not newly introduced and no unrelated feature refactor attempted.

### Slice 2 bounded adapter comparison follow-up

`turn_completion::shared_turn_tests` now compares six scenarios through the same routed runtime entry. The daemon branch uses the production `DaemonToolRunEventPort`, `DaemonModelResponseEventPort`, `DaemonTurnPresentationPort`, `TurnExecutionContext::receive` and successful terminal delivery adapter. Its session receipt is opened and settled through `NativeSessionWait` and the production wait-store adapter backed by a disposable Stasis in-memory runtime. The headless branch implements the runtime event ports independently and has a one-use in-memory session receipt, with no daemon context. The scripted provider, registry, route classification/selection, continuation request and publication callback are intentionally fixture inputs to both runs.

| Case | Expected dispatches (primary / fallback / continuation) | Allowed probe invocations | Terminal |
|---|---:|---:|---|
| Streaming | 1 / 0 / 0 | 0 | direct prose `answer` |
| Retry then fallback | 2 / 1 / 0 | 0 | `fallback` |
| All routes exhausted | 2 / 0 / 0 | 0 | transport error |
| Continuation | 1 / 0 / 1 | 0 | `synthesis`, two finish receipts |
| In-flight cancellation | 1 / 0 / 0 | 0 | cancellation error, no fallback |
| Unregistered tool denial/recovery | 3 / 0 / 0 | 1 | `done`, denied receipt followed by allowed probe and finish |

The comparison records the ordered route notices, session pending/completed transitions and receive results, dispatch/session-result presence, streamed content and reasoning, model fences including text, model receipts, tool start/finish with round/name/status/input/output and correlated run IDs, publication, terminal outcome/reason/invocation count, delivered text/tool names or error, dispatch counts and serialized runtime orchestration state. Generated tool run IDs are mapped to first-start ordinals and checked for uniqueness and finish correlation; no event sorting or timing-based filtering. The event projection is semantic rather than raw wire: daemon-specific input/output summaries, artifact receipt metadata, ledger, scratch persistence and outer failure formatting are not compared. Explicit assertions additionally guard terminal drain, single delivery, single consumption of the session receipt, route order, continuation publication order, denial recovery and no dispatch after cancellation. Retry and fallback use fresh attempts: the consumed session event is not re-injected into the new attempt's prompt, consistent with the pre-extraction attempt inputs; this is not a claim of cross-attempt session transcript replay.

Checkpoint boundary: the production `CoderTurnCheckpointController` requires an admitted Forge lease, entry context, and bound Coder registry; attaching it to this generic foreground adapter fixture would conflate the Coder execution environment with headless execution. The comparison therefore runs without a checkpoint. Existing runtime routed fixtures separately verify safe checkpoint read/write failure, resume and completed-tool replay fencing; the daemon regression suite includes production checkpoint-store persistence/recovery tests. No process-crash durability, live provider, complete session transcript persistence, full authorization matrix, or exhaustive wire parity is claimed. Denial here is the shared registry's unregistered-tool recoverable error, not a synthetic simulation of every daemon governance denial. Prompt-only activation and delegated-worker scheduling remain host-composed; no architectural expansion, SDK facade, Shashi, deployment or upstream changes.

Final follow-up verification (same shared target and build flags above):

- `cargo test --locked -j 2 -p medousa-runtime --lib`: **191 passed**, 0 failed (1.04s).
- `cargo test --locked -j 2 -p medousa --lib agent_runtime:: -- --test-threads=1`: **396 passed**, 0 failed, 1924 filtered (34.59s), including all six adapter comparisons and existing production checkpoint regression tests. Existing macOS compact-unwind linker warning only.
- `git diff --check`: clean. No manifests or lockfile changed. Approximately 7.0 GiB free after verification.

No production regression requiring an architectural change was found by these comparisons.

### Slice 3 — embeddable public agent (baseline 6450a429)

`crates/medousa-agent` owns the public builder, session handles, storage and
lifecycle contracts, typed stream and terminal result. `medousa-sdk` remains the
HTTP client. The facade composes a single injected route through
`TurnOrchestration::run_routed_turn` and the existing prepared execution,
Stasis registry and runtime window/budget/boundary primitives. It does not
schedule jobs or implement model/tool retries. `EmbeddedAgent` is a completion
profile in the shared FSM: after tools, a nonempty final answer completes the
turn without requiring `turn.finish`. Host profiles retain their semantics.

```rust
use medousa_agent::*;
// injected_model implements Model (the native Stasis chat port).
# async fn demo(injected_model: impl Model + 'static) -> Result<()> {
let agent = Agent::builder().model(injected_model).build()?;
let answer = agent.prompt("Hello").await?;
let session = agent.session();
session.prompt("Remember blue").await?;
let mut stream = session.stream("What color?");
while let Some(event) = stream.next().await {
    if let Event::Terminal(result) = event { let answer = result?; }
}
# Ok(()) }
```

Runnable rustdoc in the crate uses a local model; the independent workspace
`crates/medousa-agent/tests/external` uses only public APIs. `expose_tool` is an
explicit static grant for all sessions of that agent (native Stasis typed tool
contract); unregistered calls return recoverable tool failures. Use separate
agents for different grants. Registry is private after build. No daemon host
control tool registration. `Agent::prompt` is stateless; `Session` clones share
one non-waiting turn lock (overlap returns Busy). Independent sessions may run
concurrently; injected model and handlers must support that. Session storage
commits successful user/final assistant pairs atomically; no partial history on
failure, no rollback of tool side effects, no durable execution replay or
session reattachment API. History and session count are not globally bounded;
applications should scope agent lifetimes or implement bounded storage. The
existing `medousa-session` process/PTY session implementation is not a chat
transcript store and is not added as a dependency.

Lifecycle start and pre-commit hooks may reject; finish observes the result of
admitted turns, including errors, not Busy. Explicit cancel and stream drop
settle through the turn boundary; dropping a direct prompt future abandons the
turn without guaranteed finish notification. Hooks and synchronous storage must
be short, atomic and nonpanicking; no asynchronous interruption of a commit
already underway. Models and handlers must yield and own their work (no detached
producer or blocking inference on the Tokio worker). Cancellation drops owned
futures, not arbitrary external effects. The shared stream bridge now retains
its owned pump handle while draining so aborted drains abort the pump on drop.

The public stream is a bounded event queue (default 32, max 1024); nonterminal
events exceeding 64 KiB of debug representation or queue capacity fail the
turn with Overflow rather than blocking or silently losing events. Accepted
items precede one terminal result via the task join, even on overflow. Terminal
result itself is not subject to event queue size. Per-model ingress is bounded
and drained in the model future before model-completed publication. Dropping the
stream requests cancellation; completion already committed cannot be revoked.
This bounds queued events, not arbitrary model/tool allocation or the size of
terminal results. Default limits are 60s, 8 actual model dispatches, 8192 input
window tokens, 1024 output tokens per dispatch, 65536 cumulative estimated
input plus reserved output. Shared window policy applies additional safety and
observation reserves. Actual dispatch counter is a hard ceiling; token counts
are estimates (UTF-8 bytes/protocol framing on the injected target, reported
completion usage if available). The output hint is passed to the model and the
returned response checked; a noncooperative model may spend more before
returning. Tool effects already dispatched cannot be undone. No global RAM or
provider billing guarantee.

Feature/dependency evidence: runtime defaults retain `provider` and `locus`
for existing daemon consumers. Agent disables both; its opt-in `provider`
exports the credentialed adapter. The opt-in is an adapter gate, **not** a
network-stack removal flag. External default and `--features provider` trees
both contain genai 0.6.5, reqwest 0.12.28 and 0.13.5, pinned Stasis 0.19.0 at
`c84276a5e8cec30e632547f1f32a1f31b343c69d`, and Medousa agent/runtime/engine/types
only. Neither tree contains Locus, rusqlite, Surreal, daemon, Forge, browser or
MCP. Stasis at this pin selects mutually different native chat type families
with and without `llm-genai`; `llm-genai` itself enables `http-client` and GenAI
TLS. The existing prepared runtime uses GenAI message parts, tool calls,
options and response usage throughout. Removing both HTTP dependencies safely
requires migrating that shared chat contract and daemon provider adapters,
not just disabling a flag; left as a concrete follow-up rather than creating a
second engine or pretending the default graph is HTTP-free. The fixture
executes offline without provider credentials or network calls.

Verification (shared `CARGO_TARGET_DIR=/Users/theelevators/medousa/Medousa/target`,
`CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`):

- `cargo test --manifest-path crates/medousa-agent/tests/external/Cargo.toml --locked --offline -j 2`: 6 passed, covering prompt/session isolation, typed tool and denied recovery, ordered model/tool/terminal events, live deltas, cancellation/busy/deadline/drop, round and cumulative token limits, slow-consumer overflow and pre-commit rejection.
- `cargo test --locked --offline -j 2 -p medousa-agent --doc`: 1 passed.
- `cargo test --locked --offline -j 2 -p medousa-runtime --lib --test stasis_execution`: 191 + 3 passed.
- `cargo tree --manifest-path crates/medousa-agent/tests/external/Cargo.toml --locked --offline -e normal --prefix none` and same command with `--features provider`: evidence above; opt-in execution not tested.
- `cargo test --locked --offline -j 2 -p medousa --lib agent_runtime:: -- --test-threads=1`: attempted; shared target had to rebuild daemon dependencies, interrupted while compiling medousa at ~2 GiB free to avoid exhausting disk. No daemon regression count for Slice 3; previous Slice 2 counts are not current verification. Final free space ~1.9 GiB. No unrelated cache deletion.

### Slice 3 owner-review follow-up (baseline 5b5022d9)

The external fixture now includes five additional adversarial public-API tests.
Cancellation, deadline and stream drop each wait for actual entry into a pending
first tool in a two-call batch; the owned drop guard must fire exactly once,
no second tool or follow-up model may dispatch, and seeded history must remain
unchanged with no commit attempt. Busy overlap invokes no hooks; the same
session must subsequently complete and commit successfully. Injected atomic
store load/commit failures and start/pre-commit hook rejection check exact
error propagation, call counts, preservation of existing history, finish-hook
outcomes and reuse. A one-slot stream queue overflows before tool dispatch,
retains the accepted event, delivers exactly one terminal Overflow and permits
reuse without committing the failed turn. Existing natural completion after
tools, ordered deltas, model cancellation and overflow tests remain green.
No production issue was reproduced; no engine changes were needed.

Final verification using the same shared target, offline/locked flags and
profiles described above (code/test commit `d7da5ac76`):

- External fixture: **11 passed**, 0 failed (including all five new tests).
- `medousa-agent --doc`: **1 passed**, 0 failed.
- `medousa-runtime --lib --test stasis_execution`: **191 + 3 passed**, 0 failed.
- Daemon `agent_runtime::`: **396 passed**, 0 failed, 0 ignored, 1924 filtered.
  The exact Cargo command above compiled and linked the test executable;
  a 512 MiB disk guard interrupted Cargo after the linker warning, before its
  success receipt. The freshly generated Mach-O arm64 executable
  `$CARGO_TARGET_DIR/debug/build/medousa/3de089fc142fe99e/out/medousa-3de089fc142fe99e`
  passed `codesign --verify --verbose=2`, listed 396 tests with `--list
  agent_runtime::`, then ran `agent_runtime:: --test-threads=1` directly
  with exit 0. This is a completed test regression, not a successful Cargo
  wrapper invocation; no stale binary or baseline test count was substituted.
- `cargo check --manifest-path crates/medousa-agent/tests/external/Cargo.toml
  --locked --offline -j 2 --features provider --tests`: passed, no credentials
  or provider calls. This is an opt-in compilation check, not provider execution.

Disk accounting: initial available space was 1.7–1.9 GiB. The shared target
uses Cargo's per-crate build layout; a separate existing daemon cache was
inspected read-only. A comparable daemon output occupied 1,493,192 KiB including
objects; with a 512 MiB guard reserve, the planned minimum was 2,065,899,520
bytes free. After confirming no relevant build/test process was active, only
three SDK undertaking test units (external, runtime unit and Stasis integration,
99,192 KiB total) were removed from the shared target after successful tests.
The daemon build reached a transient low of 451,313,664 bytes while linking;
free space recovered to ~996 MiB after the guard stopped Cargo. After the daemon
regression, 403,412 KiB of this attempt's disposable `.rcgu.o` intermediates
were removed; the verified test executable was retained. Provider check finished
with ~1.2 GiB available. No unrelated caches, worktrees, user files or daemon
runtime outputs were removed. The build guard explains why the Cargo wrapper
did not finish; it is not a remaining test failure.

The owner-review scope does not require an HTTP-free transitive graph. The exact
Stasis pin and honest coupling description above remain unchanged; migration
is future work, not a blocker for this acceptance. No mandatory cloud service,
publication, deployment, upstream change or daemon convergence.

Owner-requested final cleanup (after verification): removed the retained daemon
unit `debug/build/medousa/3de089fc142fe99e` and SDK-only
`debug/build/medousa-agent` and `debug/build/agent-external-consumer` directories
under the shared target, after checking for active processes. These were
710,636 KiB of disposable outputs, in addition to the 502,604 KiB previously
removed. Available space increased from 1,271,460 to 1,983,108 KiB (~1.89 GiB).
The source fixture, exact pin, commits, and review evidence are preserved;
shared dependencies and unrelated caches were intentionally left intact.
The four `/tmp/medousa-sdk03-*-review.log` files are retained as test evidence.

### Slice 5 — opt-in adaptive harness (baseline addf36cfd006eb4ddb4f4cd0e33f72718aaefd20)

`medousa-agent` exposes `Profile::{Minimal, Compact, Full}` and composable
`Harness`. The portable runtime remains the sole turn loop, window compiler,
round/cumulative budget meter, error fuse and completion FSM. An SDK-local
registry view freezes the explicitly granted provider names under a deterministic
catalog budget, then fences both native invocation methods against that view.
No daemon runtime changes, dependencies or lockfile changes. See
[SDK profile documentation](../docs/sdk/README.md#adaptive-harness-profiles)
for policy defaults, measured scripted comparison and limits.

The opt-in `locus` feature is port-only: an authorized Stasis
`MemoryContextReader` must be injected with a tenant/session allowlist and
bounded precision recall. It uses existing runtime round context injection.
It cannot extract daemon provisioning/authorization, and the Locus port does
not return tenant IDs; the reader must enforce tenant scope. No second store,
implicit memory grant, or host service. The fake reader fixture exercises the
real port contract, not a live Locus backend. Full likewise does not imply
host-specific tools. Host-specific verification can use the existing lifecycle
pre-commit hook; structural receipts are not proof of arbitrary task success.

Verification (offline, locked, one job, shared target, incremental/debug off):

- `cargo check --offline --locked -j 1 --manifest-path crates/medousa-agent/tests/external/Cargo.toml --tests --features locus`: passed (`/tmp/slice5-check.log`, initial source).
- `cargo test --offline --locked -j 1 --manifest-path crates/medousa-agent/tests/external/Cargo.toml --tests --lib`: 20 passed, including 13 previous tests and 7 profile tests (`/tmp/slice5-default-test.log`). Recall fixture compiled out.
- Same command `--features locus`: 21 passed including scoped recall fixture (`/tmp/slice5-test.log`).
- `cargo test --offline --locked -j 1 -p medousa-runtime --lib`: 191 passed (`/tmp/slice5-runtime.log`).
- `cargo test --offline --locked -j 1 -p medousa-agent --lib`: successful, no unit tests (`/tmp/slice5-sdk.log`); external suite is the SDK regression.
- `cargo tree --offline --locked --manifest-path crates/medousa-agent/tests/external/Cargo.toml -e normal` with and without `--features locus`: identical normal graph (`/tmp/slice5-{default,locus}-tree.txt`). No daemon/Locus backend in graph.
- `rustfmt --edition 2024 --check` on touched Rust sources and `git diff --check`: passed.
- Measured fixture output `/tmp/slice5-metrics.log`: same task and model, 3 model calls, 2 tool calls, 42 result, 10 vs 4 schemas, combined catalog/messages 8808 vs 6216 bytes. This is not a Shashi performance benchmark.

Disk safety: shared target reused despite nonstandard Cargo build output layout;
no competing Cargo/rustc process observed before builds or cleanup. Guard sampled
free space every 0.5 s with a 1.3 GiB stop threshold. Lowest recorded free bytes
1,662,783,488. Deleted only explicit test receipt paths and dep-info confirmed
undertaking paths, 317,870,080 allocated bytes total. Shared dependencies and
logs preserved. Daemon link/regressions, optional collection matrix, live Locus
backend, provider integration and broader workspace checks deferred; no daemon,
collection or provider implementation changed. No network build/push/deploy.
