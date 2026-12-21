use medousa_agent::*;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

fn call(name: &str, args: Value, n: usize) -> ChatResponse {
    let mut response = text_response("");
    response.content = MessageContent::from_tool_calls(vec![ToolCall {
        call_id: format!("call-{n}"),
        fn_name: name.into(),
        fn_arguments: args,
        thought_signatures: None,
    }]);
    response
}

struct Probe {
    name: String,
    count: Arc<AtomicUsize>,
    value: Value,
    description: String,
}
#[async_trait]
impl StasisTool for Probe {
    fn name(&self) -> &str {
        &self.name
    }
    fn description(&self) -> Option<&str> {
        Some(&self.description)
    }
    fn input_schema(&self) -> Option<Value> {
        Some(
            json!({"type":"object","properties":{"n":{"type":"integer"}},"required":["n"],"additionalProperties":false}),
        )
    }
    async fn invoke(&self, input: Value) -> ModelResult<Value> {
        self.count.fetch_add(1, SeqCst);
        if self.name == "double" {
            Ok(json!(input["n"].as_i64().unwrap() * 2))
        } else {
            Ok(self.value.clone())
        }
    }
}
fn probe(name: &str, count: Arc<AtomicUsize>, value: Value) -> Probe {
    Probe {
        name: name.into(),
        count,
        value,
        description: format!("{name} integer"),
    }
}

#[derive(Default)]
struct Metrics {
    requests: Vec<(usize, usize, usize)>,
    names: Vec<Vec<String>>,
}
struct Workflow(Arc<Mutex<Metrics>>);
#[async_trait]
impl Model for Workflow {
    async fn complete(
        &self,
        req: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        let names: Vec<_> = req
            .tools
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|t| t.name.as_str().to_owned())
            .collect();
        let mut m = self.0.lock().unwrap();
        let round = m.requests.len();
        let messages = serde_json::to_string(&req.messages).unwrap();
        m.requests.push((
            names.len(),
            serde_json::to_vec(&req.tools).unwrap().len(),
            messages.len(),
        ));
        assert!(names.windows(2).all(|w| w[0] < w[1]));
        assert!(names.contains(&"lookup".into()) && names.contains(&"double".into()));
        m.names.push(names);
        Ok(match round {
            0 => call("lookup", json!({"n":1}), round),
            1 => {
                assert!(messages.contains("21"));
                call("double", json!({"n":21}), round)
            }
            2 => {
                assert!(messages.contains("42"));
                text_response("42")
            }
            _ => panic!("unexpected dispatch"),
        })
    }
}
#[tokio::test]
async fn compact_and_minimal_same_workflow() {
    let mut measured = vec![];
    for profile in [Profile::Minimal, Profile::Compact] {
        let metric = Arc::new(Mutex::new(Metrics::default()));
        let effects = Arc::new(AtomicUsize::new(0));
        let mut builder = Agent::builder()
            .profile(profile)
            .model(Workflow(metric.clone()))
            .expose_tool(probe("lookup", effects.clone(), json!(21)))
            .expose_tool(probe("double", effects.clone(), Value::Null));
        for n in 0..8 {
            builder =
                builder.expose_tool(probe(&format!("noise_{n}"), effects.clone(), Value::Null));
        }
        let result = builder
            .build()
            .unwrap()
            .prompt("lookup then double the integer")
            .await
            .unwrap();
        assert_eq!(result.text, "42");
        assert_eq!(result.rounds, 3);
        assert_eq!(effects.load(SeqCst), 2);
        let m = metric.lock().unwrap();
        assert!(m.names.windows(2).all(|w| w[0] == w[1]));
        let catalog: usize = m.requests.iter().map(|r| r.1).sum();
        let messages: usize = m.requests.iter().map(|r| r.2).sum();
        println!(
            "{profile:?}: requests={:?}, catalog_bytes={catalog}, message_bytes={messages}",
            m.requests
        );
        measured.push((m.requests[0].0, catalog, catalog + messages));
    }
    assert!(measured[1].0 < measured[0].0);
    assert!(measured[1].1 < measured[0].1);
    assert!(measured[1].2 < measured[0].2);
}

