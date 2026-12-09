# Medousa architecture

Living documentation for system shape, component boundaries, and active roadmap.

**Product README:** [../README.md](../README.md)  
**Integrator docs (canonical):** [../docs/README.md](../docs/README.md)  
**Active roadmap:** [ROADMAP.md](ROADMAP.md)  
**Architecture decisions (ADRs):** [../docs/architecture/decisions/README.md](../docs/architecture/decisions/README.md)  
**Historical milestone plans:** [archive/README.md](archive/README.md)

> Integrator-facing HTTP/SDK guides live in **`docs/`**. This folder holds turn runtime internals, component boundaries, and living epics.

---

## Start here

| Doc | Purpose |
|-----|---------|
| [turn-runtime-and-lanes.md](turn-runtime-and-lanes.md) | **Turn loop, FSM, host/worker bus, lanes, Specialists** |
| [sttp-native-prompt-and-chronological-turn-plan.md](sttp-native-prompt-and-chronological-turn-plan.md) | **Locked target: STTP-native policy composition and chronological prose/tool turns** |
| [coder-durability-memory-and-tool-surface.md](coder-durability-memory-and-tool-surface.md) | **Coder recovery, worktree STTP memory, and dynamic tools** |
| [typed-tool-contract-runtime-plan.md](typed-tool-contract-runtime-plan.md) | **Typed tool macro, catalog, mode envelopes, and hexagonal runtime migration** |
| [hardening/README.md](hardening/README.md) | **Security, correctness, performance, and architecture hardening program** |
| [component-engine.md](component-engine.md) | **Durable turn spine, `run_turn`, port traits (`medousa-engine`)** |
| [system-overview.md](system-overview.md) | End-to-end system shape |
| [interaction-and-state-model.md](interaction-and-state-model.md) | Who owns what state |
| [enterprise-architecture-and-flow-guide.md](enterprise-architecture-and-flow-guide.md) | Topology, flows, accountability framing |
| [component-daemon.md](component-daemon.md) | Engine HTTP API, persistence |
| [component-cli.md](component-cli.md) | `medousa` CLI |
| [component-tui.md](component-tui.md) | Terminal workspace |
| [component-mcp-gateway.md](component-mcp-gateway.md) | MCP Client gateway |

---

## Diagrams

- [medousa-state.mmd](medousa-state.mmd) — turn FSM
- [medousa-prompt.mmd](medousa-prompt.mmd) — interactive turn + SSE
- [MedousaFlow.mmd](MedousaFlow.mmd) — clients → engine → persistence
- [medousa-client-transport.mmd](medousa-client-transport.mmd) — SDK + Tauri transport
- [medousa-artifact-lifecycle.mmd](medousa-artifact-lifecycle.mmd) — artifact revisions
- [medousa-interactive-stream.mmd](medousa-interactive-stream.mmd) — POST turn → SSE → cancel

Shipped product features: [artifacts](../docs/engine/artifacts.md), [mobile shell](../docs/apps/medousa-home.md), [presentations library](../docs/cookbook/artifacts-and-presentations.md)

---

## Shipped runtime & identity (reference)

| Doc | Topic |
|-----|--------|
| [identity-manuscripts-and-recall-plan.md](identity-manuscripts-and-recall-plan.md) | Specialists (YAML manuscripts), ranked digest, recall |
| [centralized-agent-runtime-roadmap.md](centralized-agent-runtime-roadmap.md) | One turn engine across surfaces (Ph 0–4 ✅; engine hardening ✅) |
| [component-engine.md](component-engine.md) | `medousa-engine` crate — durable spine, ports |
| [durable-turn-worker-plan.md](durable-turn-worker-plan.md) | Durable Stasis worker jobs |
| [worker-continuity-plan.md](worker-continuity-plan.md) | Host→worker continuity bundle (Ph A ✅) |
| [context-lanes-and-scratchpad-plan.md](context-lanes-and-scratchpad-plan.md) | Context pools (Ph 1–2 ✅) |

---

## Active epics & roadmaps

