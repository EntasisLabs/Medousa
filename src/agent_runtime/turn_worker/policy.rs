//! Worker intent → tool allowlists (Phase 1).

use std::collections::HashSet;

use crate::peer_execution_policy::TaskExecutionGrant;

/// Compile/deployment ceiling for the first mobile daemon foreground turn.
///
/// This list filters the daemon's existing tool registry. It neither registers
/// alternate implementations nor grants a Stasis capability or admits work.
/// The deployed daemon remains responsible for applying the authenticated
/// turn's narrower runtime policy.
pub const MOBILE_FOREGROUND_TOOL_CEILING: &[&str] = &[
    "cognition_grapheme_run",
    "cognition_memory_mutate",
    "cognition_memory_query",
    "cognition_turn",
    "cognition_utility_day_of_week",
    "cognition_utility_time_now",
    "cognition_utility_uuid",
    "cognition_image_generate",
];

/// Exact ceiling for work admitted from another authenticated daemon.
/// A task grant admits bounded compute, never ambient local authority.
pub const REMOTE_DELEGATED_TOOL_CEILING: &[&str] = &[
    "cognition_turn",
    "cognition_utility_day_of_week",
    "cognition_utility_time_now",
    "cognition_utility_uuid",
    "cognition_web_search",
];

pub fn remote_delegated_tool_ceiling() -> HashSet<String> {
    REMOTE_DELEGATED_TOOL_CEILING
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

/// Compile the concrete tool names authorized by the destination-issued task
/// grant. Records created before task grants existed retain the historical
/// safe assistant ceiling for compatibility.
pub fn remote_delegated_tool_ceiling_for_grant(
    grant: Option<&TaskExecutionGrant>,
) -> HashSet<String> {
    let Some(grant) = grant else {
        return remote_delegated_tool_ceiling();
    };
    if !grant.effective_tool_names.is_empty() {
        return grant.effective_tool_names.iter().cloned().collect();
    }
    let mut names = HashSet::new();
    for domain in &grant.effective_tool_domains {
        match domain.as_str() {
            "turn" => {
                names.insert("cognition_turn".to_string());
            }
            "utility" => {
                names.insert("cognition_utility_day_of_week".to_string());
                names.insert("cognition_utility_time_now".to_string());
                names.insert("cognition_utility_uuid".to_string());
            }
            "web" => {
                names.insert("cognition_web_search".to_string());
            }
            _ => {}
        }
    }
    names
}

pub fn mobile_foreground_tool_ceiling() -> HashSet<String> {
    MOBILE_FOREGROUND_TOOL_CEILING
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnWorkerIntent {
    MemoryAvecCalibrate,
    MemoryContext,
    Research,
    General,
    Coder,
}

impl TurnWorkerIntent {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "memory.avec_calibrate" | "avec_calibrate" | "avec.calibrate" => {
                Some(Self::MemoryAvecCalibrate)
            }
            "memory.context" | "memory_context" => Some(Self::MemoryContext),
            "research" | "delegate.research" | "web" | "websearch" => Some(Self::Research),
            "general" | "default" => Some(Self::General),
            "coder" | "code" | "delegate.coder" => Some(Self::Coder),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MemoryAvecCalibrate => "memory.avec_calibrate",
            Self::MemoryContext => "memory.context",
            Self::Research => "research",
            Self::General => "general",
            Self::Coder => "coder",
        }
    }
}

/// Minimum worker tool-loop rounds per intent when host config is lower (fallback floor).
pub fn max_worker_tool_rounds(intent: TurnWorkerIntent) -> usize {
    match intent {
        TurnWorkerIntent::MemoryAvecCalibrate => 12,
        TurnWorkerIntent::MemoryContext => 10,
        TurnWorkerIntent::Research => 10,
        TurnWorkerIntent::General => 10,
        TurnWorkerIntent::Coder => 16,
    }
}

