# Forge

**Audience:** integrator

Forge is Medousa’s **undertaking custody** layer: intentional work episodes over
versionable material (a vault with Versions enabled, or any git repository),
with governed environments, lease-fenced attempts, sealed evidence, human
review, and durable dispositions.

It is **not** vault Versions (material memory), **not** the Work board
(`/v1/workspace/cards` — runtime activity projection), and **not** Stasis
(durable job runtime). Agents are optional executors; humans and scripts are
valid too.

Verbs:

| System | Verb |
|--------|------|
| Versions | remember material |
| Forge | own undertakings |
| Stasis | keep labor alive |
| Work board | project in-flight activity |

Architecture notes: [v0.7.0-forge-plan.md](../../architecture/v0.7.0-forge-plan.md).

Storage root: `{MEDOUSA_DATA_DIR}/forge` (events + evidence outside the worktree).

H06 scaling notes (Implementing — not Validated; see architecture H06 acceptance matrix):

- Scaffolding aims for in-memory per-item tails and a catalog projection for listings.
- `GET /v1/forge/items` without query params still returns an array (compatibility window, catalog-backed, capped). `?limit=&cursor=` returns `{ items, next_cursor, truncated }`.
- Forge/Git work is intended to admit through a bounded execution service. Queue-full should return `503` / `overloaded`. Do not call blocking Forge/Git from async code without that service.
- Local mutations, including human review commits and project commands, allow up to 8 MiB of retained command capture per job, matching network Git. Store payloads remain capped at 1 MiB. There is no shared queued-byte gate: a capture reservation does not prevent concurrent Git, observations, or coordination bookkeeping. The 64-command cap and per-class worker limits bound concurrency; class and repository-lane contention waits.
- Slug uniqueness scaffolding uses a reservation journal rather than a full-item scan; durability/repair evidence is still open.
- Coder entry and repository refresh show a preview of up to 80 changed paths. `changed_paths_truncated` indicates a partial list. Review, evidence, and exact resume still require their own complete checks.
- Before a new direct local Coder assignment starts on an attached checkout, Medousa checks that it can inspect the workspace. If that fails, repair the checkout before submitting another assignment. Existing handoffs remain available.
- Coder keeps tool progress when a workspace scan exceeds its budget. Incomplete scans require fresh inspection. Exact resume requires matching workspace observations and no unaccounted tool activity.
- Coder stores activity by work ID under `coder_activity.by-work-v1`. The first access imports existing `coder_activity.json` records and retains the original as a migration snapshot. Older binaries cannot see subsequent updates.
- v1 JSONL readers remain for rollback. Framed log v2 and migration are scaffolding until later cars close acceptance.

Contributor rule: do not call blocking Forge, Git, filesystem, or process waits from async handlers. Admit work through `ForgeExecutionService` (`run` / `run_on_repo` / `run_async` + `supervise_git`). Queue-full must return typed overload, never inline fallback.

Coder safe boundaries: `persist_boundary` and `mark_status` should write logical state only. `persist_current` and `latest_safe_resume` must obtain a current exact observation via capture → observe → recheck. Incomplete or unknown denies automatic resume.

---

## HTTP API

Base path: `/v1/forge`. Types are `medousa-forge` serde models (`WorkItem`,
`ExecutionLease`, `ReviewDecision`, …).

