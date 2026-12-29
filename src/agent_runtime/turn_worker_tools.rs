//! Host-bus delegation tools (spawn / status / cancel).

const RESULT_PAGE_CHARS: usize = 1200;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use stasis::domain::errors::StasisError;

use crate::agent_runtime::turn_worker::{
    SpawnTurnWorkerOutput, TurnWorkRecord, TurnWorkStatus, TurnWorkerIntent, turn_worker_store,
};
use crate::semantic_values::TrimmedText;
use crate::typed_tools::{CompatOption, ToolId, medousa_tool};
use crate::workshop_contract::ExecutionTargetSelection;
use std::sync::Arc;

pub const COGNITION_SPAWN_TURN_WORKER: &str = "cognition_spawn_turn_worker";
pub const COGNITION_TURN_WORKER_STATUS: &str = "cognition_turn_worker_status";
pub const COGNITION_TURN_WORKER_CANCEL: &str = "cognition_turn_worker_cancel";
pub const COGNITION_WORKSHOP_STEER: &str = "cognition_workshop_steer";

const COGNITION_TURN_WORKER_CANCEL_ID: ToolId = ToolId::new(COGNITION_TURN_WORKER_CANCEL);
const COGNITION_TURN_WORKER_STATUS_ID: ToolId = ToolId::new(COGNITION_TURN_WORKER_STATUS);
const COGNITION_SPAWN_TURN_WORKER_ID: ToolId = ToolId::new(COGNITION_SPAWN_TURN_WORKER);
const COGNITION_WORKSHOP_STEER_ID: ToolId = ToolId::new(COGNITION_WORKSHOP_STEER);

pub use medousa_runtime::turn_control::{is_workshop_spawn_call, worker_spawn_from_invocations};

pub struct CognitionSpawnTurnWorkerTool {
    scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>,
}

impl CognitionSpawnTurnWorkerTool {
    pub fn new(scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>) -> Self {
        Self { scheduler }
    }
}

#[derive(Debug, JsonSchema)]
pub struct SpawnTurnWorkerInput {
    /// Worker profile: memory.avec_calibrate | memory.context | research | general
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) intent: CompatOption<String>,
    /// Focused task for the worker: capability id, module.op, URLs, and constraints. Include what the host already resolved so the worker does not rediscover.
    #[schemars(required, with = "String")]
    pub(crate) task: CompatOption<String>,
    /// Short message for the user while the worker runs
    #[schemars(required, with = "String")]
    pub(crate) user_ack: CompatOption<String>,
    /// Optional YAML specialty (voice, tools, worker intent, spec.worker.stage_role, spec.worker.model_hint).
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) manuscript_id: CompatOption<String>,
    /// Optional StageRoutingMatrix role (extractor, verifier, chunker, …)
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) stage_role: CompatOption<String>,
    /// Optional provider:model. Omit to follow stage routing and host preferences.
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) model_hint: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) reasoning_effort: CompatOption<String>,
    /// Optional execution placement. Omitted keeps work on the parent runtime.
    #[serde(default)]
    #[schemars(
        with = "ExecutionTargetSelection",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) execution_target: CompatOption<ExecutionTargetSelection>,
    /// Optional subset of opaque ids advertised in MEDOUSA_ELIGIBLE_WORLDS.
    /// Never pass driver, URL, host, or transport identifiers here.
    #[serde(default)]
    pub(crate) world_ids: Vec<String>,
}

impl<'de> Deserialize<'de> for SpawnTurnWorkerInput {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct WireInput {
            #[serde(default)]
            intent: CompatOption<String>,
            #[serde(default)]
            task: CompatOption<String>,
            #[serde(default)]
            user_ack: CompatOption<String>,
            #[serde(default)]
            manuscript_id: CompatOption<String>,
            #[serde(default)]
            stage_role: CompatOption<String>,
            #[serde(default)]
            model_hint: CompatOption<String>,
            #[serde(default)]
            reasoning_effort: CompatOption<String>,
            #[serde(default)]
            execution_target: CompatOption<ExecutionTargetSelection>,
            #[serde(default)]
            world_ids: Vec<String>,
        }

