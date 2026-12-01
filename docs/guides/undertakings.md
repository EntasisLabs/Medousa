# Code projects

Code projects keep a goal, its repository, open files, conversations, terminals,
agents, and review together. The durable center is the **editor**: after you
open a project, Medousa lands you on a desk — **tree + buffer**, with Terminal
under the editor via ``Ctrl/Cmd+` `` — not a waiting room. Agents, run/verify,
and Review attach around that host.

They live behind **Code** in the side rail. **Work** remains the place to ask
for, do, and track activity. Code is where software work stays available while
you move through Medousa. On phones and narrow windows, **Menu → Code** opens
the same projects with the project list and editor shown one level at a time.

## Working across repositories

Tell the Assistant the outcome you want and which repositories are involved.
It tracks the Coders under one Work Unit, reviews their returns, and checks
the combined result. Each Coder can use the current checkout or an isolated
worktree for its part. If the workshop restarts, the Assistant can inspect the
saved results and continue unfinished work in the existing projects. A decision
that needs your input comes back to the assigning chat. If a review is saved
and its Work Unit update is pending, the workshop retries that update from
the saved review, including after a restart.

## Loop

```text
Intent → Set up → Edit → Verify → Review → Finish
```

1. Open **Code**, choose **New project**, and first choose the workshop that
   owns the repository. Then select a recent or pinned repository from that
   workshop, or browse its filesystem, and describe the outcome you want. The
   project title is that outcome.
2. Choose **Isolated copy** (the default) or **Current checkout**, then set up
   the project. An isolated project gets a private branch and working copy. A
   current-checkout project works directly beside the files already on the
   checked-out local branch. Medousa then opens the file tree and a landing
   file (README or first source) so you can edit immediately. If setup or the
   tree API fails, the center shows that failure honestly — never an empty
   “Open a file” as success.
3. Edit in the buffer. ``Ctrl/Cmd+` `` toggles a Terminal strip under the
   editor (same Code tab). **Pop out** opens a full Terminal shell tab. Use the
   operator strip for who edits, dirty count, issues, and last verify. Ask
   Codex or Cursor from **More** or from a selection; **Stop** / **Resume
   editing** interrupt or reclaim the agent. **Understand** explains
   relationships without changing anything.
4. **Review changes** gathers what changed and how it was made.
5. Choose the approval outcome, click **Approve**, then **Apply to** the source
   branch or **Keep** the separate branch. Current-checkout projects show
   **Keep changes here**. Close, Terminal in the
   workspace, and Reveal remain under **More**. Closing an isolated project
   removes its private copy; closing a current-checkout project never removes,
   resets, or stashes files. The workshop stops any bound coding agent before
   it releases that checkout. Technical details stay collapsed there too.

Chat and Terminal show the same compact project context. Open the context chip
to move between the project, Review, Terminal, and a coding agent without
rebuilding context. It shows the current stage and collaborator.

Coder mode does not require choosing a project first. In chat, switch to
**Coder**, then use **Choose or create project** to continue ready work or open
the same repository-and-branch setup used by Code. Creating from chat keeps the
picker open and binds the resulting governed workspace back to that chat;
there is no separate miniature creation path. **Let Medousa choose or create
it** sends the current message through a restricted setup phase: it can list,
bind, or create a project, but receives no repository mutation or command
authority until the following bound turn.

You can also ask an assistant such as Taco to create an undertaking in an
existing Git folder and prepare a coder assignment. The assistant creates the
project on the connected workshop and retains its own chat and mode. When your
request already asks for the coder to do the work, the assistant can delegate
it directly on that workshop. Recommendations needing another decision still
return an approval card. By default the sender keeps responsibility, receives
acceptance and completion updates, and reviews the result. Creating a project
alone does not launch a coder. The folder can contain only `git init`
or have existing uncommitted files; Medousa preserves those files and the index.

The assistant can also finish the native project lifecycle when your request
includes that outcome: prepare the changes for merge, review the sealed changes
and checks, approve, and apply them. For example, ask Taco to “have the coder
implement this, review it, and merge the undertaking when the checks pass.” The
completion update can wake Taco to continue that authorized work. If the result
needs revisions, Taco can request changes and arrange another pass. You do not
need to approve the same instruction again in a card.

An isolated project's native merge currently requires a fast-forward into its
base branch. If the base moved or conflicts need resolution, Medousa reports
that and keeps the project open for another review. Accepting current-checkout
work keeps its edits in place without changing the branch or index. Keeping a
separate branch or exporting a patch are other explicit finish outcomes. None
of these actions pushes to a remote or opens a pull request. Abandoning work is
a separate request; it preserves current-checkout files and removes an isolated
working copy only after its agents stop.

