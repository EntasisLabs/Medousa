//! Shared execution of prepared turns. Host policy selects models, exposes tools,
//! persists checkpoints and publishes terminal outcomes; this layer owns bounded
//! provider streaming and runs the same prompt/tool completion paths for all hosts.
use crate::ports::RouteReplayFence;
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
use std::sync::Arc;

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
    Complete(Box<Result<ToolLoopExecutionResponse>>),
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
    pub replay_blocked: &'a mut bool,
}

// A failed boundary write must not authorize replay from an older snapshot.
// Keep the failure sticky for the attempt, even if a later write succeeds.
struct ReplayCheckpoint {
    inner: std::sync::Arc<dyn crate::ActiveTurnCheckpointSink>,
    write_failed: std::sync::atomic::AtomicBool,
}
impl crate::ActiveTurnCheckpointSink for ReplayCheckpoint {
    fn begin_tool_batch(&self, ids: &[String]) -> std::result::Result<(), String> {
        let result = self.inner.begin_tool_batch(ids);
        if result.is_err() {
            self.write_failed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        result
    }
    fn persist_boundary(
        &self,
        state: crate::checkpoint::ToolLoopCheckpointState,
    ) -> std::result::Result<(), String> {
        let result = self.inner.persist_boundary(state);
        if result.is_err() {
            self.write_failed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        result
    }
    fn mark_status(
        &self,
        status: crate::checkpoint::ActiveTurnCheckpointStatus,
        boundary: crate::checkpoint::SafeCheckpointBoundary,
        reason: Option<&str>,
        state: Option<&crate::TurnOrchestrationState>,
    ) -> std::result::Result<(), String> {
        let result = self.inner.mark_status(status, boundary, reason, state);
        if result.is_err() {
            self.write_failed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        result
    }
    fn latest_safe_resume(
        &self,
    ) -> std::result::Result<Option<crate::ActiveTurnResumeState>, String> {
        if self.write_failed.load(std::sync::atomic::Ordering::Acquire) {
            return Err("unsafe checkpoint replay: boundary write failed".into());
        }
        self.inner.latest_safe_resume()
    }
    fn set_model_route(&self, provider: &str, model: &str) -> std::result::Result<(), String> {
        self.inner.set_model_route(provider, model)
    }
}

fn unresolved_tool(error: &StasisError) -> bool {
    matches!(error, StasisError::PortFailure(reason) if reason == crate::tool_loop::UNKNOWN_TOOL_OUTCOME)
}

fn cancelled() -> bool {
    crate::active_turn_execution_boundary().is_some_and(|boundary| {
        boundary.cancellation().is_cancelled()
            || boundary
                .deadline()
                .is_some_and(|deadline| deadline <= std::time::Instant::now())
    })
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
        let checkpoint = target.checkpoint.as_ref().map(|inner| {
            std::sync::Arc::new(ReplayCheckpoint {
                inner: inner.clone(),
                write_failed: false.into(),
            }) as std::sync::Arc<dyn crate::ActiveTurnCheckpointSink>
        });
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
                checkpoint.clone(),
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
            *target.replay_blocked |= report.emitted;
            let err = match result {
                Ok(response) => return TargetAttemptOutcome::Complete(Box::new(Ok(response))),
                Err(err) => err,
            };
            if unresolved_tool(&err)
                || crate::tool_loop::provider_rejection(&err.to_string()).is_some()
            {
                // Neither target failover nor hosted recovery may repeat this effect.
                *target.replay_blocked = true;
                return TargetAttemptOutcome::Complete(Box::new(Err(err)));
            }
            let failure = classify(&err.to_string());
            *target.last_error = failure.debug_message;
            if report.emitted {
                sink.notice("◈ retry_policy retry_count=0 retry_reason=visible_output".to_string())
                    .await;
                return TargetAttemptOutcome::Complete(Box::new(Err(err)));
            }
            if cancelled() || (target.require_safe_resume && checkpoint.is_none()) {
                return TargetAttemptOutcome::Complete(Box::new(Err(err)));
            }
            if let Some(checkpoint) = &checkpoint {
                match checkpoint.latest_safe_resume() {
                    Ok(None) if target.require_safe_resume => {
                        return TargetAttemptOutcome::Complete(Box::new(Err(
                            StasisError::PortFailure(
                                "unsafe checkpoint replay: no safe resume".into(),
                            ),
                        )));
                    }
                    Ok(resume) => *target.resume = resume,
                    Err(err) => {
                        return TargetAttemptOutcome::Complete(Box::new(Err(
                            StasisError::PortFailure(err),
                        )));
                    }
                }
            }
            if failure.retry_same_target && retries < 1 {
                retries += 1;
                sink.notice(route_notice(&format!("retry_{}", failure.category)))
                    .await;
                if let Err(error) = crate::await_turn_boundary(tokio::time::sleep(
                    std::time::Duration::from_millis(400),
                ))
                .await
                {
                    return TargetAttemptOutcome::Complete(Box::new(Err(
                        StasisError::PortFailure(error.to_string()),
                    )));
                }
                continue;
            }
            if failure.advance_fallback {
                sink.notice(route_notice(&failure.category)).await;
                return TargetAttemptOutcome::NextTarget;
            }
            return TargetAttemptOutcome::Complete(Box::new(Err(err)));
        }
    }
}

pub fn retryable_runtime_reason(err_text: &str) -> Option<&'static str> {
    if crate::tool_loop::provider_rejection(err_text).is_some() {
        return None;
    }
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

/// A host-prepared eligible route. Construction may resolve credentials and
/// model-specific tool visibility, but execution and fallback belong here.
pub struct PreparedRoute {
    pub provider: String,
    pub model: String,
    pub pipeline: MedousaToolLoopPipeline,
    pub request: ToolLoopExecutionRequest,
    pub prior_messages: Vec<ChatMessage>,
    pub gate: crate::ToolLoopCompletionGateConfig,
}

pub struct FollowupRequest {
    pub request: ToolLoopExecutionRequest,
    pub prior_messages: Vec<ChatMessage>,
}

/// Shared mutable per-turn state, including all routes and follow-up attempts.
pub struct RoutedTurn<'a> {
    pub turn_id: u64,
    pub sink: &'a SharedAgentStreamSink,
    pub route_count: usize,
    pub current_user_message: ChatMessage,
    pub orchestration: &'a mut crate::TurnOrchestrationState,
    pub budget: &'a crate::TurnBudget,
    pub session_scratch: &'a medousa_engine::TurnScratchpad,
    pub scratch: &'a mut Option<medousa_engine::TurnScratchpad>,
    pub max_rounds: usize,
    pub round_ceiling: usize,
    pub checkpoint: Option<std::sync::Arc<dyn crate::ActiveTurnCheckpointSink>>,
    pub resume: &'a mut Option<crate::ActiveTurnResumeState>,
    pub require_safe_resume: bool,
    pub followup_pipeline: &'a MedousaToolLoopPipeline,
    pub followup_gate: &'a crate::ToolLoopCompletionGateConfig,
    pub continuation_rounds: usize,
    pub continuation_ceiling: usize,
    pub retry_rounds: usize,
    pub retry_ceiling: usize,
    pub retry_count: usize,
    pub retry_request: FollowupRequest,
}