| Method | Path | Purpose |
|--------|------|---------|
| POST | `/v1/forge/items` | Register undertaking (`repo_path`, `base_ref`, optional `policy`) |
| POST | `/v1/forge/items/start` | Register and provision a project in one operation |
| POST | `/v1/forge/repositories/inspect` | Resolve a folder to its Git root and infer branch/status metadata |
| GET, PUT | `/v1/forge/repositories` | List recent/pinned workshop repositories or update a pin |
| GET | `/v1/forge/repositories/browse?path=…` | Browse directories inside daemon-owned workshop places |
| GET, POST | `/v1/forge/repositories/provider` | Discover optional GitHub/GitLab CLI adapters or clone into a daemon-scoped workshop folder |
| GET | `/v1/forge/items` | List items |
| GET | `/v1/forge/items/{id}` | Load item |
| GET | `/v1/forge/items/{id}/source?path=…` | Read governed source; UTF-8 edits return full content, while binary/large/lossy files return a read-only preview with `encoding`/`preview`/`truncated`. Optional `image=true` returns `{path,mime,bytes_base64}` for a project-relative PNG/JPEG/GIF/WebP/SVG/AVIF, bounded to 2 MiB; paths and symlinks cannot escape the working copy or access `.git`. The read runs under Forge observation admission and uses the same workspace on local and remote workshops |
| POST | `/v1/forge/items/{id}/source` | Lease-fenced source-file or directory creation (`kind=directory` seeds `.gitkeep`) |
| PUT | `/v1/forge/items/{id}/source` | Lease-fenced source save with digest conflict detection |
| PUT | `/v1/forge/items/{id}/source/batch` | Atomic digest-fenced writes to existing text files |
| PUT | `/v1/forge/items/{id}/source/workspace-edit` | Atomic ordered text/create/rename/delete workspace edit with digest-or-absence preconditions |
| PATCH | `/v1/forge/items/{id}/source` | Lease-fenced source rename with digest conflict detection |
| DELETE | `/v1/forge/items/{id}/source` | Lease-fenced source deletion with digest conflict detection |
| GET (SSE) | `/v1/forge/items/{id}/project-events?since=…` | Resumable path-aware source/Git project events for one work item |
| GET (SSE) | `/v1/forge/stream` | Live undertaking list freshness (state/kind only; no path cursor) |
| GET | `/v1/forge/items/{id}/tree` | List tracked and unignored repository files (bounded to 20,000) |
| GET | `/v1/forge/items/{id}/changes` | Working-copy Changes: branch, upstream ahead/behind, conflict flag, dirty/merge flags, and changed-file statuses |
| GET, POST | `/v1/forge/items/{id}/changes/file` | Per-file working-copy vs baseline diff (`GET`; bounded preview, optional `include_content=false`) or lease-fenced restore to baseline (`POST`) |
| POST | `/v1/forge/items/{id}/changes/file/hunk` | Lease-fenced revert of one diff hunk |
| POST | `/v1/forge/items/{id}/changes/fetch` | Fetch remotes for the governed worktree |
| POST | `/v1/forge/items/{id}/changes/pull` | Fast-forward-only pull |
| POST | `/v1/forge/items/{id}/changes/push` | Non-force push of the Forge branch |
| POST | `/v1/forge/items/{id}/changes/sync` | Fetch, then ff-only pull when behind, then push when ahead |
| POST | `/v1/forge/items/{id}/changes/checkpoint` | Seal the active lease for Review (same as lease complete) |
| GET | `/v1/forge/items/{id}/changes/history` | Commits since the project baseline |
| GET | `/v1/forge/items/{id}/changes/blame` | Line blame for one path |
| POST | `/v1/forge/items/{id}/changes/conflict` | Resolve unmerged path (`ours` / `theirs` / `baseline`) and clear conflict state |
| GET | `/v1/forge/items/{id}/search?query=…` | Repository search (`literal`/`regex`, case/whole-word, include/exclude globs, `scope=all\|changed`, `limit`, `cursor` pagination; bounded to 500 hits; includes untracked, honors ignore by default) |
| POST | `/v1/forge/items/{id}/search/replace` | Preview (`dry_run=true`) or apply digest-fenced repository replace; optional `paths` subset and `preconditions` |
| GET, PUT | `/v1/forge/items/{id}/workspace-state` | Restore/preserve open files, cursor positions, bounded dirty drafts, contextual Code layout, and task/output references |
| GET | `/v1/forge/items/{id}/review` | Structured outcome, risk, verification, attribution, timeline, comments, and changed-file summary |
| GET | `/v1/forge/evidence/{evidence_id}/receipts` | Sealed compact Coder evidence provenance (never raw payloads) |
| GET | `/v1/forge/items/{id}/tasks` | Manifest-derived checks plus safe `.vscode/tasks.json` entries |
| POST | `/v1/forge/items/{id}/tasks/{task_id}/runs` | Start a named, cancellable project run |
| GET | `/v1/forge/items/{id}/task-runs?limit=…` | List bounded active/recent run summaries for reconnect hydration |
| GET/DELETE | `/v1/forge/items/{id}/task-runs/{run_id}` | Poll or gracefully stop a project run (includes live bounded output, locations, readiness, and PTY attach state); `?force=true` force-stops |
| GET (SSE) | `/v1/forge/items/{id}/task-runs/{run_id}/events?since=…` | Stream task output chunks, incremental locations, readiness, and terminal state (`?since=` replay) |
| POST | `/v1/forge/items/{id}/task-runs/{run_id}/preview` | Mint a tokenized private preview path for a ready run |
| ANY | `/v1/forge/preview/{token}/…` | Reverse-proxy to workshop `127.0.0.1:{port}` (token-gated; no public app bind) |
| GET | `/v1/forge/items/{id}/tests?attempt_id=…` | Discover addressable project tests, optionally pinned to one exact attempt |
| GET | `/v1/forge/items/{id}/review/file?path=…` | Exact baseline-to-reviewed file comparison with bounded structured hunks and per-hunk edit provenance |
| POST | `/v1/forge/items/{id}/review/file` | Reopen work and restore one text file to its baseline while retaining the reviewed checkpoint |
| GET, POST | `/v1/forge/items/{id}/review/comments` | List or add line-anchored review comments bound to sealed evidence |
| PATCH, DELETE | `/v1/forge/items/{id}/review/comments/{comment_id}` | Resolve/edit or delete a review comment |
| POST | `/v1/forge/items/{id}/review/request-changes` | Record changes-requested feedback, reopen to Ready, and keep a revision brief for the next attempt |
| GET | `/v1/forge/items/{id}/tasks` | Detect safe project commands from repository manifests |
| POST | `/v1/forge/items/{id}/tasks/{task_id}/run` | Run a detected command and stage its result into active evidence |
| POST | `/v1/forge/items/{id}/provision` | Create governed worktree env |
| POST | `/v1/forge/items/{id}/attempts` | Begin attempt (default executor `human`) → lease |
| POST | `/v1/forge/items/{id}/handoff` | Preserve the worktree and release the current lease for another executor |
| GET, POST | `/v1/forge/items/{id}/provider` | Discover repository handoff state or push and create/update an external review |
| PUT | `/v1/forge/items/{id}/provider/context` | Save bounded HTTPS issue, PR, or ticket links |
| GET, POST | `/v1/forge/items/{id}/provider/comments` | Read supported review feedback or turn one comment into a new Forge item |
| POST | `/v1/forge/leases/{lease_id}/heartbeat` | Liveness (`generation` required) |
| POST | `/v1/forge/leases/{lease_id}/complete` | Seal checkpoint + evidence |
| POST | `/v1/forge/leases/{lease_id}/interrupt` | Interrupt; work preserved |
| POST | `/v1/forge/leases/{lease_id}/fail` | Fail attempt; return to Ready |
| POST | `/v1/forge/items/{id}/decisions` | Record evidence-bound review decision |
| POST | `/v1/forge/items/{id}/apply` | Apply decision (`PreserveBranch` / `FastForwardOnly` / `ExportPatch`) |
| POST | `/v1/forge/items/{id}/discard` | Discard env (worktree then branch) |
| POST | `/v1/forge/items/{id}/run-script` | Reference script executor (`argv`) |
| POST | `/v1/forge/items/{id}/export` | Portable bundle to `destination` |

