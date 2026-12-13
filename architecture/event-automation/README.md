# ADR: project committed Forge integrations, not notifications (0 → 1A)

Decision on `medousa/dependencies-update` (`6335cfedc`): use the Forge journal as the replayable
source and medousa-store atomic publication for a per-work dispatch ledger.
No producer callbacks, scheduler, agent hooks, registration route or job execution.
The private admission crate reuses locked Stasis 0.16.0 and SurrealDB 4.1.0.
Grapheme SDK/runtime remain at 0.12.0; no scripting changes.

**Current execution:** see [local event scripts](recovery.md#local-event-script-execution-after-the-static-gate). The original scope above is historical.

**Post-1A:** see [Crash recovery and module upgrade gate](recovery.md) for the
implemented witness and durable admission adapter. The source traces below
describe the original baseline, not the repaired paths.

## Historical source map (pre-recovery)

* `src/agent_runtime/daemon_interactive_turn.rs`: run_daemon_interactive_turn →
  run_agent_turn → run_agent_turn_inner. The sink's tracked TurnCompleted covers
  Completed, Failed, Cancelled, Fatal and FuseExhausted **and** NeedsInput and
  Checkpointed (698–704, 895–1048). The last two are pauses, not ended events.
  plan_coder_recovery (1733ff) can choose semantic rather than exact recovery;
  initial_resume_state is gated on the checkpoint sink (2131–2206).
  `turn_orchestrator.rs:1024ff,1669` restores state/budget and consumes the
  pending resume. This rejoins the same settlement path. Never count replayed
  stream frames, restored calls or resume itself as another terminal fact.
* `src/agent_runtime/turn_worker/run.rs:1684,1742,1966,2010–2103` includes early
  failures and cancellation racing success; worker store updates to Completed,
  Cancelled or Failed precede parent delivery. `host_resume.rs:32–116` maps and
  serializes live/recovery delivery; parent wake/feed is not another worker end.
  Future producers need durable logical turn/worker IDs and terminal commits,
  separate from batch settlement and loop exit. No agent producers in 1A.
* `crates/medousa-work/src/events.rs` selects committed graph commands after
  an acknowledged revision; `medousa-types/src/work_unit.rs:332ff` binds an
  actor, exact resources, scope revision, expiry and kinds. Stop, pause, expiry,
  terminal and scope change affect status. This is an actor inbox, not proof of
  a Git transition or permission to execute. Don't consume its cursor. Follow
  the exact scope and exclusive cursor pattern on the Forge sequence instead.
* `medousa-forge/src/forge.rs:293,2680–2840`: owner append, not cache or UI.
  Integrate starts, update_ref_cas succeeds before BaseRefAdvanced; then
  DispositionApplied, OperationCommitted(Accepted), then StateChanged. Use
  the operation commit as the boundary even if the later state append is lost.
  `reconcile.rs:499–630` verifies a recorded ref on roll-forward and may repeat
  disposition. A crash after CAS but before recording the effect can leave no
  proof (even a preserve fallback); never infer merged from HEAD, approval,
  detail text or acceptance. That Git/journal gap requires separate owner repair.

## Admission counterexamples (source traces, not production incidents)

1. Registry stasis-rs 0.16.0 `src/application/runtime/inbound_trigger.rs:133–190`:
   insert_if_absent(K→J) succeeds → kill before jobs.insert → restart with K →
   Exists returns Duplicate(J) without checking J. Error rollback cannot run
   after death. Receipt and job are separate port calls.
2. `src/workflow.rs:899–959`: preflight is separate; strategy → ToolJobSpec,
   optional child wiring → `runtime_composition_ext.rs:136` InMemory/Surreal
   enqueue. Kill after enqueue before local acknowledgment: retry generates a
   different wf-job UUID; workflow correlation isn't a uniqueness constraint.
   Stasis 0.16 checks Surreal CREATE errors, but this is not an atomic
   receipt + job contract. See the pinned API audit in [recovery](recovery.md).

No upstream change for inert projection. Before live use require an upstream
atomic admit-or-get (or proven equivalent durable adapter), verifying existing
job identity and payload digest on conflict/unknown outcome. Use dispatch key
as stable admission key, recheck grant, then record returned job reference;
never translate a duplicate receipt alone into success. Stasis owns execution
and retries; effects still need separate idempotency. No Dispositor.

## Authority matrix

| Principal / input | Allowed | Not implied |
|---|---|---|
| Daemon holding workshop Forge root | Bind trusted workshop + exact work, stage local match revisions, read own ledger | No caller-selected root or wildcard |
| Committed journal | Supply typed facts for that work | No target, grant, script, destination or actor delegation |
| Subscription revision | Select accepted (optional disposition) or merged after exclusive registration sequence | No replay into later revisions, no job authority |
| Projector | Record independent pending identities, reconcile to denied (no grant) | Never enqueue, deliver, invoke, or upgrade denied history |
| Agent, remote source, graph subscriber | None through this API | Neither source trust nor inbox access authorizes a run |

## Frozen v1

See `forge-v1.json`. Origin is fixed; work is correlation, integration operation
is causation. Event ID is work:commit-sequence:kind within workshop. Merge needs
one same-operation BaseRefAdvanced with distinct full nonzero OIDs of identical
width and fast-forward disposition. No free text, paths, refs or evidence.
Dispatch key = (workshop, event ID, subscription ID, revision). Revisions are
immutable within work, effective for subsequent commits until superseded.
Replay derives matches from the journal, atomically publishes missing rows,
then settles each independently. Crash before publish: replay; after publish:
resume pending; after settlement: retain terminal row. No exactly-once effects.
Future daemon startup and post-commit wake should call the same asynchronous
reconciliation for each scoped work, outside producer locks. No live wiring here.

## 1A integration seams and limits

`medousa_forge::automation` requires a trusted `Arc<Forge>` with the existing
`ForgeExecutionService` attached. `Projector::new` takes the daemon's workshop
identity and exact WorkId, not request parameters. `stage` is an inert internal
CAS (expected revision 0 creates); first staging pins one workshop per root via
create-only binding. This cross-check is not authentication. The registration
cut is the locked journal read, not the later response time. A stale expected
revision, including after a lost success response, conflicts rather than
creating another revision. No scope expansion, target or approval API.

`recover_workshop` discovers scoped ledgers after restart, including when a
commit wake was lost. It continues after a bad ledger and reports the first
error. `Projector::reconcile` is the matching per-item call for a future wake;
it returns **history**, not executable jobs. Both are explicit async calls,
not daemon startup changes. Projection takes a confined ledger lock then the
item lock only for replay; callers must never hold producer locks. Matching
and synced atomic replacements happen outside the item lock. Full bounded
journal replay verifies the stored dispatch prefix rather than trusting a
high-water mark. Retain the journal; gaps, changed scope or corrupt state
are errors, not an invitation to reset history.

This low-volume path caps subscriptions at 64 total revisions per work and
ledger bytes at Forge's 1 MiB StoreIo limit. Recovery scans the ledger
directory and rewrites a snapshot per pending decision. Revisit pagination,
retention and migration before higher-volume sources. No upstream Stasis
change, live registrations, workflow jobs, or externally visible effects.
