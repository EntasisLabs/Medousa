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