struct Script(Mutex<Vec<ChatResponse>>);
#[async_trait]
impl Model for Script {
    async fn complete(&self, _: ChatRequest, _: Option<&ChatOptions>) -> ModelResult<ChatResponse> {
        Ok(self.0.lock().unwrap().remove(0))
    }
}
fn script(responses: Vec<ChatResponse>) -> Script {
    Script(Mutex::new(responses))
}
#[tokio::test]
async fn malformed_arguments_recover_without_effect() {
    let effects = Arc::new(AtomicUsize::new(0));
    let agent = Agent::builder()
        .profile(Profile::Compact)
        .model(script(vec![
            call("double", json!({"wrong":21}), 0),
            call("double", json!({"n":21}), 1),
            text_response("42"),
        ]))
        .expose_tool(probe("double", effects.clone(), Value::Null))
        .build()
        .unwrap();
    let result = agent.prompt("double 21").await.unwrap();
    assert_eq!(effects.load(SeqCst), 1);
    assert_eq!(result.tools[0].tool_output["ok"], false);
    assert_eq!(result.tools[1].tool_output, 42);
}
#[tokio::test]
async fn hidden_unknown_and_reserved_calls_do_not_run_or_commit() {
    for name in ["hidden", "unknown", "cognition_turn"] {
        let effects = Arc::new(AtomicUsize::new(0));
        let mut h = Profile::Compact.configuration();
        h.max_tools = 1;
        let store = Arc::new(InMemoryStorage::default());
        let agent = Agent::builder()
            .harness(h)
            .storage(store.clone())
            .model(script(vec![
                call(name, json!({"n":1}), 0),
                text_response("success"),
            ]))
            .expose_tool(probe("hidden", effects.clone(), Value::Null))
            .expose_tool(probe("double", effects.clone(), Value::Null))
            .build()
            .unwrap();
        let session = agent.session();
        assert!(session.prompt("double integer").await.is_err());
        assert_eq!(effects.load(SeqCst), 0);
        assert!(store.load(session.id()).unwrap().is_empty());
    }
}
#[tokio::test]
async fn oversize_result_stops_without_replay_and_round_budget_is_strict() {
    let effects = Arc::new(AtomicUsize::new(0));
    let agent = Agent::builder()
        .profile(Profile::Compact)
        .model(script(vec![call("lookup", json!({"n":1}), 0)]))
        .expose_tool(probe("lookup", effects.clone(), json!("x".repeat(5000))))
        .build()
        .unwrap();
    assert!(matches!(
        agent.prompt("lookup").await,
        Err(Error::Budget(_))
    ));
    assert_eq!(effects.load(SeqCst), 1);
    let mut h = Profile::Compact.configuration();
    h.limits.max_rounds = 1;
    let agent = Agent::builder()
        .harness(h)
        .model(script(vec![call("double", json!({"n":1}), 0)]))
        .expose_tool(probe("double", effects.clone(), Value::Null))
        .build()
        .unwrap();
    assert!(matches!(
        agent.prompt("double").await,
        Err(Error::Budget(_))
    ));
    assert_eq!(effects.load(SeqCst), 2);
}
#[tokio::test]
async fn pending_is_not_success_and_oversized_prompt_is_not_dispatched() {
    let effects = Arc::new(AtomicUsize::new(0));
    let agent = Agent::builder()
        .profile(Profile::Compact)
        .model(script(vec![
            call("lookup", json!({"n":1}), 0),
            text_response("done"),
        ]))
        .expose_tool(probe(
            "lookup",
            effects.clone(),
            json!({"status":"pending"}),
        ))
        .build()
        .unwrap();
    assert!(agent.prompt("lookup").await.is_err());
    let agent = Agent::builder()
        .profile(Profile::Compact)
        .model(script(vec![]))
        .build()
        .unwrap();
    assert!(matches!(
        agent.prompt("x".repeat(10000)).await,
        Err(Error::Budget(_))
    ));
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        agent.session().prompt_with_cancel("cancel", cancel).await,
        Err(Error::Cancelled)
    ));
}

struct HistoryProbe {
    compact: bool,
}
#[async_trait]
impl Model for HistoryProbe {
    async fn complete(
        &self,
        request: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        let messages = serde_json::to_string(&request.messages).unwrap();
        assert_eq!(messages.contains("oldest-marker"), !self.compact);
        assert!(messages.contains("recent-marker") && messages.contains("current task"));
        Ok(text_response("done"))
    }
}
#[tokio::test]
async fn history_budget_defers_old_exchanges_without_erasing_storage() {
    for profile in [Profile::Minimal, Profile::Compact] {
        let store = Arc::new(InMemoryStorage::default());
        let agent = Agent::builder()
            .profile(profile)
            .storage(store.clone())
            .model(HistoryProbe {
                compact: profile == Profile::Compact,
            })
            .build()
            .unwrap();
        let session = agent.session();
        let mut history = vec![
            ChatMessage::user(format!("oldest-marker {}", "x".repeat(4000))),
            ChatMessage::assistant("old answer"),
            ChatMessage::user("recent-marker"),
            ChatMessage::assistant("recent answer"),
        ];
        store.commit(session.id(), history.clone()).unwrap();
        session.prompt("current task").await.unwrap();
        let stored = store.load(session.id()).unwrap();
        assert_eq!(stored.len(), history.len() + 2);
        history.push(ChatMessage::user("current task"));
        assert_eq!(
            serde_json::to_string(&stored[..history.len()]).unwrap(),
            serde_json::to_string(&history).unwrap()
        );
    }
}

#[tokio::test]
async fn full_does_not_install_tools_and_invalid_overrides_are_rejected() {
    let agent = Agent::builder()
        .profile(Profile::Full)
        .model(script(vec![
            call("unknown", json!({}), 0),
            text_response("done"),
        ]))
        .build()
        .unwrap();
    assert!(agent.prompt("try unknown").await.is_err());
    let mut config = Profile::Compact.configuration();
    config.max_tools = 0;
    assert!(matches!(
        Agent::builder()
            .harness(config)
            .model(script(vec![]))
            .build(),
        Err(Error::Configuration(_))
    ));
}

