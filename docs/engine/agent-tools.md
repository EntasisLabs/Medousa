# Agent tools

**Audience:** integrator, contributor

Medousa exposes **cognition** tools to the LLM during turns. Tools are split between **host** (interactive, fast) and **worker** (durable) lanes.

Deep dive: [turn-runtime-and-lanes.md](../../architecture/turn-runtime-and-lanes.md)

---

## Correcting rejected tool calls

When the registry schema or typed input validation rejects a call before the operation starts, the
agent receives a correctable error in the same turn. It can fix that call
without repeating successful calls in the batch. A stale work graph revision
requires reading the current state before submitting a corrected command.

If a tool registered as `ToolEffect::Observe` fails during a lookup, the agent
receives the error and can correct the query or check prerequisites. For
example, a project review can report that no sealed evidence exists yet.
The runtime never retries the call automatically.

Use `ToolError::input` or `reject_tool_input` only for validation that happens
before any effect. A direct wrapper with no prior effects can use
`delegate_tool_input` to forward a child's explicit validation failure.
A matching error string from a backend cannot establish that proof.

In a native turn, after a failed batch the runtime withholds identical
previously dispatched actions even if the provider changes their call IDs.
Correct the rejected calls and use the receipts for successful siblings.
A serial call skipped after an uncertain outcome has `dispatched: false`.

When the runtime cannot confirm an action's outcome, it blocks further
actions and allows up to three model rounds to inspect history, schema,
runtime, workshop or store queries within the existing permissions. It then
asks the owner to verify the result. Prepared routes retain their stricter
checkpoint boundaries. No automatic fallback may restart an uncertain batch.

## Lanes

| Lane | Typical tools | When |
|------|---------------|------|
| **Host** | Bootstrap, vault read, artifact read, web, bounded shell diagnostics | Interactive chat, TUI |
| **Worker** | Long jobs, sandboxed skills | Background ask jobs |

Worker allowlists can strip UI-only tools when `supports_ui_artifacts=false`, and browser tools when `supports_browser_host=false`.

`cognition_tools_discover` selects its lane from the authenticated execution
principal: durable workers receive the worker catalog; other turns receive the
host catalog. The legacy `lane` input remains accepted for wire compatibility,
but it cannot select or widen the caller's surface.

See [agent-browser-host.md](../../architecture/agent-browser-host.md) for search/fetch/CAPTCHA design.

---

## Batch stop (full daemon)

For a user-requested batch stop, use one `cognition_runtime_mutate` call rather
than a loop over `workshop.cancel` and `job.cancel`:

```json
{"action":"runtime.stop","scope":"chat","request_key":"stop-request-unique-key"}
```

Fetch its typed parameters with `cognition_schema types=["runtime.stop"]`.
`chat` uses the admitted chat and authenticated profile, never a model-supplied
session/owner. `project` requires `project_id` (the Forge work ID) and
`admin.runtime`; it selects durable workers linked to that project and their
jobs. `workshop` also requires `admin.runtime` and includes active durable jobs
across the workshop. Workers, peers, anonymous and external-agent principals
cannot use this owner control.

The caller is always excluded, including its active synthesis/host-resume
cohort. Children of an interactive caller are still eligible. The first call
persists a frozen target set. Retry with the **same request key and parameters**
to finish that batch; a new key takes a new snapshot. A key cannot be reused for
a different scope/project. Each target receives a status/error and the receipt
includes a failed count. A partial failure is not an all-clear.

Worker stop fences suppress execution admission, restart recovery and automatic
result intake without falsely setting `synthesis_delivered`. Live worker and
intake cancellation tokens are signalled; pending job continuations are
abandoned before job cancellation. Worker persistence is flushed before success
is reported. Completed results remain available as results, not acknowledged
messages. Cancellation is cooperative: `stop_requested` is not evidence that
all processes have exited, nor does it undo tools already executed.

This is a batch of existing work, **not a permanent workshop pause**: it does
not disable recurring schedules, prohibit future explicit requests, terminate
unmanaged shell processes, or cancel unrelated native Forge executor assignments.
Use the dedicated controls for those resources. Building the source does not
enable the action in an already-running daemon; it must be deployed separately.

## Discover domains

`cognition_tools_discover` returns grouped tool catalogs. Domains include:

- **documents** — vault + artifact list/read/grep/write
- **calendar** — personal `.ics` list/create/update/delete/import/export
- **execute** — short local diagnostics through the operator-configured OS shell sandbox
- **presentation** — artifact presentation tools
- **environment** — environment spec + component canvas ([environment-canvas.md](./environment-canvas.md))
- **browser** — search/fetch plus semantic snapshot and governed actions
  (unlocked only when the turn selects a browser-capable surface)
