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
        chat::{ChatOptions, ChatRequest, ChatResponse, MessageContent},
    };
    use medousa_engine::{AgentStreamSink, receipt::ArtifactReceiptMeta};
    use medousa_runtime::{
        MedousaToolLoopPipeline, TurnExecutionBoundary,
        turn_orchestration::{
            FollowupRequest, PreparedRoute, RoutedTurn, RoutedTurnOutcome, TargetFailurePolicy,
            TurnOrchestration,
        },
        with_turn_execution_boundary,
    };
    use serde_json::Value;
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
    use tokio::sync::mpsc;

    struct Probe;
    #[async_trait]
    impl StasisTool for Probe {
        fn name(&self) -> &str {
            "probe"
        }
        async fn invoke(&self, input: Value) -> Result<Value> {
            Ok(input)
        }
    }
    struct Model;
    #[async_trait]
    impl AiChatClient for Model {
        async fn complete(&self, _: ChatRequest, _: Option<&ChatOptions>) -> Result<ChatResponse> {
            let id = ModelIden::from_static(AdapterKind::OpenAI, "offline");
            Ok(ChatResponse {
                content: MessageContent::from("answer".to_string()),
                reasoning_content: None,
                model_iden: id.clone(),
                provider_model_iden: id,
                stop_reason: None,
                usage: Default::default(),
                captured_raw_body: None,
                response_id: None,
            })
        }
        async fn complete_stream(
            &self,
            req: ChatRequest,
            opts: Option<&ChatOptions>,
            tx: Option<&mpsc::Sender<StreamDelta>>,
        ) -> Result<ChatResponse> {
            if let Some(tx) = tx {
                tx.send(StreamDelta::Reasoning("think".into()))
                    .await
                    .map_err(|_| StasisError::StreamClosed)?;
                tx.send(StreamDelta::Content("answer".into()))
                    .await
                    .map_err(|_| StasisError::StreamClosed)?;
            }
            self.complete(req, opts).await
        }
    }
    #[derive(Default)]
    struct Sink(Mutex<Vec<String>>);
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
        async fn agent_response(&self, _: u64, text: String, _: Vec<String>) {
            self.push(format!("final:{text}"));
        }
        async fn agent_error(&self, _: u64, text: String) {
            self.push(format!("error:{text}"));
        }
        async fn notice(&self, _: String) {}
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
        async fn model_response_completed(&self, _: u64, round: usize) {
            self.push(format!("completed:{round}"));
        }
    }

    impl medousa_runtime::ports::ModelResponseEventPort for Sink {
        fn completed(
            &self,
            event: medousa_runtime::ports::ModelResponseCompleted,
        ) -> medousa_runtime::ports::RuntimePortFuture<()> {
            self.push(format!("completed:{}", event.model_round));
            Box::pin(async {})
        }
    }

    #[tokio::test]
    async fn daemon_adapter_shared_turn_drains_before_terminal() {
        let daemon = run_adapter_fixture(true).await;
        let headless = run_adapter_fixture(false).await;
        assert_eq!(daemon, headless);
    }

    async fn run_adapter_fixture(daemon: bool) -> Vec<String> {
        let sink = Arc::new(Sink::default());
        let shared: SharedAgentStreamSink = sink.clone();
        let registry = InMemoryToolRegistry::default();
        registry.register_tool(Probe).unwrap();
        let pipeline = MedousaToolLoopPipeline::new(
            PromptExecutionPipeline::new(Arc::new(Model)),
            Arc::new(registry),
        );
        let gate = tool_loop_completion_gate_for_execution(1, None, Some(shared.clone()), 4);
        let config = ToolLoopCompletionGateConfig {
            stream_turn_id: 1,
            runtime_ports: if daemon {
                gate.runtime_ports
            } else {
                medousa_runtime::ports::RuntimePorts::new().with_model_response_events(sink.clone())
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
        let request = ToolLoopExecutionRequest {
            user_prompt: "answer".into(),
            system_prompt: None,
            context: PromptExecutionContext::default(),
            tool_name: String::new(),
            tool_input: Value::Null,
            tool_call_mode: ToolCallMode::Auto,
        };
        let mut turn = TurnOrchestration::new(shared.clone(), 1);
        let boundary = Arc::new(TurnExecutionBoundary::new(
            tokio_util::sync::CancellationToken::new(),
            None,
        ));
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
                    route_count: 1,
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
                    followup_pipeline: &pipeline,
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
                |_| {
                    std::future::ready(Some(PreparedRoute {
                        provider: "offline".into(),
                        model: "offline".into(),
                        pipeline: pipeline.clone(),
                        request: request.clone(),
                        prior_messages: vec![],
                        gate: config.clone(),
                    }))
                },
                |error| TargetFailurePolicy {
                    debug_message: error.into(),
                    category: "test".into(),
                    retry_same_target: false,
                    advance_fallback: false,
                },
                |_, reason| reason.into(),
                |_| std::future::ready(()),
                |_, _, _| std::future::ready(None),
            ),
        )
        .await;
        let RoutedTurnOutcome::Primary(response) = outcome else {
            panic!("expected primary success")
        };
        super::super::turn_delivery::deliver_agent_turn_outcome(
            &shared,
            1,
            response.text,
            vec![],
            super::super::turn_delivery::AgentTurnDeliveryHint {
                activation_reason: "test",
                termination_reason: Some(&response.termination_reason),
            },
        )
        .await;
        let events = sink.0.lock().unwrap();
        assert_eq!(events.last().unwrap(), "final:answer");
        assert!(events.contains(&"completed:1".to_string()));
        assert!(
            events.iter().position(|e| e == "reasoning:think").unwrap()
                < events.iter().position(|e| e == "content:answer").unwrap()
        );
        events.clone()
    }
}