### Project event stream

`GET /v1/forge/items/{id}/project-events?since=<seq>` is the authoritative
cursor for Code buffer reconciliation and live Changes in Chat and mobile. Each SSE `project` payload is a
`ForgeProjectEvent` with monotonic `seq`, `work_id`, `kind`
(`created` / `changed` / `renamed` / `deleted` / `git_status` / `snapshot`),
optional `path` / `old_path` / `digest`, and `updated_at`.

Reconnect with `?since=<last_seq>` to replay the bounded in-memory journal
(`seq > since` for that work item), then tail live events. Each connection and
lag recovery includes a `snapshot` reconciliation barrier: refetch current state
and accept its sequence even if it is equal to or below the previous cursor
(the daemon may have restarted). This also covers evicted journal history.
Events come from:

- lease-fenced source create/save/batch/workspace-edit/rename/delete routes;
- a debounced worktree filesystem watcher (ignores `.git/**`).

Home's Code editor consumes this stream for all open buffers: clean tabs accept
the project version, dirty tabs keep the draft and offer compare/rebase,
renames/deletes recover tab identity, and the language client receives
`workspace/didChangeWatchedFiles` (plus create/rename/delete file notifications).

Reading Changes or attaching the project stream registers observation of the
current workspace, including attached checkouts with no attempt. Watcher
attachment and overflow emit snapshot events to recover missed changes. Home
shares one project stream per workshop/work item, debounces Changes refreshes,
and polls every ten seconds while that stream is unavailable. Chat also
refreshes when agent activity ends. An open chat diff stays pinned and offers
Refresh when a newer snapshot is available.

`GET /v1/forge/stream` remains the coarse undertaking list channel (work id,
state, event kind). It does not carry paths or a replay cursor.

All three Forge SSE routes are protected daemon operations. Medousa consumes
them through the authenticated native stream bridge (including paired-workshop
routing); a WebView `EventSource` must not connect to these URLs directly.

### Project task-run output stream

`GET /v1/forge/items/{id}/task-runs/{run_id}/events?since=<seq>` streams live
stdout/stderr for a named project run. Each SSE `task` payload is a
`ProjectTaskOutputEvent` with monotonic `seq`, `run_id`, `kind`
(`output` / `state` / `gap`), optional `stream`/`text` for chunks, optional
incremental `locations`, and optional `state`/`result` when status changes.

If `since` predates retained replay, or a live receiver falls behind, the stream
emits `kind=gap` with structured `available_from`, the next retained sequence.
Clients must refetch the run snapshot and resume from that sequence; absence of
output events must not be interpreted as a contiguous replay.

Long-running / background tasks may emit `state=ready` (no `result`) when
output matches a built-in readiness pattern or a task's `ready_pattern` from
`.vscode/tasks.json`. Cancel may emit an early `state=cancelled` without
`result`; the stream stays open until the process exits and a terminal `state`
event includes the final result.

`GET …/tasks` merges manifest-detected commands with a thin
`.vscode/tasks.json` import (`npm` / `shell` / `process`, optional inline
problem-matcher `pattern`, background `endsPattern`). Full VS Code matcher
catalogs, `dependsOn`, and presentation panels are not supported.
Identical root/argv pairs stay deduplicated. When a safe configured task
duplicates a detected invocation, Forge retains the compatible detected
ID/provider but applies the configured label, source, readiness, and problem
matcher instead of silently erasing that user intent.
Detected descriptors include a repository-relative `root`; discovery uses the
Git-visible file set, caps the number/depth of nested roots and tasks, and keeps
root-level IDs stable. Nested IDs include their root. Before spawning, Forge
canonicalizes the selected root, rejects absolute/traversing/symlink escapes,
and reports output locations relative to the repository even though the process
runs from the nested directory.

The additive descriptor contract is currently `version: 1`. It also reports
`source`, `interactive`, `background`, `default_rank`, aggregate `available`,
and structured `requirements` entries. Executable requirements name missing
workshop-host commands; JavaScript package requirements also detect absent
installed dependencies at the nearest lockfile root. Both provide exact repair
copy. Run routes revalidate health and return a conflict before starting an
unavailable task. Older clients can continue using the original fields, and
Home treats absent health fields from older daemons as available.