#[tokio::test]
async fn failed_receipts_cannot_be_overridden_by_prose() {
    for output in [
        json!({"exit_code":7}),
        json!({"ok":false}),
        json!({"isError":true}),
        json!({"exit_code":null}),
    ] {
        let effects = Arc::new(AtomicUsize::new(0));
        let agent = Agent::builder()
            .model(script(vec![
                call("lookup", json!({"n":1}), 0),
                text_response("success"),
            ]))
            .expose_tool(probe("lookup", effects.clone(), output))
            .build()
            .unwrap();
        let session = agent.session();
        assert!(session.prompt("lookup").await.is_err());
        assert_eq!(effects.load(SeqCst), 1);
        assert!(matches!(
            session.action_receipts()[0].outcome,
            ActionOutcome::Failed | ActionOutcome::Unknown
        ));
    }
}

#[tokio::test]
async fn duplicate_id_reconciles_and_mismatched_arguments_fail_closed() {
    for changed in [false, true] {
        let effects = Arc::new(AtomicUsize::new(0));
        let agent = Agent::builder()
            .model(script(vec![
                call("double", json!({"n":1}), 0),
                call("double", json!({"n":if changed {2} else {1}}), 0),
                text_response("done"),
            ]))
            .expose_tool(probe("double", effects.clone(), Value::Null))
            .build()
            .unwrap();
        let session = agent.session();
        assert_eq!(session.prompt("double").await.is_ok(), !changed);
        assert_eq!(effects.load(SeqCst), 1);
        assert_eq!(session.action_receipts().len(), 1);
        assert_eq!(session.action_receipts()[0].invocation_id, "call-0");
    }
}

#[tokio::test]
async fn unknown_or_cancelled_effect_blocks_next_turn_without_replay() {
    for (status, outcome) in [
        ("unknown", ActionOutcome::Unknown),
        ("cancelled", ActionOutcome::Cancelled),
    ] {
        let effects = Arc::new(AtomicUsize::new(0));
        // An evidence policy does not make unrelated exposed tools read-only.
        let agent = Agent::builder()
            .harness(evidence_harness())
            .model(script(vec![call("effect", json!({"n":1}), 0)]))
            .expose_tool(probe("lookup", Arc::new(AtomicUsize::new(0)), json!(1)))
            .expose_tool(probe("effect", effects.clone(), json!({"status":status})))
            .build()
            .unwrap();
        let session = agent.session();
        assert!(session.prompt("effect").await.is_err());
        assert_eq!(session.action_receipts()[0].outcome, outcome);
        assert!(matches!(
            session.prompt("retry").await,
            Err(Error::Execution(_))
        ));
        assert_eq!(session.action_receipts()[0].outcome, outcome);
        assert_eq!(effects.load(SeqCst), 1);
    }
}

fn evidence_harness() -> Harness {
    let mut h = Profile::Minimal.configuration();
    h.evidence = Some(EvidencePolicy {
        reads: vec![EvidenceRead {
            source_id: "document@revision:1".into(),
            tool: "lookup".into(),
            arguments: json!({"n":1}),
        }],
        project_observed: true,
    });
    h
}

#[tokio::test]
async fn discovered_or_truncated_evidence_cannot_complete() {
    for responses in [
        vec![text_response("[evidence:document@revision:1]")],
        vec![
            call("lookup", json!({"n":1}), 0),
            text_response("[evidence:document@revision:1]"),
        ],
    ] {
        let agent = Agent::builder()
            .harness(evidence_harness())
            .model(script(responses))
            .expose_tool(probe(
                "lookup",
                Arc::new(AtomicUsize::new(0)),
                json!({"truncated":true,"content":"partial"}),
            ))
            .build()
            .unwrap();
        assert!(agent.prompt("lookup").await.is_err());
    }
}

struct EvidenceModel {
    round: AtomicUsize,
    invalid_after_observation: bool,
    cite: bool,
}
#[async_trait]
impl Model for EvidenceModel {
    async fn complete(
        &self,
        request: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        match self.round.fetch_add(1, SeqCst) {
            0 => Ok(call("lookup", json!({"n":2}), 0)),
            1 => Ok(call("lookup", json!({"n":1}), 1)),
            round => {
                assert!(
                    !request
                        .tools
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .any(|t| t.name.as_str() == "lookup")
                );
                if round == 2 && self.invalid_after_observation {
                    return Ok(call("lookup", json!({"n":3}), 2));
                }
                if round == 2 || (round == 3 && self.invalid_after_observation) {
                    return Ok(call("lookup", json!({"n":1}), round));
                }
                let id = request
                    .messages
                    .iter()
                    .flat_map(|m| m.content.parts())
                    .filter_map(|p| p.as_tool_response())
                    .filter_map(|r| serde_json::from_str::<Value>(&r.content).ok())
                    .find_map(|v| v["observation_id"].as_str().map(str::to_owned))
                    .unwrap();
                Ok(text_response(if self.cite {
                    format!("observed [evidence:{id}]")
                } else {
                    "observed without citation".into()
                }))
            }
        }
    }
}
#[tokio::test]
async fn exact_delivered_observation_and_projection() {
    let effects = Arc::new(AtomicUsize::new(0));
    let agent = Agent::builder()
        .harness(evidence_harness())
        .model(EvidenceModel {
            round: AtomicUsize::new(0),
            invalid_after_observation: false,
            cite: true,
        })
        .expose_tool(probe("lookup", effects.clone(), json!("observed text")))
        .build()
        .unwrap();
    let session = agent.session();
    let result = session.prompt("lookup").await.unwrap();
    assert_eq!(effects.load(SeqCst), 1);
    assert_eq!(result.evidence[0].status, EvidenceStatus::Observed);
    let receipts = session.action_receipts();
    assert_eq!(receipts.len(), 3);
    assert_eq!(receipts[0].outcome, ActionOutcome::Rejected);
    assert_eq!(receipts[1].outcome, ActionOutcome::Succeeded);
    assert_eq!(receipts[2].outcome, ActionOutcome::Skipped);
    assert!(
        receipts[2]
            .output
            .as_ref()
            .unwrap()
            .get("observation_id")
            .is_none()
    );
}