- **computer** — bounded native-desktop observation and capability-advertised,
  exact-ref actions on the workshop daemon; one registered driver is selected
  automatically
- Standard rings: bootstrap, MCP, finish, etc.

Source: `src/tool_bootstrap.rs`

---

## Built-in cognition families

| Family | Examples |
|--------|----------|
| Store | `cognition_store_read` / `cognition_store_write` (`action=vault.read\|artifacts.write\|…`) — [vault.md](vault.md), [artifacts.md](artifacts.md) |
| Capability | `cognition_capability` (`action=capability.find\|grapheme.invoke\|mcp.invoke\|…`) — catalog, MCP, and Grapheme discover/run |
| Schema | `cognition_schema` (`domain` + `types=[...]`) — batched typed action parameter schemas |
| Runtime | `cognition_runtime_query` / `cognition_runtime_mutate` (`action=job.list\|job.enqueue\|workflow.run\|…`) |
| Turn | `cognition_turn` (`action=turn.finish\|turn.checkpoint\|turn.begin_work\|…`) |
| Memory | `cognition_memory_query` / `cognition_memory_mutate` (`action=memory.context\|memory.store\|…`) |
| Chat history | `cognition_chat_history_read` — committed turns and attachment references; can reopen an image from a chat visible to the active profile |
| Identity | `cognition_identity_query` / `cognition_identity_mutate` (`action=identity.recall\|identity.remember\|…`) |
| Calendar | `cognition_calendar_query` / `cognition_calendar_mutate` (`action=calendar.list\|calendar.create\|…`) — [calendar.md](calendar.md) |
| Workshop | `cognition_workshop_query` / `cognition_workshop_mutate` (`action=workshop.status\|workshop.spawn\|workshop.cancel\|workshop.steer`) |
| MCP | `cognition.mcp.*` — [mcp-gateway-setup.md](../mcp-gateway-setup.md) |
| UI present | `cognition_ui_present` — emits `ui_artifact` on stream |
| Web | `cognition_web_search` — all surfaces; BrowserHost → lite → Grapheme chain |
| Browser fetch | `cognition_browser_fetch` — gated on `supports_browser_host` |
| Browser snapshot | `cognition_browser_snapshot` — semantic-first observation plus optional redacted screenshot artifact |
| Browser act | `cognition_browser_act` — revisioned opaque refs or guarded batches through the exact selected driver |
| Computer snapshot | `cognition_computer_snapshot` — bounded, untrusted accessibility state from the daemon-owned native driver, with an optional redacted focused-window screenshot artifact |
| Computer act | `cognition_computer_act` — one capability-advertised action against an exact generation/revision/ref; re-observe after each admitted action, and require explicit operator intent for high-risk targets |
| Image generation | `cognition_image_generate` — bounded daemon-owned image generation/editing with configured route fallbacks and persisted generation lineage |
| Shell | `cognition_shell_status` / `cognition_shell_run` — direct on the host for short diagnostics; opt-in and bounded by Runtime Controls → Shell |
| OpenShell secrets | `cognition_openshell_request_secret` — trusted UI prompt; returns an opaque one-use grant, never the credential value |
| Grapheme secrets | `cognition_grapheme_request_secret` — trusted UI prompt; authorizes an ephemeral credential capability for one native run |
| Progress | `cognition_turn action=turn.update_user` — nonterminal status; work continues |
| Handback | `cognition_turn action=turn.checkpoint` — ends this agent turn and waits for principal input; use only when input is needed or work must pause |
| Finish | `cognition_turn action=turn.finish` — ends tool loop after the full requested outcome is complete or a concrete blocker is reported |

The first successful standalone `turn.finish` ends the turn. Medousa uses the
first nonblank answer from the same response in this order — assistant prose,
`message`, then `reason`. Treat `reason` as user-visible. Keep private notes out
of it. The `intent` field remains internal.

To finish silently after delivering an answer, omit both `message` and `reason`
and send no new prose. Earlier prose stays in the transcript. Medousa does
not request another model response to repeat it, even on external channels.

`turn.finish` may also carry a short reaction without assistant prose:

```json
{
  "action": "turn.finish",
  "reactions": [{
    "target": "current_user_message",
    "emoji": "👍"
  }]
}
```

Reactions are typed effects, persisted with the assistant turn, and rendered or
delivered through the active surface's native reaction API when supported. The
first contract only targets the message that triggered the turn; user-to-agent
reactions are intentionally a separate capability.

