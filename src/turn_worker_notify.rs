//! External-channel notifications when a turn worker spawns or delivers synthesis.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use chrono::{DateTime, Utc};
use once_cell::sync::Lazy;
use reqwest::Client;

use crate::agent_runtime::format_channel_delivery_text;
use crate::agent_runtime::turn_worker::TurnWorkRecord;
use crate::channel_delivery::{
    self, ChannelDeliveryTarget, JobDeliveryRecord, JobDeliveryState, is_external_push_channel,
    is_home_channel,
};
use crate::daemon::turn_stream_registry::{TurnStreamEntry, TurnStreamRegistry};
use medousa_types::TurnStreamEventV3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnWorkerSpawnNotifyPayload {
    pub work_id: String,
    pub user_ack: String,
    pub intent: Option<String>,
}

pub fn compose_turn_worker_spawn_text(payload: &TurnWorkerSpawnNotifyPayload) -> String {
    payload.user_ack.trim().to_string()
}

/// Push spawn acknowledgement to external messaging channels (Telegram/Discord/Slack/WhatsApp).
/// Home surfaces rely on SSE + workspace cards; TUI uses obs events.
pub async fn notify_turn_worker_spawned(
    client: &Client,
    delivery_target: &ChannelDeliveryTarget,
    payload: TurnWorkerSpawnNotifyPayload,
) -> Result<()> {
    if is_home_channel(&delivery_target.channel) {
        return Ok(());
    }
    if !is_external_push_channel(&delivery_target.channel) {
        return Ok(());
    }

    let text = compose_turn_worker_spawn_text(&payload);
    if text.is_empty() {
        return Ok(());
    }
    channel_delivery::dispatch_channel_message(client, delivery_target, &text).await
}

#[derive(Clone)]
pub struct IngestChannelDeliveryBridge {
    dispatch_client: Client,
    delivery_records: Arc<tokio::sync::RwLock<HashMap<String, JobDeliveryRecord>>>,
    channel_deliveries: Arc<tokio::sync::RwLock<HashMap<String, ChannelDeliveryTarget>>>,
    last_delivery_at: Arc<tokio::sync::RwLock<Option<DateTime<Utc>>>>,
    last_delivery_latency_ms: Arc<tokio::sync::RwLock<Option<u64>>>,
}

impl IngestChannelDeliveryBridge {
    pub fn new(
        dispatch_client: Client,
        delivery_records: Arc<tokio::sync::RwLock<HashMap<String, JobDeliveryRecord>>>,
        channel_deliveries: Arc<tokio::sync::RwLock<HashMap<String, ChannelDeliveryTarget>>>,
        last_delivery_at: Arc<tokio::sync::RwLock<Option<DateTime<Utc>>>>,
        last_delivery_latency_ms: Arc<tokio::sync::RwLock<Option<u64>>>,
    ) -> Self {
        Self {
            dispatch_client,
            delivery_records,
            channel_deliveries,
            last_delivery_at,
            last_delivery_latency_ms,
        }
    }
}

static INGEST_CHANNEL_DELIVERY_BRIDGE: Lazy<Mutex<Option<IngestChannelDeliveryBridge>>> =
    Lazy::new(|| Mutex::new(None));

pub fn register_ingest_channel_delivery_bridge(bridge: IngestChannelDeliveryBridge) {
    *INGEST_CHANNEL_DELIVERY_BRIDGE
        .lock()
        .expect("ingest bridge lock") = Some(bridge);
}

static PARENT_TURN_STREAM_REGISTRY: Lazy<Mutex<Option<TurnStreamRegistry>>> =
    Lazy::new(|| Mutex::new(None));

pub fn register_parent_turn_stream_registry(registry: TurnStreamRegistry) {
    *PARENT_TURN_STREAM_REGISTRY
        .lock()
        .expect("parent turn stream registry lock") = Some(registry);
}

