//! Output-side composition for the structural tool-loop completion gate.

use medousa_runtime::{RuntimePorts, TurnPresentationPort};
use std::sync::Arc;

use super::stream_sink::SharedAgentStreamSink;

pub use medousa_runtime::{
    ToolLoopCompletionGate, ToolLoopCompletionGateConfig, collect_tool_names,
};

/// Daemon convenience composition used by integration and golden-loop tests.
pub fn tool_loop_completion_gate_for_execution(
    stream_turn_id: u64,
    session_id: Option<String>,
    sink: Option<SharedAgentStreamSink>,
    max_tool_rounds: usize,
) -> ToolLoopCompletionGate<'static> {
    let tool_run_events = sink.clone().map(|sink| {
        Arc::new(super::tool_stream::DaemonToolRunEventPort::new(sink))
            as Arc<dyn medousa_runtime::ToolRunEventPort>
    });
    let turn_presentation = sink.clone().map(|sink| {
        Arc::new(super::turn_presentation::DaemonTurnPresentationPort::new(
            sink,
        )) as Arc<dyn TurnPresentationPort>
    });
    let model_response_events = sink.clone().map(|sink| {
        Arc::new(super::turn_presentation::DaemonModelResponseEventPort::new(
            sink,
            stream_turn_id,
        )) as Arc<dyn medousa_runtime::ModelResponseEventPort>
    });
    let budget_approval = Arc::new(
        crate::turn_budget_request::DaemonTurnBudgetApprovalPort::new(
            None,
            stream_turn_id,
            session_id.clone(),
            None,
            None,
            sink,
        ),
    );
    let runtime_ports = RuntimePorts::new()
        .with_optional_ledger_sink(super::turn_ledger::session_turn_ledger_sink(
            session_id.as_deref(),
        ))
        .with_optional_tool_run_events(tool_run_events)
        .with_optional_model_response_events(model_response_events)
        .with_optional_turn_presentation(turn_presentation)
        .with_budget_approval(budget_approval);
    ToolLoopCompletionGate::new_for_execution(stream_turn_id, runtime_ports, max_tool_rounds)
}