| Doc | Topic |
|-----|--------|
| [user-domain-graph-and-work-units-epic.md](user-domain-graph-and-work-units-epic.md) | **User domain graph and work units** — resource relationships, composable responsibilities, runtime coordination across agents and sessions, and existing-surface continuity |
| [coding-experience-epic.md](coding-experience-epic.md) | **Coding experience** — truthful language services, shared context, Terminal recovery, contextual commands, and complete workflow quality |
| [agent-conversation-bridges-plan.md](agent-conversation-bridges-plan.md) | **External agent conversations** — Muse over WhatsApp and Grok Bot over webhook routines, with daemon-owned state and scoped workshop access |
| [expressive-chat-media-ink-liquid-epic.md](expressive-chat-media-ink-liquid-epic.md) | **Expressive Chat** — pressure-first ink, drawing in chat, generated media, and durable interactive Liquid recipes/timers |
| [hardening/README.md](hardening/README.md) | **Repo-wide hardening** — authority containment, trustworthy state, bounded hot paths, and enforced architecture |
| [sttp-native-prompt-and-chronological-turn-plan.md](sttp-native-prompt-and-chronological-turn-plan.md) | **STTP + chronological turns** — compact compiled policy, explicit completion, ordered streaming/persistence/client presentation |
| [agent-runtime-modes-plan.md](agent-runtime-modes-plan.md) | **Agent runtime modes** — General parity, mode transitions, and Medousa Coder |
| [ios-embedded-daemon-plan.md](ios-embedded-daemon-plan.md) | **iOS embedded daemon** — daemon-owned mobile work, local-root client access, and authenticated daemon peers |
| [browser-wasm-pwa-epic.md](browser-wasm-pwa-epic.md) | **Browser WASM workshop** — Personal workshop in a tab: IndexedDB, OPFS, grapheme-wasm, Iroh relay |
| [ios-siri-app-intents-roadmap.md](ios-siri-app-intents-roadmap.md) | **Siri + Apple Intelligence** — App Intents, entities, onscreen context, typed actions, and Visual Intelligence |
| [daemon-owned-oci-work-environments-epic.md](daemon-owned-oci-work-environments-epic.md) | **Delegated OCI work environments** — Stasis placement, daemon-owned execution locality, durable checkpoints, and cross-daemon reconciliation |
| [ios-embedded-phase0-baseline.md](ios-embedded-phase0-baseline.md) | **iOS embedded daemon Phase 0** — target/link gate, pre-embedding size/startup baseline, and Keychain proof |
| [typed-tool-contract-runtime-plan.md](typed-tool-contract-runtime-plan.md) | **Typed tool contracts** — stateful macro, catalog/policy split, mode metadata, and Stasis upstream path |
| [conversation-context-addressing-and-derivation-plan.md](conversation-context-addressing-and-derivation-plan.md) | **Conversation context** — durable entry coordinates, derivation/fork, remote materialization, and replication |
| [code-surface-bridge-plan.md](code-surface-bridge-plan.md) | **Code surface bridge** — Workshop-owned chrome, unified Review DiffStack, buffer polish |
| [plain-folders-editor-plan.md](plain-folders-editor-plan.md) | **Plain folders** — Open Folder/File and edit on disk without an undertaking; `/v1/folders` engine API and Code surface origins |
| [tui-home-workspace-parity-plan.md](tui-home-workspace-parity-plan.md) | **TUI ↔ Home workspace parity** — tmux panes, notes, code, review, chat over the same daemon |
| [workshop-and-automations-plan.md](workshop-and-automations-plan.md) | **Workshop + Automations** — W0–W5 (shipped); see [scripts-workbench-plan.md](scripts-workbench-plan.md) for W6 IA |
| [scripts-workbench-plan.md](scripts-workbench-plan.md) | **Scripts Workbench** — Automations authoring IDE, Capabilities rename, module/WASM split |
| [polish-and-package-plan.md](polish-and-package-plan.md) | **0.6 felt polish** — tone, wayfinding, interactions (capability era archived) |
| [operators-guide-docs-epic.md](operators-guide-docs-epic.md) | **Operator’s Guide** epic — product wiki in Home; P0 mom/product voice |
| [operators-guide-maintenance.md](operators-guide-maintenance.md) | **Guide maintenance** (contributors) — checklist, generate, ban list |
| [vault-editing-and-structured-notes-plan.md](vault-editing-and-structured-notes-plan.md) | **Library** — editing UX, kanban + database views in markdown |
| [ROADMAP.md](ROADMAP.md) | Current priorities (attachments, Iroh, distribution, …) |
| [iroh-p2p-pairing-plan.md](iroh-p2p-pairing-plan.md) | Encrypted phone ↔ desktop transport |
| [media-and-attachments-plan.md](media-and-attachments-plan.md) | Local chat attachments (P5) |
| [inference-profiles-and-model-catalog-plan.md](inference-profiles-and-model-catalog-plan.md) | **Inference profiles**, live model catalog, fallbacks, turn failure UX |
| [medousa-inference-runtime-epic.md](medousa-inference-runtime-epic.md) | **Medousa Inference Runtime** — cold lifecycle, resource governor, backend lab, small-model system |
| [inference-research-index.md](inference-research-index.md) | Living inference engine, optimization, model, and evaluation research ledger |
| [embedded-local-inference-plan.md](embedded-local-inference-plan.md) | Embedded Gemma engine |
| [desktop-distribution-plan.md](desktop-distribution-plan.md) | Signed app bundles |

Future / deferred (not blockers):

| Doc | Topic |
|-----|--------|
| [cognitive-identity-memory-plan.md](cognitive-identity-memory-plan.md) | Identity memory phases |
| [centralized-ingester-roadmap.md](centralized-ingester-roadmap.md) | Ingester |
| [outbox-channel-delivery-roadmap.md](outbox-channel-delivery-roadmap.md) | Channel delivery |
| [recurring-delivery-roadmap.md](recurring-delivery-roadmap.md) | Recurring delivery |
| [dlq-replay-turn-continuation-plan.md](dlq-replay-turn-continuation-plan.md) | DLQ replay |
| [tui-performance-target-plan.md](tui-performance-target-plan.md) | TUI performance |

---

## Code anchors

| Path | Role |
|------|------|
| `src/agent_runtime/` | Turn engine (orchestrator, FSM, workers, ledger) |
| `src/identity_manuscript.rs` | Specialist / manuscript loader |
| `src/cognitive_identity.rs` | Ranked digest + identity recall |
| `src/lib.rs` | Crate root, LLM resolution |
| `src/media_vision.rs` | Vision routing (→ registry in inference plan) |
| `src/workshop_env.rs` | Workshop LLM env / API key injection |
| `src/tools.rs` | Tool registry |
| `src/bin/medousa_daemon.rs` | Engine |
| `src/bin/medousa_tui.rs` | TUI |
| `crates/medousa-cli/src/medousa.rs` | Launcher and client commands |
| `src/bin/medousa/operator.rs` | Daemon maintenance commands |
| `src/user_profiles.rs` | Workshop profile registry |
| `src/locus_memory.rs` | Locus session scoping |
| `apps/medousa-home/` | Medousa app (Tauri + Svelte) |
