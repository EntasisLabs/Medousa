//! Scoped adapter from Grapheme to the registry that actually serves an agent.
//! The script supplies only the tool name and its ordinary JSON input, never
//! a principal, session, registry, or approval override.

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, ensure};
use grapheme_runtime::host::HostCallError;
use grapheme_sdk::GraphemeEngine;
use medousa_runtime::{
    TurnExecutionBoundary, active_turn_execution_boundary, await_turn_boundary,
    tool_loop::{active_tool_registry, tool_output_from_invoke},
    with_turn_execution_boundary,
};
use serde_json::{Value, json};
use stasis::application::orchestration::tool_registry::ToolRegistry;
use tokio::runtime::Handle;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::credential_lifecycle::CredentialLifecycle;
use crate::request_principal::RequestPrincipal;

pub(crate) const DISCOVER: &str = "tools";
pub(crate) const INVOKE: &str = "invoke";
pub(crate) const ASK_BOT: &str = "ask_bot";
pub(crate) const CONTEXT: &str = "context";

static CREDENTIAL_LIFECYCLE: OnceLock<CredentialLifecycle> = OnceLock::new();

pub(crate) fn install_credential_lifecycle(lifecycle: CredentialLifecycle) {
    let _ = CREDENTIAL_LIFECYCLE.set(lifecycle);
}

fn interactive_lease(
    principal: &RequestPrincipal,
) -> Result<impl Fn() -> Result<()> + Send + Sync + use<>> {
    let lifecycle = CREDENTIAL_LIFECYCLE
        .get()
        .cloned()
        .context("credential lifecycle unavailable")?;
    let lease = lifecycle
        .lease(principal)
        .context("live credential required")?;
    Ok(move || {
        ensure!(
            !lifecycle.is_revoked(lease.credential_id(), lease.generation()),
            "revoked"
        );
        Ok(())
    })
}

pub(crate) fn required_capabilities(source: &str) -> Result<Vec<String>> {
    crate::grapheme_medousa_bridge::MedousaWorkflowEngine::new()
        .validate_source(source)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok(GraphemeEngine::builder()
        .build()
        .compile_artifact(source)?
        .required_capabilities)
}

pub(crate) fn allowed_capabilities(
    source: &str,
    allowed_modules: &[String],
) -> Result<Vec<String>> {
    let ops = required_capabilities(source)?;
    for op in &ops {
        let module = op.split('.').next().unwrap_or_default();
        ensure!(
            module == "call"
                || allowed_modules.is_empty()
                || allowed_modules
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(module)),
            "Grapheme module outside workshop allowlist: {module}"
        );
    }
    Ok(ops)
}

pub(crate) fn uses(source: &str) -> Result<bool> {
    if !source.contains("medousa") {
        return Ok(false);
    }
    Ok(required_capabilities(source)?
        .iter()
        .any(|cap| matches!(cap.as_str(), "medousa.tools" | "medousa.invoke")))
}

pub(crate) async fn interactive_scope(
    source: &str,
) -> stasis::prelude::Result<(Option<Scope>, Option<DropGuard>)> {
    async {
        if !uses(source)? {
            return Ok((None, None));
        }
        let (scope, lease) = Scope::interactive(source).await?;
        Ok::<_, anyhow::Error>((Some(scope), Some(lease)))
    }
    .await
    .map_err(|error| stasis::prelude::StasisError::PortFailure(error.to_string()))
}

pub(crate) fn event_turn(
    id: &str,
    owner: &str,
    principal: crate::request_principal::RequestPrincipal,
) -> Result<Arc<crate::agent_runtime::execution_context::TurnExecutionContext>> {
    // Event subscriptions do not own a chat, UI, or isolated checkout. Never
    // manufacture bindings from event data or from the tool's arguments.
    let turn = crate::agent_runtime::execution_context::TurnExecutionContext::from_scope(
        id,
        principal,
        CancellationToken::new(),
        Some(std::time::Instant::now() + std::time::Duration::from_secs(180)),
        crate::turn_scope::TurnContinuationScope {
            turn_correlation_id: id.into(),
            session_id: id.into(),
            identity_user_id: Some(owner.into()),
            original_prompt: String::new(),
            delivery_target: None,
            provider: String::new(),
            model: String::new(),
            response_depth_mode: "auto".into(),
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: false,
            browser_driver_id: None,
            selected_worlds: vec![],
            channel_surface: None,
        },
    )?;
    Ok(Arc::new(turn))
}

