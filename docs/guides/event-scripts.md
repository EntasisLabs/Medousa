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

## Use agent tools from Grapheme

Run [inspect.graph](../../examples/grapheme/inspect.graph) from an admitted agent turn using `grapheme.invoke`. `medousa.tools(query: "cognition_store")` returns the matching tool names and input schemas from that turn’s registry. Use those names and ordinary tool arguments with `medousa.invoke`:

```graphql
query ReadNote {
  medousa.invoke(tool: "cognition_store_read", input: {action: "vault.read", path: "Notes/Example.md", intent: "Read example note"})
}
```

You get the same tool result or tool error as a direct call. Grapheme does not grant workspace access, an approval, or a client connection. A saved script or a raw `/v1/grapheme/run` request does not run as an agent and cannot use these functions. [compose.graph](../../examples/grapheme/compose.graph) shows the same interface for saved-script discovery.

## Approve an event script’s tool calls

Automatic runs use the subscription owner’s worker identity, not the enabling operator’s session or Coder checkout. In the direct owner `enable` request, set `approved_calls` to an array of exact `{ "tool": "...", "input": {...} }` calls. Discovery shows only the approved tools present in the registry. A different input, missing approval, expired subscription, or revoked credential denies the call. The tool can still deny an approved call under its own rules. Use non-secret arguments: approvals are saved with the subscription.

## Run the Reviewer → Coder workflow

For [review.graph](../../examples/grapheme/review.graph), save the script with `medousa`, `flow`, and `automation`; register its exact version and hash on `attempt_completed`. On `enable`, pass `approved_bots` as an object mapping the script's `Reviewer` and `Coder` aliases to your enrolled external-agent Bot IDs (the stable `bot_…` IDs, not display names). The approval is scoped to the enabled script revision; it does not grant a new Bot, checkout, or workshop permission.

`medousa.ask_bot` uses the event owner's identity and the existing Bot-backed job admission. The review script waits for the Reviewer: `CLEAN` creates an inbox notice, other completed review text goes to the Coder as attributed findings, and a missing approval or failed review stops the run. It never approves or applies the work. `medousa.ask_bot` is event-only; it is not channel `ingest`, which starts or resumes a channel conversation rather than selecting an enrolled Bot.

Previously saved `daemon.*` scripts retain their existing route-based behavior and checks. They are not automatically rewritten or granted agent-tool approvals. Keep using the exact saved revision until you explicitly migrate and enable the replacement.

## Turn and merge signals

Use `kind: "merged"` without a source for a proven integration. For `after_tool_loop` (orchestrator loop result) or `turn_ended` (committed interactive terminal event), add `source` to **register** with the exact session ID. For example:

```json
{"op":"register","id":"turns","kind":"turn_ended","source":"ses_example","script":{"id":"observe","version":1,"body_hash":"replace"}}
```

Use `query Observe { medousa.context() }` to record the event as the result. Existing scripts using `daemon.context()` can keep that spelling with the `daemon` module allowed. `fact.payload` includes `session_id`, `turn_id` and `ok`. Only enabled matching sessions are recorded. Avoid triggering more turns in the watched session. A failed signal write is logged, not reconstructed from the transcript.

## Approve a CI or webhook source

Use the same work-scoped automation envelope. This registers a receiver in Medousa; it doesn't edit GitHub settings or expose a public daemon.

1. Send `{"op":"discover"}` to inspect sources. Propose `{"op":"propose_source","kind":"github_ci","subject":"owner/repo"}` or `{"op":"propose_source","kind":"webhook","subject":"build"}`. Keep `source.id` and `source.revision`. An active reusable match returns the existing source.
2. For a new source, configure a unique random signing secret (at least 32 bytes) with the provider and in the daemon environment as `MEDOUSA_HOOK_<source.id>` using the exact 32 hex characters. Never put the key in a script. Review the subject before sending `{"op":"approve_source","id":"replace","revision":1,"expires_at":"2030-01-02T12:00:00Z","reusable":false}`. Replace the revision and use a future date within 30 days. Reusable approval permits multiple subscriptions for that work.
3. Register and enable the observing script above with the matching kind and `source` set to the approved ID. Configure a trusted native relay with `workshop.interact` to POST the **unchanged** body to `/v1/grapheme/hooks/{work_id}/{source_id}`. Forward `X-Hub-Signature-256: sha256=<hex HMAC-SHA256 of raw bytes>`. Keep daemon credentials on the relay, never at the provider.
4. For GitHub select completed `workflow_run` events; the exact repository, run ID, attempt, completed status and conclusion are required. Generic example: `{"id":"build-42","topic":"build","data":{"passed":true}}`. Keep raw requests within 256 KiB and stored facts within 8 KiB. Don't send secrets. A 204 acknowledges recording or an identical duplicate, not script completion. Inspect `events` then `history`; `fact.payload` contains the normalized CI fields or webhook object. Reusing an ID with a conflicting fact fails.
5. Use `discover` for the latest revision, then `{"op":"revoke_source","id":"replace","revision":2}` to stop deliveries and disable dependent subscriptions. Remove the relay and signing key separately.

The work journal holds up to 256 signals and is also limited by ledger size. It rejects overflow rather than overwriting history. A restart resumes pending runs; an interrupted running claim is marked **outcome unknown**, not silently repeated. Check downstream receipts before explicit replay. Disabling, revoking or timing out cannot undo calls already sent.
