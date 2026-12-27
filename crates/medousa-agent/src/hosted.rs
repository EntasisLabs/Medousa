//! Host-admitted execution. This adapter never opens a session, allocates IDs,
//! loads a store or settles a turn. The host prepares history (including binary
//! parts), supplies its existing runtime ports and owns lifecycle and writes.

use crate::{prepared::*, *};
pub use medousa_runtime::turn_context::{StickyContextFuture, ToolRoundContextProvider};
use serde_json::Value;
use std::{
    collections::HashSet,
    future::Future,
    sync::{Arc, Mutex},
    time::Instant,
};

/// Already admitted canonical identity. The opaque execution scope is supplied
/// by the host, not derived from user text or an SDK-generated UUID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedTurn {
    pub session_id: String,
    pub turn_id: String,
    pub stream_turn_id: u64,
    pub execution_scope: String,
}

/// A live host grant projection. `None` names means no additional name filter
/// on the host's authorized catalog; `Some(empty)` means no tools. No grant
/// at all (the outer Option returned by the host) denies everything.
#[derive(Clone)]
pub struct ToolGrant {
    pub generation: String,
    pub expires_at: Instant,
    pub names: Option<HashSet<String>>,
}
impl ToolGrant {
    fn permits(&self, name: &str) -> bool {
        Instant::now() < self.expires_at
            && self.names.as_ref().is_none_or(|names| names.contains(name))
    }
}

/// Host-owned live registry projection and dispatch. `dispatch` MUST atomically
/// fence the supplied generation against revocation/expiry and authorize the
/// exact name, schema, arguments and invocation identity at leaf admission.
/// Catalogs must contain host-dispatched custom functions; provider-managed
/// built-in tools are excluded. A listing is never an admission receipt. The host reconciles invocation IDs
/// within the logical execution scope and owns effects, not this adapter.
#[async_trait]
pub trait HostTools: Send + Sync {
    async fn grant(&self, turn: &AdmittedTurn) -> ModelResult<Option<ToolGrant>>;
    async fn catalog(&self, turn: &AdmittedTurn) -> ModelResult<Vec<Tool>>;
    async fn dispatch(
        &self,
        turn: &AdmittedTurn,
        grant: &ToolGrant,
        tool: &Tool,
        input: Value,
        context: ToolContext,
    ) -> ModelResult<Value>;
}

struct Projection {
    turn: Arc<AdmittedTurn>,
    host: Arc<dyn HostTools>,
    advertised: Mutex<Option<(String, Vec<Tool>)>>,
    selected: Option<String>,
}
fn denied() -> StasisError {
    StasisError::PortFailure(
        medousa_runtime::tool_loop::TOOL_AUTHORITY_DENIED_BEFORE_DISPATCH.into(),
    )
}
#[async_trait]
impl ToolRegistry for Projection {
    async fn list_tools(&self) -> ModelResult<Vec<Tool>> {
        *self.advertised.lock().unwrap() = None;
        let Some(grant) = self.host.grant(&self.turn).await? else {
            return Ok(vec![]);
        };
        let mut tools = self.host.catalog(&self.turn).await?;
        tools.retain(|tool| {
            matches!(tool.name, genai::chat::ToolName::Custom(_))
                && grant.permits(tool.name.as_str())
                && self
                    .selected
                    .as_ref()
                    .is_none_or(|name| name == tool.name.as_str())
        });
        // Reject ambiguous provider aliases instead of guessing which tool was meant.
        let mut names = HashSet::new();
        if tools.iter().any(|tool| !names.insert(tool.name.as_str())) {
            return Err(denied());
        }
        *self.advertised.lock().unwrap() = Some((grant.generation, tools.clone()));
        Ok(tools)
    }
    async fn invoke_tool(&self, _: &str, _: Value) -> ModelResult<Value> {
        Err(denied())
    }
    async fn invoke_tool_with_context(
        &self,
        name: &str,
        input: Value,
        context: ToolContext,
    ) -> ModelResult<Value> {
        context.check_cancelled()?;
        if context.execution_scope.as_deref() != Some(self.turn.execution_scope.as_str())
            || context.invocation_id.is_empty()
        {
            return Err(denied());
        }
        let (generation, advertised) =
            self.advertised.lock().unwrap().clone().ok_or_else(denied)?;
        let tool = advertised
            .iter()
            .find(|tool| tool.name.as_str() == name)
            .ok_or_else(denied)?;
        let grant = self.host.grant(&self.turn).await?.ok_or_else(denied)?;
        if grant.generation != generation || !grant.permits(name) {
            return Err(denied());
        }
        let current = self.host.catalog(&self.turn).await?;
        let mut matches = current
            .iter()
            .filter(|candidate| candidate.name.as_str() == name);
        let exact = matches.next().ok_or_else(denied)?;
        if matches.next().is_some()
            || serde_json::to_value(exact).map_err(|_| denied())?
                != serde_json::to_value(tool).map_err(|_| denied())?
            || !grant.permits(name)
        {
            return Err(denied());
        }
        context.check_cancelled()?;
        // Once leaf admission is attempted an error is not proof of rejection.
        // Preserve uncertainty rather than giving the model a retryable failure.
        let dispatch = self.host.dispatch(&self.turn, &grant, tool, input, context);
        match medousa_runtime::tool_loop::with_tool_validation(name, dispatch).await {
            Ok(receipt) => Ok(receipt),
            Err(error) => Ok(
                serde_json::json!({"ok": false, "status": "outcome_unknown", "error": error.to_string()}),
            ),
        }
    }
}

