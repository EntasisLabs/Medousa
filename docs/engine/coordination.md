# Agent handoffs and coordination

Paired worker sessions renew automatically when an expired bearer is rejected.
The sender proves its existing device key and pins the destination's signature
before storing the rotated credential. This applies to completion queries and
mesh messages without creating another assignment. Revoked or expired device
trust still requires explicit pairing again.


Logical coordination channels are not Telegram/Slack delivery channels. Proposal
snapshots retain authority-qualified channel/session references, exact context
ranges and digests, a governed Forge work item, and independent peer custody.

## Conversational proposal tools

The portable host exposes read-only `cognition_active_work_discover` in ordinary
conversation modes. Assistant additionally exposes local
`cognition_peer_discover`, `cognition_peer_handoff`, `cognition_peer_review`,
`cognition_peer_propose`, and the portable remote
`cognition_peer_delegate`. All require an admitted owner turn and use its
authenticated principal/session. Active-work discovery lists each reachable
workshop's non-terminal Forge projects and joins visible ACP sessions by exact
Forge work id. The local workshop uses the admitted principal; paired workshops
use their active workshop identity after authenticating the signed mesh request
and directional execution policy. It reports owned/adoptable, terminal, and
cancelled session state without granting authority or changing custody. Results
are capped at 128 projects per workshop and expose no repository path.

Federated reads use `/v1/mesh/active-work` over the existing pinned pairing and
signed request/result envelope. Configured workshops that cannot answer remain
explicit unavailable rows; they are never represented as empty. Consequently
`coverage.complete_mesh` is true only when every configured authorized workshop
answered. Inventory authority does not imply adoption or execution authority.

Assistant also exposes `cognition_assistant_placement`. Its `requirements`
describe required capabilities, requested/forbidden executors, adapters,
runtimes and workshops, exact governed work, an optional exact adoptable ACP
session, and context locality. Source locality is derived from the admitted
workshop. The query ranks observed workshop and local ACP candidates with
rejection reasons; unavailable targets remain visible. Missing capability or
target evidence cannot satisfy a constraint, and incomplete discovery remains
explicit. General and Teacher do not receive this tool. Ranking neither issues
a grant nor starts or adopts work; native execution admission still applies.

## Assignment inspection

Session-independent intent and resource relationships use the separate
[work-domain registry](work-units.md). Its bounded `work.coordinate` controller
registers native executor/reviewer proposals before effects and observes their
terminal receipts without an owner-chat continuation. Existing native approvals,
exact grants, and source-session visibility still admit every new stage. A
registered proposal's dispatch operation queues the stage with that controller;
its existing response can contain `binding: null` while approval/dependency or
native custody is pending. Ordinary unregistered proposals still dispatch directly.

On a full workshop daemon, `cognition_runtime_query` exposes `assignment.list`,
`assignment.get`, `assignment.events`, and `owner.events`. The admitted turn supplies the
principal; these actions do not accept an owner or principal override. Every
read also rechecks visibility of the assignment's source session.

`assignment.list` accepts optional `kind`, `terminal`, `limit` (1–100, default
20), and `after_assignment_id`. Its `next_cursor` is the next
`after_assignment_id`. `assignment.get` takes an exact `assignment_id`.
`assignment.events` accepts `assignment_id`, optional `limit`, and an opaque
`cursor`; use its returned `next_cursor` unchanged. Event cursors distinguish
observations sharing a native sequence. Use `cognition_schema` for the typed
action parameter schemas.

`owner.events` accepts optional `limit` and `cursor` and returns durable event
state: pending, started, consumed, or blocked, with exact acknowledgment or
blocker evidence. Only events owned by the authenticated principal with a
currently visible source session are returned. Approval observations are
inspectable but do not spend the grant reserved for terminal-result intake;
waking on approval requires a separate event-scoped continuation grant.

The ledger projects registered internal workers, external peers, jobs,
workflows, recurring schedule definitions, and scheduled workflow occurrences.
It reports current-workshop coverage explicitly; it is not an inventory of
every job on every paired workshop. Native engines retain execution authority.
Recurring definitions and their occurrences have distinct identities. A
terminal execution is not evidence that code was reviewed or verified.

Snapshot replay preserves original observation timestamps, and immutable
identity conflicts fail closed. Event folding is qualified by workshop
authority, so equal native ids on different workshops cannot mix histories.
Projections from async services use bounded store admission. Worker projections
follow the native workspace journal commit; projection failure does not change
the worker's native execution state.