async fn parent_turn_stream_entry(parent_turn_id: &str) -> Option<TurnStreamEntry> {
    let registry = PARENT_TURN_STREAM_REGISTRY
        .lock()
        .expect("parent turn stream registry lock")
        .clone()?;
    registry.read().await.get(parent_turn_id).cloned()
}

// The foreground pipeline owns the sequence, journal and live projections.
// A late worker still has its durable transcript and inbox receipt.
async fn publish_worker_event(entry: &TurnStreamEntry, event: TurnStreamEventV3) {
    if let Some(pipeline) = entry.channel.parent_pipeline()
        && let Err(error) = pipeline.emit_v3(event).await
    {
        tracing::debug!(%error, "worker event could not reach parent stream");
    }
}

pub async fn publish_worker_synthesis_to_parent_turn(
    record: &TurnWorkRecord,
    synthesis_text: &str,
    tool_names: &[String],
) {
    let Some(parent_turn_id) = record.parent_turn_correlation_id.as_deref() else {
        return;
    };
    if let Some(entry) = parent_turn_stream_entry(parent_turn_id.trim()).await {
        publish_worker_event(
            &entry,
            TurnStreamEventV3::WorkerSynthesis {
                text: synthesis_text.to_owned(),
                tool_names: tool_names.to_vec(),
                work_id: Some(record.work_id.clone()),
            },
        )
        .await;
    }
}

/// Forward Workshop UI side-effects (native scenes + HTML artifacts) onto the parent
/// interactive turn SSE. Without this, `cognition_ui_scene` / `cognition_ui_present`
/// succeed in the worker but never paint in Home — DurableWorkerStreamSink is otherwise
/// a no-op for tool finishes.
pub async fn publish_worker_ui_side_effects_to_parent_turn(
    record: &TurnWorkRecord,
    tool_name: &str,
    tool_input: &serde_json::Value,
    tool_output: &serde_json::Value,
) {
    let Some(parent_turn_id) = record
        .parent_turn_correlation_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let Some(entry) = parent_turn_stream_entry(parent_turn_id).await else {
        return;
    };

    if crate::ui_build_tools::is_ui_scene_stream_tool(tool_name) {
        if let Some(mut scene) =
            crate::agent_runtime::tool_stream::scene_ops_from_tool_output(tool_output)
        {
            scene.turn_id = Some(parent_turn_id.to_string());
            publish_worker_event(&entry, TurnStreamEventV3::UiScene { scene }).await;
        }
        return;
    }

    if crate::ui_tool_output::is_ui_artifact_stream_tool(tool_name, tool_input)
        && let Some(ui_artifact) =
            crate::agent_runtime::tool_stream::ui_artifact_from_tool_output(tool_output)
    {
        if let Some(previous) = tool_output
            .get("previous_artifact_id")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let root = tool_output
                .get("root_artifact_id")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty());
            publish_worker_event(
                &entry,
                TurnStreamEventV3::ArtifactUpdated {
                    previous_artifact_id: previous.into(),
                    artifact: ui_artifact,
                    root_artifact_id: root.map(str::to_owned),
                },
            )
            .await;
            return;
        }
        publish_worker_event(
            &entry,
            TurnStreamEventV3::ArtifactPresented {
                artifact: ui_artifact,
            },
        )
        .await;
    }
}

fn ingest_channel_delivery_bridge() -> Option<IngestChannelDeliveryBridge> {
    INGEST_CHANNEL_DELIVERY_BRIDGE
        .lock()
        .expect("ingest bridge lock")
        .clone()
}

fn delivery_target_for_record(record: &TurnWorkRecord) -> Option<ChannelDeliveryTarget> {
    record
        .delivery_target
        .as_ref()
        .map(ChannelDeliveryTarget::from)
}

fn ingest_job_id_for_record(record: &TurnWorkRecord) -> String {
    record
        .parent_turn_correlation_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| record.work_id.clone())
}