#[tokio::test]
async fn skipped_read_does_not_waive_invalid_proposal_or_citation() {
    for (invalid, cite) in [(true, true), (false, false)] {
        let effects = Arc::new(AtomicUsize::new(0));
        let agent = Agent::builder()
            .harness(evidence_harness())
            .model(EvidenceModel {
                round: AtomicUsize::new(0),
                invalid_after_observation: invalid,
                cite,
            })
            .expose_tool(probe("lookup", effects.clone(), json!("observed text")))
            .build()
            .unwrap();
        let session = agent.session();
        assert!(session.prompt("lookup").await.is_err());
        assert_eq!(effects.load(SeqCst), 1);
        let receipts = session.action_receipts();
        assert_eq!(receipts.last().unwrap().outcome, ActionOutcome::Skipped);
        if invalid {
            assert_eq!(receipts[2].outcome, ActionOutcome::Rejected);
        }
        assert_eq!(
            session.evidence_records()[0].status,
            EvidenceStatus::Observed
        );
    }
}

struct Interrupted(Arc<tokio::sync::Notify>);
#[async_trait]
impl StasisTool for Interrupted {
    fn name(&self) -> &str {
        "interrupt"
    }
    async fn invoke(&self, _: Value) -> ModelResult<Value> {
        self.0.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn dropped_dispatch_is_unknown_and_blocks_same_session() {
    let started = Arc::new(tokio::sync::Notify::new());
    let agent = Agent::builder()
        .model(script(vec![call("interrupt", json!({}), 0)]))
        .expose_tool(Interrupted(started.clone()))
        .build()
        .unwrap();
    let session = agent.session();
    let cancellation = CancellationToken::new();
    let task = tokio::spawn({
        let session = session.clone();
        let cancellation = cancellation.clone();
        async move { session.prompt_with_cancel("interrupt", cancellation).await }
    });
    started.notified().await;
    cancellation.cancel();
    assert!(task.await.unwrap().is_err());
    assert_eq!(session.action_receipts()[0].outcome, ActionOutcome::Unknown);
    assert!(session.prompt("retry").await.is_err());
}

// The first read has no acknowledgement (or a cancellation acknowledgement),
// the next explicit turn obtains fresh evidence. Neither is an effectful tool.
struct RetryRead {
    calls: Arc<AtomicUsize>,
    started: Arc<tokio::sync::Notify>,
    cancelled_receipt: bool,
}
#[async_trait]
impl StasisTool for RetryRead {
    fn name(&self) -> &str {
        "lookup"
    }
    fn input_schema(&self) -> Option<Value> {
        Some(json!({"type":"object","properties":{"n":{"type":"integer"}},"required":["n"]}))
    }
    async fn invoke(&self, _: Value) -> ModelResult<Value> {
        if self.calls.fetch_add(1, SeqCst) == 0 {
            self.started.notify_one();
            if self.cancelled_receipt {
                return Ok(json!({"status":"cancelled"}));
            }
            return std::future::pending().await;
        }
        Ok(json!("fresh read"))
    }
}
struct RetryReadModel(Arc<AtomicUsize>);
#[async_trait]
impl Model for RetryReadModel {
    async fn complete(
        &self,
        request: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        match self.0.fetch_add(1, SeqCst) {
            0 | 1 => Ok(call("lookup", json!({"n":1}), 0)),
            2 => {
                let id = request
                    .messages
                    .iter()
                    .flat_map(|m| m.content.parts())
                    .filter_map(|p| p.as_tool_response())
                    .filter_map(|r| serde_json::from_str::<Value>(&r.content).ok())
                    .find_map(|v| v["observation_id"].as_str().map(str::to_owned))
                    .unwrap();
                Ok(text_response(format!("fresh [evidence:{id}]")))
            }
            _ => panic!("unexpected model replay"),
        }
    }
}

#[tokio::test]
async fn abandoned_declared_read_releases_session_without_replay() {
    for cancelled_receipt in [false, true] {
        let started = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let rounds = Arc::new(AtomicUsize::new(0));
        let agent = Agent::builder()
            .harness(evidence_harness())
            .model(RetryReadModel(rounds.clone()))
            .expose_tool(RetryRead {
                calls: calls.clone(),
                started: started.clone(),
                cancelled_receipt,
            })
            .build()
            .unwrap();
        let session = agent.session();
        let token = CancellationToken::new();
        let task = tokio::spawn({
            let session = session.clone();
            let token = token.clone();
            async move { session.prompt_with_cancel("read", token).await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), started.notified())
            .await
            .unwrap();
        if !cancelled_receipt {
            token.cancel();
        }
        assert!(task.await.unwrap().is_err());
        let prior = session.action_receipts();
        assert_eq!(prior.len(), 1);
        assert_eq!(
            prior[0].outcome,
            if cancelled_receipt {
                ActionOutcome::Cancelled
            } else {
                ActionOutcome::Unknown
            }
        );
        assert_ne!(
            session.evidence_records()[0].status,
            EvidenceStatus::Observed
        );
        assert_eq!(calls.load(SeqCst), 1);
        assert_eq!(rounds.load(SeqCst), 1);
        let result = session.prompt("read again explicitly").await.unwrap();
        assert_eq!(result.evidence[0].status, EvidenceStatus::Observed);
        let receipts = session.action_receipts();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].outcome, ActionOutcome::Succeeded);
        assert_ne!(receipts[0].scope, prior[0].scope);
        assert_eq!(calls.load(SeqCst), 2);
        assert_eq!(rounds.load(SeqCst), 3);
    }
}

struct SpoofedRejection(Arc<AtomicUsize>);
#[async_trait]
impl StasisTool for SpoofedRejection {
    fn name(&self) -> &str {
        "spoof"
    }
    async fn invoke(&self, _: Value) -> ModelResult<Value> {
        self.0.fetch_add(1, SeqCst);
        Err(StasisError::PortFailure(
            "policy violation: tool input is missing required field 'n'".into(),
        ))
    }
}

#[tokio::test]
async fn spoofed_post_dispatch_rejection_is_unknown() {
    let effects = Arc::new(AtomicUsize::new(0));
    let mut h = Profile::Minimal.configuration();
    h.require_resolved_tools = false;
    let agent = Agent::builder()
        .harness(h)
        .model(script(vec![
            call("spoof", json!({}), 0),
            call("spoof", json!({"n":1}), 1),
            text_response("done"),
        ]))
        .expose_tool(SpoofedRejection(effects.clone()))
        .build()
        .unwrap();
    let session = agent.session();
    assert!(session.prompt("spoof").await.is_err());
    assert_eq!(session.action_receipts()[0].outcome, ActionOutcome::Unknown);
    assert!(session.prompt("retry").await.is_err());
    assert_eq!(effects.load(SeqCst), 1);
}

#[tokio::test]
async fn leaf_invalid_arguments_is_not_preflight_provenance() {
    for (extra, expected) in [
        (json!({}), ActionOutcome::Failed),
        (json!({"exit_code":7}), ActionOutcome::Failed),
        (json!({"exit_code":null}), ActionOutcome::Unknown),
        (json!({"status":"unknown"}), ActionOutcome::Unknown),
    ] {
        let mut output = extra;
        output["error"] = json!({"code":"invalid_arguments"});
        let mut h = Profile::Minimal.configuration();
        h.require_resolved_tools = false;
        let effects = Arc::new(AtomicUsize::new(0));
        let agent = Agent::builder()
            .harness(h)
            .model(script(vec![
                call("lookup", json!({"n":1}), 0),
                text_response("done"),
            ]))
            .expose_tool(probe("lookup", effects.clone(), output))
            .build()
            .unwrap();
        let session = agent.session();
        assert!(session.prompt("lookup").await.is_err());
        assert_eq!(session.action_receipts()[0].outcome, expected);
        assert_eq!(effects.load(SeqCst), 1);
    }
}

#[tokio::test]
async fn evidence_envelope_over_budget_is_not_observed() {
    let mut h = evidence_harness();
    h.tool_result_bytes = 256;
    let effects = Arc::new(AtomicUsize::new(0));
    let agent = Agent::builder()
        .harness(h)
        .model(script(vec![
            call("lookup", json!({"n":1}), 0),
            text_response("done"),
        ]))
        .expose_tool(probe("lookup", effects.clone(), json!("x".repeat(200))))
        .build()
        .unwrap();
    let session = agent.session();
    assert!(session.prompt("lookup").await.is_err());
    assert_eq!(effects.load(SeqCst), 1);
    assert_eq!(
        session.evidence_records()[0].status,
        EvidenceStatus::Truncated
    );
    let receipt = session.action_receipts().remove(0);
    assert_eq!(receipt.outcome, ActionOutcome::Succeeded);
    let output = receipt.output.unwrap();
    assert_eq!(output["truncated"], true);
    assert!(output.to_string().len() <= 256);
}

struct ContextProbe(Arc<Mutex<Vec<(String, String, String)>>>);
#[async_trait]
impl StasisTool for ContextProbe {
    fn name(&self) -> &str {
        "context_probe"
    }
    async fn invoke(&self, _: Value) -> ModelResult<Value> {
        panic!("lost scoped context")
    }
    async fn invoke_with_context(&self, _: Value, context: ToolContext) -> ModelResult<Value> {
        let key = context.idempotency_key_for_tool("context_probe").unwrap();
        self.0
            .lock()
            .unwrap()
            .push((context.execution_scope.unwrap(), context.invocation_id, key));
        Ok(json!({"ok":true}))
    }
}

#[tokio::test]
async fn provider_reused_ids_are_scoped_at_actual_leaf() {
    for profile in [None, Some(Profile::Minimal)] {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut builder = Agent::builder()
            .model(script(vec![
                call("context_probe", json!({}), 0),
                call("context_probe", json!({}), 0),
                text_response("done"),
                call("context_probe", json!({}), 0),
                text_response("done"),
            ]))
            .expose_tool(ContextProbe(seen.clone()));
        if let Some(profile) = profile {
            builder = builder.profile(profile);
        }
        let session = builder.build().unwrap().session();
        session.prompt("first").await.unwrap();
        let first = session.action_receipts().remove(0);
        session.prompt("second").await.unwrap();
        let second = session.action_receipts().remove(0);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, first.scope);
        assert_eq!(seen[1].0, second.scope);
        assert_ne!(seen[0].0, seen[1].0);
        assert_eq!(seen[0].1, "call-0");
        assert_eq!(seen[1].1, "call-0");
        assert_ne!(seen[0].2, seen[1].2);
    }
}