An interrupted projection with a terminal observation but no committed terminal
marker reports `unknown` until native snapshot replay reconciles it. A corrupt
or conflicting terminal marker fails closed.

## Sender-owned local handoffs

On a full workshop daemon, `cognition_peer_handoff` delegates work already
covered by the authenticated human request in the originating session. Its input contains
`request_key`, `forge_work_id`, `instructions`, `after_entry_seq`,
`through_entry_seq`, optional `runtime`, `model`, and `reasoning_effort`, optional `admission` (`delegate` by
default, `stage`, or `propose`), and optional `handoff` policy. Discover the owned project
and committed context first. Omitted runtime uses saved coding preferences.
The source chat does not need a project binding.

`cognition_peer_discover` lists the current turn's `handoff_admissions`.
An ordinary agent inbox message can continue coordination but cannot
delegate or stage work. A direct attempt on that turn is rejected before
any assignment is created. Reassess the need on a verified work-unit
callback or an authorized user turn, checking current assignments and
receipts first. Deferral does not queue or replay the rejected call.
The original request and project checks still apply.

A new direct external launch requires Forge work in `ready` or `executing`.
Select a ready checkout if the previous work is already `accepted`. Medousa
checks before recording a new proposal. A rejection at this point leaves the
request key available for correction. If the host later confirms a rejection
after claiming the assignment but before sending the task prompt, it keeps
the claim, closes the assignment as failed and reports the handoff as
`not_started`. Inspect that assignment before using a fresh key. No worker
report is due. Missing execution records or a failed handshake alone are
insufficient evidence to retry.

The assigning Assistant keeps responsibility until it reviews the result. The host
records `responsibility: retain` and `completion: sender_review`. Older clients
can still send `transfer` or `worker_result`. A worker receipt means the run
ended. Only the originating Assistant can accept the assignment.

- Direct local handoffs accept or reuse the assigning Assistant's finite Work Unit before dispatch. The response includes `work_unit_id`. Later handoffs can supply that ID to continue the same outcome.
- Work Unit recovery reads durable assignment states, reconciles interrupted native turns, and schedules the owner in its original session. The Assistant clears individual returns with `cognition_peer_review` and closes the Work Unit separately with evidence.
- The dispatch result acknowledges acceptance. The runtime delivers each terminal receipt to the originating session, including failure and cancellation. The legacy wake flags remain readable on saved policies.
- `contact` records the user's contact preference. It applies to user-facing delivery. The agent's return address is always the originating session.

Human-turn admission requires operator execution capability and a committed user
entry attributed to this exact human turn in the selected context. The host
captures the sender session, Bot, source entry/digest, immutable assignment and
24-hour expiry, then compiles the exact native grant. On a worker return, the daemon checks the credential from the original owner turn again. The Assistant can review, revise, and delegate within that request in the same chat. Worker-initiated
recommendations use the proposal path.
`admission: "propose"` stores the same sender
policy but waits for the existing native approval/start flow. The legacy
`cognition_peer_propose` and portable remote `cognition_peer_delegate` contracts
remain available; legacy proposals are not silently upgraded into handoffs.

### Admit the requested sequence once

For an already-requested executor → independent reviewer sequence known ahead of
time, use `admission: "stage"` for each exact stage during the authenticated
human turn.
This captures the same immutable source, approval, exact assignment grant and
expiry as `delegate`, but returns `status: "staged"` without dispatching a
provider. Register the returned proposal IDs with `work.coordinate` (including
separately staged fix/review rounds if requested). The existing native controller
then advances dependencies, pins the executor revision for review, and checks
scope, visibility, deadline, expiry and revocation before effects. A daemon
restart or worker completion does not require a new human turn to dispatch those
already-admitted stages. Registration alone still issues no grants.

Do not use `delegate` for future reviewer/fix stages: it launches immediately,
before the controller can pin the executor output or enforce dependencies.
Unregistered staged grants do not launch themselves; registration failures must
be reported with the saved proposal IDs, not described as running work. Their
absolute expiry is not extended by a retry. After a result arrives, the sender can continue work covered by its original
human request and project authority. New work outside that scope requires
a proposal or further authorization.