/// Primary-only prepared execution. Without a checkpoint, completed model
/// responses and attempted tools close the replay boundary.
pub struct PreparedTurnRequest<'a> {
    pub turn_id: u64,
    pub sink: &'a SharedAgentStreamSink,
    pub route_count: usize,
    pub current_user_message: ChatMessage,
    pub orchestration: &'a mut crate::TurnOrchestrationState,
    pub budget: &'a crate::TurnBudget,
    pub session_scratch: &'a medousa_engine::TurnScratchpad,
    pub scratch: &'a mut Option<medousa_engine::TurnScratchpad>,
    pub max_rounds: usize,
    pub round_ceiling: usize,
    pub checkpoint: Option<std::sync::Arc<dyn crate::ActiveTurnCheckpointSink>>,
    pub resume: &'a mut Option<crate::ActiveTurnResumeState>,
}

/// Both entry points use the same ordered target driver. Continuation and
/// runtime retry are available only through the RoutedTurn configuration.
pub enum RoutedTurnInput<'a> {
    Hosted {
        turn: Box<RoutedTurn<'a>>,
        /// Prepare routes lazily under the turn's cancellation boundary, as
        /// the SDK prepared entry point does.
        prepared_routes: bool,
    },
    Prepared(PreparedTurnRequest<'a>),
}

