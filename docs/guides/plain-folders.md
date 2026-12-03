# Edit files in a plain folder

In **Code**, open a folder on the workshop. In the Medousa desktop app, choose
**Folders** at the top of the Code rail first. Local workshops offer the
system picker; remote workshops browse their own disk. A folder save writes
there directly without creating an undertaking. Keep folder tabs and governed
work distinct: undertaking edits go through Review.

In native, the Explorer shows one folder at a time. Press its name to switch to
another folder or an undertaking, **+** to create something, or filter by name to
find a file anywhere in the folder.

Right-click a file or folder in the explorer to rename it, delete it or create
something inside it. Deleting moves it to the Trash on the workshop's machine.
Renaming keeps any unsaved text; deleting asks you to save or close it first.

Use **Quick Open** (`⌘P`) or **Find in files** (`⌘⇧F`) across opened folders.
Autosave defaults to **Off**. Change it in native under Settings → Look → Plain
folder autosave, or in the desktop app from the editor's status line. Delay and focus
modes both use the same stale-save guard as `⌘S`. If the disk and draft diverge,
compare them or reload explicitly. **Keep mine** acknowledges the latest disk
version; it does not immediately overwrite the file.

The rest of this page covers native only. The desktop app doesn't have language
actions, terminals, undertakings or chat references for plain folders yet.

For supported languages, install workshop language packages and use the folder
editor’s **Problems** icon, or Outline, Hover and Definition in its **…** menu. They query the
current editor buffer, including unsaved changes, without writing it to disk.
Answers open in a panel under the editor. Click a problem or a symbol to go to it.
Open problems are checked again after each save.

The **Terminal** icon opens the folder in this machine's shell, so it only shows
when the workshop is on this machine. For Git folders, **Start undertaking here**
in the **…** menu asks before registering an isolated undertaking.
After **Begin editing**, explicitly copy eligible drafts into its editor; copying
never saves to either checkout. A draft whose saved base does not match the
undertaking file stays in the folder.

Unlike language actions, **Reference saved file in Chat** (also in the **…** menu) uses only saved bytes.
It adds a removable read-only reference to the composer. At send time the daemon
reads a bounded excerpt from disk with the sender’s content-read permission.
The reference never includes unsaved text or grants filesystem access.

## Disposable post-F5 dry run (owner, not yet run)

Use an isolated test workshop and two disposable roots, A and B, not a real
repo or existing profile. Keep independent expected byte files outside the two
roots. Do not deploy or use production credentials.

1. **F1 — exact bytes.** Put a UTF-8 BOM + CRLF file in A with a final newline;
   prepare a separate expected file with one edited line and identical BOM and
   separators. Open A, edit that line and save. Compare with `cmp` and inspect
   bytes with `od -An -tx1`. Confirm no undertaking appeared. Try New File →
   Save As and verify only the intended destination was created.
2. **F2 — disk conflict.** Change a clean file externally and verify silent
   reload. Dirty it, change it externally again, verify the draft and disk
   each survive; inspect Compare and try both Reload and Keep mine + explicit
   Save. Race a save from a stale digest and verify no blind retry. Disconnect
   and reconnect, and test an atomic replace/rename and a removal.
3. **F3 — two roots.** Put a same-name file in B with a distinct marker. Test
   fuzzy open, grouped find results and Enter navigation in both roots, with
   an ignored match excluded. Check crumbs, encoding, line ending, cursor.
   Confirm Off makes no write, Delay writes after one second, and Focus writes
   on leaving the editor; repeat with a stale digest and ensure autosave stops.
   Verify untitled and governed buffers do not autosave. In a separate large
   fixture verify truncation is shown and search is independent of Quick Open.
4. **F4 — Rust and TS.** Give each root a minimal Rust workspace and a minimal
   `tsconfig.json` project with same-named symbols but distinct definitions.
   With workshop language packages installed, verify diagnostics for an
   intentional unsaved type error. Verify hover, `⌘⇧O` symbols and `F12`
   navigation in each root before saving. Confirm saved bytes do not change.
   Register overlapping parent and nested roots. Verify no cross-root result
   opens. Repeat an existing undertaking lookup unchanged.
5. **F5 — bridges.** In A run `pwd` in the new terminal tab; verify no Forge
   attempt. In a disposable committed Git root dirty a buffer, confirm Start
   undertaking here, and verify its separate group starts from committed
   content.
   Begin editing the undertaking, then explicitly choose **Copy unsaved folder
   drafts into editor**. Verify the new tab is dirty but neither checkout was
   written; the original tab and its draft are unchanged. Save in the
   undertaking only if intended, through its usual edit and Review flow.
   Give a folder file distinct saved and unsaved markers, then reference it in
   a disposable chat. Confirm the composer lists a removable reference, not
   pasted text. On send, verify that the resolved excerpt contains only the
   saved marker and the reference grants no filesystem access.

After testing, close disposable shells, forget the folders and remove only the
explicitly disposable workshop and fixtures.

### Automated evidence and remaining checks

- At `09a67762`: native Code 40 passed (3 ignored), daemon folders 11 passed
  (1 ignored), daemon route contract 14/14, code sidecar 28/28, and host context
  3/3. The focused LSP diagnostics isolation regression passed. API contract
  tests passed 18/18; SDK and Home route-literal checks passed.
- Direct headless probes with `rust-analyzer` and `typescript-language-server`
  4.4.1 (TypeScript 5.9.3) returned diagnostics and definitions for unsaved
  text and verified unchanged saved bytes. The TypeScript probe reported
  TS2322 and resolved a definition present only in the draft. Neither probe
  exercised the native-to-daemon path.
- The tracked Python models were regenerated with `datamodel-code-generator`
  0.71.0. Two generations were byte-identical and the Python SDK passed 40/40.
- The unsuppressed static ContractRouter check still flags two unchanged
  baseline registrations: `src/peer_connections_protocol_tests.rs:52` and
  `src/daemon_worker/session.rs:427`.

The desktop checklist above, including native-to-daemon Rust and TypeScript
behavior and accessibility checks, has not been run. Full workspace and Home
CI checks were not run.