`GET …/task-runs/{run_id}` also returns bounded live `stdout`/`stderr`,
`output_truncated`, `locations`, `ready_url` (when a background task becomes
ready), and `next_seq` while the process is still running (and after exit for
replay). Each stdout/stderr tail caps at 256 KiB. Chunk replay keeps at most 400
events and 1 MiB. The registry admits at most 128 runs and 64 MiB of run
reservations, retains at most 64 terminal runs, and expires terminal entries
after 10 minutes. Active runs are never removed by terminal retention.
Snapshots also carry `test_id`, `started_at`, and `finished_at`. The collection
route returns at most 64 summaries (20 by default), newest first, without output
bodies. Its envelope reports active/terminal/retained counts, truncation, the
terminal limit/TTL, and a monotonic daemon-registry eviction count. Home fetches
the exact selected snapshot, resumes SSE from `next_seq`,
and falls back to a persisted active/recent run reference when connected to an
older daemon without the collection route.

`GET …/tests` assigns each lexical test candidate to the deepest compatible
test-task root instead of the first repository runner. Entries include the
stable `task_id`, `provider`, and `target_kind` (`named` for addressable
Cargo/Python/Go tests, `file` for JavaScript package runners). Test IDs include
the stable task identity plus repository-relative path and name. Run start
still accepts the older `path::name` ID and normalizes it to the canonical ID
in the run snapshot, so retained result provenance and exact rerun survive a
daemon upgrade. Discovery does not invoke project test collection code;
framework-native collectors remain deferred where they would execute project
configuration or imports.

Interactive, background, and long-running tasks are hosted directly in one
`medousa-session` PTY rather than launched once for Output and again for
Terminal. Their run snapshots and summaries include `session_id` and the
daemon-relative `attach_path`; every Home Terminal attachment is a peer on that
same workshop process. Cancellation first publishes `stopping` and sends an
interrupt. Repeating Stop with `?force=true` kills the hosted process. A ready
run also retains its tokenized `preview_path` alongside `ready_url` for Web
reattach; preview grants outlive the bounded run-registry TTL.

When readiness fires, the daemon may extract a loopback URL (`localhost` /
`127.0.0.1` / `0.0.0.0`) into `ready_url` and mint a short-lived preview token.
`POST …/task-runs/{run_id}/preview` returns `{ preview_path, token, ready_url,
port }`. Home opens co-located previews at `ready_url` directly; remote Homes
open `{daemon}/v1/forge/preview/{token}/…`, which reverse-proxies to
`127.0.0.1:{port}` on the workshop without binding the app publicly. WebSocket
HMR through the proxy is best-effort; prefer Stop/restart for broken live reload.

Forge records a canonical `active_attempts` set and resolves every lease
mutation against its addressed execution record. The legacy singular
`active_attempt` projection remains serialized for snapshot/client
compatibility. Attempts fence executor custody and evidence; they do not
normally define workspace identity.

An isolated undertaking owns one durable branch and worktree from provisioning
through review. `POST /v1/forge/items/{id}/attempts` starts a fenced execution
lease in that workspace and returns its `attempt_id`, `worktree`, and `branch`.
Interrupting or restarting execution keeps the same path, branch, and unfinished
files. It does not create an `-aN` branch or a second worktree. A non-collaborative
executor is rejected while the workspace is active; same-session Coder peers may
share it under the Coder claim layer.

Private attempt environments remain an explicit internal primitive for genuine
parallel experiments and review candidates. Creating one deliberately forks the
undertaking workspace, including its tracked, staged, deleted, binary, and
regular untracked state. Unsafe paths and untracked symlinks fail the fork and
remove its partial branch/worktree. Such a candidate exposes `derived_from` with
the source branch, generation, and immutable `forked_at` timestamp, and discard
reclaims both the candidate and undertaking environments. Normal execution has
no attempt-level environment and resolves directly to the undertaking workspace.

Sealing, interruption, and failure are peer-safe. Ending one attempt leaves the
item `Executing` while any healthy lease remains. After the last active attempt
ends, sealed evidence yields `AwaitingReview`; otherwise the item returns to
`Ready`. Seal journal entries carry `attempt_id`, allowing restart recovery to
complete or interrupt exactly the affected attempt.

`GET /v1/forge/items/{id}/review` returns `candidates` for every sealed attempt.
Pass `attempt_id` to that endpoint and to `/review/file` to select the exact
manifest, branch, worktree, and diff. Decisions already bind to the selected
attempt, evidence digest, baseline, and reviewed head.

### Concurrent Coder claims

The durable undertaking workspace removes branch-transfer friction. Coder claims
coordinate agents that intentionally collaborate in that directory, as well as
explicit candidate forks that touch the same logical code or external resource. Before every Coder tool call,
the runtime infers `read`, `write`, or `verify` claims from the governed tool and
its targets. A model's required `intent` explains the operation; it cannot
choose, weaken, or omit the inferred claims.

Worktree-absolute editor and LSP paths are canonicalized to undertaking-relative
file identities. Ordinary file overlaps are surfaced to every affected agent through the shared
ambient frame, causal activity events, and ranked pointers. Source mutations retain
their existing digest checks, while integration remains bound to exact evidence
and Git baselines.

