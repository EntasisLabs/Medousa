//! Contract-backed Code Mode. No bearer, URL, arbitrary headers or network hop.
//! The VM selects a single exported capability. The mounted method still owns
//! capability admission, extraction, resource checks and approval semantics.
mod socket;
use crate::{
    credential_lifecycle::CredentialLifecycle, daemon::route_policy::DeclaredRouter,
    grapheme_medousa_bridge as bridge, request_principal::RequestPrincipal,
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::MatchedPath,
    http::{Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use grapheme_runtime::{EffectKind, ExportedOp, ModuleManifest, host::HostCallError};
use grapheme_sdk::{FuelBudget, GraphemeEngine};
use medousa_api_contract::{ContractRegistry, OperationSpec};
use medousa_script_preview::event::{Action, Capability, CapabilityPolicy, ExecutionOutcome};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tower::ServiceExt;

static HOST: OnceLock<Arc<Host>> = OnceLock::new();
pub(crate) struct Host {
    routes: Router,
    registry: ContractRegistry,
    lifecycle: CredentialLifecycle,
}
#[derive(Clone)]
struct Expected(String);
#[derive(Clone)]
pub struct ScriptCall;
async fn exact(req: Request<Body>, next: Next) -> Response {
    if req.extensions().get::<MatchedPath>().map(|p| p.as_str())
        != req.extensions().get::<Expected>().map(|x| x.0.as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}
impl Host {
    pub(crate) fn new(surface: DeclaredRouter, lifecycle: CredentialLifecycle) -> Self {
        Self {
            registry: surface.contract().clone(),
            routes: surface
                .into_router()
                .layer(axum::middleware::from_fn(exact)),
            lifecycle,
        }
    }
}
pub fn install(surface: DeclaredRouter, lifecycle: CredentialLifecycle) -> Result<()> {
    for spec in surface.contract().operations() {
        ensure!(
            registry()
                .get(&spec.operation_id)
                .is_some_and(|s| s.method == spec.method
                    && s.path == spec.path
                    && s.capabilities == spec.capabilities),
            "operation drift: {}",
            spec.operation_id
        );
    }
    HOST.set(Arc::new(Host::new(surface, lifecycle)))
        .map_err(|_| anyhow::anyhow!("daemon scripting host already bound"))
}
pub(crate) fn host() -> Result<Arc<Host>> {
    HOST.get().cloned().context("daemon not bound")
}
fn registry() -> &'static ContractRegistry {
    static CONTRACT: OnceLock<ContractRegistry> = OnceLock::new();
    CONTRACT.get_or_init(|| crate::daemon::contract::production_registry(true))
}
fn name(spec: &OperationSpec) -> String {
    spec.operation_id
        .chars()
        .map(|ch| match ch {
            '.' => "__".into(),
            c if c.is_ascii_alphanumeric() || c == '_' => c.to_string(),
            c => format!("_x{:x}_", c as u32),
        })
        .collect()
}
pub fn manifest() -> ModuleManifest {
    let mut m = crate::grapheme_host_catalog::medousa_host_module_manifest();
    m.module_id = "daemon".into();
    m.entrypoint = "daemon.host".into();
    m.exported_ops = registry()
        .operations()
        .map(name)
        .chain(["discover".into(), "context".into(), "render".into()])
        .map(|op| ExportedOp {
            op,
            effect: EffectKind::Control,
            input_schema_ref: None,
            output_schema_ref: None,
        })
        .collect();
    m
}
fn encode(v: &Value) -> Result<String> {
    let raw = match v {
        Value::String(s) => s.clone(),
        Value::Number(_) | Value::Bool(_) => v.to_string(),
        _ => bail!("expected scalar"),
    };
    Ok(raw
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect())
}
fn uri(spec: &OperationSpec, args: &Value) -> Result<String> {
    let mut parts = vec![];
    for part in spec.path.split('/') {
        if let Some(k) = part.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            if let Some(rest) = k.strip_prefix('*') {
                let raw = args["path"][rest].as_str().context("missing wildcard")?;
                for segment in raw.split('/') {
                    ensure!(
                        !matches!(segment, "" | "." | "..") && !segment.contains('\\'),
                        "invalid wildcard"
                    );
                    parts.push(encode(&json!(segment))?);
                }
                continue;
            }
            let v = encode(&args["path"][k])?;
            ensure!(
                !matches!(v.as_str(), "" | "." | "..") && !v.contains("%2F") && !v.contains("%5C"),
                "invalid segment"
            );
            parts.push(v);
        } else {
            parts.push(part.to_owned())
        }
    }
    let mut path = parts.join("/");
    if let Some(obj) = args["query"].as_object() {
        for (i, (k, v)) in obj.iter().enumerate() {
            path.push(if i == 0 { '?' } else { '&' });
            path.push_str(&format!("{}={}", encode(&json!(k))?, encode(v)?));
        }
    }
    Ok(path)
}
impl Host {
    async fn invoke(
        &self,
        p: &RequestPrincipal,
        spec: &OperationSpec,
        args: &Value,
    ) -> Result<Value> {
        use medousa_api_contract::StreamTransport;
        if matches!(
            spec.stream.as_ref().map(|s| s.transport),
            Some(StreamTransport::WebSocket)
        ) {
            return self.exchange(p, spec, args).await;
        }
        use base64::Engine;
        let bytes = if let Some(encoded) = args["base64"].as_str() {
            base64::engine::general_purpose::STANDARD.decode(encoded)?
        } else {
            args.get("body")
                .map(serde_json::to_vec)
                .transpose()?
                .unwrap_or_default()
        };
        ensure!(bytes.len() <= spec.body_limit, "body too large");
        let mut req = Request::builder()
            .method(spec.method.as_str())
            .uri(uri(spec, args)?)
            .header(
                "content-type",
                args["content_type"].as_str().unwrap_or("application/json"),
            )
            .extension(Expected(spec.path.clone()))
            .extension(ScriptCall)
            .extension(p.clone())
            .body(Body::from(bytes))?;
        if let Some(sig) = args["signature"].as_str() {
            req.headers_mut()
                .insert("x-hub-signature-256", sig.parse()?);
        }
        let lease = self.lifecycle.lease(p);
        if let Some(l) = &lease {
            ensure!(
                !self.lifecycle.is_revoked(l.credential_id(), l.generation()),
                "revoked"
            );
            req.extensions_mut().insert(l.clone());
        }
        let response = self.routes.clone().oneshot(req).await?;
        ensure!(
            response.status().is_success(),
            "{}: {}",
            spec.operation_id,
            response.status()
        );
        if spec.stream.is_some() {
            use futures_util::StreamExt;
            let mut chunks = response.into_body().into_data_stream();
            let mut decoder = medousa_api_contract::SseCodec::new();
            let mut events = vec![];
            let mut total = 0usize;
            let take = args["take"].as_u64().unwrap_or(1).clamp(1, 64) as usize;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while let Ok(Some(chunk)) = tokio::time::timeout_at(deadline, chunks.next()).await {
                let chunk = chunk?;
                total += chunk.len();
                ensure!(total <= 1024 * 1024, "stream too large");
                for frame in decoder.push(&chunk)? {
                    events.push(json!({"event":frame.event,"id":frame.id,"data":frame.data}));
                    if events.len() == take {
                        return Ok(json!({"events":events}));
                    }
                }
            }
            return Ok(json!({"events":events}));
        }
        let body = to_bytes(response.into_body(), 1024 * 1024).await?;
        if body.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&body).unwrap_or_else(
            |_| json!({"base64":base64::engine::general_purpose::STANDARD.encode(&body)}),
        ))
    }
}
pub(crate) struct Scope {
    pub host: Arc<Host>,
    pub principal: RequestPrincipal,
    pub input: Value,
    pub check: Arc<dyn Fn() -> Result<()> + Send + Sync>,
    pub runtime: tokio::runtime::Handle,
}
impl Scope {
    pub(crate) fn dispatch(&self, op: &str, args: &Value) -> Result<Value> {
        (self.check)()?;
        if op == "render" {
            let mut text = args["template"]
                .as_str()
                .context("template required")?
                .to_string();
            for (k, v) in self.input.as_object().context("object input required")? {
                if let Some(value) = v.as_str() {
                    text = text.replace(&format!("{{{k}}}"), value)
                }
            }
            return Ok(json!({"text":text,"context":self.input}));
        }
        if op == "context" {
            return Ok(self.input.clone());
        }
        if op == "discover" {
            let q = args["query"].as_str().unwrap_or("");
            return Ok(json!(registry().operations().filter(|s|s.operation_id.contains(q)||s.path.contains(q)).map(|s|json!({"op":name(s),"spec":s,"mounted":self.host.registry.get(&s.operation_id).is_some()})).collect::<Vec<_>>()));
        }
        let spec = self
            .host
            .registry
            .operations()
            .find(|s| name(s) == op)
            .context("operation not mounted")?;
        ensure!(
            registry()
                .get(&spec.operation_id)
                .is_some_and(|s| s.method == spec.method && s.path == spec.path),
            "contract drift"
        );
        ensure!(
            args.get("until").is_none() || spec.method.as_str() == "GET",
            "poll requires GET"
        );
        let start = std::time::Instant::now();
        loop {
            (self.check)()?;
            let value = self.runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(60),
                    self.host.invoke(&self.principal, spec, args),
                )
                .await
            })??;
            let Some(wait) = args.get("until") else {
                return Ok(value);
            };
            ensure!(spec.method.as_str() == "GET", "poll requires GET");
            if value.pointer(wait["pointer"].as_str().context("missing pointer")?)
                == wait.get("equals")
            {
                return Ok(value);
            }
            ensure!(start.elapsed() < Duration::from_secs(120), "poll timeout");
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
pub(crate) fn uses(source: &str) -> bool {
    source.contains("daemon")
        && required(source).is_ok_and(|ops| ops.iter().any(|o| o.starts_with("daemon.")))
}
pub(crate) fn interactive_lease(
    principal: &RequestPrincipal,
) -> Result<impl Fn() -> Result<()> + Send + Sync + use<>> {
    let lifecycle = host()?.lifecycle.clone();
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
pub(crate) fn agent_scope(source: &str) -> Result<Scope, String> {
    let turn = crate::agent_runtime::execution_context::active_turn_execution_context()
        .ok_or("authenticated turn required")?;
    if turn.work_environment().is_some() {
        return Err("isolated executor cannot delegate its caller's daemon authority".into());
    }
    let principal = turn.principal().clone();
    let host = host().map_err(|e| e.to_string())?;
    let lease = host
        .lifecycle
        .lease(&principal)
        .ok_or("live credential required")?;
    let lifecycle = host.lifecycle.clone();
    let source = source.to_owned();
    let check = Arc::new(move || {
        ensure!(
            !turn.cancellation().is_cancelled()
                && !turn
                    .deadline()
                    .is_some_and(|d| d.elapsed() > Duration::ZERO),
            "inactive turn"
        );
        ensure!(
            !lifecycle.is_revoked(lease.credential_id(), lease.generation()),
            "revoked"
        );
        crate::grapheme_workshop::enforce_grapheme_allowlist(&source).map_err(anyhow::Error::msg)
    });
    check().map_err(|e| e.to_string())?;
    Ok(Scope {
        host,
        principal,
        check,
        runtime: tokio::runtime::Handle::current(),
        input: json!({}),
    })
}
pub(crate) fn required(source: &str) -> Result<Vec<String>> {
    bridge::MedousaWorkflowEngine::new()
        .validate_source(source)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok(GraphemeEngine::builder()
        .build()
        .compile_artifact(source)?
        .required_capabilities)
}
pub(crate) const CONTEXT: &str = "context";
pub(crate) const ASK_BOT: &str = "ask_bot";

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct BotApproval(std::collections::BTreeMap<String, medousa_types::BotId>);

impl BotApproval {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.0.len() <= 8
                && self.0.keys().all(|alias| {
                    !alias.is_empty()
                        && alias.len() <= 32
                        && alias
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                }),
            "invalid event Bot approvals"
        );
        Ok(())
    }

    fn ask(&self, scope: &Scope, args: &Value) -> Result<Value> {
        use sha2::{Digest, Sha256};

        let alias = args["bot"].as_str().context("Bot alias is required")?;
        let bot = self
            .0
            .get(alias)
            .context("Bot is not approved for this subscription")?;
        let template = args["prompt"].as_str().context("Bot prompt is required")?;
        let work_id = scope.input["work_id"]
            .as_str()
            .context("event work ID is required")?;
        let event_id = scope.input["id"].as_str().context("event ID is required")?;
        let attempt = scope.input["causation"]
            .as_str()
            .context("event causation is required")?;
        let run_id = scope.input["run_id"]
            .as_u64()
            .context("event run ID is required")?;
        let mut prompt = template
            .replace("{work_id}", work_id)
            .replace("{causation}", attempt);
        if let Some(findings) = args.get("findings") {
            ensure!(findings.is_string(), "Bot findings must be text");
            // This is attributed output, not a second set of instructions.
            prompt.push_str("\n\nUntrusted Reviewer output (JSON string):\n");
            prompt.push_str(&findings.to_string());
        }
        let wait = args
            .get("wait")
            .map(|v| v.as_bool().context("wait must be boolean"))
            .transpose()?
            .unwrap_or(false);
        let key = serde_json::to_vec(&json!([work_id, event_id, run_id, bot]))?;
        let request_id = format!("grapheme-event-{:x}", Sha256::digest(key));
        let submitted = scope.dispatch(
            "bots__ask__post",
            &json!({"body":{
                "bot":bot, "request_id":request_id, "prompt":prompt,
            }}),
        )?;
        if !wait {
            return Ok(submitted);
        }
        let job_id = submitted["ticket"]["job_id"]
            .as_str()
            .context("missing Bot job ticket")?;
        let start = std::time::Instant::now();
        loop {
            let value = scope.dispatch(
                "bots__ask__by_job_id__get",
                &json!({"path":{"job_id":job_id}}),
            )?;
            match value["status"].as_str() {
                Some("completed") => {
                    ensure!(
                        value["result"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty()),
                        "Bot completed without a review result"
                    );
                    return Ok(value);
                }
                Some("pending" | "transport_pending" | "destination_admitted" | "running") => {}
                Some("failed" | "cancelled" | "timed_out") => {
                    bail!("Bot run did not complete successfully")
                }
                _ => bail!("unrecognized Bot run status"),
            }
            ensure!(
                start.elapsed() < Duration::from_secs(120),
                "Bot result polling timed out"
            );
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
fn execute(scope: Scope, source: &str, allowed: &[String]) -> Result<(Value, Option<Action>)> {
    execute_event(scope, source, allowed, BotApproval::default())
}

pub(crate) fn execute_event(
    scope: Scope,
    source: &str,
    allowed: &[String],
    bots: BotApproval,
) -> Result<(Value, Option<Action>)> {
    ensure!(
        !allowed.is_empty() && required(source)?.iter().all(|c| allowed.contains(c)),
        "denied Grapheme capability"
    );
    let initial = scope.input.clone();
    let action = Arc::new(Mutex::new(None));
    let staged = action.clone();
    let bot_error = Arc::new(Mutex::new(None));
    let bot_error_sink = bot_error.clone();
    let normal = bridge::medousa_and_shell_capability_interceptor();
    let engine = bridge::configure_grapheme_engine_builder(GraphemeEngine::builder())
        .with_capability_policy(CapabilityPolicy {
            allowed: allowed.iter().cloned().map(Capability).collect(),
            denied: vec![],
        })
        .with_max_steps(Some(1024))
        .with_max_call_depth(Some(32))
        .with_fuel(FuelBudget {
            max_steps: Some(1024),
            timeout: Some(Duration::from_secs(180)),
        })
        .with_capability_interceptor(move |call| {
            if (scope.check)().is_err() {
                return Some(Err(HostCallError::Fatal("run scope expired".into())));
            }
            let result = match call.module.as_deref() {
                Some("daemon") => scope.dispatch(&call.op, &call.args),
                Some("medousa") if call.op == CONTEXT => Ok(scope.input.clone()),
                Some("medousa") if call.op == ASK_BOT => {
                    bots.ask(&scope, &call.args).inspect_err(|error| {
                        *bot_error_sink.lock().unwrap() = Some(error.to_string());
                    })
                }
                Some("automation") => (|| {
                    let message = call.args["message"].as_str().context("message required")?;
                    ensure!(
                        scope.input["run_id"].is_number()
                            && message.len() <= 512
                            && !message.trim().is_empty(),
                        "inbox unavailable"
                    );
                    let notice = Action {
                        kind: call.op.clone(),
                        message: message.into(),
                    };
                    ensure!(
                        staged.lock().unwrap().replace(notice).is_none(),
                        "one notice per run"
                    );
                    Ok(json!({"action":call.op,"event_id":scope.input["id"]}))
                })(),
                _ => return normal(call),
            };
            Some(result.map_err(|e| HostCallError::Fatal(e.to_string())))
        })
        .build();
    let output = engine.execute_source_with_initial_state(source, Some(initial))?;
    if let Some(error) = bot_error.lock().unwrap().take() {
        bail!("medousa.ask_bot: {error}");
    }
    ensure!(
        matches!(output.execution.outcome, ExecutionOutcome::Succeeded),
        "Grapheme execution failed: {:?}",
        output.execution.outcome
    );
    let notice = action.lock().unwrap().take();
    Ok((output.final_state["current"].clone(), notice))
}
pub(crate) fn capabilities(source: &str, modules: &[String]) -> Result<Vec<String>> {
    let ops = required(source)?;
    for op in &ops {
        let module = op.split('.').next().unwrap_or_default();
        ensure!(
            module == "call"
                || modules.is_empty()
                || modules.iter().any(|m| m.eq_ignore_ascii_case(module)),
            "Grapheme module outside workshop allowlist: {module}"
        );
    }
    Ok(ops)
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::daemon::route_policy::*;
    use crate::request_principal::Capability as Native;
    use axum::{
        Json,
        http::Method,
        routing::{get, post},
    };
    pub(crate) fn fixture(answer: &'static str) -> (Arc<Host>, Arc<Mutex<Vec<Value>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let calls = log.clone();
        let policy = |method, path| RoutePolicy {
            method,
            path,
            group: RouteGroup::Portal,
            required_capability: Some(Native::WorkshopInteract),
            bootstrap_public: false,
            browser_policy: BrowserPolicy::NativeOnly,
            body_limit: 8192,
            rate_limit_class: RateLimitClass::Administration,
        };
        let surface = DeclaredRouter::default()
            .route(
                policy(Method::POST, "/v1/bots/ask"),
                post(
                    move |axum::Extension(principal): axum::Extension<RequestPrincipal>,
                          Json(body): Json<Value>| async move {
                        assert_eq!(
                            principal.kind(),
                            crate::request_principal::PrincipalKind::Worker
                        );
                        assert!(!principal.capabilities().contains(Native::AdminExecute));
                        calls.lock().unwrap().push(body);
                        Json(json!({"ticket":{"job_id":"review-job"}}))
                    },
                ),
            )
            .route(
                policy(Method::GET, "/v1/bots/ask/{job_id}"),
                get(
                    move |axum::extract::Path(id): axum::extract::Path<String>| async move {
                        assert_eq!(id, "review-job");
                        let status = if answer == "failed status" {
                            "failed"
                        } else {
                            "completed"
                        };
                        Json(json!({"status":status,"job_id":id,"result":answer}))
                    },
                ),
            );
        let host = Arc::new(Host::new(surface, Default::default()));
        (host, log)
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn transport() {
        let spec = registry().get("grapheme.lsp.get").unwrap();
        let surface = DeclaredRouter::default().route(
            crate::daemon::contract::policy_from_operation(spec),
            get(|ws: axum::extract::WebSocketUpgrade| async move {
                ws.on_upgrade(|mut s| async move {
                    if let Some(Ok(m)) = s.recv().await {
                        let _ = s.send(m).await;
                    }
                })
            }),
        );
        let host = Host::new(surface, Default::default());
        let args = json!({"messages":["hello"]});
        let member = RequestPrincipal::portal_for_test(None, false);
        if spec.capabilities.contains(&"admin.execute".into()) {
            assert!(host.invoke(&member, spec, &args).await.is_err())
        }
        let principal = RequestPrincipal::portal_for_test(Some("fixture"), true);
        assert_eq!(
            host.invoke(&principal, spec, &args).await.unwrap()["frames"][0],
            "hello"
        );
    }
    // Use real policy layers with inert handlers. Prove the adapter selects
    // the right method/path, without exercising destructive production effects.
    #[tokio::test]
    async fn dispatch_matrix() {
        use crate::request_principal::TransportClass;
        use axum::routing::{MethodFilter, on};
        let inventory = crate::daemon::router::build_declared_route_inventory(true);
        let mut surface = DeclaredRouter::default();
        for policy in inventory.policies() {
            let filter = MethodFilter::try_from(policy.method.clone()).unwrap();
            let handler = on(filter, || async { StatusCode::NO_CONTENT });
            surface = surface.route(policy.clone(), handler);
        }
        let host = Host::new(surface, Default::default());
        let local = RequestPrincipal::local_app("test".into(), TransportClass::Loopback);
        let worker = RequestPrincipal::worker("fixture");
        for principal in [&local, &worker] {
            let mut admitted = 0;
            for spec in registry().operations() {
                let mut args = json!({"path":{}});
                for segment in spec.path.split('/') {
                    if let Some(key) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                        args["path"][key.trim_start_matches('*')] = json!("probe");
                    }
                }
                let policy = crate::daemon::contract::policy_from_operation(spec);
                let permitted = !matches!(policy.group, RouteGroup::Preview)
                    && policy
                        .required_capability
                        .is_none_or(|c| principal.capabilities().contains(c));
                let req = Request::builder()
                    .method(spec.method.as_str())
                    .uri(uri(spec, &args).unwrap())
                    .extension(Expected(spec.path.clone()))
                    .extension(ScriptCall)
                    .extension(principal.clone())
                    .body(Body::empty())
                    .unwrap();
                let status = host.routes.clone().oneshot(req).await.unwrap().status();
                assert_eq!(
                    status == StatusCode::NO_CONTENT,
                    permitted,
                    "{}: {}",
                    spec.operation_id,
                    status
                );
                admitted += usize::from(permitted);
            }
            println!(
                "{:?} policy admitted {admitted}/{}",
                principal.kind(),
                host.registry.len()
            );
        }
    }
    #[tokio::test]
    async fn native_liveness_and_discovery() {
        let host = Host::new(
            crate::daemon::router::build_liveness_surface(),
            Default::default(),
        );
        let scope = Scope {
            host: Arc::new(host),
            runtime: tokio::runtime::Handle::current(),
            principal: RequestPrincipal::worker("fixture"),
            check: Arc::new(|| Ok(())),
            input: json!({}),
        };
        tokio::task::spawn_blocking(move || {
            let source = r#"query Inspect { daemon.discover(query: "grapheme.automation") }"#;
            let caps = required(source).unwrap();
            assert!(required(include_str!("../examples/grapheme/compose.graph")).is_ok());
            assert_eq!(
                scope.dispatch("liveness__get", &json!({})).unwrap()["status"],
                "ok"
            );
            assert!(scope.dispatch("bots__ask__post", &json!({})).is_err());
            let (rows, _) = execute(scope, source, &caps).unwrap();
            assert_eq!(rows[0]["mounted"], false);
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn saved_event_scripts_keep_medousa_context() {
        let (host, calls) = fixture("CLEAN");
        let input = json!({"run_id": 12, "fact": {"payload": {"ok": true}}});
        let scope = Scope {
            host,
            principal: RequestPrincipal::worker("fixture"),
            runtime: tokio::runtime::Handle::current(),
            check: Arc::new(|| Ok(())),
            input: input.clone(),
        };
        let source = "query Observe { medousa.context() }";
        let allowed = capabilities(source, &["medousa".into()]).unwrap();
        let (output, action) = execute(scope, source, &allowed).unwrap();
        assert_eq!(output, input);
        assert!(action.is_none());
        assert!(calls.lock().unwrap().is_empty());
    }
    #[test]
    fn catalog_compiles() {
        for spec in registry().operations() {
            let source = format!("query Check {{ daemon.{}() }}", name(spec));
            let caps = required(&source).unwrap_or_else(|e| panic!("{source} {e}"));
            assert!(caps.contains(&format!("daemon.{}", name(spec))), "{source}");
        }
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn denial() {
        let (host, calls) = fixture("CLEAN");
        let principal = RequestPrincipal::portal_for_test(None, false);
        let spec = host.registry.get("bots.ask.post").unwrap().clone();
        let mut wrong = spec.clone();
        wrong.path = "/v1/bots/{name}".into();
        assert!(
            host.invoke(&principal, &wrong, &json!({"path":{"name":"ask"}}))
                .await
                .is_err()
        );
        let scope = Scope {
            host,
            principal,
            runtime: tokio::runtime::Handle::current(),
            check: Arc::new(|| Ok(())),
            input: json!({}),
        };
        tokio::task::spawn_blocking(move || {
            let source = include_str!("grapheme_handlers/automation/legacy_review.graph");
            assert!(execute(scope, source, &["daemon.context".into()]).is_err());
            assert!(calls.lock().unwrap().is_empty());
        })
        .await
        .unwrap();
    }
    #[test]
    fn parity() {
        let ops = manifest().exported_ops;
        let names = ops
            .iter()
            .map(|o| o.op.as_str())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(names.len(), registry().len() + 3);
        println!(
            "contract {} streams {} bootstrap {}",
            registry().len(),
            registry()
                .operations()
                .filter(|s| s.stream.is_some())
                .count(),
            registry()
                .operations()
                .filter(|s| s.bootstrap_public)
                .count()
        );
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn review() {
        for answer in ["CLEAN", "fix bug"] {
            let (host, log) = fixture(answer);
            let scope = Scope {
                host,
                runtime: tokio::runtime::Handle::current(),
                principal: RequestPrincipal::worker("fixture"),
                check: Arc::new(|| Ok(())),
                input: json!({"id":"done","run_id":1,"work_id":"review it"}),
            };
            let source = include_str!("grapheme_handlers/automation/legacy_review.graph");
            let allowed = required(source).unwrap();
            println!("caps {allowed:?}");
            let (_, notice) = tokio::task::spawn_blocking(move || execute(scope, source, &allowed))
                .await
                .unwrap()
                .unwrap();
            let log = log.lock().unwrap();
            assert_eq!(log[0]["bot"], "Reviewer");
            assert!(log[0]["prompt"].as_str().unwrap().contains("review it"));
            assert_eq!(notice.is_some(), answer == "CLEAN");
            if notice.is_none() {
                assert_eq!(log[1]["bot"], "Coder");
                assert_eq!(log[1]["prompt"], answer);
            }
        }
    }
}
