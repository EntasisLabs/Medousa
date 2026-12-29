//! Explicit daemon-to-daemon delegation over Stasis waitable turns.
//!
//! The binding is a disabled-or-enabled Stasis delivery endpoint. Stasis owns
//! job, retry, wait, and correlation lifecycle; Medousa binds exact workshop
//! identity, bounded transcript context, and signed transport provenance.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};
use medousa_types::session::{AuthorityId, ConversationTurn, TranscriptEntryId};
use medousa_types::{BotProfile, SessionId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use stasis::application::runtime::in_memory_runtime::{JobExecutionOutcome, JobHandler};
use stasis::application::runtime::job_context::JobContext;
use stasis::domain::agent::envelope::{
    AGENT_ENVELOPE_SCHEMA_VERSION_V1, AgentEnvelope, AgentEnvelopeKind,
};
use stasis::domain::agent::turn_wait::{TurnWaitRecord, TurnWaitStatus};
use stasis::domain::errors::{Result as StasisResult, StasisError};
use stasis::domain::runtime::delivery_endpoint::{
    DeliveryEndpoint, DeliveryProtocol, NewDeliveryEndpoint,
};
use stasis::domain::runtime::durable_wait::{DurableWaitRecord, DurableWaitStatus};
use stasis::domain::runtime::job::{BackoffPolicy, Job, JobState, NewJob};
use stasis::infrastructure::agent::{InMemoryAgentEventIngress, WaitCorrelatingAgentEventIngress};
use stasis::ports::outbound::agent::{AgentEventIngress, IngressDisposition, TurnWaitStore};
use stasis::ports::outbound::runtime::delivery_endpoint_store::DeliveryEndpointStore;
use stasis::ports::outbound::runtime::durable_wait_store::DurableWaitStore;
use stasis::prelude::{RuntimeComposition, RuntimeFactory};

use crate::daemon_runtime_handlers::DaemonRuntimeRegistrar;
use crate::delegated_task::{
    DELEGATED_TASK_SCHEMA_VERSION, DelegatedTaskControlAction, DelegatedTaskControlRequest,
    DelegatedTaskError, DelegatedTaskObservation, DelegatedTaskRequest, DelegatedTaskStatus,
    DelegatedTaskTransport, source_execution_from_grant, validate_task_control_observation,
    validate_task_control_request, validate_task_observation,
};

mod continuity;
pub(crate) mod session_results;
use crate::delegation_tools::PendingRemoteWorker;
use crate::execution_context::active_turn_execution_context;
use crate::runtime_composition_ext::{RuntimeCompositionExt, process_once};
use crate::session_store::{SessionStore, TranscriptAppend};
use crate::workshop_api::WorkshopPlacementRequest;
use crate::workshop_contract::{ExecutionPlacementResolution, ExecutionTargetResolutionError};

pub const DELEGATION_ENDPOINT_ID: &str = "stasisd:endpoint:medousa-delegation";
const DELEGATION_JOB_PREFIX: &str = "delegation-job-";
const DELEGATION_TURN_PREFIX: &str = "delegation-turn-";
const DELEGATION_WAIT_SIGNAL_TYPE: &str = "medousa.delegated_turn";
const DELEGATION_JOB_TYPE: &str = "workflow.medousa.delegation";
const DELEGATION_TRANSPORT_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(15);
static OPERATOR_ASK_ADMISSION: once_cell::sync::Lazy<tokio::sync::Mutex<()>> =
    once_cell::sync::Lazy::new(|| tokio::sync::Mutex::new(()));

/// Maps Stasis' agent-turn wait contract onto its existing runtime-owned
/// durable wait store. Medousa owns only the record shape and identity mapping.
struct RuntimeDelegationWaitStore {
    jobs: Arc<dyn stasis::ports::outbound::runtime::job_store::JobStore>,
    waits: Arc<dyn DurableWaitStore>,
}

impl RuntimeDelegationWaitStore {
    fn new(runtime: &RuntimeComposition) -> Self {
        let waits = match runtime {
            #[cfg(feature = "full-daemon")]
            RuntimeComposition::Sqlite(runtime) => Arc::new(runtime.wait_store.clone()) as _,
            RuntimeComposition::InMemory(runtime) => Arc::new(runtime.wait_store.clone()) as _,
            RuntimeComposition::Surreal(runtime) => Arc::new(runtime.wait_store.clone()) as _,
        };
        Self {
            waits,
            jobs: delegation_job_store(runtime),
        }
    }

    fn job_id_for_turn(turn_id: &str) -> StasisResult<String> {
        let identity = turn_id
            .strip_prefix(DELEGATION_TURN_PREFIX)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                StasisError::PortFailure(format!(
                    "delegation wait has invalid turn identity: {turn_id}"
                ))
            })?;
        Ok(format!("{DELEGATION_JOB_PREFIX}{identity}"))
    }

    fn turn_id_for_job(job_id: &str) -> StasisResult<String> {
        let identity = job_id
            .strip_prefix(DELEGATION_JOB_PREFIX)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                StasisError::PortFailure(format!(
                    "delegation wait has invalid job identity: {job_id}"
                ))
            })?;
        Ok(format!("{DELEGATION_TURN_PREFIX}{identity}"))
    }

    fn decode(durable: DurableWaitRecord) -> StasisResult<TurnWaitRecord> {
        let mut record: TurnWaitRecord =
            serde_json::from_str(durable.signal_payload.as_deref().ok_or_else(|| {
                StasisError::PortFailure("delegation wait payload is missing".into())
            })?)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        if record.turn_id != durable.wait_id || record.job_id != durable.job_id {
            return Err(StasisError::PortFailure(
                "delegation wait identity does not match its durable record".to_string(),
            ));
        }
        // TurnWaitRecord predates optional durable wait deadlines. Its timestamp
        // is a compatibility projection only; the durable wait has no expiry.
        record.deadline_at = DateTime::<Utc>::MAX_UTC;
        match durable.status {
            DurableWaitStatus::Pending if record.status != TurnWaitStatus::Pending => {
                return Err(StasisError::PortFailure(
                    "pending delegation wait contains a terminal result".to_string(),
                ));
            }
            DurableWaitStatus::Signaled if record.status == TurnWaitStatus::Pending => {
                return Err(StasisError::PortFailure(
                    "completed delegation wait contains a pending result".to_string(),
                ));
            }
            DurableWaitStatus::TimedOut => record.status = TurnWaitStatus::TimedOut,
            DurableWaitStatus::Cancelled => record.status = TurnWaitStatus::Cancelled,
            DurableWaitStatus::Pending | DurableWaitStatus::Signaled => {}
        }
        Ok(record)
    }
}

#[async_trait::async_trait]
impl TurnWaitStore for RuntimeDelegationWaitStore {
    async fn insert(&self, record: TurnWaitRecord) -> StasisResult<()> {
        if Self::job_id_for_turn(&record.turn_id)? != record.job_id {
            return Err(StasisError::PortFailure(
                "delegation wait turn and job identities do not match".to_string(),
            ));
        }
        let payload = serde_json::to_string(&record)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        // NativeSessionWait has one deterministic assignment identity and never
        // enqueues a scheduler job. Zero would request legacy job reconciliation.
        let incarnation = match self.jobs.get(&record.job_id).await? {
            Some(job) => job.incarnation,
            None if record.job_id.starts_with("delegation-job-native-") => 1,
            None => 0,
        };
        self.waits
            .insert_wait(DurableWaitRecord {
                wait_id: record.turn_id.clone(),
                incarnation,
                job_id: record.job_id,
                signal_type: DELEGATION_WAIT_SIGNAL_TYPE.to_string(),
                correlation_key: record.turn_id,
                status: DurableWaitStatus::Pending,
                deadline_at: None,
                created_at: record.created_at,
                updated_at: record.updated_at,
                signal_payload: Some(payload),
                consumed_signal_ids: Vec::new(),
            })
            .await
    }

    async fn get(&self, turn_id: &str) -> StasisResult<Option<TurnWaitRecord>> {
        self.waits
            .get_wait(turn_id)
            .await?
            .map(Self::decode)
            .transpose()
    }

    async fn get_by_job_id(&self, job_id: &str) -> StasisResult<Option<TurnWaitRecord>> {
        self.get(&Self::turn_id_for_job(job_id)?).await
    }

