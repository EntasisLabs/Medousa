# Post-1A: recovery and the scripting upgrade gate

Base `medousa/dependencies-update` at `6335cfedc`. Git 2.54.0 (Apple Git-157),
registry `stasis-rs =0.16.0` (`surreal`), SurrealDB 4.1.0, embedded SurrealKV
1.4.0 and Grapheme SDK/compiler/runtime 0.12.0. Only the private admission
package is added to the lock; no existing resolution changes.

## Forge: prove the operation, not just the result

`Forge::apply_decision` verifies the approval and records `IntegrationPrepared`
with the chosen decision ID under the open integration. Fast-forward preflight
still checks the expected base, ancestry and checkout. `witnessed_cas` sends
one `git update-ref --stdin --no-deref` transaction: update the exact branch
from old to new **and create** `refs/medousa/forge/integration/v1/<sha256>`
at new. The digest binds work, operation, base branch, decision ID, evidence
digest and both OIDs. Never substitute a second command to create the witness.
There is no abort-on-error after submission: a failed response or journal
append may follow a successful write.

`Forge::reconcile_on_boot` (existing daemon `ForgeExecutionService` call)
locks the item and folds its journal. An open integration needs a uniquely
bound, still valid decision, matching mode and evidence. Recovery checks
both direct refs at the reviewed OID, distinct endpoints and ancestry, and
rejects inconsistent effects. It fills only missing journal facts, not Git
writes. `OperationCommitted(Accepted)` is the projection cut. A lost final
state append is repaired without a second commit. Run `Projector::reconcile`
or `recover_workshop` separately after releasing locks. No projector startup
or execution registration is added.

* No witness (even equal tip), different tip at recovery, invalidated approval
  or legacy unbound open operation: no automatic acceptance. Inspect the
  repository and return to review. Read failures can surface as item errors;
  resolve them before retrying reconciliation. Already committed history is
  not reclassified. Export, preserve and attached checkout are never merges.
* A crash can leave checkout/index out of sync. Inspect them manually; recovery
  never resets, cleans, retries CAS or recreates a missing witness. Witnesses
  are retained; reserve this namespace, exclude it from publication, and do
  not prune it while recovery is possible. No automatic retention policy.
* Trust the local journal, Git repository/ref writers and supported Git
  transaction semantics. This is not tamper proof, a detector of intermediate
  ref moves back to the same value, or a guarantee against storage failure
  inside Git's multi-ref commit. Both refs must corroborate recovery.
  Older readers may reject the new side-effect variant; don't downgrade over
  these journals without a tested migration.

## Stasis: one durable admission, not one execution

`medousa_admission::InertAdmission::open(Surreal<Any>, workshop, work)` takes
an owner-selected, namespace/database-bound durable client. Use a dedicated
**database and client**, not just a table prefix; never switch databases.
The adapter defines its reservation table and delegates job DDL to
`SurrealJobStore::initialize_execution_schema`. This also creates generation,
receipt and cleanup tables, initializes shared names (including `job_attempt`,
`outbox_event`, `job_continuation`, `durable_wait`, `durable_signal`) and
reconciles legacy identities. Do not point it at an existing worker database.
No worker consumes these jobs. `admit_or_get(&Envelope, subscriber, revision)` returns
the actual Stasis `Job` (including terminal state), not permission to run it.
Only the trusted host supplies scoped, projected inputs. The adapter does not
authenticate callers, authorize effects or convert denied history to pending.

1. Validate exact scope. Derive `automation-v1-` + SHA-256 of compact JSON
   `[kind, workshop, event.id, subscriber, revision]`. Kind is fixed to
   `medousa.automation.inert.v1`. CREATE that key in `medousa_inert_receipt_v1`
   binding the full serialized `[kind, envelope, subscriber, revision]`.
   Always read and compare the binding, including after duplicate/error.
   This is a recoverable reservation, **not** evidence of a job.
2. `SurrealJobStore::with_table` uses `medousa_inert_job_v1`. `JobStore::get`
   by the same key; on absence only, `insert(NewJob::into_job())` uses record
   CREATE, not replace. In `src/infrastructure/runtime/surreal_job_store.rs`
   the generation counter UPSERT and job CREATE share a checked transaction.
   Read back the actual incarnation and state even on success, and reconcile
   lost replies and races by ID. Validate identity, payload digest reference,
   correlation, causation, placement and fixed job parameters. Never `save`
   on admission. Concurrent creators converge on the same record; a stale
   insert cannot reset a completed job. Different subscribers/revisions get
   different keys. No custom job codec, lease loop or second scheduler.
3. On database errors/unknown outcomes retain the pending input and reconcile
   **the same key**. Scope or binding conflict requires investigation; never
   generate another UUID. No background sweep: the owner must replay durable
   intents. Keep reservations and jobs (including completed jobs) together
   throughout the replay horizon. Deleting jobs makes completion indistinguishable
   from interruption before insert. Require tombstones before supporting GC.

Why retain the reservation? In Stasis 0.16 `src/application/runtime/inbound_trigger.rs`
returns `Duplicate` from `ReceiptInsert::Exists` without fetching the job.
The Surreal backend inherits `src/ports/outbound/runtime/job_store.rs`'s
`insert_if_new_idempotency_key` (lookup then insert; returns only an ID,
no binding comparison). Native `commit_execution` and `recover_execution`
concern an existing execution, not a missing admission. None recovers a
reservation while rejecting changed inputs. The terminal test uses a fixture
lease and native success commit, not `save` (which rejects terminal writes),
then verifies a rejected duplicate insert and full job equality after reopen.