### Grapheme and shell execution

Grapheme scheduling preflight checks source policy and compiles the source; it
does not enqueue or execute the workflow. A scheduled/run operation is a separate
step. Workflow execution has no implicit total deadline. On the full daemon,
operators who need a Grapheme workflow deadline can explicitly configure
`MEDOUSA_GRAPHEME_EXECUTION_TIMEOUT_MS` (or the older
`STASIS_GRAPHEME_EXECUTION_TIMEOUT_MS` / `GRAPHEME_EXECUTION_TIMEOUT_MS` names).

`cognition_shell_run` retains the configured filesystem, network, and binary
permissions. Native shell commands have no implicit execution timeout; explicit
`timeout_ms` and operator-configured shell limits still apply. Output beyond the
capture budget is drained and discarded so truncation does not break the command.

For `cognition_coder_shell_run`, `wait_ms` bounds observation of PTY sessions.
Its one-shot work-environment route waits for completion and currently has no
per-call timeout. For OCI-backed environments, interruption of the request does
not prove the command stopped inside the container. An uncertain result is not
automatically replayed, to avoid duplicating side effects.

### Saved SSH targets

On the full daemon, `cognition_runtime_query` exposes `ssh.targets` and
`ssh.execution`. `cognition_runtime_mutate` exposes `ssh.run`,
`ssh.open_terminal`, and `ssh.terminal_input`. Discover their typed fields with
`cognition_schema`. Setup is operator-only in Settings → Connection; agents can
only use saved targets enabled for their frozen turn owner. No Forge undertaking
is required and no operator credential is borrowed by the model-facing tools.

`ssh.run` returns an execution ID immediately. Poll `ssh.execution` for
`starting`, `running`, `succeeded`, `failed`, or `not_started`. When a saved
command or transfer has an uncertain outcome, the read-only tool returns
`status: observed` with `remote_outcome_unknown: true`. The original `unknown`
status, exit code and error (when present) are under `remote`. IDs and captured
output remain at the top level. The agent can inspect diagnostics and check
remote state without replaying the earlier operation. The stored receipt and
mutation results keep their original status. The read view also decodes
consistently NUL-padded ASCII output from Windows commands such as `wsl.exe`.

Reuse the exact `request_key` and parameters for retries: a durable receipt
prevents replay even after a daemon restart. A conflicting retry is rejected.
Output is retained up to 64 KiB for each of stdout and stderr; excess is drained.
SSH exit 255, signal loss, timeout, and unfinished work after restart are
uncertain remote outcomes, never an automatic invitation to repeat side effects.

The runtime can correct a typed SSH rejection in the same turn when validation
precedes reservation, cancellation, or sending terminal input. A rejected call
does not authorize repeating earlier operations in the batch. Receipt storage
failures, transport failures and uncertain writes never become input rejections
through error text matching.

`ssh.open_terminal` returns an owned execution and PTY session. Observe or send
raw input with `ssh.terminal_input`, using `after_sequence` to avoid repeated
output. Interactive input has no per-command completion guarantee. Private-key
paths and host-key material are not exposed by `ssh.targets`; authentication
stays on the workshop. Native setup routes under `/v1/ssh/` require
`admin.runtime` and cannot be invoked from remote browser content.

### Managed file transfers

Terminal access and managed file transfer are independent. An authenticated
native operator with `admin.runtime` changes a single owned SSH target through
`POST /v1/ssh/targets/{id}/transfer-policy`. The target's `transfer_policy` in
`GET /v1/ssh/targets` and `ssh.targets` uses the same tagged object:

- `{"mode":"off"}`: deny all managed transfers (default).
- `{"mode":"full"}`: permit uploads and downloads within the daemon and remote
  OS accounts' existing permissions, with the transport safety limits below.
- `{"mode":"restricted","rules":[],"legacy_grants":[]}`: deny unless a complete
  rule or exact legacy grant matches. Empty lists never mean full access.

For example, a directional whitelist rule is:

```json
{
  "expected_revision": "opaque-token-from-listing",
  "mode": "restricted",
  "rules": [{
    "local": {"kind": "directory", "path": "/srv/local"},
    "remote": {"kind": "exact", "path": "/srv/remote/archive.crate"},
    "direction": "upload"
  }]
}
```