    async fn complete(
        &self,
        turn_id: &str,
        status: TurnWaitStatus,
        result_payload: Option<Value>,
        error_message: Option<String>,
        updated_at: DateTime<Utc>,
    ) -> StasisResult<bool> {
        if status == TurnWaitStatus::Pending {
            return Err(StasisError::PortFailure(
                "cannot complete turn wait as pending".to_string(),
            ));
        }
        let Some(mut record) = self.get(turn_id).await? else {
            return Ok(false);
        };
        if record.status != TurnWaitStatus::Pending {
            return Ok(true);
        }
        let durable_status = match status {
            TurnWaitStatus::Completed | TurnWaitStatus::Failed => DurableWaitStatus::Signaled,
            TurnWaitStatus::Cancelled => DurableWaitStatus::Cancelled,
            TurnWaitStatus::TimedOut => DurableWaitStatus::TimedOut,
            TurnWaitStatus::Pending => unreachable!(),
        };
        record.status = status;
        record.result_payload = result_payload;
        record.error_message = error_message;
        record.updated_at = updated_at;
        let payload = serde_json::to_string(&record)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        let completed = self
            .waits
            .complete_wait(turn_id, durable_status, Some(payload), None, updated_at)
            .await?;
        if completed {
            session_results::RESULTS_CHANGED.notify_waiters();
        }
        Ok(completed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DelegationTarget {
    /// Host-owned opaque route key, normally the exact Home workshop id.
    pub route_ref: String,
    /// Paired daemon identity pinned during pairing.
    pub peer_device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AuthorizedDelegationTarget {
    pub target: DelegationTarget,
    pub candidate: crate::workshop_contract::ExecutionTargetCandidate,
    pub policy_revision: u64,
}

impl DelegationTarget {
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("route_ref", self.route_ref.trim()),
            ("peer_device_id", self.peer_device_id.trim()),
        ] {
            if value.is_empty() {
                bail!("delegation target {name} is required");
            }
            if value.chars().count() > 256 {
                bail!("delegation target {name} exceeds 256 characters");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DelegationBinding {
    pub target: DelegationTarget,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: chrono::DateTime<Utc>,
}

fn binding_from_endpoint(endpoint: DeliveryEndpoint) -> Result<Option<DelegationBinding>> {
    if !endpoint.enabled {
        return Ok(None);
    }
    let target = endpoint
        .metadata
        .as_deref()
        .ok_or_else(|| anyhow!("delegation endpoint is missing target metadata"))
        .and_then(|raw| {
            serde_json::from_str::<DelegationTarget>(raw).map_err(anyhow::Error::new)
        })?;
    target.validate()?;
    Ok(Some(DelegationBinding {
        target,
        created_at: endpoint.created_at,
        updated_at: endpoint.updated_at,
    }))
}

fn deterministic_identity(prefix: &str, chunks: &[&[u8]]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"medousa/delegation/stasis/v1\0");
    for chunk in chunks {
        digest.update((chunk.len() as u64).to_be_bytes());
        digest.update(chunk);
    }
    format!("{prefix}{}", &format!("{:x}", digest.finalize())[..32])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DelegationJobPayload {
    #[serde(default)]
    work_id: String,
    target: DelegationTarget,
    request: DelegatedTaskRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operator_profile_id: Option<String>,
    // Captured from the admitted source principal, never inferred from worker output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callback_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operator_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operator_request_fingerprint: Option<String>,
    #[serde(default)]
    intent: String,
    #[serde(default)]
    user_ack: String,
    #[serde(default)]
    deadline_at: Option<DateTime<Utc>>,
    #[serde(default)]
    lifetime_policy_version: u32,
    poll_interval_seconds: u64,
}

/// Admission is local. No destination is claimed until the background driver
/// has discovered its current policy and durably pinned the exact route.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingDelegationSpawn {
    work_id: String,
    spawn: PendingRemoteWorker,
    placement: WorkshopPlacementRequest,
    grant: AgentEnvelope,
    source_execution: medousa_types::session::ExecutionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callback_profile_id: Option<String>,
    context: crate::delegated_task::DelegatedContextGrant,
    #[serde(default)]
    deadline_at: Option<DateTime<Utc>>,
    #[serde(default)]
    lifetime_policy_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum StoredDelegationPayload {
    Pending(Box<PendingDelegationSpawn>),
    Resolved(Box<DelegationJobPayload>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DelegationDispatchCheckpoint {
    target: DelegationTarget,
    execution_placement: ExecutionPlacementResolution,
}

impl PendingDelegationSpawn {
    fn wait_record(&self, job: &Job, turn_id: &str) -> TurnWaitRecord {
        TurnWaitRecord {
            turn_id: turn_id.to_string(),
            job_id: job.id.clone(),
            session_id: self.grant.session_id.clone(),
            correlation_id: job.correlation_id.clone(),
            participant_id: "paired-medousa-daemon".to_string(),
            status: TurnWaitStatus::Pending,
            deadline_at: self.deadline_at.unwrap_or(DateTime::<Utc>::MAX_UTC),
            created_at: self.grant.occurred_at,
            updated_at: Utc::now(),
            result_payload: None,
            error_message: None,
        }
    }

    fn resolve(
        &self,
        checkpoint: DelegationDispatchCheckpoint,
    ) -> StasisResult<DelegationJobPayload> {
        checkpoint.target.validate().map_err(port_failure)?;
        if checkpoint.execution_placement.requested != self.placement.requested
            || checkpoint.execution_placement.resolved_runtime_id
                != checkpoint.target.peer_device_id
        {
            return Err(port_failure(
                "delegation dispatch checkpoint does not match its request",
            ));
        }
        let worker = self.spawn.resolve(&checkpoint.execution_placement)?;
        let mut grant = self.grant.clone();
        if let Some(deadline) = self.deadline_at {
            grant.payload["task_deadline_at"] = json!(deadline);
        } else if let Some(payload) = grant.payload.as_object_mut() {
            payload.remove("task_deadline_at");
            payload.remove("deadline_at");
        }
        let request = DelegatedTaskRequest {
            schema_version: DELEGATED_TASK_SCHEMA_VERSION,
            grant,
            source_execution: self.source_execution.clone(),
            parent_runtime_id: self.placement.parent_runtime_id.clone(),
            execution_placement: checkpoint.execution_placement,
            worker: Some(worker),
            context: self.context.clone(),
        };
        crate::delegated_task::validate_task_request(&request).map_err(port_failure)?;
        Ok(DelegationJobPayload {
            work_id: self.work_id.clone(),
            target: checkpoint.target,
            request,
            operator_profile_id: None,
            callback_profile_id: self.callback_profile_id.clone(),
            operator_request_id: None,
            operator_request_fingerprint: None,
            intent: self.spawn.intent.clone(),
            user_ack: self.spawn.user_ack.clone(),
            deadline_at: self.deadline_at,
            lifetime_policy_version: self.lifetime_policy_version,
            poll_interval_seconds: 1,
        })
    }
}

impl StoredDelegationPayload {
    fn parse(job: &Job) -> StasisResult<Self> {
        let mut stored: Self = serde_json::from_str(&job.payload_ref).map_err(port_failure)?;
        match &mut stored {
            Self::Resolved(payload) if payload.lifetime_policy_version == 0 => {
                // The old deadline was the daemon's implicit 120-second task
                // cap, not an operator-selected lifetime.
                payload.deadline_at = None;
                payload.lifetime_policy_version = 1;
                if let Some(grant_payload) = payload.request.grant.payload.as_object_mut() {
                    grant_payload.remove("deadline_at");
                    grant_payload.remove("task_deadline_at");
                }
            }
            Self::Pending(pending) if pending.lifetime_policy_version == 0 => {
                pending.deadline_at = None;
                pending.lifetime_policy_version = 1;
                if let Some(grant_payload) = pending.grant.payload.as_object_mut() {
                    grant_payload.remove("deadline_at");
                    grant_payload.remove("task_deadline_at");
                }
            }
            Self::Resolved(_) | Self::Pending(_) => {}
        }
        match stored {
            Self::Resolved(_) => {
                DelegationJobHandler::parse(job).map(|payload| Self::Resolved(Box::new(payload)))
            }
            Self::Pending(pending) => {
                if pending.grant.job_id.as_deref() != Some(job.id.as_str())
                    || pending.grant.correlation_id != job.correlation_id
                    || pending.grant.causation_id != job.causation_id
                    || pending.work_id.trim().is_empty()
                {
                    return Err(port_failure("queued spawn does not match its Stasis grant"));
                }
                match job.progress_json.as_deref() {
                    Some(checkpoint) => pending
                        .resolve(serde_json::from_str(checkpoint).map_err(port_failure)?)
                        .map(|payload| Self::Resolved(Box::new(payload))),
                    None => Ok(Self::Pending(pending)),
                }
            }
        }
    }

    fn grant(&self) -> &AgentEnvelope {
        match self {
            Self::Pending(pending) => &pending.grant,
            Self::Resolved(payload) => &payload.request.grant,
        }
    }
}

fn port_failure(error: impl std::fmt::Display) -> StasisError {
    StasisError::PortFailure(error.to_string())
}

fn delegation_job_store(
    runtime: &RuntimeComposition,
) -> Arc<dyn stasis::ports::outbound::runtime::job_store::JobStore> {
    match runtime {
        #[cfg(feature = "full-daemon")]
        RuntimeComposition::Sqlite(runtime) => Arc::new(runtime.job_store.clone()),
        RuntimeComposition::InMemory(runtime) => Arc::new(runtime.job_store.clone()),
        RuntimeComposition::Surreal(runtime) => Arc::new(runtime.job_store.clone()),
    }
}

/// Serialize dispatch with cancellation for one request, without holding up
/// unrelated jobs. Weak entries are removed after their operations finish.
#[derive(Default)]
struct DelegationDispatchGates {
    jobs: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
}

impl DelegationDispatchGates {
    async fn lock(&self, job_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut jobs = self.jobs.lock().expect("delegation dispatch gates");
            jobs.retain(|_, gate| gate.strong_count() > 0);
            jobs.get(job_id).and_then(Weak::upgrade).unwrap_or_else(|| {
                let gate = Arc::new(tokio::sync::Mutex::new(()));
                jobs.insert(job_id.to_string(), Arc::downgrade(&gate));
                gate
            })
        };
        gate.lock_owned().await
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegationTicket {
    pub work_id: String,
    pub job_id: String,
    pub turn_id: String,
    pub status: &'static str,
    pub parent_runtime_id: String,
    pub execution_placement: ExecutionPlacementResolution,
}

#[derive(Debug, Clone)]
pub struct DelegationCompletionEvent {
    pub source_turn_id: String,
    pub work_id: String,
    pub status: TurnWaitStatus,
    pub text: String,
    pub tool_names: Vec<String>,
}

#[async_trait::async_trait]
pub trait DelegationCompletionSink: Send + Sync {
    async fn deliver(&self, event: DelegationCompletionEvent) -> Result<()>;
}

struct DelegationResultDelivery {
    session_store: Arc<dyn SessionStore>,
    live_sink: RwLock<Option<Arc<dyn DelegationCompletionSink>>>,
    #[cfg(test)]
    callback_queue: RwLock<Option<Arc<dyn DelegationCallbackQueue>>>,
}

#[cfg(test)]
#[async_trait::async_trait]
trait DelegationCallbackQueue: Send + Sync {
    async fn enqueue(
        &self,
        profile_id: &str,
        source: &medousa_types::session::ExecutionRef,
        entry_id: &TranscriptEntryId,
        text: &str,
    ) -> StasisResult<()>;
}

struct DelegationReturnRoute<'a> {
    work_id: &'a str,
    grant: &'a AgentEnvelope,
    source: &'a medousa_types::session::ExecutionRef,
    callback_profile_id: Option<&'a str>,
}

impl DelegationJobPayload {
    fn return_route(&self) -> DelegationReturnRoute<'_> {
        DelegationReturnRoute {
            work_id: &self.work_id,
            grant: &self.request.grant,
            source: &self.request.source_execution,
            callback_profile_id: self.callback_profile_id.as_deref(),
        }
    }
}

impl PendingDelegationSpawn {
    fn return_route(&self) -> DelegationReturnRoute<'_> {
        DelegationReturnRoute {
            work_id: &self.work_id,
            grant: &self.grant,
            source: &self.source_execution,
            callback_profile_id: self.callback_profile_id.as_deref(),
        }
    }
}

#[async_trait::async_trait]
trait DelegationTerminalDelivery: Send + Sync {
    async fn deliver_terminal(
        &self,
        payload: &DelegationJobPayload,
        result: &crate::delegated_task::DelegatedTaskResult,
    ) -> StasisResult<bool>;

    async fn deliver_local_terminal(
        &self,
        payload: &DelegationJobPayload,
        status: TurnWaitStatus,
        message: String,
    ) -> StasisResult<bool>;

    async fn deliver_spawn_failure(
        &self,
        pending: &PendingDelegationSpawn,
        status: TurnWaitStatus,
        message: String,
    ) -> StasisResult<bool>;
}

impl DelegationResultDelivery {
    fn new(session_store: Arc<dyn SessionStore>) -> Self {
        Self {
            session_store,
            live_sink: RwLock::new(None),
            #[cfg(test)]
            callback_queue: RwLock::new(None),
        }
    }

    async fn enqueue_callback(
        &self,
        profile_id: Option<&str>,
        source: &medousa_types::session::ExecutionRef,
        entry_id: &TranscriptEntryId,
        text: &str,
    ) -> StasisResult<()> {
        #[cfg(test)]
        {
            let queue = self.callback_queue.read().expect("callback queue").clone();
            if let (Some(queue), Some(profile_id)) = (queue, profile_id) {
                return queue.enqueue(profile_id, source, entry_id, text).await;
            }
        }
        enqueue_delegation_callback(profile_id, source, entry_id, text).await
    }

    fn set_live_sink(&self, sink: Arc<dyn DelegationCompletionSink>) {
        *self.live_sink.write().expect("delegation live sink") = Some(sink);
    }

    async fn deliver_cancelled(&self, payload: &DelegationJobPayload) -> StasisResult<bool> {
        self.commit_presentation(
            payload.return_route(),
            payload.request.source_execution.clone(),
            TurnWaitStatus::Cancelled,
            "Remote delegation was cancelled on this workshop.".to_string(),
            Vec::new(),
        )
        .await
    }

    async fn commit_presentation(
        &self,
        route: DelegationReturnRoute<'_>,
        caused_by: medousa_types::session::ExecutionRef,
        status: TurnWaitStatus,
        text: String,
        tool_names: Vec<String>,
    ) -> StasisResult<bool> {
        let DelegationReturnRoute {
            work_id,
            grant,
            source,
            callback_profile_id,
        } = route;
        let entries = self
            .session_store
            .load_transcript_entries(&source.session_id);
        let entry_id = TranscriptEntryId::parse(deterministic_identity(
            "ent_",
            &[
                b"delegated-result",
                grant.turn_id.as_deref().unwrap_or_default().as_bytes(),
            ],
        ))
        .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        if let Some(entry) = entries.iter().find(|entry| entry.entry_id == entry_id) {
            // Repair a crash between the transcript commit and durable callback enqueue.
            self.enqueue_callback(callback_profile_id, source, &entry_id, &entry.turn.content)
                .await?;
            close_in_flight_work(source.session_id.as_str(), work_id);
            return Ok(true);
        }

        let turn = ConversationTurn::plain(
            "assistant",
            text.clone(),
            Utc::now(),
            tool_names.clone(),
            Some("worker_synthesis".to_string()),
        );
        self.session_store
            .append_transcript_batch(
                &source.session_id,
                &[TranscriptAppend {
                    turn,
                    caused_by: Some(caused_by),
                    existing_entry_id: Some(entry_id.clone()),
                    source: None,
                    expected_digest: None,
                }],
            )
            .await
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;

        self.enqueue_callback(callback_profile_id, source, &entry_id, &text)
            .await?;
        let sink = self.live_sink.read().expect("delegation live sink").clone();
        if let Some(sink) = sink {
            let event = DelegationCompletionEvent {
                source_turn_id: source.execution_id.to_string(),
                work_id: work_id.to_string(),
                status,
                text,
                tool_names,
            };
            if let Err(error) = sink.deliver(event).await {
                tracing::warn!(error = %error, "delegated result committed without live delivery");
            }
        }
        close_in_flight_work(source.session_id.as_str(), work_id);
        Ok(true)
    }
}

async fn enqueue_delegation_callback(
    profile_id: Option<&str>,
    source: &medousa_types::session::ExecutionRef,
    entry_id: &TranscriptEntryId,
    text: &str,
) -> StasisResult<()> {
    #[cfg(feature = "full-daemon")]
    if let Some(profile_id) = profile_id {
        crate::agent_messaging::enqueue_terminal_event(
            profile_id,
            source.session_id.as_str(),
            source.session_id.as_str(),
            entry_id.as_str(),
            Some(source.execution_id.as_str()),
            text,
            medousa_types::wake::WakeSource::WorkerResult,
        )
        .await
        .map_err(port_failure)?;
    }
    #[cfg(not(feature = "full-daemon"))]
    let _ = (profile_id, source, entry_id, text);
    Ok(())
}

fn register_in_flight_work(session_id: &str, work_id: &str, task: &str) {
    #[cfg(feature = "full-daemon")]
    crate::wake_runtime::register_gap(
        session_id,
        medousa_types::wake::OpenGap {
            id: work_id.to_string(),
            kind: medousa_types::wake::OpenGapKind::InFlightWork,
            summary: format!("delegated {}", task.chars().take(180).collect::<String>()),
        },
    );
    #[cfg(not(feature = "full-daemon"))]
    {
        let _ = (session_id, work_id, task);
    }
}

fn close_in_flight_work(session_id: &str, work_id: &str) {
    #[cfg(feature = "full-daemon")]
    crate::wake_runtime::close_gap(session_id, work_id);
    #[cfg(not(feature = "full-daemon"))]
    {
        let _ = (session_id, work_id);
    }
}

#[async_trait::async_trait]
impl DelegationTerminalDelivery for DelegationResultDelivery {
    async fn deliver_terminal(
        &self,
        payload: &DelegationJobPayload,
        result: &crate::delegated_task::DelegatedTaskResult,
    ) -> StasisResult<bool> {
        let (status, text, tool_names) = terminal_presentation(result);
        self.commit_presentation(
            payload.return_route(),
            result.execution.clone(),
            status,
            text,
            tool_names,
        )
        .await
    }

    async fn deliver_local_terminal(
        &self,
        payload: &DelegationJobPayload,
        status: TurnWaitStatus,
        message: String,
    ) -> StasisResult<bool> {
        self.commit_presentation(
            payload.return_route(),
            payload.request.source_execution.clone(),
            status,
            message,
            Vec::new(),
        )
        .await
    }

    async fn deliver_spawn_failure(
        &self,
        pending: &PendingDelegationSpawn,
        status: TurnWaitStatus,
        message: String,
    ) -> StasisResult<bool> {
        self.commit_presentation(
            pending.return_route(),
            pending.source_execution.clone(),
            status,
            message,
            Vec::new(),
        )
        .await
    }
}

fn with_remote_activity(
    text: String,
    result: &crate::delegated_task::DelegatedTaskResult,
) -> String {
    let Some(summary) = result.activity_summary.as_ref() else {
        return text;
    };
    if summary.tool_names.is_empty() && summary.termination_reason.is_none() {
        return text;
    }
    format!(
        "{text}\nRemote activity: tools=[{}]; termination={}.",
        summary.tool_names.join(", "),
        summary
            .termination_reason
            .as_deref()
            .unwrap_or("unspecified")
    )
}

fn terminal_presentation(
    result: &crate::delegated_task::DelegatedTaskResult,
) -> (TurnWaitStatus, String, Vec<String>) {
    let payload = &result.terminal.payload;
    match result.terminal.kind {
        AgentEnvelopeKind::TurnCompleted => (
            TurnWaitStatus::Completed,
            with_remote_activity(
                payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("Remote worker completed without a response.")
                    .to_string(),
                result,
            ),
            result
                .activity_summary
                .as_ref()
                .map(|summary| summary.tool_names.clone())
                .unwrap_or_else(|| {
                    payload
                        .get("tool_names")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                }),
        ),
        AgentEnvelopeKind::Cancelled => (
            TurnWaitStatus::Cancelled,
            with_remote_activity(
                payload
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Remote worker was cancelled.")
                    .to_string(),
                result,
            ),
            result
                .activity_summary
                .as_ref()
                .map(|summary| summary.tool_names.clone())
                .unwrap_or_default(),
        ),
        AgentEnvelopeKind::Failed => (
            TurnWaitStatus::Failed,
            with_remote_activity(
                payload
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Remote worker failed.")
                    .to_string(),
                result,
            ),
            result
                .activity_summary
                .as_ref()
                .map(|summary| summary.tool_names.clone())
                .unwrap_or_default(),
        ),
        _ => unreachable!("validated delegated terminal kind"),
    }
}

struct DelegationJobHandler {
    host: Arc<dyn DelegatedTaskTransport>,
    ingress: Arc<dyn AgentEventIngress>,
    waits: Arc<dyn TurnWaitStore>,
    delivery: Arc<dyn DelegationTerminalDelivery>,
    jobs: Arc<dyn stasis::ports::outbound::runtime::job_store::JobStore>,
    dispatch_gates: Arc<DelegationDispatchGates>,
}

impl DelegationJobHandler {
    fn pending_outcome(
        pending: &PendingDelegationSpawn,
        message: impl Into<String>,
    ) -> JobExecutionOutcome {
        JobExecutionOutcome::Deferred {
            scheduled_at: Utc::now() + chrono::Duration::seconds(1),
            message: message.into(),
            execution_id: pending.grant.turn_id.clone(),
            diagnostics: Some(
                json!({"provider":"medousa-delegation", "status":"queued", "stage":"discovery"})
                    .to_string(),
            ),
        }
    }

    async fn fail_pending(
        &self,
        pending: &PendingDelegationSpawn,
        status: TurnWaitStatus,
        message: String,
    ) -> StasisResult<JobExecutionOutcome> {
        let message = message.chars().take(2_048).collect::<String>();
        if !self
            .delivery
            .deliver_spawn_failure(pending, status.clone(), message.clone())
            .await?
        {
            return Ok(Self::pending_outcome(
                pending,
                "source turn handoff receipt is not committed yet",
            ));
        }
        let turn_id = pending.grant.turn_id.as_deref().expect("validated turn id");
        self.waits
            .complete(turn_id, status, None, Some(message), Utc::now())
            .await?;
        let wait = self
            .waits
            .get(turn_id)
            .await?
            .ok_or_else(|| port_failure("spawn wait disappeared"))?;
        Ok(Self::terminal_outcome(wait))
    }

    async fn execute_pending(
        &self,
        job: &Job,
        pending: PendingDelegationSpawn,
        ctx: &JobContext,
    ) -> StasisResult<JobExecutionOutcome> {
        let turn_id = pending
            .grant
            .turn_id
            .as_deref()
            .ok_or_else(|| port_failure("queued spawn has no turn id"))?;
        match self.waits.get(turn_id).await? {
            Some(wait) if wait.status != TurnWaitStatus::Pending => {
                return Ok(Self::terminal_outcome(wait));
            }
            Some(_) => {}
            None => self.waits.insert(pending.wait_record(job, turn_id)).await?,
        }
        let remaining = pending
            .deadline_at
            .map(|deadline| (deadline - Utc::now()).to_std().unwrap_or_default());
        if remaining.is_some_and(|remaining| remaining.is_zero()) {
            let last_attempt = job
                .last_error
                .as_deref()
                .unwrap_or("workshop discovery was still pending");
            return self
                .fail_pending(
                    &pending,
                    TurnWaitStatus::TimedOut,
                    format!(
                        "Remote worker could not be started before its deadline: {last_attempt}"
                    ),
                )
                .await;
        }
        let candidates = match tokio::time::timeout(
            remaining
                .unwrap_or(DELEGATION_TRANSPORT_ATTEMPT_TIMEOUT)
                .min(DELEGATION_TRANSPORT_ATTEMPT_TIMEOUT),
            self.host.authorized_targets(),
        )
        .await
        {
            Ok(Ok(candidates)) => candidates,
            Ok(Err(error)) => {
                return Ok(Self::pending_outcome(
                    &pending,
                    format!("workshop discovery unavailable: {error}"),
                ));
            }
            Err(_) => {
                return Ok(Self::pending_outcome(
                    &pending,
                    "workshop discovery timed out; retrying in the background",
                ));
            }
        };
        let candidate_values = candidates
            .iter()
            .map(|target| target.candidate.clone())
            .collect::<Vec<_>>();
        let resolution = match pending.placement.resolve(&candidate_values) {
            Ok(resolution) => resolution,
            // Offline targets are not authority. Keep the request queued so a
            // transient disconnect can recover, then deliver a terminal timeout.
            Err(error) => {
                return Ok(Self::pending_outcome(
                    &pending,
                    format!("waiting for an authorized workshop: {error}"),
                ));
            }
        };
        let target = candidates
            .into_iter()
            .find(|target| target.target.peer_device_id == resolution.resolved_runtime_id)
            .ok_or_else(|| port_failure("resolved workshop has no authenticated route"))?
            .target;
        let checkpoint = DelegationDispatchCheckpoint {
            target,
            execution_placement: resolution,
        };
        let payload = match pending.resolve(checkpoint.clone()) {
            Ok(payload) => payload,
            Err(error) => {
                return self
                    .fail_pending(
                        &pending,
                        TurnWaitStatus::Failed,
                        format!("Remote worker request was rejected: {error}"),
                    )
                    .await;
            }
        };
        let _dispatch = self.dispatch_gates.lock(&job.id).await;
        if self
            .jobs
            .get(&job.id)
            .await?
            .is_none_or(|current| current.state == JobState::Canceled)
        {
            return Ok(Self::pending_outcome(
                &pending,
                "queued spawn was cancelled",
            ));
        }
        // Stasis preserves progress_json across handler outcomes. The immutable
        // job payload must not be rewritten from inside its leased handler.
        ctx.heartbeat().await?;
        ctx.progress(&checkpoint).await?;
        if self
            .jobs
            .get(&job.id)
            .await?
            .is_none_or(|current| current.state == JobState::Canceled)
        {
            return Ok(Self::pending_outcome(
                &pending,
                "queued spawn was cancelled",
            ));
        }
        self.execute_resolved(job, payload).await
    }

    fn parse(job: &Job) -> StasisResult<DelegationJobPayload> {
        let mut payload: DelegationJobPayload = serde_json::from_str(&job.payload_ref)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        if payload.lifetime_policy_version == 0 {
            // The legacy value represented the implicit daemon-side 120s
            // timeout, never an operator-selected task expiry.
            payload.deadline_at = None;
            payload.lifetime_policy_version = 1;
            if let Some(grant_payload) = payload.request.grant.payload.as_object_mut() {
                grant_payload.remove("deadline_at");
                grant_payload.remove("task_deadline_at");
            }
        }
        if payload.work_id.trim().is_empty() {
            let identity = job
                .id
                .strip_prefix(DELEGATION_JOB_PREFIX)
                .unwrap_or(job.id.as_str());
            payload.work_id = format!("work-delegation-{identity}");
        }
        payload
            .target
            .validate()
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        crate::delegated_task::validate_task_request(&payload.request)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        if payload.poll_interval_seconds == 0 {
            return Err(StasisError::PortFailure(
                "delegation poll interval must be at least one second".to_string(),
            ));
        }
        let grant = &payload.request.grant;
        if grant.job_id.as_deref() != Some(job.id.as_str())
            || grant.correlation_id != job.correlation_id
            || grant.causation_id != job.causation_id
        {
            return Err(StasisError::PortFailure(
                "delegation job identity does not match its Stasis grant".to_string(),
            ));
        }
        Ok(payload)
    }

    fn deferred(
        payload: &DelegationJobPayload,
        message: impl Into<String>,
        observation: Option<&DelegatedTaskObservation>,
    ) -> JobExecutionOutcome {
        JobExecutionOutcome::Deferred {
            scheduled_at: Utc::now()
                + chrono::Duration::seconds(payload.poll_interval_seconds.max(1) as i64),
            message: message.into(),
            execution_id: payload.request.grant.turn_id.clone(),
            diagnostics: Some(
                json!({
                    "provider": "medousa-delegation",
                    "status": "deferred",
                    "wait_status": "pending",
                    "turn_id": payload.request.grant.turn_id,
                    "remote_work_id": observation.map(|value| value.work_id.as_str()),
                    "remote_status": observation.map(|value| value.status),
                })
                .to_string(),
            ),
        }
    }

    fn terminal_outcome(record: TurnWaitRecord) -> JobExecutionOutcome {
        match record.status {
            TurnWaitStatus::Completed => JobExecutionOutcome::Success {
                output_provenance: None,
                execution_id: Some(record.turn_id),
                diagnostics: Some(
                    json!({
                        "provider": "medousa-delegation",
                        "status": "success",
                        "wait_status": "completed",
                        "result": record.result_payload,
                    })
                    .to_string(),
                ),
            },
            TurnWaitStatus::Failed | TurnWaitStatus::Cancelled | TurnWaitStatus::TimedOut => {
                JobExecutionOutcome::FatalFailure {
                    message: record
                        .error_message
                        .unwrap_or_else(|| format!("delegated turn ended as {:?}", record.status)),
                    execution_id: Some(record.turn_id),
                    diagnostics: Some(
                        json!({
                            "provider": "medousa-delegation",
                            "status": "failure",
                            "wait_status": format!("{:?}", record.status).to_ascii_lowercase(),
                        })
                        .to_string(),
                    ),
                }
            }
            TurnWaitStatus::Pending => unreachable!("pending wait is not terminal"),
        }
    }

    async fn complete_failure(
        &self,
        payload: &DelegationJobPayload,
        turn_id: &str,
        status: TurnWaitStatus,
        message: impl Into<String>,
    ) -> StasisResult<JobExecutionOutcome> {
        let message = message.into().chars().take(2_048).collect::<String>();
        if !self
            .delivery
            .deliver_local_terminal(payload, status.clone(), message.clone())
            .await?
        {
            return Ok(Self::deferred(
                payload,
                "source turn handoff receipt is not committed yet",
                None,
            ));
        }
        self.waits
            .complete(turn_id, status, None, Some(message.clone()), Utc::now())
            .await?;
        let record = self.waits.get(turn_id).await?.ok_or_else(|| {
            StasisError::PortFailure("delegation wait disappeared during completion".to_string())
        })?;
        let mut outcome = Self::terminal_outcome(record);
        if let JobExecutionOutcome::FatalFailure {
            message: outcome_message,
            ..
        } = &mut outcome
        {
            *outcome_message = message;
        }
        Ok(outcome)
    }
}

#[async_trait::async_trait]
impl JobHandler for DelegationJobHandler {
    fn job_type(&self) -> &'static str {
        DELEGATION_JOB_TYPE
    }

    async fn execute(&self, job: &Job) -> StasisResult<JobExecutionOutcome> {
        match StoredDelegationPayload::parse(job)? {
            StoredDelegationPayload::Resolved(payload) => {
                let _dispatch = self.dispatch_gates.lock(&job.id).await;
                self.execute_resolved(job, *payload).await
            }
            StoredDelegationPayload::Pending(_) => {
                Err(port_failure("queued spawn requires Stasis JobContext"))
            }
        }
    }

    async fn execute_with_context(
        &self,
        job: &Job,
        ctx: JobContext,
    ) -> StasisResult<JobExecutionOutcome> {
        match StoredDelegationPayload::parse(job)? {
            StoredDelegationPayload::Pending(pending) => {
                self.execute_pending(job, *pending, &ctx).await
            }
            StoredDelegationPayload::Resolved(payload) => {
                let _dispatch = self.dispatch_gates.lock(&job.id).await;
                self.execute_resolved(job, *payload).await
            }
        }
    }
}

impl DelegationJobHandler {
    async fn execute_resolved(
        &self,
        job: &Job,
        payload: DelegationJobPayload,
    ) -> StasisResult<JobExecutionOutcome> {
        let turn_id = payload
            .request
            .grant
            .turn_id
            .as_deref()
            .expect("validated delegated turn id");
        let now = Utc::now();
        let existing = self.waits.get(turn_id).await?;
        if let Some(record) = existing.as_ref()
            && record.status != TurnWaitStatus::Pending
        {
            return Ok(Self::terminal_outcome(record.clone()));
        }
        if existing.is_none() {
            self.waits
                .insert(TurnWaitRecord {
                    turn_id: turn_id.to_string(),
                    job_id: job.id.clone(),
                    session_id: payload.request.grant.session_id.clone(),
                    correlation_id: job.correlation_id.clone(),
                    participant_id: payload
                        .request
                        .grant
                        .participant_id
                        .clone()
                        .unwrap_or_else(|| "paired-medousa-daemon".to_string()),
                    status: TurnWaitStatus::Pending,
                    deadline_at: payload.deadline_at.unwrap_or(DateTime::<Utc>::MAX_UTC),
                    created_at: payload.request.grant.occurred_at,
                    updated_at: now,
                    result_payload: None,
                    error_message: None,
                })
                .await?;
        }
        if payload.deadline_at.is_some_and(|deadline| now >= deadline) {
            return self
                .complete_failure(
                    &payload,
                    turn_id,
                    TurnWaitStatus::TimedOut,
                    "delegated turn did not reach a terminal state before its deadline",
                )
                .await;
        }

        let remaining = payload
            .deadline_at
            .map(|deadline| (deadline - Utc::now()).to_std().unwrap_or_default());
        let observation = match tokio::time::timeout(
            remaining
                .unwrap_or(DELEGATION_TRANSPORT_ATTEMPT_TIMEOUT)
                .min(DELEGATION_TRANSPORT_ATTEMPT_TIMEOUT),
            self.host
                .submit_or_observe(&payload.target, payload.request.clone()),
        )
        .await
        {
            Ok(Ok(observation)) => observation,
            Ok(Err(error))
                if matches!(
                    error.kind,
                    crate::delegated_task::DelegatedTaskErrorKind::Invalid
                        | crate::delegated_task::DelegatedTaskErrorKind::Conflict
                ) =>
            {
                return self
                    .complete_failure(&payload, turn_id, TurnWaitStatus::Failed, error.to_string())
                    .await;
            }
            Ok(Err(error)) => {
                return Ok(Self::deferred(
                    &payload,
                    format!("delegation transport unavailable: {error}"),
                    None,
                ));
            }
            Err(_) => {
                return Ok(Self::deferred(
                    &payload,
                    "delegation transport timed out; retrying in the background",
                    None,
                ));
            }
        };
        if let Err(error) = validate_task_observation(&payload.request, &observation) {
            return self
                .complete_failure(
                    &payload,
                    turn_id,
                    TurnWaitStatus::Failed,
                    format!("delegated observation was rejected: {error}"),
                )
                .await;
        }
        let Some(result) = observation.result.as_ref() else {
            return Ok(Self::deferred(
                &payload,
                "remote delegated worker is still active",
                Some(&observation),
            ));
        };
        if !self.delivery.deliver_terminal(&payload, result).await? {
            return Ok(Self::deferred(
                &payload,
                "source turn handoff receipt is not committed yet",
                Some(&observation),
            ));
        }
        let ack = self.ingress.accept(result.terminal.clone()).await?;
        if ack.disposition == IngressDisposition::Rejected {
            return self
                .complete_failure(
                    &payload,
                    turn_id,
                    TurnWaitStatus::Failed,
                    ack.message
                        .unwrap_or_else(|| "delegated terminal ingress rejected".to_string()),
                )
                .await;
        }
        let record = self.waits.get(turn_id).await?.ok_or_else(|| {
            StasisError::PortFailure(
                "delegation wait disappeared after terminal ingress".to_string(),
            )
        })?;
        Ok(Self::terminal_outcome(record))
    }
}

pub struct DelegationService {
    runtime: Arc<RuntimeComposition>,
    authority_id: AuthorityId,
    session_store: Arc<dyn SessionStore>,
    memory_reader: Option<
        Arc<dyn stasis::ports::outbound::memory::memory_context_reader::MemoryContextReader>,
    >,
    context_execution: Arc<medousa_forge::execution::ForgeExecutionService>,
    endpoints: Arc<dyn DeliveryEndpointStore>,
    waits: Arc<dyn TurnWaitStore>,
    delivery: Arc<DelegationResultDelivery>,
    host: Arc<dyn DelegatedTaskTransport>,
    active_drivers: Mutex<HashSet<String>>,
    dispatch_gates: Arc<DelegationDispatchGates>,
}

impl DelegationService {
    async fn export_context(
        &self,
        session: &SessionId,
        created_by: &str,
        correlation_key: &str,
        created_at: DateTime<Utc>,
        selection: Option<crate::delegated_task::DelegatedContextSelection>,
        coding_peer: bool,
    ) -> Result<crate::delegated_task::DelegatedContextGrant, DelegatedTaskError> {
        let store = self.session_store.clone();
        let authority = self.authority_id.clone();
        let session = session.clone();
        let created_by = created_by.to_string();
        let correlation_key = correlation_key.to_string();
        self.context_execution
            .run(
                medousa_forge::execution::ExecutionClass::StoreIo,
                crate::delegated_task::MAX_DELEGATED_CONTEXT_BYTES,
                move || {
                    let build = if coding_peer {
                        crate::delegated_task::build_peer_context_grant
                    } else {
                        crate::delegated_task::build_selected_context_grant
                    };
                    Ok(build(
                        store.as_ref(),
                        &authority,
                        &session,
                        &created_by,
                        &correlation_key,
                        created_at,
                        selection,
                    ))
                },
            )
            .await
            .map_err(|error| DelegatedTaskError::internal(error.to_string()))?
    }

    pub async fn operator_bot_replay(
        self: &Arc<Self>,
        profile_id: &str,
        request_id: &str,
        request_fingerprint: &str,
    ) -> StasisResult<Option<DelegationTicket>> {
        let identity = deterministic_identity(
            "",
            &[
                b"operator-bot-ask",
                profile_id.as_bytes(),
                request_id.as_bytes(),
            ],
        );
        let job_id = format!("{DELEGATION_JOB_PREFIX}{identity}");
        let Some(job) = self.runtime.get_job(&job_id).await? else {
            return Ok(None);
        };
        let StoredDelegationPayload::Resolved(payload) = StoredDelegationPayload::parse(&job)?
        else {
            return Err(port_failure(
                "operator request identity conflicts with queued work",
            ));
        };
        if payload.operator_profile_id.as_deref() != Some(profile_id)
            || payload.operator_request_fingerprint.as_deref() != Some(request_fingerprint)
        {
            return Err(port_failure("request ID reused with different Bot request"));
        }
        let turn_id = format!("{DELEGATION_TURN_PREFIX}{identity}");
        self.start_driver(job_id.clone(), turn_id.clone());
        Ok(Some(DelegationTicket {
            work_id: payload.work_id,
            job_id,
            turn_id,
            status: "existing",
            parent_runtime_id: payload.request.parent_runtime_id.clone(),
            execution_placement: payload.request.execution_placement.clone(),
        }))
    }
    /// Admit an explicit operator Bot request through the same durable Stasis
    /// job and signed mesh transport used by turn-originated delegation.
    /// A retry with the same principal and request ID observes the original
    /// payload; it never appends a second source turn or changes destination.
    #[expect(
        clippy::too_many_arguments,
        reason = "durable operator admission binds every caller and destination input explicitly"
    )]
    pub async fn submit_operator_bot(
        self: &Arc<Self>,
        profile_id: &str,
        request_id: &str,
        request_fingerprint: &str,
        prompt: &str,
        bot: &BotProfile,
        target: DelegationTarget,
        parent_runtime_id: &str,
        source_session_id: Option<&str>,
    ) -> StasisResult<DelegationTicket> {
        let request_id = request_id.trim();
        let prompt = prompt.trim();
        if request_id.is_empty()
            || request_id.len() > 256
            || request_id.chars().any(char::is_control)
            || prompt.is_empty()
            || prompt.chars().count() > crate::delegated_task::MAX_DELEGATED_PROMPT_CHARS
            || profile_id.trim().is_empty()
            || bot.owner_profile_id != profile_id
            || bot.archived
        {
            return Err(port_failure("invalid operator Bot request"));
        }
        let external = bot
            .external_agent
            .as_ref()
            .ok_or_else(|| port_failure("Bot has no enrolled external executor"))?;
        if external.home_workshop_id != target.peer_device_id {
            return Err(port_failure(
                "Bot home workshop does not match exact target",
            ));
        }
        target.validate().map_err(port_failure)?;
        let _admission = OPERATOR_ASK_ADMISSION.lock().await;
        let identity = deterministic_identity(
            "",
            &[
                b"operator-bot-ask",
                profile_id.as_bytes(),
                request_id.as_bytes(),
            ],
        );
        let job_id = format!("{DELEGATION_JOB_PREFIX}{identity}");
        let turn_id = format!("{DELEGATION_TURN_PREFIX}{identity}");
        let work_id = format!("work-delegation-{identity}");
        if let Some(job) = self.runtime.get_job(&job_id).await? {
            let StoredDelegationPayload::Resolved(payload) = StoredDelegationPayload::parse(&job)?
            else {
                return Err(port_failure(
                    "operator request identity conflicts with queued work",
                ));
            };
            if payload.operator_profile_id.as_deref() != Some(profile_id)
                || payload.operator_request_fingerprint.as_deref() != Some(request_fingerprint)
            {
                return Err(port_failure("request ID reused with different Bot request"));
            }
            self.start_driver(job_id.clone(), turn_id.clone());
            return Ok(DelegationTicket {
                work_id,
                job_id,
                turn_id,
                status: "existing",
                parent_runtime_id: payload.request.parent_runtime_id.clone(),
                execution_placement: payload.request.execution_placement.clone(),
            });
        }
        let placement = ExecutionPlacementResolution::resolved(
            crate::workshop_contract::ExecutionTargetSelection::Exact {
                runtime_id: external.home_workshop_id.clone(),
            },
            external.home_workshop_id.clone(),
            crate::workshop_contract::ExecutionResolutionReason::ExactTarget,
        );
        let worker = crate::delegated_task::WorkerSpawnSpec {
            schema_version: crate::delegated_task::WORKER_SPAWN_SPEC_SCHEMA_VERSION,
            intent: "coder".to_string(),
            task: prompt.to_string(),
            user_ack: "Delegated to the Bot.".to_string(),
            manuscript_ids: Vec::new(),
            manuscript: None,
            external_agent: Some(external.clone()),
            stage_role: None,
            model_hint: None,
            reasoning_effort: None,
            parent: crate::delegated_task::WorkerParentSpec {
                stream_turn_id: 0,
                turn_correlation_id: format!("bot-ask-{identity}"),
                agent_mode: Some("coder".to_string()),
                original_user_prompt: prompt.to_string(),
                provider: "external-agent".to_string(),
                model: format!("{}-cli", external.runtime.as_str()),
                response_depth_mode: "standard".to_string(),
                code_work_id: None,
                bot: Some(crate::delegated_task::WorkerBotSpec {
                    bot_id: bot.bot_id.to_string(),
                    profile_revision: bot.revision,
                    memory_scope_id: bot.memory_scope_id.clone(),
                    prompt_appendix:
                        crate::agent_runtime::execution_context::BotTurnIdentity::from_profile(bot)
                            .prompt_appendix(),
                }),
                supports_ui_artifacts: false,
                supports_liquid_markdown: false,
                supports_browser_host: false,
            },
            code_project: Some(crate::delegated_task::WorkerCodeProjectRef {
                runtime_id: external.home_workshop_id.clone(),
                work_id: external.forge_work_id.clone(),
                repo_id: external.forge_repo_id.clone(),
            }),
            code_project_setup: None,
            execution_placement: placement.clone(),
            world_ids: Vec::new(),
            max_tool_rounds: 1,
            // This is the mesh admission tool domain. ACP tools and their
            // permissions remain the external supervisor's responsibility.
            tools: crate::delegated_task::WorkerToolRequest {
                names: vec!["cognition_turn".to_string()],
            },
        };
        crate::delegated_task::validate_worker_spawn_spec(&worker).map_err(port_failure)?;
        let source_session = SessionId::parse(
            source_session_id
                .map(str::to_owned)
                .unwrap_or_else(|| format!("ses_botask_{identity}")),
        )
        .map_err(|error| port_failure(error.to_string()))?;
        let source_execution = medousa_types::ExecutionRef {
            authority_id: self.authority_id.clone(),
            session_id: source_session.clone(),
            execution_id: medousa_types::ExecutionId::parse(format!("exec_botask_{identity}"))
                .map_err(|error| port_failure(error.to_string()))?,
        };
        let entries = self.session_store.load_transcript_entries(&source_session);
        let admitted = entries
            .iter()
            .filter(|entry| entry.caused_by.as_ref() == Some(&source_execution))
            .collect::<Vec<_>>();
        if admitted.is_empty() {
            let now = Utc::now();
            self.session_store
                .append_transcript_batch(
                    &source_session,
                    &[
                        TranscriptAppend::native(
                            ConversationTurn::plain(
                                "user",
                                prompt.to_string(),
                                now,
                                Vec::new(),
                                None,
                            ),
                            Some(source_execution.clone()),
                        ),
                        TranscriptAppend::native(
                            ConversationTurn::plain(
                                "assistant",
                                "Delegated to the Bot.".to_string(),
                                now,
                                Vec::new(),
                                None,
                            ),
                            Some(source_execution.clone()),
                        ),
                    ],
                )
                .await
                .map_err(port_failure)?;
        } else if admitted.len() != 2
            || admitted[0].turn.role != "user"
            || admitted[0].turn.content != prompt
            || admitted[1].turn.content != "Delegated to the Bot."
        {
            return Err(port_failure(
                "request ID source transcript conflicts with payload",
            ));
        }
        let now = Utc::now();
        let grant = AgentEnvelope {
            schema_version: AGENT_ENVELOPE_SCHEMA_VERSION_V1,
            kind: AgentEnvelopeKind::TurnGranted,
            envelope_id: format!("grant-{turn_id}"),
            session_id: source_session.to_string(),
            thread_id: Some(format!("bot-ask-{identity}")),
            turn_id: Some(turn_id.clone()),
            job_id: Some(job_id.clone()),
            correlation_id: format!("bot-ask-{identity}"),
            causation_id: source_execution.execution_id.to_string(),
            participant_id: Some("paired-medousa-daemon".to_string()),
            occurred_at: now,
            payload: json!({ "user_prompt": prompt, "system_prompt": null }),
        };
        let context = self
            .export_context(
                &source_session,
                &format!("operator:{profile_id}"),
                &turn_id,
                now,
                None,
                false,
            )
            .await
            .map_err(port_failure)?;
        let payload = DelegationJobPayload {
            work_id: work_id.clone(),
            target,
            request: DelegatedTaskRequest {
                schema_version: DELEGATED_TASK_SCHEMA_VERSION,
                grant,
                source_execution: source_execution.clone(),
                parent_runtime_id: parent_runtime_id.to_string(),
                execution_placement: placement.clone(),
                worker: Some(worker),
                context,
            },
            operator_profile_id: Some(profile_id.to_string()),
            callback_profile_id: None,
            operator_request_id: Some(request_id.to_string()),
            operator_request_fingerprint: Some(request_fingerprint.to_string()),
            intent: "coder".to_string(),
            user_ack: "Delegated to the Bot.".to_string(),
            deadline_at: None,
            lifetime_policy_version: 1,
            poll_interval_seconds: 1,
        };
        crate::delegated_task::validate_task_request(&payload.request).map_err(port_failure)?;
        self.runtime
            .enqueue_job(NewJob {
                id: job_id.clone(),
                queue: "default".to_string(),
                job_type: DELEGATION_JOB_TYPE.to_string(),
                payload_ref: serde_json::to_string(&payload).map_err(port_failure)?,
                priority: 100,
                max_attempts: 3,
                idempotency_key: format!("bot-ask:{identity}"),
                correlation_id: format!("bot-ask-{identity}"),
                causation_id: source_execution.execution_id.to_string(),
                trace_id: format!("bot-ask-{identity}"),
                input_provenance: None,
                placement: stasis::domain::runtime::placement::PlacementConstraints::unrestricted(),
                scheduled_at: now,
                backoff_policy: BackoffPolicy::default(),
            })
            .await?;
        self.start_driver(job_id.clone(), turn_id.clone());
        Ok(DelegationTicket {
            work_id,
            job_id,
            turn_id,
            status: "pending",
            parent_runtime_id: parent_runtime_id.to_string(),
            execution_placement: placement,
        })
    }

    pub async fn operator_bot_status(
        &self,
        profile_id: &str,
        job_id: &str,
    ) -> StasisResult<Option<Value>> {
        let Some(job) = self.runtime.get_job(job_id).await? else {
            return Ok(None);
        };
        if job.job_type != DELEGATION_JOB_TYPE {
            return Ok(None);
        }
        let StoredDelegationPayload::Resolved(payload) = StoredDelegationPayload::parse(&job)?
        else {
            return Ok(None);
        };
        if payload.operator_profile_id.as_deref() != Some(profile_id) {
            return Ok(None);
        }
        let turn_id = payload.request.grant.turn_id.as_deref().unwrap_or_default();
        let wait = self.waits.get(turn_id).await?;
        let terminal_status = wait
            .as_ref()
            .filter(|record| record.status != TurnWaitStatus::Pending)
            .map(|record| wait_status_name(record.status.clone()));
        let progress = job
            .progress_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let remote_status = progress
            .as_ref()
            .and_then(|value| value.get("remote_status"))
            .and_then(Value::as_str);
        let status = terminal_status.unwrap_or(match job.state {
            JobState::Failed | JobState::DeadLetter => "failed",
            JobState::Canceled => "cancelled",
            _ => match remote_status {
                Some("pending") => "destination_admitted",
                Some("running") => "running",
                _ => "transport_pending",
            },
        });
        let source_entries = self
            .session_store
            .load_transcript_entries(&payload.request.source_execution.session_id);
        let result_entry_id =
            deterministic_identity("ent_", &[b"delegated-result", turn_id.as_bytes()]);
        let result = source_entries
            .iter()
            .rev()
            .find(|entry| entry.entry_id.as_str() == result_entry_id)
            .map(|entry| entry.turn.content.clone());
        Ok(Some(json!({
            "job_id": job_id,
            "work_id": payload.work_id,
            "status": status,
            "retryable": status == "transport_pending",
            "admission_uncertain": status == "transport_pending" && job.last_error.is_some(),
            "result": result,
            "error": wait.as_ref().and_then(|record| record.error_message.as_ref()).or(job.last_error.as_ref()),
            "last_attempt": job.last_error,
            "destination_runtime_id": payload.request.execution_placement.resolved_runtime_id,
            "bot_id": payload.request.worker.as_ref().and_then(|worker| worker.parent.bot.as_ref()).map(|bot| bot.bot_id.as_str()),
            "runtime": payload.request.worker.as_ref().and_then(|worker| worker.external_agent.as_ref()).map(|executor| executor.runtime),
            "forge_work_id": payload.request.worker.as_ref().and_then(|worker| worker.external_agent.as_ref()).map(|executor| executor.forge_work_id.as_str()),
            "forge_repo_id": payload.request.worker.as_ref().and_then(|worker| worker.external_agent.as_ref()).map(|executor| executor.forge_repo_id.as_str()),
            "terminal_payload": wait.as_ref().and_then(|record| record.result_payload.as_ref()),
            "request_id": payload.operator_request_id,
        })))
    }

    /// Commit the immutable request and its parent context before any transport
    /// work. Discovery and dispatch belong to the Stasis job, never this turn.
    pub(crate) async fn enqueue_spawn(
        self: &Arc<Self>,
        spawn: PendingRemoteWorker,
        mut placement: WorkshopPlacementRequest,
    ) -> StasisResult<Value> {
        let execution = active_turn_execution_context()
            .ok_or_else(|| port_failure("delegation requires an admitted daemon turn"))?;
        if spawn.task.trim().is_empty() || spawn.user_ack.trim().is_empty() {
            return Err(port_failure(
                "delegated task and user acknowledgement are required",
            ));
        }
        if placement.parent_runtime_id.trim().is_empty() {
            return Err(port_failure(
                "delegation parent runtime identity is required",
            ));
        }
        if let crate::workshop_contract::ExecutionTargetSelection::Exact { runtime_id } =
            &mut placement.requested
        {
            *runtime_id = runtime_id.trim().to_string();
            if runtime_id.is_empty()
                || runtime_id.len() > 256
                || !runtime_id.bytes().all(|byte| matches!(byte, 0x21..=0x7e))
            {
                return Err(port_failure(
                    ExecutionTargetResolutionError::InvalidRuntimeId,
                ));
            }
        }
        let immutable_request = serde_json::to_vec(&(&spawn, &placement)).map_err(port_failure)?;
        let identity = deterministic_identity(
            "",
            &[
                b"queued-spawn",
                execution.session_id().as_str().as_bytes(),
                execution.turn_id().as_bytes(),
                &immutable_request,
            ],
        );
        let job_id = format!("{DELEGATION_JOB_PREFIX}{identity}");
        let turn_id = format!("{DELEGATION_TURN_PREFIX}{identity}");
        let work_id = format!("work-delegation-{identity}");
        if self.runtime.get_job(&job_id).await?.is_none() {
            let now = Utc::now();
            let grant = AgentEnvelope {
                schema_version: AGENT_ENVELOPE_SCHEMA_VERSION_V1,
                kind: AgentEnvelopeKind::TurnGranted,
                envelope_id: format!("grant-{turn_id}"),
                session_id: execution.session_id().to_string(),
                thread_id: Some(execution.correlation_id().to_string()),
                turn_id: Some(turn_id.clone()),
                job_id: Some(job_id.clone()),
                correlation_id: execution.correlation_id().to_string(),
                causation_id: execution.turn_id().to_string(),
                participant_id: Some("paired-medousa-daemon".to_string()),
                occurred_at: now,
                payload: json!({"user_prompt":spawn.task, "system_prompt":null}),
            };
            let source_execution =
                source_execution_from_grant(&self.authority_id, &grant).map_err(port_failure)?;
            let context = self
                .export_context(
                    execution.session_id(),
                    &format!("daemon:{}", self.authority_id),
                    &turn_id,
                    now,
                    None,
                    false,
                )
                .await
                .map_err(port_failure)?;
            let payload = PendingDelegationSpawn {
                work_id: work_id.clone(),
                spawn: spawn.clone(),
                placement: placement.clone(),
                grant,
                source_execution,
                callback_profile_id: execution.principal().profile_id().map(str::to_owned),
                context,
                deadline_at: None,
                lifetime_policy_version: 1,
            };
            self.runtime
                .enqueue_job(NewJob {
                    id: job_id.clone(),
                    queue: "default".to_string(),
                    job_type: DELEGATION_JOB_TYPE.to_string(),
                    payload_ref: serde_json::to_string(&payload).map_err(port_failure)?,
                    priority: 100,
                    max_attempts: 3,
                    idempotency_key: format!("delegation:{identity}"),
                    correlation_id: execution.correlation_id().to_string(),
                    causation_id: execution.turn_id().to_string(),
                    trace_id: execution.correlation_id().to_string(),
                    input_provenance: None,
                    placement:
                        stasis::domain::runtime::placement::PlacementConstraints::unrestricted(),
                    scheduled_at: now,
                    backoff_policy: BackoffPolicy::default(),
                })
                .await?;
            register_in_flight_work(execution.session_id().as_str(), &work_id, &spawn.task);
        }
        if !cfg!(feature = "full-daemon") || execution.principal().profile_id().is_none() {
            execution
                .session_waits
                .track(turn_id.clone(), work_id.clone(), self.waits.clone());
        }
        self.start_driver(job_id.clone(), turn_id);
        Ok(json!({
            "ok":true, "worker_queued":true, "worker_spawned":false,
            "work_id":work_id, "stasis_job_id":job_id, "status":"queued",
            "execution_target":"bound_remote", "parent_runtime_id":placement.parent_runtime_id,
            "requested_execution_target":placement.requested, "execution_placement":null,
            "intent":spawn.intent, "user_ack":spawn.user_ack,
            "message":"Remote worker request saved. Workshop discovery and startup continue in the background; report this as queued, not started.",
        }))
    }

    pub async fn active_work_inventories(
        &self,
        include_terminal: bool,
    ) -> Result<Vec<Value>, crate::delegated_task::DelegatedTaskError> {
        self.host.active_work_inventories(include_terminal).await
    }

    pub async fn authorized_targets(
        &self,
    ) -> Result<Vec<AuthorizedDelegationTarget>, crate::delegated_task::DelegatedTaskError> {
        self.host.authorized_targets().await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "exact peer proposal scope is explicit at the service boundary"
    )]
    pub async fn propose_remote_peer(
        &self,
        target_runtime_id: &str,
        forge_work_id: &str,
        request_key: &str,
        runtime: medousa_types::coordination::ExternalPeerRuntime,
        instructions: &str,
        continue_owner: bool,
        existing_agent_session_id: Option<String>,
        context_selection: Option<crate::delegated_task::DelegatedContextSelection>,
    ) -> Result<crate::peer_coordination_mesh::RemotePeerProposalResponse, DelegatedTaskError> {
        let execution = active_turn_execution_context().ok_or_else(|| {
            DelegatedTaskError::invalid("remote peer proposal requires an admitted owner turn")
        })?;
        let target = self
            .host
            .authorized_targets()
            .await?
            .into_iter()
            .find(|candidate| {
                candidate.target.peer_device_id == target_runtime_id
                    && candidate.candidate.agent_selectable
            })
            .map(|candidate| candidate.target)
            .ok_or_else(|| {
                DelegatedTaskError::conflict(
                    "exact workshop is unavailable for agent-targeted Assistant work",
                )
            })?;
        let context = self
            .export_context(
                execution.session_id(),
                &format!("daemon:{}", self.authority_id),
                request_key,
                Utc::now(),
                context_selection,
                true,
            )
            .await?;
        let instructions = if context_selection.is_none() {
            let owner = execution
                .principal()
                .profile_id()
                .or(execution.legacy_scope().identity_user_id.as_deref());
            continuity::with_locus_continuity(
                self.memory_reader.as_deref(),
                owner,
                execution.memory_session_id(),
                instructions,
                context.entries.last().unwrap().turn.timestamp,
            )
            .await
        } else {
            instructions.to_string()
        };
        let source_execution = medousa_types::ExecutionRef {
            authority_id: self.authority_id.clone(),
            session_id: execution.session_id().clone(),
            execution_id: medousa_types::ExecutionId::parse(execution.owner_request_turn())
                .map_err(|error| DelegatedTaskError::invalid(error.to_string()))?,
        };
        let request = crate::peer_coordination_mesh::RemotePeerProposalRequest {
            schema_version: crate::peer_coordination_mesh::REMOTE_PEER_PROPOSAL_SCHEMA_VERSION,
            source_execution,
            owner_session_id: execution.session_id().clone(),
            target_runtime_id: target_runtime_id.to_string(),
            forge_work_id: forge_work_id.to_string(),
            request_key: request_key.to_string(),
            runtime,
            instructions,
            continue_owner,
            existing_agent_session_id,
            context,
        };
        crate::peer_coordination_mesh::validate_remote_peer_proposal_request(&request)?;
        let digest = crate::peer_coordination_mesh::remote_peer_proposal_request_digest(&request)
            .map_err(|error| DelegatedTaskError::internal(error.to_string()))?;
        let response = self.host.propose_peer(&target, request).await?;
        if let Some(binding) = response.binding.as_ref()
            && continue_owner
        {
            let wait = session_results::NativeSessionWait::open(
                &self.runtime,
                &digest,
                execution.session_id().as_str(),
                &binding.assignment_id,
                binding.execution_session.session_id.as_str(),
            )
            .await
            .map_err(|error| DelegatedTaskError::internal(error.to_string()))?;
            // The full daemon returns completion through a fresh owner callback.
            // Portable embedded builds retain their existing ready-result adapter
            // until they have a durable fresh-turn callback host of their own.
            #[cfg(not(feature = "full-daemon"))]
            execution
                .session_waits
                .track(wait.id, binding.assignment_id.clone(), wait.store);
            #[cfg(feature = "full-daemon")]
            let _ = wait;
        }
        Ok(response)
    }

    pub async fn binding(&self) -> Result<Option<DelegationBinding>> {
        self.endpoints
            .get(DELEGATION_ENDPOINT_ID)
            .await
            .map_err(anyhow::Error::new)?
            .map(binding_from_endpoint)
            .transpose()
            .map(Option::flatten)
    }

    pub async fn bind(&self, target: DelegationTarget) -> Result<DelegationBinding> {
        target.validate()?;
        let now = Utc::now();
        let created_at = self
            .endpoints
            .get(DELEGATION_ENDPOINT_ID)
            .await
            .map_err(anyhow::Error::new)?
            .map(|endpoint| endpoint.created_at)
            .unwrap_or(now);
        let endpoint = self
            .endpoints
            .upsert(NewDeliveryEndpoint {
                endpoint_id: DELEGATION_ENDPOINT_ID.to_string(),
                name: "Explicit paired Medousa delegation".to_string(),
                protocol: DeliveryProtocol::HttpWebhook,
                target: format!("medousa-peer://{}", target.peer_device_id.trim()),
                metadata: Some(serde_json::to_string(&target)?),
                created_at,
            })
            .await
            .map_err(anyhow::Error::new)?;
        binding_from_endpoint(endpoint)?
            .ok_or_else(|| anyhow!("delegation binding stayed disabled"))
    }

    pub async fn clear(&self) -> Result<bool> {
        self.endpoints
            .set_enabled(DELEGATION_ENDPOINT_ID, false)
            .await
            .map_err(anyhow::Error::new)
    }

    pub fn set_completion_sink(&self, sink: Arc<dyn DelegationCompletionSink>) {
        self.delivery.set_live_sink(sink);
    }

    pub async fn submit_to(
        self: &Arc<Self>,
        target: DelegationTarget,
        worker: crate::delegated_task::WorkerSpawnSpec,
        parent_runtime_id: &str,
        execution_placement: ExecutionPlacementResolution,
    ) -> StasisResult<DelegationTicket> {
        crate::delegated_task::validate_worker_spawn_spec(&worker)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        if worker.execution_placement != execution_placement {
            return Err(StasisError::PortFailure(
                "worker specification placement does not match the resolved target".to_string(),
            ));
        }
        let task = worker.task.trim();
        if task.is_empty() {
            return Err(StasisError::PortFailure(
                "delegated task is required".to_string(),
            ));
        }
        let user_ack = worker.user_ack.trim();
        if user_ack.is_empty() {
            return Err(StasisError::PortFailure(
                "delegated user acknowledgement is required".to_string(),
            ));
        }
        target
            .validate()
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        let parent_runtime_id = parent_runtime_id.trim();
        if parent_runtime_id.is_empty() {
            return Err(StasisError::PortFailure(
                "delegation parent runtime identity is required".to_string(),
            ));
        }
        let target_runtime_id = target.peer_device_id.trim();
        if execution_placement.resolved_runtime_id != target_runtime_id {
            return Err(StasisError::PortFailure(
                ExecutionTargetResolutionError::ExactUnavailable {
                    runtime_id: execution_placement.resolved_runtime_id.clone(),
                }
                .to_string(),
            ));
        }
        let execution = active_turn_execution_context().ok_or_else(|| {
            StasisError::PortFailure("delegation requires an admitted daemon turn".to_string())
        })?;
        let requested_placement = serde_json::to_vec(&execution_placement.requested)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        let worker_digest = crate::delegated_task::worker_spec_digest(&worker)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        let identity = deterministic_identity(
            "",
            &[
                execution.session_id().as_str().as_bytes(),
                execution.turn_id().as_bytes(),
                task.as_bytes(),
                target_runtime_id.as_bytes(),
                parent_runtime_id.as_bytes(),
                &requested_placement,
                worker_digest.as_bytes(),
            ],
        );
        let job_id = format!("delegation-job-{identity}");
        let turn_id = format!("delegation-turn-{identity}");
        let work_id = format!("work-delegation-{identity}");
        if self.runtime.get_job(&job_id).await?.is_none() {
            let now = Utc::now();
            let grant = AgentEnvelope {
                schema_version: AGENT_ENVELOPE_SCHEMA_VERSION_V1,
                kind: AgentEnvelopeKind::TurnGranted,
                envelope_id: format!("grant-{turn_id}"),
                session_id: execution.session_id().to_string(),
                thread_id: Some(execution.correlation_id().to_string()),
                turn_id: Some(turn_id.clone()),
                job_id: Some(job_id.clone()),
                correlation_id: execution.correlation_id().to_string(),
                causation_id: execution.turn_id().to_string(),
                participant_id: Some("paired-medousa-daemon".to_string()),
                occurred_at: now,
                payload: json!({
                    "user_prompt": task,
                    "system_prompt": null,
                }),
            };
            let context = self
                .export_context(
                    execution.session_id(),
                    &format!("daemon:{}", self.authority_id),
                    &turn_id,
                    now,
                    None,
                    false,
                )
                .await
                .map_err(|error| StasisError::PortFailure(error.to_string()))?;
            let source_execution = source_execution_from_grant(&self.authority_id, &grant)
                .map_err(|error| StasisError::PortFailure(error.to_string()))?;
            let payload = DelegationJobPayload {
                work_id: work_id.clone(),
                target,
                request: DelegatedTaskRequest {
                    schema_version: crate::delegated_task::DELEGATED_TASK_SCHEMA_VERSION,
                    grant,
                    source_execution,
                    parent_runtime_id: parent_runtime_id.to_string(),
                    execution_placement: execution_placement.clone(),
                    worker: Some(worker.clone()),
                    context,
                },
                operator_profile_id: None,
                callback_profile_id: execution.principal().profile_id().map(str::to_owned),
                operator_request_id: None,
                operator_request_fingerprint: None,
                intent: worker.intent.clone(),
                user_ack: user_ack.to_string(),
                deadline_at: None,
                lifetime_policy_version: 1,
                poll_interval_seconds: 1,
            };
            self.runtime
                .enqueue_job(NewJob {
                    id: job_id.clone(),
                    queue: "default".to_string(),
                    job_type: DELEGATION_JOB_TYPE.to_string(),
                    payload_ref: serde_json::to_string(&payload)
                        .map_err(|error| StasisError::PortFailure(error.to_string()))?,
                    priority: 100,
                    max_attempts: 3,
                    idempotency_key: format!("delegation:{identity}"),
                    correlation_id: execution.correlation_id().to_string(),
                    causation_id: execution.turn_id().to_string(),
                    trace_id: execution.correlation_id().to_string(),
                    input_provenance: None,
                    placement:
                        stasis::domain::runtime::placement::PlacementConstraints::unrestricted(),
                    scheduled_at: Utc::now(),
                    backoff_policy: BackoffPolicy::default(),
                })
                .await?;
        }
        if !cfg!(feature = "full-daemon") || execution.principal().profile_id().is_none() {
            execution
                .session_waits
                .track(turn_id.clone(), work_id.clone(), self.waits.clone());
        }
        self.start_driver(job_id.clone(), turn_id.clone());
        Ok(DelegationTicket {
            work_id,
            job_id,
            turn_id,
            status: "pending",
            parent_runtime_id: parent_runtime_id.to_string(),
            execution_placement,
        })
    }

    pub async fn resume_pending(self: &Arc<Self>) -> StasisResult<usize> {
        let jobs = self.all_delegation_jobs().await?;
        let mut resumed = 0;
        for job in jobs.into_iter().filter(|job| {
            matches!(
                job.state,
                JobState::Enqueued | JobState::Leased | JobState::Running
            )
        }) {
            let payload = StoredDelegationPayload::parse(&job)?;
            let Some(turn_id) = payload.grant().turn_id.clone() else {
                continue;
            };
            if self.start_driver(job.id, turn_id) {
                resumed += 1;
            }
        }
        Ok(resumed)
    }

    pub async fn status(
        &self,
        work_id: Option<&str>,
        session_id: Option<&str>,
    ) -> StasisResult<Value> {
        let execution = active_turn_execution_context().ok_or_else(|| {
            StasisError::PortFailure("workshop status requires an admitted daemon turn".to_string())
        })?;
        let active_session = execution.session_id().as_str();
        if session_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_some_and(|requested| requested != active_session)
        {
            return Err(StasisError::PortFailure(
                "workshop status is scoped to the active host session".to_string(),
            ));
        }

        let requested_work = work_id.map(str::trim).filter(|value| !value.is_empty());
        let mut workers = Vec::new();
        for job in self.all_delegation_jobs().await? {
            let payload = match StoredDelegationPayload::parse(&job)? {
                StoredDelegationPayload::Resolved(payload) => payload,
                StoredDelegationPayload::Pending(pending) => {
                    if pending.source_execution.session_id.as_str() != active_session
                        || requested_work.is_some_and(|requested| requested != pending.work_id)
                    {
                        continue;
                    }
                    let wait = self
                        .waits
                        .get(pending.grant.turn_id.as_deref().unwrap_or_default())
                        .await?;
                    workers.push(json!({
                        "work_id":pending.work_id, "stasis_job_id":job.id,
                        "status":wait.as_ref().filter(|record| record.status != TurnWaitStatus::Pending)
                            .map(|record| wait_status_name(record.status.clone()))
                            .unwrap_or_else(|| if matches!(job.state, JobState::Enqueued | JobState::Leased | JobState::Running) {"queued"} else {job_status_name(&job.state)}),
                        "stage":"discovery", "intent":pending.spawn.intent, "task":pending.spawn.task,
                        "parent_runtime_id":pending.placement.parent_runtime_id,
                        "requested_execution_target":pending.placement.requested, "execution_placement":null,
                        "error":wait.as_ref().and_then(|record| record.error_message.clone()),
                        "last_attempt":job.last_error,
                    }));
                    continue;
                }
            };
            if payload.request.source_execution.session_id.as_str() != active_session
                || requested_work.is_some_and(|requested| requested != payload.work_id)
            {
                continue;
            }
            let turn_id = payload.request.grant.turn_id.as_deref().unwrap_or_default();
            let wait = self.waits.get(turn_id).await?;
            let status = wait
                .as_ref()
                .map(|record| wait_status_name(record.status.clone()))
                .unwrap_or_else(|| job_status_name(&job.state));
            workers.push(json!({
                "work_id": payload.work_id,
                "stasis_job_id": job.id,
                "status": status,
                "intent": payload.intent,
                "task": payload.request.grant.payload.get("user_prompt"),
                "worker_spec_digest": payload.request.worker.as_ref().and_then(|worker| crate::delegated_task::worker_spec_digest(worker).ok()),
                "manuscript_ids": payload.request.worker.as_ref().map(|worker| worker.manuscript_ids.clone()).unwrap_or_default(),
                "stage_role": payload.request.worker.as_ref().and_then(|worker| worker.stage_role.clone()),
                "model_hint": payload.request.worker.as_ref().and_then(|worker| worker.model_hint.clone()),
                "bot_id": payload.request.worker.as_ref().and_then(|worker| worker.parent.bot.as_ref()).map(|bot| bot.bot_id.clone()),
                "result": wait.as_ref().and_then(|record| record.result_payload.clone()),
                "error": wait.as_ref().and_then(|record| record.error_message.clone()),
                "parent_runtime_id": payload.request.parent_runtime_id,
                "execution_placement": payload.request.execution_placement,
            }));
        }
        if requested_work.is_some() && workers.is_empty() {
            return Err(StasisError::PortFailure(format!(
                "work_id not found in active session: {}",
                requested_work.unwrap_or_default()
            )));
        }
        Ok(json!({
            "ok": true,
            "execution_target": "bound_remote",
            "parent_runtime_id": workers.first().map(|worker| &worker["parent_runtime_id"]),
            "workers": workers,
        }))
    }

    pub async fn cancel(&self, work_id: &str) -> StasisResult<Value> {
        let work_id = work_id.trim();
        if work_id.is_empty() {
            return Err(StasisError::PortFailure("work_id is required".to_string()));
        }
        let execution = active_turn_execution_context().ok_or_else(|| {
            StasisError::PortFailure(
                "workshop cancellation requires an admitted daemon turn".to_string(),
            )
        })?;
        self.cancel_owned(work_id, execution.session_id()).await
    }

    pub async fn cancel_operator_bot(&self, profile_id: &str, job_id: &str) -> StasisResult<Value> {
        let job = self
            .runtime
            .get_job(job_id)
            .await?
            .ok_or_else(|| port_failure("operator Bot job not found"))?;
        let StoredDelegationPayload::Resolved(payload) = StoredDelegationPayload::parse(&job)?
        else {
            return Err(port_failure("operator Bot job is not admitted"));
        };
        if payload.operator_profile_id.as_deref() != Some(profile_id) {
            return Err(port_failure("operator Bot job not found"));
        }
        self.cancel_owned(
            &payload.work_id,
            &payload.request.source_execution.session_id,
        )
        .await
    }

    // Unlike pending-only runtime tools, a delegation owner authorizes stopping
    // active discovery and a remote worker after its control receipt. The dispatch
    // gate protects the handoff ordering; the native incarnation fence protects
    // the local execution identity.
    async fn cancel_delegation_job(&self, job: &Job) -> StasisResult<()> {
        use stasis::domain::runtime::job::CancelOutcome;
        match stasis::prelude::RuntimeSdk::new(self.runtime.as_ref().clone())
            .cancel_if(
                &job.id,
                job.incarnation,
                &[JobState::Enqueued, JobState::Leased, JobState::Running],
            )
            .await?
        {
            CancelOutcome::Committed(_) | CancelOutcome::AlreadyCanceled => Ok(()),
            outcome => Err(port_failure(format!(
                "delegation cancellation rejected: {outcome:?}"
            ))),
        }
    }

    async fn cancel_owned(
        &self,
        work_id: &str,
        source_session_id: &SessionId,
    ) -> StasisResult<Value> {
        for listed in self.all_delegation_jobs().await? {
            let owns_request = match StoredDelegationPayload::parse(&listed)? {
                StoredDelegationPayload::Pending(pending) => {
                    pending.work_id == work_id
                        && pending.source_execution.session_id == *source_session_id
                }
                StoredDelegationPayload::Resolved(payload) => {
                    payload.work_id == work_id
                        && payload.request.source_execution.session_id == *source_session_id
                }
            };
            if !owns_request {
                continue;
            }
            let _dispatch = self.dispatch_gates.lock(&listed.id).await;
            // Discovery may have finished since the list was loaded. Inspect
            // the checkpoint under the same gate as the first remote dispatch.
            let Some(job) = self.runtime.get_job(&listed.id).await? else {
                continue;
            };
            let payload = match StoredDelegationPayload::parse(&job)? {
                StoredDelegationPayload::Resolved(payload) => payload,
                StoredDelegationPayload::Pending(pending) => {
                    if pending.work_id != work_id
                        || pending.source_execution.session_id != *source_session_id
                    {
                        continue;
                    }
                    let message = "queued spawn cancelled by host".to_owned();
                    let turn_id = pending
                        .grant
                        .turn_id
                        .as_deref()
                        .ok_or_else(|| port_failure("missing delegated turn ID"))?;
                    if self.waits.get(turn_id).await?.is_none() {
                        self.waits
                            .insert(pending.wait_record(&job, turn_id))
                            .await?;
                    }
                    if !self
                        .delivery
                        .deliver_spawn_failure(&pending, TurnWaitStatus::Cancelled, message.clone())
                        .await?
                    {
                        return Err(port_failure("origin session is unavailable"));
                    }
                    self.waits
                        .complete(
                            turn_id,
                            TurnWaitStatus::Cancelled,
                            None,
                            Some(message.clone()),
                            Utc::now(),
                        )
                        .await?;
                    self.cancel_delegation_job(&job).await?;
                    return Ok(
                        json!({"ok":true, "work_id":work_id, "status":"cancelled", "execution_placement":null}),
                    );
                }
            };
            if payload.work_id != work_id
                || payload.request.source_execution.session_id != *source_session_id
            {
                continue;
            }
            let control = self
                .control_remote_worker(
                    &payload,
                    DelegatedTaskControlAction::Cancel,
                    None,
                    format!("control-{}", uuid::Uuid::new_v4().simple()),
                )
                .await?;
            if control.status != DelegatedTaskStatus::Cancelled {
                return Err(StasisError::PortFailure(format!(
                    "delegated worker is already {} and cannot be cancelled",
                    delegated_status_name(control.status)
                )));
            }
            if !self.delivery.deliver_cancelled(&payload).await? {
                return Err(StasisError::PortFailure(
                    "delegation handoff receipt is not committed yet".to_string(),
                ));
            }
            if let Some(turn_id) = payload.request.grant.turn_id.as_deref() {
                let _ = self
                    .waits
                    .complete(
                        turn_id,
                        TurnWaitStatus::Cancelled,
                        None,
                        Some("delegated work cancelled by the host".to_string()),
                        Utc::now(),
                    )
                    .await?;
            }
            self.cancel_delegation_job(&job).await?;
            return Ok(json!({
                "ok": true,
                "work_id": work_id,
                "status": "cancelled",
                "execution_target": "bound_remote",
                "parent_runtime_id": payload.request.parent_runtime_id,
                "execution_placement": payload.request.execution_placement,
            }));
        }
        Err(StasisError::PortFailure(format!(
            "work_id not found in active session: {work_id}"
        )))
    }

    pub async fn steer(&self, work_id: &str, message: &str) -> StasisResult<Value> {
        self.send_worker_message(
            work_id,
            message,
            format!("control-{}", uuid::Uuid::new_v4().simple()),
        )
        .await
    }

    pub async fn send_worker_message(
        &self,
        work_id: &str,
        message: &str,
        control_id: String,
    ) -> StasisResult<Value> {
        let work_id = work_id.trim();
        let message = message.trim();
        if work_id.is_empty() {
            return Err(StasisError::PortFailure("work_id is required".to_string()));
        }
        if message.is_empty() {
            return Err(StasisError::PortFailure(
                "steer message is required".to_string(),
            ));
        }
        let execution = active_turn_execution_context().ok_or_else(|| {
            StasisError::PortFailure(
                "workshop steering requires an admitted daemon turn".to_string(),
            )
        })?;
        for job in self.all_delegation_jobs().await? {
            let payload = match StoredDelegationPayload::parse(&job)? {
                StoredDelegationPayload::Resolved(payload) => payload,
                StoredDelegationPayload::Pending(pending) => {
                    if pending.work_id == work_id
                        && pending.source_execution.session_id == *execution.session_id()
                    {
                        return Err(port_failure(
                            "worker request is still queued for discovery; cancel it to replace the assignment",
                        ));
                    }
                    continue;
                }
            };
            if payload.work_id != work_id
                || payload.request.source_execution.session_id != *execution.session_id()
            {
                continue;
            }
            let control = self
                .control_remote_worker(
                    &payload,
                    DelegatedTaskControlAction::Steer,
                    Some(message.to_string()),
                    control_id,
                )
                .await?;
            return Ok(json!({
                "ok": true,
                "work_id": work_id,
                "status": delegated_status_name(control.status),
                "queued_steers": control.queued_steers,
                "execution_target": "bound_remote",
                "destination_runtime_id": control.destination_runtime_id,
                "parent_runtime_id": payload.request.parent_runtime_id,
                "execution_placement": payload.request.execution_placement,
            }));
        }
        Err(StasisError::PortFailure(format!(
            "work_id not found in active session: {work_id}"
        )))
    }

    async fn control_remote_worker(
        &self,
        payload: &DelegationJobPayload,
        action: DelegatedTaskControlAction,
        message: Option<String>,
        control_id: String,
    ) -> StasisResult<crate::delegated_task::DelegatedTaskControlObservation> {
        let turn_id = payload
            .request
            .grant
            .turn_id
            .as_deref()
            .ok_or_else(|| port_failure("missing delegated turn ID"))?;
        let work_id = self
            .host
            .destination_work_id(&payload.target, turn_id)
            .await
            .map_err(port_failure)?;
        let request = DelegatedTaskControlRequest {
            schema_version: DELEGATED_TASK_SCHEMA_VERSION,
            control_id,
            action,
            work_id,
            source_execution: payload.request.source_execution.clone(),
            parent_runtime_id: payload.request.parent_runtime_id.clone(),
            correlation_id: payload.request.grant.correlation_id.clone(),
            message,
        };
        validate_task_control_request(&request)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        let observation = tokio::time::timeout(
            DELEGATION_TRANSPORT_ATTEMPT_TIMEOUT,
            self.host.control(&payload.target, request.clone()),
        )
        .await
        .map_err(|_| {
            port_failure("remote worker control timed out; inspect its status before retrying")
        })?
        .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        validate_task_control_observation(&request, &observation)
            .map_err(|error| StasisError::PortFailure(error.to_string()))?;
        Ok(observation)
    }

    async fn all_delegation_jobs(&self) -> StasisResult<Vec<Job>> {
        let mut jobs = Vec::new();
        for state in [
            JobState::Enqueued,
            JobState::Leased,
            JobState::Running,
            JobState::Succeeded,
            JobState::Failed,
            JobState::DeadLetter,
            JobState::Canceled,
        ] {
            jobs.extend(
                self.runtime
                    .list_jobs_by_state(state)
                    .await?
                    .into_iter()
                    .filter(|job| job.job_type == DELEGATION_JOB_TYPE),
            );
        }
        Ok(jobs)
    }

    fn start_driver(self: &Arc<Self>, job_id: String, turn_id: String) -> bool {
        {
            let mut active = self.active_drivers.lock().expect("delegation drivers");
            if !active.insert(job_id.clone()) {
                return false;
            }
        }
        let service = self.clone();
        tokio::spawn(async move {
            let worker_id = format!("delegation-driver-{turn_id}");
            loop {
                let terminal_wait = service
                    .waits
                    .get(&turn_id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|record| record.status != TurnWaitStatus::Pending);
                let terminal_job = service
                    .runtime
                    .get_job(&job_id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|job| {
                        matches!(
                            job.state,
                            JobState::Succeeded
                                | JobState::Failed
                                | JobState::DeadLetter
                                | JobState::Canceled
                        )
                    });
                if terminal_wait || terminal_job {
                    break;
                }
                if let Err(error) = process_once(service.runtime.as_ref(), &worker_id).await {
                    tracing::warn!(%job_id, %error, "delegation driver pass failed");
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            service
                .active_drivers
                .lock()
                .expect("delegation drivers")
                .remove(&job_id);
        });
        true
    }
}

fn wait_status_name(status: TurnWaitStatus) -> &'static str {
    match status {
        TurnWaitStatus::Pending => "pending",
        TurnWaitStatus::Completed => "completed",
        TurnWaitStatus::Failed => "failed",
        TurnWaitStatus::Cancelled => "cancelled",
        TurnWaitStatus::TimedOut => "timed_out",
    }
}

fn job_status_name(status: &JobState) -> &'static str {
    match status {
        JobState::Enqueued => "pending",
        JobState::Leased | JobState::Running => "running",
        JobState::Succeeded => "completed",
        JobState::Failed | JobState::DeadLetter => "failed",
        JobState::Canceled => "cancelled",
    }
}

fn delegated_status_name(status: DelegatedTaskStatus) -> &'static str {
    match status {
        DelegatedTaskStatus::Pending => "pending",
        DelegatedTaskStatus::Running => "running",
        DelegatedTaskStatus::Completed => "completed",
        DelegatedTaskStatus::Failed => "failed",
        DelegatedTaskStatus::Cancelled => "cancelled",
    }
}

pub fn install_delegation_runtime(
    runtime: Arc<RuntimeComposition>,
    authority_id: AuthorityId,
    session_store: Arc<dyn SessionStore>,
    host: Arc<dyn DelegatedTaskTransport>,
) -> Result<Arc<DelegationService>> {
    install_delegation_runtime_with_memory(runtime, authority_id, session_store, host, None)
}

pub fn install_delegation_runtime_with_memory(
    runtime: Arc<RuntimeComposition>,
    authority_id: AuthorityId,
    session_store: Arc<dyn SessionStore>,
    host: Arc<dyn DelegatedTaskTransport>,
    memory_reader: Option<
        Arc<dyn stasis::ports::outbound::memory::memory_context_reader::MemoryContextReader>,
    >,
) -> Result<Arc<DelegationService>> {
    let waits: Arc<dyn TurnWaitStore> = Arc::new(RuntimeDelegationWaitStore::new(runtime.as_ref()));
    let delivery = Arc::new(DelegationResultDelivery::new(session_store.clone()));
    let raw_ingress: Arc<dyn AgentEventIngress> = Arc::new(InMemoryAgentEventIngress::new());
    let ingress: Arc<dyn AgentEventIngress> = Arc::new(WaitCorrelatingAgentEventIngress::new(
        raw_ingress,
        waits.clone(),
    ));
    let endpoints = RuntimeFactory::resolve_delivery_endpoint_store(runtime.as_ref(), None);
    let dispatch_gates = Arc::new(DelegationDispatchGates::default());
    let handler = DelegationJobHandler {
        host: host.clone(),
        ingress,
        waits: waits.clone(),
        delivery: delivery.clone(),
        jobs: delegation_job_store(runtime.as_ref()),
        dispatch_gates: dispatch_gates.clone(),
    };
    match runtime.as_ref() {
        #[cfg(feature = "full-daemon")]
        RuntimeComposition::Sqlite(_) => {
            anyhow::bail!("Medousa does not support the Stasis SQLite backend")
        }
        RuntimeComposition::InMemory(inner) => inner.register_daemon_handler(handler)?,
        RuntimeComposition::Surreal(inner) => inner.register_daemon_handler(handler)?,
    }
    Ok(Arc::new(DelegationService {
        runtime,
        authority_id,
        session_store,
        memory_reader,
        context_execution: Arc::new(medousa_forge::execution::ForgeExecutionService::new()),
        endpoints,
        waits,
        delivery,
        host,
        active_drivers: Mutex::new(HashSet::new()),
        dispatch_gates,
    }))
}

#[cfg(test)]
pub(crate) fn contract_fixture_delegation_service(
    runtime: Arc<RuntimeComposition>,
) -> Arc<DelegationService> {
    struct NoEffectPeerTransport;

    #[async_trait::async_trait]
    impl DelegatedTaskTransport for NoEffectPeerTransport {
        async fn submit_or_observe(
            &self,
            _target: &crate::delegation::DelegationTarget,
            _request: DelegatedTaskRequest,
        ) -> Result<DelegatedTaskObservation, DelegatedTaskError> {
            Err(DelegatedTaskError::transport(
                "contract fixture does not execute remote work",
            ))
        }
    }

    let session_store = crate::session_store::get_session_store();
    let waits: Arc<dyn TurnWaitStore> = Arc::new(RuntimeDelegationWaitStore::new(runtime.as_ref()));
    let delivery = Arc::new(DelegationResultDelivery::new(session_store.clone()));
    let endpoints = RuntimeFactory::resolve_delivery_endpoint_store(runtime.as_ref(), None);
    Arc::new(DelegationService {
        runtime,
        authority_id: AuthorityId::parse(format!("auth_{}", "f".repeat(64)))
            .expect("static contract fixture authority"),
        session_store,
        memory_reader: None,
        context_execution: Arc::new(medousa_forge::execution::ForgeExecutionService::new()),
        endpoints,
        waits,
        delivery,
        host: Arc::new(NoEffectPeerTransport),
        active_drivers: Mutex::new(HashSet::new()),
        dispatch_gates: Arc::new(DelegationDispatchGates::default()),
    })
}

#[cfg(test)]
mod async_spawn_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop_contract::{ExecutionResolutionReason, ExecutionTargetSelection};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use medousa_types::session::{
        ContextManifest, ContextManifestId, ConversationRangeSelection, ConversationTurn,
        DerivationId, ExecutionId, ExecutionRef, ResolvedConversationRange, SessionDerivation,
        SessionHistorySummary, SessionId, SessionRef, TranscriptEntry, TranscriptEntryId,
        TranscriptEntryRef,
    };
    use stasis::application::runtime::in_memory_runtime::InMemoryRuntime;