Delegated work stays in the originating chat after closing and reopening
Medousa, including its final status and agent result. Expand its compact context
line to inspect the assignment or open the execution chat or project. Use
**Next request** and **More requests** to browse saved handoffs. A connection
interruption preserves already loaded entries while updates are unavailable.

Cursor and Codex start only after the conversation has a project. Medousa
resolves that durable binding on the workshop daemon and launches the external
agent inside the project's governed workspace. Switching projects stops the
old agent session and starts or resumes it in the newly selected project;
detaching a project stops the project-bound agent instead of leaving it active
in the previous folder. Plain General-mode external chats may remain unbound.

If repository or tree APIs return 404, Medousa reports that the workshop daemon
is older than the project tools — rebuild and restart `medousa_daemon` from this
checkout rather than showing a fake-ready empty editor. If the project has no
workspace yet, **Set up project** is the primary action in the center and rail.

If chat says Medousa's work queue is full, wait for active work to finish before
retrying; the error details identify the local queue. Older daemons can instead
fail ordinary coding work with `forge queued-byte budget is exhausted`. Update
the workshop daemon to a build with that shared-byte gate removed. Restarting
the same old binary does not fix it.

### Local dependencies in other repositories

On a workshop with a writable checkout parent, new isolated projects and their
candidate worktrees sit beside the selected checkout. Build and test commands
can use the same relative paths to other repositories that they use from your
checkout. For example, an app in `apps/native` can keep its
`../../../../rndr` path dependency. This also works with spaces in folder names.

Those references resolve to the dependency checkout on that workshop, including
its local edits. Each project tracks changes in its own Git repository. Closing
an isolated app project removes its worktree and preserves the dependency.
Existing projects keep the working folder shown in **Reveal**. If the workshop
cannot create a sibling directory, it uses its managed worktree folder. Choose
**Current checkout** there to use the original relative dependency paths.


## Language assistance

Syntax highlighting and typing remain available when a language service cannot
start. Medousa reports the failure in the editor status; it never switches to a
different language service or analyses your file under a different project root.

Open the language issue in the status bar to inspect the reason, restart the
service, or view its logs. If a tool is missing, use **Settings → Packages** on
the workshop that owns the project. If the workshop is too old for language
discovery, update its coding engine and daemon together, then restart the service.
The file and your draft remain open while you recover language assistance.

Coding tools follow the selected workshop and working copy. When that context
changes, results from the previous context are cleared, and pending actions stop
before continuing in the new context. A command already submitted remains owned
by its original workshop; switching does not cancel it or move it elsewhere.
Within the same working copy, changing files keeps your selected command and
active run stable. The workshop validates editing control again when you run or
change files.

## Choose a repository

Repository discovery always follows the workshop selected for the project. A
co-located workshop uses the native folder picker; a remote workshop shows
folders from that remote computer. Medousa never uploads a local folder or
presents the Home device's filesystem as if it belonged to the workshop.

That choice is sticky for the lifetime of the project. Forge preparation,
source files, language support, Terminal and PTY sessions, builds, evidence,
review, and final disposition all use the same workshop authority. Changing
the default workshop later cannot move active work. If that workshop goes
offline, removes Coder permission, or no longer recognizes the project,
Medousa stops with that state instead of silently running on the Home device.

- Recent and pinned repositories belong to the workshop and appear on every
  client connected to it.
- The remote browser starts from scoped workshop places and lists folders and
  Git repositories without requiring a server path.
- Inspection explains whether the repository is clean. **Isolated copy** keeps
  existing uncommitted changes outside the project. **Current checkout** takes
  an immutable starting snapshot of those files, then shows and reviews only
  changes made after Coder attached. It requires the currently checked-out
  local branch when the project is created. If you omit the branch, Medousa
  uses the branch checked out in that folder.
- If existing checkout changes include excluded, oversized, or secret-like
  content, Medousa refuses to attach before making the snapshot. Clean those
  paths or use **Isolated copy**.
- The assigning Assistant can choose **Current checkout** or **Isolated copy**.
  Coder gets the same native tools in either folder. It can use Git to merge
  the target branch into its working branch, resolve conflicts and run tests.
  It inspects the index first and preserves unrelated staged and unstaged edits.
  Forge records the repository, working directory and changes for review.
  Tracked saves and publishing actions have their own checks for stale revisions.
- A Coder report returns to the assigning Assistant. The Assistant checks the
  result, requests further work if needed, and accepts the assignment when the
  request is satisfied. The return uses the original chat credential while it
  remains valid.
- If active Medousa work already targets the repository, choose **Continue**
  that project or explicitly **Start another change**.
