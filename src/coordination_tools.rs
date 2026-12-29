//! Sender-owned handoffs and proposals; native admission supplies execution authority.
use crate::daemon::coordination::{PeerProposalIntent, local_coordination_host};
use crate::typed_tools::{ToolId, medousa_tool};
use stasis::prelude::{Result, StasisError};

pub const COGNITION_PEER_DISCOVER: &str = "cognition_peer_discover";
pub const COGNITION_PEER_PROPOSE: &str = "cognition_peer_propose";
const PEER_DISCOVER_ID: ToolId = ToolId::new(COGNITION_PEER_DISCOVER);
const PEER_PROPOSE_ID: ToolId = ToolId::new(COGNITION_PEER_PROPOSE);

pub fn register_coordination_tools(
    registry: &mut impl crate::typed_tools::ToolRegistration,
) -> Result<()> {
    registry.register_typed_tool(PeerDiscoverTool)?;
    registry.register_typed_tool(PeerProposeTool)?;
    registry.register_typed_tool(PeerHandoffTool)?;
    registry.register_typed_tool(PeerReviewTool)?;
    Ok(())
}

fn error(error: impl std::fmt::Display) -> StasisError {
    StasisError::PortFailure(error.to_string())
}
fn admitted()
-> Result<std::sync::Arc<crate::agent_runtime::execution_context::TurnExecutionContext>> {
    crate::agent_runtime::execution_context::active_turn_execution_context()
        .ok_or_else(|| error("peer coordination requires an admitted owner turn"))
}
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PeerDiscoverInput {}
struct PeerDiscoverTool;
struct PeerProposeTool;

