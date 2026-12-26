use medousa_agent::{hosted::*, prepared::*, *};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Sink(Mutex<Vec<String>>);
#[async_trait]
impl AgentStreamSink for Sink {
    async fn content_chunk(&self, _: u64, _: String) {}
    async fn reasoning_chunk(&self, _: u64, _: String) {}
    async fn agent_response(&self, id: u64, _: String, _: Vec<String>) {
        assert_eq!(id, 714);
    }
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
#[derive(Default)]
struct Host {
    trace: Mutex<Vec<String>>,
    grant: Mutex<Option<ToolGrant>>,
    writes: Mutex<Vec<(String, String)>>,
}
fn identity() -> Arc<AdmittedTurn> {
    Arc::new(AdmittedTurn {
        session_id: "native-session".into(),
        turn_id: "native-turn".into(),
        stream_turn_id: 714,
        execution_scope: "admission-fence".into(),
    })
}
impl Host {
    fn record(&self, turn: &AdmittedTurn, step: &str) {
        assert_eq!(turn, identity().as_ref());
        self.trace.lock().unwrap().push(step.into());
    }
}
#[async_trait]
impl HostTools for Host {
    async fn grant(&self, turn: &AdmittedTurn) -> ModelResult<Option<ToolGrant>> {
        self.record(turn, "grant");
        Ok(self.grant.lock().unwrap().clone())
    }
    async fn catalog(&self, turn: &AdmittedTurn) -> ModelResult<Vec<Tool>> {
        self.record(turn, "catalog");
        Ok(vec![Tool::new("read")])
    }
    async fn dispatch(
        &self,
        turn: &AdmittedTurn,
        grant: &ToolGrant,
        tool: &Tool,
        _: Value,
        context: ToolContext,
    ) -> ModelResult<Value> {
        assert_eq!(context.execution_scope.as_deref(), Some("admission-fence"));
        assert_eq!(context.invocation_id, "read-1");
        assert_eq!(tool.name.as_str(), "read");
        assert_eq!(
            self.grant.lock().unwrap().as_ref().unwrap().generation,
            grant.generation
        );
        self.record(turn, "dispatch");
        Ok(serde_json::json!({"ok": true, "receipt": "host-read"}))
    }
}
#[async_trait]
impl HostContext for Host {
    async fn context(&self, turn: &AdmittedTurn) -> ModelResult<ContextProjection> {
        tokio::task::yield_now().await;
        self.record(turn, "context");
        let count = self
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|step| step.as_str() == "context")
            .count();
        Ok(ContextProjection::Included(format!(
            "context-revision-{count}"
        )))
    }
    async fn memory(&self, turn: &AdmittedTurn) -> ModelResult<ContextProjection> {
        tokio::task::yield_now().await;
        self.record(turn, "memory");
        Ok(ContextProjection::Included("host-memory-only".into()))
    }
}
struct Script {
    host: Arc<Host>,
    fail: bool,
    revoke: bool,
    retry: bool,
    selected: bool,
    rounds: Mutex<usize>,
}
#[async_trait]
impl Model for Script {
    async fn complete(
        &self,
        req: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        let mut round = self.rounds.lock().unwrap();
        *round += 1;
        let trace = self.host.trace.lock().unwrap().clone();
        let expected = if self.selected && *round == 2 {
            &["context", "memory"][..]
        } else if self.host.grant.lock().unwrap().is_some() {
            &["context", "memory", "grant", "catalog"][..]
        } else {
            &["context", "memory", "grant"][..]
        };
        assert!(trace.ends_with(&expected.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
        assert_eq!(
            req.tools.as_ref().map_or(0, Vec::len),
            usize::from(self.host.grant.lock().unwrap().is_some())
        );
        let messages = serde_json::to_string(&req.messages).unwrap();
        assert!(
            messages.contains("AAAA")
                && messages.contains("host history")
                && messages.contains("host-memory-only")
                && messages.contains("host current")
        );
        let revision = trace
            .iter()
            .filter(|step| step.as_str() == "context")
            .count();
        assert!(messages.contains(&format!("context-revision-{revision}")));
        if revision > 1 {
            assert!(!messages.contains(&format!("context-revision-{}", revision - 1)));
        }
        if self.selected && *round == 2 {
            assert!(messages.contains("host tool authority denied"));
        }
        self.host.record(&identity(), "model");
        if self.fail && (!self.retry || *round == 1) {
            if self.retry {
                *self.host.grant.lock().unwrap() = None;
            }
            return Err(StasisError::PortFailure("provider unavailable".into()));
        }
        if *round == 1 || (self.retry && *round == 2) {
            if self.revoke {
                *self.host.grant.lock().unwrap() = None;
            }
            if self.selected {
                return Ok(text_response("draft"));
            }
            let mut response = text_response("");
            response.content = MessageContent::from_tool_calls(vec![ToolCall {
                call_id: "read-1".into(),
                fn_name: "read".into(),
                fn_arguments: serde_json::json!({}),
                thought_signatures: None,
            }]);
            Ok(response)
        } else {
            Ok(text_response("host final"))
        }
    }
}
fn route(
    host: Arc<Host>,
    turn: Arc<AdmittedTurn>,
    fail: bool,
    revoke: bool,
    retry: bool,
    selected: bool,
) -> PreparedRoute {
    PreparedRoute {
        provider: "offline".into(),
        model: "vision".into(),
        pipeline: MedousaToolLoopPipeline::new(
            PromptExecutionPipeline::new(Arc::new(Script {
                host: host.clone(),
                fail,
                revoke,
                retry,
                selected,
                rounds: Mutex::new(0),
            })),
            Arc::new(InMemoryToolRegistry::default()),
        )
        .with_window_policy(InferenceWindowPolicy {
            input_tokens: Some(32_000),
            ..Default::default()
        }),
        request: ToolLoopExecutionRequest {
            user_prompt: "host current".into(),
            system_prompt: None,
            context: PromptExecutionContext::default(),
            tool_name: if selected {
                "read".into()
            } else {
                String::new()
            },
            tool_input: Value::Null,
            tool_call_mode: ToolCallMode::Auto,
        },
        prior_messages: vec![
            ChatMessage::user(MessageContent::from_parts(vec![
                ContentPart::Text("host history".into()),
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
            round_context_provider: Some(round_context(turn, host, 4096)),
            wake_hooks: None,
        },
    }
}
#[tokio::test]
async fn host_custody_round_refresh_and_fallback() {
    for (revoke, retry, selected) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let host = Arc::new(Host::default());
        *host.grant.lock().unwrap() = Some(ToolGrant {
            generation: "g1".into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(60),
            names: None,
        });
        let turn = identity();
        let sink: SharedAgentStreamSink = Arc::new(Sink::default());
        let outcome = execute_hosted(
            turn.clone(),
            PreparedTurnRequest {
                turn_id: turn.stream_turn_id,
                sink: &sink,
                route_count: if retry || selected { 1 } else { 2 },
                current_user_message: ChatMessage::user("host current"),
                orchestration: &mut TurnOrchestrationState::default(),
                budget: &TurnBudget {
                    max_llm_calls_total: 8,
                    max_tool_loop_calls: 8,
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
            host.clone(),
            |id, index| {
                assert_eq!(id, turn);
                std::future::ready(RoutePreparation::eligible(route(
                    host.clone(),
                    id,
                    !selected && index == 0,
                    revoke,
                    retry,
                    selected,
                )))
            },
            |_| TargetFailurePolicy {
                debug_message: "offline".into(),
                category: "provider".into(),
                retry_same_target: retry,
                advance_fallback: true,
            },
            |_, reason| reason.into(),
        )
        .await;
        assert!(matches!(outcome, RoutedTurnOutcome::Primary(r) if r.text == "host final"));
        assert!(host.writes.lock().unwrap().is_empty());
        // Only the caller settles the host turn, no SDK-generated session or duplicate write.
        host.writes
            .lock()
            .unwrap()
            .push((turn.session_id.clone(), turn.turn_id.clone()));
        assert_eq!(
            host.writes.lock().unwrap().as_slice(),
            [("native-session".into(), "native-turn".into())]
        );
        let trace = host.trace.lock().unwrap();
        assert_eq!(
            trace.iter().filter(|step| step.as_str() == "model").count(),
            if selected { 2 } else { 3 }
        );
        assert_eq!(
            trace
                .iter()
                .filter(|step| step.as_str() == "dispatch")
                .count(),
            usize::from(!revoke)
        );
    }
}