- Manual path entry remains under the advanced disclosure for unusual mounts.
- **Clone from GitHub or GitLab…** appears only when you need to bring hosted
  work into the workshop. Medousa uses the provider CLI and its existing sign-in
  on the connected workshop; credentials never move through Home. Choose the
  destination on that same workshop, including when Home is remote.

## Source editor

Code is a view inside Medousa’s permanent workspace, not a replacement shell
for the whole product. The source editor uses the same polished editor and
language-support foundation as Scripts, while Scripts remains its own
automation surface. Open files and Review are **Workshop shell tabs** (LME
Code resources); pane splits and tab cycling belong to the Workshop shell, not
a private Code IDE chrome.

- File paths are always relative to the project’s governed workspace.
- Files stay editable when the project can start (or continue) a human editing
  session — the first keystroke or save begins one. While a revision is sealed
  for review, Code shows that edits start a new attempt; sealed evidence stays
  available as a recovery point.
- Medousa keeps that editing session available while the file surface is open.
- Saves present the lease fence and the digest from the opened file. A stale
  lease or an externally changed file returns `409`; Medousa never silently
  overwrites it.
- Absolute paths, parent traversal, and symlink escapes are rejected by the
  workshop daemon. Binary files and text over 2 MiB open as a read-only preview
  (hex dump or truncated text) with encoding metadata instead of a hard refusal.
- `Cmd/Ctrl+S` saves the focused editor; `Cmd/Ctrl+Shift+S` saves all modified
  open files for the project. `Cmd/Ctrl+Shift+T` reopens the last closed file.
  Close and cycle tabs with Workshop shell controls (`Ctrl+;` then `n` / `p`,
  or close from the tab strip). Split Editor (`Ctrl+;` then `%` / `"`) keeps the
  current file visible in both panes. Drag a tab from the top bar onto the left,
  right, top, or bottom of an editor pane to split it there; a preview shows
  where the tab will land. Drop in the center of another pane to move the tab
  into it. Press Escape to cancel a drag.
  Directional pane focus (`Ctrl+;` then hjkl) follows on-screen geometry.
  Code Back/Forward restores the remembered pane when that group still exists.
  Problems, Structure, Search, Changes, Tests, the selected project command,
  and the Terminal dock restore with the project (`workspace-state` layout);
  they are not permanent chrome across Chat or Notes.
  `Cmd/Ctrl+Shift+P` opens Spotlight in command mode (`>`). Code actions also
  appear under familiar VS Code names (Quick Open, Search, Changes, Problems,
  Output, Terminal, Tests, Run Project, Build Project, Test Project, Save All,
  Format Document, Rename Symbol, New File, New Folder, Revert, Reveal in
  Explorer, and Repair Language Support). Editor menus, Explorer buttons,
  keyboard shortcuts, and Spotlight dispatch those shared commands.
  Settings → Preferences → Code exposes the bounded shortcut subset that is
  actually remappable. Focus a shortcut and press its replacement; conflicts
  are rejected and each override can be reset independently.
  Every detected project configuration also contributes a scoped **Run Task:
  …** Spotlight entry with its root, command, and repair reason. Selecting one
  remembers it as that project's primary command.
- The Code explorer lists tracked and unignored repository files. `Cmd/Ctrl+P`
  opens Quick Open with fuzzy path matching: type a file name, `@` plus a name
  for project symbols, or `:` plus a number to jump to a line. `Cmd/Ctrl+Shift+F`
  opens Search across
  tracked and untracked source (regex, case, whole word, include/exclude globs,
  changed-files scope, and load-more pagination). **Replace…** previews
  digest-fenced edits; uncheck files to skip them, then Apply writes the rest
  atomically. **Changes** shows the governed workspace’s branch, upstream
  ahead/behind when known, conflict state, and changed-file list. Select a file
  for a baseline comparison with real context expansion, **Revert hunk**, and
  **Restore baseline**. Conflicted paths offer Keep ours / Take theirs / Use
  baseline (clears unmerged state). **Fetch / Pull / Push / Sync** are
  lease-guarded (fast-forward pull only; Forge branch push; never force). A
  current-checkout project permits Fetch but disables Pull, Push, and Sync so
  Coder cannot move its pinned `HEAD`, branch, or index while the attachment is
  active.
  **Prepare merge** checkpoints into Review; Share still happens from Review
  after finish. History and Blame are available on the Changes panel.
  Review remains the finish/decision surface.
- New file and New folder are available in the repository explorer. Nested
  parents are created as needed. Rename and delete work on the selected file or
  folder (folder ops apply one guarded multi-file transaction).
- Settings → Preferences → Code also owns bounded human-workbench behavior:
  optional format-on-save for the active language-aware file, optional 1.2
  second autosave, save-all or require-clean run preflight, and whether failed
  task matchers open Problems. The selected primary task remains scoped to the
  project and is changed from the Code command bar.