impl<'a> RoutedTurnInput<'a> {
    /// A hosted turn, with continuation and retry, whose routes are prepared
    /// like an SDK prepared turn.
    pub fn prepared_hosted(turn: RoutedTurn<'a>) -> Self {
        Self::Hosted {
            turn: Box::new(turn),
            prepared_routes: true,
        }
    }
}

impl<'a> From<RoutedTurn<'a>> for RoutedTurnInput<'a> {
    fn from(turn: RoutedTurn<'a>) -> Self {
        Self::Hosted {
            turn: Box::new(turn),
            prepared_routes: false,
        }
    }
}

impl<'a> From<PreparedTurnRequest<'a>> for RoutedTurnInput<'a> {
    fn from(turn: PreparedTurnRequest<'a>) -> Self {
        Self::Prepared(turn)
    }
}

impl RoutedTurn<'_> {
    fn primary(&mut self) -> PreparedTurnRequest<'_> {
        PreparedTurnRequest {
            turn_id: self.turn_id,
            sink: self.sink,
            route_count: self.route_count,
            current_user_message: self.current_user_message.clone(),
            orchestration: self.orchestration,
            budget: self.budget,
            session_scratch: self.session_scratch,
            scratch: self.scratch,
            max_rounds: self.max_rounds,
            round_ceiling: self.round_ceiling,
            checkpoint: self.checkpoint.clone(),
            resume: self.resume,
        }
    }
}

struct PrimaryOutcome {
    first: Option<Result<ToolLoopExecutionResponse>>,
    last_error: String,
    replay_blocked: bool,
}

pub enum RoutedTurnOutcome {
    Primary(ToolLoopExecutionResponse),
    Recovered(ToolLoopExecutionResponse),
    RetryBudgetDenied,
    Failed(String),
}

fn mark_failure(
    checkpoint: Option<&dyn crate::ActiveTurnCheckpointSink>,
    orchestration: &crate::TurnOrchestrationState,
    reason: &str,
    budget_denied: bool,
) {
    use crate::checkpoint::{
        ActiveTurnCheckpointStatus as Status, SafeCheckpointBoundary as Boundary,
    };
    if let Some(checkpoint) = checkpoint {
        let (status, boundary) = if budget_denied {
            (Status::BudgetExhausted, Boundary::BudgetExhausted)
        } else {
            (Status::RecoverableFailure, Boundary::RecoverableFailure)
        };
        if let Err(error) =
            checkpoint.mark_status(status, boundary, Some(reason), Some(orchestration))
        {
            tracing::warn!(%error, ?status, ?boundary, "failed to update turn checkpoint status");
        }
    }
}

impl RoutedTurn<'_> {
    fn mark_failure(&self, reason: &str, budget_denied: bool) {
        mark_failure(
            self.checkpoint.as_deref(),
            self.orchestration,
            reason,
            budget_denied,
        );
    }

    async fn followup(
        &mut self,
        stream: &TurnOrchestration,
        request: FollowupRequest,
        rounds: usize,
        ceiling: usize,
        fence: Option<&Arc<RouteReplayFence>>,
    ) -> (Result<ToolLoopExecutionResponse>, ProviderStreamReport) {
        let seed = crate::turn_context::scratch_seed_for_tool_loop(
            self.session_scratch,
            self.scratch.as_ref(),
        );
        let mut gate = self.followup_gate.bind(
            self.orchestration,
            self.budget,
            self.scratch,
            rounds,
            ceiling,
            seed,
            None,
            None,
        );
        if let Some(fence) = fence {
            gate.runtime_ports = gate.runtime_ports.with_route_replay_fence(fence.clone());
        }
        stream
            .tool_attempt(
                self.followup_pipeline,
                request.request,
                request.prior_messages,
                rounds,
                Some(&mut gate),
                None,
            )
            .await
    }
}

/// These terminal results must be delivered without synthesis. Delivery itself
/// (including worker acknowledgements and checkpoint UI) remains host-owned.
fn terminal_without_continuation(reason: &str) -> bool {
    matches!(
        reason,
        "worker_spawned"
            | "workshop_entered"
            | "cognition_turn_checkpoint"
            | "context_window_checkpoint"
            | "cognition_turn_request_input"
            | "tool_outcome_unknown"
            | "max_rounds_fuse"
            | "stuck_text_only_continue"
            | "repeated_tool_failure"
            | crate::checkpoint::TOOL_ROUND_BUDGET_EXHAUSTED_REASON
            | "workshop_cancelled"
    )
}

