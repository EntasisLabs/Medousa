//! Workspace card mutations — cancel, retry, vault associations (Phase W3).

use std::sync::Arc;

#[cfg(test)]
use chrono::Utc;
use stasis::application::runtime::runtime_factory::RuntimeComposition;
use stasis::domain::runtime::job::JobState;
use stasis::sdk::runtime_sdk::RuntimeSdk;

use crate::agent_runtime::turn_worker::{TurnWorkStatus, turn_worker_store};
use crate::daemon_api::{
    ReplayAndResumeResponse, WorkCardDetail, WorkCardKind, WorkspaceCardActionResponse,
};
use crate::runtime_composition_ext::RuntimeCompositionExt;
use crate::turn_continuation;
use crate::workspace::ask_job_store::ask_job_store;
use crate::workspace::event::event_for_vault_link;
use crate::workspace::service::WorkspaceService;
use crate::workspace::store::workspace_store;

#[derive(Debug)]
pub enum CardActionError {
    NotFound,
    NotActionable(String),
    Internal(String),
}

impl std::fmt::Display for CardActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl CardActionError {
    pub fn message(&self) -> String {
        match self {
            Self::NotFound => "card not found".to_string(),
            Self::NotActionable(reason) => reason.clone(),
            Self::Internal(reason) => reason.clone(),
        }
    }
}