Hazardous resources are serialized before the underlying tool runs. These
include dependency lockfiles, migration ordering, generated artifact sets,
shared Git references and indexes, databases, ports/services, deployments, and
publishing operations inferred from file paths or shell commands. A conflicting
call returns a structured `coder_claim_conflict` result with the holder's agent,
attempt, tool, intent, and claim expiry plus an actionable retry decision.

Write claims remain active while the Coder turn keeps heartbeating; read and
verify claims release when the call finishes. Long-running calls renew claims
every 30 seconds. Claims expire after two minutes without renewal and are
released immediately when an agent leaves. The activity index bounds active
claims and historical events; it stores coordination metadata, never source or
command-output payload bodies.

Export writes on the daemon/workshop filesystem. `destination` must be absent
or an empty directory; a non-empty destination returns `409` and is never
overwritten.

Repository discovery is daemon-owned. The catalog lives under the Forge data
root, records at most 50 recent/pinned paths, and never treats a Home-local
picker as authority for a remote workshop. Browsing canonicalizes every path,
rejects paths outside the workshop home/common repository places, hides dot
directories, and returns at most 500 folders per response. Inspection reports
Git branch/remotes, clean or dirty state, and active Forge projects targeting
the same canonical repository so clients can offer Continue existing / Start
another change before provisioning.

Provider adapters are optional daemon-side ports. Capability discovery checks
for the GitHub (`gh`) and GitLab (`glab`) CLIs on the connected workshop.
Clone accepts a validated provider namespace such as `owner/project`, derives
the destination name, refuses an existing destination, and only writes beneath
the same daemon-owned browse roots. Authentication remains with the provider
CLI; the HTTP contract does not accept provider tokens.

External handoff is available only after work reaches review or acceptance. It
pushes the governed Forge branch, then creates or updates the pull/merge request.
The body is generated from Forge’s outcome, risk, verification, changed-file
summary, sealed evidence digest, and linked work context. Provider state is
auxiliary item metadata: failure never changes Forge custody or completion
state. GitHub review comments can be listed and explicitly registered as a new
follow-up item; feedback never mutates completed work implicitly.

### Legacy Git target recovery

Revision bases (commit OIDs, tags, and revision expressions) remain valid for
isolated work that is preserved as a branch or exported as a patch. They are
**not** writable integration branches. `fast_forward_only` requires an explicit
short local branch name, resolved through `refs/heads/<branch>` both when recording
a decision and when applying it. `HEAD`, full ref paths and full hash-named targets
are rejected; a tag or remote-tracking ref alone is not a local branch. If Git's
atomic ref update fails, Forge reports `base advanced` only when rereading the
exact local branch proves it differs from the approved OID. Otherwise the original
Git diagnostic (including lock/permission errors) is retained.

An older host may have persisted a baseline OID as `target.base_ref` for work
intended to integrate into a branch. Do not edit manifests, recreate the work,
or merge manually. The owning user can use the native-only administrative route:

`POST /v1/forge/items/{work_id}/repair-git-target`

```json
{
  "expected_old_ref": "<full baseline OID currently stored as base_ref>",
  "expected_baseline_oid": "<same captured baseline OID>",
  "branch": "main",
  "reason": "Recover legacy OID-as-branch target; require fresh review"
}
```

The request has no caller-supplied owner. The daemon derives the user actor,
requires the work owner, and admits blocking work through `ForgeExecutionService`.
Under repository-then-item locks, recovery requires an isolated work item in
`awaiting_review`, no active/unfinished executor, an exact old target equal to its
captured baseline OID, matching attempt baselines, a nonempty reason, and an
explicit existing local branch **still at that same baseline**. It cannot retarget
normal branch work, rebase onto an advanced branch, or change candidate/evidence.

One append-only `git_target_repaired` event records old target, selected branch,
baseline, invalidated decision IDs, reason, actor and time. The same event replaces
only `base_ref` and invalidates all prior decisions atomically. Work identity,
attempts, candidate commit, sealed evidence and earlier review history remain.
The work stays in `awaiting_review`; a fresh native review/decision is mandatory
before normal apply. Repeating a successful repair rejects rather than granting
new authority. After a timeout, inspect item and event history before retrying.

