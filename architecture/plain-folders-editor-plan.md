# Plain folders — a text editor without an undertaking

> **Status:** F0–F5 implemented in native (2026-12-03). **Open File…** waits for a
> single-file grant; F6 (Home) is not started
> **Audience:** Engine + native/Home clients
> **Related:** [code-surface-bridge-plan.md](code-surface-bridge-plan.md),
> [v0.7.0-forge-plan.md](v0.7.0-forge-plan.md),
> [vault-editing-and-structured-notes-plan.md](vault-editing-and-structured-notes-plan.md),
> [scripts-workbench-plan.md](scripts-workbench-plan.md)

---

## Why this doc exists

Someone who wants to fix a config file, skim a repository or write a script
expects the VS Code motion: **Open Folder → click a file → type → ⌘S**, and the
file on disk changes. Medousa can't do that today without starting governed
work:

| What the person wants | What the Code surface does now |
|-----------------------|--------------------------------|
| Open any folder | Lists Forge undertakings only (`GET /v1/forge/items`) |
| Open one file | No path; every buffer is keyed `(work_id, path)` |
| Save to the real file | Needs a human attempt and lease (`POST …/attempts`), then writes the **governed worktree on its own branch**; the folder changes only after Review |
| Hover / definition / diagnostics | `/v1/code/*` takes `work_id` |
| Search, tasks, changes | Forge workbench routes, keyed by `work_id` |

That governance is right for agent work and wrong for "let me edit this file".
The vault API is the nearest plain-file path, but it is shaped for notes: it
indexes Markdown and known text files, journals note writes, and carries
note semantics (backlinks, tags, structured views).

The editor itself is not the problem. `rndr_ui::editing::EditorSurface`,
`SourceDocuments` history, tabs, workspace splits and the command palette already
feel like an IDE. What is missing is a daemon-owned **plain folder** that
these pieces can open without an undertaking.

---

## Decided mental model

| Thing | Purpose | Writes land |
|-------|---------|-------------|
| **Folder** (new) | Edit files where they are, like any text editor | Directly in the folder on the workshop's disk |
| **Undertaking** (unchanged) | Governed work: worktree, branch, leases, Review, evidence | In the governed worktree; the folder changes after Review |
| **Library** (unchanged) | Notes, links, structured views | Vault roots, journaled |

A folder never becomes an undertaking by itself. **Start undertaking here**
(git folders only) is an explicit step that registers a Forge item over the same
repository and switches that tab's origin. Nothing silently forks an edit into a
worktree.

### Product rules (from AGENTS.md)

- **The daemon owns the disk.** A folder is a path on the *workshop daemon's*
  machine. A remote workshop edits that machine's files; Home and native are
  windows into it, never upload pipelines.
- **Native pickers only when co-located.** System Open/Save dialogs (`rfd`) appear
  only when `workshop.kind == "local"`. A remote workshop gets a daemon-side
  folder browser.
- **Product name is Medousa.** Copy says "Open Folder…", not engine nouns.

---

## Engine: the folders API

A new `/v1/folders` namespace, served by the daemon, admitted through the
existing bounded IO service (no blocking fs from async handlers). Integrator
docs go in `docs/engine/folders.md`, operations are added to the SDK contract,
and `scripts/verify-docs.sh` covers the new routes.

### Roots

Folders have **their own registry**, separate from vault roots, so the vault
indexer, backlinks and note semantics can never see a folder. It persists next
to the vault roots in product config. Only the path-fencing code (canonicalize,
reject escapes and symlinks out of the root) is shared with vault and Forge.

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/folders` | Registered folders, most recently opened first |
| POST | `/v1/folders` | Register `{ path, label? }` → `{ id, path, label, git: bool }`; idempotent per canonical path |
| DELETE | `/v1/folders/{id}` | Forget a folder (files untouched) |
| GET | `/v1/folders/browse?path=` | Directory entries on the daemon's disk, for remote pickers; starts at the user's home |

Registration canonicalizes the path, rejects files, devices and the data dir,
and records whether it is inside a git work tree (reusing
`/v1/forge/repositories/inspect` logic).

### Files

All paths are root-relative. Every route canonicalizes and rejects absolute
paths, `..` escapes and symlinks that leave the root, the same way Forge
task roots are checked.

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/folders/{id}/tree?path=&depth=1` | Lazy listing: name, kind, size, modified; `.gitignore`-aware with an `ignored` flag instead of hiding; capped entries per call |
| GET | `/v1/folders/{id}/file?path=` | `{ content, digest, encoding, line_ending, readonly }`; binary or oversize (> 8 MiB) returns `{ binary: true }` or `{ too_large: true }` without content |
| PUT | `/v1/folders/{id}/file` | `{ path, content, expected_digest }` → new digest; atomic temp-file + rename; `409` with the disk digest when someone else wrote first; preserves the line ending and encoding |
| POST | `/v1/folders/{id}/file` | Create a file or directory (create-only) |
| PATCH | `/v1/folders/{id}/file` | Rename or move inside the root (destination create-only) |
| DELETE | `/v1/folders/{id}/file?path=&expected_digest=` | Move to the **OS trash** on the daemon's machine (Finder Trash, Windows Recycle Bin, freedesktop trash), restorable with the OS's own tools; `501` with a clear message where the platform has none, never a hard delete |
| GET | `/v1/folders/{id}/search?q=&glob=&case=&regex=` | Find in files (ripgrep-style, respects ignores), bounded results |
| GET | `/v1/folders/{id}/stream` | **SSE**: debounced changes made outside Medousa (`changed`, `created`, `removed`, `renamed`) with new digests |

