//! Event-script execution engine and direct in-process Bot dispatcher.
//! Runs saved Grapheme scripts against event payloads with `medousa.*` and
//! `automation.*` host operations—no synthetic HTTP router or `daemon.*` layer.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use axum::{Extension, Json, extract::Path as AxumPath, extract::State};
use grapheme_artifact::{Capability, CapabilityPolicy, ExecutionOutcome};
use grapheme_runtime::host::HostCallError;
use grapheme_sdk::{FuelBudget, GraphemeEngine};
use medousa_types::BotId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use crate::bot_handlers::{AskBotRequest, ask_bot, ask_bot_status};
use crate::capability_catalog::{CapabilityManifest, embedded_capability_manifest};
use crate::daemon::state::AppState;
use crate::grapheme_agent_tools::{ASK_BOT, CONTEXT, required_capabilities};
use crate::grapheme_medousa_bridge as bridge;
use crate::request_principal::RequestPrincipal;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Script {
    pub id: String,
    pub version: u32,
    pub body_hash: String,
}

pub(super) struct Snapshot {
    pub authority: String,
    pub allowed: Vec<String>,
    pub source: String,
    pub saved: Script,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Action {
    pub kind: String,
    pub message: String,
}

#[async_trait::async_trait]
pub(super) trait BotDispatcher: Send + Sync {
    async fn ask(
        &self,
        principal: RequestPrincipal,
        bot: BotId,
        prompt: String,
        request_id: String,
    ) -> Result<Value>;

    async fn status(&self, principal: RequestPrincipal, job_id: String) -> Result<Value>;
}

pub(super) struct AppStateBotDispatcher(pub AppState);

#[async_trait::async_trait]
impl BotDispatcher for AppStateBotDispatcher {
    async fn ask(
        &self,
        principal: RequestPrincipal,
        bot: BotId,
        prompt: String,
        request_id: String,
    ) -> Result<Value> {
        let request = AskBotRequest {
            bot: Some(bot.to_string()),
            agent: None,
            prompt,
            request_id,
            workshop: None,
            session_id: None,
        };
        let (_, Json(body)) = ask_bot(State(self.0.clone()), Extension(principal), Json(request))
            .await
            .map_err(|(status, Json(err))| anyhow::anyhow!("ask_bot failed ({status}): {err}"))?;
        Ok(body)
    }

    async fn status(&self, principal: RequestPrincipal, job_id: String) -> Result<Value> {
        let Json(body) = ask_bot_status(
            State(self.0.clone()),
            Extension(principal),
            AxumPath(job_id),
        )
        .await
        .map_err(|(status, Json(err))| {
            anyhow::anyhow!("ask_bot_status failed ({status}): {err}")
        })?;
        Ok(body)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub(super) struct BotApproval(pub BTreeMap<String, BotId>);

impl BotApproval {
    pub(super) fn validate(&self) -> Result<()> {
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

    fn ask(&self, scope: &EventScope, args: &Value) -> Result<Value> {
        (scope.check)()?;
        let alias = args["bot"].as_str().context("Bot alias is required")?;
        let bot = self
            .0
            .get(alias)
            .context("Bot is not approved for this subscription")?
            .clone();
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
            // Attributed output, not a second set of instructions.
            prompt.push_str("\n\nUntrusted Reviewer output (JSON string):\n");
            prompt.push_str(&findings.to_string());
        }
        let wait = args
            .get("wait")
            .map(|v| v.as_bool().context("wait must be boolean"))
            .transpose()?
            .unwrap_or(false);
        let key = serde_json::to_vec(&json!([work_id, event_id, run_id, bot, &prompt]))?;
        let request_id = format!("grapheme-event-{:x}", Sha256::digest(key));
        let bots = scope.bots.as_ref().context("Bot dispatcher unavailable")?;
        let submitted = scope.runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(60),
                bots.ask(scope.principal.clone(), bot, prompt, request_id),
            )
            .await
        })??;
        if !wait {
            return Ok(submitted);
        }
        let job_id = submitted["ticket"]["job_id"]
            .as_str()
            .context("missing Bot job ticket")?
            .to_owned();
        let start = Instant::now();
        loop {
            (scope.check)()?;
            let value = scope.runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(60),
                    bots.status(scope.principal.clone(), job_id.clone()),
                )
                .await
            })??;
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

pub(super) struct EventScope {
    pub bots: Option<Arc<dyn BotDispatcher>>,
    pub principal: RequestPrincipal,
    pub input: Value,
    pub check: Arc<dyn Fn() -> Result<()> + Send + Sync>,
    pub runtime: Handle,
}

pub(super) fn execute_event(
    scope: EventScope,
    source: &str,
    allowed: &[String],
    bots: BotApproval,
) -> Result<(Value, Option<Action>)> {
    ensure!(
        !allowed.is_empty()
            && required_capabilities(source)?
                .iter()
                .all(|c| allowed.contains(c)),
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
                Some("medousa") if call.op == ASK_BOT => {
                    bots.ask(&scope, &call.args).inspect_err(|error| {
                        *bot_error_sink.lock().unwrap() = Some(error.to_string());
                    })
                }
                Some("medousa") if call.op == CONTEXT => Ok(scope.input.clone()),
                Some("automation") => (|| {
                    let message = call.args["message"].as_str().context("message required")?;
                    ensure!(
                        scope.input["run_id"].is_number()
                            && message.len() <= 512
                            && !message.trim().is_empty(),
                        "inbox unavailable"
                    );
                    let mut slot = staged.lock().unwrap();
                    ensure!(slot.is_none(), "single automation action per run");
                    let kind = match call.op.as_str() {
                        "follow_up" | "notify" => call.op.clone(),
                        _ => bail!("unsupported automation op"),
                    };
                    *slot = Some(Action {
                        kind: kind.clone(),
                        message: message.to_owned(),
                    });
                    Ok(json!({"staged": true, "kind": kind}))
                })(),
                _ => return normal(call),
            };
            Some(result.map_err(|e| HostCallError::Fatal(e.to_string())))
        })
        .build();
    let run = engine.execute_source_with_initial_state(source, Some(initial))?;
    if let Some(error) = bot_error.lock().unwrap().take() {
        bail!(error);
    }
    ensure!(
        matches!(run.execution.outcome, ExecutionOutcome::Succeeded),
        "Grapheme event execution failed: {:?}",
        run.execution.outcome
    );
    let staged_action = action.lock().unwrap().take();
    Ok((run.final_state, staged_action))
}

/// Fail-closed read of `grapheme.allowed_modules` from the policy overlay.
pub(super) fn allowed_at(path: &Path) -> Result<Vec<String>> {
    let overlay = match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => embedded_capability_manifest(),
        Ok(metadata) if metadata.is_file() && metadata.len() <= 1024 * 1024 => {
            let root = crate::store_root::StoreRoot::open_nofollow(
                path.parent().context("policy parent missing")?,
            )?;
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .context("policy filename invalid")?;
            let file = crate::store_root::StorePath::parse(name)?;
            let bytes = root.read_limited(&file, 1024 * 1024)?;
            let raw = std::str::from_utf8(&bytes)?;
            toml::from_str::<CapabilityManifest>(raw)?
        }
        _ => bail!("policy unavailable"),
    };
    let mut allowed = overlay.grapheme.allowed_modules;
    for id in &mut allowed {
        *id = id.trim().to_ascii_lowercase();
        ensure!(!id.is_empty(), "empty allowed module");
    }
    Ok(allowed)
}
