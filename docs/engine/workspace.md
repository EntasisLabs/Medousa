# Workspace

**Audience:** integrator

The workspace projector surfaces agent work as **cards** on a kanban-style board (desktop) or timeline (mobile).

---

## HTTP API

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/v1/workspace/cards` | List cards (filters via query) |
| GET | `/v1/workspace/cards/{card_id}` | Card detail + linked vault notes |
| POST | `/v1/workspace/cards/{card_id}/cancel` | Cancel running work |
| POST | `/v1/workspace/cards/{card_id}/archive` | Archive |
| POST | `/v1/workspace/cards/{card_id}/retry` | Retry failed job |
| POST | `/v1/workspace/cards/{card_id}/link-vault` | Attach vault note |
| GET | `/v1/workspace/message-board` | Profile-scoped channel list and read-only group messages |
| GET | `/v1/workspace/feed` | Activity feed entries |
| GET | `/v1/workspace/snapshot` | Full board snapshot |
| POST | `/v1/workspace/rebuild` | Rebuild projector from ledger |
| GET | `/v1/workspace/stream` | **SSE** — card/feed updates |

---

## Worker reading detail

A native worker has one card keyed by its work ID. The board omits the internal
Stasis jobs that execute it and retry result delivery. A completed worker is
terminal in `done`. Failed and cancelled workers are terminal in `blocked`
and retain that outcome after result delivery. While a result is awaiting
delivery to the originating session, the card detail's `wrapping_up_reasons`
contains `delivery_pending`, or `delivery_delayed` after two hours since the
last worker update. A decision count includes only blocked cards with a status
of `needs approval` or `needs input`.

For a retained `turn_worker` card, the explicit card-detail read can additionally
return `worker_transcript`. It contains `work_id`, parent `session_id`,
`parent_runtime_id`, `execution_runtime_id`, the complete persisted `task_prompt`
and `result_text`, recorded `steer_messages` (`text`, `at`), and a
`retention_note`. Older daemons or unavailable records may omit this optional
field. List/stream projections remain lightweight previews; their short
`task_line` and `result_excerpt` are not full transcript sources.

The enrichment uses the already-visible card and matching worker/session on the
serving daemon. It does not resolve arbitrary runtime/work pairs or fetch foreign
workshop history. Reading a result does not accept, apply, or publish it.

The enclosing `live_tool_activity`, `live_thinking`, and `live_output` remain
rolling retained evidence. Tool arguments/results are redacted previews and
summaries, not raw payload archives. New steering instructions remain recorded
after delivery; legacy consumed instructions and earlier discarded tool/output
tails cannot be reconstructed. Consumers should display the retention notice,
not promise an exhaustive historical transcript.

## SSE stream

`GET /v1/workspace/stream` emits events when cards move, complete, or feed entries append. The Medousa app uses Tauri `workspace_stream_start` / `workspace_stream_stop`.

SDK: use `client.http().get` on stream URL with a custom SSE client, or mirror the app bridge.

## Persistence and recovery

Workspace cards, associations, ask jobs, turn workers, revision, and feed are
projected from one ordered mutation journal. The daemon checkpoints that journal
to a versioned snapshot after 128 generations, when the journal reaches 8 MiB,
or during an explicit flush. Snapshot publication and journal retirement are
synced as one ordered owner operation; a flush reports an earlier write failure
instead of acknowledging an unsaved generation.

Recovery loads the last complete snapshot and replays complete journal records.
An incomplete final JSONL record is ignored as an interrupted append; a
generation gap or unsupported record version is corruption, not an empty
workspace. On first use, the owner imports the legacy revision, feed, card,
association, ask-job, and turn-worker files into the version-2 layout without
deleting those legacy sources.

The initial fixed safety limits are a 256-command / 16 MiB admission queue, a
64 MiB snapshot, 4,096 or 8 MiB of workspace feed entries (whichever comes
first), and 2,000 retained records per record projection. Replaceable updates
are coalesced before serialization. These are implementation safety limits, not
configuration knobs or archival guarantees.

---

## Deep links

Mobile notifications and share targets use `medousa://work/{card_id}`.

App doc: [medousa-home.md](../apps/medousa-home.md)

## Message board

`GET /v1/workspace/message-board` is a native-only workshop read for the
authenticated profile. The response has `channels`, `selected`, `members`,
`messages`, and `older`. Each channel ID is an immutable roster version.
Replacing or closing a group archives the previous version. The board lists
up to 128 rosters, open first, and checks visibility of the originating
conversation and member sessions. Membership notices, ordinary chats and
unrelated inbox events are excluded.

Omit `channel` for the first available channel. Pass `?channel=<id>` for
a specific version. The latest 100 messages are returned in chronological
order. For older messages, repeat with the same channel and `before` set
to the returned `older` cursor until it is null. Use each message’s `parent`
ID to build reply threads. Reading the board never consumes, acknowledges
or dispatches a message.