#[cfg(test)]
mod shared_turn_tests {
    use super::*;
    use async_trait::async_trait;
    use genai::{
        ModelIden,
        adapter::AdapterKind,
        chat::{ChatOptions, ChatRequest, ChatResponse, MessageContent, ToolCall},
    };
    use medousa_engine::{AgentStreamSink, receipt::ArtifactReceiptMeta};
    use medousa_runtime::ports::{
        RuntimePortFuture, SessionEventsPort, ToolRunFinish, ToolRunStart,
    };
    use medousa_runtime::{
        MedousaToolLoopPipeline, TurnExecutionBoundary,
        turn_orchestration::{
            FollowupRequest, PreparedRoute, RoutedTurn, RoutedTurnOutcome, TargetFailurePolicy,
            TurnOrchestration,
        },
        with_turn_execution_boundary,
    };
    use serde_json::{Value, json};
    use stasis::{
        application::orchestration::{
            prompt_pipeline::{PromptExecutionContext, PromptExecutionPipeline},
            tool_loop_pipeline::{ToolCallMode, ToolLoopExecutionRequest},
            tool_registry::{InMemoryToolRegistry, StasisTool},
        },
        domain::errors::{Result, StasisError},
        ports::outbound::ai_chat_client::{AiChatClient, StreamDelta},
    };
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    struct Probe(Arc<AtomicUsize>);
    #[async_trait]
    impl StasisTool for Probe {
        fn name(&self) -> &str {
            "probe"
        }
        async fn invoke(&self, input: Value) -> Result<Value> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"ok":true,"echo":input}))
        }
    }
    struct Finish;
    #[async_trait]
    impl StasisTool for Finish {
        fn name(&self) -> &str {
            "cognition_turn"
        }
        async fn invoke(&self, _: Value) -> Result<Value> {
            Ok(json!({"ok":true}))
        }
    }
    #[derive(Clone, Copy, Debug)]
    enum Scenario {
        Streaming,
        Fallback,
        Failure,
        Continuation,
        Cancel,
        Denied,
    }
    #[derive(Clone, Copy)]
    enum Step {
        Text,
        Finish(&'static str),
        Error,
        Cancel,
        Tool(&'static str),
    }
    struct Model {
        steps: Mutex<std::collections::VecDeque<Step>>,
        sink: Arc<Sink>,
        cancel: CancellationToken,
        calls: AtomicUsize,
    }
    #[async_trait]
    impl AiChatClient for Model {
        async fn complete(
            &self,
            req: ChatRequest,
            opts: Option<&ChatOptions>,
        ) -> Result<ChatResponse> {
            self.complete_stream(req, opts, None).await
        }
        async fn complete_stream(
            &self,
            req: ChatRequest,
            _: Option<&ChatOptions>,
            tx: Option<&mpsc::Sender<StreamDelta>>,
        ) -> Result<ChatResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let step = self
                .steps
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected dispatch");
            let messages = format!("{:?}", req.messages);
            self.sink.push(format!(
                "dispatch:session_result={}",
                messages.contains("worker completed fixture")
            ));
            if matches!(step, Step::Tool("probe")) {
                assert!(messages.contains("tool not registered: not_exposed"));
            }
            if matches!(step, Step::Finish("done")) {
                assert!(messages.contains("allowed"));
            }
            let content = match step {
                Step::Error => {
                    return Err(StasisError::PortFailure("transport unavailable".into()));
                }
                Step::Cancel => {
                    self.cancel.cancel();
                    return std::future::pending().await;
                }
                Step::Text => {
                    if let Some(tx) = tx {
                        tx.send(StreamDelta::Reasoning("think".into()))
                            .await
                            .map_err(|_| StasisError::StreamClosed)?;
                        tx.send(StreamDelta::Content("answer".into()))
                            .await
                            .map_err(|_| StasisError::StreamClosed)?;
                    }
                    MessageContent::from("answer".to_string())
                }
                Step::Finish(text) => MessageContent::from_tool_calls(vec![ToolCall {
                    call_id: format!("finish-{text}"),
                    fn_name: "cognition_turn".into(),
                    fn_arguments: json!({"action":"turn.finish","message":text}),
                    thought_signatures: None,
                }]),
                Step::Tool(name) => MessageContent::from_tool_calls(vec![ToolCall {
                    call_id: format!("call-{name}"),
                    fn_name: name.into(),
                    fn_arguments: json!({"q":"allowed"}),
                    thought_signatures: None,
                }]),
            };
            let id = ModelIden::from_static(AdapterKind::OpenAI, "offline");
            Ok(ChatResponse {
                content,
                reasoning_content: None,
                model_iden: id.clone(),
                provider_model_iden: id,
                stop_reason: None,
                usage: Default::default(),
                captured_raw_body: None,
                response_id: None,
            })
        }
    }
    #[derive(Default)]
    struct Sink(Mutex<Vec<String>>, Mutex<Vec<String>>);
    // Preserve run correlation while normalizing only the generated ID spelling.
    impl Sink {
        fn start(&self, id: String, round: usize, name: &str) {
            let mut ids = self.1.lock().unwrap();
            assert!(!ids.contains(&id), "duplicate tool run ID");
            self.push(format!("start:{}:{round}:{name}", ids.len()));
            ids.push(id);
        }
        fn finish(
            &self,
            id: &str,
            round: usize,
            name: &str,
            status: &str,
            input: &Value,
            output: &Value,
        ) {
            let ids = self.1.lock().unwrap();
            let index = ids
                .iter()
                .position(|start| start == id)
                .expect("finish without start");
            self.push(format!(
                "finish:{index}:{round}:{name}:{status}:{input}:{output}"
            ));
        }
    }
    impl Sink {
        fn push(&self, text: String) {
            self.0.lock().unwrap().push(text);
        }
    }
    #[async_trait]
    impl AgentStreamSink for Sink {
        async fn content_chunk(&self, _: u64, text: String) {
            self.push(format!("content:{text}"));
        }
        async fn reasoning_chunk(&self, _: u64, text: String) {
            self.push(format!("reasoning:{text}"));
        }
        async fn agent_response(&self, _: u64, text: String, names: Vec<String>) {
            self.push(format!("final:{text}:{names:?}"));
        }
        async fn agent_error(&self, _: u64, text: String) {
            self.push(format!("error:{text}"));
        }
        async fn model_receipt(&self, _: u64, provider: String, model: String) {
            self.push(format!("model:{provider}:{model}"));
        }
        async fn notice(&self, text: String) {
            self.push(format!("notice:{text}"));
        }
        async fn tool_invoked(&self, _: String, _: String) {}
        async fn tool_payload(
            &self,
            _: String,
            _: Value,
            _: Value,
            _: Option<ArtifactReceiptMeta>,
            _: Option<ArtifactReceiptMeta>,
        ) {
        }
        async fn model_response_completed_with_text(
            &self,
            _: u64,
            round: usize,
            text: Option<String>,
        ) {
            self.push(format!("completed:{round}:{text:?}"));
        }
        async fn agent_turn_progress(&self, _: u64, message: String, names: Vec<String>) {
            self.push(format!("progress:{message}:{names:?}"));
        }
        async fn tool_run_started(
            &self,
            id: String,
            name: String,
            _: String,
            _: Vec<medousa_engine::stream_sink::ToolInputParam>,
            round: usize,
        ) {
            self.start(id, round, &name);
        }
        async fn tool_run_finished(
            &self,
            id: String,
            name: String,
            status: String,
            _: String,
            _: Option<String>,
            input: Value,
            output: Value,
            _: Option<ArtifactReceiptMeta>,
            _: Option<ArtifactReceiptMeta>,
            round: usize,
        ) {
            self.finish(&id, round, &name, &status, &input, &output);
        }
        async fn model_response_completed(&self, _: u64, round: usize) {
            self.push(format!("completed:{round}"));
        }
    }

    impl medousa_runtime::ModelResponseEventPort for Headless {
        fn completed(
            &self,
            event: medousa_runtime::ModelResponseCompleted,
        ) -> RuntimePortFuture<()> {
            self.0.push(format!("completed:{}", event.model_round));
            Box::pin(async {})
        }
        fn completed_with_text(
            &self,
            event: medousa_runtime::ModelResponseCompleted,
            text: Option<String>,
        ) -> RuntimePortFuture<()> {
            self.0
                .push(format!("completed:{}:{text:?}", event.model_round));
            Box::pin(async {})
        }
    }
    struct Headless(Arc<Sink>);
    impl TurnPresentationPort for Headless {
        fn notice(&self, message: String) -> RuntimePortFuture<()> {
            self.0.push(format!("notice:{message}"));
            Box::pin(async {})
        }
        fn turn_progress(
            &self,
            _: u64,
            message: String,
            names: Vec<String>,
        ) -> RuntimePortFuture<()> {
            self.0.push(format!("progress:{message}:{names:?}"));
            Box::pin(async {})
        }
    }
    impl medousa_runtime::ToolRunEventPort for Headless {
        fn started(&self, event: ToolRunStart) -> RuntimePortFuture<String> {
            let id = format!("headless-{}", self.0.1.lock().unwrap().len());
            self.0.start(id.clone(), event.tool_round, &event.tool_name);
            Box::pin(async move { id })
        }
        fn finished(&self, event: ToolRunFinish) -> RuntimePortFuture<()> {
            let status = if event.invocation.tool_output["ok"] == false {
                "failed"
            } else {
                "succeeded"
            };
            self.0.finish(
                &event.tool_run_id,
                event.tool_round,
                &event.invocation.tool_name,
                status,
                &event.invocation.tool_input,
                &event.invocation.tool_output,
            );
            Box::pin(async {})
        }
    }
    // Only the receive trace wrapper is shared. The daemon delegates to the real
    // execution context with an admitted and settled Stasis wait; headless owns
    // a single-use in-memory receipt and no daemon context.
    struct Inbox {
        inner: Option<Arc<dyn SessionEventsPort>>,
        sink: Arc<Sink>,
        receipt: Mutex<Option<Value>>,
        cancel: CancellationToken,
    }
    #[async_trait]
    impl SessionEventsPort for Inbox {
        async fn receive(&self, yielding: bool) -> Result<Vec<Value>> {
            let result = if let Some(inner) = &self.inner {
                inner.receive(yielding).await
            } else if self.cancel.is_cancelled() {
                Err(StasisError::PortFailure(
                    "original turn cancelled or expired".into(),
                ))
            } else {
                Ok(self.receipt.lock().unwrap().take().into_iter().collect())
            };
            self.sink.push(format!("receive:{yielding}:{result:?}"));
            result
        }
    }
    async fn daemon_inbox(cancel: CancellationToken, sink: &Sink) -> Arc<dyn SessionEventsPort> {
        use crate::delegation::session_results::NativeSessionWait;
        use stasis::{
            application::runtime::in_memory_runtime::InMemoryRuntime,
            domain::agent::envelope::AgentEnvelopeKind, prelude::RuntimeComposition,
        };
        let scope = crate::turn_scope::TurnContinuationScope {
            turn_correlation_id: "fixture-correlation".into(),
            session_id: "ses_adapter_fixture".into(),
            identity_user_id: None,
            original_prompt: "answer".into(),
            delivery_target: None,
            provider: "offline".into(),
            model: "offline".into(),
            response_depth_mode: "normal".into(),
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: false,
            browser_driver_id: None,
            selected_worlds: vec![],
            channel_surface: Some("test".into()),
        };
        let context = Arc::new(
            crate::execution_context::TurnExecutionContext::from_scope(
                "fixture-turn",
                crate::request_principal::RequestPrincipal::continuation("fixture-profile"),
                cancel,
                None,
                scope,
            )
            .unwrap(),
        );
        let runtime = RuntimeComposition::InMemory(InMemoryRuntime::new());
        let wait = NativeSessionWait::open(
            &runtime,
            "local",
            "ses_adapter_fixture",
            "fixture-request",
            "fixture-worker",
        )
        .await
        .unwrap();
        context.session_waits.track(
            wait.id.clone(),
            "fixture-request".into(),
            wait.store.clone(),
        );
        let status = wait.store.get(&wait.id).await.unwrap().unwrap().status;
        assert_eq!(serde_json::to_value(status).unwrap(), "pending");
        sink.push("session:pending".into());
        wait.settle(
            AgentEnvelopeKind::TurnCompleted,
            "fixture-receipt",
            json!({"text":"worker completed fixture"}),
        )
        .await
        .unwrap();
        let status = wait.store.get(&wait.id).await.unwrap().unwrap().status;
        assert_eq!(serde_json::to_value(status).unwrap(), "completed");
        sink.push("session:completed".into());
        context
    }
    #[tokio::test]
    async fn daemon_adapter_shared_turn_drains_before_terminal() {
        compare(Scenario::Streaming).await;
    }
    #[tokio::test(start_paused = true)]
    async fn daemon_adapter_shared_turn_fallback() {
        compare(Scenario::Fallback).await;
    }
    #[tokio::test(start_paused = true)]
    async fn daemon_adapter_shared_turn_failure() {
        compare(Scenario::Failure).await;
    }
    #[tokio::test]
    async fn daemon_adapter_shared_turn_continuation() {
        compare(Scenario::Continuation).await;
    }
    #[tokio::test]
    async fn daemon_adapter_shared_turn_cancel() {
        compare(Scenario::Cancel).await;
    }
    #[tokio::test]
    async fn daemon_adapter_shared_turn_denied() {
        compare(Scenario::Denied).await;
    }
    async fn compare(scenario: Scenario) {
        let daemon = run_adapter_fixture(true, scenario).await;
        let headless = run_adapter_fixture(false, scenario).await;
        assert_eq!(daemon, headless, "{scenario:?}");
    }
    async fn run_adapter_fixture(daemon: bool, scenario: Scenario) -> Vec<String> {
        let sink = Arc::new(Sink::default());
        let shared: SharedAgentStreamSink = sink.clone();
        let cancel = CancellationToken::new();
        let probe_count = Arc::new(AtomicUsize::new(0));
        let registry = InMemoryToolRegistry::default();
        registry.register_tool(Probe(probe_count.clone())).unwrap();
        registry.register_tool(Finish).unwrap();
        let registry = Arc::new(registry);
        let model = |steps: Vec<Step>| {
            Arc::new(Model {
                steps: Mutex::new(steps.into()),
                sink: sink.clone(),
                cancel: cancel.clone(),
                calls: AtomicUsize::new(0),
            })
        };
        let primary = model(match scenario {
            Scenario::Streaming => vec![Step::Text],
            Scenario::Fallback | Scenario::Failure => vec![Step::Error, Step::Error],
            Scenario::Continuation => vec![Step::Finish("draft")],
            Scenario::Cancel => vec![Step::Cancel],
            Scenario::Denied => vec![
                Step::Tool("not_exposed"),
                Step::Tool("probe"),
                Step::Finish("done"),
            ],
        });
        let fallback = model(vec![Step::Finish("fallback")]);
        let followup = model(vec![Step::Finish("synthesis")]);
        let pipeline_for = |model: Arc<Model>| {
            MedousaToolLoopPipeline::new(PromptExecutionPipeline::new(model), registry.clone())
                .with_window_policy(medousa_runtime::inference_window::InferenceWindowPolicy {
                    target: "offline".into(),
                    input_tokens: Some(1_000_000),
                    ..Default::default()
                })
        };
        let pipeline = pipeline_for(primary.clone());
        let followup_pipeline = pipeline_for(followup.clone());
        let fallback_pipeline = pipeline_for(fallback.clone());
        let headless = Arc::new(Headless(sink.clone()));
        let gate = tool_loop_completion_gate_for_execution(1, None, Some(shared.clone()), 4);
        let mut config = ToolLoopCompletionGateConfig {
            stream_turn_id: 1,
            runtime_ports: if daemon {
                gate.runtime_ports
            } else {
                medousa_runtime::ports::RuntimePorts::new()
                    .with_model_response_events(headless.clone())
                    .with_tool_run_events(headless.clone())
                    .with_turn_presentation(headless)
            },
            max_text_only_stuck_continues: 3,
            enforce_tool_round_limit: true,
            parent_turn_correlation_id: None,
            skip_avec_ritual_check: false,
            hard_tool_round_ceiling: None,
            require_operator_budget_gate: false,
            completion_profile:
                medousa_runtime::completion_fsm::TurnCompletionProfile::ForegroundPrincipal,
            cancel_poll_work_id: None,
            steer_poll_work_id: None,
            round_context_provider: None,
            wake_hooks: None,
        };
        let inbox = Inbox {
            inner: if daemon {
                Some(daemon_inbox(cancel.clone(), &sink).await)
            } else {
                None
            },
            sink: sink.clone(),
            receipt: Mutex::new(None),
            cancel: cancel.clone(),
        };
        if !daemon {
            let mut receipt = inbox.receipt.lock().unwrap();
            *receipt = Some(
                json!({"request_id":"fixture-request","worker":"fixture-worker","status":"pending"}),
            );
            sink.push(format!(
                "session:{}",
                receipt.as_ref().unwrap()["status"].as_str().unwrap()
            ));
            *receipt = Some(
                json!({"request_id":"fixture-request","worker":"fixture-worker","status":"completed","result":"worker completed fixture"}),
            );
            sink.push(format!(
                "session:{}",
                receipt.as_ref().unwrap()["status"].as_str().unwrap()
            ));
        }
        config.runtime_ports.session_events = Some(Arc::new(inbox));
        let request = ToolLoopExecutionRequest {
            user_prompt: "answer".into(),
            system_prompt: None,
            context: PromptExecutionContext::default(),
            tool_name: String::new(),
            tool_input: Value::Null,
            tool_call_mode: ToolCallMode::Auto,
        };
        let mut turn = TurnOrchestration::new(shared.clone(), 1);
        let boundary = Arc::new(TurnExecutionBoundary::new(cancel.clone(), None));
        let mut state = medousa_runtime::TurnOrchestrationState::default();
        let budget = medousa_runtime::TurnBudget {
            max_llm_calls_total: 8,
            max_tool_loop_calls: 8,
            max_prompt_only_calls: 8,
            max_classifier_calls: 8,
            max_gatekeeper_calls: 8,
            max_retries: 2,
            max_continuations: 1,
        };
        let outcome = with_turn_execution_boundary(
            boundary,
            turn.run_routed_turn(
                RoutedTurn {
                    turn_id: 1,
                    sink: &shared,
                    route_count: if matches!(scenario, Scenario::Fallback | Scenario::Cancel) {
                        2
                    } else {
                        1
                    },
                    current_user_message: genai::chat::ChatMessage::user("answer"),
                    orchestration: &mut state,
                    budget: &budget,
                    session_scratch: &Default::default(),
                    scratch: &mut None,
                    max_rounds: 4,
                    round_ceiling: 4,
                    checkpoint: None,
                    resume: &mut None,
                    require_safe_resume: false,
                    followup_pipeline: &followup_pipeline,
                    followup_gate: &config,
                    continuation_rounds: 4,
                    continuation_ceiling: 4,
                    retry_rounds: 4,
                    retry_ceiling: 4,
                    retry_count: 0,
                    retry_request: FollowupRequest {
                        request: request.clone(),
                        prior_messages: vec![],
                    },
                },
                |index| {
                    sink.push(format!("prepare:{index}"));
                    std::future::ready(Some(PreparedRoute {
                        provider: "offline".into(),
                        model: index.to_string(),
                        pipeline: if index == 0 {
                            pipeline.clone()
                        } else {
                            fallback_pipeline.clone()
                        },
                        request: request.clone(),
                        prior_messages: vec![],
                        gate: config.clone(),
                    }))
                },
                |error| TargetFailurePolicy {
                    debug_message: error.into(),
                    category: "test".into(),
                    retry_same_target: true,
                    advance_fallback: true,
                },
                |index, reason| format!("route:{index}:{reason}"),
                |ok| {
                    sink.push(format!("publish:{ok}"));
                    std::future::ready(())
                },
                |_, _, _| {
                    std::future::ready(matches!(scenario, Scenario::Continuation).then(|| {
                        FollowupRequest {
                            request: request.clone(),
                            prior_messages: vec![],
                        }
                    }))
                },
            ),
        )
        .await;
        let expected = match scenario {
            Scenario::Streaming => "answer",
            Scenario::Fallback => "fallback",
            Scenario::Continuation => "synthesis",
            Scenario::Denied => "done",
            _ => "",
        };
        match outcome {
            RoutedTurnOutcome::Primary(response) => {
                assert_eq!(response.text, expected);
                assert!(!expected.is_empty());
                sink.push(format!(
                    "outcome:primary:{}:{}",
                    response.termination_reason,
                    response.tool_invocations.len()
                ));
                let names = collect_tool_names(&response.tool_invocations);
                if daemon {
                    super::super::turn_delivery::deliver_agent_turn_outcome(
                        &shared,
                        1,
                        response.text,
                        names,
                        super::super::turn_delivery::AgentTurnDeliveryHint {
                            activation_reason: "test",
                            termination_reason: Some(&response.termination_reason),
                        },
                    )
                    .await;
                } else {
                    sink.agent_response(1, response.text, names).await;
                }
            }
            RoutedTurnOutcome::Failed(error) => {
                assert!(matches!(scenario, Scenario::Failure | Scenario::Cancel));
                assert!(
                    error.contains(if matches!(scenario, Scenario::Cancel) {
                        "cancel"
                    } else {
                        "transport unavailable"
                    }),
                    "{error}"
                );
                sink.agent_error(1, error).await;
            }
            _ => panic!("unexpected outcome"),
        }
        let counts = (
            primary.calls.load(Ordering::SeqCst),
            fallback.calls.load(Ordering::SeqCst),
            followup.calls.load(Ordering::SeqCst),
            probe_count.load(Ordering::SeqCst),
        );
        assert_eq!(
            counts,
            match scenario {
                Scenario::Streaming => (1, 0, 0, 0),
                Scenario::Fallback => (2, 1, 0, 0),
                Scenario::Failure => (2, 0, 0, 0),
                Scenario::Continuation => (1, 0, 1, 0),
                Scenario::Cancel => (1, 0, 0, 0),
                Scenario::Denied => (3, 0, 0, 1),
            }
        );
        assert_eq!(
            state.continuations,
            usize::from(matches!(scenario, Scenario::Continuation))
        );
        let mut events = sink.0.lock().unwrap().clone();
        assert!(events.last().unwrap().starts_with(if expected.is_empty() {
            "error:"
        } else {
            "final:"
        }));
        assert!(events.contains(&"dispatch:session_result=true".into()));
        assert_eq!(
            events
                .iter()
                .filter(|e| e.starts_with("receive:") && e.contains("worker completed fixture"))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e.starts_with("final:") || e.starts_with("error:"))
                .count(),
            1
        );
        let position = |prefix: &str| {
            events
                .iter()
                .position(|e| e.starts_with(prefix))
                .unwrap_or_else(|| panic!("missing {prefix}: {events:?}"))
        };
        assert!(position("session:pending") < position("session:completed"));
        assert!(position("session:completed") < position("receive:false:Ok([Object"));
        assert!(position("receive:false:Ok([Object") < position("dispatch:session_result=true"));
        match scenario {
            Scenario::Streaming => {
                assert!(position("reasoning:think") < position("content:answer"));
                assert!(position("content:answer") < position("final:answer"));
                assert!(position("completed:1:") < position("final:answer"));
            }
            Scenario::Fallback | Scenario::Failure => {
                assert!(position("notice:route:0:attempt") < position("notice:route:0:retry_test"));
                assert!(position("notice:route:0:retry_test") < position("notice:route:0:test"));
                if matches!(scenario, Scenario::Fallback) {
                    assert!(position("notice:route:0:test") < position("notice:route:1:attempt"));
                }
            }
            Scenario::Continuation => {
                assert!(position("finish:0:1:cognition_turn") < position("publish:true"));
                assert!(position("publish:true") < position("finish:1:1:cognition_turn"));
            }
            Scenario::Cancel => {
                assert!(!events.iter().any(|e| e.starts_with("completed:")
                    || e.starts_with("start:")
                    || e.starts_with("prepare:1")));
            }
            Scenario::Denied => {
                assert!(position("completed:1:") < position("start:0:1:not_exposed"));
                assert!(position("finish:0:1:not_exposed:failed") < position("start:1:2:probe"));
                assert!(
                    position("finish:1:2:probe:succeeded") < position("start:2:3:cognition_turn")
                );
            }
        }
        assert_eq!(
            events.iter().filter(|e| e.starts_with("start:")).count(),
            events.iter().filter(|e| e.starts_with("finish:")).count()
        );
        events.push(format!("counts:{counts:?}"));
        events.push(format!("state:{}", serde_json::to_string(&state).unwrap()));
        events
    }
}
