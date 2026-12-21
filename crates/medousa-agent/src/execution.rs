use super::*;
use medousa_runtime::ports::{
    ModelResponseCompleted, ModelResponseEventPort, RuntimePortFuture, ToolRunEventPort,
    ToolRunFinish, ToolRunStart,
};
use serde_json::Value;

// Count real dispatches, including any recovery hidden inside a prepared attempt.
struct Meter {
    inner: Arc<dyn Model>,
    limits: Limits,
    policy: InferenceWindowPolicy,
    events: Arc<Events>,
    deadline: Instant,
    used: Mutex<(usize, u64)>,
    decision: Option<Arc<decision::DecisionConfig>>,
    scope: String,
    task: String,
    system: Option<String>,
    tool_bytes: (usize, usize),
}
#[async_trait]
impl Model for Meter {
    async fn complete(
        &self,
        req: ChatRequest,
        opts: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        self.complete_stream(req, opts, None).await
    }
    async fn complete_stream(
        &self,
        mut req: ChatRequest,
        opts: Option<&ChatOptions>,
        tx: Option<&mpsc::Sender<StreamDelta>>,
    ) -> ModelResult<ChatResponse> {
        let fail = |e: Error| {
            self.events.stop(e.clone());
            StasisError::PortFailure(e.to_string())
        };
        check_stop(&self.events.cancel, self.deadline, &self.events).map_err(fail)?;
        if let Some(config) = &self.decision {
            let records = {
                let mut state = self.events.evidence.lock().unwrap();
                let evidence = state.as_mut().expect("discovery evidence state");
                evidence.observe(&mut req);
                evidence.records()
            };
            let (rounds, tokens) = *self.used.lock().unwrap();
            let budget = DecisionBudget {
                rounds_remaining: self.limits.max_rounds.saturating_sub(rounds),
                estimated_tokens_remaining: self.limits.total_tokens.saturating_sub(tokens),
                input_token_limit: self.policy.input_budget(),
                output_token_limit: self.limits.output_tokens,
                argument_bytes: self.tool_bytes.0,
                result_bytes: self.tool_bytes.1,
                milliseconds_remaining: self
                    .deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(u64::MAX as u128) as u64,
            };
            let observed: Vec<_> = records
                .iter()
                .filter(|r| r.status == EvidenceStatus::Observed)
                .cloned()
                .collect();
            let needs = config
                .retrieval
                .as_ref()
                .map_or_else(Vec::new, |p| p.needs(&self.task, &observed));
            if needs.len() > 64 || needs.iter().any(|n| n.targets.len() > 64) {
                return Err(fail(Error::Configuration(
                    "retrieval signals exceed finite projection limits".into(),
                )));
            }
            let request = decision::prepare(
                &self.scope,
                &self.task,
                self.system.clone(),
                &records,
                req.tools.as_deref().unwrap_or_default(),
                budget,
                needs,
            );
            let estimated_input = self.policy.text_tokens(
                &serde_json::to_string(&request)
                    .map_err(|e| fail(Error::Execution(e.to_string())))?,
            );
            let cost = u64::from(estimated_input) + u64::from(self.limits.output_tokens);
            if rounds >= self.limits.max_rounds
                || cost > request.budget.estimated_tokens_remaining
                || estimated_input > self.policy.input_budget()
            {
                return Err(fail(Error::Budget(
                    "decision projection estimated tokens or rounds".into(),
                )));
            }
            *self.used.lock().unwrap() = (rounds + 1, tokens + cost);
            let response = decision::decide(config, request, &records, &self.events)
                .await
                .map_err(|error| {
                    if let Some(evidence) = self.events.evidence.lock().unwrap().as_mut() {
                        evidence.invalidate_observed();
                    }
                    fail(error)
                })?;
            check_stop(&self.events.cancel, self.deadline, &self.events).map_err(fail)?;
            if self
                .policy
                .text_tokens(&serde_json::to_string(&response.content).unwrap_or_default())
                > self.limits.output_tokens
            {
                return Err(fail(Error::Budget(
                    "decision output estimated tokens".into(),
                )));
            }
            return Ok(response);
        }
        {
            let mut used = self.used.lock().unwrap();
            let cost = u64::from(self.policy.estimate(&req).total_tokens)
                + u64::from(self.limits.output_tokens);
            if used.0 >= self.limits.max_rounds
                || used.1.saturating_add(cost) > self.limits.total_tokens
            {
                return Err(fail(Error::Budget(
                    "dispatch rounds or cumulative estimated tokens".into(),
                )));
            }
            used.0 += 1;
            used.1 += cost;
        }
        if let Some(evidence) = self.events.evidence.lock().unwrap().as_mut() {
            evidence.observe(&mut req);
        }
        let mut options = opts.cloned().unwrap_or_default();
        options.max_tokens = Some(
            options
                .max_tokens
                .unwrap_or(self.limits.output_tokens)
                .min(self.limits.output_tokens),
        );
        let opts = Some(&options);
        // Drain each model's ingress before returning its response to the runtime.
        // The shared attempt bridge has a turn-level drain, not a round fence.
        let response = if tx.is_some() && self.events.tx.is_some() {
            let (sender, mut receiver) = mpsc::channel(1);
            let forward = async {
                while let Some(delta) = receiver.recv().await {
                    self.events.emit(match delta {
                        StreamDelta::Content(text) => Event::Content(text),
                        StreamDelta::Reasoning(text) => Event::Reasoning(text),
                        StreamDelta::ThoughtSignature(_) => continue,
                    });
                }
            };
            let complete = async {
                let response = self.inner.complete_stream(req, opts, Some(&sender)).await;
                drop(sender);
                response
            };
            let (response, ()) = tokio::join!(complete, forward);
            response?
        } else {
            self.inner.complete_stream(req, opts, None).await?
        };
        check_stop(&self.events.cancel, self.deadline, &self.events).map_err(fail)?;
        let output = response
            .usage
            .completion_tokens
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or_else(|| {
                self.policy
                    .text_tokens(&serde_json::to_string(&response.content).unwrap_or_default())
                    .saturating_add(
                        self.policy
                            .text_tokens(response.reasoning_content.as_deref().unwrap_or("")),
                    )
            });
        if output > self.limits.output_tokens {
            return Err(fail(Error::Budget("model output tokens".into())));
        }
        Ok(response)
    }
}