pub(crate) struct Scope {
    registry: Arc<dyn ToolRegistry>,
    boundary: Arc<TurnExecutionBoundary>,
    sink: Option<Arc<dyn medousa_engine::ToolSinkPort + Send + Sync>>,
    runtime: Handle,
    live: CancellationToken,
    check: Arc<dyn Fn() -> Result<()> + Send + Sync>,
    approved_calls: Option<Vec<ToolCall>>,
    coder_root: Option<std::path::PathBuf>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ToolCall {
    pub tool: String,
    pub input: Value,
}

impl Scope {
    pub(crate) async fn interactive(source: &str) -> Result<(Self, DropGuard)> {
        let registry = active_tool_registry().context("no active agent tool registry")?;
        let boundary = active_turn_execution_boundary().context("no active agent turn")?;
        let turn = crate::agent_runtime::execution_context::active_turn_execution_context()
            .context("an admitted agent turn is required")?;
        let live = turn.cancellation().child_token();
        let guard = live.clone().drop_guard();
        let source = source.to_owned();
        let lifecycle = turn
            .principal()
            .credential_id()
            .is_some()
            .then(|| interactive_lease(turn.principal()))
            .transpose()?;
        let check = Arc::new(move || {
            if let Some(check) = &lifecycle {
                check()?;
            }
            crate::grapheme_workshop::enforce_grapheme_allowlist(&source)
                .map_err(anyhow::Error::msg)
        });
        Ok((
            Self {
                registry,
                boundary,
                runtime: Handle::current(),
                sink: medousa_engine::active_tool_sink().await,
                live,
                check,
                approved_calls: None,
                coder_root: crate::coding_tools::admitted_coder_tool_root(),
            },
            guard,
        ))
    }

    pub(crate) fn event(
        registry: Arc<dyn ToolRegistry>,
        turn: Arc<crate::agent_runtime::execution_context::TurnExecutionContext>,
        runtime: Handle,
        check: Arc<dyn Fn() -> Result<()> + Send + Sync>,
        approved_calls: Vec<ToolCall>,
    ) -> Self {
        let live = turn.cancellation().clone();
        let boundary = Arc::new(
            TurnExecutionBoundary::new(live.clone(), turn.deadline()).with_host_context(turn),
        );
        Self {
            registry,
            boundary,
            sink: None,
            runtime,
            live,
            check,
            approved_calls: Some(approved_calls),
            coder_root: None,
        }
    }

