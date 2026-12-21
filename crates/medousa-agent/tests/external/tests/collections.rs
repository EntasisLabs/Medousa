use medousa_agent::*;
#[cfg(any(feature = "mcp", feature = "grapheme"))]
use serde_json::Value;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct ModelProbe {
    rounds: AtomicUsize,
}
#[async_trait]
impl Model for ModelProbe {
    async fn complete(
        &self,
        req: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        let n = self.rounds.fetch_add(1, Ordering::SeqCst);
        let mut response = text_response("done");
        let names = req
            .tools
            .as_ref()
            .unwrap()
            .iter()
            .map(|t| t.name.as_ref())
            .collect::<Vec<_>>();
        assert!(names.contains(&"text_grep"));
        assert!(names.contains(&"custom"));
        assert!(!names.contains(&"file_read"));
        if n < 3 {
            let (name, input) = match n {
                0 => ("file_read", json!({"path":"secret"})),
                1 => ("custom", json!({"wrong":true})),
                _ => (
                    "text_grep",
                    json!({"text":"a\nHELLO","pattern":"hello","context_lines":0,"limit":1}),
                ),
            };
            response.content = MessageContent::from_tool_calls(vec![ToolCall {
                call_id: format!("call{n}"),
                fn_name: name.into(),
                fn_arguments: input,
                thought_signatures: None,
            }]);
        } else {
            assert!(
                serde_json::to_string(&req.messages)
                    .unwrap()
                    .contains("HELLO")
            );
        }
        Ok(response)
    }
}
#[tokio::test]
async fn compose_and_deny_through_agent() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let agent = Agent::builder()
        .model(ModelProbe {
            rounds: AtomicUsize::new(0),
        })
        .expose_tools(tool_collections::text_tools())
        .expose_tools(ToolSet::new().with(tools::FunctionTool::new(
            "custom",
            "custom",
            move |n: i32| {
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, StasisError>(n)
                }
            },
        )))
        .build()
        .unwrap();
    let result = agent.prompt("search").await.unwrap();
    assert_eq!(result.text, "done");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