`kind` is `directory` (recursive descendants, not string prefixes) or `exact`;
`direction` is `upload`, `download`, or `both`. Both paths must match the same
rule. Policy replaces the entire previous policy, with at most 64 combined
rules and legacy grants. Every target listing (and target creation result) exposes
`transfer_policy_revision`, an opaque string. Every policy POST, including off,
must include that exact string as `expected_revision` alongside `mode` and rules.
Success returns `{"ok":true}`; refresh the listing for the new revision. A stale
revision on an owned target returns HTTP 409 with no mutation or cancellation.
Missing or non-string revisions are rejected (HTTP 422). Do not automatically
retry a conflict with a fresh revision: refresh and reconfirm the operator's edit.
Revisions are persisted with policy, rotated on every accepted replacement
(including no-op and off), initialized at migration/creation, and removed with
the target. Terminal-only toggles do not rotate them. An older server without
`transfer_policy_revision` is unsupported for policy editing; never fall back.

The old `/access` endpoint only toggles terminal access; any supplied legacy
`transfer_grants` array is rejected. Existing effective exact grants are migrated
as `legacy_grants` (original direction, paths, size, SHA-256); previously inactive
grants remain off. The old listing field `transfer_grants` is empty to avoid
advertising stale authority to older clients.

**Revocation:** a current-revision `off` request persists denial immediately,
blocks new admissions, and requests cancellation of active transfers for that
target only. Previously admitted operations may still have published a file or
finish an already-started publication; inspect terminal receipts and destination
before retrying. Revocation does not delete transferred files or revoke terminal
access. Non-off edits and removal require the target's active transfers to settle;
other targets do not block these operations. A transport or persistence error
requires refreshing the listing before deciding whether to retry.

**Restricted containment on POSIX systems** applies to Linux and macOS.
Ordinary private home-directory trees are supported.
Every directory from `/` to the final parent must be owned by root or the executing
account and must not be group/world writable. Use absolute, symlink-free paths
on both endpoints. After matching the supplied path against its grant, a macOS
workshop maps only the local system prefixes `/tmp` and `/var/folders` to
`/private/tmp` and `/private/var/folders`. Restricted transfers still reject
shared writable ancestors. The local store and
remote helper walk one component at a time with no-follow directory descriptors;
actual source opens, staging and no-clobber publication use the held parent, not
an ambient pathname. Dot traversal, directory/leaf symlinks, nonregular sources,
and multiply linked sources are denied. These checks defend against an agent
supplying a malicious pathname or symlink; they do not sandbox a process already
able to manipulate the same account's filesystem independently. Trust the OS's
mounts, ACLs and root/account ownership; directories writable via extended ACLs
by untrusted users are not supported (mode checks alone cannot establish this on
macOS). A concurrent same-account directory rename or staging-file substitution
can change the pathname of a held object; strict namespace containment against
such an actor requires an OS isolation boundary (e.g. separate account and
protected tree or sandbox). Linux `openat2` could strengthen lookup but cannot
prevent a later rename of a held directory before publication. There is no
portable descriptor-only guarantee against that actor. Unsupported platforms,
foreign-owned or group/world-writable ancestors, symlinked roots and missing
parents fail closed. Migrated exact grants retain their no-symlink, exact-content
semantics.

Call `cognition_runtime_mutate` with `action: "ssh.transfer"`, `target_id`, a
unique `request_key`, and `file` containing `direction`, `local_path`, and
`remote_path`. In full or whitelist modes omit `size_bytes` and `sha256`, or
supply both as optional integrity expectations. Legacy exact grants require both.
An upload snapshots and hashes locally before transmission; a download snapshots
and hashes remotely, sends bounded size/digest metadata, and the daemon independently
checks the received bytes before publishing. Poll
`cognition_runtime_query` with `action: "ssh.transfer_status"` and `transfer_id`.
`ssh.transfer_cancel` takes the same ID. Reuse the same request key and arguments
only to retrieve the existing receipt; conflicting requests fail. `remote.status: unknown`
means publication may have happened; inspect before issuing a new request.
Cancellation is best-effort. Successful receipts include a Stasis-compatible
content descriptor; bytes transferred are progress, not proof of publication.

The SSH transport uses the saved host key and credentials. POSIX server paths
select a fixed Python 3 helper. A remote drive path such as
`C:/Users/Alex/archive.zip` selects a fixed Windows PowerShell helper. Its
launcher verifies the embedded C# helper length and SHA-256 before loading it.
Request paths travel in a separate data frame. The server needs an existing
directory on a fixed drive, permission to use `Add-Type`, and support for
handle-based no-replace rename. The launcher reads the entire frame from one
redirected pipe handle. A 60-second inactivity watchdog covers the helper
bootstrap, payload and final EOF check. On expiry it exits without a receipt.
Windows uploads mark the private staging file for deletion on handle close
until verification succeeds and the helper is ready to rename it.
Downloads hold a single-link source against replacement and writing during
hashing and streaming. Both directions reject reparse points and path aliases.
Windows path rules retain case and drive boundaries and accept either slash.
A POSIX root rule grants no Windows drives. Restricted Windows transfers check
ancestor ownership and ACLs. Use private destination trees with trusted parents.