        let input = WireInput::deserialize(deserializer)?;
        Ok(Self {
            intent: input.intent,
            task: input.task,
            user_ack: input.user_ack,
            manuscript_id: input.manuscript_id,
            stage_role: input.stage_role,
            model_hint: input.model_hint,
            reasoning_effort: input.reasoning_effort,
            execution_target: input.execution_target,
            world_ids: input.world_ids,
        })
    }
}

#[derive(Debug)]
struct SpawnTurnWorkerCommand {
    explicit_intent: Option<TurnWorkerIntent>,
    task: String,
    user_ack: String,
    manuscript_id: Option<String>,
    stage_role: Option<String>,
    model_hint: Option<String>,
    reasoning_effort: Option<String>,
    execution_target: Option<ExecutionTargetSelection>,
    world_ids: Vec<String>,
}

pub(crate) fn invalid_spawn_input(reason: impl Into<String>) -> StasisError {
    medousa_runtime::tool_loop::reject_tool_input(COGNITION_SPAWN_TURN_WORKER, reason)
}

impl TryFrom<SpawnTurnWorkerInput> for SpawnTurnWorkerCommand {
    type Error = StasisError;

    fn try_from(input: SpawnTurnWorkerInput) -> Result<Self, Self::Error> {
        let explicit_intent = input
            .intent
            .into_option()
            .and_then(|value| TrimmedText::new(value).ok().map(TrimmedText::into_string))
            .map(|raw| {
                TurnWorkerIntent::parse(&raw).ok_or_else(|| {
                    invalid_spawn_input(format!(
                        "cognition_spawn_turn_worker: unknown intent '{raw}'"
                    ))
                })
            })
            .transpose()?;
        let task = required_worker_text(input.task.into_option(), "task")?;
        let user_ack = required_worker_text(input.user_ack.into_option(), "user_ack")?;

        Ok(Self {
            explicit_intent,
            task,
            user_ack,
            manuscript_id: optional_worker_text(input.manuscript_id.into_option()),
            stage_role: optional_worker_text(input.stage_role.into_option()),
            model_hint: optional_worker_text(input.model_hint.into_option()),
            reasoning_effort: optional_worker_text(input.reasoning_effort.into_option()),
            execution_target: input.execution_target.into_option(),
            world_ids: input.world_ids,
        })
    }
}

fn required_worker_text(value: Option<String>, field: &str) -> Result<String, StasisError> {
    TrimmedText::new(value.unwrap_or_default())
        .map(TrimmedText::into_string)
        .map_err(|_| {
            invalid_spawn_input(format!("cognition_spawn_turn_worker: {field} is required"))
        })
}

fn optional_worker_text(value: Option<String>) -> Option<String> {
    value.and_then(|value| TrimmedText::new(value).ok().map(TrimmedText::into_string))
}

