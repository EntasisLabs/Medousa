# Review project changes

Open **Reviews** in Medousa's navigation, or find it in Spotlight. The side rail
groups reviews into collapsible **Forge** and provider sections, such as **GitHub**.
Both sources stay visible together. Search by project or repository and choose
**All**, **Active**, or **Reviewed**; Active includes open and draft reviews.

Select a review to open its own tab in the main pane. The list stays in the rail
so you can switch reviews directly. **Open project** in project actions opens its
working copy in Code.

- **Summary** opens first. It shows changed areas, recorded file intents, and the
  saved check result for the selected revision. Missing check results are explicit.
  Choose a changed area to show only its files. The original request is available
  as a disclosure below the change summary. Checks, change totals, target, and
  risk sit alongside the reading column.
- **Changes** uses the same file diffs, inline comments, and source-file links
  available from Code. Diffs load as files expand. Use the directory selector to
  narrow the list, or choose **All files** to clear it. Each file has one compact
  header with its diff directly beneath it. **Diff view options** applies inline
  or side-by-side layout, density, and line wrapping across the review. Inline
  diffs use one line-number column (before numbers for deletions, after numbers
  for other lines). Context can expand when source content is available; patch-only
  gaps show the count of omitted lines. Forge file actions stay in the file menu,
  and **Changed symbols** provides optional symbol-level comparisons.
- The revision picker selects a prepared attempt. Navigation remembers that
  revision, directory/type filter, selected lens, and reading position for the current app
  session. A later attempt does not silently replace the one being read.
- **Review notes** opens comments on demand. Add comments from a diff line, or
  add a decision note through project actions. **Request changes** uses that
  feedback to start the next attempt through the configured coding runtime.
- Use **Project actions** for history, pull-request links, and editing tools.
- **Review → Approve changes** records the decision. The same menu holds the
  after-approval strategy. Applying approved changes remains a separate
  action, with the existing choice to apply to the source branch or keep the
  reviewed branch. Available actions follow the connected workshop's state.

Code, chat change receipts, and Spotlight Activity open the same review page.
The queue and reviews belong to the connected workshop; opening a review does
not require loading its editable source workspace.

## Recovering a legacy integration target

If a previously reviewed project cannot apply because an older Forge version
saved a commit hash instead of its integration branch, keep the existing project
and candidate. Do not hand-edit its metadata or merge around the native checks.
This is an operator repair, not a way to override an advanced base or failed review.

After the tooling correction has been independently reviewed, integrated through
its own native lifecycle, and activated on the owning workshop, use a matching
CLI connected to that daemon:

```sh
medousa project inspect WORK_ID --json
medousa project repair-target WORK_ID \
  --expected-old-ref FULL_BASELINE_OID \
  --expected-baseline-oid FULL_BASELINE_OID \
  --branch main \
  --reason "Recover legacy OID-as-branch target; require fresh review" \
  --json
```

First verify the intended branch and exact baseline; do not infer a branch from
an OID. The owner must run the repair with no active executor. The daemon rejects
non-legacy targets, missing branches, mismatched baselines and genuinely advanced
branches. It preserves the project ID, sealed candidate, evidence and history,
but **revokes all previous approvals** in the same audited event as the repair.
Open that same project in Reviews, review the unchanged candidate against the
explicit branch, record a fresh decision, then apply through the normal native
flow. Repair itself never integrates code.

