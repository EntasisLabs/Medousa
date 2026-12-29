# Coding engine integration

`medousa-code` is Medousa's language-provider boundary. Home's editor uses a
transparent project-language channel, while HTTP agent operations use pooled
project-language sessions. Both run on the workshop. Home and agents reach them
through the daemon, so repository paths and Forge working copies always resolve
on the workshop machine.

## Daemon routes

`POST /v1/sessions/workspace-shell` opens an interactive human project shell.
It is native-only and requires `AdminExecute` on the selected workshop. The
request has `work_id`, optional `cwd`, and optional `cols`/`rows` (80/24 default);
lease, attempt, and task `argv` fields are rejected. The workshop admits the
current project folder and repository identity, including canonical containment
of a requested subdirectory, without adopting its branch/HEAD/index as a Forge
execution baseline. Closed projects cannot admit new shells.

These sessions report `root_kind: "workspace"` and `workspace_context` with
`cwd`, `current_branch` (null for detached HEAD), and `attached_branch` (null for
isolated projects). `GET /v1/sessions/shell` refreshes this context for workspace
sessions; a failed refresh returns `workspace_context_error` without terminating
an existing PTY. The response is folder context, not verification evidence.
Shell-session list entries also report `exited` and `exit_code` (nullable until
known). An exited PTY can remain in scrollback storage until retention reaps it;
clients should not treat its presence in the list as proof that its shell is alive.

Tracked task/agent sessions retain their existing `/v1/sessions/shell` path and
attachment validation. The session sidecar API revision is 8; older daemons or
sidecars do not downgrade this request into a tracked attempt.

SSH terminals use a separate sidecar-only `POST /v1/sessions/ssh` launch route.
The daemon validates the saved target and owner access through `/v1/ssh/terminal`,
then supplies the pinned SSH command. The sidecar accepts only the `ssh` program
and terminal dimensions, derives its cwd from `--ssh-root`, and reports
`root_kind: "ssh"` without a Forge work ID. Requests cannot supply cwd, work IDs,
or lease fields. This directory is not added to the generic shell allowlist.
Existing shell WebSocket and signal routes still attach to the resulting PTY.
Sidecar health includes `ssh_root`; the daemon rejects mismatched state roots or
older sidecars. Rebuild/update both the daemon and Shell session host together.

### Turn-owned Coder PTYs (sidecar revision 8)

Use `cognition_shell_session_interrupt` only with a terminal `session_id`.
A background command returns a `proc_` handle instead. Check it with
`cognition_process_status` and let the completion wake resume the conversation.
Sending a PID or a process handle to a terminal tool is rejected locally.

For an interrupt on a missing terminal, the daemon's 404 error includes
`details.session_id`, `details.signal: "interrupt"` and `details.signal_sent: false`.
This confirms only that this request sent no signal. A missing terminal
does not prove process exit. A lost response leaves the outcome unknown.

Interactive Coder and native worker turns reuse their shell during the turn.
Ctrl-C remains an interrupt, not destruction. At normal finish, cancellation,
or error the turn releases its **OS-backed owner lease** and requests
`POST /v1/sessions/shell/{id}/signal` with `{"signal":"destroy"}`. A successful
reply includes `terminated: true`. The last 256 confirmed-destroy IDs are retained
for idempotent replies. An unknown ID (including after host replacement or receipt
eviction) is **unconfirmed**, not proof that an old OS process exited. The host confirms both child wait completion and PTY reader completion before
removing the session. Unconfirmed termination returns an error, keeps the host
record and admission slot, and is retried. The caller forgets its ID only on
confirmation; its total cleanup observation window is five seconds. Cleanup
continues in the host even if that observation times out or the caller disappears.

The native turn alone holds an exclusive file lock on a private, random,
zero-byte file in the daemon's temporary directory. The session host opens the
same inode **before creating an owned PTY**, and checks lock availability every
250 ms. An unavailable lock means a live owner, regardless of output, idleness,
network silence, or Forge lease expiry. Acquiring the lock proves the original
holder released it (normal release, task Drop, unwind, or OS process exit).
An I/O error is unknown, not proof of loss. Owner supervision is independent of
the create request future, covering cancellation between spawning and returning
the ID. After confirmed loss, failed destruction is retried after one second
(each confirmation attempt waits up to two seconds, after a 100 ms Unix HUP
grace period). There is no inactivity timer or process-table/PID sweep.