All transfers require canonical ASCII absolute paths, regular files, existing
directories and atomic no-clobber publication. Each transfer is capped at 512 MiB, streams in
64 KiB chunks, and has a 30-minute network timeout. Source snapshots ensure the content checked by the source is the content
verified at the destination. Destination publication is atomic and private;
there is no overwrite or resume mode. Temporary files are cleaned on normal
failure and handled interruption; hard process/host death may leave private
staging files for operator inspection. This is not SCP, an OCI transport, or
remote file browsing. Paired blob exchange is not yet connected to this service.

### Repeated failed tool calls

The tool loop detects only consecutive, identical batches where every tool
receipt explicitly reports `ok: false`. It compares tool names, arguments, and
failure outputs. A changed call, changed failure, successful result, or
pending/queued/running result resets the sequence. At the second identical
failure, the model receives a warning to change the approach or ask for input.
At the third, the loop stops, writes a `RecoverableFailure` checkpoint when the
checkpoint store is available, and returns a failed/blocking outcome. If the
checkpoint cannot be confirmed, the response says to verify current state
before retrying.

This guard targets repeated failed actions, not elapsed time or productive
tool use. Long sequences of changing or successful calls remain governed by
the configured turn-round policy; pending asynchronous work is not mistaken
for failure.

### Memory retrieval

`cognition_memory_query action=memory.recall` accepts a natural-language
question. Omitting `session_id` searches the current turn's session; an explicit
JSON `null` searches across sessions in the backing memory authority. Indexed
`semantic_tags` remain available to bound that broader search.

`cognition_memory_query action=memory.reflex` asks whether that stimulus should
recall, find, persist, explain, aggregate, or be ignored. The call returns a
bus envelope and does not read or write the store. When
`MEDOUSA_SYSTEM_ONE_ENGINE=laya`, Medousa posts the reflex catalog to the same
`/v1/systemone` endpoint used for turn perception and applies that body. The
host engine, and a failed forward pass, leave the decision to the offline
heuristic. Pass `system1_response` to apply a finished System 1 body instead.
Durable jobs of type `workflow.stasis.memory.reflex` follow the same rule.

Coder normally recalls only its current environment lineage: the current and
bounded parent environments plus accepted undertaking and repository knowledge.
`cognition_coder_memory_recall` can use `scope=all_accepted` for natural-language
discovery across repositories. That scope excludes unreviewed environment memory
and labels every result as requiring repository-local revalidation before use.

### Image context from chat history

Interactive turns can reuse images attached to recent messages in the same
session. The runtime considers the latest 20 transcript turns and includes at
most five images across those turns and the current request. A vision-capable
provider/model route is required; text-only routes do not receive the image
content. Missing or deleted media is skipped without failing the chat.

`cognition_chat_history_read` returns committed message attachment references,
including image-only messages. Use `before_turn` with the oldest returned
`turn_index` to page backward. Window reads return bounded message prefixes.
For the complete text of a long message, set `message_turn` to its `turn_index`
(without `before_turn` or `media_id`). The response includes `total_chars`,
`char_offset`, `next_char_offset`, and a SHA-256 `content_digest` of the full
visible text. Continue with the same `message_turn`, `char_offset` set to
`next_char_offset`, and `expected_digest` set to `content_digest` until the next
offset is null. Offsets count Unicode characters, not bytes. Each page respects
`max_chars` (maximum 24,000); stale digests and invalid offsets fail rather than
silently mixing revisions. Every page rechecks profile/session access and
exposes only visible prose, never reasoning or tool payloads.

Its optional `media_id` reopens one stored image
only when that image is attached to the authorized session transcript and the
caller has profile/session access. Accepted images up to the 25 MiB upload limit
use one shared rendition path for current-turn vision, recent history, and
explicit reopening. Payloads over 8 MiB are decoded with allocation/dimension
limits and scaled into a PNG of at most 8 MiB; originals remain unchanged.
The daemon verifies the rendition bytes and provides them as image input to the
next model response, not as base64 or image data in tool JSON. This lets an agent reopen an older image
explicitly; it does not make media from an unauthorized session or deleted media
available.

### Viewing image files from terminal work

