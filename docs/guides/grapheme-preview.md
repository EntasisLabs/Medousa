# Check a saved Grapheme script against an event

These native full-daemon API calls **do not run a script**. They check a proposal and show the operations that would match a sample. No grant, registration, job, replay or subscription change is made. Existing saves and manual runs are unchanged.

1. `GET /v1/grapheme/catalog` (`workshop.read`) returns `workshop` and `modules`. Each manifest includes `module_id`, `version`, `abi`, `entrypoint`, `exported_ops` (including effects and schema references), `required_capabilities` and `limits`. This is the SDK plus the daemon's host overlay, not a list of grants or dynamically loaded sessions.
2. For example, use an existing saved script named `echo` containing `query Echo { core.echo(message: "ready") { message } }`. Get its exact `script.id`, `script.version` and `script.body_hash` from `GET /v1/grapheme/scripts/echo`. Use the full saved hash, not a hash of the displayed excerpt.
3. Both POSTs require `admin.execute` and `content.read`. Send JSON to `POST /v1/grapheme/preview/validate`, replacing the sample workshop, work ID and script fields:

```json
{
  "workshop":"auth_a", "work_id":"work-a", "subscriber":"review",
  "expected_revision":0, "after_seq":5,
  "predicate":{"accepted":{"disposition":null}},
  "script":{"id":"echo","version":1,"body_hash":"sha256:replace-with-real-hash"}
}
```

4. For `status: validated`, copy `plan.binding` and the unchanged proposal into `POST /v1/grapheme/preview/dry-run`. Use the same workshop and work in the v1 sample. Sequence 6 is strictly after 5.

```json
{
  "proposal":{
    "workshop":"auth_a", "work_id":"work-a", "subscriber":"review",
    "expected_revision":0, "after_seq":5,
    "predicate":{"accepted":{"disposition":null}},
    "script":{"id":"echo","version":1,"body_hash":"sha256:replace-with-real-hash"}
  },
  "binding":"sha256:replace-with-plan-binding",
  "event":{
    "version":1,"id":"work-a:6:accepted","workshop":"auth_a","work_id":"work-a",
    "origin":"forge","causation":"op-a","at":"2026-01-01T00:00:00Z",
    "fact":{"type":"forge.project.accepted","disposition":"branch_preserved"}
  }
}
```

Expect `status: preview`, `event_id`, `plan.revision: 1` and `plan.operations: ["core.echo"]`, not a computed message. A non-null disposition narrows the filter. Predicate `"merged"` instead requires a `forge.project.merged` fact with two distinct full nonzero Git OIDs (`old_oid`, `new_oid`) and an ID ending in `:merged`. No source, arguments or destination may be added to the event.

`status: denied` carries a `reason`, for example `no_match`, `not_allowed`, `missing_module`, `script_drift`, `binding_drift` or an `invalid_source` object with up to four compiler diagnostics (256 characters per message). Invalid wire input, missing credentials or busy workers can instead return HTTP errors. Revalidate after edits or policy/catalog changes. A binding is a reproducible checksum, **not** a signature or authorization. Work, cutoff and expected revision (0–63; zero for new) are hypothetical; no journal, live subscription or grant is consulted. The daemon checks its workshop identity, saved bytes and effective allowlist on each request.

The initial profile accepts one straight-line parameterless query with 1–16 pure `core` calls only. It rejects host calls, unresolved imports, aliases, control flow and grant references. Limits: 8 KiB requests, two concurrent checks, 4 KiB source, 32 opening delimiters and 64 operator characters (including literals), 32 saved module labels, 4 MiB index, 1 MiB policy file. Larger or unsupported scripts remain available through existing tools. Compilation uses Grapheme 0.12 in process, without a runtime session, simulation, host callbacks or an execution sandbox.