    use crate::delegated_task::{
        DELEGATED_TASK_SCHEMA_VERSION, DelegatedContextEntry, DelegatedContextGrant,
        DelegatedTaskAdmission, DelegatedTaskError, DelegatedTaskResult, DelegatedTaskStatus,
    };
    use crate::session_store::{
        CommitDurability, CommitReceipt, DerivationCommitOutcome, DerivationCommitRequest,
        DerivationLookup, StoreError, TranscriptSearchMatch, transcript_content_digest,
    };

    #[derive(Default)]
    pub(super) struct MemorySessionStore {
        entries: Mutex<std::collections::HashMap<SessionId, Vec<TranscriptEntry>>>,
    }

    impl MemorySessionStore {
        pub(super) fn seed_parent_receipt(&self, request: &DelegatedTaskRequest) {
            let turn = ConversationTurn::plain(
                "assistant",
                "Working on it.".to_string(),
                Utc::now(),
                Vec::new(),
                Some("worker_handoff".to_string()),
            );
            self.entries.lock().expect("memory transcripts").insert(
                request.source_execution.session_id.clone(),
                vec![TranscriptEntry {
                    entry_id: TranscriptEntryId::parse("ent_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                        .expect("entry id"),
                    entry_seq: 1,
                    caused_by: Some(request.source_execution.clone()),
                    source: None,
                    content_digest: transcript_content_digest(&turn).expect("digest"),
                    turn,
                }],
            );
        }
    }

