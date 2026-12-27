//! Golden-turn characterization tests for the portable production loop.
//!
//! These lock the *observable* turn semantics of the real
//! [`MedousaToolLoopPipeline`] FSM so the Phase 1 hexagonal extraction is
//! provably behavior-preserving. Determinism comes from a scripted
//! [`AiChatClient`] (there is no scripted model provider in the tree) feeding
//! the genuine tool loop + completion gate + runtime presentation ports — i.e.
//! we exercise the production decision code, not a reimplementation of it.
//!
//! What is locked here (the cases the plan calls out):
//! * Direct prose commits immediately, independent of wording,
//! * prose after tools remains chronological ActiveWork until typed terminal,
//! * tool round then `cognition_turn_finish` — terminal commit + tool slicing,
//! * checkpoint / worker-ack handoff termination reasons,
//! * event-driven prose completion before and after tool use,
//! * max-rounds fuse,
//! * streamed content deltas reaching the sink.
//!
//! The terminal *delivery* mapping (which sink method + persisted body a given
//! termination reason produces) is locked separately in `sink_golden` against
//! `InteractiveTurnStreamSink`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use genai::ModelIden;
use genai::adapter::AdapterKind;
use genai::chat::{
    ChatOptions, ChatRequest, ChatResponse, ContentPart, MessageContent, Tool, ToolCall,
};
use serde_json::{Value, json};
use sha2::Digest as _;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use stasis::application::orchestration::prompt_pipeline::PromptExecutionContext;
use stasis::application::orchestration::tool_loop_pipeline::{
    ToolCallMode, ToolLoopExecutionRequest,
};
use stasis::application::orchestration::tool_registry::{
    InMemoryToolRegistry, StasisTool, ToolRegistry,
};
use stasis::domain::errors::{Result as StasisResult, StasisError};
use stasis::ports::outbound::ai_chat_client::{AiChatClient, StreamDelta};

use crate::execution_boundary::{TurnExecutionBoundary, with_turn_execution_boundary};
use crate::loop_gate::ToolLoopCompletionGate;
use crate::ports::{
    HydratedToolObservation, RuntimePortFuture, RuntimePorts, ToolObservationHydrationPort,
    ToolObservationHydrationRequest, ToolRunEventPort, ToolRunFinish, ToolRunStart,
    TurnPresentationPort,
};
use crate::tool_loop::MedousaToolLoopPipeline;
use crate::turn_control::COGNITION_TURN;

// ── Scripted model provider ──────────────────────────────────────────────────

fn mock_iden() -> ModelIden {
    ModelIden::from_static(AdapterKind::OpenAI, "golden-mock")
}

fn text_response(text: &str) -> ChatResponse {
    ChatResponse {
        content: MessageContent::from(text.to_string()),
        reasoning_content: None,
        model_iden: mock_iden(),
        provider_model_iden: mock_iden(),
        stop_reason: None,
        usage: Default::default(),
        captured_raw_body: None,
        response_id: None,
    }
}

fn tool_call(name: &str, args: Value) -> ToolCall {
    ToolCall {
        call_id: format!("call-{name}"),
        fn_name: name.to_string(),
        fn_arguments: args,
        thought_signatures: None,
    }
}

fn finish_call(message: &str) -> ToolCall {
    tool_call(
        COGNITION_TURN,
        json!({ "action": "turn.finish", "message": message }),
    )
}

fn silent_finish_call() -> ToolCall {
    tool_call(
        COGNITION_TURN,
        json!({
            "action": "turn.finish",
            "intent": "Deliver the completed work and close the turn"
        }),
    )
}

fn checkpoint_call(message: &str) -> ToolCall {
    tool_call(
        COGNITION_TURN,
        json!({ "action": "turn.checkpoint", "message": message }),
    )
}

fn request_input_call(message: &str) -> ToolCall {
    tool_call(
        COGNITION_TURN,
        json!({ "action": "turn.request_input", "message": message }),
    )
}

fn register_golden_turn_tool(registry: &InMemoryToolRegistry) {
    registry.register_tool(GoldenTurnTool).unwrap();
}

fn tool_response(calls: Vec<ToolCall>) -> ChatResponse {
    ChatResponse {
        content: MessageContent::from_tool_calls(calls),
        reasoning_content: None,
        model_iden: mock_iden(),
        provider_model_iden: mock_iden(),
        stop_reason: None,
        usage: Default::default(),
        captured_raw_body: None,
        response_id: None,
    }
}

fn prose_and_tool_response(text: &str, call: ToolCall) -> ChatResponse {
    ChatResponse {
        content: MessageContent::from_parts(vec![
            ContentPart::Text(text.to_string()),
            ContentPart::ToolCall(call),
        ]),
        reasoning_content: None,
        model_iden: mock_iden(),
        provider_model_iden: mock_iden(),
        stop_reason: None,
        usage: Default::default(),
        captured_raw_body: None,
        response_id: None,
    }
}