- The Code header keeps file location, document views, the command control,
  and Terminal together. Problems shows its current count; the overflow menu
  holds editor preferences and project actions. Narrow panes and long file paths
  collapse document views into a picker and keep secondary tools in the overflow
  menu. Breadcrumbs shorten in place, keeping the filename visible without a
  horizontal scrollbar.
- Markdown files offer **Source**, **Write**, **Preview**, and a **Split** toggle
  in the shared Code header. Write opens a writing editor with the Notes formatting
  controls; Preview renders the current draft, and Split keeps source beside
  its live preview. Switching views keeps the same project file, draft, and
  guarded save. Opening the writing editor does not rewrite the file. Edits
  preserve untouched blocks and frontmatter; HTML, reference definitions, and
  constructs outside the rich schema remain editable source blocks. Relative
  links open project files, and relative images come from the workshop working
  copy (PNG, JPEG, GIF, WebP, SVG, AVIF; up to 2 MiB per image). These views do
  not import files into Notes. Find in the writing or preview view opens the
  file's floating Source search. Binary, truncated, and lossy previews stay
  read-only and do not offer the writing modes.
- Open files become project-scoped shell tabs with independent unsaved drafts.
  Cursor targets and protected draft recovery survive view changes and app
  restarts. If the file changed outside Medousa, the recovered draft remains
  visible with a conflict warning.
- The editor header shows clickable path breadcrumbs and, when symbols are
  known, the containing type/function trail. Folder crumbs focus that path in
  the explorer; symbol crumbs jump to the definition line. A slim operator
  strip shows who edits, dirty count, issues, and last verification. The
  status bar shows find/save/open hints, `Ln`/`Col`, indentation, language id,
  and session ownership. Language failures stay compact there; select
  **Language issue** for the full message plus Problems, logs, restart, and
  repair actions. **View** toggles word wrap and line numbers. Saves whisper
  `Saving…` / timed `Saved`. A blocked or failed save stays visible in the
  status bar while the draft remains unsaved. Working-copy changes and analysis
  failures also stay compact there; select the warning for its explanation and
  collapsed technical details. A working Terminal does not display a duplicate
  branch-warning strip.
- File and folder create/rename/delete begin or reuse the editing session and
  remain inside the working copy; rename/delete refuse unsaved open drafts and
  use change-conflict protection.
- Repository status refreshes with the tree. When Home regains focus, the
  active clean file refreshes if an agent or Terminal changed it; a dirty human
  draft is preserved and receives an explicit external-change warning. Live
  reconciliation for every open file is still in progress.
- When an installed language server is available, Code attaches it to the
  closest language root inside the governed working copy. In a monorepo, the
  nearest `package.json`, `Cargo.toml`, `go.mod`, or other registered marker
  scopes that file without letting discovery escape the project. Diagnostics,
  completion, hover, and navigation come from the real server; unavailable
  servers degrade honestly to basic editing. `F12` goes to a definition and
  `Ctrl/Cmd+F12` goes to an implementation, opening an unopened project file as
  a shell tab when needed.
  Right-click also offers declaration and type-definition navigation when the
  server advertises them. Use `Alt+Left` / `Alt+Right` or the editor arrows to
  move through precise code locations. `Cmd/Ctrl+Shift+O` opens **Structure**.
  The editor menu also includes Find Uses, Rename, Format, Organize Imports,
  copy path, and Reveal in Explorer. `F2` opens inline rename. **Problems**
  collects diagnostics from every active project-language session, groups them
  by file, filters by severity or text, and opens the exact location even when
  the file is not already open. `Cmd/Ctrl+F` opens a compact floating **Find**
  bar at the editor’s upper right, using the same appearance as Notes. Matches
  highlight as you type, with a current-match count. Use `Enter` / `Shift+Enter`
  or the arrows to move between hits; `Esc` closes Find and returns focus to
  the editor. Each open file retains its query and options when switching tabs.
  Toggle **Match case**, **Whole word**, **Regular expression**, or **Find in
  selection** as needed; invalid expressions are explained inside the bar.
  **Replace** reveals a second row (`Cmd+Option+F` on Mac, `Ctrl+H` elsewhere).
  `Enter` in that row replaces the current match; `Cmd/Ctrl+Enter` replaces all
  matches in the current file or selected range. Replacements change the draft
  and are undoable; use the inline **Undo** action or the editor’s usual undo.
  Read-only previews support Find without replacement controls. Project search
  remains separate on `Cmd/Ctrl+Shift+F`.