Writes are **digest-fenced, not lease-fenced**. A plain folder has no
attempts or branches; the only guarantee is "don't overwrite what you haven't
seen". External editors stay first-class: the stream tells clients when a file
they hold changed.

### Language features

`/v1/code/*` and the `/v1/code/lsp` socket resolve a language root from
`work_id`. They gain an alternative `folder_id` that resolves the root the same
way within the registered folder. Sessions are keyed by `(folder_id, language
root)` and idle out like today's. No new language machinery.

### Terminal

Opening a shell "here" passes the folder's absolute path as the cwd to the
existing terminal session API. No new terminal route.

### Permissions

Folders use **the same permissions as notes**, route for route, so a paired
device or Shared-mode member can do with folders exactly what it can do with the
Library:

| Folder routes | Route group | Capability | Notes equivalent |
|---------------|-------------|------------|------------------|
| `GET /folders`, `tree`, `file` GET, `search`, `stream` | Portal | `ContentRead` | `vault_read_policy` |
| `file` PUT/POST/PATCH/DELETE | Portal | `ContentWrite` | `vault_write_policy` |
| `POST /folders`, `DELETE /folders/{id}`, `browse` | Administration | `AdminRuntime` | `vault_admin_policy` (roots) |

Registering a folder and browsing the daemon's disk stay admin-only, as adding
a vault root does today. Shared mode attributes writes to the acting profile, the
same way it stamps note edits. There are no per-member folder ACLs, matching
Shared mode's "attribution, not vault scoping" rule.

### Limits

- Per-request caps on listing size, file size, search results and stream fan-out.
- The data dir, other workshops' storage and Forge worktrees are refused as
  folder roots.

---

## Native client (Code surface)

### Origins

The Code surface's key widens from `(work_id, path)` to `(Origin, path)`:

```text
Origin::Undertaking(work_id)   // today's behaviour, unchanged
Origin::Folder(folder_id)      // plain folder
Origin::File(folder_id)        // a single file opened alone (an implicit
                               // folder rooted at its parent, hidden from
                               // the folder list)
```

`SourceDocuments`, editor views, tabs and workspace items carry the origin.
Commands dispatch on it: undertakings keep Forge routes and leases, folders use
`/v1/folders`. The lease heartbeat, Begin/Resume and Review actions only exist for
undertakings.

### Landing

The Code landing page leads with what a text editor leads with:

- **Open Folder…**, **Open File…**, **New File**
- **Recent**: folders and files, then undertakings below their own heading
- Co-located workshop: system dialogs. Remote: a daemon-side browser sheet
  (`/v1/folders/browse`) with a path field, breadcrumbs and keyboard navigation.

### Editing a folder

- Explorer: lazy tree from `/tree`, ignored entries dimmed, file icons by
  language, new file/folder, rename and delete (to trash) from a context menu.
- Tabs: unsaved dot, ⌘S saves, ⌘⌥S saves all, ⌘W asks before closing an unsaved
  buffer, preview tabs (single-click opens in italics, edit or double-click keeps it).
- **Autosave**, in Settings like VS Code: **Off** (default), **After a delay**
  (1 s after typing stops) and **When focus leaves** (switching tabs, panes or
  apps). Autosave uses the same digest-fenced PUT, so a conflict raises the bar
  instead of overwriting. Untitled buffers are never autosaved. Autosave
  applies to folders only; undertaking buffers keep their own save rules.