    #[async_trait::async_trait]
    impl SessionStore for MemorySessionStore {
        fn load_transcript_entries(&self, session_id: &SessionId) -> Vec<TranscriptEntry> {
            self.entries
                .lock()
                .expect("memory transcripts")
                .get(session_id)
                .cloned()
                .unwrap_or_default()
        }

        async fn append_transcript_batch(
            &self,
            session_id: &SessionId,
            appends: &[TranscriptAppend],
        ) -> Result<CommitReceipt, StoreError> {
            let mut stores = self.entries.lock().expect("memory transcripts");
            let entries = stores.entry(session_id.clone()).or_default();
            for append in appends {
                let entry_id = append.existing_entry_id.clone().unwrap_or_else(|| {
                    TranscriptEntryId::parse(format!("ent_{:032x}", entries.len() + 1))
                        .expect("generated test entry id")
                });
                if entries.iter().any(|entry| entry.entry_id == entry_id) {
                    continue;
                }
                entries.push(TranscriptEntry {
                    entry_id,
                    entry_seq: entries.len() as u64 + 1,
                    caused_by: append.caused_by.clone(),
                    source: append.source.clone(),
                    content_digest: transcript_content_digest(&append.turn)?,
                    turn: append.turn.clone(),
                });
            }
            Ok(CommitReceipt {
                turns: appends.len(),
                bytes: 0,
                durability: CommitDurability::FilesystemWrite,
            })
        }

