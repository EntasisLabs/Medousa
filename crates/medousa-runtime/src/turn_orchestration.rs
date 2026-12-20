//! Shared execution of prepared turns. Host policy selects models, exposes tools,
//! persists checkpoints and publishes terminal outcomes; this layer owns bounded
//! provider streaming and runs the same prompt/tool completion paths for all hosts.
use crate::provider_stream::{ProviderStreamBridge, ProviderStreamReport, fail_on_stream_overflow};
use crate::{MedousaToolLoopPipeline, ToolLoopCompletionGate};
use genai::chat::{ChatMessage, ChatRequest};
use medousa_engine::SharedAgentStreamSink;
use stasis::application::orchestration::prompt_pipeline::{
    PromptChatCompletion, PromptExecutionContext, PromptExecutionPipeline,
};
use stasis::application::orchestration::tool_loop_pipeline::{
    ToolLoopExecutionRequest, ToolLoopExecutionResponse,
};
use stasis::domain::errors::{Result, StasisError};

/// Per-turn stream ownership spans primary, fallback and continuation attempts.
/// Drain before delivering a terminal event, not between attempts.
pub struct TurnOrchestration {
    stream: ProviderStreamBridge,
}

impl TurnOrchestration {
    pub fn new(sink: SharedAgentStreamSink, turn_id: u64) -> Self {
        Self {
            stream: ProviderStreamBridge::new(sink, turn_id),
        }
    }

    pub async fn drain(&mut self) {
        self.stream.drain().await;
    }

    pub async fn tool_attempt(
        &self,
        pipeline: &MedousaToolLoopPipeline,
        request: ToolLoopExecutionRequest,
        prior_messages: Vec<ChatMessage>,
        max_rounds: usize,
        gate: Option<&mut ToolLoopCompletionGate<'_>>,
        current_user_message: Option<ChatMessage>,
    ) -> (Result<ToolLoopExecutionResponse>, ProviderStreamReport) {
        let attempt = self.stream.attempt();
        let result = pipeline
            .execute_with_stream_prior_messages_max_rounds(
                request,
                prior_messages,
                Some(attempt.sender()),
                max_rounds,
                gate,
                current_user_message,
            )
            .await;
        let report = attempt.finish().await;
        (fail_on_stream_overflow(result, report), report)
    }

    pub async fn prompt_attempt(
        &self,
        pipeline: &PromptExecutionPipeline,
        request: ChatRequest,
        context: PromptExecutionContext,
    ) -> Result<PromptChatCompletion> {
        let attempt = self.stream.attempt();
        let result = match crate::await_turn_boundary(pipeline.complete_chat_stream(
            request,
            context,
            Some(attempt.sender()),
        ))
        .await
        {
            Ok(result) => result,
            Err(error) => Err(StasisError::PortFailure(format!(
                "{error} during prompt-only model completion"
            ))),
        };
        fail_on_stream_overflow(result, attempt.finish().await)
    }
}

/// Host classification of a failed model target. Credential and capability
/// eligibility remain outside the execution engine.
pub struct TargetFailurePolicy {
    pub debug_message: String,
    pub category: String,
    pub retry_same_target: bool,
    pub advance_fallback: bool,
}

pub enum TargetAttemptOutcome {
    Complete(Result<ToolLoopExecutionResponse>),
    NextTarget,
}

/// Prepared target and the mutable state shared across model routes. The
/// checkpoint port is the only authority for replay-safe resume state.
pub struct TargetAttempt<'a> {
    pub pipeline: &'a MedousaToolLoopPipeline,
    pub request: ToolLoopExecutionRequest,
    pub prior_messages: Vec<ChatMessage>,
    pub current_user_message: ChatMessage,
    pub gate: &'a crate::ToolLoopCompletionGateConfig,
    pub orchestration: &'a mut crate::TurnOrchestrationState,
    pub budget: &'a crate::TurnBudget,
    pub session_scratch: &'a medousa_engine::TurnScratchpad,
    pub scratch: &'a mut Option<medousa_engine::TurnScratchpad>,
    pub max_rounds: usize,
    pub round_ceiling: usize,
    pub checkpoint: Option<std::sync::Arc<dyn crate::ActiveTurnCheckpointSink>>,
    pub resume: &'a mut Option<crate::ActiveTurnResumeState>,
    pub require_safe_resume: bool,
    pub last_error: &'a mut String,
    pub visible_output: &'a mut bool,
}

