# Plain folders API

Plain folders are registered directories on the **workshop daemon’s** machine.
File writes go directly to that directory, not to a Forge worktree. The registry
is separate from vault roots: registering a folder does not index it as notes
or start an undertaking. Remote clients browse and edit the daemon’s files;
local file pickers are meaningful only when the client and daemon are co-located.

## Routes and permissions

Send a bearer credential as described in [HTTP API authentication](http-api.md#authentication).
Capabilities follow the notes policy. Portal reads require `ContentRead`;
portal file mutations require `ContentWrite`. Registering and forgetting roots
and browsing unregistered directories are administration operations requiring
`AdminRuntime`. Like notes, these routes are native-only. There are no
per-member folder ACLs. In Shared mode a paired writer must have an authenticated
profile binding; the local app uses the active workshop profile. A personal-mode
unbound Portal operator uses the workshop identity, not a caller-supplied author.

The daemon records file mutations in a folder-specific journal in its protected
data directory. It retains the latest 128 attempts: profile, folder ID,
operation, paths, time and outcome, but no file content. It does not stamp
source files, index notes, or create Forge work. If the journal cannot record
an attempt, the operation does not start. A pending or unconfirmed entry is
not proof of success or rollback. Re-read before retrying after a server error;
filesystem publication and journal confirmation are not one transaction.

| Method and path | Operation ID | Capability | Success |
| --- | --- | --- | --- |
| `GET /v1/folders` | `folders.get` | `ContentRead` | `200` — `{roots: FolderRoot[]}` |
| `POST /v1/folders` | `folders.post` | `AdminRuntime` | `200` — `FolderRoot` |
| `DELETE /v1/folders/{id}` | `folders.by_id.delete` | `AdminRuntime` | `204` — no body; files untouched |
| `GET /v1/folders/browse` | `folders.browse.get` | `AdminRuntime` | `200` — `{path, parent, entries, truncated}` |
| `GET /v1/folders/{id}/tree` | `folders.by_id.tree.get` | `ContentRead` | `200` — `{entries, truncated}` |
| `GET /v1/folders/{id}/index` | `folders.by_id.index.get` | `ContentRead` | `200` — Quick Open paths |
| `GET /v1/folders/{id}/search` | `folders.by_id.search.get` | `ContentRead` | `200` — matching lines |
| `GET /v1/folders/{id}/stream` | `folders.by_id.stream.get` | `ContentRead` | `200` — SSE folder change batches |
| `GET /v1/folders/{id}/file` | `folders.by_id.file.get` | `ContentRead` | `200` — text or a refusal marker |
| `PUT /v1/folders/{id}/file` | `folders.by_id.file.put` | `ContentWrite` | `200` — `{digest}` |
| `POST /v1/folders/{id}/file` | `folders.by_id.file.post` | `ContentWrite` | `201` — `{path}` |
| `PATCH /v1/folders/{id}/file` | `folders.by_id.file.patch` | `ContentWrite` | `200` — `{path}` |
| `DELETE /v1/folders/{id}/file` | `folders.by_id.file.delete` | `ContentWrite` | `204` — no body |

## Roots and listings

Register with `{path, label?}`. `FolderRoot` contains `id`, `path`, `label`,
and `git`. Registration is by canonical directory path. `browse` takes the
optional `path` query parameter, defaulting to the daemon user’s home.
`tree` takes a root-relative `path` and `depth` (default `1`). Listing entries
contain `path`, `name`, `kind` (`file`, `directory`, `symlink`, or `other`),
nullable `size` (bytes), nullable `modified` (RFC 3339), and `ignored`. `parent`
in browse is a path or `null`; `truncated` means the listing is incomplete.
Depth is 1–4, and a request inspects at most 1,000 directory entries. Tree
marks entries using bounded, best-effort `.gitignore` files within the
registered root; it does not hide ignored entries or use global Git rules.

File operation paths and rename destinations are relative to the registered
root, not to the client or to the working directory. Encode query parameter
values separately from the URL path. File operations do not follow symlinks
or operate on hard-linked or special files. Protected daemon/workshop storage
and Forge worktrees are not accessible through an ancestor grant. If a
registered directory is replaced, it must be explicitly registered again.

## Read, write, move and trash

- **Read:** pass `path` in the query. A text response contains `content`,
  `digest`, `encoding` (`utf-8` or `utf-8-bom`), `line_ending` (`lf`, `crlf`,
  `cr`, `mixed`, or `none`), and `readonly`. Binary and oversized files return
  `{binary: true}` or `{too_large: true}`, without content.
- **Save:** send `{path, content, expected_digest}`. Use the digest from the
  last read or successful save (`sha256:` followed by lowercase hex, computed
  from the raw bytes, including any BOM). A mismatched digest on a readable,
  size-bounded file returns `409 conflict` with `details.current_digest`.
  Keep the unsaved buffer and reconcile with a fresh read;
  do not retry by substituting the reported digest. The daemon checks the disk
  digest before replacement. An atomic rename is not a filesystem-wide
  compare-and-swap: an independent writer can still race the check and rename.
  For existing files, the daemon preserves the BOM, if present, and normalizes
  submitted line endings to the existing style if that style is uniform.
  When the existing style is `mixed` or `none`, it leaves the submitted line
  separators as sent. Text must be UTF-8 without NUL bytes. The file limit is
  8 MiB, measured on disk for reads and after encoding (including any BOM)
  for writes. Incompatible writes return `415 invalid_parameter`; oversized
  writes return `413`. A byte-identical save does not replace the file. On
  Unix, replacement preserves ordinary permission bits and refuses to change
  ownership or group; it does not copy special permission bits, extended
  attributes, ACLs, or timestamps.
- **Create:** send `{path, kind, content?}` with `kind` equal to `file` or
  `directory`. **Move:** send `{path, destination}`; the response `path` is the
  destination. Files and folders can be moved, except a folder that holds protected
  storage or a Forge worktree. Create and move are create-only
  at the destination (`409` if it exists).
- **Trash:** pass `path`, and optionally `expected_digest`, in the query. With a
  digest, a file that changed on disk is refused with `409`. Folders and binary
  files have no digest to send. It uses the daemon’s
  recoverable OS trash (`trash` on macOS or `gio trash` on Linux). Restore
  through the OS, not through this API. If the backend is absent, unsupported
  or cannot confirm completion, the daemon returns `501 unavailable_feature`;
  it never falls back to hard deletion. Re-read after an ambiguous failure.

## Not part of F0

Open File is deferred. Before F1 offers standalone Open File, it needs an
explicit single-file grant that cannot list, read or mutate siblings. Hiding
an ordinary parent-folder grant from Recents does not meet that requirement.
F0 does not expose search, change streams, folder-keyed language features, or
native editor UI.

### Live disk changes

Connect to `GET /v1/folders/{id}/stream` with `Accept: text/event-stream`.
Each `data:` frame contains `{ reset, changes }`. Entries have a root-relative
`path`, a `kind` (`changed`, `created`, `removed`, or `renamed`), optional `from`
for paired renames and an optional SHA-256 digest of the current file bytes.
Rename pairing depends on the OS; clients must also handle remove/create.
The stream includes writes made by Medousa as well as external writers.
Re-read advertised paths instead of reconstructing file state from events.
Every stream opens with a `reset`, which covers changes made while a client was
reconnecting. On `reset`, reconcile open files with the authoritative GET.
Changes inside ignored directories, such as build output, are not reported.
Streams expire after five minutes and there are 32 daemon-wide slots;
retry with backoff when slots are busy. There is no replay cursor.

### Finding files and text

`index` returns `{paths, truncated}` and is separate from the lazy tree.
It excludes ignored paths and returns at most 200,000 paths per folder.
`search?q=…` scans the folder independently of that index, defaulting to
case-insensitive literal matches. Optional `glob`, `case=true`, and
`regex=true` narrow the search. Results contain a relative `path`, one-based
`line` and Unicode scalar `column`, and a bounded `preview` per matching line.
Search returns at most 500 rows; both endpoints report when traversal is limited.
Neither follows symlinks or reads protected storage. Scans have independent
visit, duration, and payload/byte budgets.

### Language intelligence

Native clients with the existing Code execution permission can use `folder_id`
and root-relative `path` instead of a Forge `work_id`, attempt, or file URI on
`/v1/code/hover`, `/v1/code/definition`, `/v1/code/diagnostics`,
`/v1/code/symbols`, and `/v1/code/lsp`. The daemon chooses the root and URI;
folder sessions are separate from Forge sessions, and the socket is scoped to
its authorized document. Language servers are optional workshop packages.
Native toolbar queries additionally use `POST /v1/code/request` with
`folder_id`, relative `path`, `action` (`hover`, `definition`, `symbols`, or
`diagnostics`), zero-based `line` and UTF-16 `character`, and `text` (up to 512
KiB). Drafts use one warm language server per folder, separate from agent
sessions. While it is still loading the project, the request returns `503`;
try again in a moment. These requests require the existing native Code and content-read
permissions. The current editor buffer, including unsaved text, is opened only
in memory in a private editor session; the query does not save it. Definition
responses identify authorized targets by relative `path` and zero-based `line`.

A Chat folder-file reference is different: it carries only the folder ID and
relative path. At send time the daemon resolves a bounded excerpt of saved bytes
under the sender’s content-read permission. The reference never includes editor
drafts or grants generic Code RPC or agent write access.