        async fn materialize_derivation(
            &self,
            _request: &DerivationCommitRequest,
        ) -> Result<DerivationCommitOutcome, StoreError> {
            Err(StoreError::Backend("unused in test".to_string()))
        }

        fn load_derivation(
            &self,
            _target_session_id: &SessionId,
        ) -> Result<Option<DerivationLookup>, StoreError> {
            Ok(None)
        }

        fn delete_session(&self, session_id: &SessionId) -> Result<(), String> {
            self.entries
                .lock()
                .expect("memory transcripts")
                .remove(session_id);
            Ok(())
        }

        fn list_history_sessions(&self, _limit: usize) -> Vec<SessionHistorySummary> {
            Vec::new()
        }

        fn search_transcripts(
            &self,
            _session_ids: &[String],
            _query: &str,
            _limit: usize,
        ) -> Result<Vec<TranscriptSearchMatch>, StoreError> {
            Ok(Vec::new())
        }

        fn build_backfill_summaries(&self, _limit: usize) -> Vec<SessionHistorySummary> {
            Vec::new()
        }

        fn has_persisted_sessions(&self) -> bool {
            !self.entries.lock().expect("memory transcripts").is_empty()
        }
    }

    pub(super) fn request_for(job_id: &str, turn_id: &str) -> DelegatedTaskRequest {
        let source_authority =
            AuthorityId::parse(format!("auth_{}", "a".repeat(64))).expect("source authority");
        let source_session = SessionId::parse("ses_source").expect("source session");
        let source = SessionRef {
            authority_id: source_authority.clone(),
            session_id: source_session.clone(),
        };
        let turn = ConversationTurn {
            role: "user".to_string(),
            content: "bounded context".to_string(),
            timestamp: Utc::now(),
            tool_names: Vec::new(),
            answer_state: None,
            parts: None,
            slice_summary: None,
            speaker_profile_id: None,
            reactions: Vec::new(),
        };
        let entry = DelegatedContextEntry {
            source: TranscriptEntryRef {
                session: source.clone(),
                entry_id: TranscriptEntryId::parse("ent_0123456789abcdef0123456789abcdef")
                    .expect("entry id"),
                entry_seq: 1,
            },
            caused_by: None,
            content_digest: transcript_content_digest(&turn).expect("content digest"),
            turn,
        };
        let mut digest = Sha256::new();
        digest.update(b"medousa/conversation-range/v1\0");
        digest.update(source.authority_id.as_str().as_bytes());
        digest.update(source.session_id.as_str().as_bytes());
        digest.update(entry.source.entry_seq.to_be_bytes());
        digest.update(entry.source.entry_id.as_str().as_bytes());
        digest.update(entry.content_digest.as_bytes());
        let context = DelegatedContextGrant {
            manifest: ContextManifest {
                manifest_id: ContextManifestId::parse("ctx_0123456789abcdef0123456789abcdef")
                    .expect("manifest id"),
                sources: vec![ResolvedConversationRange {
                    selection: ConversationRangeSelection {
                        session: source.clone(),
                        after_entry_seq: None,
                        through_entry_seq: 1,
                    },
                    selection_digest: format!("sha256:{:x}", digest.finalize()),
                }],
                created_by: "daemon:test".to_string(),
                created_at: Utc::now(),
            },
            entries: vec![entry],
        };
        DelegatedTaskRequest {
            schema_version: DELEGATED_TASK_SCHEMA_VERSION,
            grant: AgentEnvelope {
                schema_version: AGENT_ENVELOPE_SCHEMA_VERSION_V1,
                kind: AgentEnvelopeKind::TurnGranted,
                envelope_id: format!("grant-{turn_id}"),
                session_id: source_session.to_string(),
                thread_id: Some("thread-1".to_string()),
                turn_id: Some(turn_id.to_string()),
                job_id: Some(job_id.to_string()),
                correlation_id: "corr-1".to_string(),
                causation_id: "source-exec-1".to_string(),
                participant_id: Some("paired-medousa-daemon".to_string()),
                occurred_at: Utc::now(),
                payload: json!({ "user_prompt": "do the heavy work" }),
            },
            source_execution: ExecutionRef {
                authority_id: source_authority,
                session_id: source_session,
                execution_id: ExecutionId::parse("source-exec-1").expect("source execution"),
            },
            parent_runtime_id: "runtime-source".to_string(),
            execution_placement: ExecutionPlacementResolution::resolved(
                ExecutionTargetSelection::Exact {
                    runtime_id: "remote-daemon".to_string(),
                },
                "remote-daemon",
                ExecutionResolutionReason::ExactTarget,
            ),
            worker: None,
            context,
        }
    }