The matching operator CLI is `medousa project repair-target WORK_ID
--expected-old-ref OID --expected-baseline-oid OID --branch main --reason REASON`.
Both CLI and daemon must contain this implementation. An older daemon returns
an unsupported route; rebuilding a CLI does not activate daemon code. Host
activation/replacement is an independent operator action, not part of recovery.
See [Reviews](../guides/reviews.md#recovering-a-legacy-integration-target).

### Register body

```json
{
  "title": "Q3 ledger update",
  "brief": "Refresh liquid ledger and brief",
  "repo_path": "/path/to/vault-or-repo",
  "base_ref": "main",
  "owner": "optional-user-id",
  "policy": null
}
```

`repo_path` may be the active vault root when Versions is on, or any other git
root. Forge does not enable Versions for you.

Home normally calls `repositories/inspect` before `items/start`. Inspection is
read-only and returns the canonical worktree root, display name, current and
suggested base branch, `has_commits`, dirty-file count, and remotes. An unborn
repository returns `has_commits: false` and `suggested_base_ref: null`; clients
can start the project using the current unborn branch. Explicit project creation
through `items/start` creates an empty initial commit without changing files or
staging the user’s index. Low-level `items` registration remains read-only with
respect to the repository and still requires a commit. `items/start` accepts an
optional `request_key`; exact retries return the same undertaking, including
after a restart, while changed parameters or a closed undertaking reject reuse.
If a previously selected base ref disappears, registration/provisioning returns
`409 base_ref_missing` instead of silently selecting another branch. New work
can select an existing branch; a previously saved draft must be recreated
against one. Paths
always refer to the daemon/workshop filesystem. A co-located Home may obtain
the input path from a native folder picker; a remote Home must obtain it from
the workshop.

Detected tasks are intentionally bounded to commands declared by common
repository markers (`Cargo.toml`, `package.json`, `go.mod`, Python project
metadata, Makefile targets, and .NET projects). The run endpoint accepts a task
ID returned by the list endpoint, never arbitrary command text. Running is
lease-fenced; the command, output, exit status, and duration are appended to
the active attempt's evidence log for Review.

Review comparisons are always between the evidence manifest's exact baseline
and sealed OIDs, never a moving branch name. Text files return addressable
hunks for inline or side-by-side presentation; binary files return existence
and byte-size metadata instead of pretending to provide a meaningful text
diff. The structured review projection derives its timeline from Forge's
append-only event log and its attribution from governed attempts and recorded
verification.

### Why this change? (per-hunk edit provenance)

Each hunk returned by `GET …/review/file` may carry an optional `provenance`
object naming the agent turn and tool call that produced it:

```json
"provenance": {
  "status": "attributed",
  "method": "replay",
  "session_id": "…", "turn_id": "7", "tool_call_id": "call-…",
  "tool": "cognition_store_write", "attempt_id": "…", "recorded_at": "…",
  "contributors": [{ "session_id": "…", "turn_id": "7", "tool_call_id": "call-…", "tool": "…", "attempt_id": "…", "recorded_at": "…" }],
  "unknown_lines": 0
}
```

- `status` is `attributed` (every changed line traces to a recorded edit),
  `partial` (some lines do, `unknown_lines` do not), or `unknown`. The flattened
  source fields name the **last** recorded edit that touched the hunk;
  `contributors` lists every one in edit order.
- `method` is `replay` (exact), `range_overlap` (a content snapshot was over
  budget, so recorded line ranges were matched against the sealed file —
  approximate), or `none` (binary or oversize file).
- The field is absent when the evidence was sealed before provenance capture.
  Lines changed by people, formatters, the shell, or executors that do not
  report edits are `unknown` — Forge never guesses.

**Capture.** When a Medousa Coder `code.write` changes a file in the governed
workspace, the runtime reads the file before and after (admitted off the async
worker) and calls `Forge::record_edit_provenance`. Forge fences the lease,
hashes both versions, computes the changed line ranges of the result, and
appends one record to the attempt's `edits.jsonl`. Text up to 512 KiB is kept
as content-addressed snapshots under the item's `provenance-objects/` (64 MiB
per item). `tool_call_id` is the Coder activity call id, which also appears on
the matching `medousa_coder_tool` receipt in `commands.jsonl`. Capture never
fails the edit.

**Seal.** Forge gathers records from every attempt that wrote into the sealed
environment, replays them in order from the baseline to the sealed head, and
marks any change between recorded states as unknown. The per-line result is
written to `provenance.json` in the evidence bundle and bound by
`edit_provenance_digest` in `manifest.json`; reads verify that digest.

**History rewrites.** Attribution is keyed to sealed *content*, not commit ids.
After a squash the tree is identical, so line numbers still apply. After a
rebase that shifts content, sealed line numbers no longer address the rebased
file; clients must re-anchor by diffing the sealed file against the current
one (unchanged lines map back exactly; lines new since the seal are unknown).

Restoring from Review is an explicit recovery transition. Forge returns the
item to Ready, invalidates any approval bound to the superseded review, begins
a human attempt, and restores the selected baseline text. The sealed commit
and evidence are not rewritten, so the newer reviewed version remains a Git
recovery point until the user seals another revision. Binary baseline content
remains recoverable in Git but is not written through the Home text API.

Line-anchored review comments are append-only events on the work item
(`ReviewCommentAdded` / `Resolved` / `Deleted`). Each comment binds to an
`evidence_id`, path, side, and line range, with an `anchor_digest` of the
quoted line content. `POST …/review/request-changes` records a
`ChangesRequested` event (including a daemon-composed revision brief from
unresolved comments), then reopens the item to Ready via the same recovery
transition as restore — without requiring a per-file restore. The next agent
attempt should be seeded with that revision brief on the same work item.

### Lease fencing

`begin` returns `lease.lease_id` and `lease.generation`. Every lease mutation
must present the same `generation`. Stale adapters get `409`.

Source saves are also lease-fenced. The body includes `path`, `content`,
`lease_id`, `generation`, and `expected_digest`. `path` is repository-relative;
absolute paths, traversal, symlink escapes, and directories are rejected. Text
bodies over 2 MiB are rejected. GET opens binary or oversized files as a
read-only preview (`encoding`, `preview`, `truncated`) rather than refusing the
read. `expected_digest` is the `sha256:…` of the full on-disk bytes from the
preceding GET. If the on-disk content no longer matches, PUT returns `409`
instead of overwriting concurrent work.

Create, rename, and delete use the same lease fence. Rename and delete also
require the digest last read by the client. New files use exclusive creation;
existing files are never replaced. Repository metadata, missing/outside parent
directories, and symlink escapes are rejected.