Expired or revoked Coder execution authority blocks further workspace work,
but does not block `turn.finish`, `turn.checkpoint`, `turn.request_input`, or
`turn.update_user`. These controls remain available to report a blocker and
hand the result back without repeatedly retrying rejected workspace tools.

The send tool returns the request ID and execution session after admission.
A successful `turn.finish` or `turn.checkpoint` settles that exact turn even
when a worker is outstanding: it never waits for a callback or reopens the
completed response. A tool's accepted finish is not itself a durable-history
receipt. Streamed segment completion likewise does not mean persistence.

Terminal worker receipts are first committed to the originating transcript and
correlated with their durable assignment wait. Where owner follow-up is enabled,
the runtime queues an idempotent terminal event in its durable inbox before
acknowledging delivery. A fresh Assistant report turn runs in the same chat once
any current human/owner turn has settled. Agents do not poll, acknowledge, or
re-send results to make the return route work. The callback uses the existing
chat history and configured runtime; it does not inherit the worker's Coder
execution grant or manufacture new permission. `wake_on_terminal=false` suppresses
the native handoff's automatic response, not its durable result projection.

Queued receipts survive restart. If a callback was already claimed but its
execution outcome is unknown after restart, its inbox record is retained as
`uncertain` with a diagnosis instead of automatically replaying model effects.
The original worker receipt remains in chat history; inspect history before an
explicit retry. A registered wait whose durable record is missing reports
`delivery_failed` once instead of silently polling forever. Legitimate running
workers do not receive an arbitrary short timeout.

Clients reconcile terminal delivery by execution ID, not chat-wide idleness.
They preserve live prose until the exact execution's canonical ledger confirms
it, and may attach to a newer callback/human turn without clearing that turn.
The assignment ledger and attributed result support recovery. A separate reviewer
runs only when the user or a registered workflow calls for one.

A handoff requiring review remains `awaiting_sender_review` until the originating
sender calls `cognition_peer_review` with the exact `channel`, `assignment_id`,
`receipt_id`, `verdict` (`accept` or `changes_requested`) and bounded `reason`.
The executor and other chats cannot supply the sender's verdict. Check
`assignment.get` before reviewing. Repeated acceptance by the same sender
for the same receipt preserves the first reason, turn and timestamp even when
the explanation changes. A changed request for revisions still conflicts. After requesting changes, the sender can
accept once it has verified the revision. Acceptance is final.
Neither completion nor handoff acceptance marks an encompassing work unit or
project satisfied. Work-scoped execute/review controllers retain their existing
revision checks and stage admission.

Proposal inbox records expose optional compact `handoff` summaries with saved
policy, responsible session, state and sender review beside the existing native
binding/receipt, without duplicating instructions and result payloads. This is
backend metadata for the compact delegation UI; this slice does not change
cards. `owner.events` reports receipt delivery or an explicit blocker.

## Conversational peer proposals

Peer discovery reports Medousa Coder and local ACP availability, saved coding
runtime preferences, and the current chat's project binding and committed range.
Proposal input contains only `request_key`, optional `runtime`, `model`, `reasoning_effort`, optional
`forge_work_id`, `instructions`,
`after_entry_seq`, `through_entry_seq`, `continue_owner`, and the optional exact
`existing_agent_session_id` returned by discovery; unknown fields are rejected.
The host derives owner, workshop, session, channel, Forge work, range digests,
manifest, grant reference, and independent coordination execution session.
An explicit `forge_work_id` names a project owned by the authenticated user on
this workshop; the source chat need not be bound to it. When omitted, the legacy
chat binding must explicitly name the current execution runtime. Omitted
`runtime` follows saved preferences (default Medousa Coder); explicit selection
wins. Exact retries retain the original runtime even after preferences change.

For local handoffs and proposals, `cognition_peer_discover` returns `model_choices`.
Use an exact model ID and a supported reasoning level. Native discovery uses
the parent provider's catalog. External choices come from visible sessions.
Before the first Codex session, cached ChatGPT models are unverified candidates.
Discovery opens no external sessions. The runtime checks its own options at
startup, applies the model before reasoning, and verifies both values before
sending the prompt. External adoption rejects overrides.

Native handoffs retain the parent's route by default. An explicit model pins
all stages and a model change resets inherited effort to the provider default
unless a level was supplied. Pinned assignments bypass saved profile fallbacks.
The direct response and `assignment.get` include `inference` when available.
This is a snapshot of launch settings. Null fields mean the adapter didn't
report a value or the provider chooses the default. An exact retry cannot
change the original settings. A failed handshake or unconfirmed cleanup
remains uncertain.