The full daemon exposes `cognition_image_view` in the `media` discover domain;
Coder also exposes it through `workspace` discovery. After generating an image
with a terminal tool, invoke the native tool with its path:

```json
{"path":"screenshots/result.png"}
```

An active local Coder can pass `share_with_owner: true` to save a bounded PNG
in the owning chat as well. Send the returned `owner_artifact_id` to the
owner, who can use that exact `art:` ID as `path` without a `root`. The daemon
checks the assignment and permissions and chooses the recipient. Only snapshots
from this tool in the current session can be reopened by ID.

In Coder, paths default to the admitted checkout. In an Assistant turn, supply
`root` for an existing authorized coding root (the default is the scripts
library). The same root checks as `code.read` apply: this does not grant arbitrary
host filesystem access. Both relative paths and absolute paths beneath that root
are accepted. Paths refer to the **workshop daemon's disk**, not a remote UI's
local disk. Keep generated images under the authorized root rather than `/tmp`.
There is no special terminal escape sequence or base64-printing requirement:
the terminal creates the file; the native tool opens it for the model.

Successful image views also retain the binary PNG reference on the tool run,
including receipts below the large-JSON threshold. Native chat renders that
output inline using the authenticated `GET /v1/media/{media_id}?session_id=…`
read path. This path accepts exact binary-image `art:` IDs from the specified
session as well as uploaded-media IDs; it does not resolve cross-session or
shortened artifact IDs. Non-image artifacts remain references, not embedded HTML.
Older image-view runs saved without a binary reference cannot be paired safely
with an image from the artifact index; view the file again after updating the
daemon to publish a durable reference.

Invoke `cognition_image_view` directly on externally supplied tool surfaces.
Generic wrappers such as `multi_tool_use.parallel` may preserve the JSON receipt
but drop binary image attachments. That wrapper is not a daemon tool or part of
Medousa's native parallel tool dispatcher. Native dispatch hydrates each image
against its originating call ID; an external wrapper must preserve equivalent
multimodal delivery to claim support. If it returns metadata alone, retry the
direct tool and report the limitation—do not treat `vision_available` as proof
that the model saw pixels.

On the ChatGPT Responses route, verified tool images use standard `input_image`
message content, not images nested inside `function_call_output.output` arrays.
The transient observation keeps its originating tool-call ID and untrusted-content
label. Schema and tool-discovery calls keep the current pixels available for the next inference. Other tool rounds replace the observation. A successful receipt or an
image in a mocked HTTP payload alone does not establish visual understanding.
The opt-in `live_generated_image_transport_probe` exercises the native image tool,
artifact hydration, and real provider response against generated pixels whose
expected contents are absent from the prompt and receipt. It requires explicit
live-test invocation and access to the signed-in account's native credential store.

Supported sources are PNG, JPEG, WebP, and GIF (first frame), at most 25 MiB.
The tool validates and decodes the file with bounded allocation, applies image
orientation, and saves a PNG rendition of at most 4096 pixels per dimension and
8 MiB. The source file is unchanged. A session-scoped snapshot and SHA-256
receipt bind the actual pixels delivered through the same multimodal hydration
pipeline used for attachment reopening. Changing or deleting the source after
the call does not change the observation. Symlink/hard-link traversal and paths
outside the root are refused; URLs and SVG are not supported.

`vision_available` reports whether the active provider/model route supports
images. Text-only models receive the receipt, not the pixels. Bound OCI/remote
work-environment files are currently refused explicitly rather than silently
opening a same-named host file; this tool currently accepts daemon-local files.
It is not added to mobile-foreground or remote-delegation authority ceilings.

### Local worker progress

A running local worker can send progress with `cognition_agent_message`
using `action=send` and its shared session ID as the target. The daemon
addresses only the active turn that spawned the worker. This creates no
persistent channel. A sibling or a later turn cannot consume that message.
If the parent has ended, the worker can continue and return the result with
`turn.finish`. A rejected self-send queues nothing.

While the parent is streaming, worker results and UI events share its journal
sequence. A correlated V3 worker result updates the child thread and leaves
the parent stream open. Legacy clients receive a nonterminal status update.
The original worker reports remain in history.

### Workshop execution placement

`workshop.spawn` accepts an optional `execution_target`:

- `{ "kind": "same_as_parent" }` keeps the worker on the daemon that admitted
  the parent turn. This is also the default when the field is omitted.
- `{ "kind": "exact", "runtime_id": "…" }` selects one stable daemon runtime
  identity and never falls back to another target.