Complete editor refactors use `PUT …/source/workspace-edit`. Its body contains
`lease_id`, `generation`, an ordered `operations` array, and `preconditions` for
every path named by an operation. An existing path precondition carries
`expected_digest`; a missing path precondition records expected absence.
Supported operation kinds are `write`, `create`, `rename`, and `delete`.
Before touching disk, Forge validates all paths, preconditions, sizes, and the
entire virtual existence sequence. It then applies at most 512 operations and
8 MiB of combined text as one transaction. Any failure restores all original
files, while a stale digest or unexpected path returns a conflict without
changing the worktree.

Code workspace state is stored under Forge's data root, outside the governed
worktree. Clean tab/group state does not require a lease. Persisting a dirty
draft requires the undertaking's live lease and is bounded to 2 MiB per draft,
8 MiB total, and 32 tabs. Drafts retain their source digest so clients can
surface recovery conflicts instead of silently applying stale text. The optional
`layout` object restores contextual Code regions (`context_panel`, `terminal`,
`tests`, `search`, `changes`, `output`) plus `primary_task`, `active_run`, and up
to 12 `recent_runs` independently of Home shell desktops. The additive
`bottom_panel` field records the mutually exclusive feedback channel
(`problems`, `output`, `tests`, or `terminal`); older boolean fields remain a
compatibility fallback. Home presents matcher locations from the selected task
snapshot as run-provenanced Problems without replacing language diagnostics.
Pane geometry and group tab strips remain shell-owned.

### Errors

| Status | When |
|--------|------|
| 404 | Unknown work / attempt / active lease |
| 409 | Invalid FSM, stale lease, base advanced, evidence/env drift |
| 422 | Policy / capture blocked |
| 400 | Git / bad request |

---

## Boot

On daemon start, Forge opens `{dataDir}/forge` and runs `reconcile_on_boot`
with a process-backed liveness probe before HTTP serves. Prior-boot leases are
interrupted (dirty work preserved); open operations roll forward; orphaned
worktrees are reported, never auto-deleted.

## ACP binding (Cursor/Codex executors)

This section retains its existing anchor and executor names for compatibility.
Forge custody operates through the shared external-agent session interface;
Codex uses native `codex app-server`, while ACP runtimes use their ACP wire
protocol. The normalized `AcpEvent` names do not imply that every provider
speaks ACP.

An external agent chat session can opt in to Forge custody by setting
`work_id` on `POST /v1/agents/sessions`:

- The work item must exist, be `Ready`, have no active attempt, and have a
  provisioned environment with a live worktree. Violations return `409`.
- The provider session's `cwd` is forced to the attempt's private governed worktree,
  overriding any client-supplied `cwd`.
- The lease begins before provider session creation so the provider process can
  never start in the staging anchor. Provider creation and stream-registration
  failures release custody. Executor kind is `acp-cursor` / `acp-codex` /
  `acp-hermes` with
  `agent_session_id` and `chat_session_id` recorded in the executor detail.
- During the prompt pump the daemon heartbeats the lease every ~15s and
  stages prompt/tool lines into `attempts/{seq}/evidence/commands.jsonl`
  via lease-fenced `append_command_log` (so seal digests real executor
  activity, not an empty log).
- A provider `Error` or pump failure calls `fail_attempt` — the work returns to
  `Ready` with `RestartAllowed`. Cancelling the session calls
  `interrupt_attempt` with `ResumeSupported { provider_token: <vendor session
  token> }` (not the Medousa process handle). Codex uses its native thread ID;
  ACP runtimes use their wire session ID.
- **Resume:** on the next `POST /v1/agents/sessions` for that work, pass
  `resume_provider_token` or omit it — the daemon looks up
  `latest_resume_token` and invokes the runtime's resume operation. For Codex,
  this is native `thread/resume`; a rejected token is an explicit error rather
  than silently starting a different thread. ACP runtimes try `session/resume`
  (then `session/load`) and can fall back to `session/new`. The response echoes
  `resumed: true|false`.
- `AcpEvent::Done` is **not** a seal. Sealing stays explicit:
  `POST /v1/forge/leases/{id}/complete`. Chat SSE streaming is untouched —
  the adapter reports beside the stream, never instead of it.

Plain chat sessions (no `work_id`) are unaffected and never touch Forge.

## Storage accounting and cache governance