impl TurnOrchestration {
    /// Execute one eligible model target, including its bounded same-target
    /// retry and replay fence. The host formats route notices and classifies
    /// errors; it does not decide whether a visible response can be replayed.
    pub async fn run_target(
        &self,
        target: TargetAttempt<'_>,
        classify: impl Fn(&str) -> TargetFailurePolicy,
        route_notice: impl Fn(&str) -> String,
        sink: &SharedAgentStreamSink,
    ) -> TargetAttemptOutcome {
        let mut retries = 0;
        loop {
            let seed = crate::turn_context::scratch_seed_for_tool_loop(
                target.session_scratch,
                target.scratch.as_ref(),
            );
            let mut gate = target.gate.bind(
                target.orchestration,
                target.budget,
                target.scratch,
                target.max_rounds,
                target.round_ceiling,
                seed,
                target.checkpoint.clone(),
                target.resume.take(),
            );
            let (result, report) = self
                .tool_attempt(
                    target.pipeline,
                    target.request.clone(),
                    target.prior_messages.clone(),
                    target.max_rounds,
                    Some(&mut gate),
                    Some(target.current_user_message.clone()),
                )
                .await;
            *target.visible_output |= report.emitted;
            let err = match result {
                Ok(response) => return TargetAttemptOutcome::Complete(Ok(response)),
                Err(err) => err,
            };
            let failure = classify(&err.to_string());
            *target.last_error = failure.debug_message;
            if report.emitted {
                sink.notice("◈ retry_policy retry_count=0 retry_reason=visible_output".to_string())
                    .await;
                return TargetAttemptOutcome::Complete(Err(err));
            }
            if target.require_safe_resume && target.checkpoint.is_none() {
                return TargetAttemptOutcome::Complete(Err(err));
            }
            if let Some(checkpoint) = &target.checkpoint {
                match checkpoint.latest_safe_resume() {
                    Ok(resume) => *target.resume = resume,
                    Err(err) => {
                        return TargetAttemptOutcome::Complete(Err(StasisError::PortFailure(err)));
                    }
                }
            }
            if failure.retry_same_target && retries < 1 {
                retries += 1;
                sink.notice(route_notice(&format!("retry_{}", failure.category)))
                    .await;
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                continue;
            }
            if failure.advance_fallback {
                sink.notice(route_notice(&failure.category)).await;
                return TargetAttemptOutcome::NextTarget;
            }
            return TargetAttemptOutcome::Complete(Err(err));
        }
    }
}

pub fn retryable_runtime_reason(err_text: &str) -> Option<&'static str> {
    let text = err_text.to_ascii_lowercase();
    if text.contains(crate::checkpoint::TOOL_ROUND_BUDGET_EXHAUSTED_REASON)
        || text.contains("tool loop exceeded max rounds")
    {
        return None;
    }
    if text.contains("timeout") || text.contains("timed out") {
        return Some("timeout");
    }
    if text.contains("queue") && (text.contains("busy") || text.contains("full")) {
        return Some("queue_busy");
    }
    if text.contains("connection")
        || text.contains("transport")
        || text.contains("temporar")
        || text.contains("unavailable")
        || text.contains("5xx")
    {
        return Some("transient_runtime");
    }
    None
}

pub fn legacy_retryable_runtime_reason(
    err_text: &str,
    is_coder_turn: bool,
) -> Option<&'static str> {
    if is_coder_turn {
        None
    } else {
        retryable_runtime_reason(err_text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_tool_budget_exhaustion_is_never_a_runtime_retry() {
        assert_eq!(
            retryable_runtime_reason(crate::checkpoint::TOOL_ROUND_BUDGET_EXHAUSTED_REASON,),
            None
        );
        assert_eq!(
            retryable_runtime_reason("tool loop exceeded max rounds (30) without final response"),
            None
        );
        assert_eq!(
            retryable_runtime_reason("transport temporarily unavailable"),
            Some("transient_runtime")
        );
        assert_eq!(
            legacy_retryable_runtime_reason("transport temporarily unavailable", true),
            None
        );
        assert_eq!(
            legacy_retryable_runtime_reason("transport temporarily unavailable", false),
            Some("transient_runtime")
        );
    }
}