- If a language server stops, Code keeps the file editable, shows the degraded
  state, and makes three short reconnect attempts. Use **Restart language
  server** to retry immediately or **Show language server logs** to inspect the
  resolved package root, recent progress, LSP messages, and captured workshop
  process output. **Repair language support** remains the package path after
  bounded recovery is exhausted; remote repair still belongs to the connected
  workshop.
- Find uses, rename, formatting, and import organization appear only when the
  active language server supports them. Multi-file rename opens **Review
  refactor** first, including text changes and any proposed create, rename, or
  delete operations. Apply verifies the previewed digest or absence of every
  path and commits the ordered edit as one governed transaction; a conflict or
  write failure leaves every file unchanged. An older connected daemon must
  be updated before applying language refactors; Medousa keeps the proposal
  unapplied instead of changing how the rename is executed.
- Repository `.editorconfig` rules feed indentation before Medousa falls back
  to the file’s existing style and language defaults. An explicit user
  preference still wins.
- A co-located Medousa app can repair missing coding packages from the editor.
  Repair consults the workshop language matrix and installs `coding-engine`
  plus that language's exact package id when one exists (Svelte / TypeScript /
  JavaScript / Python use `langservers`). Languages without a package id explain
  which workshop binary is missing instead of installing an unrelated pack. A
  remote client links to Packages, because installation belongs on the connected
  workshop machine. Opening `*.svelte` uses Svelte syntax highlighting and the
  Svelte language server; JSX/TSX files use JSX-aware grammars while still
  talking to the TypeScript language server.

Terminal and Understand remain contextual tools around the editor. **Review**
opens as its own project tab — the same canvas for human, agent, and Terminal
changes — so decide/approve/finish never forks by author.

## Run and test

Medousa derives safe project commands from manifests at the repository root and
in bounded nested project roots instead of asking you to approve arbitrary
command lines. Rust, Go, JavaScript, Python, Make, and .NET projects can
contribute checks, tests, builds, and development processes. JavaScript roots
use their bun, pnpm, Yarn, or npm lockfile rather than assuming npm. A nested
command runs in the directory shown beside its name in the command picker.
Use a root `.vscode/tasks.json` entry or Terminal when the desired application
is not detected yet.

Commands whose executable or JavaScript dependencies are missing remain visible
as **unavailable** instead of failing after a save or lease transition. Hover
the disabled Run control for the workshop-machine repair instruction, install
the tool or dependencies at the stated root, and reopen the project to refresh
the catalog. Medousa prefers a healthy development/run task, then build, test,
and check commands; an explicit selection remains the project default.

- The project command control remains available before a file is opened. With
  no selection, **Run…** opens the command picker. Selecting a command does not
  start it: use the play button beside its name to run, or its chevron to choose
  another command. Medousa remembers that selection for the project.
  Run saves every dirty Code buffer first and does not start if a save conflict
  needs attention. A running command becomes a **Stop** action and can be
  cancelled without closing the project or Terminal.
- **Output** is the named task channel (`Task: …`). It streams stdout/stderr while
  a check runs, shows **ready** for background/dev servers, lists clickable
  problem locations, and offers **Open in Browser** for detected loopback URLs
  (direct on a co-located workshop; tokenized private proxy when remote).
  Spotlight **Output** toggles the panel. Long-running applications open it
  automatically; short successful checks stay quiet when it was closed.
- Safe entries from `.vscode/tasks.json` (`npm` / `shell` / `process`) merge into
  the project command list with optional problem-matcher patterns and background
  readiness. Dependency graphs and the full VS Code matcher catalog are not
  imported.
- **Tests** progressively lists individual Rust, Python, JavaScript/TypeScript,
  and Go tests under the nearest compatible nested-project runner. Open one at
  its definition, run it, and see the latest retained passed/failed state beside
  it. **Run Nearest Test** is available from Spotlight and the editor context
  menu for addressable Rust, Python, and Go providers. JavaScript package
  runners currently narrow to the file, so Medousa does not mislabel them as a
  stable nearest named-test action.
- The latest result stays beside Code with a one-click exact rerun, including
  the same targeted test when one was selected. Compiler, test, and stack-trace
  locations open the referenced project file and line.
- Active and recent runs belong to the project rather than the mounted editor.
  Leave Code or reopen Medousa and the Output dock reconnects to the active run
  from its next ordered event. After completion, use the Output header to switch
  among retained recent runs. Output visibility and active/recent references
  restore with the project; older workshops fall back to the last saved run.
- Problems, Output, Tests, and Terminal share one feedback panel, so opening a
  channel replaces the visible channel instead of stacking another dock. Task
  matcher locations appear in Problems with their run identity while language
  diagnostics remain independent. Failed matched builds open navigable
  Problems unless **Panel on failure** is disabled in Code preferences. Output
  includes clear, copy, exact rerun, stop, and command-reveal actions.