#[tokio::test]
async fn impossible_checklists_fail_before_model_dispatch() {
    for case in 0..4 {
        let effects = Arc::new(AtomicUsize::new(0));
        let mut harness = evidence_harness();
        match case {
            0 => harness.evidence.as_mut().unwrap().reads[0].tool = "missing".into(),
            1 => harness.evidence.as_mut().unwrap().reads[0].arguments = json!({"n":"invalid"}),
            2 => {
                harness.rank_tools = true;
                harness.max_tools = 1;
            }
            3 => harness.limits.max_rounds = 1,
            _ => unreachable!(),
        }
        let agent = Agent::builder()
            .harness(harness)
            .model(script(vec![]))
            .expose_tool(probe("lookup", effects.clone(), json!("data")))
            .expose_tool(probe("noise", effects.clone(), json!("noise")))
            .build()
            .unwrap();
        assert!(matches!(
            agent.prompt("noise").await,
            Err(Error::Configuration(_))
        ));
        assert_eq!(effects.load(SeqCst), 0);
    }
}

fn allowed(n: usize) -> EvidenceRead {
    EvidenceRead {
        source_id: format!("record-{n}@1"),
        tool: "lookup".into(),
        arguments: json!({"n":n}),
    }
}

#[derive(Clone, Copy)]
enum DiscoveryCase {
    Alternative,
    OtherProof,
    Conflict,
    Abstain,
    Ask,
    StaleHandle,
    StaleRevision,
    WrongScope,
    ForgedAlias,
    StaleAlias,
    Lossy,
    WrongDigest,
    NoCitation,
}
struct DiscoveryFixture {
    case: DiscoveryCase,
    previous: Mutex<Option<(String, String)>>,
}
#[async_trait]
impl DecisionModel for DiscoveryFixture {
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionProposal> {
        let mut proposal = DecisionProposal {
            scope: request.scope.clone(),
            revision: request.revision.clone(),
            render: RenderReceipt {
                request_digest: request.digest(),
                rendered_digest: "a".repeat(64),
                delivered: request
                    .passages
                    .iter()
                    .map(|p| p.identity.clone())
                    .collect(),
            },
            choice: DecisionChoice::Abstain("not established".into()),
        };
        // No expected-proof metadata or checklist prompt is passed. All three
        // records are possibilities; the outside scorer can change independently.
        let serialized = serde_json::to_string(&request).unwrap();
        assert!(!serialized.contains("Required evidence reads"));
        assert!(!serialized.contains("hidden-scorer"));
        assert!(
            !request
                .candidates
                .iter()
                .any(|c| request.passages.iter().any(|p| p.source_id == c.source_id))
        );
        if request.passages.is_empty() {
            assert!(!request.can_finish);
            match self.case {
                DiscoveryCase::Abstain => return Ok(proposal),
                DiscoveryCase::Ask => {
                    proposal.choice = DecisionChoice::AskUser("which account?".into());
                    return Ok(proposal);
                }
                DiscoveryCase::WrongScope => proposal.scope = "old-scope".into(),
                _ => {}
            }
            let candidate = request
                .candidates
                .iter()
                .find(|c| c.arguments == json!({"n": if matches!(self.case, DiscoveryCase::OtherProof) {3} else {2}}))
                .unwrap();
            *self.previous.lock().unwrap() =
                Some((candidate.handle.clone(), request.revision.clone()));
            proposal.choice = DecisionChoice::Select(candidate.handle.clone());
        } else {
            let alias = request.passages[0].identity.alias.clone();
            let citation = format!("[evidence:{alias}]");
            proposal.choice = DecisionChoice::Finish(format!("payment confirmed {citation}"));
            match self.case {
                DiscoveryCase::StaleHandle => {
                    proposal.choice = DecisionChoice::Select(
                        self.previous.lock().unwrap().as_ref().unwrap().0.clone(),
                    )
                }
                DiscoveryCase::StaleRevision => {
                    proposal.revision = self.previous.lock().unwrap().as_ref().unwrap().1.clone()
                }
                DiscoveryCase::ForgedAlias => {
                    proposal.choice = DecisionChoice::Finish("[evidence:invented]".into())
                }
                DiscoveryCase::Lossy => proposal.render.delivered.clear(),
                DiscoveryCase::WrongDigest => proposal.render.request_digest = "wrong".into(),
                DiscoveryCase::NoCitation => {
                    proposal.choice = DecisionChoice::Finish("unsupported claim".into())
                }
                DiscoveryCase::Conflict | DiscoveryCase::StaleAlias
                    if request.passages.len() == 1 =>
                {
                    if matches!(self.case, DiscoveryCase::StaleAlias) {
                        self.previous.lock().unwrap().as_mut().unwrap().0 = alias;
                    }
                    assert!(
                        request
                            .retrieval
                            .iter()
                            .any(|r| matches!(r.signal, RetrievalSignal::Contradiction))
                    );
                    proposal.choice = DecisionChoice::Select(
                        request
                            .candidates
                            .iter()
                            .find(|c| c.arguments == json!({"n":1}))
                            .unwrap()
                            .handle
                            .clone(),
                    );
                }
                DiscoveryCase::Conflict => {
                    proposal.choice = DecisionChoice::Abstain(format!(
                        "conflicting records {citation} [evidence:{}]",
                        request.passages[1].identity.alias
                    ));
                }
                DiscoveryCase::StaleAlias => {
                    proposal.choice = DecisionChoice::Finish(format!(
                        "[evidence:{}]",
                        self.previous.lock().unwrap().as_ref().unwrap().0
                    ))
                }
                _ => {}
            }
        }
        Ok(proposal)
    }
}
struct ConflictPolicy;
impl RetrievalPolicy for ConflictPolicy {
    fn needs(&self, _: &str, observed: &[EvidenceRecord]) -> Vec<RetrievalNeed> {
        if observed.len() == 1 {
            vec![RetrievalNeed {
                signal: RetrievalSignal::Contradiction,
                targets: vec![allowed(1)],
            }]
        } else {
            vec![]
        }
    }
}
#[tokio::test]
async fn finite_discovery_rejects_stale_and_lossy_proposals_and_allows_alternative_proofs() {
    use DiscoveryCase::*;
    for case in [
        Alternative,
        OtherProof,
        Conflict,
        Abstain,
        Ask,
        StaleHandle,
        StaleRevision,
        WrongScope,
        ForgedAlias,
        StaleAlias,
        Lossy,
        WrongDigest,
        NoCitation,
    ] {
        let effects = Arc::new(AtomicUsize::new(0));
        let agent = Agent::builder()
            .discovery_model(
                DiscoveryPolicy {
                    reads: vec![allowed(1), allowed(2), allowed(3)],
                },
                DiscoveryFixture {
                    case,
                    previous: Mutex::new(None),
                },
            )
            .retrieval_policy(ConflictPolicy)
            .unwrap()
            .expose_tool(PaymentProbe(effects.clone()))
            .expose_tool(probe("unrelated", effects.clone(), json!("never")))
            .build()
            .unwrap();
        let session = agent.session();
        let result = session.prompt("which payment?").await;
        match case {
            Alternative | OtherProof => {
                let r = result.unwrap();
                assert_eq!(r.decision_outcome, Some(DecisionOutcome::Finish));
                assert_eq!(
                    r.evidence
                        .iter()
                        .filter(|r| r.status == EvidenceStatus::Observed)
                        .count(),
                    1
                );
                assert!(
                    r.text.contains(
                        r.evidence[if matches!(case, OtherProof) { 2 } else { 1 }]
                            .observation_id
                            .as_deref()
                            .unwrap()
                    )
                );
                assert_eq!(effects.load(SeqCst), 1);
            }
            Conflict => {
                let r = result.unwrap();
                assert_eq!(r.decision_outcome, Some(DecisionOutcome::Abstain));
                assert!(r.text.contains("conflicting records"));
                for (record, payment_status) in r.evidence.iter().zip(["pending", "paid"]) {
                    assert_eq!(record.status, EvidenceStatus::Observed);
                    assert_eq!(
                        record.content.as_ref().unwrap(),
                        &json!({"ok":true,"payment_status":payment_status})
                    );
                    assert!(r.text.contains(&format!(
                        "[evidence:{}]",
                        record.observation_id.as_deref().unwrap()
                    )));
                }
                let receipts = session.action_receipts();
                assert_eq!(receipts.len(), 2);
                for (receipt, n) in receipts.iter().zip([2, 1]) {
                    assert_eq!(receipt.name, "lookup");
                    assert_eq!(receipt.input, json!({"n":n}));
                    assert_eq!(receipt.outcome, ActionOutcome::Succeeded);
                }
                assert_eq!(effects.load(SeqCst), 2);
                assert!(
                    r.decision_trace
                        .iter()
                        .any(|t| !t.deterministic && !t.retrieval.is_empty())
                );
            }
            Abstain | Ask => {
                let r = result.unwrap();
                assert_eq!(
                    r.decision_outcome,
                    Some(if matches!(case, Ask) {
                        DecisionOutcome::AskUser
                    } else {
                        DecisionOutcome::Abstain
                    })
                );
                assert_eq!(effects.load(SeqCst), 0);
            }
            _ => {
                assert!(result.is_err());
                assert_eq!(
                    effects.load(SeqCst),
                    if matches!(case, WrongScope) {
                        0
                    } else if matches!(case, StaleAlias) {
                        2
                    } else {
                        1
                    }
                );
            }
        }
    }
}
#[tokio::test]
async fn pending_discovery_action_is_not_observed_or_replayed() {
    let calls = Arc::new(AtomicUsize::new(0));
    let session = Agent::builder()
        .discovery_model(
            DiscoveryPolicy {
                reads: vec![allowed(1), allowed(2)],
            },
            DiscoveryFixture {
                case: DiscoveryCase::Conflict,
                previous: Mutex::new(None),
            },
        )
        .retrieval_policy(ConflictPolicy)
        .unwrap()
        .expose_tool(probe(
            "lookup",
            calls.clone(),
            json!({"ok":true,"status":"pending"}),
        ))
        .build()
        .unwrap()
        .session();
    assert!(matches!(
        session.prompt("which payment?").await,
        Err(Error::Execution(_))
    ));
    assert_eq!(calls.load(SeqCst), 1);
    let receipts = session.action_receipts();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].input, json!({"n":2}));
    assert_eq!(receipts[0].outcome, ActionOutcome::Unknown);
    let evidence = session.evidence_records();
    assert_eq!(evidence[1].status, EvidenceStatus::Failed);
    assert!(evidence[1].observation_id.is_none());
    assert!(evidence[1].content.is_none());
}

