use medousa_agent::*;
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::sync::Notify;

#[derive(Default)]
struct Hooks {
    events: Mutex<Vec<String>>,
    reject: AtomicUsize,
    finished: Notify,
}
impl Hooks {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
    fn record(&self, s: impl Into<String>) {
        self.events.lock().unwrap().push(s.into());
    }
}
impl Lifecycle for Hooks {
    fn started(&self, _: &str, _: &str) -> Result<()> {
        self.record("start");
        if self.reject.load(SeqCst) == 1 {
            return Err(Error::Hook("start".into()));
        }
        Ok(())
    }
    fn before_commit(&self, _: &str, _: &TurnResult) -> Result<()> {
        self.record("before_commit");
        if self.reject.load(SeqCst) == 2 {
            return Err(Error::Hook("commit".into()));
        }
        Ok(())
    }
    fn finished(&self, _: &str, result: &Result<TurnResult>) {
        self.record(match result {
            Ok(_) => "ok".into(),
            Err(e) => format!("{e:?}"),
        });
        self.finished.notify_one();
    }
}

#[derive(Default)]
struct Store {
    inner: InMemoryStorage,
    loads: AtomicUsize,
    commits: AtomicUsize,
    fail: AtomicUsize,
}
impl SessionStorage for Store {
    fn load(&self, id: &str) -> Result<Vec<ChatMessage>> {
        self.loads.fetch_add(1, SeqCst);
        if self.fail.load(SeqCst) == 1 {
            return Err(Error::Storage("load".into()));
        }
        self.inner.load(id)
    }
    fn commit(&self, id: &str, history: Vec<ChatMessage>) -> Result<()> {
        self.commits.fetch_add(1, SeqCst);
        if self.fail.load(SeqCst) == 2 {
            return Err(Error::Storage("commit".into()));
        }
        self.inner.commit(id, history)
    }
}
impl Store {
    fn history(&self, s: &Session) -> String {
        serde_json::to_string(&self.inner.load(s.id()).unwrap()).unwrap()
    }
}

struct Script(Arc<AtomicUsize>);
#[async_trait]
impl Model for Script {
    async fn complete(
        &self,
        req: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        self.0.fetch_add(1, SeqCst);
        let messages = serde_json::to_string(&req.messages).unwrap();
        let mut r = text_response("done");
        if messages.contains("run pending tool") {
            r.content = MessageContent::from_tool_calls(vec![
                ToolCall {
                    call_id: "first".into(),
                    fn_name: "pending".into(),
                    fn_arguments: json!(1),
                    thought_signatures: None,
                },
                ToolCall {
                    call_id: "second".into(),
                    fn_name: "later".into(),
                    fn_arguments: json!(2),
                    thought_signatures: None,
                },
            ]);
        }
        Ok(r)
    }
}
struct DropGuard(Arc<AtomicUsize>);
impl Drop for DropGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
    }
}
#[derive(Clone, Copy)]
enum Stop {
    Cancel,
    Deadline,
    Drop,
}