- Completed checks are written into Forge command evidence. Review uses the
  latest completed result to say whether verification passed; cancelled runs
  are preserved as activity but do not pretend the revision failed.
- Interactive and background commands run directly in one workshop PTY. Open
  the Terminal channel to type into that same task process; hiding, reopening,
  moving, or popping out the pane only detaches and does not restart the task.
  Stop first sends an interrupt and changes to **Force stop** if the process
  remains alive. Ready applications offer **Open Preview** and **Open Beside
  Code** through Medousa's Web surface. Output uses the same terminal renderer
  as Terminal for ANSI colors, Unicode and cursor/line updates. Click HTTP(S)
  addresses or terminal hyperlinks to open them in a new browser tab. Links to
  the ready dev service use its workshop preview, including when the workshop
  is remote; links to a different remote loopback service need that service's
  own preview. Full OSC shell integration remains later work.

## What each surface does

| Surface | Role |
|---------|------|
| **Project actions** | Set up, continue, review, finish, or discard |
| **Review** | See changes, risks, commands, and approve the result |
| **Understand** | Explain code and impact without changing files |
| **Versions** | Vault material memory (separate) |

Seal does not wait for Detamu indexing. World bindings show `queued` /
`indexing` / `ready` / `failed`. Missing analyzers are unavailable — not “zero
impact.”

## Terminal ownership

- **Work in Terminal** opens a human shell in the project's actual working
  folder on the workshop. It retains the project association without starting
  an editing attempt, taking an agent's lease, or recording commands as sealed
  evidence. Tracked Run commands keep their separate execution context.
- Restored project terminals retain their workshop and folder. Opening Terminal
  reuses a human shell; it never automatically sends input to an agent or task
  process. You can still explicitly choose another session in the session menu.
- The Code terminal dock supports **Find** (Mod+F while focused / Spotlight),
  clickable `path:line` links into Code, session switching, and **Run Selected
  Text in Terminal** from the editor. The default workshop shell profile uses
  `$SHELL` (login for bash/zsh); custom shell profiles and OSC shell
  integration arrive later.
- Choose **Diagnostic** / **New shell** in the Terminal header to open a separate
  untracked shell. Its commands are not part of sealed evidence.

## Review and Understand

Review starts by answering what this seal did and why each file changed, then
lets you dig into symbols and diffs only when something smells wrong. It can
open from a bound Coder conversation without leaving chat, or as a **separate
Workshop tab** for deeper editing. Human edits, coding-agent attempts, and
Terminal work all land on that same Review — there is no separate “user commit”
center.

While a coding attempt is still active, the bottom of its conversation shows a
live **Working changes** receipt with the current file inventory and line
counts. **Review** opens a responsive chat sheet backed by the same baseline
diffs used in Code. When the attempt seals, the receipt becomes **Ready for
review** and adds verification and risk signals. This is intentionally a
workspace-wide change receipt; it does not claim that one assistant message
authored every displayed edit.

Sealed diffs support the same line comments inside chat. Open comments are
carried into **Ask Medousa to revise**, which places the revision request in the
composer for inspection before sending. **Open in Code** remains available when
the task needs direct editing or the full project review workflow.

The first viewport shows an **outcome** line, quiet status chips (who wrote it,
checks, follow-up to your comments), and a **file skim**: path, symbol count
when known, `+/-` lines, and the coder’s sealed intents (hover or click the
intents control — that does **not** open the diff). Expand a file to see changed
symbols when World has indexed them, or the whole-file diff. Expand a symbol for
that scope’s hunks only. Large pure deletions start collapsed. Custody details
(base, digest, history, index coverage, PR) live under **About**.

Review keeps a bounded set of open file previews. Opening more files can collapse
an older preview to release its contents; expand it again to reload the same
comparison. Context lines are shared across a file's symbol previews.