#[medousa_tool(id = PEER_DISCOVER_ID)]
impl PeerDiscoverTool {
    /// Discover model IDs and reasoning levels for coding agents. Discover local Medousa Coder/Codex/Cursor/Hermes peers and saved coding runtime preferences, exact adoptable agent sessions, durable reusable native Coder chats (including titles), and this chat's bound project/context range. Continue a terminal reusable chat with peer_handoff existing_agent_session_id; no new chat is needed. Unavailable explicit targets must not be substituted; omitted runtime follows the saved fallback order. Use peer_handoff for work authorized by the current human request, or peer_propose for recommendations and adoption.
    async fn invoke_typed(&self, _input: PeerDiscoverInput) -> Result<serde_json::Value> {
        let turn = admitted()?;
        let host = local_coordination_host()
            .ok_or_else(|| error("peer coordination is not available on this workshop"))?;
        host.discover_for_turn(
            turn.principal(),
            medousa_types::SessionId::parse(turn.session_id().as_str()).map_err(error)?,
        )
        .await
        .map_err(error)
    }
}
#[medousa_tool(id = PEER_PROPOSE_ID)]
impl PeerProposeTool {
    /// Prepare an immutable coder assignment for an owned local Forge project. Pass forge_work_id from active-work discovery or work.create_project; when the user requests new work in an existing Git folder without an undertaking, use cognition_runtime_mutate action=work.create_project first; the source chat need not be bound to it. Omit runtime to follow saved preferences and available fallbacks, defaulting to Medousa Coder. Set runtime only when the user explicitly requests it. Never ask the user to move chats just to assign work. Discover first and select an explicit committed context range. To adopt existing work, copy only an exact existing_agent_session_id returned by discovery; omission starts new work. Reuse request_key for exact retries only. This requests human review; it does NOT approve, launch, adopt, or complete work. Tell the user to review the approval card and explicitly start approved work. A conversational yes is not execution authority.
    async fn invoke_typed(&self, input: PeerProposalIntent) -> Result<serde_json::Value> {
        let turn = admitted()?;
        let host = local_coordination_host()
            .ok_or_else(|| error("peer coordination is not available on this workshop"))?;
        let proposal = host
            .propose_for_turn(
                turn.principal(),
                medousa_types::SessionId::parse(turn.session_id().as_str()).map_err(error)?,
                input,
            )
            .await
            .map_err(|err| {
                if err.is::<crate::daemon::coordination::LaunchRejected>() {
                    medousa_runtime::tool_loop::reject_tool_input(
                        COGNITION_PEER_PROPOSE,
                        err.to_string(),
                    )
                } else {
                    error(err)
                }
            })?;
        host.proposal_tool_result(turn.principal(), proposal)
            .await
            .map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handoff_accepts_named_continuation_and_preserves_fresh_defaults() {
        let mut input = serde_json::json!({
            "request_key": "correction-2", "forge_work_id": "work-1",
            "instructions": "Continue the visual correction",
            "after_entry_seq": 0, "through_entry_seq": 5
        });
        let fresh: medousa_types::work_handoff::PeerHandoffIntent =
            serde_json::from_value(input.clone()).unwrap();
        assert!(fresh.existing_agent_session_id.is_none());
        assert!(fresh.session_title.is_none());
        assert!(fresh.model.is_none() && fresh.reasoning_effort.is_none());
        input["model"] = "worker".into();
        input["reasoning_effort"] = "low".into();
        input["existing_agent_session_id"] = "medousa_coder_assignment-1".into();
        input["session_title"] = "rndr-ui-correction".into();
        let followup: medousa_types::work_handoff::PeerHandoffIntent =
            serde_json::from_value(input).unwrap();
        assert_eq!(followup.model.as_deref(), Some("worker"));
        assert_eq!(followup.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(
            followup.existing_agent_session_id.as_deref(),
            Some("medousa_coder_assignment-1")
        );
        assert_eq!(
            followup.session_title.as_deref(),
            Some("rndr-ui-correction")
        );
    }
    #[tokio::test]
    async fn only_proven_rejections_allow_handoff_correction() {
        use medousa_runtime::tool_loop::{CheckedToolOutput, checked_tool_call};
        let message = "No worker started";
        let result = checked_tool_call("cognition_peer_handoff", async {
            Err(handoff_error(
                crate::daemon::coordination::LaunchRejected(message.into()).into(),
            ))
        })
        .await
        .unwrap();
        assert!(matches!(result, CheckedToolOutput::Rejected(_)));
        assert!(
            checked_tool_call("cognition_peer_handoff", async {
                Err(handoff_error(anyhow::anyhow!(message)))
            })
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn discovery_requires_an_admitted_owner_turn() {
        assert!(
            PeerDiscoverTool
                .invoke_typed(PeerDiscoverInput {})
                .await
                .unwrap_err()
                .to_string()
                .contains("admitted owner turn")
        );
    }
    #[tokio::test]
    async fn proposal_requires_an_admitted_owner_turn() {
        let intent = serde_json::from_value(serde_json::json!({
            "request_key":"review", "runtime":"cursor", "instructions":"Review changes",
            "after_entry_seq":0, "through_entry_seq":3, "continue_owner":true
        }))
        .unwrap();
        assert!(
            PeerProposeTool
                .invoke_typed(intent)
                .await
                .unwrap_err()
                .to_string()
                .contains("admitted owner turn")
        );
    }
}

const PEER_HANDOFF_ID: ToolId = ToolId::new("cognition_peer_handoff");
const PEER_REVIEW_ID: ToolId = ToolId::new("cognition_peer_review");
pub(crate) fn handoff_error(err: anyhow::Error) -> StasisError {
    if err.is::<crate::daemon::coordination::LaunchRejected>() {
        medousa_runtime::tool_loop::reject_tool_input("cognition_peer_handoff", err.to_string())
    } else {
        error(err)
    }
}

struct PeerHandoffTool;
struct PeerReviewTool;
#[medousa_tool(id = PEER_HANDOFF_ID)]
impl PeerHandoffTool {
    /// Check handoff_admissions from cognition_peer_discover for this turn. If delegate is absent, defer direct assignments to an authorized turn. Never substitute a proposal for an already authorized follow-up.
    /// Choose model and reasoning_effort per assignment from cognition_peer_discover when appropriate for the task and user preferences. Omit both to inherit native settings or use external defaults. Use the returned inference to verify the selection. Never substitute an explicitly requested model.
    /// Delegate user-requested work in an owned Forge project. External launches require ready or executing Forge work. Accepted work is closed. Direct handoffs return work_unit_id and share the outcome of the originating request. Provide an existing work_unit_id to continue that outcome across turns or repositories. The tool returns the admitted request ID and execution session. Send clarifications to that session with cognition_agent_message. The worker's terminal result returns to the originating session automatically. To continue a finished Coder assignment, pass the existing_agent_session_id from peer discovery. Use admission=propose for recommendations needing approval, or admission=stage for a user-requested sequence managed by work.coordinate.
    async fn invoke_typed(
        &self,
        input: medousa_types::work_handoff::PeerHandoffIntent,
    ) -> Result<serde_json::Value> {
        let turn = admitted()?;
        local_coordination_host()
            .ok_or_else(|| error("peer coordination unavailable"))?
            .handoff_for_turn(&turn, input)
            .await
            .map_err(handoff_error)
    }
}
#[medousa_tool(id = PEER_REVIEW_ID)]
impl PeerReviewTool {
    /// Record the sender's acceptance or requested changes for an exact completed handoff. Check assignment.get first and skip already reviewed results. Only the originating sender may decide; executor completion is not sender acceptance. This does not launch another agent or mark a whole project satisfied.
    async fn invoke_typed(
        &self,
        input: medousa_types::work_handoff::PeerHandoffReviewInput,
    ) -> Result<serde_json::Value> {
        let turn = admitted()?;
        local_coordination_host()
            .ok_or_else(|| error("peer coordination unavailable"))?
            .review_handoff_for_turn(&turn, input)
            .await
            .map_err(error)
    }
}