    pub(super) fn terminal_observation(request: &DelegatedTaskRequest) -> DelegatedTaskObservation {
        let authority =
            AuthorityId::parse(format!("auth_{}", "b".repeat(64))).expect("remote authority");
        let session_id = SessionId::parse("ses_remote").expect("remote session");
        let execution = ExecutionRef {
            authority_id: authority.clone(),
            session_id: session_id.clone(),
            execution_id: ExecutionId::parse("work-remote").expect("remote execution"),
        };
        let derivation = SessionDerivation {
            derivation_id: DerivationId::parse(format!("drv_{}", "b".repeat(32)))
                .expect("derivation id"),
            target_session: SessionRef {
                authority_id: authority,
                session_id,
            },
            manifest: request.context.manifest.clone(),
            intent: "mesh.task.request".to_string(),
            caused_by: Some(request.source_execution.clone()),
            created_by: "peer:source".to_string(),
            created_at: Utc::now(),
        };
        let result = DelegatedTaskResult {
            schema_version: DELEGATED_TASK_SCHEMA_VERSION,
            terminal: AgentEnvelope {
                schema_version: AGENT_ENVELOPE_SCHEMA_VERSION_V1,
                kind: AgentEnvelopeKind::TurnCompleted,
                envelope_id: "result-work-remote".to_string(),
                session_id: request.grant.session_id.clone(),
                thread_id: request.grant.thread_id.clone(),
                turn_id: request.grant.turn_id.clone(),
                job_id: request.grant.job_id.clone(),
                correlation_id: request.grant.correlation_id.clone(),
                causation_id: request.grant.envelope_id.clone(),
                participant_id: Some("remote-daemon".to_string()),
                occurred_at: Utc::now(),
                payload: json!({
                    "text": "done",
                    "execution": execution,
                    "derivation": derivation,
                }),
            },
            execution: execution.clone(),
            parent_runtime_id: request.parent_runtime_id.clone(),
            execution_placement: request.execution_placement.clone(),
            task_execution_grant: None,
            worker_spec_digest: None,
            worker_route: None,
            derivation: derivation.clone(),
            activity_summary: None,
        };
        DelegatedTaskObservation {
            schema_version: DELEGATED_TASK_SCHEMA_VERSION,
            work_id: execution.execution_id.to_string(),
            admission: DelegatedTaskAdmission::Existing,
            status: DelegatedTaskStatus::Completed,
            execution,
            parent_runtime_id: request.parent_runtime_id.clone(),
            execution_placement: request.execution_placement.clone(),
            task_execution_grant: None,
            worker_spec_digest: None,
            worker_route: None,
            derivation,
            result: Some(result),
        }
    }

