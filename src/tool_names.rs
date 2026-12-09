//! Canonical first-party tool inventory used by the contract migration audit.

/// Manual `StasisTool` contracts that must shrink as typed tools replace them.
pub const LEGACY_MANUAL_TOOL_CONTRACTS: &[&str] = &[];

/// Typed contracts already excluded from the manual migration allowlist.
pub const TYPED_TOOL_CONTRACTS: &[&str] = &[
    "cognition_browser_act",
    "cognition_browser_fetch",
    "cognition_browser_snapshot",
    "cognition_calendar_mutate",
    "cognition_calendar_query",
    "cognition_chat_history_read",
    "cognition_chat_history_search",
    "cognition_capability",
    "cognition_code_definition",
    "cognition_code_diagnostics",
    "cognition_code_hover",
    "cognition_code_symbols",
    "cognition_coder_shell_run",
    "cognition_coder_shell_status",
    "cognition_component_create",
    "cognition_component_delete",
    "cognition_component_get",
    "cognition_component_list",
    "cognition_component_update",
    "cognition_computer_act",
    "cognition_computer_snapshot",
    "cognition_context_follow_pointer",
    "cognition_context_list_pointers",
    "cognition_active_work_discover",
    "cognition_assistant_placement",
    "cognition_peer_discover",
    "cognition_agent_message",
    "cognition_peer_delegate",
    "cognition_peer_propose",
    "cognition_peer_handoff",
    "cognition_peer_review",
    "cognition_custom_view_doctor",
    "cognition_custom_view_compose",
    "cognition_detamu_code_avec",
    "cognition_detamu_files",
    "cognition_detamu_find",
    "cognition_detamu_impact",
    "cognition_detamu_status",
    "cognition_environment_activate_preset",
    "cognition_environment_apply",
    "cognition_environment_get",
    "cognition_environment_patch",
    "cognition_environment_propose",
    "cognition_environment_wiki",
    "cognition_feed_publish",
    "cognition_feed_subscribe",
    "cognition_data",
    "cognition_grapheme_request_secret",
    "cognition_identity_mutate",
    "cognition_identity_query",
    "cognition_image_generate",
    #[cfg(feature = "full-daemon")]
    "cognition_image_view",
    "cognition_intent_resolve",
    "cognition_layout_apply",
    "cognition_layout_get",
    "cognition_layout_reset",
    "cognition_manuscript_list",
    "cognition_manuscript_overlay_list",
    "cognition_manuscript_overlay_propose",
    "cognition_manuscript_resolve",
    "cognition_sticky_query",
    "cognition_sticky_mutate",
    "cognition_memory_mutate",
    "cognition_memory_query",
    "cognition_openshell_request_secret",
    "cognition_openshell_sandbox_run",
    "cognition_project_bind",
    "cognition_project_create",
    "cognition_project_list",
    "cognition_runtime_mutate",
    "cognition_runtime_query",
    "cognition_schema",
    "cognition_openshell_status",
    "cognition_shell_session_interrupt",
    "cognition_shell_session_run",
    "cognition_shell_session_status",
    "cognition_shell_status",
    "cognition_shell_run",
    "cognition_process_status",
    "cognition_skill_discover",
    "cognition_skill_probe",
    "cognition_skill_propose",
    "cognition_store_read",
    "cognition_store_write",
    "cognition_tool_history_detail",
    "cognition_tool_history_summary",
    "cognition_tools_discover",
    "cognition_turn",
    "cognition_ui_build",
    "cognition_ui_present",
    "cognition_ui_scene",
    "cognition_utility_day_of_week",
    "cognition_utility_time_now",
    "cognition_utility_uuid",
    "cognition_web_search",
    "cognition_workshop_mutate",
    "cognition_workshop_query",
];

pub fn registered_cognition_tools() -> impl Iterator<Item = &'static str> {
    LEGACY_MANUAL_TOOL_CONTRACTS
        .iter()
        .chain(TYPED_TOOL_CONTRACTS.iter())
        .copied()
}