/// An inference-only projection, not a memory write or a tool grant. The host
/// owns provenance and redaction of included data. Empty is distinct from omission
/// and temporary unavailability.
#[derive(Debug, Clone)]
pub enum ContextProjection {
    Omitted,
    Unavailable,
    Included(String),
}

/// Optional read-only context/memory source. Calls are awaited in order, before
/// catalog projection and inference, using the same admitted identity on every
/// attempt. Errors stop the attempt; explicit unavailability is model-visible.
#[async_trait]
pub trait HostContext: Send + Sync {
    async fn context(&self, turn: &AdmittedTurn) -> ModelResult<ContextProjection>;
    async fn memory(&self, turn: &AdmittedTurn) -> ModelResult<ContextProjection>;
}

struct RoundContext {
    turn: Arc<AdmittedTurn>,
    host: Arc<dyn HostContext>,
    max_bytes: usize,
}

/// Compose the existing runtime per-round provider with a host-owned source.
/// The finite byte ceiling applies to the combined projection; the normal runtime
/// context/window governor still controls model residency. Nothing is cached.
pub fn round_context(
    turn: Arc<AdmittedTurn>,
    host: Arc<dyn HostContext>,
    max_bytes: usize,
) -> Arc<dyn ToolRoundContextProvider> {
    Arc::new(RoundContext {
        turn,
        host,
        max_bytes,
    })
}
impl ToolRoundContextProvider for RoundContext {
    fn context_for_next_round(&self) -> ModelResult<Option<String>> {
        Err(StasisError::PortFailure(
            "host context requires async refresh".into(),
        ))
    }
    fn replaces_previous_context(&self) -> bool {
        true
    }
    fn clears_absent_context(&self) -> bool {
        true
    }
    fn refresh_context(&self) -> StickyContextFuture<'_> {
        Box::pin(async move {
            let context = self.host.context(&self.turn).await?;
            let memory = self.host.memory(&self.turn).await?;
            let mut text = String::new();
            for (lane, projection) in [("host context", context), ("host memory", memory)] {
                match projection {
                    ContextProjection::Omitted => (),
                    ContextProjection::Unavailable => {
                        text.push_str(&format!("[{lane}: unavailable]\n"))
                    }
                    ContextProjection::Included(data) => {
                        if data.len() > self.max_bytes {
                            return Err(StasisError::PortFailure(
                                "host context exceeds projection budget".into(),
                            ));
                        }
                        text.push_str(&format!("[{lane}: included]\n{data}\n"));
                    }
                }
            }
            if text.len() > self.max_bytes {
                return Err(StasisError::PortFailure(
                    "host context exceeds projection budget".into(),
                ));
            }
            Ok((!text.is_empty()).then_some(text))
        })
    }
}

