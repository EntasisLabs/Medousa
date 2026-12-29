//! Medousa product placement compiled onto the generic typed-tool catalog.

use genai::chat::Tool;

#[cfg(feature = "full-daemon")]
use crate::agent_runtime::turn_worker::{
    TurnWorkerIntent, allowed_tool_names_for_intent, host_bus_tool_names, tool_allowed,
};
#[cfg(feature = "full-daemon")]
use crate::typed_tools::ToolPolicyId;
use crate::typed_tools::{
    EmptyCallMetadata, ModeToolAdapter, ModeToolAdapterError, RegisteredToolKind, ToolCapabilityId,
    ToolCatalog, ToolDomainId, ToolEffect, ToolExposureRef, ToolId, ToolModeId, ToolPlacementIndex,
    ToolSurfaceId,
};

pub(crate) const GENERAL_MODE_ID: ToolModeId = ToolModeId::new("general");
pub(crate) const ASSISTANT_MODE_ID: ToolModeId = ToolModeId::new("assistant");
pub(crate) const WORKSHOP_MODE_ID: ToolModeId = ToolModeId::new("workshop");
pub(crate) const CODER_MODE_ID: ToolModeId = ToolModeId::new("coder");

pub(crate) const BOOTSTRAP_SURFACE_ID: ToolSurfaceId = ToolSurfaceId::new("bootstrap");
pub(crate) const AUTHORIZED_SURFACE_ID: ToolSurfaceId = ToolSurfaceId::new("authorized");
pub(crate) const DOMAIN_SURFACE_ID: ToolSurfaceId = ToolSurfaceId::new("domain");
pub(crate) const INITIAL_SURFACE_ID: ToolSurfaceId = ToolSurfaceId::new("initial");
pub(crate) const EDITOR_CONTEXT_SURFACE_ID: ToolSurfaceId = ToolSurfaceId::new("editor_context");

pub(crate) fn first_party_placement_index() -> ToolPlacementIndex {
    let mut index = ToolPlacementIndex::default();

    #[cfg(feature = "full-daemon")]
    for name in crate::tool_bootstrap::HOST_BOOTSTRAP_TOOLS {
        if !crate::agent_mode_context::ASSISTANT_ELEVATED_TOOL_NAMES.contains(name) {
            index.add_exposure(
                ToolId::new(name),
                ToolExposureRef::new(GENERAL_MODE_ID, BOOTSTRAP_SURFACE_ID),
            );
        }
    }
    #[cfg(feature = "full-daemon")]
    add_ids(
        &mut index,
        crate::tool_bootstrap::HOST_BOOTSTRAP_TOOLS,
        ToolExposureRef::new(ASSISTANT_MODE_ID, BOOTSTRAP_SURFACE_ID),
    );
    add_ids(
        &mut index,
        crate::tool_bootstrap::WORKER_BOOTSTRAP_TOOLS,
        ToolExposureRef::new(WORKSHOP_MODE_ID, BOOTSTRAP_SURFACE_ID),
    );

    #[cfg(feature = "full-daemon")]
    let host = host_bus_tool_names();
    #[cfg(feature = "full-daemon")]
    for name in crate::tool_names::registered_cognition_tools() {
        if tool_allowed(name, &host) {
            let assistant_only =
                crate::agent_mode_context::ASSISTANT_ELEVATED_TOOL_NAMES.contains(&name);
            if !assistant_only {
                index.add_exposure(
                    ToolId::new(name),
                    ToolExposureRef::new(GENERAL_MODE_ID, AUTHORIZED_SURFACE_ID),
                );
            }
            index.add_exposure(
                ToolId::new(name),
                ToolExposureRef::new(ASSISTANT_MODE_ID, AUTHORIZED_SURFACE_ID),
            );
        }
    }
    #[cfg(feature = "full-daemon")]
    for (intent, policy) in worker_policies() {
        let allowed = allowed_tool_names_for_intent(intent);
        for name in crate::tool_names::registered_cognition_tools() {
            if tool_allowed(name, &allowed) {
                index.add_exposure(
                    ToolId::new(name),
                    ToolExposureRef::policy(WORKSHOP_MODE_ID, AUTHORIZED_SURFACE_ID, policy),
                );
            }
        }
    }

    for entry in crate::tool_bootstrap::host_tool_domain_catalog() {
        for name in entry.tools {
            if !crate::agent_mode_context::ASSISTANT_ELEVATED_TOOL_NAMES.contains(name) {
                index.add_exposure(
                    ToolId::new(name),
                    ToolExposureRef::domain(
                        GENERAL_MODE_ID,
                        DOMAIN_SURFACE_ID,
                        ToolDomainId::new(entry.domain),
                    ),
                );
            }
        }
        add_ids(
            &mut index,
            entry.tools,
            ToolExposureRef::domain(
                ASSISTANT_MODE_ID,
                DOMAIN_SURFACE_ID,
                ToolDomainId::new(entry.domain),
            ),
        );
    }
    #[cfg(feature = "full-daemon")]
    for entry in crate::tool_bootstrap::worker_tool_domain_catalog() {
        add_ids(
            &mut index,
            entry.tools,
            ToolExposureRef::domain(
                WORKSHOP_MODE_ID,
                DOMAIN_SURFACE_ID,
                ToolDomainId::new(entry.domain),
            ),
        );
    }

    #[cfg(feature = "full-daemon")]
    crate::agent_runtime::coder_tools::register_catalog_placements(&mut index);
    add_effects_and_capabilities(&mut index);
    add_presentation_overrides(&mut index);
    index
}

