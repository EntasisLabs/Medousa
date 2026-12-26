//! Route preparation for an already-composed execution. No session is created,
//! no credential or capability lookup is performed, and no history is written.
//! The caller supplies the ordered candidates, target-specific model and history,
//! tool authority, and presentation sink. The runtime owns attempt transitions.

use std::{
    future::{Future, ready},
    sync::Arc,
};

pub use medousa_engine::{
    AgentStreamSink, SharedAgentStreamSink, TurnScratchpad, receipt::ArtifactReceiptMeta,
};
pub use medousa_runtime::{
    ActiveTurnCheckpointSink, ActiveTurnResumeState, MedousaToolLoopPipeline, RuntimePorts,
    ToolLoopCompletionGateConfig, TurnBudget, TurnCompletionProfile, TurnExecutionBoundary,
    TurnOrchestrationState,
    inference_window::InferenceWindowPolicy,
    turn_orchestration::{
        PreparedRoute, PreparedTurnRequest, RoutedTurnOutcome, TargetFailurePolicy,
    },
    windowed_client::WindowedChatClient,
};
use medousa_runtime::{turn_orchestration::TurnOrchestration, with_turn_execution_boundary};
pub use stasis::application::orchestration::{
    prompt_pipeline::{PromptExecutionContext, PromptExecutionPipeline},
    tool_loop_pipeline::{ToolCallMode, ToolLoopExecutionRequest, ToolLoopExecutionResponse},
};

/// A host's eligibility decision for a candidate. Reasons are diagnostic and
/// must not contain credentials or other private provider configuration.
pub enum RoutePreparation {
    Eligible(Box<PreparedRoute>),
    Ineligible { reason: String },
}

impl RoutePreparation {
    pub fn eligible(route: PreparedRoute) -> Self {
        Self::Eligible(Box::new(route))
    }
}

/// Execute a finite ordered list of already-authorized routes. The factory is
/// awaited lazily, once per visited index; a same-target retry reuses the
/// prepared route. Ineligible candidates are never dispatched. The notice
/// formatter receives the index and either an eligibility reason or a runtime
/// transition label. Failure classification is advisory: the runtime fences
/// visible output, attempted effects, checkpoint safety and cancellation.
///
/// No implicit legacy recovery or continuation is enabled. A caller wanting
/// one-shot execution supplies one candidate and a non-retryable classifier.
/// This function drains provider output before returning; terminal receipt and
/// history custody remain with the caller. The optional checkpoint in the
/// request must be an actual runtime safe-boundary authority, not a retry flag.
/// Models and callbacks are trusted injected code and must not start unmanaged
/// side effects. The cancellation root also covers asynchronous preparation.
pub async fn execute<Prepare, PrepareFuture>(
    request: PreparedTurnRequest<'_>,
    boundary: Arc<TurnExecutionBoundary>,
    mut prepare: Prepare,
    classify: impl Fn(&str) -> TargetFailurePolicy,
    route_notice: impl Fn(usize, &str) -> String + Sync,
) -> RoutedTurnOutcome
where
    Prepare: FnMut(usize) -> PrepareFuture,
    PrepareFuture: Future<Output = RoutePreparation> + Send,
{
    let sink = request.sink;
    let notice = &route_notice;
    let mut stream = TurnOrchestration::new(sink.clone(), request.turn_id);
    with_turn_execution_boundary(
        boundary,
        stream.run_routed_turn(
            request,
            |index| {
                let future = prepare(index);
                async move {
                    match future.await {
                        RoutePreparation::Eligible(route) => Some(*route),
                        RoutePreparation::Ineligible { reason } => {
                            sink.notice(notice(index, &reason)).await;
                            None
                        }
                    }
                }
            },
            classify,
            &route_notice,
            |_| ready(()),
            |_, _, _| ready(None),
        ),
    )
    .await
}
/// Canonical runtime port contracts for host-owned event delivery and governance.
pub use medousa_runtime::{checkpoint, ports};

/// Execution disposition, not a host settlement receipt. The original response
/// (including tool receipts and termination reason) remains available to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CompletionKind {
    Direct,
    Finished,
    Silent,
    NeedsInput,
    Checkpoint,
    Cancelled,
    Failed,
    BudgetDenied,
    HostTransition,
}

/// Classify the existing runtime outcome without inferring success from prose.
pub fn completion_kind(outcome: &RoutedTurnOutcome) -> CompletionKind {
    use CompletionKind::*;
    let response = match outcome {
        RoutedTurnOutcome::Primary(response) | RoutedTurnOutcome::Recovered(response) => response,
        RoutedTurnOutcome::RetryBudgetDenied => return BudgetDenied,
        RoutedTurnOutcome::Failed(_) => return Failed,
    };
    match response.termination_reason.as_str() {
        "direct_prose" => Direct,
        "legacy_fallback_no_model_tool_call" => Finished,
        "cognition_turn_finish" if response.text.is_empty() => Silent,
        "cognition_turn_finish" => Finished,
        "cognition_turn_request_input" | "clarifying_question" => NeedsInput,
        "cognition_turn_checkpoint" | "context_window_checkpoint" => Checkpoint,
        "workshop_cancelled" => Cancelled,
        "tool_round_budget_exhausted" => BudgetDenied,
        "stuck_text_only_continue"
        | "provider_error_after_text_only_continue"
        | "max_rounds_fuse"
        | "repeated_tool_failure" => Failed,
        _ => HostTransition,
    }
}