pub fn allowed_tool_names_for_intent(intent: TurnWorkerIntent) -> HashSet<String> {
    let mut names = HashSet::new();
    let push = |names: &mut HashSet<String>, list: &[&str]| {
        for name in list {
            names.insert((*name).to_string());
        }
    };

    push(
        &mut names,
        &[
            "cognition_tools_discover",
            "cognition_agent_message",
            "cognition_utility_time_now",
            "cognition_utility_day_of_week",
            "cognition_utility_uuid",
        ],
    );

    match intent {
        TurnWorkerIntent::MemoryAvecCalibrate | TurnWorkerIntent::MemoryContext => {
            // Public identity primitives are injected via ensure_public_api.
        }
        TurnWorkerIntent::Research => {
            push(
                &mut names,
                &[
                    "cognition_capability",
                    "cognition_web_search",
                    "cognition_browser_fetch",
                    "cognition_browser_snapshot",
                    "cognition_browser_act",
                    "cognition_computer_snapshot",
                    "cognition_computer_act",
                    "cognition_openshell_status",
                    "cognition_openshell_sandbox_run",
                    "cognition_shell_status",
                    "cognition_shell_run",
                    "cognition_shell_session_run",
                    "cognition_shell_session_interrupt",
                    "cognition_code_hover",
                    "cognition_code_definition",
                    "cognition_code_diagnostics",
                    "cognition_code_symbols",
                    "cognition_skill_discover",
                    "cognition_skill_propose",
                    "cognition_skill_probe",
                ],
            );
            push(
                &mut names,
                &[
                    "cognition_ui_build",
                    "cognition_ui_scene",
                    "cognition_ui_present",
                ],
            );
            push(&mut names, crate::tool_bootstrap::ENVIRONMENT_DOMAIN_TOOLS);
        }
        TurnWorkerIntent::General => {
            push(
                &mut names,
                &[
                    "cognition_web_search",
                    "cognition_browser_fetch",
                    "cognition_browser_snapshot",
                    "cognition_browser_act",
                    "cognition_computer_snapshot",
                    "cognition_computer_act",
                    "cognition_capability",
                    "cognition_shell_status",
                    "cognition_shell_run",
                    "cognition_shell_session_run",
                    "cognition_shell_session_interrupt",
                    "cognition_code_hover",
                    "cognition_code_definition",
                    "cognition_code_diagnostics",
                    "cognition_code_symbols",
                    "cognition_ui_build",
                    "cognition_ui_scene",
                    "cognition_ui_present",
                ],
            );
            push(&mut names, crate::tool_bootstrap::ENVIRONMENT_DOMAIN_TOOLS);
        }
        TurnWorkerIntent::Coder => {
            #[cfg(feature = "full-daemon")]
            names.extend(crate::agent_runtime::coder_tools::coder_worker_tool_names());
        }
    }

    crate::public_api::ensure_public_api(&mut names);
    names
}

/// Tools exposed to the host (main) agent.
///
/// The host handles short, sandboxed diagnostics directly. Durable, parallel,
/// or independently scoped execution still belongs on a worker.
pub fn host_bus_tool_names() -> HashSet<String> {
    let mut names = HashSet::new();
    let push = |names: &mut HashSet<String>, list: &[&str]| {
        for name in list {
            names.insert((*name).to_string());
        }
    };

    push(
        &mut names,
        &[
            "cognition_tools_discover",
            "cognition_active_work_discover",
            "cognition_data",
            "cognition_assistant_placement",
            "cognition_peer_delegate",
            "cognition_peer_discover",
            "cognition_peer_propose",
            "cognition_peer_handoff",
            "cognition_peer_review",
            "cognition_agent_message",
            "cognition_utility_time_now",
            "cognition_utility_day_of_week",
            "cognition_utility_uuid",
        ],
    );

    push(
        &mut names,
        &[
            "cognition_manuscript_list",
            "cognition_manuscript_resolve",
            "cognition_tool_history_summary",
            "cognition_tool_history_detail",
            "cognition_chat_history_search",
            "cognition_chat_history_read",
        ],
    );

    push(
        &mut names,
        &["cognition_memory_query", "cognition_memory_mutate"],
    );

    push(
        &mut names,
        &[
            "cognition_schema",
            "cognition_runtime_query",
            "cognition_runtime_mutate",
        ],
    );

    push(
        &mut names,
        &[
            "cognition_web_search",
            "cognition_browser_fetch",
            "cognition_browser_snapshot",
            "cognition_browser_act",
            "cognition_computer_snapshot",
            "cognition_computer_act",
            "cognition_image_generate",
            "cognition_image_view",
        ],
    );

    // A quick local diagnostic should not require a worker round-trip. These
    // remain gated by the operator's Shell settings and sandbox charter at
    // invocation time.
    push(&mut names, crate::tool_names::SHELL_COGNITION_TOOLS);

    push(
        &mut names,
        &[
            "cognition_skill_discover",
            "cognition_skill_propose",
            "cognition_openshell_status",
            "cognition_openshell_request_secret",
            "cognition_grapheme_request_secret",
        ],
    );

    crate::public_api::ensure_public_api(&mut names);
    names
}

pub fn tool_allowed(name: &str, allowlist: &HashSet<String>) -> bool {
    crate::tool_aliases::tool_allowed_matches_with_legacy(name, allowlist)
}