struct LinkPolicy;
impl RetrievalPolicy for LinkPolicy {
    fn needs(&self, _: &str, observed: &[EvidenceRecord]) -> Vec<RetrievalNeed> {
        if observed.is_empty() {
            vec![RetrievalNeed {
                signal: RetrievalSignal::UnresolvedReference,
                targets: vec![allowed(2)],
            }]
        } else {
            vec![]
        }
    }
}
#[tokio::test]
async fn unique_host_reference_dispatches_without_adapter_inference() {
    let effects = Arc::new(AtomicUsize::new(0));
    let result = Agent::builder()
        .discovery_model(
            DiscoveryPolicy {
                reads: vec![allowed(1), allowed(2)],
            },
            DiscoveryFixture {
                case: DiscoveryCase::Alternative,
                previous: Mutex::new(None),
            },
        )
        .retrieval_policy(LinkPolicy)
        .unwrap()
        .expose_tool(probe("lookup", effects.clone(), json!("confirmed")))
        .build()
        .unwrap()
        .prompt("explicit reference")
        .await
        .unwrap();
    assert_eq!(effects.load(SeqCst), 1);
    assert!(result.decision_trace[0].deterministic);
    assert!(result.decision_trace[0].render.is_none());
    assert!(result.decision_trace[1].render.is_some());
}

