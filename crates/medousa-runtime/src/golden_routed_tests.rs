//! Scripted failure/continuation cases through the same routed entry as daemon.
use super::*;
use crate::checkpoint::*;
use crate::turn_orchestration::*;
use crate::{TurnBudget, TurnOrchestrationState};
use std::collections::VecDeque;
use std::future::ready;

#[derive(Clone)]
enum Step {
    Reply(Box<ChatResponse>),
    Error,
    VisibleError,
    Rejected(&'static str, bool),
    Cancel(CancellationToken),
}

struct Model {
    script: Mutex<VecDeque<Step>>,
    requests: Mutex<Vec<ChatRequest>>,
}
impl Model {
    fn new(steps: Vec<Step>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(steps.into()),
            requests: Mutex::new(vec![]),
        })
    }
    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}
#[async_trait]
impl AiChatClient for Model {
    async fn complete(
        &self,
        req: ChatRequest,
        opts: Option<&ChatOptions>,
    ) -> StasisResult<ChatResponse> {
        self.complete_stream(req, opts, None).await
    }
    async fn complete_stream(
        &self,
        req: ChatRequest,
        _: Option<&ChatOptions>,
        tx: Option<&mpsc::Sender<StreamDelta>>,
    ) -> StasisResult<ChatResponse> {
        self.requests.lock().unwrap().push(req);
        let step = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected model dispatch");
        match step {
            Step::Reply(response) => {
                if let (Some(tx), Some(text)) = (tx, response.first_text()) {
                    tx.send(StreamDelta::Content(text.into())).await.unwrap();
                }
                Ok(*response)
            }
            Step::Error => Err(StasisError::PortFailure("transport unavailable".into())),
            Step::Rejected(code, visible) => {
                if visible {
                    tx.unwrap()
                        .send(StreamDelta::Content("partial".into()))
                        .await
                        .unwrap();
                }
                Err(StasisError::PortFailure(format!(
                    "ChatGPT Responses failed (HTTP 400, request unknown): {}",
                    json!({"error":{"code":code,"headers":{"retry-after":"360"}}})
                )))
            }
            Step::VisibleError => {
                tx.unwrap()
                    .send(StreamDelta::Content("partial".into()))
                    .await
                    .unwrap();
                Err(StasisError::PortFailure("transport unavailable".into()))
            }
            Step::Cancel(token) => {
                token.cancel();
                std::future::pending().await
            }
        }
    }
}

#[derive(Default)]
struct Checkpoint {
    state: Mutex<Option<ToolLoopCheckpointState>>,
    events: Mutex<Vec<String>>,
    pending: Mutex<bool>,
    fail_route: bool,
    fail_admission: bool,
    fail_terminal: bool,
    fail_read: bool,
    fail_batch_write: bool,
}
impl ActiveTurnCheckpointSink for Checkpoint {
    fn begin_tool_batch(&self, _: &[String]) -> Result<(), String> {
        if self.fail_admission {
            return Err("admission unavailable".into());
        }
        *self.pending.lock().unwrap() = true;
        Ok(())
    }
    fn persist_boundary(&self, state: ToolLoopCheckpointState) -> Result<(), String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("write:{:?}", state.boundary));
        if self.fail_batch_write && state.boundary == SafeCheckpointBoundary::ToolBatchCompleted {
            return Err("write unavailable".into());
        }
        if self.fail_terminal && state.boundary == SafeCheckpointBoundary::Terminal {
            return Err("terminal unavailable".into());
        }
        if matches!(
            state.boundary,
            SafeCheckpointBoundary::ToolBatchCompleted | SafeCheckpointBoundary::Terminal
        ) {
            *self.pending.lock().unwrap() = false;
        }
        *self.state.lock().unwrap() = Some(state);
        Ok(())
    }
    fn mark_status(
        &self,
        status: ActiveTurnCheckpointStatus,
        boundary: SafeCheckpointBoundary,
        _: Option<&str>,
        _: Option<&TurnOrchestrationState>,
    ) -> Result<(), String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("status:{status:?}:{boundary:?}"));
        Ok(())
    }
    fn latest_safe_resume(&self) -> Result<Option<ActiveTurnResumeState>, String> {
        self.events.lock().unwrap().push("read".into());
        if *self.pending.lock().unwrap() {
            return Err("unresolved tool batch".into());
        }
        if self.fail_read {
            return Err("read unavailable".into());
        }
        Ok(self
            .state
            .lock()
            .unwrap()
            .clone()
            .map(|state| ActiveTurnResumeState {
                source_daemon_turn_id: "fixture".into(),
                restore_turn_budget: true,
                append_current_user_message: false,
                counters: state.counters,
                transcript: ActiveTurnTranscript {
                    user_lane_prefix: state.user_lane_prefix,
                    tool_lane_messages: state.tool_lane_messages,
                },
                invocations: state.invocations,
                scratch: state.scratch,
                saved_human_prompt: "probe".into(),
                resume_round_cap: None,
            }))
    }
    fn set_model_route(&self, _: &str, model: &str) -> Result<(), String> {
        self.events.lock().unwrap().push(format!("route:{model}"));
        if self.fail_route {
            return Err("route write unavailable".into());
        }
        Ok(())
    }
}