Background `workshop.spawn` accepts `model` and `reasoning_effort`. A bare
model keeps the parent provider. A qualified `provider:model` explicitly
selects a provider. The older `model_hint` keeps its provider inference rules.
Supply only one of `model` and `model_hint`. Remote workshop workers validate
effort against the resolved model on the destination.

Medousa Coder uses a dedicated native turn and Forge lease through the same
immutable assignment, approval, claim, and receipt contracts as external peers.
Its turn correlation is persisted before admission. Native Coder tools recheck
the exact grant, source visibility and peer policy. Forge records who is working
in the project. A native Coder can join a workspace already open in the editor
or held by another executor. Each keeps its own attempt; a new Coder turn
preserves existing edits in both checkout modes.
Checkpointed and input-needed turns are interrupted receipts, not completion.
Native peer assignments currently execute in their admitted Coder turn; child
worker spawning is denied until those workers can inherit the exact grant.
Additional parallel work requires separate scoped assignments.
Revocation cancels the native turn. Uncertain native claims are never relaunched
from disk. External runtimes continue through the existing `/v1/agents` session
interface: Codex uses its native app-server protocol, while Cursor and Hermes
use ACP. Medousa is not sent to the external-agent session endpoint or Bot adapter.

Peer discovery also returns durable `reusable_sessions` for native Medousa Coder
chats created by the current sender, including the executor chat title, exact
`agent_session_id`, `session_id`, Forge project, and terminal state. These survive
daemon restart and do not require the sender chat to be project-bound. To send a
follow-up after a terminal result, call `cognition_peer_handoff` with a new
`request_key`, the same `forge_work_id`, current authorized instructions/context,
and `existing_agent_session_id` copied from discovery. The conversation stays in
the same executor chat; the runtime admits a new assignment, turn, grant, and
receipt rather than recycling expired authority. Only the original sender,
owner, project, and local runtime can continue it. An unresolved prior assignment
or competing follow-up fails closed. This does not reopen accepted or discarded
Forge work; normal project lifecycle checks still apply.

Optional `session_title` on a handoff names the executor chat at creation (or
renames it on a follow-up). Titles are cosmetic, not custody or execution
authority; exact discovered IDs disambiguate duplicate names. Native Coder titles
are preserved on launch. During an active assignment, send clarifications with
`cognition_agent_message` using the execution session ID. The destination
checks the original sender and grant and binds the message to that assignment.
After completion, a new scoped handoff can reuse the Coder conversation. Coder exposes native
peer discovery, proposal, handoff, and review in its `messages` domain. Exposure
does not grant owner admission: direct handoff/review still requires the owning
session and its applicable authority.

To message a running background worker, send `cognition_agent_message` to its admitted `work_id`. Local delivery binds the inbox entry to that specific execution. Remote delegated workers use the authenticated control route bound to the originating session.

For compatibility, `workshop.steer` addresses the
exact `work_id` returned by `workshop.status` or `workshop.spawn`, whether the
worker is parallel or bound. The frozen calling session must own it; terminal,
archived, foreign, and remotely delegated workers are refused. Parallel guidance
is retained in the worker's steer history without inserting a synthetic user
turn into the parent transcript. The UI's bound-workshop endpoint remains
bound-generation-only. Steering does not resume a terminal reusable Coder chat:
use the fresh scoped handoff described above for that.

Discovery includes visible, unowned local external-agent sessions bound to the same Forge
work. Adopting one never sends another prompt or restarts its provider. Approval
records coordination custody and attaches the durable terminal observer to the
running session. Terminal state is shared across the prompt pump and registry,
so completion racing adoption is replayed into the assignment exactly once.
Cancelled, foreign-project, hidden, wrong-runtime, or already-owned sessions
fail closed. The initial adoption seam is process-local; a provider absent from
the live registry after daemon restart is not invented from Forge metadata.

