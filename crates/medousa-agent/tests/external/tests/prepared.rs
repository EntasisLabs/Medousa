use medousa_agent::{prepared::*, *};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Sink(Mutex<Vec<String>>);
#[async_trait]
impl AgentStreamSink for Sink {
    async fn content_chunk(&self, _: u64, _: String) {}
    async fn reasoning_chunk(&self, _: u64, _: String) {}
    async fn agent_response(&self, _: u64, _: String, _: Vec<String>) {}
    async fn agent_error(&self, _: u64, _: String) {}
    async fn notice(&self, message: String) {
        self.0.lock().unwrap().push(message);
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
}
struct Vision;
#[async_trait]
impl Model for Vision {
    async fn complete(
        &self,
        req: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        let json = serde_json::to_string(&req.messages).unwrap();
        assert!(json.contains("image/png") && json.contains("AAAA"));
        assert!(json.contains("prepared history"));
        Ok(text_response("vision result"))
    }
}
fn route() -> PreparedRoute {
    PreparedRoute {
        provider: "offline".into(),
        model: "vision".into(),
        pipeline: MedousaToolLoopPipeline::new(
            PromptExecutionPipeline::new(Arc::new(Vision)),
            Arc::new(InMemoryToolRegistry::default()),
        )
        .with_window_policy(InferenceWindowPolicy {
            input_tokens: Some(32_000),
            ..Default::default()
        }),
        request: ToolLoopExecutionRequest {
            user_prompt: "inspect".into(),
            system_prompt: None,
            context: PromptExecutionContext::default(),
            tool_name: String::new(),
            tool_input: Value::Null,
            tool_call_mode: ToolCallMode::Auto,
        },
        prior_messages: vec![
            ChatMessage::user(MessageContent::from_parts(vec![
                ContentPart::Text("prepared history".into()),
                ContentPart::from_binary_base64("image/png", "AAAA", None),
            ])),
            ChatMessage::assistant("ack"),
        ],
        gate: ToolLoopCompletionGateConfig {
            stream_turn_id: 1,
            runtime_ports: RuntimePorts::new(),
            max_text_only_stuck_continues: 3,
            enforce_tool_round_limit: true,
            parent_turn_correlation_id: None,
            skip_avec_ritual_check: true,
            hard_tool_round_ceiling: Some(4),
            require_operator_budget_gate: false,
            completion_profile: TurnCompletionProfile::EmbeddedAgent,
            cancel_poll_work_id: None,
            steer_poll_work_id: None,
            round_context_provider: None,
            wake_hooks: None,
        },
    }
}
#[tokio::test]
async fn async_eligibility_preserves_prepared_vision_history() {
    let sink = Arc::new(Sink::default());
    let shared: SharedAgentStreamSink = sink.clone();
    let visited = Mutex::new(vec![]);
    let outcome = execute(
        PreparedTurnRequest {
            turn_id: 1,
            sink: &shared,
            route_count: 4,
            current_user_message: ChatMessage::user("inspect"),
            orchestration: &mut TurnOrchestrationState::default(),
            budget: &TurnBudget {
                max_llm_calls_total: 4,
                max_tool_loop_calls: 4,
                max_prompt_only_calls: 0,
                max_classifier_calls: 0,
                max_gatekeeper_calls: 0,
                max_retries: 0,
                max_continuations: 0,
            },
            session_scratch: &Default::default(),
            scratch: &mut None,
            max_rounds: 4,
            round_ceiling: 4,
            checkpoint: None,
            resume: &mut None,
        },
        Arc::new(TurnExecutionBoundary::new(CancellationToken::new(), None)),
        |index| {
            let visited = &visited;
            async move {
                tokio::task::yield_now().await;
                visited.lock().unwrap().push(index);
                match index {
                    0 => RoutePreparation::Ineligible {
                        reason: "model unavailable".into(),
                    },
                    1 => RoutePreparation::Ineligible {
                        reason: "vision unsupported".into(),
                    },
                    2 => RoutePreparation::eligible(route()),
                    _ => panic!("unexpected fallback"),
                }
            }
        },
        |_| panic!("unexpected error"),
        |index, reason| format!("{index}:{reason}"),
    )
    .await;
    assert!(matches!(outcome, RoutedTurnOutcome::Primary(r) if r.text == "vision result"));
    assert_eq!(*visited.lock().unwrap(), [0, 1, 2]);
    let notices = sink.0.lock().unwrap();
    assert!(notices.contains(&"0:model unavailable".into()));
    assert!(notices.contains(&"1:vision unsupported".into()));
    assert!(notices.contains(&"2:attempt".into()));
}