- `{ "kind": "auto", "requirements": { … } }` matches authorized candidates
  through Stasis placement constraints (`required_capabilities`, `platform`,
  `architecture`, and `region`).

Every resolved worker record and local spawn result includes `parent_runtime_id` plus
`execution_placement` with the requested selection, resolved runtime, reason,
and resolution time. Legacy records deserialize with `unknown` provenance; the
daemon does not relabel them as local. Runtime ids are opaque identities, not
URLs. For local execution, an unavailable exact target fails before work is enqueued with an
`execution_target_unavailable` error. Resolved workers are also enqueued with
the same runtime id as their Stasis exact target-node constraint; legacy work
with unknown provenance remains unconstrained so upgrade recovery still works.

On mobile with a bound remote workshop, a spawn is
first persisted locally with its parent context and returns immediately as
`status: "queued"`, `worker_queued: true`, and `worker_spawned: false`. The
response includes `work_id` and `requested_execution_target`; its
`execution_placement` is `null` until an authenticated inventory pass resolves
and authorizes one exact runtime. The source checkpoints that resolved route
before dispatch, and retries stay pinned to it. Peer destinations apply their
scoped execution policy; a portal destination admits bounded worker requests
under its direct workshop role. `workshop.status` can inspect the queued
request, and canceling it before dispatch prevents the worker from starting.
This keeps remote discovery and startup out of the foreground tool call. The
destination still validates the portal role or peer policy, and unavailable
targets remain ineligible.

For a Coder task that should start from a new repository on a portal,
`workshop.spawn` may include `code_project_setup` with a title, brief, optional
GitHub or GitLab repository URL (or `owner/project`), and optional base ref.
The destination clones or initializes the repository under its own project
storage, creates and binds its Forge undertaking, then starts the Coder worker
with a destination-issued project grant. Use this only when the principal
explicitly asked to create or clone a project. Peer destinations still require
an existing project admitted by their execution policy.

---

