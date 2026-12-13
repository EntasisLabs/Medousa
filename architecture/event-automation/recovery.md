# Post-1A: recovery and the scripting upgrade gate

Baseline `d47df45c9`. Tested with Git 2.54.0 (Apple Git-157), registry
`stasis-rs =0.13.0` (`surreal`), SurrealDB 3.2.3 and embedded SurrealKV
0.21.2. Grapheme SDK/runtime remain 0.7.1. The lock change adds the private
workspace package, not new versions. No upstream edit required.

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
client; don't switch its database. It initializes two isolated tables. No
worker consumes them. `admit_or_get(&Envelope, subscriber, revision)` returns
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
   CREATE, not replace. Read back even on apparent success: the pinned port
   can miss statement errors. Validate identity, payload digest reference,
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

This is a two-step convergent protocol, not a cross-table ACID transaction.
It does not repair historical inbound receipts, change generic workflow enqueue,
or prove the in-memory backend safe. No live handler, grant, registration,
scheduler or external effect. Workers may retry; each effect needs its own
stable idempotency key and result/reconciliation contract.

## Next: scripting/Grapheme module contract (proposal only)

* Expose typed discovery, validation and dry-run first. A proposed revision
  binds exact workshop/work, predicate and exclusive cutoff, subscriber ID,
  expected revision, immutable script ID/version/content digest, module ABI
  and capability/effect manifest digest. No arbitrary code or destination in
  an event. Emit a bounded typed preview or denial, not a registration.
* Separate owner authorization must bind principal, scope, target, limits,
  expiry and revocation. Recheck on admission and execution; script edits or
  changed permissions require new approval. Never replay historical denials.
  Future runnable inputs must bind the target and grant revision in the
  reservation **without changing the retry key on a payload conflict**.
  Persist the returned job reference before acknowledging, pass a read-only
  v1 envelope and dispatch identity, bound fanout/recursion, and give Stasis
  ownership of retries. No ambient shell, secrets or Forge integration power.
* Before upgrading, diff `Cargo.lock`, feature resolution, SDK/runtime ABI,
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
cargo fmt --check -p medousa-admission -p medousa-forge
cargo clippy --locked -p medousa-admission -p medousa-forge --all-targets -- -D warnings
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
