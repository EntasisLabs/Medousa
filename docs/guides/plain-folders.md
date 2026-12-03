# Edit files in a plain folder

In native **Code**, open a folder on the workshop. Local workshops offer the
system picker; remote workshops browse their own disk. A folder save writes
there directly without creating an undertaking. Keep folder tabs and governed
work distinct: undertaking edits go through Review.

Use **Quick Open** (`⌘P`) or **Find in files** (`⌘⇧F`) across opened folders.
Settings → Look → Plain folder autosave defaults to **Off**. Delay and focus
modes both use the same stale-save guard as `⌘S`. If the disk and draft diverge,
compare them or reload explicitly. **Keep mine** acknowledges the latest disk
version; it does not immediately overwrite the file.

For supported languages, install workshop language packages and use the folder
editor’s Hover, Definition, Symbols and Diagnostics actions. These actions
currently query the saved copy. **Open in Terminal** uses the native co-located
shell. For Git folders, **Start undertaking here** asks before registering an
isolated undertaking. After **Begin editing**, explicitly copy eligible drafts
into its editor; copying never saves to either checkout. A draft whose saved
base does not match the undertaking file stays in the folder. **Reference saved
file in Chat** adds a removable read-only reference to the composer. The daemon
reads a bounded excerpt of the saved file at send time with the sender's content
read permission. It never attaches unsaved text or grants access to the folder.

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
   intentional unsaved type error, hover, `⌘⇧O` symbols and `F12` navigation in each.
   Confirm the draft does not land on disk. Check overlap between parent and nested root registrations and verify no
   cross-root result opens. Repeat an existing undertaking lookup unchanged.
5. **F5 — bridges.** In A run `pwd` in the new terminal tab; verify no Forge
   attempt. In a disposable committed Git root dirty a buffer, confirm Start
   undertaking here, and verify its separate group starts from committed content.
   Begin editing the undertaking, then explicitly choose **Copy unsaved folder
   drafts into editor**. Verify the new tab is dirty but neither checkout was
   written; the original tab and its draft are unchanged. Save in the
   undertaking only if intended, through its usual edit and Review flow.
   Attach a folder file to a disposable chat. Confirm the composer lists a
   saved-file reference (not pasted text), it can be removed before sending,
   and the resolved content excludes the draft and grants no filesystem access.

After testing, close disposable shells, forget the folders and remove only the
explicitly disposable workshop and fixtures.