- **Untitled buffers**: ⌘N opens `Untitled-1`; Save As picks a folder and name.
- **Changes on disk**: from `/stream`. A clean buffer reloads silently; an unsaved
  buffer shows a bar: *"Changed on disk. Reload / Keep mine / Compare"*, where
  Compare opens the existing conflict DiffStack.
- Save conflict (`409`): the same bar, never a silent overwrite.
- Breadcrumbs above the editor; the status line shows language, line ending,
  encoding and cursor position.
- Workspace splits, desktops and the command palette work unchanged, because
  folder files are ordinary workspace items.

### Finding things

- **⌘P Quick Open**: fuzzy file names across open folders (the listing is cached
  per folder and refreshed from `/stream`). The index is **capped at 200,000
  entries per folder**, ignored paths excluded first. When a folder passes the
  cap, Quick Open says so ("Showing the first 200,000 files in *folder*") and
  find in files still searches everything.
- **⌘⇧F Find in files**: `/search`, results grouped by file, Enter opens at the line.
- **⌘⇧O** symbols and **F12** definition through the folder-keyed language routes.

### Bridges

- **Open in Terminal** opens a shell in the folder.
- **Start undertaking here** (git folders only) registers a Forge item over the
  repository, then offers to move unsaved buffers. Folder tabs stay folder tabs;
  the undertaking opens as its own tab group, so it's always clear whether a save
  lands on disk now or after Review.
- Chat can reference an open folder file the same way it references a
  Library note (read-only context). Agent edits to plain folders are out of
  scope: agents work through undertakings.

Home (`apps/medousa-home`) adopts the same API afterwards; its vault filesystem
helpers (`vaultFilesystem.ts`) already show the browsing patterns it needs.

---

## Delivery slices

| Slice | Scope | Done when |
|-------|-------|-----------|
| **F0: Engine roots and files** | Separate folders registry; `/v1/folders` roots, browse, tree, file GET/PUT/POST/PATCH/DELETE; OS trash; notes-equivalent route policies; path fencing; IO admission; `docs/engine/folders.md`; SDK operations | Integration tests cover traversal and symlink escapes, `409` on a stale digest, binary/oversize refusal, line-ending preservation, delete landing in the OS trash, and a `ContentRead`-only principal refused on writes; `verify-docs --strict` passes |
| **F1: Native open/edit/save** | `Origin` in the Code surface; landing with Open Folder/File/New File/Recent; explorer; tabs with unsaved state; ⌘S; untitled + Save As; local dialogs vs remote browser | A person opens a folder, edits, saves, and the file on disk changes, with no undertaking anywhere in the flow; existing undertaking tests are unchanged |
| **F2: Live disk** | `/stream` on the engine; reload / keep / compare bar; save-conflict bar | An external `echo >> file` shows up in a clean buffer and raises the bar on a dirty one |
| **F3: Find + autosave** | Quick Open with the 200k cap, find in files, breadcrumbs, status line details; autosave setting | ⌘P and ⌘⇧F work across two open folders; a folder over the cap says so; autosave after a delay saves without a conflict and stops at one |
| **F4: Language** | `folder_id` on `/v1/code/*` and the LSP socket; diagnostics, hover, definition, symbols in folders | Rust and TypeScript folders show diagnostics and jump to definition |
| **F5: Bridges** | Open in Terminal; Start undertaking here; chat references | A git folder becomes an undertaking without losing unsaved work |
| **F6: Home** | Home Code view on `/v1/folders` | Parity with F1–F3 in Home |

F0 and F1 are the first useful cut: a real text editor. F2 makes it
trustworthy next to other editors. The rest makes it pleasant.

---

## Decisions

Settled on 2026-12-02:

| # | Question | Decision |
|---|----------|----------|
| 1 | Root registry | **Separate** folders registry; shares path fencing only (see Roots) |
| 2 | Trash | **OS trash** on the daemon's machine; no hard delete (see Files) |
| 3 | Shared mode and paired devices | **Same permissions as notes**, route for route (see Permissions) |
| 4 | Autosave | **Yes**: Off by default, After a delay, When focus leaves (see Editing a folder) |
| 5 | Large repositories | **Cap Quick Open at 200,000 files per folder** and say so when truncated (see Finding things) |

---

## Non-goals (v1)

- Extensions, debuggers, or a VS Code extension host.
- Agent edits to plain folders (agents keep working through undertakings).
- Multi-root workspaces saved as files (`.code-workspace`); recent folders and
  desktops cover it.
- Editing files outside registered folders except through **Open File…** (which
  registers an implicit single-file root).
