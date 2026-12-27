# Medousa — developer & integrator docs

The **[product README](../README.md)** is for humans downloading **Medousa** the app.
**[Using Medousa](guides/README.md)** is the end-user guide spine (getting started, packages, phone, peers, …).

This folder is for **engineers, operators, and teams** who want the same runtime without the UI — or who want to embed **Medousa Engine** next to existing workflows.

Doc conventions: [CONTRIBUTING-DOCS.md](CONTRIBUTING-DOCS.md)

Coder runtime: [Usage attribution and batch edits](engine/coder-efficiency.md).
Assistant runtime: [Batch-stop workers, jobs and follow-ups](engine/agent-tools.md#batch-stop-full-daemon).

## The two-layer product

| Layer | Audience | What you get |
|-------|----------|--------------|
| **Medousa** (app) | Everyone | Home-first onboarding, chat, vault, pairing — zero terminal |
| **Medousa Engine** (`medousa_daemon`) | Devs, corps, power users | Durable agent runtime, HTTP API, channels, MCP; offline brain via `medousa_local` |

**Same engine.** Your company doesn’t re-introduce a foreign stack — employees may already run Medousa at home; your product can speak the same protocol.

---

## Using Medousa (app users)

| Guide | You want to… |
|-------|----------------|
| [Getting started](guides/getting-started.md) | Download → welcome → first chat |
| [Native workshops](guides/native-workshops.md) | Connect concurrent daemons, identify chat sources, and choose independent view destinations without a global switch |
| [Native workspace: focused views and mixed desktops](guides/native-workspace.md) | Device-local workspace wallpaper, effects and shell materials, optional daemon-backed bot avatar shortcuts, + navigation customization, bot profiles, a live collaboration panel for delegated assignments, tool activity with intent and results, copyable chat tables and code blocks with wrapping, and mixed-content Workspace desktops with retained panes, split groups, tab transfer, zoom, and saved layouts; usable first-send chat, saved workshop defaults, Enter-to-send, provider-first model selection, nested chat history with workshop, activity time and turn counts, vault note lifecycle/search/roots, and project editing, language results, changes, tasks with ownership- and version-checked saves, a dedicated tabbed Terminal with a session sidebar, evidence-bound Forge Reviews, Calendar, and trusted-peer text messaging |
| [Open a plain folder in native Code](guides/native-workspace.md#open-a-plain-folder-no-undertaking) | Edit and save workshop text files without creating an undertaking |
| [Data Workbench preview](guides/data-workbench.md) | Browse SQLite files, SQL Server, or PostgreSQL in Native, and let a Bot query one |
| [Models and agent sources](guides/models-and-agent-sources.md) | Choose runtimes, models, ChatGPT provider sign-in in both desktop apps, Teacher learning actions, and reply narration in chat |
| [Bots](guides/bots.md) | Create Bots, continue their memory, and exchange messages between native agent chats across paired workshops |
| [Spotlight Activity](guides/spotlight-activity.md) | Follow workshop tasks, agents, code commands, and scheduled runs |
| [Spotlight conversations](guides/spotlight-conversations.md) | Address conversations, attach screenshots and resources, and make wireframes without leaving Spotlight |
| [Reviews](guides/reviews.md) | Review Forge changes and PRs, and recover a legacy integration target without bypassing fresh review |
| [Assistant terminal](guides/assistant-terminal.md) | Run assistant shell commands and understand local credential storage |
| [Packages](guides/packages.md) | Optional computer, coding, model, channel, and [MCP server permissions](guides/packages.md#manage-mcp-tools) |
| [Workshop & Automations](guides/workshop-and-automations.md) | Run list, schedule persistence, scheduled model selection, specialists, and Activity |
| [Phone pairing](guides/phone-pairing.md) | Name paired workshops, refresh stale connections, and add optional portals |
| [RNDR iPhone live chat](guides/rndr-ios-live-chat.md) | Pair a test workshop over Iroh and qualify send and resume on cellular |
| [RNDR iPhone fixture chat](guides/rndr-ios-fixture-chat.md) | Run the developer simulator demo and exercise chat recovery |
| [Siri and Shortcuts](guides/siri-and-shortcuts.md) | Continue the selected chat by voice or from an iPhone shortcut |
| [Medousa Live on iPhone](guides/medousa-live-ios.md) | Continuous in-app voice, controls, requirements, and preview limits |
| [Medousa Live in CarPlay](guides/medousa-carplay.md) | Development companion controls, setup, and qualification limits |
| [Peers & Nearby](guides/peers-and-nearby.md) | LAN / tunnel workshops and paired-worker session renewal |
| [SSH targets](guides/ssh-targets.md) | Connect servers, transfer files to Windows or POSIX hosts, and take over a live SSH session |
| [Memory & identity](guides/memory-and-identity.md) | Teach who you are |
| [Your profile in the native app](guides/profile.md) | Open your profile from the rail avatar, tell Medousa about you, and browse recent memories |
| [Notes and vaults](guides/notes-and-vaults.md) | Switch linked vaults, search across them, and discuss notes with separate context |
| [Files](guides/files.md) | Open and edit files; preview images, PDFs, and spreadsheets |
| [Context](guides/context.md) | Browse saved session memory and see how long runs continue under context pressure |
| [Chat sticky notes](guides/chat-sticky-notes.md) | Keep corrections, exact details, and follow-ups hot across turns |
| [Agent work in chat](guides/agent-work-in-chat.md) | Follow agent exchanges from the composer or inline handoffs, with explicit approval boundaries |
| [Channels](guides/channels.md) | Telegram, Discord, Slack, WhatsApp |
| [External agent conversations](guides/provider-conversations.md) | Find and connect named agents from Sessions or Spotlight through WhatsApp, Slack, or a webhook |
| [Instinct Agent](guides/instinct-agent.md) | WhatsApp conversations and scoped HTTPS API access |
| [Dots](guides/dots.md) | Slack conversations and scoped workshop access |
| [VS Code](guides/vscode.md) | Medousa chat, editor context, and workshop sessions in VS Code |
| [Neovim](guides/neovim.md) | Keyboard-first coding room with contextual chat and safe code application |
| [Obsidian](guides/obsidian.md) | Vault-native Medousa chat and bounded note context |
| [Browser](guides/browser.md) | Use the native macOS device browser, choose governed workshop worlds, review activity, or use the Chromium companion |
| [Web in Medousa](guides/web-in-medousa.md) | Choose a workshop or device browser, take control, and keep identities separate |
| [Secure credential handoff](guides/secure-credential-handoff.md) | Give OpenShell or Grapheme an API key without putting it in chat |
| [Desktop companion](guides/desktop-companion.md) | Floating pet for addressed conversations, approvals, notes, Web, and views |
| [Desktop Spotlight](guides/desktop-spotlight.md) | Global launcher and reusable Chat, Create, and Code windows |
| [Create](guides/create.md) | Editable creative projects, contextual AI proposals, and image exports |
| [Drawing](guides/drawing.md) | Sketch inside notes or use a full drawing note |
| [Chat drawings and generated images](guides/chat-media-and-images.md) | Draw, generate, refine, revisit images, and inspect terminal-produced files |
| [Coding runtimes](guides/coding-runtimes.md) | Choose a preferred coder, ordered fallbacks, and follow assigned work |
| [Interactive recipes](guides/interactive-recipes.md) | Follow guided recipes/procedures with durable step timers |
| [Saved artifacts](guides/artifacts.md) | Find and show earlier HTML artifacts in chat; native preview support |
| [Undertakings & ForgeLens](guides/undertakings.md) | Cross-repository Work Units, current checkout and isolated assignments, Assistant review, comments, commits, pull requests |
| [Delegation approvals](guides/delegation-approvals.md) | Follow in-chat task receipts, the slim work/decision line, workshop activity counts, worker result delivery, and explicit delegation approvals |
| Full index | [guides/README.md](guides/README.md) |

---

## Start here (operators & integrators)

### Cookbook — run it yourself

| Guide | You want to… |
|-------|----------------|
| [Install & self-host](cookbook/install-and-self-host.md) | `install.sh`, setup, doctor, data paths |
| [Run event scripts](guides/event-scripts.md) | Run Grapheme on Forge, turn, CI and webhook events; dispatch Bot reviews |
| [Grapheme event preview](guides/grapheme-preview.md) | Check a saved script against a sample without running it |
| [Configuration reference](configuration-reference.md) | **All env vars** — LLM, MCP, Locus, grapheme, channels |
| [CLI & workspace](cookbook/cli-and-workspace.md) | Daemon control with the CLI and TUI, launcher commands, `start daemon --inference` |
| [Channels & chat commands](cookbook/channels-and-chat.md) | Discord, Telegram, Slack, WhatsApp, slash commands |
| [Skills & specialties](cookbook/skills-and-specialties.md) | Manuscripts, Hermes/Cursor/OpenClaw import |
| [Build from source](cookbook/build-from-source.md) | Cargo, Tauri dev, release builds, iPhone dev |
| [Benchmark Coder](guides/terminal-bench.md) | Normal daemon Coder mode through the Terminal-Bench 4.0 Harbor shim |
| [Integrate without the app](cookbook/integrate-without-the-app.md) | HTTP-only, jobs, ingest, MCP, corp patterns |
| [Mobile & LAN](cookbook/mobile-and-lan.md) | Phone pairing, iOS dev, workshop transport |
| [Peers, portals, and LAN sharing](cookbook/lan-discovery-and-sharing.md) | Portal vs peer, Iroh, Nearby toggle |
| [Wasmer workshop guest](cookbook/wasmer-workshop.md) | `wasmer run` package, Portal env, what stays on the daemon |
| [Custom chat UI](cookbook/custom-chat-ui.md) | Sessions, streaming, artifacts |
| [Artifacts](cookbook/artifacts-and-presentations.md) | HTML artifacts, Artifacts door, list-ui API |
| [Custom views & canvas](cookbook/custom-views-and-canvas.md) | Pinned dashboards Medousa builds for you |
| [Edit canvas layout](cookbook/canvas-layout-edit.md) | Reorder widgets, zones, mobile gestures |
| [Spotify & Apple Music widgets](cookbook/canvas-media-widgets.md) | Native media embeds on custom views |
| [Environment canvas (advanced)](cookbook/environment-canvas-advanced.md) | Operators: spec, presets, feeds, HTTP |
| [Vault & library](cookbook/vault-and-library.md) | Multi-root vault, wikilinks, external files |
| [Vault slides](cookbook/vault-slides.md) | Deck notes, washes, photo backgrounds, export |
| [Vault resumes](cookbook/vault-resume.md) | CV notes, skills matrix tables, PDF/Word pack |
| [Liquid markdown](cookbook/liquid-markdown.md) | Chart/card/report/slides fences |

### Engine — embed & scale

| Guide | You want to… |
|-------|----------------|
| [Engine overview](engine/README.md) | Why corps embed Medousa Engine, topology, trust model |
| [HTTP API reference](engine/http-api.md) | Full route tables |
| [Interactive streaming](engine/interactive-streaming.md) | Two-step turn + SSE events |
| [Artifacts](engine/artifacts.md) | Agent tools + HTTP commands |
| [Vault](engine/vault.md) | Notes API + cognition vault tools |
| [Plain folders](guides/plain-folders.md) | Native folder editor and disposable dry-run checklist |

| [Plain folders](engine/folders.md) | Daemon-side folder registration and direct-to-disk file operations |
| [Calendar](engine/calendar.md) | Personal `.ics` API + cognition calendar tools |
| [Workspace](engine/workspace.md) | Work board, feed, SSE |
| [Review providers](engine/review-providers.md) | Optional repository-host packages and the unified hosted-review API |
- [Creative document service](engine/creative-workspace.md) — project persistence, assets, transactions and proposal contracts (including the Create canvas UI).
| [Forge](engine/forge.md) | Undertaking custody (`/v1/forge`), leases, review |
| [Coordination](engine/coordination.md) | Owner-scoped native delegation approval and dispatch |
| [Work scopes and relationships](engine/work-units.md) | Durable user-domain intent, resource links, actor-bound inboxes, and correlated provider evidence through existing runtime tools |
| [External agent conversations](engine/external-conversations.md) | Muse, Grok Bot, Instinct, and Dots bridges, authenticated work participation, and exact work callbacks |
| [Coding engine](engine/coding-engine.md) | Language servers, project intelligence, safe edits |
| [Agent tools](engine/agent-tools.md) | Host/worker lanes, discover domains, terminal image-file viewing |
| [Runtime config](engine/runtime-config.md) | Inference profiles, stage routing |
| [Extensions](engine/extensions.md) | Grapheme, Locus, workflows, media, STT |
| [Architecture (deep)](../architecture/README.md) | Component boundaries; [daemon modules](architecture/daemon-modules.md), [turn runtime](../architecture/turn-runtime-and-lanes.md), [app chat core](architecture/app-chat-core.md), [roadmap](../architecture/ROADMAP.md) |

### SDK — Rust & Python clients

| Guide | You want to… |
|-------|----------------|
| [SDK overview](sdk/README.md) | Crates, quick start, Tauri pattern |
| [Python SDK](sdk/python.md) | `pip install`, async client, SSE streaming |
| [API reference](sdk/api-reference.md) | Every `MedousaClient` method |
| [Interactive streaming (SDK)](sdk/interactive-streaming.md) | Client-side SSE flow |
| [Transports](sdk/transports.md) | HTTP, Workshop, custom `Transport` |
| [Artifacts (SDK)](sdk/artifacts.md) | `runtime().artifact_*` |

### Apps

| Guide | Topic |
|-------|--------|
| [medousa-home](apps/medousa-home.md) | Tauri IPC, transport, store mapping, runtime boundaries, mobile shell |

### Setup guides & runbooks

| Guide | Topic |
|-------|--------|
| [MCP gateway setup](mcp-gateway-setup.md) | Tool servers, `mcp-gateway.toml` |
| [OpenShell handoff](openshell-handoff-setup.md) | Sandboxed skill execution |
| [Connection reliability](runbooks/connection-reliability.md) | SSE/workshop lifecycle |
| [Doctor & health](runbooks/doctor-and-health.md) | `medousa doctor`, probes |
| [Upgrade & data dir](runbooks/upgrade-and-data-dir.md) | `MEDOUSA_DATA_DIR`, multi-workshop |
| [Desktop browser isolation](runbooks/browser-isolation.md) | Capability, CSP, resource, and dependency-upgrade failures |
| [Forge scaling](runbooks/forge-scaling.md) | Queue saturation, slug/catalog repair, Git children, observation |

Full index: [runbooks/README.md](runbooks/README.md)

---

## Quick paths (power users & operators)

```bash
# Desktop app (Home) — download + open installer for this OS
curl -fsSL https://raw.githubusercontent.com/EntasisLabs/Medousa/main/scripts/install-app.sh | bash

# Engine / CLI components → ~/.local/bin
curl -fsSL https://raw.githubusercontent.com/EntasisLabs/Medousa/main/scripts/install.sh | bash
medousa start daemon --inference
medousa doctor
medousa doctor --local-engine
curl -s http://127.0.0.1:7419/health
```

App development: [Build from source](cookbook/build-from-source.md) · [medousa-home integrator doc](apps/medousa-home.md)

---

## Contributing

Implementation history: [`architecture/`](../architecture/). **Active work:** [`architecture/ROADMAP.md`](../architecture/ROADMAP.md). Shipped milestones: [`architecture/archive/`](../architecture/archive/). ADRs: [`docs/architecture/decisions/`](architecture/decisions/README.md).