    #[tokio::test]
    async fn delegated_result_can_arrive_before_sender_finishes_and_commits_once() {
        let request = request_for("delegation-job-delivery", "delegation-turn-delivery");
        let observation = terminal_observation(&request);
        let result = observation.result.as_ref().expect("terminal result");
        let store = Arc::new(MemorySessionStore::default());
        let delivery = DelegationResultDelivery::new(store.clone());
        let mut payload = DelegationJobPayload {
            work_id: "work-delegation-delivery".to_string(),
            target: DelegationTarget {
                route_ref: "workshop-1".to_string(),
                peer_device_id: "remote-daemon".to_string(),
                label: None,
            },
            request: request.clone(),
            operator_profile_id: None,
            callback_profile_id: None,
            operator_request_id: None,
            operator_request_fingerprint: None,
            intent: "research".to_string(),
            user_ack: "Working on it.".to_string(),
            deadline_at: None,
            lifetime_policy_version: 1,
            poll_interval_seconds: 1,
        };

        let legacy = serde_json::to_value(&payload).unwrap();
        assert!(legacy.get("callbackProfileId").is_none());
        let legacy: DelegationJobPayload = serde_json::from_value(legacy).unwrap();
        assert!(legacy.callback_profile_id.is_none());
        payload.callback_profile_id = Some("user:source".into());
        let restored: DelegationJobPayload =
            serde_json::from_value(serde_json::to_value(&payload).unwrap()).unwrap();
        assert_eq!(
            restored.return_route().callback_profile_id,
            Some("user:source")
        );
        payload.callback_profile_id = None;

        assert!(delivery.deliver_terminal(&payload, result).await.unwrap());
        assert!(delivery.deliver_terminal(&payload, result).await.unwrap());

        let entries = store.load_transcript_entries(&request.source_execution.session_id);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].turn.content, "done");
        assert_eq!(entries[0].caused_by, Some(result.execution.clone()));