/// Execute only an already admitted turn. The route factory receives the exact
/// identity for target-specific history hydration and context preparation. Its
/// history is a transient inference projection, not a persisted copy; no SDK
/// SessionStorage, local session lock or completion hook is involved. Existing
/// runtime ports and round context providers remain on the prepared route.
/// The host must settle the returned outcome itself, including on cancellation.
pub async fn execute_hosted<Prepare, PrepareFuture>(
    turn: Arc<AdmittedTurn>,
    request: PreparedTurnRequest<'_>,
    boundary: Arc<TurnExecutionBoundary>,
    tools: Arc<dyn HostTools>,
    mut prepare: Prepare,
    classify: impl Fn(&str) -> TargetFailurePolicy,
    route_notice: impl Fn(usize, &str) -> String + Sync,
) -> RoutedTurnOutcome
where
    Prepare: FnMut(Arc<AdmittedTurn>, usize) -> PrepareFuture,
    PrepareFuture: Future<Output = RoutePreparation> + Send,
{
    if turn.session_id.is_empty()
        || turn.turn_id.is_empty()
        || turn.execution_scope.is_empty()
        || request.turn_id != turn.stream_turn_id
    {
        return RoutedTurnOutcome::Failed("invalid host execution identity".into());
    }
    // The canonical stream ID is identical for every provider attempt.
    prepared::execute(
        request,
        boundary,
        |index| {
            let future = prepare(turn.clone(), index);
            let turn = turn.clone();
            let host = tools.clone();
            async move {
                match future.await {
                    RoutePreparation::Eligible(mut route) => {
                        route.gate.stream_turn_id = turn.stream_turn_id;
                        let selected = (!route.request.tool_name.is_empty())
                            .then(|| route.request.tool_name.clone());
                        route.pipeline = route
                            .pipeline
                            .with_execution_scope(turn.execution_scope.clone())
                            .with_live_registry(Arc::new(Projection {
                                turn,
                                host,
                                advertised: Mutex::new(None),
                                selected,
                            }));
                        RoutePreparation::Eligible(route)
                    }
                    other => other,
                }
            }
        },
        classify,
        route_notice,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Fake {
        grant: Mutex<Option<ToolGrant>>,
        catalog: Mutex<Vec<Tool>>,
        calls: Mutex<usize>,
    }
    #[async_trait]
    impl HostTools for Fake {
        async fn grant(&self, _: &AdmittedTurn) -> ModelResult<Option<ToolGrant>> {
            Ok(self.grant.lock().unwrap().clone())
        }
        async fn catalog(&self, _: &AdmittedTurn) -> ModelResult<Vec<Tool>> {
            Ok(self.catalog.lock().unwrap().clone())
        }
        async fn dispatch(
            &self,
            _: &AdmittedTurn,
            grant: &ToolGrant,
            tool: &Tool,
            _: Value,
            _: ToolContext,
        ) -> ModelResult<Value> {
            let current = self.grant.lock().unwrap();
            if !current
                .as_ref()
                .is_some_and(|g| g.generation == grant.generation && g.permits(tool.name.as_str()))
            {
                return Err(denied());
            }
            *self.calls.lock().unwrap() += 1;
            Ok(Value::Bool(true))
        }
    }
    fn grant(names: Option<HashSet<String>>) -> ToolGrant {
        ToolGrant {
            generation: "1".into(),
            expires_at: Instant::now() + Duration::from_secs(60),
            names,
        }
    }
    fn fixture() -> (Arc<Fake>, Projection) {
        let host = Arc::new(Fake {
            grant: Mutex::new(Some(grant(None))),
            catalog: Mutex::new(vec![Tool::new("read"), Tool::new("write")]),
            calls: Mutex::new(0),
        });
        let projection = Projection {
            turn: Arc::new(AdmittedTurn {
                session_id: "s".into(),
                turn_id: "t".into(),
                stream_turn_id: 9,
                execution_scope: "e".into(),
            }),
            host: host.clone(),
            advertised: Mutex::new(None),
            selected: None,
        };
        (host, projection)
    }
    async fn invoke(reg: &Projection, name: &str) -> ModelResult<Value> {
        reg.invoke_tool_with_context(
            name,
            Value::Null,
            ToolContext::new("call").with_execution_scope("e"),
        )
        .await
    }
    #[tokio::test]
    async fn absent_filter_is_not_empty_scope_or_absent_grant() {
        let (host, reg) = fixture();
        host.catalog.lock().unwrap().push(Tool::new_web_search());
        assert_eq!(reg.list_tools().await.unwrap().len(), 2);
        assert!(invoke(&reg, "WebSearch").await.is_err());
        assert!(invoke(&reg, "read").await.is_ok());
        assert!(invoke(&reg, "unknown").await.is_err());
        assert!(reg.invoke_tool("read", Value::Null).await.is_err());
        assert!(
            reg.invoke_tool_with_context(
                "read",
                Value::Null,
                ToolContext::new("call").with_execution_scope("other")
            )
            .await
            .is_err()
        );
        *host.grant.lock().unwrap() = Some(grant(Some(HashSet::from(["read".into()]))));
        assert!(invoke(&reg, "write").await.is_err());
        assert_eq!(reg.list_tools().await.unwrap().len(), 1);
        *host.grant.lock().unwrap() = Some(grant(Some(HashSet::new())));
        assert!(invoke(&reg, "read").await.is_err());
        assert!(reg.list_tools().await.unwrap().is_empty());
        *host.grant.lock().unwrap() = None;
        assert!(reg.list_tools().await.unwrap().is_empty());
        assert!(invoke(&reg, "read").await.is_err());
        assert_eq!(*host.calls.lock().unwrap(), 1);
    }
    #[tokio::test]
    async fn stale_schema_generation_expiry_and_revocation_never_dispatch() {
        let (host, reg) = fixture();
        reg.list_tools().await.unwrap();
        host.catalog.lock().unwrap()[0].schema = Some(serde_json::json!({"type":"object"}));
        assert!(invoke(&reg, "read").await.is_err());
        reg.list_tools().await.unwrap();
        host.grant.lock().unwrap().as_mut().unwrap().generation = "2".into();
        assert!(invoke(&reg, "read").await.is_err());
        reg.list_tools().await.unwrap();
        host.grant.lock().unwrap().as_mut().unwrap().expires_at = Instant::now();
        assert!(invoke(&reg, "read").await.is_err());
        assert!(reg.list_tools().await.unwrap().is_empty());
        *host.grant.lock().unwrap() = Some(grant(None));
        reg.list_tools().await.unwrap();
        *host.grant.lock().unwrap() = None;
        assert!(invoke(&reg, "read").await.is_err());
        assert_eq!(*host.calls.lock().unwrap(), 0);
    }
}