#[medousa_tool(id = COGNITION_SPAWN_TURN_WORKER_ID)]
impl CognitionSpawnTurnWorkerTool {
    /// Delegate heavy work to a background turn worker (web/Grapheme execution, memory rituals). Returns immediately with user_ack; the worker runs tools with a focused policy, then results return to the host so it can answer. Intents: memory.avec_calibrate | memory.context | research | general. Optional manuscript_id loads a YAML specialty (voice, tool allowlist, identity pins, OpenShell/skill tools). Manuscript spec.worker.stage_role selects a StageRoutingMatrix route (extractor, verifier, …); spec.worker.model_hint overrides provider/model. Spawn-time stage_role/model_hint win over manuscript defaults. Prefer omitting model_hint (or set model_hint=auto) so workshop StageRoutingMatrix / host preferences choose provider+model. Use provider:model and reasoning_effort to select a supported worker configuration within the user’s preferences. Bare model ids infer the provider when unambiguous; otherwise they inherit the host turn provider — never the process default. Use manuscript_id=echo-skill or openshell-researcher for sandbox script execution. Put resolved capability/module/op and any host evidence into task — workers do not see parent chat.
    pub(crate) async fn invoke_typed(
        &self,
        input: SpawnTurnWorkerInput,
    ) -> stasis::prelude::Result<SpawnTurnWorkerOutput> {
        let command = SpawnTurnWorkerCommand::try_from(input)?;
        let manuscript = command
            .manuscript_id
            .as_deref()
            .map(crate::identity_manuscript::build_manuscript_context)
            .transpose()
            .map_err(|err| invalid_spawn_input(err.to_string()))?;

        let intent = match (
            command.explicit_intent,
            manuscript
                .as_ref()
                .and_then(|ctx| ctx.worker_intent.as_deref()),
        ) {
            (Some(intent), _) => intent,
            (None, Some(ms_intent)) => TurnWorkerIntent::parse(ms_intent).ok_or_else(|| {
                invalid_spawn_input(format!(
                    "cognition_spawn_turn_worker: manuscript worker intent '{ms_intent}' is invalid"
                ))
            })?,
            (None, None) => {
                return Err(invalid_spawn_input(
                    "cognition_spawn_turn_worker: intent is required (or provide manuscript_id with spec.worker.intent)",
                ));
            }
        };

        self.scheduler
            .spawn_worker(
                intent,
                &command.task,
                &command.user_ack,
                None,
                manuscript,
                command.stage_role.as_deref(),
                command.model_hint.as_deref(),
                command.reasoning_effort.as_deref(),
                command.execution_target,
                &command.world_ids,
            )
            .await
    }
}

async fn active_control_session(
    scheduler: &crate::agent_runtime::turn_worker::TurnWorkerScheduler,
) -> Option<String> {
    if let Some(context) = super::execution_context::active_turn_execution_context() {
        return Some(context.session_id().to_string());
    }
    scheduler.active_bus_session_id().await
}

pub struct CognitionTurnWorkerStatusTool {
    scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>,
}

impl CognitionTurnWorkerStatusTool {
    pub fn new(scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>) -> Self {
        Self { scheduler }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TurnWorkerStatusInput {
    /// Character offset into one worker's result. Continue using result_next_offset.
    #[serde(default)]
    pub(crate) result_offset: usize,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) work_id: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) session_id: CompatOption<String>,
}

/// Model-facing control receipt. Full records remain available through workspace cards.
#[derive(Debug, Serialize, JsonSchema)]
pub struct TurnWorkerSummary {
    pub provider: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub work_id: String,
    pub session_id: String,
    pub intent: String,
    #[schemars(with = "String")]
    pub status: TurnWorkStatus,
    pub task_prompt: String,
    pub result_text: Option<String>,
    pub result_offset: usize,
    pub result_total_chars: usize,
    pub result_next_offset: Option<usize>,
    pub error: Option<String>,
    pub termination_reason: Option<String>,
    pub updated_at: String,
}

impl From<TurnWorkRecord> for TurnWorkerSummary {
    fn from(record: TurnWorkRecord) -> Self {
        Self::from_record(record, 0)
    }
}