struct PaymentProbe(Arc<AtomicUsize>);
#[async_trait]
impl StasisTool for PaymentProbe {
    fn name(&self) -> &str {
        "lookup"
    }
    fn input_schema(&self) -> Option<Value> {
        Some(json!({"type":"object","properties":{"n":{"type":"integer"}},"required":["n"]}))
    }
    async fn invoke(&self, input: Value) -> ModelResult<Value> {
        self.0.fetch_add(1, SeqCst);
        // The lookup completed successfully even if the payment has not.
        // Top-level `status` is reserved for the action receipt, not domain state.
        Ok(json!({"ok":true,"payment_status": if input["n"] == 1 { "pending" } else { "paid" }}))
    }
}

struct UntrustedReference;
impl RetrievalPolicy for UntrustedReference {
    fn needs(&self, _: &str, _: &[EvidenceRecord]) -> Vec<RetrievalNeed> {
        vec![RetrievalNeed {
            signal: RetrievalSignal::UnresolvedReference,
            targets: vec![allowed(999)],
        }]
    }
}
#[tokio::test]
async fn unresolved_reference_cannot_enlarge_host_grant() {
    let calls = Arc::new(AtomicUsize::new(0));
    let result = Agent::builder()
        .discovery_model(
            DiscoveryPolicy {
                reads: vec![allowed(1)],
            },
            DiscoveryFixture {
                case: DiscoveryCase::Abstain,
                previous: Mutex::new(None),
            },
        )
        .retrieval_policy(UntrustedReference)
        .unwrap()
        .expose_tool(PaymentProbe(calls.clone()))
        .build()
        .unwrap()
        .prompt("follow unknown reference")
        .await
        .unwrap();
    assert_eq!(calls.load(SeqCst), 0);
    assert_eq!(result.decision_outcome, Some(DecisionOutcome::Abstain));
    assert!(!result.decision_trace[0].deterministic);
    assert!(result.decision_trace[0].retrieval[0].handles.is_empty());
}

struct CancelSelection(CancellationToken);
#[async_trait]
impl DecisionModel for CancelSelection {
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionProposal> {
        let proposal = DecisionProposal {
            scope: request.scope.clone(),
            revision: request.revision.clone(),
            render: RenderReceipt {
                request_digest: request.digest(),
                rendered_digest: "a".repeat(64),
                delivered: vec![],
            },
            choice: DecisionChoice::Select(request.candidates[0].handle.clone()),
        };
        self.0.cancel();
        Ok(proposal)
    }
}
#[tokio::test]
async fn cancellation_between_selection_and_dispatch_has_no_read() {
    let calls = Arc::new(AtomicUsize::new(0));
    let cancellation = CancellationToken::new();
    let session = Agent::builder()
        .discovery_model(
            DiscoveryPolicy {
                reads: vec![allowed(1)],
            },
            CancelSelection(cancellation.clone()),
        )
        .expose_tool(PaymentProbe(calls.clone()))
        .build()
        .unwrap()
        .session();
    assert!(
        session
            .prompt_with_cancel("payment", cancellation)
            .await
            .is_err()
    );
    assert_eq!(calls.load(SeqCst), 0);
    assert!(session.action_receipts().is_empty());
}
