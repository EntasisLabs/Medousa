# Make a review task when coding finishes

This is **off by default**. The full daemon can run a saved Grapheme query when a Forge attempt finishes. A follow-up is a task in that work's local automation inbox, not an approval, a new agent or a desktop alert. You can also post an inbox notification. Neither can trigger more Forge events.

Use a native client on the daemon machine, with a current local operator bearer over loopback. Use a persistent credential if the subscription needs to survive a restart. Never put the bearer in the script. Browser, portal, worker and remote requests aren't accepted. The active workshop identity must own the work.

1. Read `GET /v1/grapheme/catalog` for `workshop`. Use an existing owned Forge `work_id`. Check `GET /v1/grapheme/allowlist`: if restricted, `automation` must already be allowed. This feature never changes that setting.
2. Save this JSON with `POST /v1/grapheme/scripts` (use a fresh name). Keep the returned `script.id`, `script.version` and full `script.body_hash`.

```json
{"name":"review","modules":["automation"],"body":"query Review { automation.follow_up(message: \"Review {work_id} after {kind}\") { state { current } } }"}
```

3. Send the following JSON to `POST /v1/grapheme/automation`, substituting your workshop, work and saved script fields. This only registers it. Check the returned `subscriptions` and note the revision.

```json
{"workshop":"auth_example","work_id":"work-example","command":{"op":"register","id":"review","kind":"attempt_completed","script":{"id":"review","version":1,"body_hash":"sha256:replace"}}}
```

4. Only when ready, use the same URL and envelope, replacing **command** with `{"op":"enable","id":"review","revision":1,"expires_at":"2030-01-02T12:00:00Z"}`. Replace the date with a future UTC instant within 30 days. Always use the revision from the last response. Enabling starts **after** the current journal tail. It won't process work already finished or events from a disabled interval.
5. When an attempt completes, check `{"op":"history"}` and `{"op":"inbox"}`. Expect one `succeeded` run and an open task like “Review work-example after attempt_completed”. Mark it done with `{"op":"acknowledge","run_id":1}`. The work itself stays subject to normal review.

## Manage or replay

Use one command per request. `list` returns the current subscriptions. `events` shows eligible recorded events (not sample data). Filters are exact: `attempt_completed`, `attempt_failed`, `accepted` or `merged`. Completion refers to a sealed Forge attempt, not a chat reply. Acceptance need not mean a base branch moved.

- `{"op":"replay","id":"review","revision":2,"event_id":"work-example:17:completed","request_id":"review-once"}` queues **one** matching event, including before activation. Copy the exact ID from `events`. Use the enabling credential. Retry with the same request ID to get the same run ID. A fresh ID intentionally creates another effect. Check `history` before retrying anything uncertain.
- `{"op":"disable","id":"review","revision":2}` stops new runs and cancels pending runs. It doesn't undo a committed task. `{"op":"remove","id":"review","revision":3}` deletes the subscription, not its history. Register again to change the filter or script. Disable then explicitly enable to renew.
- `history` reports pending, failed (with error) or succeeded (with result). A revoked credential, changed script or changed module policy won't authorize pending work. Don't edit the ledger. If the journal is unavailable or damaged the worker stops for that work rather than guessing.

## Limits

One parameterless straight-line query with one call: `automation.follow_up` or `automation.notify` with a plain `message` of up to 512 bytes after substitution, or `core.echo`. Event data is seeded into Grapheme state. Message placeholders are `{id}`, `{work_id}`, `{kind}`, `{causation}`. No arbitrary tool, file, network, grant or approval calls. The automation module exists only in this evaluator; [static preview](grapheme-preview.md) and manual runs retain their own profiles.

8 KiB request, 4 KiB source, 16 runtime steps, 250 ms runtime fuel timeout, 16 subscriptions and 128 retained runs per work (1 MiB ledger). No automatic eviction; a full ledger stops dispatch. The daemon checks every three seconds plus processing time, one run per work per pass. Pending evaluation can repeat on recovery, but the inbox change and result are published together in a single synced replacement. This does not promise exactly-once effects for other systems.