Forge custody, governed worktrees, repository-group build caches, Detamu,
artifacts, and Coder evidence are reported separately by the workshop daemon:

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/maintenance/storage` | Physical-byte and file-count report plus current policy |
| PUT | `/v1/maintenance/storage` | Replace cache caps, free-disk floor, inactivity age, and automatic-cleanup setting |
| POST | `/v1/maintenance/storage` | Preview (`{"dry_run":true}`) or execute (`false`) pressure-aware cache cleanup |

The settings payload uses bytes:

```json
{
  "enabled": true,
  "repository_cache_max_bytes": 10737418240,
  "global_cache_max_bytes": 32212254720,
  "free_disk_floor_bytes": 10737418240,
  "min_inactive_age_hours": 24
}
```

A zero repository/global cap or free-disk floor disables that individual
boundary. Automatic maintenance runs at most every six hours. Cap-based cleanup
waits for the configured inactivity age; free-disk pressure may reclaim an
inactive cache sooner. Turning automatic maintenance off does not disable
manual preview or cleanup.

Only explicit repository-group `.cache` roots beneath Forge worktrees are
eligible. A repository cache is protected while any undertaking for that group
is non-terminal, including Ready, Executing, sealing, and review states. The
governor rechecks protection immediately before deletion, selects eligible
caches oldest-first, and never deletes worktrees, Forge event/evidence custody,
Detamu, artifacts, or Coder evidence. Deleted build caches are regenerable.

### Ephemeral Coder evidence

When a Forge-bound Coder tool produces an oversized log, diagnostic, trace, or
event payload that has no cheaper authoritative query or existing artifact
reference, the model-facing bounded observation may include an ephemeral
evidence receipt. Source reads, Detamu results, and other requeryable payloads
are not copied.

Before persistence, Medousa redacts sensitive JSON fields and common textual
credential forms, serializes canonical JSON, identifies it globally by
SHA-256, and gzip-compresses the object. Identical redacted payloads share one
blob even across undertakings. Receipts expose a
`coder-evidence:sha256:<digest>` reference, never a daemon filesystem path.
`cognition_coder_evidence_read` can read at most 32 KiB at a time and rejects a
reference that is not attached to the active Forge undertaking.

The initial policy is deliberately hard-bounded:

| Boundary | Limit |
|----------|-------|
| Logical or physical bytes per object | 8 MiB |
| Referenced physical bytes per undertaking | 64 MiB |
| Global physical bytes, including index size | 512 MiB |
| Successful/reproducible TTL | 6 hours |
| Failed/non-reproducible TTL | 72 hours |

Reading an object refreshes its class TTL, but never overrides the global cap.
Under pressure, successful/reproducible objects leave before failed evidence,
then oldest access wins. The daemon's six-hour storage pass removes expired
objects and safe orphan blobs. This object store remains ephemeral.

When the undertaking seals, Forge validates the narrow receipt records staged
by the Coder perception governor and writes accepted metadata to the canonical
evidence bundle as `receipts.json`. `manifest.json` binds that file with
`compact_receipts_digest`, `compact_receipt_count`, and
`compact_receipt_rejections`. The review projection exposes the same counts,
and `GET /v1/forge/evidence/{evidence_id}/receipts` returns the typed sealed
receipts. Source tool and call identifiers remain distinct even when multiple
agents observed the same content-addressed object.

Sealing never copies the gzip object or raw tool output. Every accepted receipt
has `raw_evidence: "ephemeral_only"`; a command-log record that claims raw
promotion is rejected and counted. Durable raw retention requires a future
explicit user pin or a separately defined narrow review policy—it is not an
implicit consequence of a tool returning data.

Home uses `/v1/forge/items/{id}/handoff` before moving from a human editing
lease to Codex or Cursor. The request includes `lease_id`, `generation`, and
`to_executor`. Forge records the transition, interrupts the current attempt,
and leaves the same worktree Ready. Starting the provider is a separate,
retryable operation: if provider startup fails, the user's files remain safe
and no executor owns a stale lease.

### Explicit Git actions from chat review

Native authenticated clients can use `GET /v1/forge/items/{work_id}/changes/git`
to obtain `head`, `branch`, `paths`, `base`, `can_branch`, and an opaque `snapshot`.
The snapshot covers HEAD, branch, status, staging, and working file contents.
Detached/unborn repositories, conflicts, submodule changes, and oversized review
snapshots return a diagnostic instead of allowing an ambiguous mutation.

`POST /v1/forge/items/{work_id}/changes/commit` accepts `lease_id`, `generation`,
`snapshot`, `paths`, `message`, and optional `branch`. It requires the current
human editing lease and no other active attempts. The server revalidates the
workspace and snapshot under Forge execution admission. A temporary index
commits selected files, runs ordinary hooks/signing, and preserves unrelated
staging. The response contains `head` and optional `warning` if a successful
commit could not refresh staging. Attached custody advances through a durable
`ReviewCommitRecorded` event; evidence baselines remain unchanged. When no
executor is active, starting the next turn also adopts an ordinary same-branch
fast-forward commit made directly in the current checkout. Lease-backed Coder
execution also reconciles scoped staging and ordinary same-branch commits during
an active turn, under repository/item locks and lease fencing. This advances
index/HEAD custody through `ReviewCommitRecorded`, never the evidence baseline.
The attached shell guard permits `git add` and ordinary `git commit`, but still
blocks amend, hook bypass, branch/ref changes, destructive operations, and push.
Portable environment shells retain their separate Git-authority restriction.
Agents must preserve unrelated edits and pre-existing staging; permission to
commit is not permission to include all dirty files. Branch switches,
detached HEADs, conflicts, and rewritten history still require explicit
reattachment rather than silently moving existing authority.

`POST /v1/forge/items/{work_id}/changes/pull-request` accepts the same lease and
snapshot plus `title`, `body`, `base`, `draft`, and optional `branch`. It requires
a clean feature branch, pushes the reviewed HEAD to origin without force, and
uses the workshop's authenticated GitHub CLI. PR lookup/creation explicitly uses
the origin push repository. A matching open PR is reused. The response contains
`url` and `existing`; failures after pushing explicitly report that partial result.
Both mutations retain the existing Forge native-client authorization policy.