    fn dispatch(&self, op: &str, args: &Value) -> Result<Value> {
        ensure!(
            !self.live.is_cancelled(),
            "Grapheme caller is no longer active"
        );
        (self.check)()?;
        let operation = async {
            let tools = self.registry.list_tools().await?;
            match op {
                DISCOVER => {
                    let query = args
                        .get("query")
                        .map(|query| query.as_str().context("query must be a string"))
                        .transpose()?
                        .unwrap_or("");
                    let rows: Vec<_> = tools.into_iter().filter(|tool| {
                        let name = tool.name.as_str();
                        name.contains(query) && self.approved_calls.as_ref()
                            .is_none_or(|calls| calls.iter().any(|call| call.tool == name))
                    }).map(|tool| json!({"name": tool.name.as_str(),
                        "description": tool.description, "schema": tool.schema, "strict": tool.strict})).collect();
                    Ok(json!({"tools": rows}))
                }
                INVOKE => {
                    let mut args = args.as_object().context("expected tool arguments")?.clone();
                    // The VM includes the prior pipeline state in host calls.
                    args.remove("__input");
                    let call: ToolCall = serde_json::from_value(Value::Object(args))?;
                    ensure!(call.input.is_object(), "tool input must be an object");
                    // The legacy MCP confirmation boolean is not an approval receipt.
                    ensure!(
                        !(call.tool == "cognition_mcp_invoke"
                            || (call.tool == "cognition_capability"
                                && call.input["action"] == "mcp.invoke"))
                            || (call.input["approval_granted"] != true
                                && call.input["turn_token"].is_null()),
                        "Grapheme cannot supply MCP operator approval or a turn token"
                    );
                    ensure!(
                        tools.iter().any(|tool| tool.name.as_str() == call.tool),
                        "agent tool is not available: {}",
                        call.tool
                    );
                    ensure!(
                        self.approved_calls
                            .as_ref()
                            .is_none_or(|calls| calls.contains(&call)),
                        "tool call is not approved for this event subscription"
                    );
                    // Keep canonical tool failures recoverable, just as they are for direct calls.
                    Ok(tool_output_from_invoke(
                        self.registry.invoke_tool(&call.tool, call.input).await,
                    ))
                }
                _ => anyhow::bail!("unknown agent tool operation"),
            }
        };
        let invoke =
            with_turn_execution_boundary(self.boundary.clone(), await_turn_boundary(operation));
        self.runtime.block_on(async {
            let call = async {
                match &self.sink {
                    Some(sink) => medousa_engine::with_active_tool_sink(sink.clone(), invoke).await,
                    None => invoke.await,
                }
            };
            tokio::select! {
                biased;
                () = self.live.cancelled() => anyhow::bail!("Grapheme caller is no longer active"),
                result = async {
                    if let Some(root) = &self.coder_root {
                        crate::coding_tools::with_coder_tool_root(root.clone(), call).await
                    } else {
                        call.await
                    }
                } => result?,
            }
        })
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

pub(crate) fn with_scope<T>(scope: Option<Scope>, execute: impl FnOnce() -> T) -> T {
    struct Reset(Option<Scope>);
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.with(|active| active.replace(self.0.take()));
        }
    }
    let _reset = Reset(ACTIVE.with(|active| active.replace(scope)));
    execute()
}

pub(crate) fn dispatch(op: &str, args: &Value) -> Result<Value, HostCallError> {
    ACTIVE.with(|active| {
        let active = active.borrow();
        let scope = active.as_ref().ok_or_else(|| {
            HostCallError::Fatal("no admitted agent tool scope for this Grapheme run".into())
        })?;
        scope
            .dispatch(op, args)
            .map_err(|error| HostCallError::Fatal(error.to_string()))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::request_principal::{PrincipalKind, RequestPrincipal};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) struct Probe(pub AtomicUsize);

    #[async_trait::async_trait]
    impl ToolRegistry for Probe {
        async fn list_tools(&self) -> stasis::prelude::Result<Vec<genai::chat::Tool>> {
            Ok(vec![
                genai::chat::Tool::new("probe").with_schema(json!({"type":"object"})),
            ])
        }

        async fn invoke_tool(&self, _: &str, input: Value) -> stasis::prelude::Result<Value> {
            let turn = crate::agent_runtime::execution_context::active_turn_execution_context()
                .expect("the tool must inherit the admitted caller");
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(
                json!({"input":input,"worker":turn.principal().kind() == PrincipalKind::Worker,"owner":turn.principal().profile_id()}),
            )
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn interactive_dispatch_uses_one_run_token_and_canonical_registry() {
        use stasis::application::runtime::{
            grapheme_job_handler::GraphemeJobHandler, in_memory_runtime::InMemoryRuntime,
        };
        use stasis::prelude::RuntimeComposition;
        let runtime = InMemoryRuntime::new();
        runtime
            .register_handler(GraphemeJobHandler::new(
                crate::grapheme_medousa_bridge::medousa_workflow_engine(),
            ))
            .unwrap();
        let runtime = Arc::new(RuntimeComposition::InMemory(runtime));
        let tools = Arc::new(Probe(AtomicUsize::new(0)));
        let turn = event_turn(
            "test-turn",
            "test-owner",
            RequestPrincipal::continuation("test-owner"),
        )
        .unwrap();
        let run = |source: &'static str| {
            crate::agent_runtime::execution_context::with_turn_execution_context(
                turn.clone(),
                medousa_runtime::tool_loop::with_tool_registry(
                    tools.clone(),
                    crate::grapheme_runtime::run_grapheme_via_runtime(
                        &runtime,
                        source,
                        "test-turn",
                    ),
                ),
            )
        };
        let discovery = run(r#"query Tools { medousa.tools(query: "probe") }"#)
            .await
            .unwrap();
        assert!(discovery.to_string().contains("probe"), "{discovery}");
        let source = r#"query Probe { medousa.invoke(tool: "probe", input: {action: "test"}) }"#;
        assert!(
            crate::grapheme_runtime::run_grapheme_via_runtime(&runtime, source, "unbound")
                .await
                .is_err()
        );
        let result = run(source).await.unwrap();
        assert!(result.to_string().contains("test-owner"), "{result}");
        assert_eq!(tools.0.load(Ordering::SeqCst), 1);
        let denied = run(r#"query Probe { medousa.invoke(tool: "hidden", input: {}) }"#).await;
        assert!(denied.is_err() || !denied.unwrap().to_string().contains("test-owner"));
        assert_eq!(tools.0.load(Ordering::SeqCst), 1);
    }
    #[test]
    fn interactive_vault_read_and_digest_fenced_code_write() {
        use sha2::{Digest, Sha256};
        use stasis::application::{
            orchestration::tool_registry::InMemoryToolRegistry,
            runtime::{
                grapheme_job_handler::GraphemeJobHandler, in_memory_runtime::InMemoryRuntime,
            },
        };
        use stasis::prelude::RuntimeComposition;
        let runtime = InMemoryRuntime::new();
        runtime
            .register_handler(GraphemeJobHandler::new(
                crate::grapheme_medousa_bridge::medousa_workflow_engine(),
            ))
            .unwrap();
        let runtime = Arc::new(RuntimeComposition::InMemory(runtime));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("fixture.rs"), "// before").unwrap();
        let mut registry = InMemoryToolRegistry::default();
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        crate::store_tools::register_store_tools(
            &mut registry,
            tx,
            Default::default(),
            "test".into(),
        )
        .unwrap();
        let registry = Arc::new(registry);
        let owner = event_turn(
            "test-tools",
            "test-owner",
            RequestPrincipal::continuation("test-owner"),
        )
        .unwrap();
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .unwrap();
        let run = |source: &str| {
            tokio
                .block_on(
                    crate::agent_runtime::execution_context::with_turn_execution_context(
                        owner.clone(),
                        medousa_runtime::tool_loop::with_tool_registry(
                            registry.clone(),
                            crate::coding_tools::with_coder_tool_root(
                                root.clone(),
                                crate::grapheme_runtime::run_grapheme_via_runtime(
                                    &runtime,
                                    source,
                                    "test-tools",
                                ),
                            ),
                        ),
                    ),
                )
                .unwrap()
        };
        // The unqualified vault read uses a process-wide projection, not just
        // the thread-local root. Use the shared vault fixture to isolate and
        // reconcile that projection, with dispatch on the fixture's thread.
        crate::vault::service::with_temp_vault(|| {
            let vault_root = crate::vault::roots::active_vault_root();
            std::fs::write(vault_root.join("Fixture.md"), "Grapheme fixture contents").unwrap();
            crate::vault::store::vault_store()
                .refresh_from_disk()
                .unwrap();
            let (scope, _lease) = tokio
                .block_on(
                    crate::agent_runtime::execution_context::with_turn_execution_context(
                        owner.clone(),
                        medousa_runtime::tool_loop::with_tool_registry(
                            registry.clone(),
                            Scope::interactive(
                                r#"query Read { medousa.invoke(tool: "cognition_store_read", input: {action: "vault.read", path: "Fixture.md", intent: "Read fixture"}) }"#,
                            ),
                        ),
                    ),
                )
                .unwrap();
            let read = json!({"tool":"cognition_store_read","input":{"action":"vault.read","path":"Fixture.md","intent":"Read fixture"}});
            let result = scope.dispatch(INVOKE, &read).unwrap();
            assert_eq!(result["content"], "Grapheme fixture contents", "{result}");
        });
        let root_json = serde_json::to_string(&root).unwrap();
        let digest = format!("sha256:{:x}", Sha256::digest(b"// before"));
        let source = format!(
            r#"query Write {{ medousa.invoke(tool: "cognition_store_write", input: {{action: "code.write", path: "fixture.rs", root: {root_json}, expected_sha256: "{digest}", content: "// after", intent: "Edit fixture"}}) }}"#
        );
        let result = run(&source);
        assert_eq!(
            std::fs::read_to_string(root.join("fixture.rs")).unwrap(),
            "// after",
            "{result}"
        );
        let stale = run(&source.replace("// after", "// stale write"));
        assert!(
            stale.to_string().contains("changed since it was read"),
            "{stale}"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("fixture.rs")).unwrap(),
            "// after",
            "{stale}"
        );
    }
}