Pending proposals do not expire and use a stable owner/session/authority-scoped
request key. The legacy `expires_at` snapshot field remains part of their identity,
not an approval deadline. Approval pins a fresh 24-hour execution window;
retries preserve that deadline, including grants compiled by earlier versions.
Execution-grant expiry and revocation still apply. Exact retries reuse the
immutable snapshot and repair its index;
changed intent under the same key fails closed. Local discovery and proposal
tools do not approve or launch work. On desktop daemons and embedded mobile,
`cognition_peer_delegate` accepts only an exact
agent-selectable runtime and Forge work id returned by active-work discovery. It
sends a signed, bounded, digest-checked context grant to
`/v1/mesh/peer-proposals`. Desktop daemons use their saved worker pairing,
credentials, pinned destination key, and existing HTTP/Iroh route.
The destination rechecks directional `assistant.work`
policy, agent targeting, exact runtime, work ownership, and context provenance
before creating a request-scoped shadow session and the normal immutable local
proposal. The transfer carries no approval or execution grant. Exact retries
reuse the shadow; another request key from the same source chat gets an independent
immutable shadow. Worker and remote-delegated ceilings remain unchanged.
An existing destination-owned trusted Assistant policy may approve and launch
the remote proposal; otherwise the destination returns an approval card.
Discovery, pairing, and model-written instructions never create that policy.

### Bounded handoff context

Remote exports select the newest contiguous committed range that fits both
128 entries and the serialized JSON budget, including manifest and entry
metadata. Worker transfers allow **512 KiB**. Coding peer handoffs export at
most **32 KiB**, leaving room within the peer's 64 KiB rendered-context ceiling
for destination coordinates, the assignment, and Locus continuity.
Large histories shorten the range rather than reject the whole chat.
Entries retain their original contents, coordinates, and digests. Worker prompt
excerpts favor recent entries within their separate 32 Ki-character budget and
label omitted history or text.

`cognition_peer_delegate` accepts optional `context: {after_entry_seq,
through_entry_seq}` in the admitted source chat. The lower bound is exclusive;
the upper bound is inclusive. Explicit ranges must be fully committed, contain
1–128 entries, and fit the coding peer's 32 KiB export budget; they are never
silently shortened.
If the newest single entry cannot fit, select a smaller relevant range and put
the complete assignment, constraints, and acceptance criteria in `instructions`.

Automatic remote peer handoffs also reuse available source-owned Locus context
summaries and compressed STTP nodes. Up to four snapshots, totaling at most
8 KiB, are appended as labeled advisory continuity within the existing 16 KiB
assignment limit. Recall uses the frozen owner profile and chat or Bot memory
scope, excludes future-dated nodes, and has a one-second deadline. An unavailable
memory backend leaves the assignment usable. This uses existing compression;
handoffs do not wait for a new model-generated summary. Explicit transcript
ranges skip automatic memory recall. Locus snapshots neither replace committed
transcript evidence nor confer approval or execution authority.

## Returning a paired-workshop result

Remote proposals persist an exact source association before sending intent,
then bind it to the verified signed proposal response. The destination records
the authenticated sender and expected assignment identity before dispatch.
This association is independent of whichever chat the user currently has open.

`POST /v1/mesh/peer-assignment-results/query` accepts a signed `TaskRequest`
containing `schemaVersion`, `sourceDeviceId`, and `sourceRequestDigest`. A finalized
source also supplies the complete `proposalId`, `proposalRequestDigest`, and
`assignmentId` tuple. Partial tuples and mismatches are rejected. Only the
originally authenticated source peer can query that exact association. The signed
`TaskResult` echoes the source request digest and returns the saved immutable
proposal, when available, plus either a pending `completion: null` or the native
receipt, committed owner acknowledgment, assistant decision, and content digest.
The proposal response also echoes the source request digest, preventing a valid
response for a different request from being attached to this chat.

If the original proposal response was lost, the source recovers its saved proposal
through this read-only query before accepting a completion. Recovery never sends
the proposal again or starts an executor. A missing destination record stays
pending rather than being treated as evidence that execution failed.

On embedded mobile, Home performs a bounded rotating sweep on foreground,
reconnect, and periodic refresh. Desktop daemons retrieve results in the
background, including while Home is closed, and resume from saved associations
after a restart. Every 15 seconds, a rotating page checks up to four assignments
concurrently, with an eight-second network deadline per query and capped retry
backoff for pending or unavailable workshops. Retrieval requires the original
source authority, a still-available owner profile, source chat visibility, and
the saved worker pairing. Changing the active profile does not change the
assignment's owner.