pub fn normalize_vault_path(raw: &str) -> Result<String, CardActionError> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return Err(CardActionError::NotActionable(
            "vault_path is required".to_string(),
        ));
    }
    if trimmed.contains("..") {
        return Err(CardActionError::NotActionable(
            "vault_path must not contain '..'".to_string(),
        ));
    }
    if trimmed.contains('\\') {
        return Err(CardActionError::NotActionable(
            "vault_path must use forward slashes".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub async fn cancel_card(
    runtime: Arc<RuntimeComposition>,
    card_id: &str,
) -> Result<WorkspaceCardActionResponse, CardActionError> {
    let card_id = card_id.trim();
    if card_id.is_empty() {
        return Err(CardActionError::NotActionable(
            "card_id is required".to_string(),
        ));
    }

    let detail = resolve_card_detail(runtime.clone(), card_id).await?;
    let (ok, message, job_id) = match detail.kind {
        WorkCardKind::TurnWorker => {
            let work_id = detail.work_id.clone().ok_or_else(|| {
                CardActionError::NotActionable("turn worker card missing work_id".to_string())
            })?;
            let session_id = detail.session_id.as_deref().ok_or_else(|| {
                CardActionError::NotActionable("turn worker card missing session_id".to_string())
            })?;
            let result = cancel_turn_worker(&turn_worker_store(), session_id, &work_id)?;
            if result.0 {
                crate::workspace::persist::flush_persist_writer()
                    .await
                    .map_err(|error| CardActionError::Internal(format!(
                        "cancellation was requested but its state could not be durably saved: {error}"
                    )))?;
            }
            result
        }
        WorkCardKind::StasisJob => {
            let job_id = detail.job_id.clone().ok_or_else(|| {
                CardActionError::NotActionable("job card missing job_id".to_string())
            })?;
            let ok = cancel_runtime_job(runtime.as_ref(), &job_id).await;
            let message = if ok {
                format!("job {job_id} cancelled")
            } else {
                format!(
                    "job {job_id} is not cancelable (only enqueued or leased jobs can be canceled)"
                )
            };
            (ok, message, Some(job_id))
        }
        WorkCardKind::AskJob => {
            let job_id = detail.job_id.clone().ok_or_else(|| {
                CardActionError::NotActionable("ask card missing job_id".to_string())
            })?;
            let canceled = ask_job_store()
                .try_mark_canceled(&job_id)
                .map_err(|error| CardActionError::Internal(error.to_string()))?;
            if canceled {
                crate::workspace::persist::flush_persist_writer()
                    .await
                    .map_err(|error| CardActionError::Internal(format!(
                        "cancellation was requested but its state could not be durably saved: {error}"
                    )))?;
            }
            let message = if canceled {
                format!("ask {job_id} canceled")
            } else {
                format!("ask {job_id} is not cancelable")
            };
            (canceled, message, Some(job_id))
        }
        other => {
            return Err(CardActionError::NotActionable(format!(
                "cancel not supported for card kind {other:?}"
            )));
        }
    };

    WorkspaceService::refresh_now(runtime.as_ref()).await;
    Ok(WorkspaceCardActionResponse {
        workspace_revision: workspace_store().revision(),
        card_id: card_id.to_string(),
        action: "cancel".to_string(),
        ok,
        message,
        job_id,
        replayed: None,
        job_succeeded: None,
        associations: None,
    })
}

fn cancel_turn_worker(
    store: &crate::agent_runtime::turn_worker::TurnWorkerStore,
    session_id: &str,
    work_id: &str,
) -> Result<(bool, String, Option<String>), CardActionError> {
    let updated = store
        .cancel_exact(session_id, work_id)
        .map_err(|error| match error {
            crate::agent_runtime::turn_worker::TurnWorkerMutationError::MissingWork => {
                CardActionError::NotFound
            }
            other => {
                CardActionError::Internal(format!("turn worker cancellation failed: {other:?}"))
            }
        })?;

    let ok = updated.status == TurnWorkStatus::Cancelled;
    let message = if ok {
        format!("turn worker {work_id} cancelled")
    } else {
        format!(
            "turn worker {work_id} is not cancelable in state {:?}",
            updated.status
        )
    };
    Ok((ok, message, None))
}

async fn cancel_runtime_job(runtime: &RuntimeComposition, job_id: &str) -> bool {
    let Some(job) = runtime.get_job(job_id).await.ok().flatten() else {
        return false;
    };

    let cancelable = matches!(job.state, JobState::Enqueued | JobState::Leased);
    if !cancelable {
        return false;
    }

    matches!(
        stasis::prelude::RuntimeSdk::new(runtime.clone())
            .cancel_if(
                &job.id,
                job.incarnation,
                &[JobState::Enqueued, JobState::Leased]
            )
            .await,
        Ok(stasis::domain::runtime::job::CancelOutcome::Committed(_))
    )
}

pub async fn archive_card(
    runtime: Arc<RuntimeComposition>,
    card_id: &str,
    purge_output: bool,
) -> Result<WorkspaceCardActionResponse, CardActionError> {
    let card_id = card_id.trim();
    if card_id.is_empty() {
        return Err(CardActionError::NotActionable(
            "card_id is required".to_string(),
        ));
    }

    let detail = resolve_card_detail(runtime.clone(), card_id).await?;
    let (ok, message, job_id) = match detail.kind {
        WorkCardKind::TurnWorker => {
            let work_id = detail.work_id.clone().ok_or_else(|| {
                CardActionError::NotActionable("turn worker card missing work_id".to_string())
            })?;
            turn_worker_store()
                .try_archive(&work_id, purge_output)
                .map_err(|error| CardActionError::Internal(error.to_string()))?
                .ok_or(CardActionError::NotFound)?;
            crate::workspace::persist::flush_persist_writer()
                .await
                .map_err(|error| CardActionError::Internal(error.to_string()))?;
            (true, format!("turn worker {work_id} archived"), None)
        }
        WorkCardKind::AskJob => {
            let job_id = detail.job_id.clone().ok_or_else(|| {
                CardActionError::NotActionable("ask card missing job_id".to_string())
            })?;
            ask_job_store()
                .try_archive(&job_id, purge_output)
                .map_err(|error| CardActionError::Internal(error.to_string()))?
                .ok_or(CardActionError::NotFound)?;
            crate::workspace::persist::flush_persist_writer()
                .await
                .map_err(|error| CardActionError::Internal(error.to_string()))?;
            (true, format!("ask {job_id} archived"), Some(job_id))
        }
        other => {
            return Err(CardActionError::NotActionable(format!(
                "archive not supported for card kind {other:?}"
            )));
        }
    };

    WorkspaceService::refresh_now(runtime.as_ref()).await;
    Ok(WorkspaceCardActionResponse {
        workspace_revision: workspace_store().revision(),
        card_id: card_id.to_string(),
        action: "archive".to_string(),
        ok,
        message,
        job_id,
        replayed: None,
        job_succeeded: None,
        associations: None,
    })
}

pub async fn retry_card(
    runtime: Arc<RuntimeComposition>,
    card_id: &str,
    worker_id: &str,
) -> Result<WorkspaceCardActionResponse, CardActionError> {
    let card_id = card_id.trim();
    if card_id.is_empty() {
        return Err(CardActionError::NotActionable(
            "card_id is required".to_string(),
        ));
    }

    let detail = resolve_card_detail(runtime.clone(), card_id).await?;
    if detail.kind != WorkCardKind::StasisJob {
        return Err(CardActionError::NotActionable(
            "retry is only supported for Stasis job cards".to_string(),
        ));
    }

    let job_id = detail
        .job_id
        .clone()
        .ok_or_else(|| CardActionError::NotActionable("job card missing job_id".to_string()))?;

    let replay = replay_runtime_job(runtime.clone(), &job_id, worker_id)
        .await
        .map_err(|err| CardActionError::Internal(err.to_string()))?;

    WorkspaceService::refresh_now(runtime.as_ref()).await;
    Ok(WorkspaceCardActionResponse {
        workspace_revision: workspace_store().revision(),
        card_id: card_id.to_string(),
        action: "retry".to_string(),
        ok: replay.replayed,
        message: replay.message.clone(),
        job_id: Some(replay.job_id),
        replayed: Some(replay.replayed),
        job_succeeded: Some(replay.job_succeeded),
        associations: None,
    })
}

pub async fn replay_runtime_job(
    runtime: Arc<RuntimeComposition>,
    job_id: &str,
    worker_id: &str,
) -> anyhow::Result<ReplayAndResumeResponse> {
    let job_id = job_id.trim().to_string();
    if job_id.is_empty() {
        anyhow::bail!("job_id is required");
    }

    let replayed = turn_continuation::replay_dead_letter_job(runtime.as_ref(), &job_id).await?;
    if !replayed {
        return Ok(ReplayAndResumeResponse {
            job_id,
            replayed: false,
            job_succeeded: false,
            agent_turn_resumed: false,
            message: "job is not in dead_letter state or does not exist".to_string(),
        });
    }

    let sdk = RuntimeSdk::new(runtime.as_ref().clone());
    for _ in 0..8 {
        let _ = sdk.process_once("default", worker_id).await;
        if job_succeeded(runtime.as_ref(), &job_id).await {
            break;
        }
    }
    let _ = sdk.publish_pending_events(50).await;

    let succeeded = job_succeeded(runtime.as_ref(), &job_id).await;
    let message = if !succeeded {
        "job replayed from dead_letter but did not reach succeeded state".to_string()
    } else {
        "job replayed and succeeded".to_string()
    };

    Ok(ReplayAndResumeResponse {
        job_id,
        replayed: true,
        job_succeeded: succeeded,
        agent_turn_resumed: false,
        message,
    })
}

pub async fn link_vault_card(
    card_id: &str,
    vault_path: &str,
) -> Result<WorkspaceCardActionResponse, CardActionError> {
    let card_id = card_id.trim();
    if card_id.is_empty() {
        return Err(CardActionError::NotActionable(
            "card_id is required".to_string(),
        ));
    }

    let path = normalize_vault_path(vault_path)
        .map_err(|err| CardActionError::NotActionable(err.to_string()))?;
    if !crate::vault::store::vault_store().note_exists(&path) {
        return Err(CardActionError::NotActionable(format!(
            "vault note not found: {path}"
        )));
    }
    let event = event_for_vault_link(card_id, &path);
    workspace_store()
        .link_vault_association(card_id, path.clone(), event)
        .map_err(|error| CardActionError::Internal(error.to_string()))?;
    crate::workspace::persist::flush_persist_writer()
        .await
        .map_err(|error| CardActionError::Internal(error.to_string()))?;

    let associations = workspace_store().associations(card_id);
    Ok(WorkspaceCardActionResponse {
        workspace_revision: workspace_store().revision(),
        card_id: card_id.to_string(),
        action: "link-vault".to_string(),
        ok: true,
        message: format!("linked vault note {path}"),
        job_id: None,
        replayed: None,
        job_succeeded: None,
        associations: Some(associations),
    })
}

async fn resolve_card_detail(
    runtime: Arc<RuntimeComposition>,
    card_id: &str,
) -> Result<WorkCardDetail, CardActionError> {
    WorkspaceService::get_card_detail(runtime, card_id)
        .await
        .map_err(|err| CardActionError::Internal(err.to_string()))?
        .ok_or(CardActionError::NotFound)
}

async fn job_succeeded(runtime: &RuntimeComposition, job_id: &str) -> bool {
    runtime
        .get_job(job_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|job| job.state == JobState::Succeeded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_runtime::turn_worker::{TurnWorkRecord, TurnWorkerStore};

    #[test]
    fn normalize_vault_path_rejects_traversal() {
        assert!(normalize_vault_path("../secret").is_err());
        assert!(normalize_vault_path("journal/2026-05-30.md").is_ok());
    }

    #[test]
    fn cancel_turn_worker_marks_cancelled() {
        let store = TurnWorkerStore::empty_for_tests();
        let session_id = format!("session-cancel-test-{}", uuid::Uuid::new_v4().simple());
        let work_id = format!("work-cancel-test-{}", uuid::Uuid::new_v4().simple());
        let record = TurnWorkRecord {
            work_id: work_id.clone(),
            session_id: session_id.clone(),
            identity_user_id: None,
            parent_turn_correlation_id: None,
            parent_stream_turn_id: 0,
            parent_runtime_id: "runtime-test".to_string(),
            parent_continuation_route: None,
            execution_placement: Default::default(),
            task_execution_grant: None,
            worker_spawn_spec: None,
            external_agent_session_id: None,
            external_agent_workdir: None,
            intent: "research".to_string(),
            task_prompt: "task".to_string(),
            status: TurnWorkStatus::Running,
            result_text: None,
            tool_names: vec![],
            termination_reason: None,
            needs_synthesis: None,
            error: None,
            user_ack: "run".to_string(),
            provider: "openai".to_string(),
            model: "gpt".to_string(),
            response_depth_mode: "normal".to_string(),
            max_tool_rounds: 4,
            delivery_target: None,
            parent_user_prompt: None,
            parent_agent_mode: None,
            parent_code_work_id: None,
            handoff_capsule: None,
            worker_scratch: None,
            synthesis_delivered: false,
            stop_request_id: None,
            stasis_job_id: None,
            thread_id: None,
            stage_role: None,
            model_hint: None,
            manuscript_id: None,
            branch_group_id: None,
            archived: false,
            disposition: crate::agent_runtime::turn_worker::TurnWorkDisposition::Parallel,
            steer_messages: Vec::new(),
            steer_history: Vec::new(),
            processed_steer_control_ids: Vec::new(),
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: false,
            live_tool_activity: Vec::new(),
            live_thinking: String::new(),
            live_output: String::new(),
            thinking_started_at: None,
            thinking_finished_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store.insert(record);

        let (ok, _, _) = cancel_turn_worker(&store, &session_id, &work_id).expect("cancel");
        assert!(ok);
        let updated = store.get(&work_id).expect("record");
        assert_eq!(updated.status, TurnWorkStatus::Cancelled);
    }

    #[tokio::test]
    async fn link_vault_card_rejects_missing_id_before_admission() {
        let error = link_vault_card("  ", "notes/test.md")
            .await
            .expect_err("missing card ID");
        assert!(matches!(error, CardActionError::NotActionable(_)));
    }
}