impl TurnWorkerSummary {
    fn from_record(record: TurnWorkRecord, offset: usize) -> Self {
        fn bounded(value: &str) -> String {
            let mut chars = value.chars();
            let mut text: String = chars.by_ref().take(RESULT_PAGE_CHARS).collect();
            if chars.next().is_some() {
                text.push('…');
            }
            text
        }
        let result_total_chars = record
            .result_text
            .as_deref()
            .map_or(0, |text| text.chars().count());
        let result_offset = offset.min(result_total_chars);
        let result_end = result_offset
            .saturating_add(RESULT_PAGE_CHARS)
            .min(result_total_chars);
        let result_text = record.result_text.as_deref().map(|text| {
            text.chars()
                .skip(result_offset)
                .take(RESULT_PAGE_CHARS)
                .collect()
        });
        Self {
            reasoning_effort: record
                .reasoning_effort()
                .and_then(crate::reasoning_effort::normalize_reasoning_effort),
            provider: record.provider,
            model: record.model,
            work_id: record.work_id,
            session_id: record.session_id,
            intent: record.intent,
            status: record.status,
            task_prompt: bounded(&record.task_prompt),
            result_text,
            result_offset,
            result_total_chars,
            result_next_offset: (result_end < result_total_chars).then_some(result_end),
            error: record.error.as_deref().map(bounded),
            termination_reason: record.termination_reason,
            updated_at: record.updated_at.to_rfc3339(),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum TurnWorkerStatusOutput {
    Record {
        ok: bool,
        #[schemars(with = "serde_json::Value")]
        record: Box<TurnWorkerSummary>,
    },
    List {
        ok: bool,
        session_id: String,
        active_count: usize,
        #[schemars(with = "Vec<serde_json::Value>")]
        records: Vec<TurnWorkerSummary>,
    },
}

#[medousa_tool(id = COGNITION_TURN_WORKER_STATUS_ID)]
impl CognitionTurnWorkerStatusTool {
    /// List or fetch status of background turn workers. On an active host turn, omit session_id to use the current session.
    pub(crate) async fn invoke_typed(
        &self,
        input: TurnWorkerStatusInput,
    ) -> stasis::prelude::Result<TurnWorkerStatusOutput> {
        let store = turn_worker_store();
        let work_id = input.work_id.into_option();
        if let Some(work_id) = work_id.as_deref() {
            let record = store
                .get(work_id)
                .ok_or_else(|| StasisError::PortFailure(format!("work_id not found: {work_id}")))?;
            return Ok(TurnWorkerStatusOutput::Record {
                ok: true,
                record: Box::new(TurnWorkerSummary::from_record(record, input.result_offset)),
            });
        }
        if input.result_offset != 0 {
            return Err(StasisError::PortFailure(
                "workshop.status: result_offset requires work_id".into(),
            ));
        }
        let session_id = match input
            .session_id
            .into_option()
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(session_id) => session_id.to_string(),
            None => active_control_session(&self.scheduler).await
                .ok_or_else(|| {
                    StasisError::PortFailure(
                        "cognition_turn_worker_status: session_id required when no host turn is active"
                            .to_string(),
                    )
                })?,
        };
        let records = store.list_for_session(&session_id);
        // Listing status is discovery, not deliberate receipt intake.
        let active = records
            .iter()
            .filter(|record| {
                matches!(
                    record.status,
                    TurnWorkStatus::Pending | TurnWorkStatus::Running
                )
            })
            .count();
        Ok(TurnWorkerStatusOutput::List {
            ok: true,
            session_id,
            active_count: active,
            records: records.into_iter().map(Into::into).collect(),
        })
    }
}

pub struct CognitionTurnWorkerCancelTool {
    scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>,
}

impl CognitionTurnWorkerCancelTool {
    pub fn new(scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>) -> Self {
        Self { scheduler }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TurnWorkerCancelInput {
    pub work_id: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TurnWorkerCancelOutput {
    pub ok: bool,
    /// Compact control summary; full transcript remains in workspace history.
    #[schemars(with = "serde_json::Value")]
    pub record: TurnWorkerSummary,
}

#[medousa_tool(id = COGNITION_TURN_WORKER_CANCEL_ID)]
impl CognitionTurnWorkerCancelTool {
    /// Cancel an exact worker generation owned by the active host session (best-effort; in-flight worker may still finish).
    pub(crate) async fn invoke_typed(
        &self,
        input: TurnWorkerCancelInput,
    ) -> stasis::prelude::Result<TurnWorkerCancelOutput> {
        let work_id = input.work_id.trim();
        if work_id.is_empty() {
            return Err(medousa_runtime::tool_loop::reject_tool_input(
                COGNITION_TURN_WORKER_CANCEL,
                "cognition_turn_worker_cancel: work_id required".to_string(),
            ));
        }
        let session_id = active_control_session(&self.scheduler)
            .await
            .ok_or_else(|| {
                medousa_runtime::tool_loop::reject_tool_input(
                    COGNITION_TURN_WORKER_CANCEL,
                    "cognition_turn_worker_cancel: no active host turn session".to_string(),
                )
            })?;
        let store = turn_worker_store();
        let updated = store.cancel_exact(&session_id, work_id).map_err(|error| {
            use crate::agent_runtime::turn_worker::TurnWorkerMutationError;
            let message = match error {
                TurnWorkerMutationError::MissingWork => format!("work_id not found: {work_id}"),
                TurnWorkerMutationError::ForeignSession => {
                    format!("work_id does not belong to active session: {work_id}")
                }
                TurnWorkerMutationError::SessionDeleting => {
                    format!("session is being deleted: {session_id}")
                }
                TurnWorkerMutationError::Persistence(message) => {
                    return StasisError::PortFailure(format!(
                        "worker cancellation could not be persisted: {message}"
                    ));
                }
            };
            medousa_runtime::tool_loop::reject_tool_input(COGNITION_TURN_WORKER_CANCEL, message)
        })?;
        Ok(TurnWorkerCancelOutput {
            ok: true,
            record: updated.into(),
        })
    }
}

pub struct CognitionWorkshopSteerTool {
    scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>,
}

impl CognitionWorkshopSteerTool {
    pub fn new(scheduler: Arc<crate::agent_runtime::turn_worker::TurnWorkerScheduler>) -> Self {
        Self { scheduler }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WorkshopSteerInput {
    /// Exact active local worker generation returned by workshop.spawn/status.
    pub(crate) work_id: String,
    /// Steer text for the exact local worker
    pub(crate) message: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum WorkshopSteerOutput {
    Failure {
        ok: bool,
        error: String,
    },
    Queued {
        ok: bool,
        work_id: String,
        queued: usize,
        speaker_profile_id: Option<String>,
    },
}

impl WorkshopSteerOutput {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Queued { .. })
    }
}

#[medousa_tool(id = COGNITION_WORKSHOP_STEER_ID)]
impl CognitionWorkshopSteerTool {
    /// Forward guidance to an exact active worker owned by this session (parallel or bound). Terminal native Coder chats require a fresh peer handoff, not steering.
    pub(crate) async fn invoke_typed(
        &self,
        input: WorkshopSteerInput,
    ) -> stasis::prelude::Result<WorkshopSteerOutput> {
        let message = input.message.trim();
        if message.is_empty() {
            return Err(medousa_runtime::tool_loop::reject_tool_input(
                COGNITION_WORKSHOP_STEER,
                "cognition_workshop_steer: message required".to_string(),
            ));
        }
        let session_id = active_control_session(&self.scheduler)
            .await
            .ok_or_else(|| {
                medousa_runtime::tool_loop::reject_tool_input(
                    COGNITION_WORKSHOP_STEER,
                    "cognition_workshop_steer: no active host turn session".to_string(),
                )
            })?;
        let speaker = crate::user_profiles::resolve_workshop_identity_user_id();
        steer_local_worker_for_session(&session_id, &input.work_id, message, Some(speaker), true)
            .await
    }
}

pub async fn steer_bound_workshop_for_session(
    session_id: &str,
    work_id: &str,
    message: &str,
    speaker_profile_id: Option<String>,
) -> stasis::prelude::Result<WorkshopSteerOutput> {
    steer_local_worker_for_session(session_id, work_id, message, speaker_profile_id, false).await
}

async fn steer_local_worker_for_session(
    session_id: &str,
    work_id: &str,
    message: &str,
    speaker_profile_id: Option<String>,
    include_parallel: bool,
) -> stasis::prelude::Result<WorkshopSteerOutput> {
    let store = turn_worker_store();
    let speaker = speaker_profile_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(profile_id) = speaker.as_deref()
        && let Some(row) = crate::shared_session_catalog::get_shared_row(session_id)
        && !row.includes_member(profile_id)
    {
        return Ok(WorkshopSteerOutput::Failure {
            ok: false,
            error: "speaker is not a member of this shared room".to_string(),
        });
    }

    let mutation = if include_parallel {
        store.push_worker_steer_exact(
            session_id,
            work_id.trim(),
            message.to_string(),
            speaker.clone(),
        )
    } else {
        store.push_steer_exact(
            session_id,
            work_id.trim(),
            message.to_string(),
            speaker.clone(),
        )
    };
    let updated = match mutation {
        Ok(updated) => updated,
        Err(crate::agent_runtime::turn_worker::BoundWorkshopMutationError::StaleGeneration {
            active_work_id,
        }) => {
            return Ok(WorkshopSteerOutput::Failure {
                ok: false,
                error: if include_parallel {
                    "work_id is not an active local worker owned by this session; use peer discovery/handoff for terminal native Coder chats".to_string()
                } else {
                    active_work_id.map_or_else(
                        || "no active bound workshop for session".to_string(),
                        |active| format!("stale workshop generation; active work_id is {active}"),
                    )
                },
            });
        }
        Err(error) => {
            return Err(StasisError::PortFailure(format!(
                "failed to queue steer message: {error:?}"
            )));
        }
    };

    // Bound work shares the host transcript. Parallel peer guidance stays in
    // its durable steer history, rather than inventing a new principal turn.
    if updated.disposition == super::turn_worker::TurnWorkDisposition::Bound {
        let turn = crate::turn_parts::user_conversation_turn_with_media_and_speaker(
            message,
            &[],
            speaker.as_deref(),
        );
        crate::session_writer::persist_turn(session_id, turn, None)
            .await
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
    }

    Ok(WorkshopSteerOutput::Queued {
        ok: true,
        work_id: updated.work_id,
        queued: updated.steer_messages.len(),
        speaker_profile_id: speaker,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_summary_excludes_worker_transcript_and_bounds_text() {
        let record: TurnWorkRecord = serde_json::from_value(serde_json::json!({
            "work_id":"worker-1", "session_id":"session-1", "intent":"coder",
            "task_prompt":"x".repeat(10000), "status":"running", "tool_names":[],
            "user_ack":"peer is reviewing", "provider":"test", "model":"test",
            "response_depth_mode":"standard", "result_text":"y".repeat(10000),
            "live_thinking":"private transcript", "live_output":"bulky output",
            "created_at":"2026-09-08T00:00:00Z", "updated_at":"2026-09-08T00:00:00Z"
        }))
        .unwrap();
        let second_page = TurnWorkerSummary::from_record(record.clone(), 1200);
        assert_eq!(second_page.result_offset, 1200);
        assert_eq!(second_page.result_next_offset, Some(2400));
        assert_eq!(
            second_page.result_text.as_deref(),
            Some("y".repeat(1200).as_str())
        );
        let summary = serde_json::to_value(TurnWorkerSummary::from(record)).unwrap();
        assert_eq!(summary["work_id"], "worker-1");
        assert_eq!(summary["status"], "running");
        assert_eq!(summary["result_next_offset"], 1200);
        assert_eq!(summary["result_total_chars"], 10000);
        assert!(summary["task_prompt"].as_str().unwrap().chars().count() <= 1201);
        assert!(summary.to_string().len() < 4000);
        for field in [
            "live_thinking",
            "live_output",
            "handoff_capsule",
            "live_tool_activity",
        ] {
            assert!(summary.get(field).is_none());
        }
    }

    #[test]
    fn worker_result_pages_reassemble_unicode_exactly() {
        let text = "é🦀".repeat(1800);
        let record: TurnWorkRecord = serde_json::from_value(serde_json::json!({
            "work_id":"worker-1", "session_id":"session-1", "intent":"coder",
            "task_prompt":"Review", "status":"completed", "tool_names":[],
            "user_ack":"peer is reviewing", "provider":"test", "model":"test",
            "response_depth_mode":"standard", "result_text":text,
            "created_at":"2026-09-08T00:00:00Z", "updated_at":"2026-09-08T00:00:00Z"
        }))
        .unwrap();
        let mut offset = 0;
        let mut reconstructed = String::new();
        loop {
            let page = TurnWorkerSummary::from_record(record.clone(), offset);
            reconstructed.push_str(page.result_text.as_deref().unwrap());
            match page.result_next_offset {
                Some(next) => offset = next,
                None => break,
            }
        }
        assert_eq!(reconstructed, text);
        let end = TurnWorkerSummary::from_record(record, usize::MAX);
        assert_eq!(end.result_text.as_deref(), Some(""));
        assert!(end.result_next_offset.is_none());
    }

    #[test]
    fn spawn_command_parses_intent_and_normalizes_identifiers() {
        let command = SpawnTurnWorkerCommand::try_from(SpawnTurnWorkerInput {
            intent: Some("  research  ".to_string()).into(),
            task: Some("  inspect the feed  ".to_string()).into(),
            user_ack: Some("  I am on it  ".to_string()).into(),
            manuscript_id: Some("  research-specialist  ".to_string()).into(),
            stage_role: Some("  verifier  ".to_string()).into(),
            model_hint: Some("  auto  ".to_string()).into(),
            reasoning_effort: Some("  medium ".to_owned()).into(),
            execution_target: Some(ExecutionTargetSelection::SameAsParent).into(),
            world_ids: vec!["world:browser:test".to_string()],
        })
        .expect("spawn command");

        assert_eq!(command.explicit_intent, Some(TurnWorkerIntent::Research));
        assert_eq!(command.task, "inspect the feed");
        assert_eq!(command.user_ack, "I am on it");
        assert_eq!(
            command.manuscript_id.as_deref(),
            Some("research-specialist")
        );
        assert_eq!(command.stage_role.as_deref(), Some("verifier"));
        assert_eq!(command.model_hint.as_deref(), Some("auto"));
        assert_eq!(command.reasoning_effort.as_deref(), Some("medium"));
        assert_eq!(command.world_ids, ["world:browser:test"]);
    }

    #[test]
    fn spawn_command_rejects_blank_required_text_and_unknown_intent() {
        let blank = SpawnTurnWorkerCommand::try_from(SpawnTurnWorkerInput {
            intent: Some("general".to_string()).into(),
            task: Some(" ".to_string()).into(),
            user_ack: Some("ack".to_string()).into(),
            manuscript_id: None.into(),
            stage_role: None.into(),
            model_hint: None.into(),
            reasoning_effort: None.into(),
            execution_target: None.into(),
            world_ids: Vec::new(),
        })
        .unwrap_err();
        assert!(blank.to_string().contains("task is required"));

        let unknown = SpawnTurnWorkerCommand::try_from(SpawnTurnWorkerInput {
            intent: Some("unknown".to_string()).into(),
            task: Some("task".to_string()).into(),
            user_ack: Some("ack".to_string()).into(),
            manuscript_id: None.into(),
            stage_role: None.into(),
            model_hint: None.into(),
            reasoning_effort: None.into(),
            execution_target: None.into(),
            world_ids: Vec::new(),
        })
        .unwrap_err();
        assert!(unknown.to_string().contains("unknown intent 'unknown'"));
    }

    #[test]
    fn worker_wire_optionals_remain_lenient_for_legacy_values() {
        let spawn: SpawnTurnWorkerInput = serde_json::from_value(serde_json::json!({
            "intent": 42,
            "task": false,
            "user_ack": [],
            "manuscript_id": 9,
            "stage_role": {},
            "model_hint": null,
        }))
        .expect("spawn input");
        assert!(spawn.intent.into_option().is_none());
        assert!(spawn.task.into_option().is_none());
        assert!(spawn.user_ack.into_option().is_none());
        assert!(spawn.manuscript_id.into_option().is_none());
        assert!(spawn.stage_role.into_option().is_none());
        assert!(spawn.model_hint.into_option().is_none());

        let status: TurnWorkerStatusInput = serde_json::from_value(serde_json::json!({
            "work_id": 42,
            "session_id": false,
        }))
        .expect("status input");
        assert!(status.work_id.into_option().is_none());
        assert!(status.session_id.into_option().is_none());
    }
}