/// Grapheme first-class tools (templates + discovery + run) — worker execution surface.
pub const WORKER_GRAPHEME_EXECUTION_TOOLS: &[&str] =
    &["cognition_web_search", "cognition_capability"];

#[cfg(all(test, feature = "full-daemon"))]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::agent_runtime::turn_worker::{
        TurnWorkerIntent, allowed_tool_names_for_intent, host_bus_tool_names, tool_allowed,
    };
    use crate::tool_aliases::sanitize_tool_advertised_name;

    #[test]
    fn registered_names_are_stable_snake_case() {
        for name in registered_cognition_tools() {
            assert!(!name.contains('.'), "use snake_case canonical name: {name}");
            assert_eq!(
                sanitize_tool_advertised_name(name),
                name,
                "sanitized alias should match canonical: {name}"
            );
        }
    }

    #[test]
    fn research_worker_sees_grapheme_and_capability_execution() {
        let allow = allowed_tool_names_for_intent(TurnWorkerIntent::Research);
        for tool in WORKER_GRAPHEME_EXECUTION_TOOLS {
            assert!(
                tool_allowed(tool, &allow),
                "research allowlist missing {tool}"
            );
        }
        assert!(tool_allowed("cognition_capability", &allow));
    }

    #[test]
    fn general_worker_sees_capability_and_template_shortcuts() {
        let allow = allowed_tool_names_for_intent(TurnWorkerIntent::General);
        assert!(tool_allowed("cognition_capability", &allow));
    }

    #[test]
    fn host_bus_includes_skill_discover_and_openshell_status() {
        let host = host_bus_tool_names();
        assert!(tool_allowed("cognition_skill_discover", &host));
        assert!(tool_allowed("cognition_skill_propose", &host));
        assert!(tool_allowed("cognition_openshell_status", &host));
        assert!(tool_allowed("cognition_grapheme_request_secret", &host));
        assert!(!tool_allowed("cognition_skill_probe", &host));
        assert!(!tool_allowed("cognition_openshell_sandbox_run", &host));
    }

    #[test]
    fn host_bus_allowlist_matches_registered_runtime_and_memory_tools() {
        let host = host_bus_tool_names();
        for tool in [
            crate::public_api::COGNITION_MEMORY_MUTATE,
            "cognition_runtime_query",
            "cognition_runtime_mutate",
            "cognition_schema",
            "cognition_capability",
            crate::public_api::COGNITION_WORKSHOP_QUERY,
            crate::public_api::COGNITION_WORKSHOP_MUTATE,
            "cognition_turn",
        ] {
            assert!(tool_allowed(tool, &host), "host bus missing {tool}");
        }
        assert!(!tool_allowed("cognition_grapheme_run", &host));
        assert!(tool_allowed("cognition_capability", &host));
        assert!(tool_allowed("cognition_identity_query", &host));
        assert!(tool_allowed("cognition_identity_mutate", &host));
        let research = allowed_tool_names_for_intent(TurnWorkerIntent::Research);
        assert!(tool_allowed("cognition_identity_query", &research));
        assert!(tool_allowed("cognition_identity_mutate", &research));
    }

    #[test]
    fn no_duplicate_registered_entries() {
        let names = registered_cognition_tools().collect::<Vec<_>>();
        let set: HashSet<_> = names.iter().copied().collect();
        assert_eq!(set.len(), names.len());
    }
}
pub const SHELL_COGNITION_TOOLS: &[&str] = &[
    "cognition_shell_status",
    "cognition_shell_run",
    "cognition_shell_session_run",
    "cognition_shell_session_interrupt",
];

pub fn is_shell_cognition_tool(name: &str) -> bool {
    name.starts_with("cognition_shell_")
}

pub fn is_openshell_cognition_tool(name: &str) -> bool {
    name.starts_with("cognition_openshell_")
}

pub fn is_skill_cognition_tool(name: &str) -> bool {
    name.starts_with("cognition_skill_")
}