pub(crate) fn compile_general_surface(
    catalog: &ToolCatalog,
) -> Result<Vec<Tool>, ModeToolAdapterError> {
    ModeToolAdapter::<EmptyCallMetadata>::new(GENERAL_MODE_ID)?.compile_surface(catalog, |entry| {
        entry.contract.kind != RegisteredToolKind::RuntimeAdapter
    })
}

fn add_ids(index: &mut ToolPlacementIndex, names: &[&'static str], exposure: ToolExposureRef) {
    for name in names {
        index.add_exposure(ToolId::new(name), exposure);
    }
}

#[cfg(feature = "full-daemon")]
fn worker_policies() -> [(TurnWorkerIntent, ToolPolicyId); 4] {
    [
        (TurnWorkerIntent::General, ToolPolicyId::new("general")),
        (TurnWorkerIntent::Research, ToolPolicyId::new("research")),
        (
            TurnWorkerIntent::MemoryContext,
            ToolPolicyId::new("memory_context"),
        ),
        (
            TurnWorkerIntent::MemoryAvecCalibrate,
            ToolPolicyId::new("memory_avec_calibrate"),
        ),
    ]
}

fn add_effects_and_capabilities(index: &mut ToolPlacementIndex) {
    for name in [
        "cognition_utility_day_of_week",
        "cognition_utility_time_now",
        "cognition_utility_uuid",
        #[cfg(feature = "full-daemon")]
        "cognition_active_work_discover",
        "cognition_assistant_placement",
        #[cfg(feature = "full-daemon")]
        "cognition_peer_discover",
        crate::public_api::COGNITION_STORE_READ,
        #[cfg(feature = "full-daemon")]
        crate::agent_runtime::coder_tools::COGNITION_ENGINEERING_POINTERS,
        #[cfg(feature = "full-daemon")]
        crate::agent_runtime::coder_read_batch::TOOL_NAME,
        crate::public_api::COGNITION_RUNTIME_QUERY,
        crate::public_api::COGNITION_WORKSHOP_QUERY,
        "cognition_chat_history_read",
        "cognition_chat_history_search",
        "cognition_tool_history_summary",
        "cognition_tool_history_detail",
        crate::public_api::COGNITION_SCHEMA,
        crate::public_api::COGNITION_MEMORY_QUERY,
        "cognition_sticky_query",
        #[cfg(feature = "full-daemon")]
        crate::computer_tools::COGNITION_COMPUTER_SNAPSHOT,
        #[cfg(feature = "full-daemon")]
        crate::image_view_tools::COGNITION_IMAGE_VIEW,
    ] {
        index.set_effect(ToolId::new(name), ToolEffect::Observe);
    }
    index.set_effect(ToolId::new("cognition_sticky_mutate"), ToolEffect::Mutate);
    #[cfg(feature = "full-daemon")]
    index.set_effect(
        ToolId::new("cognition_peer_propose"),
        ToolEffect::Coordinate,
    );
    #[cfg(feature = "full-daemon")]
    for name in [
        "cognition_peer_handoff",
        "cognition_peer_review",
        "cognition_agent_message",
    ] {
        index.set_effect(ToolId::new(name), ToolEffect::Coordinate);
    }
    index.set_effect(
        ToolId::new("cognition_peer_delegate"),
        ToolEffect::Coordinate,
    );
    #[cfg(feature = "full-daemon")]
    index.set_effect(
        ToolId::new(crate::computer_tools::COGNITION_COMPUTER_ACT),
        ToolEffect::Mutate,
    );
    #[cfg(feature = "full-daemon")]
    index.set_effect(
        ToolId::new(crate::agent_runtime::coder_tools::COGNITION_CODER_TOOLS_DISCOVER),
        ToolEffect::Coordinate,
    );

    let browser_host = ToolCapabilityId::new("browser_host");
    for name in [
        "cognition_browser_fetch",
        "cognition_browser_snapshot",
        "cognition_browser_act",
    ] {
        index.require_capability(ToolId::new(name), browser_host);
    }
    let ui_artifacts = ToolCapabilityId::new("ui_artifacts");
    for name in [
        "cognition_ui_build",
        "cognition_ui_scene",
        "cognition_ui_present",
    ] {
        index.require_capability(ToolId::new(name), ui_artifacts);
    }
}

fn add_presentation_overrides(index: &mut ToolPlacementIndex) {
    for (name, summary) in PRESENTATION_OVERRIDES {
        index.set_presentation_summary(ToolId::new(name), summary);
    }
}

const PRESENTATION_OVERRIDES: &[(&str, &str)] = &[
    (
        crate::tool_bootstrap::COGNITION_TOOLS_DISCOVER,
        "List tools in a domain with concise usage summaries",
    ),
    (
        "cognition_capability",
        "Find or invoke a capability, MCP tool, or Grapheme module by typed action name",
    ),
    (
        "cognition_schema",
        "Fetch typed action parameter schemas (batch several types in one call)",
    ),
    (
        "cognition_runtime_query",
        "Inspect jobs, recurring, workflows, or delivery by typed action name",
    ),
    (
        "cognition_runtime_mutate",
        "Batch-stop workers/jobs/follow-ups with runtime.stop, or enqueue, cancel, register, pause, run, schedule, or plan by typed action name",
    ),
    (
        "cognition_tool_history_summary",
        "Summarize recent turn tool slices",
    ),
    (
        "cognition_tool_history_detail",
        "Full tool receipt for slice_id=turn:N",
    ),
    (
        crate::public_api::COGNITION_WORKSHOP_QUERY,
        "Read workshop/worker status by typed action (workshop.status)",
    ),
    (
        crate::public_api::COGNITION_WORKSHOP_MUTATE,
        "Spawn, cancel, or steer workshop/workers by typed action (workshop.spawn, workshop.cancel, workshop.steer)",
    ),
    (
        crate::public_api::COGNITION_MEMORY_QUERY,
        "Read Locus memory by typed action (memory.context, memory.recall, memory.reflex, memory.schema, …)",
    ),
    (
        crate::public_api::COGNITION_MEMORY_MUTATE,
        "Write Locus memory by typed action (memory.store, memory.calibrate, memory.evict)",
    ),
    (
        crate::public_api::COGNITION_IDENTITY_QUERY,
        "Read identity by typed action (identity.recall, identity.context)",
    ),
    (
        crate::public_api::COGNITION_IDENTITY_MUTATE,
        "Write identity by typed action (identity.remember, identity.propose, identity.commit)",
    ),
    (
        "cognition_store_read",
        if cfg!(feature = "full-daemon") {
            "Read Create frames/objects with creative.read; also read/search vault notes, artifacts, code, or saved scripts"
        } else {
            "Read or search vault, artifacts, code, or saved scripts"
        },
    ),
    (
        "cognition_store_write",
        if cfg!(feature = "full-daemon") {
            "Build editable Create canvases and UI wireframes from screenshots: creative.create then creative.propose with native frames, text, and shapes for preview/apply. Also write/delete/move vault notes, artifacts, code, or saved scripts"
        } else {
            "Write, delete, or move vault, artifacts, code, or saved scripts"
        },
    ),
    (
        crate::public_api::COGNITION_CALENDAR_QUERY,
        "Read personal calendar by typed action (calendar.list, calendar.export)",
    ),
    (
        crate::public_api::COGNITION_CALENDAR_MUTATE,
        "Write personal calendar by typed action (calendar.create, calendar.update, calendar.delete, calendar.import)",
    ),
    (
        "cognition_image_generate",
        if cfg!(feature = "full-daemon") {
            "Generate raster images, photos, or art assets. Editable UI designs/wireframes belong in Create via creative.create/propose, not a generated bitmap"
        } else {
            "Generate raster images, photos, or art assets. Editable UI wireframes require a Create-enabled workshop; a bitmap does not fulfill that request"
        },
    ),
    (
        "cognition_web_search",
        "Search the public web (provider fallback from config)",
    ),
    (
        "cognition_browser_fetch",
        "Fetch a URL via Agent Browser and return markdown excerpt",
    ),
    (
        "cognition_browser_snapshot",
        "Snapshot a URL via Agent Browser for synthesis",
    ),
    (
        "cognition_browser_act",
        "Click/type/scroll on the shared Web tab (agent control required)",
    ),
    (
        "cognition_computer_snapshot",
        "Observe the daemon-owned desktop as bounded semantic state",
    ),
    (
        "cognition_computer_act",
        "Act on an exact element ref from the latest desktop observation",
    ),
    (
        "cognition_turn",
        "Use turn.update_user for nonterminal progress; turn.checkpoint deliberately waits for principal input; turn.finish ends the turn after the full outcome is complete or a blocker prevents further authorized progress",
    ),
    (
        "cognition_ui_build",
        "Streaming interactive Liquid scenes (begin → set_prose/add_section/add_card/add_actions → done) when markdown embeds aren't enough; prefer over cognition_ui_scene",
    ),
    (
        "cognition_ui_scene",
        "Compose freeform scene ops (plan_layout/fill_slot); prefer markdown embeds or cognition_ui_build for chat",
    ),
    (
        "cognition_ui_present",
        "Publish a new HTML artifact in chat (inline, panel, or fullscreen)",
    ),
    (
        "cognition_environment_wiki",
        "Canvas SDK STTP nodes — schemas, merge_spec, recipes; call before guessing propose JSON",
    ),
    (
        "cognition_environment_get",
        "Read environment spec — custom surfaces + components; start canvas work here",
    ),
    (
        "cognition_environment_propose",
        "Validate environment spec patch (errors[] on failure)",
    ),
    (
        "cognition_environment_apply",
        "Apply approved environment spec changes",
    ),
    (
        "cognition_environment_activate_preset",
        "Switch active layout preset (nav + chrome)",
    ),
    (
        "cognition_component_list",
        "List persisted canvas components",
    ),
    (
        "cognition_component_create",
        "Add presentation/chrome_action on a custom surface (camelCase surfaceId)",
    ),
    ("cognition_component_update", "Patch a canvas component"),
    ("cognition_component_delete", "Remove a canvas component"),
    (
        "cognition_context_follow_pointer",
        "Resolve a pointer id to a focused context slice",
    ),
    (
        "cognition_context_list_pointers",
        "List ranked context pointers for the active session",
    ),
    (
        "cognition_intent_resolve",
        "Resolve intent to capability + suggested feeds and component template",
    ),
    (
        "cognition_feed_subscribe",
        "Bind feed ids on a custom-surface component",
    ),
    (
        "cognition_feed_publish",
        "Publish a bounded feed event to subscribed components",
    ),
    (
        "cognition_layout_get",
        "Read stack layout tree for a custom surface main body",
    ),
    (
        "cognition_layout_apply",
        "Apply vstack/hstack/grid layout to custom surface main body",
    ),
    (
        "cognition_layout_reset",
        "Clear layoutRoot to implicit vertical stack",
    ),
    (
        "cognition_environment_patch",
        "Incremental environment ops — new custom surfaces go live; preset rewrites propose",
    ),
    (
        "cognition_custom_view_doctor",
        "Diagnose custom surfaces — nav, feeds, recurring bindings, mismatches",
    ),
    (
        "cognition_custom_view_compose",
        "One-shot custom view + HTML + feeds + layout + recurring poll",
    ),
];

#[cfg(all(test, feature = "full-daemon"))]
mod tests {
    use super::*;

    #[test]
    fn history_lookup_failures_are_observations_not_uncertain_effects() {
        let index = first_party_placement_index();
        for tool in [
            "cognition_chat_history_search",
            "cognition_chat_history_read",
            "cognition_image_view",
        ] {
            assert_eq!(
                index.placement(ToolId::new(tool)).effect,
                ToolEffect::Observe
            );
        }
        assert_ne!(
            index
                .placement(ToolId::new("cognition_agent_message"))
                .effect,
            ToolEffect::Observe
        );
    }

    #[test]
    #[cfg(feature = "full-daemon")]
    fn compact_catalog_distinguishes_editable_create_from_raster_generation() {
        let index = first_party_placement_index();
        let summary = |name| {
            index
                .placement(ToolId::new(name))
                .presentation_summary
                .unwrap()
        };
        let write = summary("cognition_store_write");
        for required in [
            "editable Create",
            "wireframes",
            "screenshots",
            "creative.create",
            "creative.propose",
            "frames, text, and shapes",
            "preview/apply",
        ] {
            assert!(
                write.contains(required),
                "compact store summary hides {required}"
            );
        }
        assert!(summary("cognition_store_read").contains("creative.read"));
        let images = summary("cognition_image_generate");
        assert!(images.contains("raster"));
        assert!(images.contains("creative.create/propose"));
        for mode in [GENERAL_MODE_ID, ASSISTANT_MODE_ID] {
            assert!(
                index
                    .placement(ToolId::new("cognition_store_write"))
                    .exposes_mode(mode)
            );
        }
    }
    #[test]
    fn peer_coordination_is_assistant_only_while_inventory_is_shared() {
        let index = first_party_placement_index();
        for name in crate::agent_mode_context::ASSISTANT_ELEVATED_TOOL_NAMES {
            let placement = index.placement(ToolId::new(name));
            assert!(placement.exposes_mode(ASSISTANT_MODE_ID), "{name}");
            assert!(!placement.exposes_mode(GENERAL_MODE_ID), "{name}");
        }

        let inventory = index.placement(ToolId::new("cognition_active_work_discover"));
        assert!(inventory.exposes_mode(GENERAL_MODE_ID));
        assert!(inventory.exposes_mode(ASSISTANT_MODE_ID));
    }
}