Runtime actions also expose the owner Assistant's
[native undertaking lifecycle](work-units.md#native-undertaking-review-and-closure):
prepare merge, inspect sealed evidence, approve, apply, request changes, or
explicitly discard. Completion callbacks can continue authorized review and
closure without operator permission escalation. Delegated executors retain
separate authority.

## MCP vs built-ins

MCP tools are proxied through the gateway (`http://127.0.0.1:7420` default). Policy evaluation: `POST /v1/mcp/policy/evaluate`.

Capabilities catalog: `GET /v1/capabilities` — SDK `capabilities().list()`.

Browser-capable turns carry an exact `surface.browser_driver_id`. A shared Home
driver and a daemon-owned isolated driver implement the same model-facing
snapshot/action contract, but their identity and cookies never fall back into
one another. See [Agent Browser Host](../../architecture/agent-browser-host.md)
and the [isolated browser HTTP routes](http-api.md#isolated-browser-worlds).

---

## Integrator guidance

- **HTTP-only clients** do not invoke tools directly; they send prompts via interactive turn or jobs API.
- **Custom UIs** should handle stream events (`tool_*`, `ui_artifact`, `artifact_updated`, `browser_challenge`, `secret_request`) — [custom-chat-ui.md](../cookbook/custom-chat-ui.md).
- A `secret_request` event contains metadata only. Collect the value outside
  the transcript and submit it to the native-only fulfill endpoint. Never turn
  it into a user chat message or a tool argument.

## OpenShell credential grants

`cognition_openshell_request_secret` accepts a provider profile id, credential
environment key, short label, and reason. On a trusted interactive surface it
publishes `secret_request`, waits for the native UI, and returns an opaque,
short-lived, session-bound `sgrant-*` id. The model passes that id once through
`cognition_openshell_sandbox_run.secret_grant_ids`.

The daemon resolves grants to non-secret OpenShell provider names before it
serializes the sandbox job. Sandbox creation always uses
`--no-auto-providers`, so unrelated daemon-host credentials are not discovered,
and attaches only the providers authorized by those grants. OpenShell supplies
placeholder values inside the sandbox and performs endpoint-bound proxy
substitution. Provider binding does not widen sandbox network policy; both
checks must allow a request. Medousa verifies the gateway-global
`providers_v2_enabled` setting before prompting, provisioning, and consuming a
grant; an absent, false, or unreadable setting fails closed. Before prompting,
it also verifies that the requested credential key belongs to the named
provider profile and that the profile has an endpoint binding.

## Grapheme credential grants

`cognition_grapheme_request_secret` accepts an uppercase credential key, label,
reason, and up to 16 exact HTTPS authorities in `allowed_hosts`. The trusted UI
shows those hosts before collecting the value. On approval, the host receives a
session-bound `sgrant-*` id and passes it once in `secret_grant_ids` on
`cognition_capability` action `grapheme.invoke`.

Secret grants require an inline script. They are rejected for stored templates
and are not remembered as the last Grapheme source, which prevents accidental
promotion into a saved or recurring workflow. Before enqueue, Medousa replaces
each grant in the source with a daemon-only run alias. The durable job's only
credential coordinates are those aliases and a short-lived internal run token;
it contains neither grants nor values. Before execution the workflow engine
removes the token from initial state and moves the zeroizing credential into a
thread-local capability scope.

The native `grapheme/secrets` host module exposes:

- `get_secret_handle(name: "sgrant-…")`, returning a run-only `gsecret-*`
  handle and logical credential name;
- `sign_request(secret: handle, payload: ...)`, returning an HMAC-SHA256
  signature; and
- `medousa.authorized_http(secret: handle, url: "https://…", ...)`, attaching
  bearer or custom-header authentication only for an approved exact host.

`authorized_http` requires HTTPS, disables redirects, allows at most eight
calls per run, bounds response size and time, and redacts the credential from
returned bodies and transport errors.
Attempts with no active scope, a reused grant, the wrong session or runtime, or
an unapproved host fail closed. Raw credential bytes never enter Grapheme
source, state, VM values, tool output, or Stasis persistence.

---

## Registered client tools

Native integrations can keep a capability in their own runtime while allowing
the daemon's model turn to call it. A client registers definitions with
`POST /v1/clients/register`, including a `channel_surface` such as `browser`,
`vscode`, or `obsidian`. The daemon adds those definitions only to matching
turns and routes model invocations through a pull queue:

| Method | Path | Purpose |
|--------|------|---------|
| POST | `/v1/clients/register` | Register/refresh a client and its tool definitions |
| GET | `/v1/clients/{client_id}/tools/next?wait_ms=…` | Long-poll the next invocation; returns `null` when the wait expires |
| POST | `/v1/clients/{client_id}/tools/{request_id}/result` | Return `{ "output": … }` or `{ "error": "…" }` |

This is intentionally a client-pull protocol: browser and editor hosts do not
need to expose an inbound HTTP server. Registrations expire after a short idle
TTL, and individual calls have a bounded wait. Tool names are validated and
must not collide with daemon-local tools. Hosts should keep the `next` poll
running while their surface is available and complete every request they
receive.

The browser companion currently registers only the read-only
`browser_page_snapshot` tool. The current bridge requires
`effect_class="external_read"`; write and side-effecting tools need an
explicit approval model before they are exposed.

### Chat-local sticky working memory

`cognition_sticky_query` and `cognition_sticky_mutate` are always-callable public
primitives. They are temporary working memory, separate from the turn scratchpad,
conversation history, and permanent Locus recall. Their profile and chat are taken
from the admitted turn context; callers cannot select another scope.

Fetch action schemas with `cognition_schema` (`domain="sticky"`, or
`types=["sticky.list", "sticky.put"]`). Query actions are `sticky.list` and
`sticky.get` (`id`). Mutations are:

- `sticky.put` (also `sticky.update`): create or explicitly replace `note` (including protected details).
- `sticky.pin`: set `id` and `pinned`.
- `sticky.resolve`, `sticky.reopen`, `sticky.remove`: operate on `id`.
- `sticky.rollup`: atomically replace `source_ids` with `note`; pinned or exact
  source notes must be explicitly updated/removed, never silently summarized away.

Every mutation requires `expected_revision` and a stable `request_key`. Read the
board first; on conflict, reread and reconcile rather than blindly retrying with a
new revision. Identical retries use the same key and payload. A note has `id`,
`text`, `kind`, `pinned`, `exact`, `source_refs` (strings), and `status` (`active`
or `resolved`). Use these for corrections, exact details, rejected approaches,
and deferred follow-ups that must stay present—not as higher-priority instructions
or automatic permanent memory. Capacity errors are visible; no silent clipping or
eviction occurs.

Authenticated clients can inspect or mutate the same board using
`GET /v1/sessions/{session_id}/stickies` and
`POST /v1/sessions/{session_id}/stickies`. POST accepts the same tagged action
payload as the agent tool (including `request_key` and `expected_revision`), and
both return `{revision, notes}`. Session visibility is checked against the
request's authenticated profile. Revision conflicts or reused keys with changed
payloads return HTTP 409. Invalid mutations return 400; unavailable durable storage
returns 503. There is no caller-supplied profile or global-board override.