async fn interrupt_tool(stop: Stop) {
    let calls = Arc::new(AtomicUsize::new(0));
    let later = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let effects = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Notify::new());
    let store = Arc::new(Store::default());
    let hooks = Arc::new(Hooks::default());
    let a = Agent::builder()
        .model(Script(calls.clone()))
        .storage(store.clone())
        .lifecycle(hooks.clone())
        .limits(Limits {
            deadline: Duration::from_secs(1),
            ..Default::default()
        })
        .expose_tool(tools::FunctionTool::new(
            "pending",
            "perform an effect then wait forever",
            {
                let entered = entered.clone();
                let dropped = dropped.clone();
                let effects = effects.clone();
                move |_: i32| {
                    let entered = entered.clone();
                    let dropped = dropped.clone();
                    let effects = effects.clone();
                    async move {
                        let _guard = DropGuard(dropped);
                        effects.fetch_add(1, SeqCst);
                        entered.notify_one();
                        std::future::pending::<ModelResult<i32>>().await
                    }
                }
            },
        ))
        .expose_tool(tools::FunctionTool::new("later", "must not run", {
            let later = later.clone();
            move |n: i32| {
                let later = later.clone();
                async move {
                    later.fetch_add(1, SeqCst);
                    Ok::<_, StasisError>(n)
                }
            }
        }))
        .build()
        .unwrap();
    let s = a.session();
    s.prompt("seed").await.unwrap();
    let baseline = store.history(&s);
    assert_eq!(hooks.take(), ["start", "before_commit", "ok"]);
    hooks.finished.notified().await; // consume seed notification
    let expected = match stop {
        Stop::Deadline => "Deadline",
        _ => "Cancelled",
    };
    let mut stream = s.stream("run pending tool");
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .unwrap();
    assert_eq!(dropped.load(SeqCst), 0);
    assert!(matches!(s.prompt("busy").await, Err(Error::Busy)));
    match stop {
        Stop::Drop => {
            drop(stream);
            tokio::time::timeout(Duration::from_secs(3), hooks.finished.notified())
                .await
                .unwrap();
        }
        _ => {
            if matches!(stop, Stop::Cancel) {
                stream.cancel();
            }
            tokio::time::timeout(Duration::from_secs(3), async {
                let mut terminal = 0;
                while let Some(event) = stream.next().await {
                    match event {
                        Event::Terminal(Err(e)) => {
                            assert_eq!(format!("{e:?}"), expected);
                            terminal += 1;
                        }
                        Event::ToolStarted { name, .. } => assert_eq!(name, "pending"),
                        Event::ModelCompleted { .. } => {}
                        other => panic!("unexpected event {other:?}"),
                    }
                }
                assert_eq!(terminal, 1);
            })
            .await
            .unwrap();
        }
    }
    assert_eq!(dropped.load(SeqCst), 1);
    assert_eq!(calls.load(SeqCst), 2); // seed and interrupted turn only
    assert_eq!(later.load(SeqCst), 0);
    assert_eq!(store.commits.load(SeqCst), 1);
    assert_eq!(store.history(&s), baseline);
    assert_eq!(hooks.take(), ["start", expected]);
    let receipts = s.action_receipts();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].name, "pending");
    assert_eq!(receipts[0].input, json!(1));
    assert_eq!(receipts[0].outcome, ActionOutcome::Unknown);
    assert!(receipts[0].output.is_none());
    assert_eq!(effects.load(SeqCst), 1);
    for prompt in ["reuse", "run pending tool"] {
        assert!(matches!(s.prompt(prompt).await, Err(Error::Execution(_))));
        let retained = s.action_receipts();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].scope, receipts[0].scope);
        assert_eq!(retained[0].invocation_id, receipts[0].invocation_id);
        assert_eq!(retained[0].outcome, ActionOutcome::Unknown);
        assert!(retained[0].output.is_none());
    }
    assert_eq!(effects.load(SeqCst), 1);
    assert_eq!(later.load(SeqCst), 0);
    assert_eq!(calls.load(SeqCst), 2);
    assert_eq!(store.commits.load(SeqCst), 1);
    assert_eq!(store.history(&s), baseline);
    assert!(hooks.take().is_empty());
}
#[tokio::test]
async fn cancel_running_tool() {
    interrupt_tool(Stop::Cancel).await;
}
#[tokio::test]
async fn deadline_running_tool() {
    interrupt_tool(Stop::Deadline).await;
}
#[tokio::test]
async fn drop_stream_during_tool() {
    interrupt_tool(Stop::Drop).await;
}

#[tokio::test]
async fn known_cancellation_before_dispatch_releases_session() {
    let calls = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(Store::default());
    let agent = Agent::builder()
        .model(Script(calls.clone()))
        .storage(store.clone())
        .build()
        .unwrap();
    let session = agent.session();
    let token = CancellationToken::new();
    token.cancel();
    assert!(matches!(
        session.prompt_with_cancel("run pending tool", token).await,
        Err(Error::Cancelled)
    ));
    assert!(session.action_receipts().is_empty());
    assert_eq!(calls.load(SeqCst), 0);
    assert_eq!(store.commits.load(SeqCst), 0);
    assert_eq!(session.prompt("reuse").await.unwrap().text, "done");
    assert_eq!(calls.load(SeqCst), 1);
    assert_eq!(store.commits.load(SeqCst), 1);
}