Human workspace/SSH terminals and independently tracked task/background-job
sessions do not receive this turn-owner field. Merely sharing a Forge work ID
never makes a terminal owned by a Coder turn. A job intended to survive the turn
must use the independent task/job lifecycle, not `&` inside a turn shell. There
is no implicit transfer of a turn PTY to a later turn.

**Retained host bounds:** at most 64 admitted or still-retained sessions per
host, including in-flight creation and unconfirmed cleanup. Capacity exhaustion
rejects creation; it never evicts a human terminal or another turn. Each session
has one waiter and one PTY reader (at most 128 such threads), up to 2 MiB / 4,096
chunks of replay history, and 256 broadcast chunks (reader chunks are at most
8 KiB). Thus replay payload is at most 128 MiB and broadcast payload at most
128 MiB, plus bounded entry, stack, PTY, and task overhead—not an RSS promise.
Confirmed destruction closes writer/master descriptors and clears history even
if an attachment still holds the session. That attachment retains its admission
slot until its Arc and owner supervisor are released (the waiter and reader also
hold that slot until their threads finish), preventing churn from bypassing the
session cap. Confirmed-destroy receipts retain at most 256 UUIDs.
Host `/health.resources` reports registered/reserved sessions, unfinished
waiters/readers and replay bytes; these are lifecycle counters, not RSS or OS
thread measurements. HTTP/WebSocket client buffers and child process memory
are outside these payload bounds.

**Limits:** the lease requires a co-located daemon/host with the same local
temporary filesystem and working file-lock semantics. Files are not inherited
across exec on Unix. A crash before any host has accepted the lease can leave a
zero-byte temporary file; no directory sweep is added to guess its ownership.
On Unix, destruction first hangs up the owned shell so it can forward HUP to
its job-control jobs, then escalates against the owned shell/foreground process
groups while their session identity matches. A reaped shell PID is never
intentionally revisited. This is not general process-tree containment: `setsid`,
explicitly disowned/HUP-ignoring descendants, or uninterruptible kernel waits
can escape or prevent confirmation. Such failures retain a bounded slot and
retry; the host never claims success just because a signal was sent. Windows
uses the existing portable PTY killer; full descendant containment there is not
established by these Unix process tests. A session-host crash loses its
in-memory inventory; this change does not persist/reconstruct terminal ownership
or kill arbitrary old PIDs on restart. OCI one-shot execution and the separate
sandboxed assistant-terminal backend are unchanged.

The regression suite (`cargo test -p medousa-session --lib`) creates only its
own isolated sessions. It checks normal finish (including a background child),
Ctrl-C/reuse, cancellation with a foreground child, task abort, error/retry,
owner subprocess crash, independent human/other-turn/job survival, and resource
counters returning to baseline. The ignored crash-helper test is invoked by
the crash regression in a separate OS process; it is not skipped coverage.

`GET /v1/coding-engine` and `GET /v1/shell-sessions` report `available` and
`starting`. When `starting: true`, the managed process is alive but has not
answered a compatible health probe yet. Poll the same endpoint; the daemon
preserves the process across observation windows. Execution routes wait for
readiness. A missing binary, incompatible service, or process exit reports
`available: false, starting: false`; sidecar stderr is retained in daemon logs.

The daemon exposes `/v1/code/lsp` as a WebSocket and proxies the following HTTP
routes:

- `GET /v1/code/capabilities`
- `GET /v1/code/diagnostics` and `/v1/code/workspace-diagnostics`
- `GET /v1/code/symbols` and `/v1/code/workspace-symbols`
- `GET /v1/code/conventions`
- `GET /v1/code/language-root`
- `GET /v1/code/language-sessions`
- `GET /v1/code/language-matrix`
- `GET /v1/code/hover` and `/v1/code/definition`
- `POST /v1/code/request`

Every route accepts a Forge `work_id`. Execution-scoped callers may also send
`attempt_id`; when present, the daemon resolves that exact attempt and rejects
unknown or mismatched ids instead of falling back to another active attempt.
Without `attempt_id`, the existing user-facing undertaking projection remains
the default. The daemon replaces these identifiers with an internal
`workspace_root`; clients must not send workshop paths as authority.

The daemon passes its Forge store path to `medousa-code`. The coding engine
checks roots outside its static allowlist against the exact Forge work and,
when supplied, attempt before using them. Its health API revision is `2`; the
daemon rejects older or differently configured sidecars. Rebuild and install
the daemon and `medousa-code` together when changing this contract.