impl TurnOrchestration {
    /// Run the routed tool turn through primary, fallback, optional continuation
    /// and legacy recovery. The host may prepare one eligible route at a time,
    /// classify failures and prepare synthesis input; it cannot run an attempt
    /// or choose a state transition through these ports. The primary completion
    /// hook preserves the host's publication point before continuation starts.
    /// All output is drained before returning the terminal outcome to delivery.
    pub async fn run_routed_turn<
        'a,
        Prepare,
        PrepareFuture,
        Publish,
        PublishFuture,
        Continue,
        ContinueFuture,
    >(
        &mut self,
        turn: impl Into<RoutedTurnInput<'a>>,
        prepare: Prepare,
        classify: impl Fn(&str) -> TargetFailurePolicy,
        route_notice: impl Fn(usize, &str) -> String,
        publish: Publish,
        continuation: Continue,
    ) -> RoutedTurnOutcome
    where
        Prepare: FnMut(usize) -> PrepareFuture,
        PrepareFuture: std::future::Future<Output = Option<PreparedRoute>> + Send,
        Publish: FnOnce(bool) -> PublishFuture,
        PublishFuture: std::future::Future<Output = ()> + Send,
        Continue: FnOnce(
            String,
            String,
            Vec<stasis::application::orchestration::tool_loop_pipeline::ToolInvocation>,
        ) -> ContinueFuture,
        ContinueFuture: std::future::Future<Output = Option<FollowupRequest>> + Send,
    {
        let (mut turn, prepared_routes) = match turn.into() {
            RoutedTurnInput::Hosted {
                turn,
                prepared_routes,
            } => (turn, prepared_routes),
            RoutedTurnInput::Prepared(mut turn) => {
                let require_safe_resume = turn.checkpoint.is_some();
                let PrimaryOutcome {
                    first, last_error, ..
                } = self
                    .run_primary_routes(
                        &mut turn,
                        require_safe_resume,
                        true,
                        prepare,
                        &classify,
                        &route_notice,
                    )
                    .await;
                if let Some(result) = &first {
                    publish(result.is_ok()).await;
                }
                let outcome = match first {
                    Some(Ok(response)) => RoutedTurnOutcome::Primary(response),
                    Some(Err(error)) => {
                        turn.orchestration.final_mode = "tool_loop_error_non_retryable".into();
                        let error = error.to_string();
                        mark_failure(
                            turn.checkpoint.as_deref(),
                            turn.orchestration,
                            &error,
                            false,
                        );
                        RoutedTurnOutcome::Failed(error)
                    }
                    None => {
                        turn.orchestration.final_mode = "inference_targets_exhausted".into();
                        let error = if last_error.trim().is_empty() {
                            "all inference targets failed".into()
                        } else {
                            last_error
                        };
                        mark_failure(
                            turn.checkpoint.as_deref(),
                            turn.orchestration,
                            &error,
                            false,
                        );
                        RoutedTurnOutcome::Failed(error)
                    }
                };
                self.drain().await;
                return outcome;
            }
        };
        let require_safe_resume = turn.require_safe_resume;
        let PrimaryOutcome {
            first,
            mut last_error,
            replay_blocked,
        } = self
            .run_primary_routes(
                &mut turn.primary(),
                require_safe_resume,
                prepared_routes,
                prepare,
                &classify,
                &route_notice,
            )
            .await;
        if let Some(result) = &first {
            publish(result.is_ok()).await;
        }
        // Hosted followups have no checkpoint. A recovery attempt may itself
        // run a tool before failing, so guard the entire retry loop.
        let followup_fence = (prepared_routes
            || turn.followup_gate.runtime_ports.native_tool_recovery)
            .then(|| Arc::new(RouteReplayFence::new(prepared_routes)));
        let outcome = match first {
            Some(Ok(mut response)) => {
                turn.sink
                    .notice("◈ fallback_mode=tool_loop retry_count=0 retry_reason=none".into())
                    .await;
                if !turn.require_safe_resume
                    && !cancelled()
                    && !terminal_without_continuation(&response.termination_reason)
                    && let Some(request) = continuation(
                        response.termination_reason.clone(),
                        response.text.clone(),
                        response.tool_invocations.clone(),
                    )
                    .await
                {
                    if crate::budget::try_consume_continuation_budget(
                        turn.sink,
                        turn.orchestration,
                        turn.budget,
                    )
                    .await
                    {
                        turn.orchestration.final_mode = "tool_loop_with_continuation".into();
                        match turn
                            .followup(
                                self,
                                request,
                                turn.continuation_rounds,
                                turn.continuation_ceiling,
                                followup_fence.as_ref(),
                            )
                            .await
                            .0
                        {
                            Ok(next) => {
                                response.text = next.text;
                                response.tool_invocations.extend(next.tool_invocations);
                            }
                            Err(error) => {
                                turn.sink
                                    .notice(format!("⚠ continuation synthesis skipped: {error}"))
                                    .await
                            }
                        }
                    } else {
                        turn.sink
                            .notice("◈ continuation synthesis skipped: turn budget limit".into())
                            .await;
                    }
                }
                RoutedTurnOutcome::Primary(response)
            }
            Some(Err(error)) => {
                let error = error.to_string();
                if !replay_blocked
                    && !cancelled()
                    && let Some(reason) =
                        legacy_retryable_runtime_reason(&error, turn.require_safe_resume)
                {
                    self.recover(&mut turn, reason, error, followup_fence.as_ref())
                        .await
                } else {
                    turn.sink
                        .notice("◈ retry_policy retry_count=0 retry_reason=not_runtime".into())
                        .await;
                    turn.orchestration.final_mode = "tool_loop_error_non_retryable".into();
                    turn.mark_failure(&error, false);
                    RoutedTurnOutcome::Failed(error)
                }
            }
            None => {
                turn.orchestration.final_mode = "inference_targets_exhausted".into();
                if last_error.trim().is_empty() {
                    last_error = "all inference targets failed".into();
                }
                turn.mark_failure(&last_error, false);
                RoutedTurnOutcome::Failed(last_error)
            }
        };
        self.drain().await;
        outcome
    }