A new CLI cannot add this route to an old running daemon. If the route is not
available, stop: host activation is a separate operator step. If a request times
out, inspect the project and history before retrying. See the
[engine recovery contract](../engine/forge.md#legacy-git-target-recovery) for the
exact guards and HTTP request.

## Repository-hosted reviews

For a local workshop, install **GitHub reviews** in **Settings → Packages**.
For a remote workshop, install the package on that daemon's machine with
`medousa pull review-github`.

Open **Settings → Accounts**. In Medousa-Native, expand the **GitHub** card,
then choose **Sign in with GitHub** or **Add account**. The card is there even
before the package is installed: on a local workshop **Set up GitHub** installs
**GitHub reviews**, then the same card offers sign-in. Medousa opens
your browser and shows a short authorization code. Enter that code on GitHub and
approve access. Medousa finishes connecting automatically. The connected
account is selected for reviews automatically. With several saved accounts, use
**Use for reviews** in Settings to choose one. Sign-in and account management stay
in Settings, separate from the review list.

Tokens stay in the workshop's keychain/keyring. Native accounts do not require
GitHub CLI or a checkout on the device displaying Medousa. If no account is selected,
the package can reuse an existing `gh auth login` on the workshop machine.
Disconnecting an account in Settings removes its saved credentials from that
workshop; it does not revoke the app on GitHub.

The GitHub package includes Medousa's sign-in registration. You do not need to
register an app, configure a callback, enter a client ID, or host an auth service.
GitHub shows the requested `repo` and `read:user` access in the browser. Use
**Copy code** or **Open sign-in page** if needed. **Cancel** stops waiting;
**Retry connection** resumes an interrupted check without requesting a new code.

The Reviews rail loads your account's **Needs your review** inbox automatically.
Use the inbox selector inside the GitHub section for **Your pull requests** or
**Participating**. Forge reviews remain in their own section while the hosted inbox changes. Your PRs and participating PRs include closed and merged
items; review requests show open PRs. The existing state filters narrow the loaded
results. Refresh reloads the selected inbox or repository without switching it.

You can also paste an HTTPS pull request URL and press Enter, or enter
`owner/repository` to list its pull requests. When several provider packages are
installed, select the provider. Hosted reviews open in separate tabs with
**Summary**, **Changes**, **Discussion**, and **Checks**. File patches load when
expanded; only one patch is rendered by the page. Load-more controls fetch
additional pages explicitly. The rail keeps up to 500 metadata records for the
current workshop and app session.

Visited hosted reviews reuse a bounded in-memory response cache when switching
tabs. Cached content appears immediately; older summaries, inboxes, discussion,
and checks refresh quietly without clearing the page. **Refresh** requests fresh
data. Responses are scoped to the workshop, provider, account, and review; file
lists and patches also belong to a specific commit. Account changes clear the
cache, and new commits discard cached comparisons for older revisions. The cache
reserves at most 12 MiB of estimated payload storage, including at most 4 MiB for
patches; patches over 1 MiB estimated size remain viewable but are not cached.
Least recently used responses are evicted as needed. Closing the window ends
this cache; descriptions and patches are not written to browser storage.

Use **Leave a comment…** on Summary, or **Pull request actions → Comment**, for a conversation comment.
The composed Summary places the description beside reviewers, current checks, and merge status.
Checks and file metadata load when the review opens; file patches and discussion still load on demand.
Descriptions, discussion, and check output use Liquid Markdown’s reading presentation,
including styled disclosure sections, tables, code controls, and linked image badges. In **Changes**, line comments are
staged locally until you choose **Review** and submit Comment, Approve, or Request
changes. Inline threads in **Discussion** have reply composers. Pending inline
comments remain across refreshes in the open tab; if the head changes, remove the
old pending comments before reviewing the new revision. Draft text and pending comments survive switching or reopening tabs within this
Medousa window, scoped to the workshop, PR, and account; closing the window ends
that temporary draft storage.

The Summary inspector groups file changes into **Code**, **Tests**, **CI**,
**Docs**, and **Other**, showing file counts and line additions/removals. These
are path-based hints, not semantic analysis; each file appears in one group.
Choose a group to open Changes filtered to that type, then **Show all files** to
clear it. Forge uses the same breakdown. Missing line statistics are marked
unavailable. Hosted metadata is capped at 3,000 files; partial coverage is explicit.

**Labels → +** searches the repository's existing labels. Select a label to add
or remove it immediately. **Reviewers → +** searches repository collaborators;
you can also enter a person's account ID when they aren't in the loaded list.
Select a person to request review, or uncheck a pending request to remove it.
This does not dismiss an existing review decision. Picker controls follow the
provider's capabilities and your repository permissions. Reviewers show pending
requests and submitted decisions; unavailable or partial history is identified.

The inspector's **Merge…** button uses the existing commit-pinned confirmation.
Conflict status is shown separately from CI and approval requirements.

**Pull request actions** includes editing the title/description, requesting reviewers by
username, draft/ready state, and close/reopen. **Merge…** lets you select a merge
method enabled by the repository and confirm the displayed commit. GitHub still
enforces permissions, required reviews, checks, and branch protections. Available
actions depend on ownership, repository access, and PR state.

**Checks** includes check runs, commit statuses, and workflows. Open **Details**
for check output and annotations or workflow job steps. Repository writers can
rerun all/failed workflow jobs or cancel a running workflow. Full logs, artifacts,
and additional annotations remain available with **Open check**. Refresh to fetch
new CI state. Large collections use explicit load-more controls.

Writes are never automatically retried. If a response is interrupted, the draft
stays in the form; refresh and check the discussion/state before submitting again.

**Open on …** opens the provider's page in a new in-app browser tab. Forge's **Share** and chat's **Create pull request** use the
selected account and provider package to publish a branch's review. Repeating the
action reuses an existing open review for those head/base branches; Forge sharing
also updates its description. Git branch pushes still use the workshop's Git/SSH
credentials. If publication is not confirmed, retry looks for the existing review
before attempting a create. Local Forge approval and apply actions
continue to operate on local prepared changes. External reviews keep their own
identities and do not create Forge tasks.

If a new commit arrives while reading a review, refreshing selects the current
revision. Loading files from a changed revision asks you to refresh rather than
mixing new patches into the displayed revision. GitHub may omit patches for
binary or large files and limits file listings to 3,000 files; use the provider
page when a text patch is unavailable.