        // Simulate a pre-callback commit from an earlier process. Retrying must
        // enqueue from the committed entry even though no new append is needed.
        let queue = Arc::new(RecordingCallbackQueue::default());
        *delivery.callback_queue.write().unwrap() = Some(queue.clone());
        payload.callback_profile_id = Some("user:source".into());
        queue.fail.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(delivery.deliver_terminal(&payload, result).await.is_err());
        assert_eq!(
            store
                .load_transcript_entries(&request.source_execution.session_id)
                .len(),
            1
        );
        queue.fail.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(delivery.deliver_terminal(&payload, result).await.unwrap());
        let queued = queue.delivered.lock().unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(
            queued[0],
            (
                "user:source".to_string(),
                request.source_execution.session_id.to_string(),
                entries[0].entry_id.to_string(),
                entries[0].turn.content.clone(),
            )
        );
    }

    #[derive(Default)]
    pub(super) struct RecordingCallbackQueue {
        fail: std::sync::atomic::AtomicBool,
        pub(super) delivered: Mutex<Vec<(String, String, String, String)>>,
    }

    #[async_trait::async_trait]
    impl DelegationCallbackQueue for RecordingCallbackQueue {
        async fn enqueue(
            &self,
            profile_id: &str,
            source: &medousa_types::session::ExecutionRef,
            entry_id: &TranscriptEntryId,
            text: &str,
        ) -> StasisResult<()> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(port_failure("callback store temporarily unavailable"));
            }
            self.delivered.lock().unwrap().push((
                profile_id.into(),
                source.session_id.to_string(),
                entry_id.to_string(),
                text.into(),
            ));
            Ok(())
        }
    }

    struct RecoveringTransport {
        calls: AtomicUsize,
    }

    struct AcceptingDelivery;

    #[async_trait::async_trait]
    impl DelegationTerminalDelivery for AcceptingDelivery {
        async fn deliver_spawn_failure(
            &self,
            _pending: &PendingDelegationSpawn,
            _status: TurnWaitStatus,
            _message: String,
        ) -> StasisResult<bool> {
            Ok(true)
        }

        async fn deliver_terminal(
            &self,
            _payload: &DelegationJobPayload,
            _result: &DelegatedTaskResult,
        ) -> StasisResult<bool> {
            Ok(true)
        }

        async fn deliver_local_terminal(
            &self,
            _payload: &DelegationJobPayload,
            _status: TurnWaitStatus,
            _message: String,
        ) -> StasisResult<bool> {
            Ok(true)
        }
    }

    #[async_trait::async_trait]
    impl DelegatedTaskTransport for RecoveringTransport {
        async fn submit_or_observe(
            &self,
            _target: &DelegationTarget,
            request: DelegatedTaskRequest,
        ) -> Result<DelegatedTaskObservation, DelegatedTaskError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(DelegatedTaskError::transport("phone suspended"));
            }
            Ok(terminal_observation(&request))
        }
    }

    pub(super) fn delegation_handler(
        runtime: &RuntimeComposition,
        host: Arc<dyn DelegatedTaskTransport>,
    ) -> (DelegationJobHandler, Arc<dyn TurnWaitStore>) {
        let waits: Arc<dyn TurnWaitStore> = Arc::new(RuntimeDelegationWaitStore::new(runtime));
        let ingress: Arc<dyn AgentEventIngress> = Arc::new(WaitCorrelatingAgentEventIngress::new(
            Arc::new(InMemoryAgentEventIngress::new()),
            waits.clone(),
        ));
        (
            DelegationJobHandler {
                host,
                ingress,
                waits: waits.clone(),
                delivery: Arc::new(AcceptingDelivery),
                jobs: delegation_job_store(runtime),
                dispatch_gates: Arc::new(DelegationDispatchGates::default()),
            },
            waits,
        )
    }

    struct UnavailableOperatorTransport;

    #[async_trait::async_trait]
    impl DelegatedTaskTransport for UnavailableOperatorTransport {
        async fn submit_or_observe(
            &self,
            _target: &DelegationTarget,
            _request: DelegatedTaskRequest,
        ) -> Result<DelegatedTaskObservation, DelegatedTaskError> {
            Err(DelegatedTaskError::transport("destination offline"))
        }
    }

    #[tokio::test]
    async fn operator_request_id_replays_one_durable_job_after_response_loss() {
        use medousa_types::bot::{ExternalAgentExecutor, ExternalAgentSessionContract};
        use medousa_types::coordination::ExternalPeerRuntime;
        let runtime = Arc::new(RuntimeComposition::InMemory(InMemoryRuntime::new()));
        let authority = AuthorityId::parse(format!("auth_{}", "c".repeat(64))).unwrap();
        let store = Arc::new(MemorySessionStore::default());
        let service = install_delegation_runtime(
            runtime.clone(),
            authority,
            store.clone(),
            Arc::new(UnavailableOperatorTransport),
        )
        .unwrap();
        let bot = BotProfile {
            schema_version: medousa_types::bot::BOT_PROFILE_SCHEMA_VERSION,
            bot_id: medousa_types::BotId::parse(format!("bot_{}", "a".repeat(32))).unwrap(),
            owner_profile_id: "user:alice".into(),
            display_name: "codex-mini".into(),
            role_description: Some("Fix Rust tests".into()),
            avatar_ref: None,
            primary_manuscript_id: "default".into(),
            additional_manuscript_ids: Vec::new(),
            memory_scope_id: format!("bot_{}", "a".repeat(32)),
            default_mode: None,
            primary_session_id: None,
            world_binding: None,
            external_agent: Some(ExternalAgentExecutor {
                runtime: ExternalPeerRuntime::Codex,
                home_workshop_id: "mini-workshop".into(),
                forge_work_id: "work_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                forge_repo_id: "repo_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                session_contract: ExternalAgentSessionContract::FreshPerJob,
                allowed_tools: Vec::new(),
                allowed_capabilities: Vec::new(),
            }),
            archived: false,
            revision: 1,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let target = DelegationTarget {
            route_ref: "paired-mini".into(),
            peer_device_id: "mini-workshop".into(),
            label: Some("Mac Mini".into()),
        };
        let first = service
            .submit_operator_bot(
                "user:alice",
                "incident-42",
                "fingerprint-a",
                "fix this test",
                &bot,
                target.clone(),
                "prox-workshop",
                None,
            )
            .await
            .unwrap();
        let retry = service
            .submit_operator_bot(
                "user:alice",
                "incident-42",
                "fingerprint-a",
                "fix this test",
                &bot,
                target.clone(),
                "prox-workshop",
                None,
            )
            .await
            .unwrap();
        assert_eq!(first.job_id, retry.job_id);
        assert_eq!(retry.status, "existing");
        assert!(
            service
                .submit_operator_bot(
                    "user:alice",
                    "incident-42",
                    "fingerprint-b",
                    "different task",
                    &bot,
                    target,
                    "prox-workshop",
                    None,
                )
                .await
                .is_err()
        );
        assert!(
            service
                .operator_bot_status("user:bob", &first.job_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            service
                .operator_bot_status("user:alice", &first.job_id)
                .await
                .unwrap()
                .is_some()
        );
        let chat_session = SessionId::parse("ses_bot_conversation").unwrap();
        for (request_id, agent_runtime) in [
            ("chat-cursor", ExternalPeerRuntime::Cursor),
            ("chat-hermes", ExternalPeerRuntime::Hermes),
        ] {
            let mut runtime_bot = bot.clone();
            runtime_bot.external_agent.as_mut().unwrap().runtime = agent_runtime;
            let chat_ticket = service
                .submit_operator_bot(
                    "user:alice",
                    request_id,
                    request_id,
                    "continue our work",
                    &runtime_bot,
                    DelegationTarget {
                        route_ref: "paired-mini".into(),
                        peer_device_id: "mini-workshop".into(),
                        label: None,
                    },
                    "prox-workshop",
                    Some(chat_session.as_str()),
                )
                .await
                .unwrap();
            let retry = service
                .submit_operator_bot(
                    "user:alice",
                    request_id,
                    request_id,
                    "continue our work",
                    &runtime_bot,
                    DelegationTarget {
                        route_ref: "paired-mini".into(),
                        peer_device_id: "mini-workshop".into(),
                        label: None,
                    },
                    "prox-workshop",
                    Some(chat_session.as_str()),
                )
                .await
                .unwrap();
            assert_eq!(chat_ticket.job_id, retry.job_id);
            let job = runtime.get_job(&chat_ticket.job_id).await.unwrap().unwrap();
            let StoredDelegationPayload::Resolved(payload) =
                StoredDelegationPayload::parse(&job).unwrap()
            else {
                panic!("resolved Bot job")
            };
            assert!(
                payload
                    .request
                    .worker
                    .as_ref()
                    .unwrap()
                    .parent
                    .bot
                    .as_ref()
                    .unwrap()
                    .prompt_appendix
                    .contains("display_name=codex-mini")
            );
            assert!(
                payload
                    .request
                    .context
                    .entries
                    .iter()
                    .any(|entry| entry.turn.content == "continue our work")
            );
        }
        let transcript = store.load_transcript_entries(&chat_session);
        assert_eq!(
            transcript
                .iter()
                .filter(|entry| entry.turn.role == "user")
                .count(),
            2
        );
        let mut local_bot = bot.clone();
        local_bot.external_agent.as_mut().unwrap().home_workshop_id = "prox-workshop".into();
        let local = service
            .submit_operator_bot(
                "user:alice",
                "local-43",
                "fingerprint-local",
                "fix this locally",
                &local_bot,
                DelegationTarget {
                    route_ref: "local".into(),
                    peer_device_id: "prox-workshop".into(),
                    label: Some("This workshop".into()),
                },
                "prox-workshop",
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            local.execution_placement.resolved_runtime_id,
            "prox-workshop"
        );
        let stored = runtime.get_job(&local.job_id).await.unwrap().unwrap();
        let StoredDelegationPayload::Resolved(payload) =
            StoredDelegationPayload::parse(&stored).unwrap()
        else {
            panic!("operator payload must be resolved")
        };
        assert_eq!(payload.target.route_ref, "local");
    }

    #[tokio::test]
    async fn explicit_delegation_survives_cleared_default_and_transport_interruption() {
        let runtime = RuntimeComposition::InMemory(InMemoryRuntime::new());
        let endpoints = RuntimeFactory::resolve_delivery_endpoint_store(&runtime, None);
        let target = DelegationTarget {
            route_ref: "workshop-1".to_string(),
            peer_device_id: "remote-daemon".to_string(),
            label: None,
        };
        endpoints
            .upsert(NewDeliveryEndpoint {
                endpoint_id: DELEGATION_ENDPOINT_ID.to_string(),
                name: "test delegation".to_string(),
                protocol: DeliveryProtocol::HttpWebhook,
                target: "medousa-peer://remote-daemon".to_string(),
                metadata: Some(serde_json::to_string(&target).expect("target json")),
                created_at: Utc::now(),
            })
            .await
            .expect("bind delegation target");
        endpoints
            .set_enabled(DELEGATION_ENDPOINT_ID, false)
            .await
            .expect("clear ingress default without stranding explicit work");
        let request = request_for("delegation-job-recovery", "delegation-turn-recovery");
        let payload = DelegationJobPayload {
            work_id: "work-delegation-recovery".to_string(),
            target,
            intent: "research".to_string(),
            user_ack: "Working on it.".to_string(),
            deadline_at: None,
            lifetime_policy_version: 1,
            poll_interval_seconds: 1,
            request,
            operator_profile_id: None,
            callback_profile_id: None,
            operator_request_id: None,
            operator_request_fingerprint: None,
        };
        let job = NewJob {
            id: "delegation-job-recovery".to_string(),
            queue: "default".to_string(),
            job_type: DELEGATION_JOB_TYPE.to_string(),
            payload_ref: serde_json::to_string(&payload).expect("payload json"),
            priority: 100,
            max_attempts: 3,
            idempotency_key: "delegation:recovery".to_string(),
            correlation_id: "corr-1".to_string(),
            causation_id: "source-exec-1".to_string(),
            trace_id: "corr-1".to_string(),
            input_provenance: None,
            placement: stasis::domain::runtime::placement::PlacementConstraints::unrestricted(),
            scheduled_at: Utc::now(),
            backoff_policy: BackoffPolicy::default(),
        }
        .into_job();
        let transport = Arc::new(RecoveringTransport {
            calls: AtomicUsize::new(0),
        });

        let (first_handler, first_waits) = delegation_handler(&runtime, transport.clone());
        assert!(matches!(
            first_handler.execute(&job).await.expect("first pass"),
            JobExecutionOutcome::Deferred { .. }
        ));
        assert_eq!(
            first_waits
                .get("delegation-turn-recovery")
                .await
                .expect("read wait")
                .expect("durable wait")
                .status,
            TurnWaitStatus::Pending
        );

        let (rebuilt_handler, rebuilt_waits) = delegation_handler(&runtime, transport.clone());
        assert!(matches!(
            rebuilt_handler.execute(&job).await.expect("resumed pass"),
            JobExecutionOutcome::Success { .. }
        ));
        let completed = rebuilt_waits
            .get("delegation-turn-recovery")
            .await
            .expect("read completed wait")
            .expect("completed wait");
        assert_eq!(completed.status, TurnWaitStatus::Completed);
        assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn delegation_wait_reuses_the_runtime_durable_store() {
        let runtime = RuntimeComposition::InMemory(InMemoryRuntime::new());
        let now = Utc::now();
        let pending = TurnWaitRecord {
            turn_id: "delegation-turn-ticket-1".to_string(),
            job_id: "delegation-job-ticket-1".to_string(),
            session_id: "session-1".to_string(),
            correlation_id: "correlation-1".to_string(),
            participant_id: "paired-medousa-daemon".to_string(),
            status: TurnWaitStatus::Pending,
            deadline_at: now + chrono::Duration::seconds(30),
            created_at: now,
            updated_at: now,
            result_payload: None,
            error_message: None,
        };

        RuntimeDelegationWaitStore::new(&runtime)
            .insert(pending)
            .await
            .expect("insert durable delegation wait");

        let rebuilt = RuntimeDelegationWaitStore::new(&runtime);
        assert_eq!(
            rebuilt
                .get_by_job_id("delegation-job-ticket-1")
                .await
                .expect("read delegation wait")
                .expect("delegation wait")
                .status,
            TurnWaitStatus::Pending
        );

        rebuilt
            .complete(
                "delegation-turn-ticket-1",
                TurnWaitStatus::Completed,
                Some(json!({ "answer": "done" })),
                None,
                Utc::now(),
            )
            .await
            .expect("complete delegation wait");
        let completed = rebuilt
            .get("delegation-turn-ticket-1")
            .await
            .expect("read completed wait")
            .expect("completed wait");
        assert_eq!(completed.status, TurnWaitStatus::Completed);
        assert_eq!(completed.result_payload, Some(json!({ "answer": "done" })));

        let durable = match &runtime {
            RuntimeComposition::InMemory(runtime) => runtime
                .wait_store
                .get_wait("delegation-turn-ticket-1")
                .await
                .expect("read canonical durable wait")
                .expect("canonical durable wait"),
            _ => unreachable!(),
        };
        assert_eq!(durable.status, DurableWaitStatus::Signaled);
    }
}