Both sweeps verify the pinned workshop signature and the saved proposal,
assignment, session, receipt, and decision identities before appending to the
canonical source transcript. The append carries the remote decision reference
and a deterministic execution correlation. Exact replay after a restart is a
no-op; conflicting content or revoked source visibility fails closed. The source
marks delivery complete only after the transcript commit. Foreground desktop
windows refresh and merge committed history every 15 seconds and on reconnect,
without replacing an active response stream or reconciling a different chat,
profile, or workshop selected during the refresh.

Retrieval imports the remote owner's committed answer; it does not dispatch
another assignment or start another source model turn. This is polling rather
than background push or Live invitation delivery. Proposals without owner
continuation retain their terminal result in
the delegation card. Older proposals without a durable source association are
not retroactively bound by title, session-name matching, or model inference.

## Native operator approval

These native-only routes require `admin.execute` plus a bound owner identity
(`content.read` and `workshop.interact` are rechecked by the service):

| Method | Route | Behavior |
|--------|-------|----------|
| GET | `/v1/coordination/proposals?session_id=...&after=...&selected_proposal_id=...` | Owner-session inbox, including paired request-scoped shadows projected through their immutable source chat; optional opaque proposal-id cursor and exact selected-assignment observation |
| POST | `/v1/coordination/channels/{channel_id}/proposals/{proposal_id}/approve` | Approve the immutable snapshot; compile exact grants |
| POST | `/v1/coordination/channels/{channel_id}/proposals/{proposal_id}/deny` | Immutable denial |
| POST | `/v1/coordination/channels/{channel_id}/proposals/{proposal_id}/dispatch` | Dispatch an already approved snapshot |

POST bodies are exactly `{}`; unknown fields are rejected. The deciding owner
comes from authenticated identity, not JSON. Channel authority comes from the
destination daemon, not the caller. Approval cannot be reversed into denial or
vice versa. A revised proposal requires a new assignment identity.

Inbox pages contain at most eight proposal/decision records and one MiB of JSON.
Denied assignments leave this inbox. Recorded custody and terminal receipts stay
in the originating chat's history, including completed, failed, cancelled, and
interrupted work. Reopening the chat retrieves these persisted records without
requiring a remembered selection. Each indexed proposal is
validated against its immutable snapshot and current channel owner. Source
visibility is fully rechecked on approval and dispatch, not inferred from channel
membership. Corruption or exceeded scan budgets fail closed. The index is
create-only; an interrupted index write is repaired by exact proposal replay.

The optional `selected_proposal_id` returns an owner/session-scoped
`tracked_proposal` independently of the history page and its cursor. This
projection keeps the selected assignment visible when paging through other
requests. An unrelated session, owner, or unassociated source
shadow cannot inspect it. Selecting an assignment grants no execution authority.
The history page keeps its one-MiB budget; the combined response with progress
and the extra selected record is capped at two MiB.

Assigned records may include an optional `progress` observation with
`observed_at`, `last_activity_at`, `current_activity`, `last_activity`, and
`last_activity_status`. Execution states are `accepted`, `running`, `blocked`,
`awaiting_receipt`, and `unobserved`. Activity statuses are `running`,
`succeeded`, `failed`, and `blocked`; an action failure is not an assignment
failure. Only `receipt` establishes the assignment outcome.

Native progress joins the exact execution-session/turn ticket, Forge attempt,
and bounded Coder activity. External progress inspects the exact ACP custody,
pending permissions, and its matching Forge attempt/lease. Progress includes
no raw reasoning, tool payloads, or activity from other attempts. Filesystem
inspection is admitted through `ForgeExecutionService`. Missing process-local
custody after a restart is `unobserved`, even when durable attempt metadata
still says running; inspection never retries or dispatches work.

Approval records precede grant compilation. Dispatch repairs partial compilation
from an already approved snapshot before executing. Retries use persistent
assignment/command fences; uncertain dispatch is not proof of failure and must
not trigger another spawn. Accepted custody is not verified Forge completion.

Owner-result intake also reconciles the safe post-commit restart boundary. If
the process-local turn ticket is gone but the canonical owner transcript already
contains a non-empty assistant decision attributed to the exact intake execution,
the daemon acknowledges that durable decision instead of leaving the receipt
stuck. A missing ticket without that committed evidence remains unresolved and
is never rerun or acknowledged automatically.

The daemon advertises `coordination.operator_proposals.v1` only when the local
coordination host is composed. An unavailable host returns 503; scope, expiry,
visibility, and immutable-write conflicts return 409. Proposal routes expose no
model grant-issuance tool; scoped owner callbacks use native handoff admission
described above. The signed mesh
proposal route is peer-only and destination-policy-gated; it is not a native
operator proposal-creation endpoint.

