# Plain folders API (F0)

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
`AdminRuntime`. There are no per-member folder ACLs.

| Method and path | Operation ID | Capability | Success |
| --- | --- | --- | --- |
| `GET /v1/folders` | `folders.get` | `ContentRead` | `200` — `{roots: FolderRoot[]}` |
| `POST /v1/folders` | `folders.post` | `AdminRuntime` | `200` — `FolderRoot` |
| `DELETE /v1/folders/{id}` | `folders.by_id.delete` | `AdminRuntime` | `204` — no body; files untouched |
| `GET /v1/folders/browse` | `folders.browse.get` | `AdminRuntime` | `200` — `{path, parent, entries, truncated}` |
| `GET /v1/folders/{id}/tree` | `folders.by_id.tree.get` | `ContentRead` | `200` — `{entries, truncated}` |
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

File operation paths and rename destinations are relative to the registered
root, not to the client or to the working directory. Encode query parameter
values separately from the URL path. Paths may not escape the registered root.

## Read, write, move and trash

- **Read:** pass `path` in the query. A text response contains `content`,
  `digest`, `encoding` (`utf-8` or `utf-8-bom`), `line_ending` (`lf`, `crlf`,
  `cr`, `mixed`, or `none`), and `readonly`. Binary and oversized files return
  `{binary: true}` or `{too_large: true}`, without content.
- **Save:** send `{path, content, expected_digest}`. Use the digest from the
  last read or successful save (`sha256:` followed by lowercase hex, computed
  from the raw bytes, including any BOM). A stale save or trash request returns
  `409 conflict` with `details.current_digest` in its error envelope. Keep the unsaved buffer and reconcile with a fresh read;
  do not retry by substituting the reported digest. The daemon checks the disk
  digest before replacement. An atomic rename is not a filesystem-wide
  compare-and-swap: an independent writer can still race the check and rename.
  For existing files, the daemon preserves the BOM, if present, and normalizes
  submitted line endings to the existing style if that style is uniform.
  When the existing style is `mixed` or `none`, it leaves the submitted line
  separators as sent. Text must be UTF-8 without NUL bytes. The file limit is
  8 MiB, measured on disk for reads and after encoding (including any BOM)
  for writes. Incompatible writes return `415 invalid_parameter`; oversized
  writes return `413`.
- **Create:** send `{path, kind, content?}` with `kind` equal to `file` or
  `directory`. **Move:** send `{path, destination}`; the response `path` is the
  destination. Create and move are create-only at the destination (`409` if
  it exists).
- **Trash:** pass `path` and `expected_digest` in the query. This operates on
  regular files only and moves them to the daemon machine’s OS trash. Restore
  through that OS, not through this API. When OS trash is unsupported, the
  daemon returns `501 unavailable_feature`; it never falls back to hard
  deletion.

## Not part of F0

Open File is deferred. Before F1 offers standalone Open File, it needs an
explicit single-file grant that cannot list, read or mutate siblings. Hiding
an ordinary parent-folder grant from Recents does not meet that requirement.
F0 does not expose search, change streams, folder-keyed language features, or
native editor UI.
