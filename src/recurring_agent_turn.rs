//! Durable recurring jobs that run a full Medousa agent turn (tool loop) per tick.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use stasis::application::runtime::in_memory_runtime::{JobExecutionOutcome, JobHandler};
use stasis::domain::runtime::job::Job;
use stasis::ports::outbound::memory::memory_models::MemoryStoreRequest;
use stasis::prelude::{Result as StasisResult, RuntimeComposition, StasisError};
use tokio::sync::Mutex;

use crate::agent_runtime::{run_agent_turn, stream_sink::AgentStreamSink};
use crate::daemon_api::InteractiveTurnRequest;
use crate::engine_context::{
    EngineExecutionLane, compile_default_lane_prompt, default_policy_profile_for_lane,
};
use crate::identity_manuscript::{
    build_manuscript_context, manuscript_wants_locus_store_on_complete,
};
use crate::stage_routing::StageRoutingMatrix;
use crate::tools::TuiRuntime;

pub const RECURRING_AGENT_TURN_JOB_TYPE: &str = "workflow.medousa.recurring_agent_turn";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecurringAgentTurnJobPayload {
    pub user_prompt: String,
    pub system_prompt: Option<String>,
    pub policy_profile: Option<String>,
    pub model_hint: Option<String>,
    pub session_id: String,
    pub response_depth_mode: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub manuscript_id: Option<String>,
    #[serde(default)]
    pub scheduled_tool_allowlist: Vec<String>,
    #[serde(default)]
    pub max_tool_rounds: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

impl RecurringAgentTurnJobPayload {
    fn model_route(
        &self,
        defaults: &crate::session_mapping::IngestSessionRuntimeConfig,
    ) -> (String, String) {
        let explicit = |value: &str| !crate::model_route::is_auto_model_hint(value);
        let provider = self
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|v| explicit(v));
        let model = self.model.as_deref().map(str::trim).filter(|v| explicit(v));
        if let (Some(provider), Some(model)) = (provider, model) {
            return (provider.to_owned(), model.to_owned());
        }

        let hint = model.or(self.model_hint.as_deref()).map(str::trim);
        let (resolved_provider, resolved_model) =
            crate::daemon::ingest::resolve_api_model_routing(hint, defaults);
        // A bare GPT name normally infers the API provider. Preserve the
        // configured sign-in when the hint names the workshop's own model.
        let resolved_provider = if hint == Some(defaults.draft_model.as_str()) {
            defaults.draft_provider.clone()
        } else {
            resolved_provider
        };
        (
            provider.map(str::to_owned).unwrap_or(resolved_provider),
            resolved_model,
        )
    }

    pub fn to_payload_ref(&self) -> StasisResult<String> {
        serde_json::to_string(self).map_err(|err| {
            StasisError::PortFailure(format!(
                "failed to encode recurring agent-turn payload: {err}"
            ))
        })
    }
}

pub fn manuscript_id_from_recurring_payload(
    job_type: &str,
    payload_template_ref: &str,
) -> Option<String> {
    if job_type != RECURRING_AGENT_TURN_JOB_TYPE {
        return None;
    }
    serde_json::from_str::<RecurringAgentTurnJobPayload>(payload_template_ref)
        .ok()?
        .manuscript_id
        .filter(|value| !value.trim().is_empty())
}

#[allow(clippy::too_many_arguments)]
pub fn build_recurring_agent_turn_payload(
    prompt: &str,
    session_id: &str,
    system_prompt: Option<String>,
    policy_profile: Option<String>,
    model_hint: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    manuscript_id: Option<String>,
    scheduled_tool_allowlist: Vec<String>,
    max_tool_rounds: Option<usize>,
) -> RecurringAgentTurnJobPayload {
    let compiled = compile_default_lane_prompt(EngineExecutionLane::Scheduled, prompt);
    RecurringAgentTurnJobPayload {
        user_prompt: compiled,
        system_prompt,
        policy_profile: policy_profile.or_else(|| {
            Some(default_policy_profile_for_lane(EngineExecutionLane::Scheduled).to_string())
        }),
        model_hint,
        session_id: session_id.to_string(),
        response_depth_mode: Some("standard".to_string()),
        provider,
        model,
        manuscript_id,
        scheduled_tool_allowlist,
        max_tool_rounds,
        display_name: None,
    }
}

pub async fn register_recurring_agent_turn_handler(
    composition: &RuntimeComposition,
    agent: Arc<TuiRuntime>,
    backend: String,
) -> anyhow::Result<()> {
    let handler = RecurringAgentTurnJobHandler { agent, backend };
    stasis::prelude::RuntimeSdk::new(composition.clone()).register_handler(handler)?;
    Ok(())
}