pub(super) async fn execute(
    c: &Config,
    prompt: &str,
    history: Vec<ChatMessage>,
    events: Arc<Events>,
    deadline: Instant,
) -> Result<TurnResult> {
    let l = &c.limits;
    let policy = InferenceWindowPolicy {
        target: "injected-local".into(),
        input_tokens: Some(l.input_tokens),
        output_reserve: l.output_tokens,
        ..Default::default()
    };
    let scope = uuid::Uuid::new_v4().to_string();
    let decision_system = c.decision.as_ref().map(|_| format!("{}\nSelect only a current candidate handle. Use [evidence:ALIAS] for delivered passages. Report conflicts, ask or abstain if evidence is insufficient. Provenance is not entailment.", c.system.as_deref().unwrap_or_default()));
    let meter = Arc::new(Meter {
        inner: c.model.clone(),
        limits: l.clone(),
        policy: policy.clone(),
        events: events.clone(),
        deadline,
        used: Mutex::new((0, 0)),
        decision: c.decision.clone(),
        scope: scope.clone(),
        task: prompt.into(),
        system: decision_system,
        tool_bytes: c
            .harness
            .as_ref()
            .map_or((0, 0), |h| (h.tool_argument_bytes, h.tool_result_bytes)),
    });
    let model = Arc::new(WindowedChatClient::new(meter.clone(), policy.clone()));
    let registry: Arc<dyn ToolRegistry> = match &c.harness {
        Some(h) => Arc::new(
            harness::SelectedRegistry::prepare(c, h, prompt, &policy, events.clone()).await?,
        ),
        None => c.registry.clone(),
    };
    let registry: Arc<dyn ToolRegistry> = Arc::new(actions::ScopedRegistry {
        inner: registry,
        scope: scope.clone(),
        deadline,
        argument_bytes: c.harness.as_ref().map(|h| h.tool_argument_bytes),
        result_bytes: c.harness.as_ref().map(|h| h.tool_result_bytes),
        events: events.clone(),
    });
    let pipeline = || {
        MedousaToolLoopPipeline::new(
            PromptExecutionPipeline::new(model.clone()),
            registry.clone(),
        )
        .with_execution_scope(scope.clone())
        .with_window_policy(policy.clone())
        .with_parallel_execution_settings(ParallelExecutionSettings {
            parallel_tool_calls_enabled: false,
            ..Default::default()
        })
    };
    let followup = pipeline();
    #[cfg(feature = "locus")]
    let recall_context = match &c.recall {
        Some(grant) => grant.context(prompt, &policy).await,
        None => None,
    };
    #[cfg(not(feature = "locus"))]
    let recall_context = None;
    let gate = ToolLoopCompletionGateConfig {
        stream_turn_id: 1,
        runtime_ports: RuntimePorts::new()
            .with_tool_run_events(events.clone())
            .with_model_response_events(events.clone()),
        max_text_only_stuck_continues: 1,
        enforce_tool_round_limit: true,
        parent_turn_correlation_id: None,
        skip_avec_ritual_check: true,
        hard_tool_round_ceiling: Some(l.max_rounds),
        require_operator_budget_gate: false,
        completion_profile: TurnCompletionProfile::EmbeddedAgent,
        cancel_poll_work_id: None,
        steer_poll_work_id: None,
        round_context_provider: recall_context,
        wake_hooks: None,
    };
    let mut system_prompt = if c.harness.as_ref().is_some_and(|h| h.concise_prompt) {
        Some(format!(
            "{}\nUse listed tools when needed. Correct invalid arguments. Report blockers honestly. Return a concise final answer grounded in results.",
            c.system.as_deref().unwrap_or_default()
        ))
    } else {
        c.system.clone()
    };
    if let Some(evidence) = events.evidence.lock().unwrap().as_ref() {
        system_prompt
            .get_or_insert_with(String::new)
            .push_str(&evidence.instructions());
    }
    let request = ToolLoopExecutionRequest {
        user_prompt: prompt.into(),
        system_prompt,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };
    let budget = TurnBudget {
        max_llm_calls_total: l.max_rounds,
        max_tool_loop_calls: l.max_rounds,
        max_prompt_only_calls: 0,
        max_classifier_calls: 0,
        max_gatekeeper_calls: 0,
        max_retries: 0,
        max_continuations: 0,
    };
    let sink: SharedAgentStreamSink = events.clone();
    let mut stream = TurnOrchestration::new(sink.clone(), 1);
    let outcome = with_turn_execution_boundary(
        Arc::new(TurnExecutionBoundary::new(
            events.cancel.clone(),
            Some(deadline),
        )),
        Box::pin(stream.run_routed_turn(
            RoutedTurn {
                turn_id: 1,
                sink: &sink,
                route_count: 1,
                current_user_message: ChatMessage::user(prompt),
                orchestration: &mut TurnOrchestrationState::default(),
                budget: &budget,
                session_scratch: &Default::default(),
                scratch: &mut None,
                max_rounds: l.max_rounds,
                round_ceiling: l.max_rounds,
                checkpoint: None,
                resume: &mut None,
                require_safe_resume: true,
                followup_pipeline: &followup,
                followup_gate: &gate,
                continuation_rounds: 0,
                continuation_ceiling: 0,
                retry_rounds: 0,
                retry_ceiling: 0,
                retry_count: 0,
                retry_request: FollowupRequest {
                    request: request.clone(),
                    prior_messages: vec![],
                },
            },
            |_| {
                ready(Some(PreparedRoute {
                    provider: "injected".into(),
                    model: "local".into(),
                    pipeline: pipeline(),
                    request: request.clone(),
                    prior_messages: history.clone(),
                    gate: gate.clone(),
                }))
            },
            |e| TargetFailurePolicy {
                debug_message: e.into(),
                category: "embedded".into(),
                retry_same_target: false,
                advance_fallback: false,
            },
            |_, reason| reason.into(),
            |_| ready(()),
            |_, _, _| ready(None),
        )),
    )
    .await;
    check_stop(&events.cancel, deadline, &events)?;
    match outcome {
        RoutedTurnOutcome::Primary(r) | RoutedTurnOutcome::Recovered(r)
            if r.termination_reason == "direct_prose" =>
        {
            let decision_outcome = events.decision.lock().unwrap().outcome;
            if matches!(
                decision_outcome,
                Some(DecisionOutcome::AskUser | DecisionOutcome::Abstain)
            ) {
                // A typed, non-success terminal result may report settled read
                // failures, never an ambiguous or executing action.
                actions::verify_settled(&events.journal)?;
            } else {
                actions::verify(
                    &events.journal,
                    c.harness.as_ref().is_some_and(|h| h.require_resolved_tools),
                )?;
            }
            let evidence = {
                let state = events.evidence.lock().unwrap();
                if let Some(state) = state.as_ref() {
                    state.verify(&r.text)?;
                    state.records()
                } else {
                    Vec::new()
                }
            };
            let decisions = events.decision.lock().unwrap();
            if decisions.enabled && decisions.outcome.is_none() {
                return Err(Error::Execution(
                    "missing terminal discovery decision".into(),
                ));
            }
            Ok(TurnResult {
                text: r.text,
                tools: r.tool_invocations,
                rounds: meter.used.lock().unwrap().0,
                evidence,
                decision_outcome: decisions.outcome,
                decision_trace: decisions.traces.clone(),
            })
        }
        RoutedTurnOutcome::Primary(r) | RoutedTurnOutcome::Recovered(r)
            if (r.termination_reason.contains("budget")
                || r.termination_reason == "max_rounds_fuse") =>
        {
            Err(Error::Budget(r.termination_reason))
        }
        RoutedTurnOutcome::Primary(r) | RoutedTurnOutcome::Recovered(r) => {
            Err(Error::Execution(r.termination_reason))
        }
        RoutedTurnOutcome::RetryBudgetDenied => Err(Error::Budget("retry".into())),
        RoutedTurnOutcome::Failed(e) if e.contains("context_window_overflow") => {
            Err(Error::Budget(e))
        }
        RoutedTurnOutcome::Failed(e) => Err(Error::Execution(e)),
    }
}

