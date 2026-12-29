//! Tool catalog introspection, immutable lane ceilings, and turn hints.

#[cfg(feature = "full-daemon")]
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

#[cfg(feature = "full-daemon")]
use crate::agent_runtime::prompt_prep::truncate_text_for_budget;
#[cfg(all(test, feature = "full-daemon"))]
use crate::agent_runtime::turn_worker::host_bus_tool_names;
#[cfg(feature = "full-daemon")]
use crate::session::ConversationTurn;

pub const COGNITION_TOOLS_DISCOVER: &str = "cognition_tools_discover";

pub const DEFAULT_TOOL_HINTS_BLOCK_CHARS: usize = 700;

static SESSION_SURFACE_FILES: Lazy<crate::session_storage::SessionFileStore> = Lazy::new(|| {
    crate::session_storage::SessionFileStore::new(
        crate::paths::medousa_data_dir().join("session_surfaces"),
        "json",
    )
});

/// Host console domains unlocked at session start (no `cognition_tools_discover` step).
pub const DEFAULT_HOST_AUTO_UNLOCK_DOMAINS: &[&str] = &["memory", "vault", "calendar", "computer"];

pub const CALENDAR_DOMAIN_TOOLS: &[&str] =
    &["cognition_calendar_query", "cognition_calendar_mutate"];

pub const BROWSER_HOST_AUTO_UNLOCK_DOMAIN: &str = "browser";

pub const ENVIRONMENT_HOST_AUTO_UNLOCK_DOMAIN: &str = "environment";

/// Host discover domain: environment spec, component canvas, context pointers.
pub const ENVIRONMENT_DOMAIN_TOOLS: &[&str] = &[
    "cognition_environment_wiki",
    "cognition_environment_get",
    "cognition_component_create",
    "cognition_environment_propose",
    "cognition_component_list",
    "cognition_environment_apply",
    "cognition_environment_activate_preset",
    "cognition_component_get",
    "cognition_component_update",
    "cognition_component_delete",
    "cognition_context_follow_pointer",
    "cognition_context_list_pointers",
    "cognition_intent_resolve",
    "cognition_feed_subscribe",
    "cognition_feed_publish",
    "cognition_layout_get",
    "cognition_layout_apply",
    "cognition_layout_reset",
    "cognition_environment_patch",
    "cognition_custom_view_doctor",
    "cognition_custom_view_compose",
];

/// Always-visible host console tools (~12+).
pub const HOST_BOOTSTRAP_TOOLS: &[&str] = &[
    COGNITION_TOOLS_DISCOVER,
    "cognition_capability",
    "cognition_schema",
    "cognition_runtime_query",
    "cognition_runtime_mutate",
    "cognition_tool_history_summary",
    "cognition_workshop_query",
    "cognition_workshop_mutate",
    "cognition_memory_query",
    "cognition_memory_mutate",
    "cognition_sticky_query",
    "cognition_sticky_mutate",
    "cognition_identity_query",
    "cognition_identity_mutate",
    "cognition_web_search",
    "cognition_grapheme_request_secret",
    "cognition_openshell_request_secret",
    "cognition_store_read",
    "cognition_store_write",
    "cognition_calendar_query",
    "cognition_calendar_mutate",
    "cognition_turn",
    "cognition_ui_present",
    "cognition_ui_build",
    "cognition_ui_scene",
    "cognition_image_generate",
];