struct RecurringAgentTurnJobHandler {
    agent: Arc<TuiRuntime>,
    backend: String,
}

struct CapturingAgentSink {
    result: Arc<Mutex<Option<CapturedAgentResult>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CapturedTurnOutcome {
    Completed,
    NeedsInput,
    Checkpointed,
    Failed(crate::turn_failure::TurnFailure),
}

impl CapturedTurnOutcome {
    fn label(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::NeedsInput => "needs_input",
            Self::Checkpointed => "checkpointed",
            Self::Failed(failure)
                if failure.category == crate::turn_failure::TurnFailureCategory::Cancelled =>
            {
                "cancelled"
            }
            Self::Failed(failure) if !failure.retryable => "fatal",
            Self::Failed(_) => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CapturedAgentResult {
    outcome: CapturedTurnOutcome,
    output_text: String,
}

impl CapturingAgentSink {
    async fn capture(&self, outcome: CapturedTurnOutcome, output_text: String) {
        *self.result.lock().await = Some(CapturedAgentResult {
            outcome,
            output_text,
        });
    }
}

#[async_trait]
impl AgentStreamSink for CapturingAgentSink {
    async fn content_chunk(&self, _turn_id: u64, _delta: String) {}

    async fn reasoning_chunk(&self, _turn_id: u64, _delta: String) {}

    async fn agent_response(&self, _turn_id: u64, text: String, _tool_names: Vec<String>) {
        self.capture(CapturedTurnOutcome::Completed, text).await;
    }

    async fn agent_needs_input(&self, _turn_id: u64, text: String, _tool_names: Vec<String>) {
        self.capture(CapturedTurnOutcome::NeedsInput, text).await;
    }

    async fn agent_turn_checkpoint(&self, _turn_id: u64, text: String, _tool_names: Vec<String>) {
        self.capture(CapturedTurnOutcome::Checkpointed, text).await;
    }

    async fn agent_error(&self, _turn_id: u64, message: String) {
        let failure = crate::turn_failure::TurnFailure::from_debug(&message);
        self.capture(
            CapturedTurnOutcome::Failed(failure.clone()),
            failure.operator_message,
        )
        .await;
    }

    async fn notice(&self, _message: String) {}

    async fn tool_invoked(&self, _tool_name: String, _input_summary: String) {}

    async fn tool_payload(
        &self,
        _tool_name: String,
        _tool_input: serde_json::Value,
        _tool_output: serde_json::Value,
        _input_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
        _output_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
    ) {
    }
}

#[async_trait]
impl JobHandler for RecurringAgentTurnJobHandler {
    fn job_type(&self) -> &'static str {
        RECURRING_AGENT_TURN_JOB_TYPE
    }

    async fn execute(&self, job: &Job) -> StasisResult<JobExecutionOutcome> {
        let payload: RecurringAgentTurnJobPayload = serde_json::from_str(&job.payload_ref)
            .map_err(|err| {
                StasisError::PortFailure(format!(
                    "invalid recurring agent-turn payload for job {}: {err}",
                    job.id
                ))
            })?;

        if payload.user_prompt.trim().is_empty() {
            return Ok(fatal_outcome(
                "recurring agent-turn payload.user_prompt must be non-empty",
            ));
        }

        let manuscript_id = payload.manuscript_id.clone();
        eprintln!(
            "medousa recurring_tick job_id={} manuscript={} session_id={}",
            job.id,
            manuscript_id.as_deref().unwrap_or("-"),
            payload.session_id,
        );

        let execution = self
            .agent
            .forge_authority()
            .and_then(|forge| forge.execution())
            .unwrap_or_else(|| Arc::new(medousa_forge::execution::ForgeExecutionService::new()));
        let defaults = crate::daemon::ingest::workshop_runtime_config(&execution)
            .await
            .map_err(|err| {
                StasisError::PortFailure(format!("reading scheduled model settings: {err}"))
            })?;
        let (provider, model) = payload.model_route(&defaults);

        let stage_routing = StageRoutingMatrix::default_for(&provider, &model);
        let identity_user_id = crate::user_profiles::resolve_workshop_identity_user_id();
        let request = InteractiveTurnRequest {
            session_id: payload.session_id.clone(),
            prompt: payload.user_prompt.clone(),
            agent_mode: None,
            code_context: None,
            code_project_setup_authorized: false,
            worker_execution_target: None,
            persist_user_turn: false,
            response_depth_mode: payload
                .response_depth_mode
                .clone()
                .unwrap_or_else(|| "standard".to_string()),
            reasoning_effort: crate::reasoning_effort::REASONING_EFFORT_DEFAULT.to_string(),
            provider,
            model,
            stage_routing,
            surface: None,
            host_context: None,
            max_tool_rounds: payload.max_tool_rounds,
            retry_runtime_max_rounds: None,
            manuscript_id: manuscript_id.clone(),
            additional_manuscript_ids: None,
            suggested_capability_ids: None,
            scheduled_tool_allowlist: if payload.scheduled_tool_allowlist.is_empty() {
                None
            } else {
                Some(payload.scheduled_tool_allowlist.clone())
            },
            voice_preset_id: None,
            voice_appendix: None,
            media_refs: Vec::new(),
            liquid_interactions: Vec::new(),
            identity_user_id: Some(identity_user_id.clone()),
            wake: Some(medousa_types::WakeGrant::for_source(
                medousa_types::WakeSource::NativeCallback,
            )),
        };

        let scope = crate::turn_continuation::TurnContinuationScope {
            turn_correlation_id: job.id.clone(),
            session_id: request.session_id.clone(),
            identity_user_id: Some(identity_user_id.clone()),
            original_prompt: request.prompt.clone(),
            delivery_target: None,
            provider: request.provider.clone(),
            model: request.model.clone(),
            response_depth_mode: request.response_depth_mode.clone(),
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: false,
            browser_driver_id: None,
            selected_worlds: Vec::new(),
            channel_surface: Some("scheduled".to_string()),
        };
        let execution =
            match crate::agent_runtime::execution_context::TurnExecutionContext::from_scope(
                job.id.clone(),
                crate::request_principal::RequestPrincipal::continuation(identity_user_id),
                tokio_util::sync::CancellationToken::new(),
                std::time::Instant::now() + std::time::Duration::from_secs(2 * 60 * 60),
                scope,
            ) {
                Ok(execution) => execution,
                Err(error) => {
                    return Ok(fatal_outcome(&format!(
                        "invalid recurring turn session: {error}"
                    )));
                }
            };
        let execution_lease = self
            .agent
            .execution_registry
            .admit(execution)
            .map_err(|error| {
                StasisError::PortFailure(format!("recurring turn admission failed: {error}"))
            })?;
        let execution_context = execution_lease.context().clone();

        let result = Arc::new(Mutex::new(None));
        let sink: Arc<dyn AgentStreamSink> = Arc::new(CapturingAgentSink {
            result: result.clone(),
        });

        run_agent_turn(
            &job.id,
            request,
            &self.backend,
            self.agent.as_ref(),
            sink,
            None,
            execution_context,
            None,
            None,
        )
        .await;
        drop(execution_lease);

        let result = result
            .lock()
            .await
            .clone()
            .unwrap_or_else(|| CapturedAgentResult {
                outcome: CapturedTurnOutcome::Failed(crate::turn_failure::TurnFailure::from_debug(
                    "agent turn finished without a terminal result",
                )),
                output_text: "The scheduled turn ended without a result.".to_string(),
            });
        let text = result.output_text.clone();

        if result.outcome == CapturedTurnOutcome::Completed
            && let Some(manuscript_id) = manuscript_id.as_deref()
            && let Ok(manuscript) = build_manuscript_context(manuscript_id)
            && manuscript_wants_locus_store_on_complete(&manuscript)
            && let Err(err) =
                store_manuscript_brief_to_locus(self.agent.as_ref(), &manuscript, &text).await
        {
            eprintln!("medousa recurring_locus_store manuscript={manuscript_id} error={err}");
        }

        let diagnostics = json!({
            "provider": "medousa-agent-runtime",
            "status": match &result.outcome {
                CapturedTurnOutcome::Completed => "success",
                CapturedTurnOutcome::NeedsInput => "needs_input",
                CapturedTurnOutcome::Checkpointed => "checkpointed",
                CapturedTurnOutcome::Failed(failure) if failure.category == crate::turn_failure::TurnFailureCategory::Cancelled => "cancelled",
                CapturedTurnOutcome::Failed(_) => "failure",
            },
            "turn_outcome": result.outcome.label(),
            "job_type": RECURRING_AGENT_TURN_JOB_TYPE,
            "output_text": text,
            "failure": match &result.outcome {
                CapturedTurnOutcome::Failed(failure) => Some(failure),
                _ => None,
            },
            "policy_profile": payload.policy_profile,
            "model_hint": payload.model_hint,
            "manuscript_id": manuscript_id,
        })
        .to_string();

        Ok(job_execution_outcome(result.outcome, Some(diagnostics)))
    }
}

fn job_execution_outcome(
    outcome: CapturedTurnOutcome,
    diagnostics: Option<String>,
) -> JobExecutionOutcome {
    match outcome {
        CapturedTurnOutcome::Completed
        | CapturedTurnOutcome::NeedsInput
        | CapturedTurnOutcome::Checkpointed => JobExecutionOutcome::Success {
            output_provenance: None,
            execution_id: None,
            diagnostics,
        },
        CapturedTurnOutcome::Failed(failure) if failure.retryable => {
            JobExecutionOutcome::RetryableFailure {
                retry_after_ms: None,
                message: failure.operator_message,
                execution_id: None,
                diagnostics,
            }
        }
        CapturedTurnOutcome::Failed(failure) => JobExecutionOutcome::FatalFailure {
            message: failure.operator_message,
            execution_id: None,
            diagnostics,
        },
    }
}

async fn store_manuscript_brief_to_locus(
    agent: &TuiRuntime,
    manuscript: &crate::identity_manuscript::ManuscriptContext,
    brief_text: &str,
) -> anyhow::Result<()> {
    let session_id = manuscript
        .locus_session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow::anyhow!("manuscript locus session_id is missing"))?;
    let summary = brief_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(6)
        .collect::<Vec<_>>()
        .join(" ");
    let summary = if summary.is_empty() {
        format!("{} brief", manuscript.name)
    } else {
        summary
    };
    let node = build_scheduled_brief_sttp_node(session_id, &manuscript.id, &summary);
    let response = agent
        .memory_writer
        .store_context(&MemoryStoreRequest {
            session_id: session_id.to_string(),
            raw_node: node,
        })
        .await?;
    if !response.valid {
        anyhow::bail!(
            response
                .validation_error
                .unwrap_or_else(|| "locus store rejected brief node".to_string())
        );
    }
    eprintln!(
        "medousa recurring_locus_store manuscript={} session_id={} node_id={}",
        manuscript.id, session_id, response.node_id
    );
    Ok(())
}

fn build_scheduled_brief_sttp_node(session_id: &str, manuscript_id: &str, summary: &str) -> String {
    let timestamp = Utc::now().to_rfc3339();
    let escaped_summary = summary.replace('"', "\\\"");
    format!(
        "⊕⟨ ⏣0{{ trigger: recurring_tick, response_format: temporal_node, origin_session: \"{session_id}\", compression_depth: 1, parent_node: null, prime: {{ attractor_config: {{ stability: 0.90, friction: 0.20, logic: 0.98, autonomy: 0.85 }}, context_summary: \"{escaped_summary}\", relevant_tier: raw, retrieval_budget: 8 }} }} ⟩\n\
         ⦿⟨ ⏣0{{ timestamp: \"{timestamp}\", tier: raw, session_id: \"{session_id}\", schema_version: \"sttp-1.0\", user_avec: {{ stability: 0.90, friction: 0.20, logic: 0.98, autonomy: 0.85, psi: 2.93 }}, model_avec: {{ stability: 0.90, friction: 0.20, logic: 0.98, autonomy: 0.85, psi: 2.93 }} }} ⟩\n\
         ◈⟨ ⏣0{{ focus(.99): \"{manuscript_id} brief\", decision(.96): {{ summary(.95): \"{escaped_summary}\" }} }} ⟩\n\
         ⍉⟨ ⏣0{{ rho: 0.95, kappa: 0.94, psi: 2.93, compression_avec: {{ stability: 0.90, friction: 0.20, logic: 0.98, autonomy: 0.85, psi: 2.93 }} }} ⟩"
    )
}

fn fatal_outcome(message: &str) -> JobExecutionOutcome {
    JobExecutionOutcome::FatalFailure {
        message: message.to_string(),
        execution_id: None,
        diagnostics: Some(
            json!({
                "provider": "medousa-agent-runtime",
                "status": "failure",
                "output_text": message,
            })
            .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workshop_defaults() -> crate::session_mapping::IngestSessionRuntimeConfig {
        crate::session_mapping::IngestSessionRuntimeConfig {
            draft_provider: "openai-codex".into(),
            draft_model: "gpt-6.2-sol".into(),
            response_depth_mode: "standard".into(),
            reasoning_effort: "medium".into(),
        }
    }

    #[test]
    fn unpinned_schedule_follows_the_current_workshop_profile() {
        let payload: RecurringAgentTurnJobPayload = serde_json::from_str(
            r#"{"user_prompt":"Review services","session_id":"watch","scheduled_tool_allowlist":["cognition_runtime_query"]}"#,
        ).unwrap();
        let mut defaults = workshop_defaults();
        assert_eq!(
            payload.model_route(&defaults),
            ("openai-codex".into(), "gpt-6.2-sol".into())
        );
        defaults.draft_provider = "local".into();
        defaults.draft_model = "new-model".into();
        assert_eq!(
            payload.model_route(&defaults),
            ("local".into(), "new-model".into())
        );
    }

    #[test]
    fn schedule_preserves_explicit_routes_and_resolves_hints() {
        let defaults = workshop_defaults();
        let mut payload = build_recurring_agent_turn_payload(
            "Review services",
            "watch",
            None,
            None,
            None,
            None,
            None,
            None,
            vec![],
            None,
        );
        for hint in [None, Some("auto"), Some("gpt-6.2-sol")] {
            payload.model_hint = hint.map(str::to_owned);
            assert_eq!(
                payload.model_route(&defaults),
                ("openai-codex".into(), "gpt-6.2-sol".into())
            );
        }
        payload.model_hint = Some("openai:gpt-6.2-sol".into());
        assert_eq!(
            payload.model_route(&defaults),
            ("openai".into(), "gpt-6.2-sol".into())
        );
        payload.provider = Some("openai".into());
        payload.model = Some("gpt-4o-mini".into());
        assert_eq!(
            payload.model_route(&defaults),
            ("openai".into(), "gpt-4o-mini".into())
        );
    }

    #[tokio::test]
    async fn captured_agent_error_is_preserved_as_failure() {
        let result = Arc::new(Mutex::new(None));
        let sink = CapturingAgentSink {
            result: result.clone(),
        };

        sink.agent_error(1, "openai HTTP 429: rate limit exceeded".to_string())
            .await;

        let result = result.lock().await.clone().expect("captured result");
        assert_eq!(result.outcome.label(), "failed");
        assert_eq!(
            result.output_text,
            "The model provider is rate-limiting requests. Wait a moment and try again."
        );
        assert!(matches!(
            job_execution_outcome(result.outcome, None),
            JobExecutionOutcome::RetryableFailure { .. }
        ));
    }

    #[test]
    fn needs_input_and_checkpoint_settle_without_becoming_completed_turns() {
        for outcome in [
            CapturedTurnOutcome::NeedsInput,
            CapturedTurnOutcome::Checkpointed,
        ] {
            let label = outcome.label();
            assert!(matches!(
                job_execution_outcome(outcome, None),
                JobExecutionOutcome::Success { .. }
            ));
            assert_ne!(label, "completed");
        }
    }

    #[test]
    fn unknown_agent_error_is_a_fatal_job_failure() {
        let failure = crate::turn_failure::TurnFailure::from_debug(
            "provider returned an unexplained response",
        );
        assert_eq!(
            CapturedTurnOutcome::Failed(failure.clone()).label(),
            "fatal"
        );
        assert!(matches!(
            job_execution_outcome(CapturedTurnOutcome::Failed(failure), None),
            JobExecutionOutcome::FatalFailure { .. }
        ));
    }

    #[test]
    fn cancellation_is_not_reported_as_a_fatal_turn_outcome() {
        let failure = crate::turn_failure::TurnFailure::from_debug("turn cancelled");
        let outcome = CapturedTurnOutcome::Failed(failure);
        assert_eq!(outcome.label(), "cancelled");
        assert!(matches!(
            job_execution_outcome(outcome, None),
            JobExecutionOutcome::FatalFailure { .. }
        ));
    }

    #[test]
    fn payload_roundtrips_manuscript_metadata() {
        let payload = build_recurring_agent_turn_payload(
            "Produce today's brief.",
            "recurring-morning-brief",
            None,
            None,
            None,
            Some("openai".to_string()),
            Some("gpt-4.1".to_string()),
            Some("morning-brief".to_string()),
            vec![
                "cognition_identity_query".to_string(),
                "cognition_memory_query".to_string(),
            ],
            Some(8),
        );
        let encoded = payload.to_payload_ref().expect("encode");
        let decoded: RecurringAgentTurnJobPayload = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded.manuscript_id.as_deref(), Some("morning-brief"));
        assert_eq!(decoded.scheduled_tool_allowlist.len(), 2);
        assert_eq!(
            manuscript_id_from_recurring_payload(RECURRING_AGENT_TURN_JOB_TYPE, &encoded)
                .as_deref(),
            Some("morning-brief")
        );
    }

    #[test]
    fn manuscript_id_extractor_ignores_other_job_types() {
        assert!(
            manuscript_id_from_recurring_payload(
                "workflow.stasis.prompt",
                r#"{"manuscript_id":"x"}"#
            )
            .is_none()
        );
    }
}