    async fn run_primary_routes<Prepare, PrepareFuture>(
        &self,
        turn: &mut PreparedTurnRequest<'_>,
        require_safe_resume: bool,
        prepared: bool,
        mut prepare: Prepare,
        classify: impl Fn(&str) -> TargetFailurePolicy,
        route_notice: impl Fn(usize, &str) -> String,
    ) -> PrimaryOutcome
    where
        Prepare: FnMut(usize) -> PrepareFuture,
        PrepareFuture: std::future::Future<Output = Option<PreparedRoute>> + Send,
    {
        turn.orchestration.final_mode = "tool_loop".into();
        let mut first = None;
        let mut last_error = String::new();
        let mut replay_blocked = false;
        for index in 0..turn.route_count {
            let route = if prepared {
                if cancelled() {
                    first = Some(Err(StasisError::PortFailure("turn cancelled".into())));
                    break;
                }
                match crate::await_turn_boundary(prepare(index)).await {
                    Ok(route) => route,
                    Err(error) => {
                        first = Some(Err(StasisError::PortFailure(error.to_string())));
                        break;
                    }
                }
            } else {
                prepare(index).await
            };
            let Some(mut route) = route else {
                continue;
            };
            if prepared && cancelled() {
                first = Some(Err(StasisError::PortFailure("turn cancelled".into())));
                break;
            }
            let fence = (prepared || route.gate.runtime_ports.native_tool_recovery)
                .then(|| Arc::new(RouteReplayFence::new(prepared)));
            if let Some(fence) = &fence {
                route.gate.runtime_ports = route
                    .gate
                    .runtime_ports
                    .with_route_replay_fence(fence.clone());
            }
            if let Some(checkpoint) = &turn.checkpoint
                && let Err(error) = checkpoint.set_model_route(&route.provider, &route.model)
            {
                if prepared {
                    first = Some(Err(StasisError::PortFailure(format!(
                        "unsafe checkpoint route: {error}"
                    ))));
                    break;
                }
                tracing::warn!(%error, "failed to update turn checkpoint model route");
            }
            turn.sink.notice(route_notice(index, "attempt")).await;
            let has_checkpoint = prepared && turn.checkpoint.is_some();
            let outcome = self
                .run_target(
                    TargetAttempt {
                        pipeline: &route.pipeline,
                        request: route.request,
                        prior_messages: route.prior_messages,
                        current_user_message: turn.current_user_message.clone(),
                        gate: &route.gate,
                        orchestration: turn.orchestration,
                        budget: turn.budget,
                        session_scratch: turn.session_scratch,
                        scratch: turn.scratch,
                        max_rounds: turn.max_rounds,
                        round_ceiling: turn.round_ceiling,
                        checkpoint: turn.checkpoint.clone(),
                        resume: turn.resume,
                        require_safe_resume,
                        last_error: &mut last_error,
                        replay_blocked: &mut replay_blocked,
                    },
                    |error| {
                        let mut policy = classify(error);
                        if fence
                            .as_ref()
                            .is_some_and(|f| f.blocks_replay(has_checkpoint))
                        {
                            policy.retry_same_target = false;
                            policy.advance_fallback = false;
                        }
                        policy
                    },
                    |reason| route_notice(index, reason),
                    turn.sink,
                )
                .await;
            // Hosted turns have an additional recovery path outside the route
            // loop. It must honor the same boundary as retry and fallback.
            replay_blocked |= fence
                .as_ref()
                .is_some_and(|f| f.blocks_replay(has_checkpoint));
            match outcome {
                TargetAttemptOutcome::Complete(result) => {
                    if result.is_ok() {
                        turn.sink
                            .model_receipt(turn.turn_id, route.provider, route.model)
                            .await;
                    }
                    first = Some(*result);
                    break;
                }
                TargetAttemptOutcome::NextTarget => continue,
            }
        }
        PrimaryOutcome {
            first,
            last_error,
            replay_blocked,
        }
    }

