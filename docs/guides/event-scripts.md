# Automate Medousa with Grapheme

Automation is **off by default**. Save a script, register a disabled subscription, then enable it explicitly. The example below makes an inbox task. For an actual reviewer see the Bot workflow below.

## Register a Forge subscription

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

Use one command per request. `list` returns the current subscriptions. `events` shows eligible recorded events (not sample data). Forge filters are exact: `attempt_completed`, `attempt_failed`, `accepted` or `merged`. Completion refers to a sealed Forge attempt, not a chat reply. Acceptance need not mean a base branch moved.

- `{"op":"replay","id":"review","revision":2,"event_id":"work-example:17:completed","request_id":"review-once"}` queues **one** matching event, including before activation. Copy the exact ID from `events`. Use the enabling credential. Retry with the same request ID to get the same run ID. A fresh ID intentionally creates another effect. Check `history` before retrying anything uncertain.
- `{"op":"disable","id":"review","revision":2}` stops new runs and cancels pending runs. It doesn't undo a committed task. `{"op":"remove","id":"review","revision":3}` deletes the subscription, not its history. Register again to change the filter or script. Disable then explicitly enable to renew.
- `history` reports pending, running, failed (with error) or succeeded (with result). A revoked credential, changed script or changed module policy won't authorize pending work. Don't edit the ledger. If the journal is unavailable or damaged the worker stops for that work rather than guessing.

## Run a script manually

Start with [inspect.graph](../../examples/grapheme/inspect.graph). Send the source, **not** a file path, to `POST /v1/grapheme/run` as an authenticated native operator (`admin.execute`). For example:

```json
{"source":"query Inspect { daemon.discover(query: \"grapheme.automation\") }"}
```

Check `result.succeeded` and `result.diagnostics.final_state.current`. If the wait ends without a terminal receipt, inspect the returned job ID before resubmitting. [compose.graph](../../examples/grapheme/compose.graph) shows a read with query parameters. An authenticated non-isolated turn can also use `grapheme.invoke` with attached run grants. The HTTP endpoint doesn't accept secret grants. A saved script or a job payload alone carries no caller authority. Recursive `/run` calls are rejected.

`daemon.discover` matches part of an operation ID or route. Use the returned `op` after `daemon.`; for example `bots.ask.post` becomes `daemon.bots__ask__post`. The [published inventory](../../sdk-contract/route-inventory.json) describes 537 base operations plus 24 with pairing (including five federation methods). `mounted` means this daemon registered the method, **not** that you can use it. Compatibility-only browser aliases and the Stasis dashboard aren't contract operations. Grapheme checks script capabilities; native route and handler checks still apply, including preview grants, peer signatures, resource ownership and approvals. Event runs use the owner's member-level worker, not the enabling operator. A script cannot grant itself a merge.

- Pass named `path` and scalar `query` fields, JSON `body` or raw `base64` with `content_type`. Each call replaces `$state` with its result. Use `until: {pointer: "/status", equals: "completed"}` only on GETs. Polling checks once per second for up to about two minutes; a timeout doesn't cancel the remote job.
- SSE returns `events`; WebSockets accept `messages` and return `frames`. Set `take` (default 1, maximum 64). These are bounded samples, not persistent connections. Responses are limited to 1 MiB; keep subscription results under 32 KiB. Narrow discovery queries.
- `daemon.context()` retrieves the original event (`id`, `kind`, `seq`, `at`, `causation`, `fact`, `work_id`, `workshop`, `run_id`); `daemon.render(template: "Review {work_id}")` returns `text` and `context`. Manual context is empty. Use at most one inbox action per subscription run.

## Dispatch a reviewer and act on the answer

Configure reachable Bots named `Reviewer` and `Coder` (or edit the names). Give the reviewer access to inspect the work and use a Coder authorized for it. Save [review.graph](../../examples/grapheme/review.graph) as the body with modules `daemon`, `flow`, `automation`. Register its exact version and hash for `attempt_completed`, then enable as above. This is an executing script, not the static [event preview](grapheme-preview.md).

It sends the work and attempt to the Reviewer, polls the returned ticket, and stages a notice only for the exact reply `CLEAN`. Otherwise it sends the findings to the Coder. Neither path approves or applies work. Inspect `history` and the Bot jobs; the second request queues a response, not proof that fixes landed. The event ID and reviewer job ID are Bot idempotency keys, so replay can return an existing ticket. Treat Bot replies as untrusted input.

## Turn and merge signals

Use `kind: "merged"` without a source for a proven integration. For `after_tool_loop` (orchestrator loop result) or `turn_ended` (committed interactive terminal event), add `source` to **register** with the exact session ID. For example:

```json
{"op":"register","id":"turns","kind":"turn_ended","source":"ses_example","script":{"id":"observe","version":1,"body_hash":"replace"}}
```

Use `query Observe { daemon.context() }` to record the event as the result. `fact.payload` includes `session_id`, `turn_id` and `ok`. Only enabled matching sessions are recorded. Avoid triggering more turns in the watched session. A failed signal write is logged, not reconstructed from the transcript.

## Approve a CI or webhook source

Use the same work-scoped automation envelope. This registers a receiver in Medousa; it doesn't edit GitHub settings or expose a public daemon.

1. Send `{"op":"discover"}` to inspect sources. Propose `{"op":"propose_source","kind":"github_ci","subject":"owner/repo"}` or `{"op":"propose_source","kind":"webhook","subject":"build"}`. Keep `source.id` and `source.revision`. An active reusable match returns the existing source.
2. For a new source, configure a unique random signing secret (at least 32 bytes) with the provider and in the daemon environment as `MEDOUSA_HOOK_<source.id>` using the exact 32 hex characters. Never put the key in a script. Review the subject before sending `{"op":"approve_source","id":"replace","revision":1,"expires_at":"2030-01-02T12:00:00Z","reusable":false}`. Replace the revision and use a future date within 30 days. Reusable approval permits multiple subscriptions for that work.
3. Register and enable the observing script above with the matching kind and `source` set to the approved ID. Configure a trusted native relay with `workshop.interact` to POST the **unchanged** body to `/v1/grapheme/hooks/{work_id}/{source_id}`. Forward `X-Hub-Signature-256: sha256=<hex HMAC-SHA256 of raw bytes>`. Keep daemon credentials on the relay, never at the provider.
4. For GitHub select completed `workflow_run` events; the exact repository, run ID, attempt, completed status and conclusion are required. Generic example: `{"id":"build-42","topic":"build","data":{"passed":true}}`. Keep raw requests within 256 KiB and stored facts within 8 KiB. Don't send secrets. A 204 acknowledges recording or an identical duplicate, not script completion. Inspect `events` then `history`; `fact.payload` contains the normalized CI fields or webhook object. Reusing an ID with a conflicting fact fails.
5. Use `discover` for the latest revision, then `{"op":"revoke_source","id":"replace","revision":2}` to stop deliveries and disable dependent subscriptions. Remove the relay and signing key separately.

The work journal holds up to 256 signals and is also limited by ledger size. It rejects overflow rather than overwriting history. A restart resumes pending runs; an interrupted running claim is marked **outcome unknown**, not silently repeated. Check downstream receipts before explicit replay. Disabling, revoking or timing out cannot undo calls already sent.