## Native agent chat messages

`cognition_agent_message` supports `discover`, `send`, `inbox`, `reply`, and
`status`. It requires an admitted turn with a bound owner profile,
`peer.exchange`, and `workshop.interact`. Names resolve exactly (case
insensitive); stable Bot/chat IDs disambiguate names. Visibility and Bot
archival/executor policy are checked at send and delivery. Replies derive the
destination from the received message and cannot substitute another return
route. Internal coordination sessions and external-runtime Bots use their own
admission paths.

On the same workshop, a native Coder assignment automatically lets the
originating chat and the Coder message each other. Either may send first,
including during an automated follow-up. The Coder receives the originating
session ID at launch. Each send checks the active assignment and its grant.
Replies cannot cross into a later execution that reuses the same session.
The assignment creates no permanent chat pair. Siblings need explicit group
membership to message each other. A finished assignment requires a new scoped handoff.

### Local messaging groups

During a user turn, the originating orchestrator can use
`cognition_agent_message` to create a named roster after spawning local workers
or handing off to native Coders. The group ID is scoped to the profile and
originating session. Supply the complete list of 2–64 distinct active assignments.
Use a worker's `work_id` or a native Coder's execution session ID. Names are
optional display labels. External executors and paired workshops are excluded.

```json
{"action":"group_set","group_id":"integration","members":[{"target":"work-123","name":"assets"},{"target":"ses_peer_456","name":"renderer"}]}
```

Each member receives a private notice at its next inbox read. Use
`{"action":"groups"}` to list assigned rosters. A member can send
`{"action":"send","group_id":"integration","target":"work-123","message":"Which format?"}`.
Use `reply` with the received `message_id` and a body in `message`. The runtime
checks both assignments and pins delivery to the recipient execution. No
broadcast, tool grant or permanent chat pair is created. Existing communication
with the orchestrator stays separate.

Repeat `group_set` with the same roster to retry without duplicating notices.
Changing the roster or calling `group_close` with its `group_id` withdraws queued
messages and invalidates earlier reply routes. A saved roster records assignments,
not current availability. Finished assignments lose access even if the same chat
is reused. Close groups when their work is done.

The workshop's `agent_messages.sqlite3` transactionally stores immutable sender,
recipient, body, exchange root, retry key identity, and mutable delivery state.
A message key is bound to owner, source chat, and exact source turn. When
`request_key` is omitted or blank, the daemon derives it from the destination,
workshop, original message ID for a reply, and body. Identical calls in one
turn share a receipt. Supply distinct keys for intentional repeats. Reusing
a key with different content is rejected. Pending queue capacity is 64 and bodies
are limited to 8000 UTF-8 bytes. There is no per-turn send quota, exchange count
limit, or hop allowance. Hop metadata retains causal correlation and checked
integer arithmetic; it is not permission to continue. Database I/O is admitted
through `ForgeExecutionService`; pending and inbox reads are bounded.

The same database retains owner- and workshop-qualified chat pairs. An admitted
user turn can establish a pair while sending; subsequent peer/event turns can
send through an existing pair in either direction without asking again. Their
wake context cannot establish additional pairs. Previously admitted messages are
migrated once to preserve their routes; process notifications do not establish
communication permission. Remote initiation retains the existing destination
pairing policy and exact signed return-route validation. Session visibility,
archival, and transport policy are rechecked as before.

Agent inbox wakes use `continue_work` with no suggested round allowance, retaining
normal Assistant turn control and the recipient's existing tool permissions.
Delivery context contains the sender, message ID, and body, rather than internal
hop or transport bookkeeping. Useful replies are explicit; otherwise the agent
can finish silently. Runtime process/result notifications keep their own wake
semantics and do not become agent conversations.

A running chat receives messages as Stasis events at its next tool-loop boundary.
For a native Coder, address the execution session returned by the send tool.
The daemon checks the original sender, active assignment and grant, including
the sending workshop for a paired assignment. The message is pinned to that
execution. The explicit `inbox` action can also consume queued messages. The background dispatcher defers busy recipients and
persists the `delivering` claim before turn admission. Native
`agent_message_…` turns validate the exact journal record, prompt, recipient,
profile, Assistant mode, and non-human attribution. Ordinary inbox messages use a continuation
principal with member capabilities. A verified assignment receipt revalidates
the credential that started the work and resumes the assigning Assistant.
Worker output supplies the result. The daemon supplies the original turn identity. Bot binding is
resolved by normal interactive admission.