async fn mark_ingest_job_delivered(
    bridge: &IngestChannelDeliveryBridge,
    job_id: &str,
    latency_ms: u64,
    error: Option<String>,
) {
    let now = Utc::now();
    let failed = error.as_ref().is_some_and(|value| !value.trim().is_empty());
    bridge.delivery_records.write().await.insert(
        job_id.to_string(),
        JobDeliveryRecord {
            state: if failed {
                JobDeliveryState::Failed
            } else {
                JobDeliveryState::Delivered
            },
            delivered_at: Some(now),
            error,
            latency_ms: Some(latency_ms),
        },
    );
    *bridge.last_delivery_at.write().await = Some(now);
    *bridge.last_delivery_latency_ms.write().await = Some(latency_ms);
    bridge.channel_deliveries.write().await.remove(job_id);
}

/// Terminal worker synthesis (or failure notify) push for ingest-origin turns.
pub async fn deliver_worker_result_to_ingest_channel(
    record: &TurnWorkRecord,
    text: &str,
    tool_names: &[String],
) -> Result<()> {
    let Some(target) = delivery_target_for_record(record) else {
        return Ok(());
    };
    if is_home_channel(&target.channel) || !is_external_push_channel(&target.channel) {
        return Ok(());
    }

    let Some(bridge) = ingest_channel_delivery_bridge() else {
        return Ok(());
    };

    let delivery_text = format_channel_delivery_text(text, tool_names, &target.channel);
    let dispatch_result = channel_delivery::dispatch_channel_message(
        &bridge.dispatch_client,
        &target,
        &delivery_text,
    )
    .await;

    let latency_ms = record
        .created_at
        .signed_duration_since(Utc::now())
        .num_milliseconds()
        .unsigned_abs();

    let job_id = ingest_job_id_for_record(record);
    match dispatch_result {
        Ok(()) => {
            mark_ingest_job_delivered(&bridge, &job_id, latency_ms, None).await;
            Ok(())
        }
        Err(err) => {
            let message = err.to_string();
            mark_ingest_job_delivered(&bridge, &job_id, latency_ms, Some(message.clone())).await;
            Err(anyhow!(message))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::turn_continuation::StoredDeliveryTarget;

    #[tokio::test]
    async fn worker_burst_and_parent_share_one_journal_until_parent_settles() {
        use crate::turn_pipeline_output::{TurnJournalOutput, daemon_turn_pipeline_budget};
        use medousa_engine::{Principal, TurnEnvelope, TurnEventLog, TurnPipelineHandle};
        use medousa_types::turn_stream::TurnCompletionOutcomeV3;

        let root = tempfile::tempdir().unwrap();
        let entry = TurnStreamEntry {
            channel: crate::turn_event_channel::TurnEventChannel::new(32),
            log: Arc::new(
                TurnEventLog::open_in(
                    root.path(),
                    TurnEnvelope::new("parent", Principal::operator()),
                )
                .unwrap(),
            ),
        };
        let mut live = entry.channel.try_subscribe().unwrap();
        let pipeline = Arc::new(TurnPipelineHandle::spawn(
            "parent",
            0,
            daemon_turn_pipeline_budget(),
            Arc::new(TurnJournalOutput::new(
                entry.channel.clone(),
                entry.log.clone(),
            )),
        ));
        assert!(entry.channel.bind_pipeline(&pipeline));
        assert!(!entry.channel.bind_pipeline(&pipeline));
        let status = || TurnStreamEventV3::Status {
            phase: "streaming".into(),
            operator_message: None,
            debug_message: None,
        };
        pipeline.emit_v3(status()).await.unwrap();
        let mut children = tokio::task::JoinSet::new();
        for i in 0..24 {
            let target = entry.clone();
            children.spawn(async move {
                publish_worker_event(
                    &target,
                    TurnStreamEventV3::WorkerSynthesis {
                        text: "ready".into(),
                        work_id: Some(format!("work-{i}")),
                        tool_names: vec![],
                    },
                )
                .await;
            });
        }
        children.join_all().await;
        assert_eq!(pipeline.emit_v3(status()).await.unwrap(), 26);
        pipeline
            .emit_v3(TurnStreamEventV3::TurnCompleted {
                outcome: TurnCompletionOutcomeV3::Completed,
                aggregate_text: "done".into(),
                tool_names: vec![],
                operator_message: None,
                debug_message: None,
            })
            .await
            .unwrap();
        drop(pipeline);
        assert!(entry.channel.parent_pipeline().is_none());
        publish_worker_event(&entry, status()).await;
        let replay = entry.log.snapshot_since(0);
        assert_eq!(replay.len(), 27);
        for (i, stored) in replay.iter().enumerate() {
            let event = live.recv().await.unwrap();
            assert_eq!(event.seq(), i as u64 + 1);
            assert_eq!(stored.seq(), event.seq());
            assert_eq!(stored.event.is_terminal(), i == 26);
            assert_eq!(event.v2.unwrap().event.is_terminal(), i == 26);
            let v3 = event.v3.unwrap();
            assert_eq!(v3.event.is_terminal(), i == 26);
            if (1..=24).contains(&i) {
                assert!(matches!(
                    stored.stream_event_v3.as_ref(),
                    Some(TurnStreamEventV3::WorkerSynthesis { .. })
                ));
            }
        }
    }

    #[test]
    fn compose_spawn_text_uses_user_ack_only() {
        let text = compose_turn_worker_spawn_text(&TurnWorkerSpawnNotifyPayload {
            work_id: "work-abc".to_string(),
            user_ack: "On it — researching that now.".to_string(),
            intent: Some("research".to_string()),
        });
        assert_eq!(text, "On it — researching that now.");
    }

    #[test]
    fn compose_spawn_text_empty_when_ack_empty() {
        let text = compose_turn_worker_spawn_text(&TurnWorkerSpawnNotifyPayload {
            work_id: "work-abc".to_string(),
            user_ack: "   ".to_string(),
            intent: None,
        });
        assert!(text.is_empty());
    }

    #[test]
    fn external_channel_guard_matches_budget_notify() {
        assert!(is_home_channel("home-ios"));
        assert!(!is_external_push_channel("home-desktop"));
        assert!(is_external_push_channel("whatsapp"));
    }

    #[test]
    fn ingest_job_id_prefers_parent_correlation() {
        let record = TurnWorkRecord {
            work_id: "work-1".to_string(),
            session_id: "s1".to_string(),
            identity_user_id: None,
            parent_turn_correlation_id: Some("ingest-job-99".to_string()),
            parent_stream_turn_id: 0,
            parent_runtime_id: "runtime-test".to_string(),
            parent_continuation_route: None,
            execution_placement: Default::default(),
            task_execution_grant: None,
            worker_spawn_spec: None,
            external_agent_session_id: None,
            external_agent_workdir: None,
            intent: "general".to_string(),
            task_prompt: "task".to_string(),
            status: crate::agent_runtime::turn_worker::TurnWorkStatus::Pending,
            result_text: None,
            tool_names: vec![],
            termination_reason: None,
            needs_synthesis: None,
            error: None,
            user_ack: "On it".to_string(),
            provider: "openai".to_string(),
            model: "gpt-4".to_string(),
            response_depth_mode: "normal".to_string(),
            max_tool_rounds: 8,
            delivery_target: Some(StoredDeliveryTarget {
                channel: "whatsapp".to_string(),
                user_id: "u".to_string(),
                channel_id: "c".to_string(),
                session_id: "s1".to_string(),
                stream_id: None,
                source_message_id: None,
            }),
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
        assert_eq!(ingest_job_id_for_record(&record), "ingest-job-99");
    }
}