/// Deterministic scripted chat client. Each model round pops the next scripted
/// response; once the script is exhausted it saturates on the final step.
struct ScriptedClient {
    steps: Vec<ChatResponse>,
    idx: Mutex<usize>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl ScriptedClient {
    fn new(steps: Vec<ChatResponse>) -> Self {
        assert!(!steps.is_empty(), "scripted client needs at least one step");
        Self {
            steps,
            idx: Mutex::new(0),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn next(&self) -> ChatResponse {
        let mut idx = self.idx.lock().unwrap();
        let pick = (*idx).min(self.steps.len() - 1);
        *idx += 1;
        self.steps[pick].clone()
    }

    fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl AiChatClient for ScriptedClient {
    async fn complete(
        &self,
        request: ChatRequest,
        _options: Option<&ChatOptions>,
    ) -> StasisResult<ChatResponse> {
        self.requests.lock().unwrap().push(request);
        Ok(self.next())
    }

    async fn complete_stream(
        &self,
        request: ChatRequest,
        _options: Option<&ChatOptions>,
        chunk_tx: Option<&mpsc::Sender<StreamDelta>>,
    ) -> StasisResult<ChatResponse> {
        self.requests.lock().unwrap().push(request);
        let response = self.next();
        if let (Some(tx), Some(text)) = (chunk_tx, response.first_text()) {
            tx.send(StreamDelta::Content(text.to_string()))
                .await
                .map_err(|_| StasisError::StreamClosed)?;
        }
        Ok(response)
    }
}

/// Scripted provider that advances Tokio's paused clock before each response.
/// This keeps long-running loop tests deterministic without replacing any
/// production tool-loop decisions.
struct DelayedScriptedClient {
    inner: ScriptedClient,
    delay: Duration,
}

#[async_trait]
impl AiChatClient for DelayedScriptedClient {
    async fn complete(
        &self,
        request: ChatRequest,
        options: Option<&ChatOptions>,
    ) -> StasisResult<ChatResponse> {
        tokio::time::sleep(self.delay).await;
        self.inner.complete(request, options).await
    }

    async fn complete_stream(
        &self,
        request: ChatRequest,
        options: Option<&ChatOptions>,
        chunk_tx: Option<&mpsc::Sender<StreamDelta>>,
    ) -> StasisResult<ChatResponse> {
        tokio::time::sleep(self.delay).await;
        self.inner.complete_stream(request, options, chunk_tx).await
    }
}

// ── Generic data tool (stands in for any non-control tool) ───────────────────

struct DataProbeTool;

struct GoldenTurnTool;

#[async_trait]
impl StasisTool for GoldenTurnTool {
    fn name(&self) -> &str {
        COGNITION_TURN
    }

    async fn invoke(&self, _input: Value) -> StasisResult<Value> {
        Ok(json!({ "ok": true }))
    }
}

#[async_trait]
impl StasisTool for DataProbeTool {
    fn name(&self) -> &str {
        "data_probe"
    }

    async fn invoke(&self, input: Value) -> StasisResult<Value> {
        if input["review_unavailable"] == true {
            let error = StasisError::PortFailure("no sealed evidence for this undertaking".into());
            crate::tool_loop::record_read_failure(self.name(), &error);
            return Err(error);
        }
        if input["missing_field"] == true {
            return Err(crate::tool_loop::reject_tool_input(
                self.name(),
                "missing required field: destination",
            ));
        }
        Ok(json!({ "ok": true, "echo": input }))
    }
}

struct FailedProbeTool;

#[async_trait]
impl StasisTool for FailedProbeTool {
    fn name(&self) -> &str {
        "failed_probe"
    }
    async fn invoke(&self, input: Value) -> StasisResult<Value> {
        if input["transport_error"] == true {
            Err(StasisError::PortFailure(
                "temporary connection failure".into(),
            ))
        } else {
            Ok(json!({"ok": false, "completed": true, "exit_code": 1, "output": "test failed"}))
        }
    }
}

struct PendingProbeTool;

#[async_trait]
impl StasisTool for PendingProbeTool {
    fn name(&self) -> &str {
        "pending_probe"
    }

    async fn invoke(&self, _input: Value) -> StasisResult<Value> {
        Ok(json!({"ok": false, "status": "running", "work_id": "work-pending"}))
    }
}

struct LargeDataProbeTool;

#[async_trait]
impl StasisTool for LargeDataProbeTool {
    fn name(&self) -> &str {
        "large_data_probe"
    }

    async fn invoke(&self, _input: Value) -> StasisResult<Value> {
        Ok(json!({
            "ok": true,
            "path": "large.log",
            "orientation": {"next": "query a narrower diagnostic range"},
            "content": "x".repeat(100_000),
        }))
    }
}

struct ScreenshotProbeTool;

#[async_trait]
impl StasisTool for ScreenshotProbeTool {
    fn name(&self) -> &str {
        "screenshot_probe"
    }

    async fn invoke(&self, _input: Value) -> StasisResult<Value> {
        Ok(json!({
            "ok": true,
            "screenshot": { "artifact_id": "art:golden:screenshot:abc" }
        }))
    }
}

struct GoldenScreenshotHydrationPort;

impl ToolObservationHydrationPort for GoldenScreenshotHydrationPort {
    fn accepts(&self, tool_name: &str) -> bool {
        tool_name == "screenshot_probe"
    }

    fn hydrate(
        &self,
        request: ToolObservationHydrationRequest,
    ) -> RuntimePortFuture<Result<Option<HydratedToolObservation>, String>> {
        Box::pin(async move {
            let bytes = b"\x89PNG\r\n\x1a\ngolden-pixels".to_vec();
            Ok(Some(HydratedToolObservation {
                tool_name: request.tool_name,
                source_call_id: request.source_call_id,
                artifact_id: "art:golden:screenshot:abc".to_string(),
                content_type: "image/png".to_string(),
                sha256: format!("{:x}", sha2::Sha256::digest(&bytes)),
                bytes,
                untrusted_content: true,
            }))
        })
    }
}

struct OneShotRoundContext {
    emitted: AtomicBool,
}

impl OneShotRoundContext {
    fn new() -> Self {
        Self {
            emitted: AtomicBool::new(false),
        }
    }
}

impl super::turn_context::ToolRoundContextProvider for OneShotRoundContext {
    fn context_for_next_round(&self) -> StasisResult<Option<String>> {
        Ok((!self.emitted.swap(true, Ordering::SeqCst))
            .then(|| "[TEST_ENGINEERING_DELTA] revision=2".to_string()))
    }
}

struct RevisionPointer(AtomicU64);

impl super::turn_context::ToolRoundContextProvider for RevisionPointer {
    fn context_for_next_round(&self) -> StasisResult<Option<String>> {
        Ok(Some(format!(
            "latest={}",
            self.0.fetch_add(1, Ordering::SeqCst) + 1
        )))
    }

    fn replaces_previous_context(&self) -> bool {
        true
    }
}

struct RevealingRegistry {
    revealed: AtomicBool,
}

#[async_trait]
impl ToolRegistry for RevealingRegistry {
    async fn list_tools(&self) -> StasisResult<Vec<Tool>> {
        let mut tools = vec![Tool::new("discover")];
        if self.revealed.load(Ordering::SeqCst) {
            tools.push(Tool::new("revealed_tool"));
        }
        Ok(tools)
    }

    async fn invoke_tool(&self, tool_name: &str, _input: Value) -> StasisResult<Value> {
        if tool_name == "discover" {
            self.revealed.store(true, Ordering::SeqCst);
        }
        Ok(json!({ "ok": true, "tool": tool_name }))
    }
}

// ── Recording runtime ports ──────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ev {
    ToolStarted { tool: String, round: usize },
    ToolFinished { tool: String, round: usize },
    Progress(String),
    Content(String),
}

#[derive(Clone, Default)]
struct CapturingPorts {
    ledger: Arc<Mutex<Vec<crate::loop_state::TurnLedgerRecord>>>,
    events: Arc<Mutex<Vec<Ev>>>,
    notices: Arc<Mutex<Vec<String>>>,
    next_tool_run_id: Arc<AtomicU64>,
}

#[derive(Clone, Default)]
struct CapturingCheckpoints {
    states: Arc<Mutex<Vec<crate::checkpoint::ToolLoopCheckpointState>>>,
}

impl crate::checkpoint::ActiveTurnCheckpointSink for CapturingCheckpoints {
    fn persist_boundary(
        &self,
        state: crate::checkpoint::ToolLoopCheckpointState,
    ) -> std::result::Result<(), String> {
        self.states.lock().unwrap().push(state);
        Ok(())
    }

    fn mark_status(
        &self,
        _status: crate::checkpoint::ActiveTurnCheckpointStatus,
        _boundary: crate::checkpoint::SafeCheckpointBoundary,
        _reason: Option<&str>,
        _orchestration: Option<&crate::budget::TurnOrchestrationState>,
    ) -> std::result::Result<(), String> {
        Ok(())
    }

    fn latest_safe_resume(
        &self,
    ) -> std::result::Result<Option<crate::checkpoint::ActiveTurnResumeState>, String> {
        Ok(None)
    }

    fn set_model_route(&self, _provider: &str, _model: &str) -> std::result::Result<(), String> {
        Ok(())
    }
}

impl crate::ports::TurnLedgerSink for CapturingPorts {
    fn persist(&self, record: &crate::loop_state::TurnLedgerRecord) {
        self.ledger.lock().unwrap().push(record.clone());
    }
}

impl CapturingPorts {
    fn snapshot(&self) -> Vec<Ev> {
        self.events.lock().unwrap().clone()
    }

    fn kinds(&self) -> Vec<String> {
        self.snapshot()
            .into_iter()
            .map(|ev| match ev {
                Ev::ToolStarted { tool, .. } => format!("tool_started:{tool}"),
                Ev::ToolFinished { tool, .. } => format!("tool_finished:{tool}"),
                Ev::Progress(_) => "progress".to_string(),
                Ev::Content(_) => "content".to_string(),
            })
            .collect()
    }

    fn push(&self, ev: Ev) {
        self.events.lock().unwrap().push(ev);
    }
}

impl ToolRunEventPort for CapturingPorts {
    fn started(&self, event: ToolRunStart) -> RuntimePortFuture<String> {
        let tool_run_id = self.next_tool_run_id.fetch_add(1, Ordering::Relaxed);
        self.push(Ev::ToolStarted {
            tool: event.tool_name,
            round: event.tool_round,
        });
        Box::pin(async move { format!("golden-tool-run-{tool_run_id}") })
    }

    fn finished(&self, event: ToolRunFinish) -> RuntimePortFuture<()> {
        self.push(Ev::ToolFinished {
            tool: event.invocation.tool_name,
            round: event.tool_round,
        });
        Box::pin(async {})
    }
}

impl TurnPresentationPort for CapturingPorts {
    fn notice(&self, message: String) -> RuntimePortFuture<()> {
        self.notices.lock().unwrap().push(message);
        Box::pin(async {})
    }

    fn turn_progress(
        &self,
        _stream_turn_id: u64,
        message: String,
        _tool_names: Vec<String>,
    ) -> RuntimePortFuture<()> {
        self.push(Ev::Progress(message));
        Box::pin(async {})
    }
}

// ── Harness ──────────────────────────────────────────────────────────────────

struct GoldenOutcome {
    ledger: Vec<crate::loop_state::TurnLedgerRecord>,
    checkpoints: Vec<crate::checkpoint::ToolLoopCheckpointState>,
    notices: Vec<String>,
    text: String,
    termination_reason: String,
    rounds_executed: usize,
    tool_invocations: Vec<String>,
    events: Vec<Ev>,
    event_kinds: Vec<String>,
    streamed: Vec<String>,
    request_count: usize,
    request_messages: Vec<String>,
}

fn golden_execution_boundary() -> Arc<TurnExecutionBoundary> {
    Arc::new(TurnExecutionBoundary::new(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(60),
    ))
}

#[test]
fn tool_loop_future_stays_small_for_scoped_callers() {
    let pipeline = MedousaToolLoopPipeline::new(
        Arc::new(ScriptedClient::new(vec![text_response("done")])),
        Arc::new(InMemoryToolRegistry::default()),
    );
    let mut gate = ToolLoopCompletionGate::new_for_execution(1, RuntimePorts::new(), 3);
    let future = pipeline.execute_with_stream_prior_messages_max_rounds(
        ToolLoopExecutionRequest {
            user_prompt: "check".into(),
            system_prompt: None,
            context: PromptExecutionContext::default(),
            tool_name: String::new(),
            tool_input: Value::Null,
            tool_call_mode: ToolCallMode::Auto,
        },
        Vec::new(),
        None,
        3,
        Some(&mut gate),
        None,
    );
    // Leave headroom for request and scope bookkeeping, but do not let the
    // full loop state machine become inline storage in every caller again.
    let bytes = std::mem::size_of_val(&future);
    assert!(bytes <= 4096, "tool loop future occupies {bytes} bytes");
}

/// Run the real tool loop against a scripted model and capture the observable
/// port events + outcome. `stream` toggles the streaming code path and the
/// host-side delta bridge used by the full daemon.
#[path = "golden_window_tests.rs"]
mod window_tests;

fn golden_window_policy() -> crate::inference_window::InferenceWindowPolicy {
    crate::inference_window::InferenceWindowPolicy {
        target: "scripted:large-test-window".into(),
        input_tokens: Some(1_000_000),
        ..Default::default()
    }
}

#[async_trait]
impl medousa_engine::AgentStreamSink for CapturingPorts {
    async fn content_chunk(&self, _: u64, text: String) {
        self.push(Ev::Content(text));
    }
    async fn reasoning_chunk(&self, _: u64, _: String) {}
    async fn agent_response(&self, _: u64, _: String, _: Vec<String>) {}
    async fn agent_error(&self, _: u64, _: String) {}
    async fn notice(&self, message: String) {
        self.notices.lock().unwrap().push(message);
    }
    async fn tool_invoked(&self, _: String, _: String) {}
    async fn tool_payload(
        &self,
        _: String,
        _: Value,
        _: Value,
        _: Option<medousa_engine::receipt::ArtifactReceiptMeta>,
        _: Option<medousa_engine::receipt::ArtifactReceiptMeta>,
    ) {
    }
}

async fn run_golden(
    user_prompt: &str,
    steps: Vec<ChatResponse>,
    max_rounds: usize,
    stream: bool,
) -> GoldenOutcome {
    run_profile(
        user_prompt,
        steps,
        max_rounds,
        stream,
        crate::completion_fsm::TurnCompletionProfile::ForegroundPrincipal,
    )
    .await
}

async fn run_profile(
    user_prompt: &str,
    steps: Vec<ChatResponse>,
    max_rounds: usize,
    stream: bool,
    profile: crate::completion_fsm::TurnCompletionProfile,
) -> GoldenOutcome {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(DataProbeTool).unwrap();
    registry.register_tool(FailedProbeTool).unwrap();
    registry.register_tool(PendingProbeTool).unwrap();
    register_golden_turn_tool(&registry);

    let client = Arc::new(ScriptedClient::new(steps));
    let registry = Arc::new(registry);
    let pipeline = MedousaToolLoopPipeline::new(client.clone(), registry.clone())
        .with_window_policy(golden_window_policy());

    let capturing_ports = Arc::new(CapturingPorts::default());
    let runtime_ports = RuntimePorts::new()
        .with_ledger_sink(capturing_ports.clone())
        .with_tool_run_events(capturing_ports.clone())
        .with_turn_presentation(capturing_ports.clone());
    let checkpoints = CapturingCheckpoints::default();
    let mut gate = ToolLoopCompletionGate::new_for_execution(1, runtime_ports, max_rounds);
    gate.completion_profile = profile;
    gate.active_turn_checkpoint_sink = Some(Arc::new(checkpoints.clone()));
    // Golden fixtures exercise the legacy ceiling contract explicitly. Product
    // executions default to unlimited rounds unless the compatibility flag is on.
    gate.enforce_tool_round_limit = true;

    let request = ToolLoopExecutionRequest {
        user_prompt: user_prompt.to_string(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };

    let response = if stream {
        let mut turn =
            crate::turn_orchestration::TurnOrchestration::new(capturing_ports.clone(), 1);
        use crate::turn_orchestration::{
            FollowupRequest, PreparedRoute, RoutedTurn, RoutedTurnOutcome, TargetFailurePolicy,
        };
        let config = crate::ToolLoopCompletionGateConfig {
            stream_turn_id: 1,
            runtime_ports: gate.runtime_ports.clone(),
            max_text_only_stuck_continues: gate.max_text_only_stuck_continues,
            enforce_tool_round_limit: true,
            parent_turn_correlation_id: None,
            skip_avec_ritual_check: false,
            hard_tool_round_ceiling: None,
            require_operator_budget_gate: false,
            completion_profile: gate.completion_profile,
            cancel_poll_work_id: None,
            steer_poll_work_id: None,
            round_context_provider: None,
            wake_hooks: None,
        };
        let mut state = crate::TurnOrchestrationState::default();
        let budget = crate::TurnBudget {
            max_llm_calls_total: 1000,
            max_tool_loop_calls: 1000,
            max_prompt_only_calls: 1000,
            max_classifier_calls: 1000,
            max_gatekeeper_calls: 1000,
            max_retries: 1000,
            max_continuations: 1000,
        };
        let sink: medousa_engine::SharedAgentStreamSink = capturing_ports.clone();
        let mut route = Some(PreparedRoute {
            provider: "offline".into(),
            model: "scripted".into(),
            pipeline: MedousaToolLoopPipeline::new(client.clone(), registry.clone())
                .with_window_policy(golden_window_policy()),
            request: request.clone(),
            prior_messages: Vec::new(),
            gate: config.clone(),
        });
        let outcome = with_turn_execution_boundary(
            golden_execution_boundary(),
            turn.run_routed_turn(
                RoutedTurn {
                    turn_id: 1,
                    sink: &sink,
                    route_count: 1,
                    current_user_message: genai::chat::ChatMessage::user(user_prompt),
                    orchestration: &mut state,
                    budget: &budget,
                    session_scratch: &Default::default(),
                    scratch: &mut None,
                    max_rounds,
                    round_ceiling: max_rounds,
                    checkpoint: Some(Arc::new(checkpoints.clone())),
                    resume: &mut None,
                    require_safe_resume: true,
                    followup_pipeline: &pipeline,
                    followup_gate: &config,
                    continuation_rounds: max_rounds,
                    continuation_ceiling: max_rounds,
                    retry_rounds: max_rounds,
                    retry_ceiling: max_rounds,
                    retry_count: 0,
                    retry_request: FollowupRequest {
                        request,
                        prior_messages: Vec::new(),
                    },
                },
                |_| std::future::ready(route.take()),
                |error| TargetFailurePolicy {
                    debug_message: error.into(),
                    category: "test_failure".into(),
                    retry_same_target: false,
                    advance_fallback: false,
                },
                |_, reason| reason.to_string(),
                |_| std::future::ready(()),
                |_, _, _| std::future::ready(None),
            ),
        )
        .await;
        match outcome {
            RoutedTurnOutcome::Primary(response) => Ok(response),
            RoutedTurnOutcome::Failed(error) => Err(StasisError::PortFailure(error)),
            _ => panic!("unexpected recovery"),
        }
    } else {
        with_turn_execution_boundary(
            golden_execution_boundary(),
            pipeline.execute_with_stream_prior_messages_max_rounds(
                request,
                Vec::new(),
                None,
                max_rounds,
                Some(&mut gate),
                None,
            ),
        )
        .await
    }
    .expect("golden tool loop should not error");
    let streamed: Vec<_> = capturing_ports
        .snapshot()
        .into_iter()
        .filter_map(|ev| match ev {
            Ev::Content(text) => Some(text),
            _ => None,
        })
        .collect();

    let model_requests = client.requests();
    GoldenOutcome {
        ledger: capturing_ports.ledger.lock().unwrap().clone(),
        checkpoints: checkpoints.states.lock().unwrap().clone(),
        notices: capturing_ports.notices.lock().unwrap().clone(),
        text: response.text,
        termination_reason: response.termination_reason,
        rounds_executed: response.rounds_executed,
        tool_invocations: response
            .tool_invocations
            .iter()
            .map(|inv| inv.tool_name.clone())
            .collect(),
        events: capturing_ports.snapshot(),
        event_kinds: capturing_ports.kinds(),
        streamed,
        request_count: model_requests.len(),
        request_messages: model_requests
            .iter()
            .map(|request| format!("{:?}", request.messages))
            .collect(),
    }
}

// ── Golden cases ─────────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn golden_streaming_tool_loop_can_finish_after_180_virtual_seconds() {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(DataProbeTool).unwrap();
    register_golden_turn_tool(&registry);
    let client = Arc::new(DelayedScriptedClient {
        inner: ScriptedClient::new(vec![
            prose_and_tool_response(
                "First progress update.",
                tool_call("data_probe", json!({ "q": "first" })),
            ),
            prose_and_tool_response(
                "Second progress update.",
                tool_call("data_probe", json!({ "q": "second" })),
            ),
            tool_response(vec![finish_call("Both checks are complete.")]),
        ]),
        delay: Duration::from_secs(91),
    });
    let pipeline = MedousaToolLoopPipeline::new(client.clone(), Arc::new(registry));
    let mut gate = ToolLoopCompletionGate::new_for_execution(1, RuntimePorts::new(), 4);
    let request = ToolLoopExecutionRequest {
        user_prompt: "check two items, then report the result".to_string(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };
    let cancellation = CancellationToken::new();
    let start = tokio::time::Instant::now();
    let (chunk_tx, mut chunk_rx) = mpsc::channel::<StreamDelta>(8);
    let bridge = tokio::spawn(async move {
        let mut streamed = Vec::new();
        while let Some(delta) = chunk_rx.recv().await {
            if let StreamDelta::Content(text) = delta {
                streamed.push(text);
            }
        }
        streamed
    });

    let response = with_turn_execution_boundary(
        Arc::new(TurnExecutionBoundary::new(cancellation.clone(), None)),
        pipeline.execute_with_stream_prior_messages_max_rounds(
            request,
            Vec::new(),
            Some(&chunk_tx),
            4,
            Some(&mut gate),
            None,
        ),
    )
    .await
    .expect("streaming tool loop should survive multiple long model rounds");

    drop(chunk_tx);
    let streamed = bridge.await.expect("stream bridge");
    assert!(start.elapsed() > Duration::from_secs(180));
    assert!(!cancellation.is_cancelled());
    assert_eq!(response.termination_reason, "cognition_turn_finish");
    assert_eq!(response.rounds_executed, 3);
    assert_eq!(response.text, "Both checks are complete.");
    assert_eq!(
        response
            .tool_invocations
            .iter()
            .map(|invocation| invocation.tool_name.as_str())
            .collect::<Vec<_>>(),
        vec!["data_probe", "data_probe", COGNITION_TURN]
    );
    assert_eq!(
        streamed,
        vec!["First progress update.", "Second progress update."]
    );
    assert_eq!(client.inner.requests().len(), 3);
}

#[tokio::test]
async fn golden_screenshot_pixels_are_transient_between_model_rounds() {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(ScreenshotProbeTool).unwrap();
    register_golden_turn_tool(&registry);
    let client = Arc::new(ScriptedClient::new(vec![
        tool_response(vec![tool_call("screenshot_probe", json!({}))]),
        tool_response(vec![tool_call("screenshot_probe", json!({}))]),
        tool_response(vec![finish_call("Done after inspecting the pixels.")]),
    ]));
    let pipeline = MedousaToolLoopPipeline::new(client.clone(), Arc::new(registry))
        .with_window_policy(golden_window_policy());
    let runtime_ports = RuntimePorts::new()
        .with_tool_observation_hydration(Arc::new(GoldenScreenshotHydrationPort));
    let mut gate = ToolLoopCompletionGate::new_for_execution(1, runtime_ports, 4);
    let request = ToolLoopExecutionRequest {
        user_prompt: "inspect two browser frames".to_string(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };

    let response = with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute_with_stream_prior_messages_max_rounds(
            request,
            Vec::new(),
            None,
            4,
            Some(&mut gate),
            None,
        ),
    )
    .await
    .expect("tool loop");

    assert_eq!(response.termination_reason, "cognition_turn_finish");
    let requests = client.requests();
    assert_eq!(requests.len(), 3);
    for request in &requests[1..] {
        let binary_count = request
            .messages
            .iter()
            .flat_map(|message| message.content.parts())
            .filter(|part| matches!(part, ContentPart::Binary(_)))
            .count();
        assert_eq!(binary_count, 1, "only the newest pixels remain attached");
        assert!(request.messages.iter().any(|message| {
            message.content.parts().iter().any(|part| {
                part.as_text()
                    .is_some_and(|text| text.contains("[MEDOUSA_RUNTIME_TOOL_OBSERVATION]"))
            })
        }));
    }
}

#[tokio::test]
async fn golden_first_request_attributes_runtime_layers_and_unknown_media() {
    struct WorkContext;
    impl crate::turn_context::ToolRoundContextProvider for WorkContext {
        fn context_for_next_round(&self) -> StasisResult<Option<String>> {
            Ok(Some("[TEST_FIRST_WORK_CONTEXT]\nwork state 🦀".into()))
        }
        fn replaces_previous_context(&self) -> bool {
            true
        }
    }
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(DataProbeTool).unwrap();
    let client = Arc::new(ScriptedClient::new(vec![text_response("Direct answer")]));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let captured = observed.clone();
    let pipeline = MedousaToolLoopPipeline::new(client.clone(), Arc::new(registry))
        .with_window_policy(golden_window_policy())
        .with_first_request_context(crate::request_context::FirstRequestContextConfig {
            inference_observer: None,
            assembly: None,
            observer: Some(Arc::new(move |footprint| {
                captured.lock().unwrap().push(footprint);
                Box::pin(async {})
            })),
        });
    let ports = Arc::new(CapturingPorts::default());
    let mut gate = ToolLoopCompletionGate::new_for_execution(
        1,
        RuntimePorts::new().with_ledger_sink(ports.clone()),
        3,
    );
    gate.enforce_tool_round_limit = true;
    gate.round_context_provider = Some(Arc::new(WorkContext));
    let request = ToolLoopExecutionRequest {
        user_prompt: "prompt αβ".into(),
        system_prompt: Some("policy".into()),
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };
    let current = genai::chat::ChatMessage::user(MessageContent::from_parts(vec![
        ContentPart::Text("prompt αβ".into()),
        ContentPart::from_binary_base64("image/png", "AAAA", None),
    ]));
    with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute_with_stream_prior_messages_max_rounds(
            request,
            Vec::new(),
            None,
            3,
            Some(&mut gate),
            Some(current),
        ),
    )
    .await
    .unwrap();
    let requests = client.requests();
    assert_eq!(requests.len(), 1);
    let footprints = observed.lock().unwrap();
    assert_eq!(footprints.len(), 1);
    let footprint = &footprints[0];
    let report = footprint.first_request_context.as_ref().unwrap();
    assert!(report.reconciled, "{report:?}");
    let cost = crate::context::ContextCost::messages(&requests[0].messages).saturating_add(
        crate::context::ContextCost::text(
            requests[0]
                .system
                .as_ref()
                .map_or(0, |text| text.chars().count())
                + report.schema_chars,
        ),
    );
    assert_eq!(report.decisions.cost, cost);
    assert_eq!(Some(cost), footprint.content_cost);
    assert_eq!(cost.unknown_parts, 1);
    for (id, owner) in [
        ("turn_scratch", crate::context::ContextOwner::UnitOfWork),
        ("turn_control", crate::context::ContextOwner::Host),
        ("round_context", crate::context::ContextOwner::UnitOfWork),
    ] {
        assert!(
            report
                .decisions
                .contributions
                .iter()
                .any(|item| item.id == id && item.owner == owner && item.cost.text_chars > 0),
            "missing {id}: {report:?}"
        );
    }
    assert!(requests[0].messages.iter().any(|message| {
        message
            .content
            .first_text()
            .is_some_and(|text| text.contains("TEST_FIRST_WORK_CONTEXT"))
    }));
    let ledger = ports.ledger.lock().unwrap();
    let inference = ledger
        .iter()
        .find_map(|record| record.inference.as_ref())
        .unwrap();
    assert_eq!(
        inference
            .request
            .first_request_context
            .as_ref()
            .unwrap()
            .decisions
            .cost,
        cost
    );
}

#[tokio::test]
async fn golden_round_context_is_injected_before_the_next_inference() {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(DataProbeTool).unwrap();
    register_golden_turn_tool(&registry);
    let client = Arc::new(ScriptedClient::new(vec![
        tool_response(vec![tool_call("data_probe", json!({ "q": "state" }))]),
        tool_response(vec![finish_call("Done after observing the delta.")]),
    ]));
    let pipeline = MedousaToolLoopPipeline::new(client.clone(), Arc::new(registry));
    let mut gate = ToolLoopCompletionGate::new_for_execution(1, RuntimePorts::new(), 4);
    gate.round_context_provider = Some(Arc::new(OneShotRoundContext::new()));
    let request = ToolLoopExecutionRequest {
        user_prompt: "probe then finish".to_string(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };

    let response = with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute_with_stream_prior_messages_max_rounds(
            request,
            Vec::new(),
            None,
            4,
            Some(&mut gate),
            None,
        ),
    )
    .await
    .expect("tool loop");
    assert_eq!(response.termination_reason, "cognition_turn_finish");
    let requests = client.requests();
    assert!(requests.len() >= 2);
    assert!(requests[1].messages.iter().any(|message| {
        message
            .content
            .first_text()
            .is_some_and(|text| text.contains("[TEST_ENGINEERING_DELTA]"))
    }));
}

#[tokio::test]
async fn golden_round_pointer_replaces_previous_without_replaying_context() {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(DataProbeTool).unwrap();
    register_golden_turn_tool(&registry);
    let client = Arc::new(ScriptedClient::new(vec![
        tool_response(vec![tool_call("data_probe", json!({ "q": "state" }))]),
        tool_response(vec![tool_call("data_probe", json!({ "q": "more" }))]),
        tool_response(vec![finish_call("Done after observing the delta.")]),
    ]));
    let pipeline = MedousaToolLoopPipeline::new(client.clone(), Arc::new(registry));
    let mut gate = ToolLoopCompletionGate::new_for_execution(1, RuntimePorts::new(), 4);
    gate.round_context_provider = Some(Arc::new(RevisionPointer(AtomicU64::new(0))));
    let request = ToolLoopExecutionRequest {
        user_prompt: "probe then finish".to_string(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };

    let response = with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute_with_stream_prior_messages_max_rounds(
            request,
            Vec::new(),
            None,
            4,
            Some(&mut gate),
            None,
        ),
    )
    .await
    .expect("tool loop");
    assert_eq!(response.termination_reason, "cognition_turn_finish");
    let requests = client.requests();
    assert_eq!(requests.len(), 3);
    for (index, request) in requests.iter().enumerate() {
        let pointers: Vec<_> = request
            .messages
            .iter()
            .filter_map(|message| message.content.first_text())
            .filter(|text| text.starts_with(super::turn_context::ROUND_CONTEXT_PREFIX))
            .collect();
        assert_eq!(pointers.len(), 1);
        assert!(pointers[0].ends_with(&format!("latest={}", index + 1)));
    }
}

#[tokio::test]
async fn golden_large_tool_output_is_bounded_for_model_but_preserved_in_receipt() {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(LargeDataProbeTool).unwrap();
    register_golden_turn_tool(&registry);
    let client = Arc::new(ScriptedClient::new(vec![
        tool_response(vec![tool_call("large_data_probe", json!({}))]),
        tool_response(vec![finish_call("Done after the focused observation.")]),
    ]));
    let pipeline = MedousaToolLoopPipeline::new(client.clone(), Arc::new(registry))
        .with_window_policy(golden_window_policy());
    let request = ToolLoopExecutionRequest {
        user_prompt: "inspect the large probe".to_string(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };

    let response = with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute_with_stream_prior_messages_max_rounds(
            request,
            Vec::new(),
            None,
            4,
            None,
            None,
        ),
    )
    .await
    .expect("tool loop");
    assert_eq!(
        response.tool_invocations[0].tool_output["content"]
            .as_str()
            .map(str::len),
        Some(100_000)
    );
    let requests = client.requests();
    let second_request = format!("{:?}", requests[1].messages);
    assert!(second_request.contains("perception_status"));
    assert!(second_request.contains("bounded"));
    assert!(second_request.contains("query a narrower diagnostic range"));
    assert!(!second_request.contains(&"x".repeat(60_000)));
}

#[tokio::test]
async fn golden_model_visible_tools_refresh_after_a_tool_round() {
    let client = Arc::new(ScriptedClient::new(vec![
        tool_response(vec![tool_call("discover", json!({}))]),
        tool_response(vec![tool_call("revealed_tool", json!({}))]),
        text_response("done"),
        text_response("done"),
    ]));
    let pipeline = MedousaToolLoopPipeline::new(
        client.clone(),
        Arc::new(RevealingRegistry {
            revealed: AtomicBool::new(false),
        }),
    );
    let request = ToolLoopExecutionRequest {
        user_prompt: "discover then use the revealed tool".to_string(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };
    with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute_with_stream_prior_messages_max_rounds(
            request,
            Vec::new(),
            None,
            4,
            None,
            None,
        ),
    )
    .await
    .expect("tool loop");
    let requests = client.requests();
    assert!(requests.len() >= 2);
    assert!(
        requests[0]
            .tools
            .as_ref()
            .expect("first tools")
            .iter()
            .all(|tool| tool.name.as_str() != "revealed_tool")
    );
    assert!(
        requests[1]
            .tools
            .as_ref()
            .expect("second tools")
            .iter()
            .any(|tool| tool.name.as_str() == "revealed_tool")
    );
}

#[tokio::test]
async fn golden_plain_reply_commits_directly() {
    let first = "Here is a complete explanation of how the ingester maps channel \
                 sessions to Medousa history without any further steps needed.";
    let second = "That mapping is the whole answer; nothing else to inspect.";
    let outcome = run_golden(
        "explain the ingester mapping",
        vec![text_response(first), text_response(second)],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "direct_prose");
    assert_eq!(outcome.text, first);
    assert_eq!(outcome.rounds_executed, 1);
    assert!(outcome.tool_invocations.is_empty());
    assert!(outcome.event_kinds.is_empty());
}

#[tokio::test]
async fn golden_tool_round_then_finish_commits_terminal_body() {
    let outcome = run_golden(
        "look something up then answer",
        vec![
            tool_response(vec![tool_call("data_probe", json!({ "q": "ingest" }))]),
            tool_response(vec![finish_call("Final answer grounded in the probe.")]),
        ],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, "Final answer grounded in the probe.");
    assert_eq!(outcome.rounds_executed, 2);
    assert_eq!(
        outcome.tool_invocations,
        vec!["data_probe".to_string(), "cognition_turn".to_string()]
    );
    // Tooling slices: probe runs in round 1; the finish tool runs in round 2.
    // (Scratch reset between rounds only fires on the streaming path; this case
    // is non-streaming, locked separately in the streaming golden.)
    assert_eq!(
        outcome.event_kinds,
        vec![
            "tool_started:data_probe".to_string(),
            "tool_finished:data_probe".to_string(),
            "tool_started:cognition_turn".to_string(),
            "tool_finished:cognition_turn".to_string(),
        ],
        "events: {:?}",
        outcome.events
    );
}

#[tokio::test]
async fn golden_finish_message_is_fallback_not_a_prose_merge() {
    let progress =
        "The pager is only the visible symptom; the PTY command has no completion boundary.";
    let finish =
        "The fix is a scoped noninteractive environment plus an explicit completion sentinel.";
    let outcome = run_golden(
        "diagnose the pager problem",
        vec![
            tool_response(vec![tool_call("data_probe", json!({ "q": "pty" }))]),
            text_response(progress),
            tool_response(vec![finish_call(finish)]),
        ],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, finish);
    assert_eq!(outcome.rounds_executed, 3);
}

#[tokio::test]
async fn golden_active_work_prose_never_merges_into_terminal_fallback() {
    let first_progress = "I found a possible cause and need one more probe.";
    let second_progress = "The second probe confirmed the missing PTY completion boundary.";
    let final_text = "The pager environment and sentinel fix are ready to implement.";
    let outcome = run_golden(
        "keep diagnosing the pager problem",
        vec![
            tool_response(vec![tool_call("data_probe", json!({ "q": "first" }))]),
            text_response(first_progress),
            tool_response(vec![tool_call("data_probe", json!({ "q": "second" }))]),
            text_response(second_progress),
            tool_response(vec![finish_call(final_text)]),
        ],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, final_text);
    assert_eq!(outcome.rounds_executed, 5);
}

#[tokio::test]
async fn golden_checkpoint_handoff_terminates_as_checkpoint() {
    let outcome = run_golden(
        "do partial work and hand back",
        vec![tool_response(vec![checkpoint_call(
            "Found three blockers — your call on scope.",
        )])],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_checkpoint");
    assert_eq!(outcome.text, "Found three blockers — your call on scope.");
    assert_eq!(outcome.rounds_executed, 1);
}

#[tokio::test]
async fn golden_request_input_is_a_distinct_typed_terminal() {
    let question = "Which repository should I inspect?";
    let outcome = run_golden(
        "inspect the repository",
        vec![tool_response(vec![request_input_call(question)])],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_request_input");
    assert_eq!(outcome.text, question);
    assert_eq!(outcome.rounds_executed, 1);
}

#[tokio::test]
async fn golden_terminal_mixed_with_ordinary_action_is_ignored() {
    let outcome = run_golden(
        "probe then finish honestly",
        vec![
            tool_response(vec![
                tool_call("data_probe", json!({ "q": "ingest" })),
                finish_call("premature"),
            ]),
            tool_response(vec![finish_call("Grounded final answer.")]),
        ],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, "Grounded final answer.");
    assert_eq!(outcome.rounds_executed, 2);
    assert_eq!(
        outcome.tool_invocations,
        vec![
            "data_probe".to_string(),
            "cognition_turn".to_string(),
            "cognition_turn".to_string(),
        ]
    );
}

#[tokio::test]
async fn golden_finish_prefers_same_response_prose_over_message_fallback() {
    let prose = "The probe confirms the ingest adapter owns the mapping.";
    let outcome = run_golden(
        "probe then answer",
        vec![
            tool_response(vec![tool_call("data_probe", json!({ "q": "ingest" }))]),
            prose_and_tool_response(prose, finish_call("fallback should not win")),
        ],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, prose);
    assert_eq!(outcome.rounds_executed, 2);
}

#[tokio::test]
async fn golden_reason_only_finish_delivers_a_reply_without_another_model_request() {
    let reply = "All four workers passed their checks.";
    for stream in [false, true] {
        let finish = tool_call(
            COGNITION_TURN,
            json!({ "action": "turn.finish", "reason": reply }),
        );
        let outcome = run_golden(
            "check the workers",
            vec![tool_response(vec![finish])],
            10,
            stream,
        )
        .await;
        assert_eq!(outcome.termination_reason, "cognition_turn_finish");
        assert_eq!(outcome.text, reply);
        assert_eq!(outcome.request_count, 1);
    }
}

#[tokio::test]
async fn golden_silent_finish_is_terminal_without_another_model_request() {
    for stream in [false, true] {
        for call in [
            tool_call(COGNITION_TURN, json!({"action": "turn.finish"})),
            silent_finish_call(),
            finish_call(" \n "),
        ] {
            let outcome = run_golden(
                "finish without adding a reply",
                vec![
                    tool_response(vec![call]),
                    tool_response(vec![finish_call("Unwanted extra generation")]),
                ],
                10,
                stream,
            )
            .await;

            assert_eq!(outcome.termination_reason, "cognition_turn_finish");
            assert!(outcome.text.is_empty());
            assert_eq!(outcome.rounds_executed, 1);
            assert_eq!(outcome.request_count, 1);
            assert_eq!(outcome.tool_invocations, vec![COGNITION_TURN.to_string()]);
            assert_eq!(
                outcome.checkpoints.last().unwrap().status,
                crate::checkpoint::ActiveTurnCheckpointStatus::Completed
            );
        }
    }
}

#[tokio::test]
async fn golden_silent_finish_after_delivered_prose_does_not_repeat_the_answer() {
    let prose = "The callback bridge is bounded and abort-aware. Verification passed.";
    for stream in [false, true] {
        let outcome = run_golden(
            "verify the callback bridge",
            vec![
                tool_response(vec![tool_call("data_probe", json!({"q": "callback"}))]),
                text_response(prose),
                tool_response(vec![silent_finish_call()]),
                tool_response(vec![finish_call("Unwanted repeated answer")]),
            ],
            10,
            stream,
        )
        .await;

        assert_eq!(outcome.termination_reason, "cognition_turn_finish");
        assert!(outcome.text.is_empty());
        assert_eq!(outcome.request_count, 3);
        assert_eq!(outcome.tool_invocations, ["data_probe", COGNITION_TURN]);
        let transcript =
            serde_json::to_string(&outcome.checkpoints.last().unwrap().tool_lane_messages).unwrap();
        assert!(transcript.contains(prose));
        assert!(!transcript.contains("turn.finish was ignored"));
        if stream {
            assert_eq!(outcome.streamed.concat(), prose);
        }
    }
}

#[tokio::test]
async fn golden_non_tool_announcement_without_action_ends_directly() {
    let outcome = run_golden(
        "kick off some work",
        vec![
            text_response("Let me check that for you."),
            tool_response(vec![tool_call("data_probe", json!({ "q": "ingest" }))]),
        ],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "direct_prose");
    assert_eq!(outcome.text, "Let me check that for you.");
    assert_eq!(outcome.rounds_executed, 1);
    assert!(outcome.tool_invocations.is_empty());
}

#[tokio::test]
async fn golden_active_work_prose_continues_until_finish() {
    let progress = "The completion policy is now separate from the execution lane. The probe passed; I am reconciling the receipt now.";
    let final_text = "The focused regression passed and the receipt matches the change.";
    let outcome = run_golden(
        "inspect the runtime and report back",
        vec![
            tool_response(vec![tool_call("data_probe", json!({ "q": "completion" }))]),
            text_response(progress),
            tool_response(vec![finish_call(final_text)]),
        ],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, final_text);
    assert_eq!(outcome.rounds_executed, 3);
    assert_eq!(
        outcome.tool_invocations,
        vec!["data_probe".to_string(), "cognition_turn".to_string()]
    );
}

#[tokio::test]
async fn golden_max_rounds_fuse_terminates() {
    // Direct prose wins even on the final permitted round. Enter ActiveWork
    // first to exercise the fuse.
    let outcome = run_golden(
        "answer immediately",
        vec![
            tool_response(vec![tool_call("data_probe", json!({ "q": "partial" }))]),
            text_response("partial"),
        ],
        2,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "max_rounds_fuse");
    assert_eq!(outcome.rounds_executed, 2);
}

#[tokio::test]
async fn golden_streamed_content_reaches_sink() {
    let first = "Here is a complete explanation of how the ingester maps channel \
                 sessions to Medousa history without any further steps needed.";
    let second = "That mapping is the whole answer; nothing else to inspect.";
    let outcome = run_golden(
        "stream me an answer",
        vec![text_response(first), text_response(second)],
        10,
        true,
    )
    .await;

    assert_eq!(outcome.termination_reason, "direct_prose");
    assert_eq!(outcome.rounds_executed, 1);
    assert_eq!(outcome.request_count, 1);
    assert_eq!(outcome.streamed, vec![first.to_string()]);
    assert_eq!(
        outcome
            .event_kinds
            .iter()
            .filter(|kind| kind.as_str() == "content")
            .count(),
        1
    );
    assert!(!outcome.event_kinds.iter().any(|kind| kind == "pack_hold"));
}

#[tokio::test]
async fn golden_usage_records_every_request_once_for_streaming_and_nonstreaming() {
    use genai::chat::{CompletionTokensDetails, PromptTokensDetails, Usage};
    for stream in [false, true] {
        let mut response = text_response("sensitive answer");
        response.usage = Usage {
            prompt_tokens: Some(1000),
            completion_tokens: Some(200),
            total_tokens: Some(1200),
            prompt_tokens_details: Some(PromptTokensDetails {
                cached_tokens: Some(800),
                cache_creation_tokens: Some(100),
                ..Default::default()
            }),
            completion_tokens_details: Some(CompletionTokensDetails {
                reasoning_tokens: Some(150),
                ..Default::default()
            }),
        };
        let outcome = run_golden("sensitive prompt", vec![response], 4, stream).await;
        let rows: Vec<_> = outcome
            .ledger
            .iter()
            .filter_map(|r| r.inference.as_ref())
            .collect();
        assert_eq!(rows.len(), outcome.request_count);
        assert_eq!(rows[0].outcome, "completed");
        assert_eq!(rows[0].tokens.input, Some(1000));
        assert_eq!(rows[0].tokens.output, Some(200));
        assert_eq!(rows[0].tokens.reasoning, Some(150));
        assert_eq!(rows[0].tokens.cache_read, Some(800));
        assert_eq!(rows[0].tokens.cache_write, Some(100));
        let json = serde_json::to_string(&rows).unwrap();
        assert!(!json.contains("sensitive prompt"));
        assert!(!json.contains("sensitive answer"));
    }
}

#[test]
fn usage_counts_shared_intent_once_and_batch_children_as_requests() {
    let ports = Arc::new(CapturingPorts::default());
    let gate = ToolLoopCompletionGate::new_for_execution(
        7,
        RuntimePorts::new().with_ledger_sink(ports.clone()),
        4,
    );
    let response = tool_response(vec![tool_call(
        "cognition_coder_read_batch",
        json!({
            "intent": "Find α callers", "operations": [
                {"action":"code.read", "path":"secret.rs"},
                {"action":"code.search", "query":"private"}
            ]
        }),
    )]);
    let mut observation = crate::inference_usage::InferenceObservation::start(
        Some(&gate),
        1,
        crate::inference_usage::RequestFootprint::new(
            &ChatRequest::from_user("private"),
            None,
            None,
        ),
        None,
    );
    observation.complete(&response);
    drop(observation);
    let ledger = ports.ledger.lock().unwrap();
    let usage = ledger[0].inference.as_ref().unwrap();
    assert_eq!(usage.schema_version, 2);
    assert_eq!(
        usage.generated.intent_chars,
        Some("Find α callers".chars().count())
    );
    assert_eq!(usage.generated.requested_batch_operations, Some(2));
    assert_eq!(usage.generated.tool_calls, 1);
    let serialized = serde_json::to_string(&usage).unwrap();
    assert!(!serialized.contains("secret.rs"));
    assert!(!serialized.contains("Find α callers"));
    assert!(!serialized.contains("private"));
}

#[tokio::test]
async fn golden_identical_failed_batches_stop_with_recoverable_failure() {
    let failure = tool_response(vec![tool_call(
        "failed_probe",
        json!({"transport_error": false, "attempt": 1}),
    )]);
    let outcome = run_golden(
        "run the probe",
        vec![failure.clone(), failure.clone(), failure],
        10,
        false,
    )
    .await;

    assert_eq!(outcome.termination_reason, "repeated_tool_failure");
    assert_eq!(outcome.rounds_executed, 3);
    assert!(outcome.text.contains("same failure 3 times"));
    assert!(outcome.request_messages[2].contains("Do not repeat that failed batch unchanged"));
    assert!(
        outcome
            .notices
            .iter()
            .any(|notice| { notice.contains("Repeated identical tool failure") })
    );
    let final_checkpoint = outcome.checkpoints.last().expect("terminal checkpoint");
    assert_eq!(
        final_checkpoint.boundary,
        crate::checkpoint::SafeCheckpointBoundary::RecoverableFailure
    );
    assert_eq!(
        final_checkpoint.status,
        crate::checkpoint::ActiveTurnCheckpointStatus::RecoverableFailure
    );
    assert_eq!(
        final_checkpoint.termination_reason.as_deref(),
        Some("repeated_tool_failure")
    );
    assert!(
        outcome
            .ledger
            .iter()
            .any(|record| { record.kind == crate::loop_state::TurnLedgerEventKind::WorkFailed })
    );
}

#[tokio::test]
async fn golden_pending_work_does_not_trip_repeated_failure_guard() {
    let pending = tool_response(vec![tool_call(
        "pending_probe",
        json!({"work_id": "work-pending"}),
    )]);
    let mut steps = vec![
        pending.clone(),
        pending.clone(),
        pending.clone(),
        pending.clone(),
    ];
    steps.push(tool_response(vec![tool_call(
        "data_probe",
        json!({"ready": true}),
    )]));
    steps.push(tool_response(vec![finish_call("The work completed.")]));
    let outcome = run_golden("check this work", steps, 10, false).await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, "The work completed.");
    assert_eq!(outcome.rounds_executed, 6);
    assert!(!outcome.checkpoints.iter().any(|checkpoint| {
        checkpoint.status == crate::checkpoint::ActiveTurnCheckpointStatus::RecoverableFailure
    }));
}

#[tokio::test]
async fn golden_long_productive_sequence_is_not_stopped_by_failure_guard() {
    let mut steps = (0..100)
        .map(|index| {
            tool_response(vec![ToolCall {
                call_id: format!("call-data-probe-{index}"),
                fn_name: "data_probe".to_string(),
                fn_arguments: json!({"index": index}),
                thought_signatures: None,
            }])
        })
        .collect::<Vec<_>>();
    steps.push(tool_response(vec![finish_call("All 100 checks passed.")]));
    let outcome = run_golden("check all 100 items", steps, 101, false).await;

    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.rounds_executed, 101);
    assert_eq!(outcome.text, "All 100 checks passed.");
}

#[tokio::test]
async fn golden_changed_failed_batches_allow_recovery() {
    let mut steps = (0..4)
        .map(|attempt| tool_response(vec![tool_call("failed_probe", json!({"attempt": attempt}))]))
        .collect::<Vec<_>>();
    steps.push(tool_response(vec![tool_call("data_probe", json!({}))]));
    steps.push(tool_response(vec![finish_call("Recovered and finished.")]));
    let outcome = run_golden("recover from failed tools", steps, 10, false).await;
    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, "Recovered and finished.");
    assert_eq!(outcome.rounds_executed, 6);
}

#[tokio::test]
async fn terminal_controls_close_without_draining_or_waiting_for_workers() {
    struct Results(Mutex<usize>);
    #[async_trait]
    impl crate::ports::SessionEventsPort for Results {
        async fn receive(&self, yielding: bool) -> StasisResult<Vec<Value>> {
            assert!(
                !yielding,
                "a terminal control must never wait for callbacks"
            );
            let mut calls = self.0.lock().unwrap();
            *calls += 1;
            Ok(if *calls == 2 {
                vec![json!({"request_id": "c", "result": "result from C"})]
            } else {
                vec![]
            })
        }
    }
    for terminal in [
        checkpoint_call("Waiting for B"),
        finish_call("Done for now"),
    ] {
        let expected_reason = if terminal.fn_arguments["action"] == "turn.checkpoint" {
            "cognition_turn_checkpoint"
        } else {
            "cognition_turn_finish"
        };
        let registry = InMemoryToolRegistry::default();
        registry.register_tool(DataProbeTool).unwrap();
        register_golden_turn_tool(&registry);
        let client = Arc::new(ScriptedClient::new(vec![
            tool_response(vec![tool_call(DataProbeTool.name(), json!({}))]),
            tool_response(vec![terminal]),
        ]));
        let pipeline = MedousaToolLoopPipeline::new(client.clone(), Arc::new(registry))
            .with_window_policy(golden_window_policy());
        let mut ports = RuntimePorts::new();
        ports.session_events = Some(Arc::new(Results(Mutex::new(0))));
        let mut gate = ToolLoopCompletionGate::new_for_execution(1, ports, 5);
        let request = ToolLoopExecutionRequest {
            user_prompt: "Start both workers".into(),
            system_prompt: Some("Original A".into()),
            context: PromptExecutionContext::default(),
            tool_name: String::new(),
            tool_input: Value::Null,
            tool_call_mode: ToolCallMode::Auto,
        };
        let outcome = with_turn_execution_boundary(
            golden_execution_boundary(),
            pipeline.execute_with_stream_prior_messages_max_rounds(
                request,
                vec![],
                None,
                5,
                Some(&mut gate),
                None,
            ),
        )
        .await
        .unwrap();
        assert_eq!(client.requests().len(), 2);
        assert_eq!(outcome.termination_reason, expected_reason);
        assert!(format!("{:?}", client.requests()[1].messages).contains("result from C"));
    }
}

#[tokio::test]
async fn failed_observation_keeps_the_turn_open_for_a_different_query() {
    for streaming in [false, true] {
        let outcome = run_golden(
            "inspect the review",
            vec![
                tool_response(vec![tool_call(
                    "data_probe",
                    json!({"review_unavailable": true}),
                )]),
                tool_response(vec![tool_call(
                    "data_probe",
                    json!({"query": "check_state"}),
                )]),
                tool_response(vec![finish_call("checked")]),
            ],
            6,
            streaming,
        )
        .await;
        assert_eq!(outcome.text, "checked");
        assert_eq!(outcome.rounds_executed, 3);
        assert!(outcome.request_messages[1].contains("no sealed evidence"));
        assert!(outcome.request_messages[1].contains("recoverable"));
        assert!(outcome.request_messages[2].contains("check_state"));
    }
}

#[tokio::test]
async fn validation_receipt_allows_a_corrected_call_in_the_same_turn() {
    for streaming in [false, true] {
        let outcome = run_golden(
            "probe then finish",
            vec![
                tool_response(vec![tool_call(
                    "data_probe",
                    json!({"missing_field": true}),
                )]),
                tool_response(vec![tool_call(
                    "data_probe",
                    json!({"destination": "corrected"}),
                )]),
                tool_response(vec![finish_call("done")]),
            ],
            6,
            streaming,
        )
        .await;
        assert_eq!(outcome.rounds_executed, 3);
        assert_eq!(outcome.text, "done");
        assert!(outcome.request_messages[1].contains("missing required field"));
        assert!(outcome.request_messages[1].contains("recoverable"));
        assert!(outcome.request_messages[2].contains("corrected"));
    }
}

#[tokio::test]
async fn shared_streaming_turn_denied_tool_then_recovery() {
    let outcome = run_golden(
        "probe then finish",
        vec![
            prose_and_tool_response("checking", tool_call("not_exposed", json!({}))),
            tool_response(vec![tool_call("data_probe", json!({"q":"allowed"}))]),
            tool_response(vec![finish_call("done")]),
        ],
        10,
        true,
    )
    .await;
    assert_eq!(outcome.termination_reason, "cognition_turn_finish");
    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.rounds_executed, 3);
    assert_eq!(outcome.streamed, vec!["checking"]);
    assert!(outcome.request_messages[1].contains("not_exposed"));
    assert!(outcome.request_messages[2].contains("allowed"));
}

#[tokio::test]
async fn shared_streaming_turn_cancelled_before_provider() {
    let client = Arc::new(ScriptedClient::new(vec![text_response("not delivered")]));
    let pipeline =
        MedousaToolLoopPipeline::new(client.clone(), Arc::new(InMemoryToolRegistry::default()))
            .with_window_policy(golden_window_policy());
    let sink = Arc::new(CapturingPorts::default());
    let mut turn = crate::turn_orchestration::TurnOrchestration::new(sink.clone(), 1);
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let boundary = Arc::new(TurnExecutionBoundary::new(cancellation, None));
    let request = ToolLoopExecutionRequest {
        user_prompt: "cancel".into(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };
    let mut gate = ToolLoopCompletionGate::new_for_execution(1, RuntimePorts::new(), 10);
    let (result, report) = with_turn_execution_boundary(
        boundary,
        turn.tool_attempt(&pipeline, request, Vec::new(), 10, Some(&mut gate), None),
    )
    .await;
    turn.drain().await;
    assert!(result.unwrap_err().to_string().contains("cancel"));
    assert!(!report.emitted);
    assert!(client.requests().is_empty());
}

#[path = "golden_routed_tests.rs"]
mod routed_tests;

#[tokio::test]
async fn scoped_legacy_fallback_reaches_context_aware_leaf() {
    use stasis::application::orchestration::tool_context::ToolContext;
    struct ContextLeaf(Arc<Mutex<Vec<ToolContext>>>);
    #[async_trait]
    impl StasisTool for ContextLeaf {
        fn name(&self) -> &str {
            "context_leaf"
        }
        async fn invoke(&self, _: Value) -> StasisResult<Value> {
            panic!("fallback lost context")
        }
        async fn invoke_with_context(
            &self,
            input: Value,
            context: ToolContext,
        ) -> StasisResult<Value> {
            assert_eq!(input, json!({"n":1}));
            self.0.lock().unwrap().push(context);
            Ok(json!({"ok":true}))
        }
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(ContextLeaf(seen.clone())).unwrap();
    let pipeline = MedousaToolLoopPipeline::new(
        Arc::new(ScriptedClient::new(vec![
            text_response("draft"),
            text_response("done"),
        ])),
        Arc::new(registry),
    )
    .with_execution_scope("fallback-scope".into())
    .with_window_policy(golden_window_policy());
    let response = with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute(ToolLoopExecutionRequest {
            user_prompt: "lookup".into(),
            system_prompt: None,
            context: Default::default(),
            tool_name: "context_leaf".into(),
            tool_input: json!({"n":1}),
            tool_call_mode: ToolCallMode::Auto,
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        response.termination_reason,
        "legacy_fallback_no_model_tool_call"
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].execution_scope.as_deref(), Some("fallback-scope"));
    assert_eq!(seen[0].invocation_id, "legacy-fallback");
    assert!(seen[0].idempotency_key_for_tool("context_leaf").is_some());
}

#[tokio::test]
async fn scoped_provider_cannot_claim_host_fallback_identity() {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(DataProbeTool).unwrap();
    let mut call = tool_call("data_probe", json!({"round":1}));
    call.call_id = "legacy-fallback".into();
    let pipeline = MedousaToolLoopPipeline::new(
        Arc::new(ScriptedClient::new(vec![tool_response(vec![call])])),
        Arc::new(registry),
    )
    .with_execution_scope("test-scope".into())
    .with_window_policy(golden_window_policy());
    let result = with_turn_execution_boundary(
        golden_execution_boundary(),
        pipeline.execute(ToolLoopExecutionRequest {
            user_prompt: "lookup".into(),
            system_prompt: None,
            context: Default::default(),
            tool_name: "data_probe".into(),
            tool_input: json!({"round":1}),
            tool_call_mode: ToolCallMode::Auto,
        }),
    )
    .await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("reserved or duplicate action identity")
    );
}

#[tokio::test]
async fn controlled_progress_then_terminal_has_exact_dispatch_counts() {
    use crate::completion_fsm::TurnCompletionProfile::*;
    for profile in [ForegroundPrincipal, WorkerSynthesis, HostScheduler] {
        for stream in [false, true] {
            for (terminal, reason) in [
                (finish_call("done"), "cognition_turn_finish"),
                (checkpoint_call("wait"), "cognition_turn_checkpoint"),
            ] {
                let out = run_profile(
                    "probe",
                    vec![
                        tool_response(vec![tool_call("data_probe", json!({}))]),
                        text_response("progress"),
                        tool_response(vec![terminal]),
                        text_response("unexpected"),
                    ],
                    5,
                    stream,
                    profile,
                )
                .await;
                assert_eq!(out.request_count, 3);
                assert_eq!(out.tool_invocations, ["data_probe", COGNITION_TURN]);
                assert_eq!(out.termination_reason, reason);
                assert_eq!(out.streamed, if stream { vec!["progress"] } else { vec![] });
            }
        }
    }
}