pub fn worker_allowlist_for_intent_and_tools(
    intent: TurnWorkerIntent,
    manuscript_tools: &[String],
) -> HashSet<String> {
    let intent_allow = allowed_tool_names_for_intent(intent);
    if manuscript_tools.is_empty() {
        return intent_allow;
    }
    let mut names: HashSet<String> = manuscript_tools
        .iter()
        .filter(|tool| tool_allowed(tool, &intent_allow))
        .map(|tool| tool.to_string())
        .collect();
    crate::public_api::ensure_public_api(&mut names);
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_intents() {
        assert_eq!(
            TurnWorkerIntent::parse("memory.avec_calibrate"),
            Some(TurnWorkerIntent::MemoryAvecCalibrate)
        );
    }

    #[test]
    fn avec_intent_includes_calibrate() {
        let names = allowed_tool_names_for_intent(TurnWorkerIntent::MemoryAvecCalibrate);
        assert!(names.contains("cognition_memory_mutate"));
    }

    #[test]
    fn parses_research_intent() {
        assert_eq!(
            TurnWorkerIntent::parse("research"),
            Some(TurnWorkerIntent::Research)
        );
    }

    #[test]
    fn research_intent_includes_grapheme_discovery_tools() {
        let names = allowed_tool_names_for_intent(TurnWorkerIntent::Research);
        assert!(names.contains("cognition_memory_query"));
        assert!(names.contains("cognition_capability"));
        assert!(names.contains("cognition_ui_build"));
        assert!(names.contains("cognition_ui_scene"));
        assert!(names.contains("cognition_ui_present"));
        assert!(names.contains("cognition_store_write"));
        assert!(names.contains("cognition_environment_get"));
        assert!(!names.contains("cognition_memory_calibrate"));
        assert!(names.contains("cognition_identity_query"));
        assert!(names.contains("cognition_identity_mutate"));
        assert!(!names.contains("cognition_identity_recall"));
        assert!(!names.contains("cognition_identity_remember"));
        assert!(names.contains("cognition_openshell_status"));
        assert!(!names.contains("cognition_openshell_request_secret"));
        assert!(!names.contains("cognition_grapheme_request_secret"));
        assert!(names.contains("cognition_openshell_sandbox_run"));
        assert!(names.contains("cognition_skill_discover"));
        assert!(names.contains("cognition_skill_probe"));
        assert!(names.contains("cognition_store_write"));
        assert!(names.contains("cognition_calendar_query"));
        assert!(names.contains("cognition_calendar_mutate"));
        assert!(!names.contains("cognition_calendar_list"));
        assert!(!names.contains("cognition_calendar_create"));
        assert!(names.contains("cognition_memory_mutate"));
        assert!(names.contains("cognition_browser_snapshot"));
        assert!(names.contains("cognition_computer_snapshot"));
    }

    #[test]
    fn manuscript_allowlist_intersects_intent_tools() {
        let tools = vec![
            crate::public_api::COGNITION_IDENTITY_QUERY.to_string(),
            crate::public_api::COGNITION_MEMORY_QUERY.to_string(),
            "cognition_capability".to_string(),
            "cognition_spawn_turn_worker".to_string(),
        ];
        let allow = worker_allowlist_for_intent_and_tools(TurnWorkerIntent::Research, &tools);
        assert!(allow.contains("cognition_identity_query"));
        assert!(allow.contains("cognition_identity_mutate"));
        assert!(allow.contains("cognition_memory_query"));
        assert!(allow.contains("cognition_capability"));
        assert!(!allow.contains("cognition_spawn_turn_worker"));
        assert!(!allow.contains("cognition_workshop_steer"));
        assert!(!allow.contains("cognition_grapheme_run"));
    }

    #[test]
    fn host_handles_bounded_shell_without_expanding_to_heavy_execution() {
        let names = host_bus_tool_names();
        assert!(names.contains("cognition_memory_mutate"));
        assert!(names.contains("cognition_identity_query"));
        assert!(names.contains("cognition_identity_mutate"));
        assert!(!names.contains("cognition_identity_recall"));
        assert!(!names.contains("cognition_identity_remember"));
        assert!(!names.contains("cognition_identity_propose"));
        assert!(names.contains("cognition_runtime_query"));
        assert!(names.contains("cognition_runtime_mutate"));
        assert!(names.contains("cognition_schema"));
        assert!(names.contains("cognition_workshop_query"));
        assert!(names.contains("cognition_workshop_mutate"));
        assert!(!names.contains("cognition_spawn_turn_worker"));
        assert!(!names.contains("cognition_turn_worker_status"));
        assert!(!names.contains("cognition_turn_worker_cancel"));
        assert!(names.contains("cognition_capability"));
        assert!(!names.contains("cognition_job_enqueue"));
        assert!(!names.contains("cognition_runtime_workflow_run"));
        assert!(names.contains("cognition_store_read"));
        assert!(names.contains("cognition_calendar_query"));
        assert!(names.contains("cognition_calendar_mutate"));
        assert!(!names.contains("cognition_calendar_list"));
        assert!(!names.contains("cognition_calendar_create"));
        assert!(!names.contains("cognition_workshop_steer"));
        assert!(!names.contains("cognition_grapheme_run"));
        assert!(!names.contains("cognition_capability_invoke"));
        assert!(!names.contains("cognition_mcp_invoke"));
        assert!(names.contains("cognition_turn"));
        assert!(names.contains("cognition_tools_discover"));
        assert!(names.contains("cognition_web_search"));
        assert!(names.contains("cognition_browser_fetch"));
        assert!(names.contains("cognition_computer_snapshot"));
        assert!(names.contains("cognition_computer_act"));
        assert!(names.contains("cognition_shell_status"));
        assert!(names.contains("cognition_shell_run"));
        assert!(names.contains("cognition_openshell_request_secret"));
        assert!(names.contains("cognition_grapheme_request_secret"));
        assert!(!names.contains("cognition_environment_get"));
        assert!(!names.contains("cognition_ui_present"));
    }

    #[test]
    fn general_worker_includes_environment_tools() {
        let names = allowed_tool_names_for_intent(TurnWorkerIntent::General);
        assert!(names.contains("cognition_environment_get"));
        assert!(names.contains("cognition_component_create"));
        assert!(names.contains("cognition_turn"));
        assert!(names.contains("cognition_tools_discover"));
        assert!(names.contains("cognition_browser_snapshot"));
        assert!(names.contains("cognition_computer_act"));
    }

    #[test]
    fn mobile_ceiling_is_small_and_contains_only_existing_daemon_tools() {
        let names = mobile_foreground_tool_ceiling();
        assert_eq!(names.len(), MOBILE_FOREGROUND_TOOL_CEILING.len());
        for required in [
            "cognition_grapheme_run",
            "cognition_memory_query",
            "cognition_memory_mutate",
            "cognition_turn",
        ] {
            assert!(
                names.contains(required),
                "mobile ceiling missing {required}"
            );
        }
        for host_only in [
            "cognition_shell_run",
            "cognition_browser_act",
            "cognition_workshop_mutate",
            "cognition_job_enqueue",
        ] {
            assert!(
                !names.contains(host_only),
                "host-only tool leaked into mobile ceiling: {host_only}"
            );
        }
    }

    #[test]
    fn destination_grant_compiles_only_exact_named_tools() {
        let now = chrono::Utc::now();
        let mut grant = TaskExecutionGrant {
            schema_version: crate::peer_execution_policy::TASK_EXECUTION_GRANT_SCHEMA_VERSION,
            grant_id: "grant-1".to_string(),
            peer_device_id: "peer-1".to_string(),
            peer_pairing_id: "pairing-1".to_string(),
            authorization_role: None,
            origin_runtime_id: "runtime-origin".to_string(),
            destination_runtime_id: "runtime-destination".to_string(),
            parent_session_id: "session-1".to_string(),
            bot_id: None,
            work_id: "work-1".to_string(),
            correlation_id: "correlation-1".to_string(),
            worker_intent: "research".to_string(),
            project_id: None,
            work_environment_materialization: false,
            authorized_root_ref: None,
            authorized_secret_refs: Vec::new(),
            policy_revision: 2,
            policy_source: crate::peer_execution_policy::PeerExecutionPolicySource::Stored,
            requested_tool_domains: vec![
                "turn".to_string(),
                "utility".to_string(),
                "web".to_string(),
            ],
            effective_tool_domains: vec!["turn".to_string(), "utility".to_string()],
            requested_tool_names: vec![
                "cognition_shell_run".to_string(),
                "cognition_turn".to_string(),
                "cognition_web_search".to_string(),
            ],
            effective_tool_names: vec!["cognition_turn".to_string()],
            requested_world_ids: Vec::new(),
            effective_world_ids: Vec::new(),
            network_policy: crate::peer_execution_policy::PeerNetworkPolicy::WebOnly,
            issued_at: now,
            expires_at: Some(now + chrono::Duration::minutes(5)),
        };

        let names = remote_delegated_tool_ceiling_for_grant(Some(&grant));
        assert!(names.contains("cognition_turn"));
        assert!(!names.contains("cognition_utility_time_now"));
        assert!(!names.contains("cognition_web_search"));
        assert!(!names.contains("cognition_shell_run"));

        grant.effective_tool_names.clear();
        grant.effective_tool_domains = vec!["turn".to_string(), "world".to_string()];
        let names = remote_delegated_tool_ceiling_for_grant(Some(&grant));
        assert!(!names.contains("cognition_browser_snapshot"));
        assert!(!names.contains("cognition_computer_snapshot"));
        assert!(!names.contains("cognition_computer_act"));
    }
}