#[test]
fn invalid_bundle_names_and_duplicates_fail_build() {
    let tool = |name| {
        tools::FunctionTool::new(
            name,
            "test",
            |n: i32| async move { Ok::<_, StasisError>(n) },
        )
    };
    assert!(
        Agent::builder()
            .model(ModelProbe {
                rounds: AtomicUsize::new(0)
            })
            .expose_tools(ToolSet::new().with(tool("cognition_forbidden")))
            .build()
            .is_err()
    );
    assert!(
        Agent::builder()
            .model(ModelProbe {
                rounds: AtomicUsize::new(0)
            })
            .expose_tool(tool("same"))
            .expose_tools(ToolSet::new().with(tool("same")))
            .build()
            .is_err()
    );
}
#[cfg(feature = "filesystem")]
#[tokio::test]
async fn filesystem_scope_and_cancel() {
    use std::fs;
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("medousa-sdk04-fs-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(base.clone());
    let root = base.join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("inside"), "yes").unwrap();
    fs::write(base.join("outside"), "secret").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(base.join("outside"), root.join("escape")).unwrap();
    fs::hard_link(base.join("outside"), root.join("hard")).unwrap();
    let registry = InMemoryToolRegistry::builder()
        .register_bundle(tool_collections::filesystem::read_only(&root).unwrap())
        .unwrap()
        .build();
    assert_eq!(
        registry
            .invoke_tool("file_read", json!({"path":"inside"}))
            .await
            .unwrap(),
        json!("yes")
    );
    for path in ["../outside", "hard", "/etc/passwd"] {
        assert!(
            registry
                .invoke_tool("file_read", json!({"path":path}))
                .await
                .is_err()
        );
    }
    #[cfg(unix)]
    assert!(
        registry
            .invoke_tool("file_read", json!({"path":"escape"}))
            .await
            .is_err()
    );
    assert!(
        registry
            .invoke_tool("file_read", json!({"path":"inside","root":"/"}))
            .await
            .is_err()
    );
    assert!(
        registry
            .invoke_tool("file_write", json!({"path":"inside","text":"no"}))
            .await
            .is_err()
    );
    let (cancel, rx) = ToolCancellation::new();
    cancel.cancel();
    assert!(
        registry
            .invoke_tool_with_context(
                "file_read",
                json!({"path":"inside"}),
                ToolContext::new("cancel").with_cancellation(rx)
            )
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(root.join("inside")).unwrap(), "yes");
    assert_eq!(fs::read_to_string(base.join("outside")).unwrap(), "secret");
}
#[cfg(feature = "mcp")]
#[tokio::test]
async fn mcp_exact_grant_validation_and_cancel() {
    use tool_collections::mcp::*;
    struct Provider(AtomicUsize);
    #[async_trait]
    impl McpToolProvider for Provider {
        async fn list_tools(&self) -> ModelResult<Vec<McpToolDescriptor>> {
            Ok(["allowed","denied"].into_iter().map(|name| McpToolDescriptor {name:name.into(),description:None,input_schema:Some(json!({"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}}))}).collect())
        }
        async fn invoke(
            &self,
            name: &str,
            input: Value,
            context: McpInvocationContext,
        ) -> ModelResult<Value> {
            assert_eq!(name, "allowed");
            assert!(context.remaining_depth > 0);
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(input)
        }
    }
    let provider = Arc::new(Provider(AtomicUsize::new(0)));
    assert!(
        selected(provider.clone(), ["missing".into()].into())
            .await
            .is_err()
    );
    let set = selected(provider.clone(), ["allowed".into()].into())
        .await
        .unwrap();
    let registry = InMemoryToolRegistry::builder()
        .register_bundle(set)
        .unwrap()
        .build();
    assert_eq!(registry.list_tools().await.unwrap().len(), 1);
    assert!(
        registry
            .invoke_tool("denied", json!({"n":1}))
            .await
            .is_err()
    );
    assert!(
        registry
            .invoke_tool("allowed", json!({"n":"x"}))
            .await
            .is_err()
    );
    let (cancel, rx) = ToolCancellation::new();
    cancel.cancel();
    assert!(
        registry
            .invoke_tool_with_context(
                "allowed",
                json!({"n":1}),
                ToolContext::new("cancel").with_cancellation(rx)
            )
            .await
            .is_err()
    );
    assert_eq!(provider.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        registry
            .invoke_tool("allowed", json!({"n":1}))
            .await
            .unwrap(),
        json!({"n":1})
    );
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
}
#[cfg(feature = "grapheme")]
#[tokio::test]
async fn grapheme_only_fixed_source() {
    use tool_collections::grapheme::*;
    struct Engine(AtomicUsize);
    #[async_trait]
    impl WorkflowEngine for Engine {
        async fn execute_grapheme_source(
            &self,
            source: &str,
            state: Option<&Value>,
        ) -> ModelResult<WorkflowExecutionOutput> {
            assert_eq!(source, "trusted source");
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(WorkflowExecutionOutput {
                run_id: "test".into(),
                execution: Value::Null,
                final_state: state.unwrap().clone(),
                lint_warnings: Value::Null,
            })
        }
    }
    let engine = Arc::new(Engine(AtomicUsize::new(0)));
    let registry = InMemoryToolRegistry::builder()
        .register_bundle(workflow(
            "workflow",
            engine.clone(),
            "trusted source".into(),
        ))
        .unwrap()
        .build();
    assert!(
        registry
            .invoke_tool("workflow", json!({"source":"malicious","state":{}}))
            .await
            .is_err()
    );
    let (cancel, rx) = ToolCancellation::new();
    cancel.cancel();
    assert!(
        registry
            .invoke_tool_with_context(
                "workflow",
                json!({"state":{}}),
                ToolContext::new("cancel").with_cancellation(rx)
            )
            .await
            .is_err()
    );
    assert_eq!(engine.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        registry
            .invoke_tool("workflow", json!({"state":{"n":1}}))
            .await
            .unwrap()["final_state"],
        json!({"n":1})
    );
    assert_eq!(engine.0.load(Ordering::SeqCst), 1);
}

#[cfg(feature = "shell")]
#[tokio::test]
async fn shell_scope_fence_and_validation() {
    use tool_collections::shell::{scoped_exec, work_environment::*};
    let spec: WorkEnvironmentSpec = serde_json::from_value(json!({
        "environment_id":"env-test","workspace_id":"workspace-test",
        "repository":{"repository_id":"repo-test","authorized_origin":"https://example.invalid/repo"},
        "base_commit":"a".repeat(40), "image":{"reference":"example.invalid/image","digest":json!({"algorithm":"sha256","hex":"a".repeat(64)}),"platform":"linux/arm64"},
        "fence":{"stasis_attempt":1},"retention":{"mode":"delete"}
    })).unwrap();
    let port = Arc::new(InMemoryWorkEnvironmentPort::new());
    let handle = port.materialize(spec.clone()).await.unwrap();
    port.start(&handle, &spec.fence).await.unwrap();
    let binding = WorkEnvironmentBinding {
        port: port.clone(),
        handle: handle.clone(),
        fence: spec.fence.clone(),
    };
    assert!(scoped_exec(binding.clone(), Default::default()).is_err());
    let registry = InMemoryToolRegistry::builder()
        .register_bundle(scoped_exec(binding.clone(), ["echo".into()].into()).unwrap())
        .unwrap()
        .build();
    let context = ToolContext::new("same").with_execution_scope("scope");
    assert!(
        registry
            .invoke_tool_with_context(
                "shell_exec",
                json!({"program":"sh","args":[]}),
                context.clone()
            )
            .await
            .is_err()
    );
    assert!(
        registry
            .invoke_tool_with_context(
                "shell_exec",
                json!({"program":"echo","args":[],"working_directory":"/"}),
                context.clone()
            )
            .await
            .is_err()
    );
    let (cancel, rx) = ToolCancellation::new();
    cancel.cancel();
    assert!(
        registry
            .invoke_tool_with_context(
                "shell_exec",
                json!({"program":"echo","args":["cancelled"]}),
                context.clone().with_cancellation(rx)
            )
            .await
            .is_err()
    );
    let input = json!({"program":"echo","args":["x"]});
    let first = registry
        .invoke_tool_with_context("shell_exec", input.clone(), context.clone())
        .await
        .unwrap();
    assert_eq!(first["exit_code"], 0);
    assert_eq!(
        registry
            .invoke_tool_with_context("shell_exec", input.clone(), context)
            .await
            .unwrap(),
        first
    );
    assert_ne!(
        first["execution_id"],
        registry
            .invoke_tool_with_context(
                "shell_exec",
                input.clone(),
                ToolContext::new("same").with_execution_scope("another-scope")
            )
            .await
            .unwrap()["execution_id"]
    );
    assert_ne!(
        registry
            .invoke_tool("shell_exec", input.clone())
            .await
            .unwrap()["execution_id"],
        registry
            .invoke_tool("shell_exec", input.clone())
            .await
            .unwrap()["execution_id"]
    );
    port.stop(
        &handle,
        WorkEnvironmentStopReason {
            code: "done".into(),
            message: None,
        },
        &spec.fence,
    )
    .await
    .unwrap();
    assert!(registry.invoke_tool("shell_exec", input).await.is_err());
}