struct Inbox(Mutex<Vec<bool>>);
#[async_trait]
impl crate::ports::SessionEventsPort for Inbox {
    async fn receive(&self, yielding: bool) -> StasisResult<Vec<Value>> {
        let mut calls = self.0.lock().unwrap();
        calls.push(yielding);
        Ok(if calls.len() == 1 {
            vec![json!({"message":"first session event"})]
        } else {
            vec![]
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Native,
    /// Daemon hosted turn with continuation and retry.
    Hosted,
    /// The same hosted turn with SDK prepared route handling.
    PreparedHosted,
    /// SDK primary-only prepared turn.
    Prepared,
}

struct Fixture {
    outcome: RoutedTurnOutcome,
    state: TurnOrchestrationState,
    ports: Arc<CapturingPorts>,
    prepared: Vec<usize>,
    published: Vec<bool>,
    inbox: Arc<Inbox>,
}

#[allow(clippy::too_many_arguments)]
async fn run_with_mode(
    mode: Mode,
    models: &[Arc<Model>],
    followup: Arc<Model>,
    checkpoint: Option<Arc<Checkpoint>>,
    retry_same: bool,
    fallback: bool,
    continuation: bool,
    cancellation: CancellationToken,
) -> Fixture {
    let registry = InMemoryToolRegistry::default();
    registry.register_tool(DataProbeTool).unwrap();
    if mode == Mode::Native {
        registry.register_tool(StatusProbe).unwrap();
    }
    registry.register_tool(FailedProbeTool).unwrap();
    register_golden_turn_tool(&registry);
    let registry = Arc::new(registry);
    let pipeline = |model: Arc<Model>| {
        MedousaToolLoopPipeline::new(model, registry.clone())
            .with_window_policy(golden_window_policy())
    };
    let followup_pipeline = pipeline(followup);
    let ports = Arc::new(CapturingPorts::default());
    let inbox = Arc::new(Inbox(Mutex::new(vec![])));
    let mut runtime_ports = RuntimePorts::new()
        .with_tool_run_events(ports.clone())
        .with_turn_presentation(ports.clone())
        .with_ledger_sink(ports.clone());
    if mode == Mode::Native {
        runtime_ports = runtime_ports.with_native_tool_recovery();
    }
    runtime_ports.session_events = Some(inbox.clone());
    let config = crate::ToolLoopCompletionGateConfig {
        stream_turn_id: 1,
        runtime_ports,
        max_text_only_stuck_continues: 3,
        enforce_tool_round_limit: true,
        parent_turn_correlation_id: None,
        skip_avec_ritual_check: false,
        hard_tool_round_ceiling: None,
        require_operator_budget_gate: false,
        completion_profile: crate::completion_fsm::TurnCompletionProfile::ForegroundPrincipal,
        cancel_poll_work_id: None,
        steer_poll_work_id: None,
        round_context_provider: None,
        wake_hooks: None,
    };
    let request = ToolLoopExecutionRequest {
        user_prompt: "probe".into(),
        system_prompt: None,
        context: PromptExecutionContext::default(),
        tool_name: String::new(),
        tool_input: Value::Null,
        tool_call_mode: ToolCallMode::Auto,
    };
    let mut state = TurnOrchestrationState::default();
    let budget = TurnBudget {
        max_llm_calls_total: 20,
        max_tool_loop_calls: 20,
        max_prompt_only_calls: 20,
        max_classifier_calls: 20,
        max_gatekeeper_calls: 20,
        max_retries: 2,
        max_continuations: 1,
    };
    let sink: medousa_engine::SharedAgentStreamSink = ports.clone();
    let mut stream = TurnOrchestration::new(sink.clone(), 1);
    let mut prepared = vec![];
    let mut published = vec![];
    let session_scratch = Default::default();
    let mut scratch = None;
    let mut resume = None;
    let outcome = with_turn_execution_boundary(
        Arc::new(TurnExecutionBoundary::new(cancellation, None)),
        stream.run_routed_turn(
            if mode == Mode::Prepared {
                RoutedTurnInput::from(PreparedTurnRequest {
                    turn_id: 1,
                    sink: &sink,
                    route_count: models.len(),
                    current_user_message: genai::chat::ChatMessage::user("probe"),
                    orchestration: &mut state,
                    budget: &budget,
                    session_scratch: &session_scratch,
                    scratch: &mut scratch,
                    max_rounds: 8,
                    round_ceiling: 8,
                    checkpoint: checkpoint
                        .clone()
                        .map(|c| c as Arc<dyn ActiveTurnCheckpointSink>),
                    resume: &mut resume,
                })
            } else {
                let turn = RoutedTurn {
                    turn_id: 1,
                    sink: &sink,
                    route_count: models.len(),
                    current_user_message: genai::chat::ChatMessage::user("probe"),
                    orchestration: &mut state,
                    budget: &budget,
                    session_scratch: &session_scratch,
                    scratch: &mut scratch,
                    max_rounds: 8,
                    round_ceiling: 8,
                    checkpoint: checkpoint
                        .clone()
                        .map(|c| c as Arc<dyn ActiveTurnCheckpointSink>),
                    resume: &mut resume,
                    require_safe_resume: checkpoint.is_some(),
                    followup_pipeline: &followup_pipeline,
                    followup_gate: &config,
                    continuation_rounds: 8,
                    continuation_ceiling: 8,
                    retry_rounds: 8,
                    retry_ceiling: 8,
                    retry_count: 2,
                    retry_request: FollowupRequest {
                        request: request.clone(),
                        prior_messages: vec![],
                    },
                };
                if mode == Mode::PreparedHosted {
                    RoutedTurnInput::prepared_hosted(turn)
                } else {
                    RoutedTurnInput::from(turn)
                }
            },
            |index| {
                prepared.push(index);
                ready(Some(PreparedRoute {
                    provider: "offline".into(),
                    model: index.to_string(),
                    pipeline: pipeline(models[index].clone()),
                    request: request.clone(),
                    prior_messages: vec![],
                    gate: config.clone(),
                }))
            },
            |error| TargetFailurePolicy {
                debug_message: error.into(),
                category: "transient".into(),
                retry_same_target: retry_same,
                advance_fallback: fallback,
            },
            |index, reason| format!("route:{index}:{reason}"),
            |ok| {
                published.push(ok);
                ready(())
            },
            |_, _, _| {
                ready(continuation.then(|| FollowupRequest {
                    request: request.clone(),
                    prior_messages: vec![],
                }))
            },
        ),
    )
    .await;
    Fixture {
        outcome,
        state,
        ports,
        prepared,
        published,
        inbox,
    }
}
async fn run(
    models: &[Arc<Model>],
    followup: Arc<Model>,
    checkpoint: Option<Arc<Checkpoint>>,
    retry_same: bool,
    fallback: bool,
    continuation: bool,
    cancellation: CancellationToken,
) -> Fixture {
    run_with_mode(
        Mode::Hosted,
        models,
        followup,
        checkpoint,
        retry_same,
        fallback,
        continuation,
        cancellation,
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn prepared_matches_legacy_order_and_receipts() {
    let mut traces = vec![];
    for mode in [Mode::Hosted, Mode::PreparedHosted, Mode::Prepared] {
        let first = Model::new(vec![Step::Error, Step::Error]);
        let second = Model::new(vec![end("done")]);
        let f = run_with_mode(
            mode,
            &[first.clone(), second.clone()],
            empty(),
            None,
            true,
            true,
            false,
            token(),
        )
        .await;
        assert!(matches!(f.outcome, RoutedTurnOutcome::Primary(r) if r.text == "done"));
        assert_eq!((first.count(), second.count()), (2, 1));
        let routes = f
            .ports
            .notices
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.starts_with("route:"))
            .cloned()
            .collect::<Vec<_>>();
        traces.push((f.prepared, f.ports.snapshot(), routes, f.published));
    }
    assert_eq!(traces[0], traces[1]);
    assert_eq!(traces[0], traces[2]);
}

fn outcome_summary(outcome: &RoutedTurnOutcome) -> String {
    match outcome {
        RoutedTurnOutcome::Primary(r) => {
            format!("primary:{}:{}", r.text, r.tool_invocations.len())
        }
        RoutedTurnOutcome::Recovered(r) => {
            format!("recovered:{}:{}", r.text, r.tool_invocations.len())
        }
        RoutedTurnOutcome::RetryBudgetDenied => "retry_budget_denied".into(),
        RoutedTurnOutcome::Failed(error) => format!("failed:{error}"),
    }
}

fn route_notices(f: &Fixture) -> Vec<String> {
    f.ports
        .notices
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.starts_with("route:"))
        .cloned()
        .collect()
}

/// An explicit failure receipt is a settled result, unlike a lost connection.
#[tokio::test]
async fn settled_failed_tool_is_returned_to_the_model() {
    let mut traces = vec![];
    for mode in [Mode::Hosted, Mode::PreparedHosted, Mode::Prepared] {
        let primary = Model::new(vec![
            Step::Reply(Box::new(tool_response(vec![tool_call(
                "failed_probe",
                json!({"transport_error": false}),
            )]))),
            end("handled"),
        ]);
        let f = run_with_mode(
            mode,
            &[primary.clone(), empty()],
            empty(),
            None,
            true,
            true,
            false,
            token(),
        )
        .await;
        assert!(matches!(&f.outcome, RoutedTurnOutcome::Primary(r) if r.text == "handled"));
        assert_eq!(primary.count(), 2);
        traces.push((
            outcome_summary(&f.outcome),
            f.ports.snapshot(),
            route_notices(&f),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    assert_eq!(traces[0], traces[2]);
}

#[tokio::test(start_paused = true)]
async fn prepared_does_not_repeat_uncheckpointed_effects_or_unknown_outcomes() {
    for mode in [Mode::Prepared, Mode::PreparedHosted] {
        for transport_error in [false, true] {
            let steps = if transport_error {
                vec![
                    Step::Reply(Box::new(tool_response(vec![tool_call(
                        "failed_probe",
                        json!({"transport_error": true}),
                    )]))),
                    end("must not continue"),
                ]
            } else {
                vec![probe(), Step::Error, probe(), end("repeated")]
            };
            let primary = Model::new(steps);
            let recovery = Model::new(vec![end("must not recover")]);
            let f = run_with_mode(
                mode,
                &[primary.clone(), empty()],
                recovery.clone(),
                None,
                true,
                true,
                false,
                token(),
            )
            .await;
            let started = f
                .ports
                .snapshot()
                .iter()
                .filter(|event| matches!(event, Ev::ToolStarted { .. }))
                .count();
            assert_eq!(started, 1, "{mode:?}: duplicate tool after failure");
            assert_eq!(primary.count(), if transport_error { 1 } else { 2 });
            assert_eq!(f.prepared, [0]);
            assert_eq!(recovery.count(), 0);
            assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn prepared_hosted_stops_if_recovery_itself_attempted_a_tool() {
    let recovery = Model::new(vec![probe(), Step::Error, probe(), end("repeated")]);
    let f = run_with_mode(
        Mode::PreparedHosted,
        &[Model::new(vec![Step::Error])],
        recovery.clone(),
        None,
        false,
        false,
        false,
        token(),
    )
    .await;
    assert_eq!(recovery.count(), 2);
    assert_eq!(f.state.retries, 1);
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
}

/// Prepared route handling does not drop the hosted continuation or retry.
#[tokio::test]
async fn prepared_hosted_keeps_continuation_and_retry() {
    let mut traces = vec![];
    for mode in [Mode::Hosted, Mode::PreparedHosted] {
        let retry = Model::new(vec![Step::Error, end("recovered")]);
        let f = run_with_mode(
            mode,
            &[Model::new(vec![Step::Error])],
            retry.clone(),
            None,
            false,
            false,
            false,
            token(),
        )
        .await;
        let recovered = (outcome_summary(&f.outcome), retry.count(), f.state.retries);
        let next = Model::new(vec![end("synthesis")]);
        let f = run_with_mode(
            mode,
            &[Model::new(vec![end("draft")])],
            next.clone(),
            None,
            false,
            false,
            true,
            token(),
        )
        .await;
        let continued = (
            outcome_summary(&f.outcome),
            next.count(),
            f.state.continuations,
        );
        traces.push((recovered, continued));
    }
    let ((recovered, retry_calls, retries), (continued, next_calls, continuations)) = &traces[0];
    assert!(recovered.starts_with("recovered:recovered:"), "{recovered}");
    assert_eq!((*retry_calls, *retries), (2, 2));
    assert_eq!(continued, "primary:synthesis:2");
    assert_eq!((*next_calls, *continuations), (1, 1));
    assert_eq!(traces[0], traces[1]);
}

#[tokio::test]
async fn prepared_never_replays_visible_output() {
    let f = run_with_mode(
        Mode::Prepared,
        &[Model::new(vec![Step::VisibleError]), empty()],
        empty(),
        None,
        true,
        true,
        false,
        token(),
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
    assert_eq!(f.prepared, [0]);
    let cancel = token();
    let f = run_with_mode(
        Mode::Prepared,
        &[Model::new(vec![Step::Cancel(cancel.clone())]), empty()],
        empty(),
        None,
        true,
        true,
        false,
        cancel,
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(e) if e.contains("cancel")));
    assert_eq!(f.prepared, [0]);
}

#[tokio::test(start_paused = true)]
async fn prepared_exact_checkpoint_reuses_completed_receipt() {
    let primary = Model::new(vec![probe(), Step::Error, end("done")]);
    let f = run_with_mode(
        Mode::Prepared,
        std::slice::from_ref(&primary),
        empty(),
        Some(Arc::new(Checkpoint::default())),
        true,
        false,
        false,
        token(),
    )
    .await;
    assert!(
        matches!(f.outcome, RoutedTurnOutcome::Primary(r) if r.text == "done" && r.tool_invocations.iter().filter(|i| i.tool_name == "data_probe").count() == 1)
    );
    assert_eq!(primary.count(), 3);
    assert_eq!(
        f.ports
            .snapshot()
            .iter()
            .filter(|e| matches!(e, Ev::ToolStarted { tool, .. } if tool == "data_probe"))
            .count(),
        1
    );
}

fn end(text: &str) -> Step {
    Step::Reply(Box::new(tool_response(vec![finish_call(text)])))
}
fn probe() -> Step {
    Step::Reply(Box::new(tool_response(vec![tool_call(
        "data_probe",
        json!({"q":"once"}),
    )])))
}
fn empty() -> Arc<Model> {
    Model::new(vec![])
}
fn token() -> CancellationToken {
    CancellationToken::new()
}

#[tokio::test(start_paused = true)]
async fn fallback_after_same_target_exhaustion_and_session_event() {
    let first = Model::new(vec![Step::Error, Step::Error]);
    let second = Model::new(vec![end("done")]);
    let f = run(
        &[first.clone(), second.clone()],
        empty(),
        None,
        true,
        true,
        false,
        token(),
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Primary(r) if r.text == "done"));
    assert_eq!((first.count(), second.count()), (2, 1));
    assert_eq!(f.prepared, [0, 1]);
    assert_eq!(f.published, [true]);
    assert_eq!(*f.inbox.0.lock().unwrap(), [false, false, false]);
    assert!(
        format!("{:?}", first.requests.lock().unwrap()[0].messages).contains("first session event")
    );
    let notices = f.ports.notices.lock().unwrap();
    let routes: Vec<_> = notices
        .iter()
        .filter(|s| s.starts_with("route:"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        routes,
        [
            "route:0:attempt",
            "route:0:retry_transient",
            "route:0:transient",
            "route:1:attempt"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn all_routes_exhausted_without_legacy_retry() {
    let model = Model::new(vec![Step::Error, Step::Error]);
    let f = run(
        std::slice::from_ref(&model),
        empty(),
        None,
        true,
        true,
        false,
        token(),
    )
    .await;
    assert!(
        matches!(f.outcome, RoutedTurnOutcome::Failed(e) if e.contains("transport unavailable"))
    );
    assert_eq!(f.state.final_mode, "inference_targets_exhausted");
    assert_eq!(model.count(), 2);
    assert!(f.published.is_empty());
}

#[tokio::test]
async fn recovery_and_continuation_use_same_engine() {
    let primary = Model::new(vec![Step::Error]);
    let retry = Model::new(vec![Step::Error, end("recovered")]);
    let f = run(
        &[primary],
        retry.clone(),
        None,
        false,
        false,
        false,
        token(),
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Recovered(r) if r.text == "recovered"));
    assert_eq!(retry.count(), 2);
    assert_eq!(f.state.retries, 2);
    assert_eq!(f.published, [false]);
    let primary = Model::new(vec![end("draft")]);
    let next = Model::new(vec![end("synthesis")]);
    let f = run(&[primary], next.clone(), None, false, false, true, token()).await;
    assert!(
        matches!(f.outcome, RoutedTurnOutcome::Primary(r) if r.text == "synthesis" && r.tool_invocations.len() == 2)
    );
    assert_eq!(next.count(), 1);
    assert_eq!(f.state.continuations, 1);
    assert_eq!(f.published, [true]);
}

#[tokio::test]
async fn recovery_exhaustion_and_visible_failure_are_terminal() {
    let retry = Model::new(vec![Step::Error, Step::Error]);
    let f = run(
        &[Model::new(vec![Step::Error])],
        retry.clone(),
        None,
        false,
        false,
        false,
        token(),
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(e) if e.contains("retry exhausted")));
    assert_eq!(retry.count(), 2);
    let f = run(
        &[Model::new(vec![Step::VisibleError]), empty()],
        empty(),
        None,
        true,
        true,
        false,
        token(),
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
    assert_eq!(f.prepared, [0]);
    assert_eq!(f.ports.snapshot(), [Ev::Content("partial".into())]);
}

#[tokio::test(start_paused = true)]
async fn checkpoint_resume_does_not_repeat_completed_tool() {
    let checkpoint = Arc::new(Checkpoint::default());
    let primary = Model::new(vec![probe(), Step::Error, end("done")]);
    let f = run(
        std::slice::from_ref(&primary),
        empty(),
        Some(checkpoint.clone()),
        true,
        false,
        false,
        token(),
    )
    .await;
    assert!(
        matches!(f.outcome, RoutedTurnOutcome::Primary(r) if r.text == "done" && r.tool_invocations.iter().filter(|i| i.tool_name == "data_probe").count() == 1)
    );
    assert_eq!(primary.count(), 3);
    assert_eq!(
        f.ports
            .snapshot()
            .iter()
            .filter(|e| matches!(e, Ev::ToolStarted { tool, .. } if tool == "data_probe"))
            .count(),
        1
    );
    assert!(format!("{:?}", primary.requests.lock().unwrap()[2].messages).contains("once"));
    assert!(checkpoint.events.lock().unwrap().contains(&"read".into()));
}

#[tokio::test]
async fn checkpoint_read_and_write_failure_stop_replay() {
    for (read, write, expected) in [
        (true, false, "read unavailable"),
        (false, true, "boundary write failed"),
    ] {
        let checkpoint = Arc::new(Checkpoint {
            fail_read: read,
            fail_batch_write: write,
            ..Default::default()
        });
        let primary = Model::new(vec![probe(), Step::Error]);
        let f = run(
            &[primary.clone(), empty()],
            empty(),
            Some(checkpoint.clone()),
            true,
            true,
            false,
            token(),
        )
        .await;
        assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(e) if e.contains(expected)));
        assert_eq!(primary.count(), 2);
        assert_eq!(f.prepared, [0]);
        assert_eq!(
            checkpoint.events.lock().unwrap().last().unwrap(),
            "status:RecoverableFailure:RecoverableFailure"
        );
    }
}

#[tokio::test]
async fn in_flight_cancel_never_falls_back_or_retries() {
    let cancel = token();
    let primary = Model::new(vec![Step::Cancel(cancel.clone())]);
    let f = run(
        &[primary.clone(), empty()],
        empty(),
        None,
        true,
        true,
        true,
        cancel,
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(e) if e.contains("cancel")));
    assert_eq!(primary.count(), 1);
    assert_eq!(f.prepared, [0]);
    assert_eq!(f.published, [false]);
}

#[tokio::test]
async fn failed_checkpoint_route_write_never_dispatches_model() {
    let checkpoint = Arc::new(Checkpoint {
        fail_route: true,
        ..Default::default()
    });
    let primary = Model::new(vec![end("unexpected")]);
    let f = run_with_mode(
        Mode::Prepared,
        std::slice::from_ref(&primary),
        empty(),
        Some(checkpoint),
        true,
        true,
        false,
        token(),
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
    assert_eq!(primary.count(), 0);
}

#[tokio::test]
async fn prepared_checkpoint_failures_stop_at_the_failed_boundary() {
    for (admission, batch, terminal, models, tools) in [
        (true, false, false, 1, 0),
        (false, true, false, 1, 1),
        (false, false, true, 2, 1),
    ] {
        let checkpoint = Arc::new(Checkpoint {
            fail_admission: admission,
            fail_batch_write: batch,
            fail_terminal: terminal,
            ..Default::default()
        });
        let primary = Model::new(vec![probe(), end("done")]);
        let f = run_with_mode(
            Mode::Prepared,
            &[primary.clone(), empty()],
            empty(),
            Some(checkpoint.clone()),
            true,
            true,
            false,
            token(),
        )
        .await;
        assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
        assert_eq!(primary.count(), models);
        assert_eq!(f.prepared, [0]);
        assert_eq!(
            f.ports
                .snapshot()
                .iter()
                .filter(|e| matches!(e, Ev::ToolStarted { tool, .. } if tool == "data_probe"))
                .count(),
            tools
        );
        if batch {
            assert!(checkpoint.latest_safe_resume().is_err());
        }
    }
}

#[tokio::test]
async fn transport_failure_skips_later_serial_effects_and_blocks_route_replay() {
    for mode in [Mode::Hosted, Mode::Prepared, Mode::PreparedHosted] {
        let checkpoint = Arc::new(Checkpoint::default());
        let primary = Model::new(vec![
            Step::Reply(Box::new(tool_response(vec![
                tool_call("failed_probe", json!({"transport_error": true})),
                tool_call("data_probe", json!({"must_not_run":true})),
            ]))),
            end("must not run"),
        ]);
        let f = run_with_mode(
            mode,
            &[primary.clone(), empty()],
            empty(),
            Some(checkpoint.clone()),
            true,
            true,
            false,
            token(),
        )
        .await;
        assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
        assert_eq!(primary.count(), 1);
        assert_eq!(
            f.ports
                .snapshot()
                .iter()
                .filter(|e| matches!(e, Ev::ToolStarted { .. }))
                .count(),
            1
        );
        assert_eq!(f.prepared, [0]);
        if mode != Mode::Hosted {
            assert!(checkpoint.latest_safe_resume().is_err());
        }
    }
}

struct StatusProbe;

#[async_trait]
impl StasisTool for StatusProbe {
    fn name(&self) -> &str {
        "cognition_workshop_query"
    }
    async fn invoke(&self, _: Value) -> StasisResult<Value> {
        Ok(json!({"ok":true,"receipt":"inspected"}))
    }
}

#[tokio::test]
async fn native_uncertainty_allows_inspection_but_never_redispatch_or_fallback() {
    let primary = Model::new(vec![
        Step::Reply(Box::new(tool_response(vec![
            tool_call("failed_probe", json!({"transport_error":true})),
            tool_call("data_probe", json!({"skipped":true})),
        ]))),
        Step::Reply(Box::new(tool_response(vec![
            tool_call("data_probe", json!({"changed":true})),
            tool_call("failed_probe", json!({"transport_error":true})),
        ]))),
        Step::Reply(Box::new(tool_response(vec![tool_call(
            "cognition_workshop_query",
            json!({"action":"workshop.status"}),
        )]))),
        end("still unsafe"),
    ]);
    let f = run_with_mode(
        Mode::Native,
        &[primary.clone(), empty()],
        empty(),
        None,
        true,
        true,
        true,
        token(),
    )
    .await;
    assert_eq!(f.prepared, [0]);
    assert_eq!(primary.count(), 4);
    let RoutedTurnOutcome::Primary(response) = f.outcome else {
        panic!("expected a pause")
    };
    assert_eq!(response.termination_reason, "tool_outcome_unknown");
    assert_eq!(
        response.tool_invocations[0].tool_output["status"],
        "outcome_unknown"
    );
    assert_eq!(
        response.tool_invocations[1].tool_output["status"],
        "skipped"
    );
    assert_eq!(
        response.tool_invocations[4].tool_output["receipt"],
        "inspected"
    );
    for invocation in &response.tool_invocations[2..4] {
        assert_eq!(invocation.tool_output["status"], "inspection_only");
    }
    assert_eq!(
        f.ports
            .snapshot()
            .iter()
            .filter(|e| matches!(e, Ev::ToolStarted { .. }))
            .count(),
        2
    );
}

#[tokio::test]
async fn native_partial_batch_corrects_rejection_without_replaying_success() {
    let prior = tool_call("data_probe", json!({"target":"prior"}));
    let mut invalid = tool_call("data_probe", json!({"missing_field":true}));
    invalid.call_id = "invalid".into();
    let mut repeated = prior.clone();
    repeated.call_id = "new-id".into();
    let primary = Model::new(vec![
        Step::Reply(Box::new(tool_response(vec![invalid, prior]))),
        Step::Reply(Box::new(tool_response(vec![
            repeated,
            tool_call("data_probe", json!({"destination":"corrected"})),
        ]))),
        end("handled"),
    ]);
    let f = run_with_mode(
        Mode::Native,
        &[primary.clone(), empty()],
        empty(),
        None,
        true,
        true,
        false,
        token(),
    )
    .await;
    let RoutedTurnOutcome::Primary(response) = f.outcome else {
        panic!("expected completion")
    };
    assert_eq!(response.text, "handled");
    let calls = response.tool_invocations;
    assert_eq!(calls[0].tool_output["recoverable"], true);
    assert_eq!(calls[1].tool_output["ok"], true);
    assert_eq!(calls[2].tool_output["status"], "already_dispatched");
    assert_eq!(calls[3].tool_output["ok"], true);
}

#[tokio::test]
async fn native_provider_failure_does_not_restart_an_acted_turn() {
    let primary = Model::new(vec![probe(), Step::Error, probe(), end("repeated")]);
    let retry = Model::new(vec![end("unexpected recovery")]);
    let f = run_with_mode(
        Mode::Native,
        &[primary.clone(), empty()],
        retry.clone(),
        Some(Arc::new(Checkpoint::default())),
        true,
        true,
        true,
        token(),
    )
    .await;
    assert!(matches!(f.outcome, RoutedTurnOutcome::Failed(_)));
    assert_eq!(f.prepared, [0]);
    assert_eq!(primary.count(), 2);
    assert_eq!(retry.count(), 0);
    assert_eq!(
        f.ports
            .snapshot()
            .iter()
            .filter(|e| matches!(e, Ev::ToolStarted { .. }))
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn provider_overload_retries_only_unanswered_inference_after_a_tool() {
    let start = tokio::time::Instant::now();
    let model = Model::new(vec![
        probe(),
        Step::Rejected("server_is_overloaded", false),
        end("done"),
    ]);
    let r = run_with_mode(
        Mode::PreparedHosted,
        &[model.clone(), empty()],
        empty(),
        None,
        true,
        true,
        false,
        token(),
    )
    .await;
    assert!(matches!(r.outcome, RoutedTurnOutcome::Primary(_)));
    assert_eq!(model.count(), 3);
    assert!(start.elapsed() >= std::time::Duration::from_secs(360));
    let events = r.ports.snapshot();
    let started = events
        .iter()
        .filter_map(|event| match event {
            Ev::ToolStarted { tool, .. } => Some(tool.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(started, ["data_probe", "cognition_turn"]);
    let requests = model.requests.lock().unwrap();
    assert_eq!(
        format!("{:?}", requests[1].messages),
        format!("{:?}", requests[2].messages)
    );
}

#[tokio::test(start_paused = true)]
async fn provider_rejection_never_restarts_a_route_or_a_visible_response() {
    for (code, visible) in [("invalid_prompt", false), ("server_is_overloaded", true)] {
        let model = Model::new(vec![Step::Rejected(code, visible)]);
        let r = run_with_mode(
            Mode::PreparedHosted,
            &[model.clone(), empty()],
            empty(),
            None,
            true,
            true,
            false,
            token(),
        )
        .await;
        assert!(matches!(r.outcome, RoutedTurnOutcome::Failed(_)));
        assert_eq!(model.count(), 1);
        assert_eq!(r.prepared, [0]);
    }
}