/// Always-visible worker workshop tools.
pub const WORKER_BOOTSTRAP_TOOLS: &[&str] = &[
    COGNITION_TOOLS_DISCOVER,
    "cognition_turn",
    "cognition_capability",
    "cognition_schema",
    "cognition_runtime_query",
    "cognition_runtime_mutate",
    "cognition_web_search",
    "cognition_store_read",
    "cognition_store_write",
    "cognition_memory_query",
    "cognition_memory_mutate",
    "cognition_sticky_query",
    "cognition_sticky_mutate",
    "cognition_identity_query",
    "cognition_identity_mutate",
    "cognition_calendar_query",
    "cognition_calendar_mutate",
    "cognition_workshop_query",
    "cognition_workshop_mutate",
    "cognition_ui_build",
    "cognition_ui_scene",
    "cognition_ui_present",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSurfaceLane {
    Host,
    Worker,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionToolSurface {
    pub session_id: String,
    /// Legacy inert metadata retained for persisted-session compatibility.
    /// Model visibility is derived only from immutable allowlists.
    #[serde(default)]
    pub unlocked_domains: Vec<String>,
    #[serde(default)]
    pub discover_events: Vec<ToolDiscoverEvent>,
    pub updated_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDiscoverEvent {
    pub domain: String,
    pub lane: String,
    pub tool_count: usize,
    pub timestamp_utc: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ToolDomainCatalogEntry {
    pub domain: &'static str,
    pub summary: &'static str,
    pub tools: &'static [&'static str],
}

pub fn host_tool_domain_catalog() -> &'static [ToolDomainCatalogEntry] {
    static HOST: OnceLock<Vec<ToolDomainCatalogEntry>> = OnceLock::new();
    HOST.get_or_init(|| {
        vec![
            ToolDomainCatalogEntry {
                domain: "memory",
                summary: "Locus session memory — schema, calibrate, moods, store, recall",
                tools: &[
                    "cognition_memory_query",
                    "cognition_memory_mutate",
                ],
            },
            #[cfg(feature = "full-daemon")]
            ToolDomainCatalogEntry {
                domain: "data",
                summary: "Query a workshop database with an explicit Bot grant",
                tools: &["cognition_data"],
            },
            ToolDomainCatalogEntry {
                domain: "catalog",
                summary: "Inspect capabilities, manuscripts, saved Grapheme scripts",
                tools: &[
                    "cognition_capability",
                    "cognition_schema",
                    "cognition_manuscript_list",
                    "cognition_manuscript_resolve",
                    "cognition_store_read",
                    "cognition_store_write",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "runtime",
                summary: "Durable jobs, workflows, recurring schedules, delivery",
                tools: &[
                    "cognition_schema",
                    "cognition_runtime_query",
                    "cognition_runtime_mutate",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "execute",
                summary: "Short local diagnostics and commands through the operator-configured OS sandbox",
                tools: crate::tool_names::SHELL_COGNITION_TOOLS,
            },
            ToolDomainCatalogEntry {
                domain: "vault",
                summary: "Vault notes — list, read, write (tag runtime-learning for recall)",
                tools: &[
                    "cognition_store_read",
                    "cognition_store_write",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "calendar",
                summary: "Personal calendar (.ics) — list, create, update, delete, import, export",
                tools: CALENDAR_DOMAIN_TOOLS,
            },
            ToolDomainCatalogEntry {
                domain: "documents",
                summary: "Edit files: vault markdown or HTML presentations via cognition_store_read / cognition_store_write (action=vault.read|artifacts.write|…).",
                tools: &[
                    "cognition_store_read",
                    "cognition_store_write",
                    "cognition_ui_present",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "presentation",
                summary: if cfg!(feature = "full-daemon") { "Editable Create canvases/UI wireframes from screenshots: cognition_store_read/write creative.create|creative.read|creative.propose. Liquid chat embeds for chat; HTML artifacts via artifacts.read|artifacts.write|artifacts.present" } else { "Liquid chat embeds (markdown) first; cognition_ui_build for streaming scenes; HTML artifacts via cognition_store_read/write action=artifacts.read|artifacts.write|artifacts.present" },
                tools: &[
                    "cognition_ui_build",
                    "cognition_ui_scene",
                    "cognition_ui_present",
                    "cognition_store_read",
                    "cognition_store_write",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "media",
                summary: if cfg!(feature = "full-daemon") { if cfg!(feature = "full-daemon") {
                    "View workshop image files with cognition_image_view; generate raster photos, illustrations, and bitmap assets. Editable UI wireframes/designs use Create via cognition_store_write creative.create|creative.propose"
                } else {
                    "Generate raster photos, illustrations, and bitmap assets. Editable UI wireframes/designs use Create via cognition_store_write creative.create|creative.propose"
                } } else { "Generate raster photos, illustrations, and bitmap assets; editable wireframes require a Create-enabled workshop" },
                tools: &[
                    "cognition_image_generate",
                    #[cfg(feature = "full-daemon")]
                    "cognition_image_view",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "history",
                summary: "Read prior chats or drill into prior turn tool receipts",
                tools: &[
                    "cognition_chat_history_search",
                    "cognition_chat_history_read",
                    "cognition_tool_history_detail",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "remote_peers",
                summary: "Prepare Medousa Coder/Codex/Cursor/Hermes work on an exact authorized remote workshop for human approval",
                tools: &["cognition_peer_delegate"],
            },
            #[cfg(feature = "full-daemon")]
            ToolDomainCatalogEntry {
                domain: "peers",
                summary: "Discover local coders, delegate user-requested work through native admission, propose recommendations, and review exact handoff results",
                tools: &[
                    "cognition_active_work_discover",
                    "cognition_assistant_placement",
                    "cognition_peer_discover",
                    "cognition_peer_propose",
                    "cognition_peer_handoff",
                    "cognition_peer_review",
                    "cognition_agent_message",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "identity",
                summary: "Identity graph inspect and commit (operator-gated writes)",
                tools: &[
                    "cognition_identity_query",
                    "cognition_identity_mutate",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "skill",
                summary: "OpenShell / imported skill observe and propose",
                tools: &[
                    "cognition_skill_discover",
                    "cognition_skill_propose",
                    "cognition_openshell_status",
                    "cognition_openshell_request_secret",
                    "cognition_grapheme_request_secret",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "overlay",
                summary: "Propose manuscript overlay appendices (operator approves)",
                tools: &[
                    "cognition_manuscript_overlay_propose",
                    "cognition_manuscript_overlay_list",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "browser",
                summary: "Agent Browser fetch/snapshot/act on shared Web tab (requires supports_browser_host client)",
                tools: &[
                    "cognition_browser_fetch",
                    "cognition_browser_snapshot",
                    "cognition_browser_act",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "computer",
                summary: "Daemon-owned native computer observation and exact-ref actions",
                tools: &[
                    "cognition_computer_snapshot",
                    "cognition_computer_act",
                ],
            },
            ToolDomainCatalogEntry {
                domain: ENVIRONMENT_HOST_AUTO_UNLOCK_DOMAIN,
                summary: "Home environment — surfaces, chrome, persistent components, context pointers",
                tools: ENVIRONMENT_DOMAIN_TOOLS,
            },
        ]
    })
    .as_slice()
}

pub fn worker_tool_domain_catalog() -> &'static [ToolDomainCatalogEntry] {
    static WORKER: OnceLock<Vec<ToolDomainCatalogEntry>> = OnceLock::new();
    WORKER.get_or_init(|| {
        vec![
            #[cfg(feature = "full-daemon")]
            ToolDomainCatalogEntry {
                domain: "detamu",
                summary: "Detamu world-model — repo snapshots at commit OIDs (status/files/impact/Code AVEC)",
                tools: crate::detamu_tools::DETAMU_COGNITION_TOOLS,
            },
            #[cfg(feature = "full-daemon")]
            ToolDomainCatalogEntry {
                domain: "coding",
                summary: "Workshop shared shell sessions (opt-in). Read/patch files with cognition_store_read/write action=code.read|code.write.",
                tools: crate::coding_tools::CODING_COGNITION_TOOLS,
            },
            #[cfg(feature = "full-daemon")]
            ToolDomainCatalogEntry {
                domain: "messages",
                summary: "Manage named messaging groups of active workers and Coders, or exchange messages with native chats and Bots",
                tools: &["cognition_agent_message"],
            },
            ToolDomainCatalogEntry {
                domain: "execute",
                summary: "Run resolved capabilities, Grapheme scripts, MCP invokes",
                tools: &[
                    "cognition_capability",
                    "cognition_schema",
                    "cognition_web_search",
                    "cognition_shell_status",
                    "cognition_shell_run",
                    "cognition_code_hover",
                    "cognition_code_definition",
                    "cognition_code_diagnostics",
                    "cognition_code_symbols",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "discover",
                summary: "Capability/Grapheme discovery when handoff lacks resolution",
                tools: &["cognition_capability", "cognition_schema"],
            },
            ToolDomainCatalogEntry {
                domain: "memory",
                summary: "Workshop memory ritual tools",
                tools: &[
                    "cognition_memory_query",
                    "cognition_memory_mutate",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "identity",
                summary: "Identity graph inspect and remember",
                tools: &[
                    "cognition_identity_query",
                    "cognition_identity_mutate",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "runtime",
                summary: "Durable jobs, workflows, recurring schedules, delivery",
                tools: &[
                    "cognition_schema",
                    "cognition_runtime_query",
                    "cognition_runtime_mutate",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "vault",
                summary: "Vault read/search/write for workshop notes and journal articles",
                tools: &[
                    "cognition_store_read",
                    "cognition_store_write",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "calendar",
                summary: "Personal calendar (.ics) for workshop scheduling",
                tools: CALENDAR_DOMAIN_TOOLS,
            },
            ToolDomainCatalogEntry {
                domain: "openshell",
                summary: "Sandbox skill probe and run",
                tools: &[
                    "cognition_openshell_status",
                    "cognition_openshell_sandbox_run",
                    "cognition_skill_discover",
                    "cognition_skill_propose",
                    "cognition_skill_probe",
                ],
            },
            ToolDomainCatalogEntry {
                domain: "scripts",
                summary: "Save/load reusable Grapheme scripts via cognition_store_read/write action=scripts.read|scripts.write",
                tools: &[
                    "cognition_store_read",
                    "cognition_store_write",
                ],
            },
            ToolDomainCatalogEntry {
                domain: ENVIRONMENT_HOST_AUTO_UNLOCK_DOMAIN,
                summary: "Home environment — surfaces, chrome, persistent components, context pointers",
                tools: ENVIRONMENT_DOMAIN_TOOLS,
            },
            ToolDomainCatalogEntry {
                domain: "presentation",
                summary: "Liquid chat embeds (markdown) first; ui_build for streaming scenes; HTML artifacts via cognition_store_read/write action=artifacts.read|artifacts.write|artifacts.present",
                tools: &[
                    "cognition_ui_build",
                    "cognition_ui_scene",
                    "cognition_ui_present",
                    "cognition_store_read",
                    "cognition_store_write",
                ],
            },
            ToolDomainCatalogEntry {
                domain: BROWSER_HOST_AUTO_UNLOCK_DOMAIN,
                summary: "Agent Browser fetch/snapshot/act on shared Web tab (requires supports_browser_host client)",
                tools: &[
                    "cognition_browser_fetch",
                    "cognition_browser_snapshot",
                    "cognition_browser_act",
                ],
            },
        ]
    })
    .as_slice()
}

/// Domains unlocked when a bound workshop starts (execution lane for Home).
pub const BOUND_WORKSHOP_AUTO_UNLOCK_DOMAINS: &[&str] = &[
    "environment",
    "presentation",
    "execute",
    "discover",
    "vault",
    "calendar",
    "memory",
];

pub fn domain_catalog(lane: ToolSurfaceLane) -> &'static [ToolDomainCatalogEntry] {
    match lane {
        ToolSurfaceLane::Host => host_tool_domain_catalog(),
        ToolSurfaceLane::Worker => worker_tool_domain_catalog(),
    }
}

pub fn bootstrap_tools(lane: ToolSurfaceLane) -> &'static [&'static str] {
    match lane {
        ToolSurfaceLane::Host => HOST_BOOTSTRAP_TOOLS,
        ToolSurfaceLane::Worker => WORKER_BOOTSTRAP_TOOLS,
    }
}

/// Unlock memory + vault + calendar on host console turns so ritual/write tools are callable without discover.
pub fn ensure_host_session_tool_defaults(session_id: &str) {
    let _ = unlock_session_domains(
        session_id,
        ToolSurfaceLane::Host,
        DEFAULT_HOST_AUTO_UNLOCK_DOMAINS,
    );
}

/// Unlock environment/canvas domain when the connected client can render UI artifacts (Home).
pub fn ensure_environment_domain_for_ui_clients(session_id: &str, supports_ui_artifacts: bool) {
    if supports_ui_artifacts {
        let _ = unlock_session_domains(
            session_id,
            ToolSurfaceLane::Host,
            &[ENVIRONMENT_HOST_AUTO_UNLOCK_DOMAIN],
        );
    }
}

/// Unlock browser domain when the connected client advertises Agent Browser Host.
pub fn ensure_browser_domain_for_capable_clients(session_id: &str, supports_browser_host: bool) {
    if supports_browser_host {
        let _ = unlock_session_domains(
            session_id,
            ToolSurfaceLane::Host,
            &[BROWSER_HOST_AUTO_UNLOCK_DOMAIN],
        );
    }
}

/// Unlock browser domain on the worker lane (bound workshop / Home execution).
pub fn ensure_worker_browser_domain_for_capable_clients(
    session_id: &str,
    supports_browser_host: bool,
) {
    if supports_browser_host {
        let _ = unlock_session_domains(
            session_id,
            ToolSurfaceLane::Worker,
            &[BROWSER_HOST_AUTO_UNLOCK_DOMAIN],
        );
    }
}

/// Unlock environment/canvas domain on the worker lane when the client renders UI artifacts.
pub fn ensure_worker_environment_domain_for_ui_clients(
    session_id: &str,
    supports_ui_artifacts: bool,
) {
    if supports_ui_artifacts {
        let _ = unlock_session_domains(
            session_id,
            ToolSurfaceLane::Worker,
            &[ENVIRONMENT_HOST_AUTO_UNLOCK_DOMAIN],
        );
    }
}

/// Auto-unlock execution domains when entering a bound workshop on the worker lane.
pub fn ensure_bound_workshop_session_tool_defaults(session_id: &str) {
    let _ = unlock_session_domains(
        session_id,
        ToolSurfaceLane::Worker,
        BOUND_WORKSHOP_AUTO_UNLOCK_DOMAINS,
    );
}

/// Unlock the opt-in coding domain (read/patch/session shell) for a session.
/// Callers gate this on manuscript / Forge `work_id` / Settings — never default.
pub fn ensure_coding_domain_for_session(session_id: &str) {
    let _ = unlock_session_domains(session_id, ToolSurfaceLane::Worker, &["coding"]);
}

/// Unlock the opt-in Detamu world-model domain for a session.
/// Callers gate this on manuscript / Forge `work_id` / Settings — never default.
pub fn ensure_detamu_domain_for_session(session_id: &str) {
    let _ = unlock_session_domains(session_id, ToolSurfaceLane::Worker, &["detamu"]);
}

pub fn load_session_tool_surface(session_id: &str) -> SessionToolSurface {
    let parsed_session_id = crate::session_storage::SessionId::parse(session_id).ok();
    if let Some(session_id) = parsed_session_id
        && let Ok(raw) = SESSION_SURFACE_FILES.read(&session_id)
        && let Ok(mut surface) = serde_json::from_slice::<SessionToolSurface>(&raw)
    {
        surface.session_id = session_id.to_string();
        return surface;
    }
    SessionToolSurface {
        session_id: session_id.to_string(),
        unlocked_domains: Vec::new(),
        discover_events: Vec::new(),
        updated_at_utc: Utc::now(),
    }
}

/// Remove persisted per-session tool surface (MCP servers, allowlists, etc.).
pub fn delete_session_tool_surface(session_id: &str) -> Result<(), String> {
    let session_id =
        crate::session_storage::SessionId::parse(session_id).map_err(|error| error.to_string())?;
    SESSION_SURFACE_FILES
        .remove(&session_id)
        .map_err(|error| error.to_string())?;
    if SESSION_SURFACE_FILES
        .contains(&session_id)
        .map_err(|error| error.to_string())?
    {
        return Err("tool surface remains after deletion".to_string());
    }
    Ok(())
}

pub fn save_session_tool_surface(surface: &SessionToolSurface) -> Result<(), String> {
    let (session_id, _mutation) =
        crate::session_deletion::acquire_mutation_for_str(&surface.session_id)?;
    let mut surface = surface.clone();
    surface.updated_at_utc = Utc::now();
    let raw = serde_json::to_vec_pretty(&surface).map_err(|err| err.to_string())?;
    SESSION_SURFACE_FILES
        .atomic_write(&session_id, &raw)
        .map_err(|err| err.to_string())
}

pub fn unlock_session_domains(
    session_id: &str,
    lane: ToolSurfaceLane,
    domains: &[&str],
) -> Result<SessionToolSurface, String> {
    let mut surface = load_session_tool_surface(session_id);
    for domain in domains {
        let normalized = domain.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            continue;
        }
        if !domain_catalog(lane)
            .iter()
            .any(|entry| entry.domain == normalized)
        {
            return Err(format!("unknown tool domain for lane: {normalized}"));
        }
        if !surface.unlocked_domains.iter().any(|d| d == &normalized) {
            surface.unlocked_domains.push(normalized.clone());
        }
    }
    save_session_tool_surface(&surface)?;
    Ok(surface)
}

pub fn discover_session_domain(
    session_id: &str,
    lane: ToolSurfaceLane,
    domain: &str,
) -> Result<(SessionToolSurface, Vec<String>), String> {
    let catalog = domain_catalog(lane)
        .iter()
        .find(|entry| entry.domain == domain.trim().to_ascii_lowercase())
        .ok_or_else(|| format!("unknown domain: {domain}"))?;

    let tools = catalog
        .tools
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();

    let mut surface = load_session_tool_surface(session_id);
    surface.discover_events.push(ToolDiscoverEvent {
        domain: catalog.domain.to_string(),
        lane: match lane {
            ToolSurfaceLane::Host => "host",
            ToolSurfaceLane::Worker => "worker",
        }
        .to_string(),
        tool_count: tools.len(),
        timestamp_utc: Utc::now(),
    });
    save_session_tool_surface(&surface)?;

    Ok((surface, tools))
}

pub fn effective_tool_names(
    _session_id: &str,
    _lane: ToolSurfaceLane,
    full_allowlist: &HashSet<String>,
) -> HashSet<String> {
    full_allowlist.clone()
}

#[cfg(feature = "full-daemon")]
pub fn build_tool_hints_block(
    _catalog: &crate::typed_tools::ToolCatalog,
    _session_id: &str,
    prompt: &str,
    turns: &[ConversationTurn],
    char_budget: usize,
) -> String {
    let mut lines = vec![
        format!(
            "domains={}",
            host_tool_domain_catalog()
                .iter()
                .map(|entry| entry.domain)
                .collect::<Vec<_>>()
                .join(",")
        ),
        format!("catalog_tool={COGNITION_TOOLS_DISCOVER}"),
    ];

    let ranked = rank_hint_domains(prompt, turns);
    if !ranked.is_empty() {
        lines.push(format!(
            "relevant_domains={}",
            ranked.into_iter().take(3).collect::<Vec<_>>().join(",")
        ));
    }

    let body = truncate_text_for_budget(&lines.join("\n"), char_budget);
    if body.trim().is_empty() {
        return String::new();
    }
    format!("[MEDOUSA_TOOL_HINTS]\n{body}")
}

#[cfg(feature = "full-daemon")]
fn rank_hint_domains(prompt: &str, turns: &[ConversationTurn]) -> Vec<String> {
    let prompt_lower = prompt.to_ascii_lowercase();
    let mut scores: HashMap<&'static str, i32> = HashMap::new();

    let bump = |scores: &mut HashMap<&'static str, i32>, domain: &'static str, amount: i32| {
        *scores.entry(domain).or_default() += amount;
    };

    #[cfg(feature = "full-daemon")]
    if contains_any(
        &prompt_lower,
        &[
            "database",
            "sql query",
            "data workbench",
            "postgresql",
            "sqlite",
        ],
    ) {
        bump(&mut scores, "data", 3);
    }
    if contains_any(
        &prompt_lower,
        &["memory", "calibrate", "avec", "mood", "locus"],
    ) {
        bump(&mut scores, "memory", 3);
    }
    if contains_any(
        &prompt_lower,
        &[
            "capability",
            "manuscript",
            "module",
            "grapheme",
            "script",
            "research",
        ],
    ) {
        bump(&mut scores, "catalog", 3);
    }
    if contains_any(
        &prompt_lower,
        &[
            "workflow",
            "job",
            "cron",
            "schedule",
            "recurring",
            "enqueue",
        ],
    ) {
        bump(&mut scores, "runtime", 3);
    }
    if contains_any(
        &prompt_lower,
        &[
            "shell",
            "terminal",
            "command line",
            "run a command",
            "disk space",
            "free space",
            "storage usage",
            "memory usage",
            "ram usage",
            "running process",
            "running processes",
            "process list",
            "system logs",
            "log file",
            "git status",
            "run tests",
            "test suite",
            "build failed",
            "compile failed",
        ],
    ) {
        bump(&mut scores, "execute", 4);
    }
    if contains_any(&prompt_lower, &["vault", "note", "journal", "learning"]) {
        bump(&mut scores, "vault", 3);
    }
    if contains_any(
        &prompt_lower,
        &[
            "calendar",
            "meeting",
            "event",
            "appointment",
            "ics",
            "schedule",
        ],
    ) {
        bump(&mut scores, "calendar", 3);
    }
    if contains_any(
        &prompt_lower,
        &["identity", "contact", "preference", "remember"],
    ) {
        bump(&mut scores, "identity", 2);
    }
    if contains_any(&prompt_lower, &["skill", "openshell", "sandbox"]) {
        bump(&mut scores, "skill", 2);
    }
    if contains_any(&prompt_lower, &["worker", "spawn", "delegate", "workshop"]) {
        bump(&mut scores, "catalog", 2);
    }
    if contains_any(
        &prompt_lower,
        &[
            "canvas",
            "component",
            "environment",
            "surface",
            "pointer",
            "writing studio",
            "home layout",
            "fab",
            "chrome",
        ],
    ) {
        bump(&mut scores, ENVIRONMENT_HOST_AUTO_UNLOCK_DOMAIN, 4);
    }
    if contains_any(
        &prompt_lower,
        &[
            "use my computer",
            "on my screen",
            "desktop",
            "open the app",
            "click",
            "press the",
        ],
    ) {
        bump(&mut scores, "computer", 4);
    }

    #[cfg(feature = "full-daemon")]
    {
        let rows = crate::turn_slice::tool_history_summary_rows(
            turns,
            crate::turn_slice::DEFAULT_TOOL_HISTORY_SUMMARY_TURNS,
            None,
            None,
        );
        if !rows.is_empty() {
            bump(&mut scores, "history", 2);
        }
    }

    let mut ordered: Vec<_> = scores.into_iter().collect();
    ordered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    ordered
        .into_iter()
        .map(|(domain, _)| domain.to_string())
        .collect()
}

#[cfg(feature = "full-daemon")]
fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

#[cfg(feature = "full-daemon")]
pub fn handoff_implies_resolved_execution(
    capsule: Option<&crate::agent_runtime::turn_context::WorkerHandoffCapsule>,
) -> bool {
    capsule.is_some_and(|handoff| {
        !handoff.host_tool_digests.is_empty() || !handoff.relevant_slice_ids.is_empty()
    })
}

/// Workers that may write journal/vault notes should start with the vault domain unlocked.
#[cfg(feature = "full-daemon")]
pub fn worker_should_unlock_vault(
    task_prompt: &str,
    intent: crate::agent_runtime::turn_worker::TurnWorkerIntent,
) -> bool {
    use crate::agent_runtime::turn_worker::TurnWorkerIntent;
    if matches!(
        intent,
        TurnWorkerIntent::Research | TurnWorkerIntent::General
    ) {
        return true;
    }
    let prompt_lower = task_prompt.to_ascii_lowercase();
    contains_any(
        &prompt_lower,
        &[
            "vault",
            "journal",
            "article",
            "write",
            "note",
            "learning",
            "runtime-learning",
        ],
    )
}

#[cfg(all(test, feature = "full-daemon"))]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};

    fn surface_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn bootstrap_host_tools_are_small() {
        assert!(HOST_BOOTSTRAP_TOOLS.len() >= 8);
        // Two dedicated working-memory tools are always resident alongside permanent memory.
        assert!(HOST_BOOTSTRAP_TOOLS.len() <= 26);
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_sticky_query"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_sticky_mutate"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&COGNITION_TOOLS_DISCOVER));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_turn"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_identity_mutate"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_identity_query"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_calendar_query"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_calendar_mutate"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_workshop_query"));
        assert!(HOST_BOOTSTRAP_TOOLS.contains(&"cognition_workshop_mutate"));
        assert!(!HOST_BOOTSTRAP_TOOLS.contains(&"cognition_spawn_turn_worker"));
        assert!(!HOST_BOOTSTRAP_TOOLS.contains(&"cognition_turn_worker_status"));
    }

    #[test]
    fn environment_tools_are_worker_scoped() {
        let host = host_bus_tool_names();
        assert!(!host.contains("cognition_environment_propose"));
        assert!(!host.contains("cognition_component_create"));
        assert!(!host.contains("cognition_context_follow_pointer"));

        let worker = crate::agent_runtime::turn_worker::allowed_tool_names_for_intent(
            crate::agent_runtime::turn_worker::TurnWorkerIntent::General,
        );
        assert!(worker.contains("cognition_environment_propose"));
        assert!(worker.contains("cognition_component_create"));
        assert!(worker.contains("cognition_context_follow_pointer"));
    }

    #[test]
    fn ui_client_auto_unlocks_environment_domain() {
        let _guard = surface_test_lock();
        let session_id = format!("sess-env-{}", uuid::Uuid::new_v4().simple());
        let allow = host_bus_tool_names();
        let before = effective_tool_names(&session_id, ToolSurfaceLane::Host, &allow);
        assert!(!before.contains("cognition_environment_get"));

        ensure_environment_domain_for_ui_clients(&session_id, true);
        let surface = load_session_tool_surface(&session_id);
        assert!(
            surface
                .unlocked_domains
                .iter()
                .any(|domain| domain == ENVIRONMENT_HOST_AUTO_UNLOCK_DOMAIN)
        );
        let after = effective_tool_names(&session_id, ToolSurfaceLane::Host, &allow);
        assert!(!after.contains("cognition_environment_get"));
        assert!(!after.contains("cognition_environment_wiki"));
        assert!(!after.contains("cognition_component_create"));

        let _ = delete_session_tool_surface(&session_id);
    }

    #[test]
    fn ui_present_is_worker_scoped() {
        let host_allow = host_bus_tool_names();
        let host = effective_tool_names("sess-ui-present", ToolSurfaceLane::Host, &host_allow);
        assert!(!host.contains("cognition_ui_present"));

        let worker_allow = crate::agent_runtime::turn_worker::allowed_tool_names_for_intent(
            crate::agent_runtime::turn_worker::TurnWorkerIntent::General,
        );
        let worker =
            effective_tool_names("sess-ui-present", ToolSurfaceLane::Worker, &worker_allow);
        assert!(worker.contains("cognition_ui_present"));
    }

    #[test]
    fn ensure_bound_workshop_unlocks_environment_on_worker_lane() {
        let _guard = surface_test_lock();
        let session_id = format!("sess-bound-{}", uuid::Uuid::new_v4().simple());
        let mut allow = HashSet::new();
        for name in ENVIRONMENT_DOMAIN_TOOLS {
            allow.insert((*name).to_string());
        }
        allow.insert(COGNITION_TOOLS_DISCOVER.to_string());
        allow.insert("cognition_capability".to_string());

        ensure_bound_workshop_session_tool_defaults(&session_id);
        let after = effective_tool_names(&session_id, ToolSurfaceLane::Worker, &allow);
        assert!(after.contains("cognition_environment_get"));
        assert!(after.contains("cognition_environment_propose"));
        assert!(after.contains("cognition_capability"));

        let _ = delete_session_tool_surface(&session_id);
    }

    #[test]
    fn ensure_host_defaults_unlocks_memory_and_vault() {
        let _guard = surface_test_lock();
        let session_id = format!("sess-defaults-{}", uuid::Uuid::new_v4().simple());
        let allow = host_bus_tool_names();
        let before = effective_tool_names(&session_id, ToolSurfaceLane::Host, &allow);
        assert!(before.contains("cognition_store_read"));
        assert!(before.contains("cognition_store_write"));
        assert!(before.contains("cognition_calendar_query"));
        assert!(before.contains("cognition_calendar_mutate"));
        assert!(before.contains("cognition_skill_discover"));

        ensure_host_session_tool_defaults(&session_id);
        let after = effective_tool_names(&session_id, ToolSurfaceLane::Host, &allow);
        assert!(after.contains("cognition_store_read"));
        assert!(after.contains("cognition_store_write"));
        assert!(after.contains("cognition_memory_query"));
        assert!(after.contains("cognition_memory_mutate"));
        assert!(after.contains("cognition_calendar_query"));
        assert!(after.contains("cognition_calendar_mutate"));

        let _ = delete_session_tool_surface(&session_id);
    }

    #[test]
    fn discovery_state_does_not_change_effective_tools() {
        let _guard = surface_test_lock();
        let session_id = format!("sess-test-{}", uuid::Uuid::new_v4().simple());
        let allow = host_bus_tool_names();
        let before = effective_tool_names(&session_id, ToolSurfaceLane::Host, &allow);
        assert!(before.contains("cognition_memory_query"));
        assert!(before.contains("cognition_memory_mutate"));
        assert!(before.contains("cognition_identity_mutate"));
        assert!(before.contains("cognition_identity_query"));
        assert!(before.contains("cognition_calendar_query"));
        assert!(before.contains("cognition_calendar_mutate"));
        assert!(before.contains("cognition_skill_discover"));

        let (_surface, inspected) =
            discover_session_domain(&session_id, ToolSurfaceLane::Host, "skill").expect("inspect");
        assert!(inspected.contains(&"cognition_skill_discover".to_string()));
        let after = effective_tool_names(&session_id, ToolSurfaceLane::Host, &allow);
        assert_eq!(before, after);

        let _ = delete_session_tool_surface(&session_id);
    }

    #[test]
    fn host_catalog_exposes_sandboxed_execution() {
        let execute = host_tool_domain_catalog()
            .iter()
            .find(|entry| entry.domain == "execute")
            .expect("host execute domain");
        assert!(execute.tools.contains(&"cognition_shell_status"));
        assert!(execute.tools.contains(&"cognition_shell_run"));
    }

    #[test]
    fn data_workbench_is_discoverable_and_authorized() {
        let _guard = surface_test_lock();
        let session_id = format!("sess-data-{}", uuid::Uuid::new_v4().simple());
        let (_, tools) = discover_session_domain(&session_id, ToolSurfaceLane::Host, "data")
            .expect("discover Data Workbench");
        assert_eq!(tools, vec!["cognition_data".to_string()]);
        assert!(!HOST_BOOTSTRAP_TOOLS.contains(&"cognition_data"));
        let allow = host_bus_tool_names();
        assert!(
            effective_tool_names(&session_id, ToolSurfaceLane::Host, &allow)
                .contains("cognition_data")
        );
        assert!(
            rank_hint_domains("query my PostgreSQL database", &[]).contains(&"data".to_string())
        );
        let _ = delete_session_tool_surface(&session_id);
    }

    #[test]
    fn disk_diagnostics_rank_host_execution() {
        let ranked = rank_hint_domains("check what is taking so much disk space", &[]);
        assert_eq!(ranked.first().map(String::as_str), Some("execute"));
    }

    #[test]
    fn desktop_intent_ranks_native_computer_tools() {
        let ranked = rank_hint_domains("open the app on my desktop and click Continue", &[]);
        assert_eq!(ranked.first().map(String::as_str), Some("computer"));
    }
}