Binary changes show honest file metadata instead of an unreadable patch. Policy
exceptions and risky content (secrets, oversize) are called out above the file
list and must be acknowledged before approval; softer warnings such as “checks
haven’t run” do not block Approve. Applying an approved revision has its own
confirmation boundary. For an isolated worktree, choose **Apply to main** (or
the project's source branch) and click **Approve**. The toolbar then shows
**Apply to main**; click it and confirm to integrate the reviewed changes
locally without a PR. This requires a safe fast-forward and refuses if the base
branch has advanced. Choose **Keep** with the worktree branch instead to finish
with that branch separate. A current-checkout project offers **Keep changes
here**, since its files are already in that checkout.

When several sealed attempts exist, pick another from a quiet overflow under the
outcome — not as the hero of the page.

Choose **Restore before this change…** from a file’s overflow when one path
should go back for another pass. Medousa reopens the project for editing and
keeps the reviewed revision saved as a recovery point, so restoring never
destroys the newer work before you decide. Binary versions remain safe in Git
but must currently be restored outside the Home text editor.

Line comments live on the reviewed revision. Hover a changed line and add a
comment, or press `.` while Review is focused. The comments rail appears when
you are composing or when threads exist (`c` toggles it). Open comments compile
into a **revision brief**. Choose **Continue editing** to reopen the project
yourself without starting an agent, or **Request changes** to hand the brief to
Codex/Cursor for another attempt. Typing in Code while sealed does the same
human reopen. After a follow-up seal, Review notes that this is a follow-up to
your last review when files differ from the attempt that received your feedback.

Understand can compare **Before** and **Current**. Search for a class, function,
or other name, then inspect its possible impact or open its file and line in
Code. Unavailable analyzers mean Medousa lacks evidence; they do not mean zero
impact. Understand is always read-only.

File and entity rows share one undertaking-location contract: undertaking,
repository-relative path, optional line, and optional entity. Selecting one
keeps that location attached to the undertaking while moving between Code,
World, and ForgeLens. **Copy link** produces a
`medousa://undertaking/…/location` link that restores the same editor location.

## Preserve a portable copy

Choose **Save project record…** in Review to create a portable folder containing
what changed, how it was made, and the decisions you recorded.

- For a local workshop, Medousa asks for a folder on this device and creates a
  named export directory inside it.
- For a remote workshop, enter a destination path on the workshop machine.
  Home never presents a local folder picker or uploads a local folder for this
  operation.

## Share completed work

Review can hand completed work to the repository provider without turning Code
into a provider dashboard.

- **Share branch and open review** pushes the isolated Forge branch and creates
  or updates its GitHub pull request or GitLab merge request.
- The review description includes the intended outcome, status, risk,
  verification result, changed-file count, and sealed Forge evidence digest.
- Add HTTPS links for issues, pull requests, or tickets when they are part of
  the project’s context. They remain attached to the project and are included
  in the external review summary.
- For GitHub reviews, **Review feedback** can read comments through the workshop
  CLI. Turn a comment into a separate follow-up project when it represents new
  intent; Medousa does not silently reopen or mutate completed work.

These actions are optional. If no supported origin or signed-in provider CLI is
available, the project, Review, portable record, and preserved branch continue
to work normally.

## API (Home clients)

The implementation retains the internal **Forge**, **undertaking**, **attempt**,
**lease**, and **evidence** names below. They are precise engine contracts, not
concepts users must learn to work in Code.

See `apps/medousa-home/src/lib/forge.ts` and daemon routes:

- `GET /v1/forge/items`, `…/review`, `…/evidence/{id}/patch|commands`
- `GET|PUT /v1/forge/repositories` for daemon-owned recents and pins,
  `GET /v1/forge/repositories/browse` for scoped workshop browsing,
  `POST /v1/forge/repositories/inspect` for Git state and duplicate detection,
  `GET|POST /v1/forge/repositories/provider` for optional provider capability
  discovery and workshop-owned clone,
  and `POST /v1/forge/items/start` for inferred project setup
- `GET|POST|PUT|PATCH|DELETE /v1/forge/items/{id}/source` for bounded,
  governed source editing
- `PUT /v1/forge/items/{id}/source/workspace-edit` for previewed, atomic
  multi-file text and resource refactors
- `GET|PUT /v1/forge/items/{id}/workspace-state` for durable editor recovery
- `GET /v1/forge/items/{id}/review[/file]` for synthesis and exact per-file
  comparisons; `POST …/review/file` for checkpoint-preserving restoration
- `GET|POST /v1/forge/items/{id}/tasks[/…/run]` for detected checks, tests, and
  builds whose results become review evidence
- `POST …/tasks/{task_id}/runs` plus `GET|DELETE …/task-runs/{run_id}` and
  `GET …/task-runs/{run_id}/events?since=…` for cancellable runs with live
  bounded output streaming
- `POST …/task-runs/{run_id}/preview` and `ANY /v1/forge/preview/{token}/…` for
  private Browser handoff to workshop loopback services
- `GET|POST /v1/forge/items/{id}/provider`, plus `…/context` and `…/comments`,
  for optional external review handoff and follow-up intent
- `POST …/decisions` with **review intent** (server builds the decision)
- `GET /v1/forge/stream` for undertaking-list freshness
- `GET /v1/forge/items/{id}/project-events?since=…` for resumable path-aware
  source/Git events (Code reconciles every open buffer from this stream)
- `GET /v1/world/bindings/{work_id}` for World status

Repository inspection distinguishes a branch name from a usable commit. A folder initialized with `git init` can start a project immediately. Medousa
creates an empty initial commit on its current branch without adding a README,
staging files, or changing existing staged content. Both isolated copies and
current-checkout projects support this setup. If a saved starting branch in an
existing repository was renamed or deleted, choose an existing branch and retry.

## Review and ship from chat

Open **View** or **Review** on a chat's changes card. On mobile, review opens in
a full-height sheet; selecting a file shows its syntax-highlighted diff with
previous/next file navigation. Back returns to the file list without leaving chat.

Select a diff line to leave a comment. Comments on working changes are saved on
this device with the original line and version you reviewed. **Notes → Ask
Medousa to revise** puts those notes into the chat composer for you to send.
Comments on a sealed review remain attached to that review.

**Commit** lets you choose files and enter a message. It commits the entire
current contents of each selected file, including its staged and unstaged edits;
this is a file-level selection, not hunk staging. Unselected staging is preserved.
A current-checkout project can create a new branch by entering a new branch name.
Git hooks and configured signing still run on the workshop. Finish or stop active
agent work first; changes that move after the form loads require a refresh.

**Create PR** lets you enter the base branch, title, description, and draft status.
Commit remaining working changes first. Submitting **Push & create PR** pushes the
reviewed commit to origin without force, then creates a GitHub PR against that
same repository. GitHub CLI must already be installed and signed in on the
workshop. Retrying reuses an existing open PR for the same head and base. These
operations use the workshop's repository, including when you are on a phone.

### Opening a shell from Code

Opening Terminal reuses a human project shell or creates one directly in the
project's working folder on the selected workshop. It does not require editing
control, including while an agent is working. A failed connection stays visible
with **Retry opening terminal** and **Details** for the workshop response.

If an attached checkout changed branches externally, an information line names
the current branch and the branch used by the previous tracked work. The shell
remains available. Opening it does not adopt a new Forge baseline: tracked saves still verify their baseline. Switching the
source checkout's branch does not affect an isolated project's working copy.
Language support package management opens **Settings → Packages**; editor repair
never installs optional tools silently.

### Choosing a project command

The command picker beside **Run** starts with the deepest runtime-discovered
package containing the current file. Choose **Whole project** to search every
package. Commands are grouped into Run, Build, Test, and Check, with their working
directory and exact command visible before selection. Equal recommendations
require a choice. Selecting a command pins it for this project; moving to another
file does not retarget that choice, an active run, Stop, or Rerun.

### Reading tests and resizing tools

Tests are grouped by file and can be filtered by name, current file, current
package, or prior failed invocation. Large catalogs show a bounded initial page;
**Show more** keeps the remaining tests available. **Run file** runs the provider’s
file target; **Run test** uses an individually addressable target. Providers that
cannot target the selected test offer an explicit package command instead.
Recorded results include their invocation time and output. A prior pass does not
verify edits made afterwards.

Drag the upper edge of Search or the feedback panel to resize it, or focus its
resize control and use the arrow keys. **Expand** gives the tool more room;
**Restore size** returns to the chosen height. Heights are remembered on this
device by workshop and project.

### Search and language observations

Search responds as you type, groups matching lines by file, and highlights
literal matches. **Replace** reveals replacement text; **Filters** reveals
include/exclude patterns. Scope is visible: whole project, a selected discovered
package, or changed files. One-character searches return bounded pages of up to
50 matching lines. Escape closes Search; arrow-down moves from the query to the
first match.

Choose **Review replace…** before applying. The preview freezes the query,
replacement, scope, selected paths, and expected file digests. Changing the
inputs invalidates that preview. An external file edit prevents a stale write;
review a new preview before retrying.

Problems identify observed sessions rather than claiming the whole project is
clean. Observations refresh when diagnostic publications, project changes, or
language connections change, and when you select Refresh. Opening Problems does
not start a repeating poll. Background retries preserve rows, filters, and the
existing failure state; failed requests back off, while explicit Refresh retries
immediately. Unavailable analysis and stale observations remain distinguishable
from zero reported problems. They retain producer, code, precise range, and
document version when supplied. Editor markers clear when the buffer changes; a new matching diagnostic
publication can restore them. Unversioned editor diagnostics are accepted only
for a synchronized buffer and cleared on the next edit. Aggregate unversioned
or older observations are labelled. Language information leads with this file’s
actual connection state; executable names and logs are under **Service details
and logs**.

**Run filtered targets** queues the reviewed supported test/file targets
sequentially. Several names in one provider file target produce one invocation.
The queue reports invocation progress and known pass/fail counts; it does not
invent individual results from a file or package pass. **Failed invocations**
can queue their supported targets again. **Clear remaining queue** cancels
pending submissions while leaving the current process visible; Stop controls
that process. Changing workshops or working copies prevents further queue
submissions.