#[async_trait]
impl AgentStreamSink for Events {
    async fn content_chunk(&self, _: u64, text: String) {
        self.emit(Event::Content(text));
    }
    async fn reasoning_chunk(&self, _: u64, text: String) {
        self.emit(Event::Reasoning(text));
    }
    async fn agent_response(&self, _: u64, _: String, _: Vec<String>) {}
    async fn agent_error(&self, _: u64, _: String) {}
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
}
impl ModelResponseEventPort for Events {
    fn completed(&self, event: ModelResponseCompleted) -> RuntimePortFuture<()> {
        self.completed_with_text(event, None)
    }
    fn completed_with_text(
        &self,
        event: ModelResponseCompleted,
        text: Option<String>,
    ) -> RuntimePortFuture<()> {
        self.emit(Event::ModelCompleted {
            round: event.model_round,
            text,
        });
        Box::pin(ready(()))
    }
}
impl ToolRunEventPort for Events {
    fn started(&self, event: ToolRunStart) -> RuntimePortFuture<String> {
        let id = uuid::Uuid::new_v4().to_string();
        self.emit(Event::ToolStarted {
            id: id.clone(),
            name: event.tool_name,
            round: event.tool_round,
        });
        Box::pin(ready(id))
    }
    fn finished(&self, event: ToolRunFinish) -> RuntimePortFuture<()> {
        self.emit(Event::ToolFinished {
            id: event.tool_run_id,
            invocation: event.invocation,
            round: event.tool_round,
        });
        Box::pin(ready(()))
    }
}