#[tokio::test]
async fn storage_and_hook_failures_preserve_history() {
    let calls = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(Store::default());
    let hooks = Arc::new(Hooks::default());
    let a = Agent::builder()
        .model(Script(calls.clone()))
        .storage(store.clone())
        .lifecycle(hooks.clone())
        .build()
        .unwrap();
    let s = a.session();
    s.prompt("seed").await.unwrap();
    let baseline = store.history(&s);
    assert_eq!(hooks.take(), ["start", "before_commit", "ok"]);
    for (store_fail, hook_fail, expected, model_count, load_count, commit_count) in [
        (0, 1, "Hook(\"start\")", 1, 1, 1),
        (1, 0, "Storage(\"load\")", 1, 2, 1),
        (0, 2, "Hook(\"commit\")", 2, 3, 1),
        (2, 0, "Storage(\"commit\")", 3, 4, 2),
    ] {
        store.fail.store(store_fail, SeqCst);
        hooks.reject.store(hook_fail, SeqCst);
        let err = s.prompt("must not persist").await.unwrap_err();
        assert_eq!(format!("{err:?}"), expected);
        let events = if hook_fail == 2 || store_fail == 2 {
            vec!["start", "before_commit", expected]
        } else {
            vec!["start", expected]
        };
        assert_eq!(hooks.take(), events);
        assert_eq!(store.history(&s), baseline);
        assert_eq!(calls.load(SeqCst), model_count);
        assert_eq!(store.loads.load(SeqCst), load_count);
        assert_eq!(store.commits.load(SeqCst), commit_count);
    }
    store.fail.store(0, SeqCst);
    hooks.reject.store(0, SeqCst);
    s.prompt("reuse").await.unwrap();
    assert_eq!(hooks.take(), ["start", "before_commit", "ok"]);
    assert_eq!(store.inner.load(s.id()).unwrap().len(), 4);
    assert!(!store.history(&s).contains("must not persist"));
}

#[tokio::test]
async fn overflow_stops_before_tool_dispatch_and_releases_session() {
    let calls = Arc::new(AtomicUsize::new(0));
    let tools = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(Store::default());
    let hooks = Arc::new(Hooks::default());
    let a = Agent::builder()
        .model(Script(calls.clone()))
        .storage(store.clone())
        .lifecycle(hooks.clone())
        .limits(Limits {
            stream_capacity: 1,
            ..Default::default()
        })
        .expose_tool(tools::FunctionTool::new("pending", "must not run", {
            let tools = tools.clone();
            move |n: i32| {
                let tools = tools.clone();
                async move {
                    tools.fetch_add(1, SeqCst);
                    Ok::<_, StasisError>(n)
                }
            }
        }))
        .build()
        .unwrap();
    let s = a.session();
    let mut stream = s.stream("run pending tool");
    // Wait for producer settlement without draining the one-slot queue.
    tokio::time::timeout(Duration::from_secs(3), hooks.finished.notified())
        .await
        .unwrap();
    assert!(matches!(
        stream.next().await,
        Some(Event::ModelCompleted { .. })
    ));
    assert!(matches!(
        stream.next().await,
        Some(Event::Terminal(Err(Error::Overflow)))
    ));
    assert!(stream.next().await.is_none());
    assert_eq!(calls.load(SeqCst), 1);
    assert_eq!(tools.load(SeqCst), 0);
    assert!(s.action_receipts().is_empty());
    assert_eq!(store.commits.load(SeqCst), 0);
    assert_eq!(hooks.take(), ["start", "Overflow"]);
    assert_eq!(s.prompt("reuse").await.unwrap().text, "done");
    assert_eq!(store.commits.load(SeqCst), 1);
}

#[tokio::test]
async fn dropping_direct_prompt_reports_cancellation_once_without_commit() {
    struct Pending(Arc<Notify>);
    #[async_trait]
    impl Model for Pending {
        async fn complete(
            &self,
            _: ChatRequest,
            _: Option<&ChatOptions>,
        ) -> ModelResult<ChatResponse> {
            self.0.notify_one();
            std::future::pending().await
        }
    }
    let entered = Arc::new(Notify::new());
    let hooks = Arc::new(Hooks::default());
    let store = Arc::new(Store::default());
    let agent = Agent::builder()
        .model(Pending(entered.clone()))
        .lifecycle(hooks.clone())
        .storage(store.clone())
        .build()
        .unwrap();
    let session = agent.session();
    let mut prompt = Box::pin(session.prompt("pending"));
    tokio::select! {
        _ = &mut prompt => panic!("unexpected completion"),
        _ = entered.notified() => (),
    }
    drop(prompt);
    assert_eq!(hooks.take(), ["start", "Cancelled"]);
    assert_eq!(store.commits.load(SeqCst), 0);
}