`POST /v1/code/request` accepts the whitelisted actions `references`, `rename`,
`format`, `code_actions`, and `organize_imports`. Results remain native LSP
values so the caller can preserve provider-specific detail. Home checks the
initialize capabilities before revealing an action.


## Project and language roots

The daemon resolves `work_id` to the canonical governed working copy; that is
the outer authority boundary. For a document-aware request, `medousa-code`
decodes and canonicalizes the file URI, rejects other schemes, encoded path
separators, symlink escapes, and paths outside that working copy, then walks
upward only as far as the project root. The closest registered marker — such as
`Cargo.toml`, `package.json`, `svelte.config.js`, `go.mod`, or `pyproject.toml`
— becomes the language-server root. No marker above the Forge working copy can
participate.

`GET /v1/code/language-root?work_id=…&uri=…&language=…` reports that resolved
root as a file URI and project-relative path. Home uses it as the LSP `rootUri`
and pooling identity, while the daemon independently forwards the active
document and authoritative project root to the coding engine. The coding engine
revalidates both and rewrites initialize root fields before launching the server
in that directory. Nested monorepo packages therefore get distinct sessions;
files under the same language root reuse one Home client. Home requires the
language-root discovery contract. Missing, failed, or invalid discovery leaves
language assistance unavailable; Home never substitutes the project root.

Home's client identity also includes the workshop, execution transport, and
governed environment projection (working-copy path, generation, branch, and
baseline). A workshop visit generation prevents earlier requests from becoming
current again after leaving and returning. Delayed root discovery and
initialization are checked against their original workshop before a client can
be used. These client checks do not grant execution authority; the daemon still
validates the project boundary and current environment.

All editor languages, including Grapheme, use `/v1/code/lsp`. Home does not
switch to the daemon's Grapheme endpoint when the coding engine is unavailable,
incompatible, or fails to initialize. The engine's failure reason is retained.
An announced `grapheme-lsp` identity is rejected for a different requested
language. Optional server identity is retained for diagnosis; servers that omit
`serverInfo` remain supported through the explicit engine route and registry.

## Session lifecycle and configuration

Every editor and agent language process has a bounded workshop-side lifecycle
record with its project root, resolved language root, phase, recent work-done
progress, LSP messages, and captured process stderr. Home reads the matching
history through
`GET /v1/code/language-sessions?work_id=…&uri=…&language=…`; the daemon again
derives the project path from `work_id`, and the coding engine revalidates the
document before selecting records. Logs are memory-bounded diagnostic history,
not an unbounded project file.

The editor WebSocket terminates when the underlying language server exits or
its protocol stream fails. Home removes the dead client and its editor markers,
keeps the source buffer editable, and retries the same service at 250 ms, 750 ms,
and 1.5 seconds. Missing tools and unsupported discovery contracts fail without
reconnect loops. The editor status reports the failure reason and provides
**Restart**, **Logs**, and **Repair** actions. Manual restart replaces only the
matching project/language-root client;
it does not close the project or another nested package's server.

On the editor channel the coding engine rewrites `initialize` to advertise
workspace configuration, workspace folders, and work-done progress, then
answers those common server-to-client requests itself, supplies bounded
first-party settings, and sends `workspace/didChangeConfiguration` after
initialization. This keeps servers that require configuration functional even
though the embedded CodeMirror LSP client does not implement arbitrary server
requests. Project/user settings are added later through the versioned
contribution contract.

## Language matrix

`GET /v1/code/language-matrix` returns every registered workshop language with
its command, file extensions, root markers, optional package id, and a
`binary_available` / `usable` probe against `{dataDir}/bin` and `PATH`. Home
uses this before treating a language as supported and for **Repair language
support**, which installs `coding-engine` plus the row's exact `package_id`
when one exists. Registry membership alone never means the language is usable.
Missing or malformed matrix responses leave language assistance unavailable;
Home does not infer usability or attempt a connection without the registry row.

## Workspace diagnostics

`GET /v1/code/workspace-diagnostics?work_id=…` returns the latest diagnostics
known to every active editor and agent language session for that governed
working copy. The response includes `scope: "active_sessions"`, the contributing
language ids, and documents with their URI, language, optional version, and
complete LSP diagnostic payload. An empty aggregate request does not start a
placeholder language server.

