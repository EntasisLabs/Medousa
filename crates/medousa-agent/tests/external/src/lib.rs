#[cfg(test)]
mod tests {
    use medousa_agent::*;
    use serde_json::json;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    struct Local;
    #[async_trait]
    impl Model for Local {
        async fn complete(
            &self,
            req: ChatRequest,
            _: Option<&ChatOptions>,
        ) -> ModelResult<ChatResponse> {
            let text = serde_json::to_string(&req.messages).unwrap();
            Ok(text_response(if text.contains("remember blue") {
                "blue"
            } else {
                "Hello"
            }))
        }
    }
    #[tokio::test]
    async fn prompt_and_sessions() {
        let a = Agent::builder().model(Local).build().unwrap();
        assert_eq!(a.prompt("Hello").await.unwrap().text, "Hello");
        let s = a.session();
        s.prompt("remember blue").await.unwrap();
        assert_eq!(s.prompt("what color?").await.unwrap().text, "blue");
        assert_eq!(
            a.session().prompt("what color?").await.unwrap().text,
            "Hello"
        );
    }
    struct Calls(AtomicUsize);
    #[async_trait]
    impl Model for Calls {
        async fn complete(
            &self,
            req: ChatRequest,
            _: Option<&ChatOptions>,
        ) -> ModelResult<ChatResponse> {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            let mut r = text_response("done");
            if n < 2 {
                r.content = MessageContent::from_tool_calls(vec![ToolCall {
                    call_id: format!("call{n}"),
                    fn_name: if n == 0 { "denied" } else { "double" }.into(),
                    fn_arguments: json!(3),
                    thought_signatures: None,
                }]);
            } else {
                assert!(serde_json::to_string(&req.messages).unwrap().contains("6"));
            }
            Ok(r)
        }
    }
    #[tokio::test]
    async fn tool_stream() {
        let a = Agent::builder()
            .model(Calls(AtomicUsize::new(0)))
            .expose_tool(tools::FunctionTool::new(
                "double",
                "double integer",
                |n: i32| async move { Ok::<_, StasisError>(n * 2) },
            ))
            .build()
            .unwrap();
        let mut s = a.session().stream("calculate");
        let mut order = vec![];
        while let Some(event) = s.next().await {
            match event {
                Event::ModelCompleted { .. } => order.push("model"),
                Event::ToolStarted { .. } => order.push("start"),
                Event::ToolFinished { .. } => order.push("finish"),
                Event::Content(_) => order.push("content"),
                Event::Terminal(r) => {
                    let r = r.unwrap();
                    assert_eq!(r.text, "done");
                    assert_eq!(r.tools.len(), 2);
                    assert_eq!(r.tools[1].tool_output, json!(6));
                    order.push("terminal");
                }
                _ => {}
            }
        }
        assert_eq!(
            order,
            [
                "model", "start", "finish", "model", "start", "finish", "content", "model",
                "terminal"
            ]
        );
    }
    struct Pending(Arc<AtomicUsize>);
    #[async_trait]
    impl Model for Pending {
        async fn complete(
            &self,
            _: ChatRequest,
            _: Option<&ChatOptions>,
        ) -> ModelResult<ChatResponse> {
            self.0.fetch_add(1, Ordering::SeqCst);
            std::future::pending().await
        }
    }
    #[tokio::test]
    async fn cancellation_busy_deadline_drop() {
        let count = Arc::new(AtomicUsize::new(0));
        let a = Agent::builder()
            .model(Pending(count.clone()))
            .limits(Limits {
                deadline: Duration::from_millis(150),
                ..Default::default()
            })
            .build()
            .unwrap();
        let session = a.session();
        let mut stream = session.stream("wait");
        while count.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        assert!(matches!(session.prompt("overlap").await, Err(Error::Busy)));
        stream.cancel();
        assert!(matches!(
            stream.next().await,
            Some(Event::Terminal(Err(Error::Cancelled)))
        ));
        assert!(matches!(
            session.prompt("timeout").await,
            Err(Error::Deadline)
        ));
        let stream = session.stream("drop");
        while count.load(Ordering::SeqCst) < 3 {
            tokio::task::yield_now().await;
        }
        drop(stream);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert!(matches!(
            session.prompt("released").await,
            Err(Error::Deadline)
        ));
    }
    #[tokio::test]
    async fn token_and_round_limits() {
        let a = Agent::builder()
            .model(Local)
            .limits(Limits {
                total_tokens: 1,
                ..Default::default()
            })
            .build()
            .unwrap();
        assert!(matches!(a.prompt("hi").await, Err(Error::Budget(_))));
        let a = Agent::builder()
            .model(Calls(AtomicUsize::new(0)))
            .limits(Limits {
                max_rounds: 1,
                ..Default::default()
            })
            .build()
            .unwrap();
        assert!(matches!(a.prompt("hi").await, Err(Error::Budget(_))));
    }
    #[tokio::test]
    async fn overflow_and_hook_failure() {
        let a = Agent::builder()
            .model(Local)
            .limits(Limits {
                stream_capacity: 1,
                ..Default::default()
            })
            .build()
            .unwrap();
        let mut stream = a.session().stream("hello");
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(matches!(stream.next().await, Some(Event::Content(_))));
        assert!(matches!(
            stream.next().await,
            Some(Event::Terminal(Err(Error::Overflow)))
        ));
        struct Reject;
        impl Lifecycle for Reject {
            fn before_commit(&self, _: &str, _: &TurnResult) -> Result<()> {
                Err(Error::Hook("reject".into()))
            }
        }
        let storage = Arc::new(InMemoryStorage::default());
        let a = Agent::builder()
            .model(Local)
            .storage(storage.clone())
            .lifecycle(Arc::new(Reject))
            .build()
            .unwrap();
        let s = a.session();
        assert!(matches!(
            s.prompt("remember blue").await,
            Err(Error::Hook(_))
        ));
        assert!(storage.load(s.id()).unwrap().is_empty());
    }
}

#[cfg(test)]
mod live_stream {
    use medousa_agent::*;
    struct Streaming;
    #[async_trait]
    impl Model for Streaming {
        async fn complete(
            &self,
            _: ChatRequest,
            _: Option<&ChatOptions>,
        ) -> ModelResult<ChatResponse> {
            Ok(text_response("hello"))
        }
        async fn complete_stream(
            &self,
            _: ChatRequest,
            opts: Option<&ChatOptions>,
            tx: Option<&tokio::sync::mpsc::Sender<StreamDelta>>,
        ) -> ModelResult<ChatResponse> {
            assert_eq!(opts.unwrap().max_tokens, Some(1024));
            if let Some(tx) = tx {
                tx.send(StreamDelta::Content("hel".into())).await.unwrap();
                tx.send(StreamDelta::Content("lo".into())).await.unwrap();
            }
            Ok(text_response("hello"))
        }
    }
    #[tokio::test]
    async fn deltas_before_model_and_terminal() {
        let a = Agent::builder().model(Streaming).build().unwrap();
        let mut stream = a.session().stream("hi");
        let mut text = String::new();
        while let Some(e) = stream.next().await {
            match e {
                Event::Content(s) => text.push_str(&s),
                Event::ModelCompleted { .. } => {
                    assert_eq!(text, "hello");
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(matches!(stream.next().await, Some(Event::Terminal(Ok(_)))));
        assert!(stream.next().await.is_none());
    }
}

#[cfg(test)]
mod adversarial;