    async fn recover(
        &self,
        turn: &mut RoutedTurn<'_>,
        reason: &str,
        mut last_error: String,
        fence: Option<&Arc<RouteReplayFence>>,
    ) -> RoutedTurnOutcome {
        let mut stopped = false;
        for count in 1..=turn.retry_count {
            let rounds = turn.retry_rounds;
            turn.sink.notice(format!("◈ retry_policy retry_count={count} retry_reason={reason} fallback_mode=tool_loop rounds={rounds}")).await;
            if !crate::budget::try_consume_retry_budget(turn.sink, turn.orchestration, turn.budget)
                .await
            {
                turn.orchestration.final_mode = "tool_loop_retry_budget_denied".into();
                turn.mark_failure("turn budget exhausted before runtime retry", true);
                return RoutedTurnOutcome::RetryBudgetDenied;
            }
            turn.orchestration.final_mode = "tool_loop_retry".into();
            let request = FollowupRequest {
                request: turn.retry_request.request.clone(),
                prior_messages: turn.retry_request.prior_messages.clone(),
            };
            let (result, report) = turn
                .followup(self, request, rounds, turn.retry_ceiling, fence)
                .await;
            match result {
                Ok(response) => {
                    turn.orchestration.final_mode = "tool_loop_retry_success".into();
                    return RoutedTurnOutcome::Recovered(response);
                }
                Err(error) => {
                    last_error = error.to_string();
                    if report.emitted {
                        stopped = true;
                        turn.sink
                            .notice("◈ retry_policy stopped retry_reason=visible_output".into())
                            .await;
                        break;
                    }
                    if unresolved_tool(&error)
                        || cancelled()
                        || fence.is_some_and(|f| f.blocks_replay(false))
                    {
                        turn.orchestration.final_mode = "tool_loop_error_non_retryable".into();
                        turn.mark_failure(&last_error, false);
                        return RoutedTurnOutcome::Failed(last_error);
                    }
                }
            }
        }
        let error = if stopped {
            turn.orchestration.final_mode = "tool_loop_retry_stopped_after_output".into();
            format!("{reason} (retry stopped after visible output: {last_error})")
        } else {
            turn.orchestration.final_mode = "tool_loop_retry_exhausted".into();
            format!("{reason} (retry exhausted: {last_error})")
        };
        turn.mark_failure(&error, false);
        RoutedTurnOutcome::Failed(error)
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
