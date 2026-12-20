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
        MedousaToolLoopPipeline, TurnExecutionBoundary, turn_orchestration::TurnOrchestration,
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

    #[tokio::test]
    async fn daemon_adapter_shared_turn_drains_before_terminal() {
        let sink = Arc::new(Sink::default());
        let shared: SharedAgentStreamSink = sink.clone();
        let registry = InMemoryToolRegistry::default();
        registry.register_tool(Probe).unwrap();
        let pipeline = MedousaToolLoopPipeline::new(
            PromptExecutionPipeline::new(Arc::new(Model)),
            Arc::new(registry),
        );
        let mut gate = tool_loop_completion_gate_for_execution(1, None, Some(shared.clone()), 4);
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
        let (response, report) = with_turn_execution_boundary(
            boundary,
            turn.tool_attempt(&pipeline, request, Vec::new(), 4, Some(&mut gate), None),
        )
        .await;
        let response = response.unwrap();
        assert!(report.emitted);
        turn.drain().await;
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
    }
}