This is a two-step convergent protocol, not a cross-table ACID transaction.
It does not repair historical inbound receipts, change generic workflow enqueue,
or prove the in-memory backend safe. No live handler, grant, registration,
scheduler or external effect. Workers may retry; each effect needs its own
stable idempotency key and result/reconciliation contract.

## Scripting: static proposal only

[Native discovery, validation and dry run](../../docs/guides/grapheme-preview.md)
use `discover_modules_with_host` and a private `medousa-script-preview` crate.
Re-read bounded saved bytes (including legacy paths), verify SHA-256 and
compile with the same 0.12 engine as diagnostics. Match Forge's v1 envelope
and predicate against an explicit hypothetical scope and exclusive cutoff.
The binding covers the whole proposal, derived revision, compiled identity,
ordered catalog (including ABI/effects/limits), declared modules, required
capabilities and workshop allowlist. It detects drift, not authority. There
is no compare-and-swap, cursor, admission, session or evaluation. Only a
bounded static list of pure core calls is returned. Host modules are visible
but never callable. Before any simulated evaluation, verify isolation,
`with_capability_policy`, `with_policy_guard` and `with_fuel` under denial and
exhaustion; no real effectful host operations.

* Separate owner authorization must bind principal, scope, target, limits,
  expiry and revocation. Recheck on admission and execution; script edits or
  changed permissions require new approval. Never replay historical denials.
  Future runnable inputs must bind the target and grant revision in the
  reservation **without changing the retry key on a payload conflict**.
  Persist the returned job reference before acknowledging, pass a read-only
  v1 envelope and dispatch identity, bound fanout/recursion, and give Stasis
  ownership of retries. No ambient shell, secrets or Forge integration power.
* Before further upgrades, diff `Cargo.lock`, feature resolution, SDK/runtime ABI,
  `src/grapheme_host_catalog.rs` vs `grapheme_medousa_bridge` and
  `shell_grapheme` registrations. Check editor/LSP discovery parity, old saved
  script parsing, effect and resource enforcement, cancellation, revocation,
  missing modules and rollback on copies. Rerun frozen v1 and digest tests,
  reopen old databases, verify CREATE-not-upsert, statement errors, terminal
  retention and migration before accepting any Stasis/Surreal change. If the
  backend loses create-only semantics require an atomic scoped
  `admit_or_get(key, immutable_binding, NewJob) -> Job | Conflict | Unknown`
  with durable terminal lookup before enabling it.

## Reproduce from repository root

```sh
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
cargo fmt --check -p medousa-admission -p medousa-forge -p medousa-store
cargo clippy --locked -p medousa-admission -p medousa-forge -p medousa-store --all-targets -- -D warnings
cargo test --locked -p medousa-admission -p medousa-forge -p medousa-store --lib
```

Forge tests stop before CAS, after CAS, after advance/disposition and after
commit; reopen three times and check stable per-subscriber identities, owner
edits, equal-tip interference, rewind and revocation. Admission tests drop
and reopen disposable on-disk clients, race twelve callers, check both table
counts, conflicts and completed-state replay. The combined fixture restores a
pre-advance journal prefix after real approved Git integration, then mirrors
only the projected identities into inert admissions and interrupts the second
subscriber. Ledger rows remain `DeniedNoGrant`. These are boundary simulations,
not process-kill, power-loss, network-cluster or exactly-once effect tests.

## Local event-script execution (after the static gate)

[Native owner commands](../../docs/guides/event-scripts.md) are independent of preview. The full daemon starts a polling reader, not a subscription. Only explicit enablement creates an active revision. Its per-work ledger uses the existing confined Forge store and StoreIo lane. Source reads check the workshop fence, fold the bounded journal under its item lock and reuse the integration proof projector. Attempt completion requires a committed Seal with evidence and terminal state; neither a chat pause nor a torn terminal append qualifies. Failure uses the terminal failure record. No old inert dispatch is promoted.

`event-scripts-v1` is a separate transactional consumer, **not** a second retry owner for Stasis jobs. There is no Stasis job or external effect in this profile. The reason is atomicity: the only host writes (review tasks and notices) live in the same snapshot as dispatch results. Splitting those across stores would introduce an ambiguous handoff. Under the per-work file lock, commit Pending before evaluation, then commit the entire result and inbox change together. On uncertain writes, reread before proceeding. A Pending run can only have staged in-memory values; a published run never calls the evaluator again. Failures are terminal. Future nonlocal effects still require the admission, authorization and reconciliation gates above.

The automatic key is work-scoped subscription ID + monotonic revision + event ID. A replay key is a separate explicit owner request ID bound to that triple. The enabled revision pins the saved body, version, catalog and module policy, owner, installation, credential generation and deadline. No bearer is persisted. Activation and disablement share the worker lock; check authorization before and after evaluation. Backpressure is fail-closed at the retention limits, not eviction of deduplication history. Profile or journal mismatch pauses that work. See `grapheme_handlers::automation::tests` for the isolated recovery exercise.