Successful recipient turns become `delivered`; errors/cancellation become
`failed`. An admitted delivery with a missing ticket becomes `uncertain` after
restart and is not automatically replayed. Only a provably rejected admission
can return to `queued`. Sender and recipient can inspect their own message's
status. Replies are explicit messages, not inferred from arbitrary final text.
The same tool also routes messages across paired workshops; the signed transport
below is native-only and does not add a public SDK chat mutation API.

### Cross-workshop transport

`discover` without `workshop` returns local `participants`, the current
`workshop` ID, and available `workshops` (IDs and names). Supply an exact workshop
ID or unique name to discover remotely or send there. `target` on remote
discovery selects an exact Bot/chat ID or unique name, avoiding truncation of
the 200-participant listing. `reply` rejects `target` and `workshop` overrides and
uses its saved route. Remote discovery and initiation require the source
workshop's owner profile or execution administration.

Native `POST /v1/mesh/agents/messages` requires `peer.exchange`, an active
`mesh.message` pairing, and an Ed25519 `MeshCapability::Message` envelope. The
authenticated pairing ID must match the signed sender. The recipient verifies
the complete payload, sender, recipient, and envelope freshness; responses are
signed and pinned to the paired destination key and originating request hash.
For an active Coder, the signed source workshop and session must match the recorded assignment. New conversations and general remote discovery require destination policy permitting
unattended Assistant agent targeting (`enabled`, unexpired, `assistant_work`,
`allow_agent_targeting`, `host_shell`), or a full Portal pairing. Queued inbound
messages recheck pairing and policy before inbox consumption or wake admission.
Replies require a still-valid pairing and an exact saved outbound return route.

The signed payload has `schema_version: 1` and a tagged `request`:

| Action | Fields |
| --- | --- |
| `discover` | `query`: optional exact participant ID/name |
| `deliver` | `message`: immutable wire message |
| `status` | `message_id`, `source_session`, `acknowledgments`: reply receipts |

A wire message contains `id`, `source_session`, `source_turn`, `source_name`,
`target_session`, `target_name`, `source_workshop`, `target_workshop`, `body`,
`root_id`, `in_reply_to`, `created_at`, `hop`, and `mailbox_return`. The latter
requests a durable reply mailbox for a one-way worker connection. It carries no profile, pairing
credential, execution approval, or tool authority. New deliveries map to the
locally saved pairing's profile, falling back to the workshop owner for unbound
pairings; replies map to the original journal's owner. Native
Bot/chat visibility and archival checks still apply. Workshop-qualified retry
identities avoid collisions between equal chat IDs on different daemons.

Responses contain `schema_version`, `request_hash`, nullable `participants` and
`receipt`, and `replies`. A receipt contains `id`, `source_session`,
`target_session`, `status`, and nullable `error`. Sender journals record remote
receipts; the destination journal owns the native wake claim and final outcome.
Network retries import the same immutable ID and cannot replay an admitted turn.
Exchange roots and exact reply provenance survive cross-workshop forwarding;
there is no hop allowance. Older receiving engines must be updated to accept
longer exchanges.

Daemon-owned worker connections use their saved token, signing identity, pinned
destination, and existing HTTP/Iroh transport. A saved connection cannot be
replaced by a similarly named workshop. Direct mesh peers with a LAN endpoint
use the signed mesh HTTP transport. Models select discovered workshop IDs/names
and participants, never URLs or credentials.

One-way worker links return replies through the originating daemon's status
polls. The recipient keeps replies in a durable mailbox until an authenticated
receipt acknowledges their native outcome. Lost responses, delayed replies
after initial delivery, and daemon restarts retain that route. Each dispatcher
cycle selects up to eight outbound routes in round-robin order with four
concurrent exchanges. A response exports at most two replies and a status
request acknowledges at most sixteen terminal imported replies per batch. Only
a successful authenticated exchange advances those receipt acknowledgments, so
older receipts cannot starve later replies in a long conversation. Receipts do
not generate conversational wakes. These are transport batch sizes, not exchange
allowances. Request bodies are
bounded at 64 KiB and responses at 256 KiB; transport timeouts are six seconds.