Supplying `language=…` may initialize that language's pooled agent session for
explicit API callers. Home requires the aggregate `active_sessions` contract;
it reports unsupported or failed diagnostics instead of starting per-language
sessions as a compatibility fallback. Home's Problems panel groups the result
by project file,
filters by severity or text, and can open an unopened diagnostic target. It
refreshes while visible and reconciles when resumable
`GET /v1/forge/items/{work_id}/project-events` reports source changes. Home
subscribes with `?since=` replay, updates every open buffer (dirty drafts keep
compare/rebase), recovers rename/delete, and notifies the language server via
`workspace/didChangeWatchedFiles`.

## Safe edits

Language servers propose edits; Forge performs them. Home normalizes the full
LSP `WorkspaceEdit` — ordered text edits plus create, rename, and delete
resource operations — and shows the complete before/after refactor before the
user applies it. Application uses
`PUT /v1/forge/items/{work_id}/source/workspace-edit` with the active lease and
an explicit digest-or-absence precondition for every touched path. The daemon
validates the whole operation sequence before mutation, applies it in order,
and restores every original path if an I/O or response failure occurs.

Native Coder uses the same authority boundary. Its discoverable semantic-action
surface derives an exact-attempt document URI, previews a complete LSP rename
as a stable change-set object, and excludes source bodies from the model-facing
projection. Applying that runtime-issued id sends the normalized operation list
through the same Forge workspace-edit endpoint. The runtime treats an in-flight
or uncertain application as non-replayable; it must reconcile and preview again
rather than repeat a possibly completed side effect.

Home requires the Forge workspace-edit contract for language refactors. If the
connected daemon does not expose it, the proposal remains unapplied with a
daemon-upgrade message. Home never substitutes source-batch writes or splits an
atomic refactor across separate create/rename/delete endpoints. Pending language
actions also retain their document and workspace context before editing buffers.

## Language dogfood pack

Home grammar and workshop language servers stay paired for the first-party
dogfood languages:

| Editor language | Grammar | Workshop server | Package |
|---|---|---|---|
| TypeScript / TSX | CodeMirror JS with `typescript` / `jsx` | `typescript-language-server` | `langservers` |
| JavaScript / JSX | CodeMirror JS with optional `jsx` | `typescript-language-server` | `langservers` |
| Svelte | `codemirror-lang-svelte` | `svelteserver` | `langservers` |
| Python | CodeMirror Python | `pyright-langserver` | `langservers` |

Every other registered LSP language also has an editor grammar (official
CodeMirror packs for Go/C++/Java/PHP, legacy stream modes for C#/Kotlin/Ruby/
Lua/Swift). Those servers still resolve from `{dataDir}/bin` or `PATH`; they do
not yet ship as Medousa package ids, so Repair explains the missing binary
instead of installing an unrelated pack.

C# prefers `csharp-ls` when it is on `PATH`, otherwise OmniSharp (`-lsp -z`).
Either way the orchestrator attaches the nearest `.sln` / `.slnx` / `.csproj` in
the language root so library files load as project members instead of
single-file “program” analysis.

`.svelte` files resolve a language root from `svelte.config.*` or the nearest
`package.json` inside the governed worktree. Editor **Repair language support**
installs `coding-engine` plus the language's package (`langservers` for this
dogfood set) on a co-located workshop. Remote Home still opens Settings →
Packages on the connected workshop instead of installing client-side binaries.

## Degradation

If `medousa-code` or a language server is unavailable, plain editing continues.
Home shows starting, progress, reconnecting, and failed states rather than
leaving a dead smart-editing client attached. Recent language output remains
available from the editor menu for crash diagnosis.
Co-located Home can install the optional `coding-engine` and `langservers`
packages. Remote Home never installs binaries on the client while implying
that it repaired the workshop.

Code preserves diagnostic source, code, range, related information, and version
through the CodeMirror adapter. Publications with a mismatched version or an
unsynchronized buffer are ignored. Editing clears existing markers; unversioned
publications are accepted for a synchronized buffer until its next edit.
Workspace Problems describe active-session coverage, not a repository-wide
verification result.

Forge source search accepts 1–200 Unicode characters. One-character queries are
capped at 50 matching lines per page; other queries retain the 500-line maximum.
Include/exclude pathspecs intersect changed-file scope rather than broadening it.
Replacement retains its reviewed digest preconditions and atomic application.
