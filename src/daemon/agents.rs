//! Daemon `/v1/agents` — hot-swappable external agent runtimes (ACP via SDK).

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use chrono::Utc;
use medousa_acp_client::{
    AcpClient, AcpEvent, AgentRuntimeKind, ExternalAcpClient, RuntimeAuthStatus,
    external_runtime_config, runtime_auth_probe, runtime_availability,
};
use medousa_forge::model::WorkId;
use medousa_types::{
    AgentModeId, AgentPermissionRequestListQuery, AgentPermissionRequestListResponse,
    AgentPermissionResolveRequest, AgentPermissionResolveResponse, AgentRuntimeInfo,
    AgentRuntimeListResponse, AgentSecretDenyRequest, AgentSecretFulfillRequest,
    AgentSecretRequestListQuery, AgentSecretRequestListResponse, AgentSecretResolveResponse,
    AgentSessionConfigOption, AgentSessionPromptRequest, AgentSessionPromptResponse,
    CancelAgentSessionResponse, CodeIntentContext, CreateAgentSessionRequest,
    CreateAgentSessionResponse, InteractiveTurnStreamEvent, SetAgentSessionConfigOptionRequest,
    SetAgentSessionConfigOptionResponse,
};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::agent_permission_request::{
    CreateAgentPermissionRequest, PermissionResolution, agent_permission_request_store,
};
use crate::agent_secret_request::agent_secret_request_store;
use crate::daemon::acp_forge_adapter;
use crate::daemon::ingest::stream_events_from_registry;
use crate::daemon::route_policy::{
    BrowserPolicy, DeclaredRouter, RateLimitClass, RouteGroup, RoutePolicy,
};
use crate::daemon::state::AppState;
use crate::daemon::turn_stream_registry::{TurnStreamEntry, TurnStreamRegistryPortAdapter};
use crate::runtime::agent_platform::{AcpTerminalKind, publish_acp_terminal};
use crate::semantic_values::{RequiredContent, TrimmedText};
use medousa_engine::TurnStreamRegistryPort;
use serde_json::json;

type AgentTerminalObservation = (medousa_types::coordination::PeerAssignmentOutcome, String);

#[derive(Clone)]
struct LiveAgentSession {
    agent_session_id: String,
    session_id: String,
    runtime: String,
    acp_session_id: medousa_acp_client::AcpSessionId,
    /// ACP wire `sessionId` (from session/new or session/resume) — stashed on
    /// interrupt as `ResumeSupported`. Distinct from the Medousa handle above.
    acp_wire_session_id: Option<String>,
    capabilities: medousa_types::AgentRuntimeCapabilities,
    peer_owned: bool,
    launch_catalog: Arc<serde_json::Value>,
    cwd: String,
    cancelled: Arc<Mutex<bool>>,
    /// Forge undertaking this session is bound to (governed cwd + leases).
    forge_work_id: Option<WorkId>,
    forge_lease: Option<medousa_forge::model::ExecutionLease>,
    /// Shared across the registry and the running prompt-pump clone so an
    /// explicitly authorized owner can adopt already-running custody.
    peer_receipt: Arc<Mutex<Option<super::coordination::PeerReceiptSink>>>,
    delegated_work_id: Arc<Mutex<Option<String>>>,
    /// Retain one terminal observation so adoption racing completion can
    /// publish the exact result instead of losing it or restarting work.
    peer_terminal: Arc<Mutex<Option<AgentTerminalObservation>>>,
    peer_prompt_started: Arc<std::sync::atomic::AtomicBool>,
    prompt_in_flight: Arc<std::sync::atomic::AtomicBool>,
}

/// Reserve before publishing or persisting a turn. A second client/window
/// cannot fail an already-running provider prompt through the pump error path.
#[derive(Debug)]
struct PromptReservation(Arc<std::sync::atomic::AtomicBool>);

impl PromptReservation {
    fn acquire(flag: &Arc<std::sync::atomic::AtomicBool>) -> Result<Self, (StatusCode, String)> {
        flag.compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .map_err(|_| {
            (
                StatusCode::CONFLICT,
                "agent already has an active prompt".to_string(),
            )
        })?;
        Ok(Self(flag.clone()))
    }
}

impl Drop for PromptReservation {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

async fn reserve_agent_prompt(
    live: &LiveAgentSession,
) -> Result<PromptReservation, (StatusCode, String)> {
    let reservation = PromptReservation::acquire(&live.prompt_in_flight)?;
    // Cancellation removes registry custody before stopping the provider. A
    // request that already cloned the session must not clear its terminal.
    let cancelled = live.cancelled.lock().await;
    if *cancelled {
        return Err((StatusCode::CONFLICT, "agent session cancelled".into()));
    }
    // Admission and custody attachment use the same lock order. Adoption
    // either retains the preceding result or observes this newly admitted
    // prompt; it cannot attach between the custody check and result reset.
    let peer_receipt = live.peer_receipt.lock().await;
    let delegated_work = live.delegated_work_id.lock().await;
    let delegated = peer_receipt.is_some() || delegated_work.is_some();
    if delegated
        && live
            .peer_prompt_started
            .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err((
            StatusCode::CONFLICT,
            "delegated peer prompt has already started; reconcile before retry".into(),
        ));
    }
    if !delegated {
        // Ordinary chat reuses its provider session across prompts. The saved
        // observation belongs to the preceding prompt, not the whole session.
        *live.peer_terminal.lock().await = None;
    }
    // An ordinary prompt may subsequently be adopted into one-shot custody.
    live.peer_prompt_started
        .store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(reservation)
}

#[derive(Default)]
struct AgentSessionRegistry {
    /// Medousa chat session_id → active agent session
    by_chat_session: HashMap<String, String>,
    by_agent_session: HashMap<String, LiveAgentSession>,
}

static AGENT_SESSIONS: once_cell::sync::Lazy<RwLock<AgentSessionRegistry>> =
    once_cell::sync::Lazy::new(|| RwLock::new(AgentSessionRegistry::default()));

static ACP_CLIENT: once_cell::sync::Lazy<ExternalAcpClient> =
    once_cell::sync::Lazy::new(ExternalAcpClient::new);

pub(super) struct SidebarAgent {
    pub handle: String,
    pub runtime: String,
    pub activity: Option<medousa_types::SessionSidebarActivity>,
    pub work: Option<WorkId>,
}

/// A retained adapter only runs while it has an in-flight prompt.
pub(super) async fn sidebar_sessions() -> HashMap<String, SidebarAgent> {
    use medousa_types::SessionSidebarActivity;
    let pending = agent_permission_request_store().pending_handles();
    let registry = AGENT_SESSIONS.read().await;
    registry
        .by_chat_session
        .iter()
        .filter_map(|(id, handle)| {
            let agent = registry.by_agent_session.get(handle)?;
            let activity = if pending.contains(&(handle.clone(), id.clone())) {
                Some(SessionSidebarActivity::NeedsDecision)
            } else if agent
                .prompt_in_flight
                .load(std::sync::atomic::Ordering::Acquire)
            {
                Some(SessionSidebarActivity::Running)
            } else {
                None
            };
            Some((
                id.clone(),
                SidebarAgent {
                    handle: handle.clone(),
                    runtime: agent.runtime.clone(),
                    activity,
                    work: agent.forge_work_id.clone(),
                },
            ))
        })
        .collect()
}

/// Inspect exact assignment custody without discovering unrelated sessions or
/// dispatching work. The coordinator authenticates the proposal before calling.
pub(crate) async fn peer_execution_state(
    binding: &medousa_types::coordination::ExternalPeerAssignmentBinding,
    work_id: &str,
) -> Option<medousa_types::coordination::PeerExecutionState> {
    use medousa_types::coordination::PeerExecutionState;
    let live = AGENT_SESSIONS
        .read()
        .await
        .by_agent_session
        .get(&binding.agent_session_id)
        .cloned()?;
    if live.session_id != binding.execution_session.session_id.as_str()
        || live.runtime != binding.target.runtime.as_str()
        || live.forge_work_id.as_ref().map(|id| id.as_str()) != Some(work_id)
    {
        return None;
    }
    let cancelled = *live.cancelled.lock().await;
    let terminal = live.peer_terminal.lock().await.is_some();
    if cancelled || terminal {
        Some(PeerExecutionState::AwaitingReceipt)
    } else if agent_permission_request_store()
        .has_pending_for_session(&live.agent_session_id, &live.session_id)
    {
        Some(PeerExecutionState::Blocked)
    } else if live
        .peer_prompt_started
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        Some(PeerExecutionState::Running)
    } else {
        Some(PeerExecutionState::Accepted)
    }
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct AdoptableAgentSession {
    pub agent_session_id: String,
    pub session_id: String,
    pub runtime: String,
    pub forge_work_id: String,
    pub terminal: bool,
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct VisibleAgentSession {
    pub agent_session_id: String,
    pub session_id: String,
    pub runtime: String,
    pub forge_work_id: Option<String>,
    pub cancelled: bool,
    pub terminal: bool,
    pub medousa_owned: bool,
    pub adoptable: bool,
}

/// Only surface model choices from sessions visible to this owner. Do not
/// start a provider or wait on an active prompt to populate discovery.
pub(super) async fn peer_catalogs(owner: &str) -> HashMap<String, serde_json::Value> {
    let sessions: Vec<_> = AGENT_SESSIONS
        .read()
        .await
        .by_agent_session
        .values()
        .cloned()
        .collect();
    let mut catalogs = HashMap::new();
    for live in sessions {
        if !catalogs.contains_key(&live.runtime)
            && crate::session_catalog::session_visible_to_profile(&live.session_id, owner)
            && !*live.cancelled.lock().await
        {
            catalogs.insert(live.runtime, (*live.launch_catalog).clone());
        }
    }
    catalogs
}

pub(crate) async fn discover_visible_agent_sessions(
    owner_principal_id: &str,
) -> Vec<VisibleAgentSession> {
    let sessions: Vec<_> = AGENT_SESSIONS
        .read()
        .await
        .by_agent_session
        .values()
        .cloned()
        .collect();
    let mut rows = Vec::new();
    for live in sessions {
        if !crate::session_catalog::session_visible_to_profile(&live.session_id, owner_principal_id)
        {
            continue;
        }
        let cancelled = *live.cancelled.lock().await;
        let terminal = live.peer_terminal.lock().await.is_some();
        let medousa_owned = live.peer_receipt.lock().await.is_some();
        rows.push(VisibleAgentSession {
            agent_session_id: live.agent_session_id,
            session_id: live.session_id,
            runtime: live.runtime,
            forge_work_id: live.forge_work_id.map(|id| id.to_string()),
            cancelled,
            terminal,
            medousa_owned,
            adoptable: !cancelled && !medousa_owned,
        });
    }
    rows.sort_by(|left, right| left.agent_session_id.cmp(&right.agent_session_id));
    rows
}

pub(crate) async fn discover_adoptable_agent_sessions(
    owner_principal_id: &str,
    forge_work_id: &str,
) -> Vec<AdoptableAgentSession> {
    let sessions: Vec<_> = AGENT_SESSIONS
        .read()
        .await
        .by_agent_session
        .values()
        .cloned()
        .collect();
    let mut rows = Vec::new();
    for live in sessions {
        if *live.cancelled.lock().await
            || live.peer_receipt.lock().await.is_some()
            || live
                .forge_work_id
                .as_ref()
                .map(ToString::to_string)
                .as_deref()
                != Some(forge_work_id)
            || !crate::session_catalog::session_visible_to_profile(
                &live.session_id,
                owner_principal_id,
            )
        {
            continue;
        }
        rows.push(AdoptableAgentSession {
            agent_session_id: live.agent_session_id,
            session_id: live.session_id,
            runtime: live.runtime,
            forge_work_id: forge_work_id.to_string(),
            terminal: live.peer_terminal.lock().await.is_some(),
        });
    }
    rows.sort_by(|left, right| left.agent_session_id.cmp(&right.agent_session_id));
    rows
}

pub(crate) async fn require_adoptable_agent_session(
    owner_principal_id: &str,
    forge_work_id: &str,
    runtime: &str,
    agent_session_id: &str,
) -> anyhow::Result<AdoptableAgentSession> {
    discover_adoptable_agent_sessions(owner_principal_id, forge_work_id)
        .await
        .into_iter()
        .find(|candidate| {
            candidate.agent_session_id == agent_session_id && candidate.runtime == runtime
        })
        .ok_or_else(|| {
            anyhow::anyhow!(
                "agent session is unavailable, already owned, outside this project, or not visible"
            )
        })
}

async fn admit_agent_blocking<T, F>(state: &AppState, work: F) -> anyhow::Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    Ok(state
        .forge_execution
        .run(
            medousa_forge::execution::ExecutionClass::LocalMutation,
            64 * 1024,
            move || Ok(work()),
        )
        .await?)
}

fn agent_admission_error(error: anyhow::Error) -> (StatusCode, String) {
    (StatusCode::SERVICE_UNAVAILABLE, error.to_string())
}

async fn admit_agent_lease<T, F>(
    state: &AppState,
    lease: &medousa_forge::model::ExecutionLease,
    work: F,
) -> anyhow::Result<T>
where
    T: Send + 'static,
    F: FnOnce(
            &medousa_forge::forge::Forge,
            &medousa_forge::model::ExecutionLease,
        ) -> Result<T, medousa_forge::error::ForgeError>
        + Send
        + 'static,
{
    let forge = state.forge.clone();
    let lease = lease.clone();
    Ok(admit_agent_blocking(state, move || work(&forge, &lease)).await??)
}

pub fn permission_surface() -> DeclaredRouter {
    DeclaredRouter::default()
        .route(
            permission_policy(
                axum::http::Method::GET,
                "/v1/agents/permission-requests",
                1024,
            ),
            get(list_agent_permission_requests),
        )
        .route(
            permission_policy(
                axum::http::Method::POST,
                "/v1/agents/permission-requests/{request_id}/approve",
                16 * 1024,
            ),
            post(approve_agent_permission_request),
        )
        .route(
            permission_policy(
                axum::http::Method::POST,
                "/v1/agents/permission-requests/{request_id}/deny",
                16 * 1024,
            ),
            post(deny_agent_permission_request),
        )
        .route(
            permission_policy(axum::http::Method::GET, "/v1/agents/secret-requests", 1024),
            get(list_agent_secret_requests),
        )
        .route(
            permission_policy(
                axum::http::Method::POST,
                "/v1/agents/secret-requests/{request_id}/fulfill",
                20 * 1024,
            ),
            post(fulfill_agent_secret_request),
        )
        .route(
            permission_policy(
                axum::http::Method::POST,
                "/v1/agents/secret-requests/{request_id}/deny",
                4 * 1024,
            ),
            post(deny_agent_secret_request),
        )
}

fn permission_policy(
    method: axum::http::Method,
    path: &'static str,
    body_limit: usize,
) -> RoutePolicy {
    RoutePolicy {
        method,
        path,
        group: RouteGroup::Administration,
        required_capability: Some(crate::request_principal::Capability::AdminExecute),
        bootstrap_public: false,
        browser_policy: BrowserPolicy::NativeOnly,
        body_limit,
        rate_limit_class: RateLimitClass::Administration,
    }
}

#[derive(Debug)]
struct CreateAgentSessionCommand {
    session_id: TrimmedText,
    runtime: AgentRuntimeKind,
    prompt: Option<RequiredContent>,
    cwd: Option<TrimmedText>,
    command: Option<TrimmedText>,
    args: Option<Vec<String>>,
    work_id: Option<TrimmedText>,
    resume_provider_token: Option<TrimmedText>,
    code_context: Option<CodeIntentContext>,
}

impl TryFrom<CreateAgentSessionRequest> for CreateAgentSessionCommand {
    type Error = String;

    fn try_from(input: CreateAgentSessionRequest) -> Result<Self, Self::Error> {
        let session_id =
            TrimmedText::new(input.session_id).map_err(|_| "session_id is required".to_string())?;
        let runtime = AgentRuntimeKind::parse(input.runtime.trim())
            .ok_or_else(|| format!("unknown runtime '{}'", input.runtime.trim()))?;
        let prompt = input
            .prompt
            .and_then(|value| RequiredContent::new(value).ok());
        Ok(Self {
            session_id,
            runtime,
            prompt,
            cwd: input.cwd.and_then(|value| TrimmedText::new(value).ok()),
            command: input.command.and_then(|value| TrimmedText::new(value).ok()),
            args: input.args,
            work_id: input.work_id.and_then(|value| TrimmedText::new(value).ok()),
            resume_provider_token: input
                .resume_provider_token
                .and_then(|value| TrimmedText::new(value).ok()),
            code_context: input.code_context,
        })
    }
}

fn coder_session_missing_project(mode: AgentModeId, has_work_id: bool) -> bool {
    mode == AgentModeId::Coder && !has_work_id
}

#[derive(Debug)]
struct AgentSessionPromptCommand {
    prompt: RequiredContent,
    code_context: Option<CodeIntentContext>,
}

impl TryFrom<AgentSessionPromptRequest> for AgentSessionPromptCommand {
    type Error = String;

    fn try_from(input: AgentSessionPromptRequest) -> Result<Self, Self::Error> {
        Ok(Self {
            prompt: RequiredContent::new(input.prompt)
                .map_err(|_| "prompt is required".to_string())?,
            code_context: input.code_context,
        })
    }
}

pub async fn list_agent_runtimes(
    State(state): State<AppState>,
) -> Result<Json<AgentRuntimeListResponse>, (StatusCode, String)> {
    admit_agent_blocking(&state, || {
        let kinds = [
            AgentRuntimeKind::Medousa,
            AgentRuntimeKind::Cursor,
            AgentRuntimeKind::Codex,
            AgentRuntimeKind::Hermes,
            AgentRuntimeKind::Claude,
            AgentRuntimeKind::Devin,
            AgentRuntimeKind::Pi,
            AgentRuntimeKind::MuseCode,
            AgentRuntimeKind::Hades,
        ];
        let runtimes = kinds
            .into_iter()
            .map(|kind| {
                let (available, command, detail) = runtime_availability(kind);
                let probe = runtime_auth_probe(kind);
                let auth_status = match probe.status {
                    RuntimeAuthStatus::SignedIn => Some("signed_in".to_string()),
                    RuntimeAuthStatus::SignedOut => Some("signed_out".to_string()),
                    RuntimeAuthStatus::Unknown => Some("unknown".to_string()),
                };
                AgentRuntimeInfo {
                    runtime: kind.as_str().to_string(),
                    available,
                    command,
                    detail,
                    uses_native_turns: matches!(kind, AgentRuntimeKind::Medousa),
                    auth_status,
                    binary_present: probe.binary_present,
                    auth_detail: probe.detail,
                }
            })
            .collect();
        Json(AgentRuntimeListResponse { runtimes })
    })
    .await
    .map_err(agent_admission_error)
}

pub async fn create_agent_session(
    State(state): State<AppState>,
    Json(body): Json<CreateAgentSessionRequest>,
) -> Result<Json<CreateAgentSessionResponse>, (StatusCode, String)> {
    create_agent_session_service(state, body).await.map(Json)
}

/// Shared daemon service for HTTP and admitted coordination callers. The caller
/// owns identity/context authorization; this retains ACP, Forge and stream custody.
pub(crate) async fn create_agent_session_service(
    state: AppState,
    body: CreateAgentSessionRequest,
) -> Result<CreateAgentSessionResponse, (StatusCode, String)> {
    create_agent_session_service_with_contract(state, body, false, None)
        .await
        .map(|(response, _)| response)
}

pub(crate) async fn create_fresh_delegated_agent_session_service(
    state: AppState,
    body: CreateAgentSessionRequest,
) -> Result<(CreateAgentSessionResponse, String), (StatusCode, String)> {
    let (response, workdir) =
        create_agent_session_service_with_contract(state, body, true, None).await?;
    let workdir = workdir.ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "delegated ACP session has no governed workdir".to_string(),
        )
    })?;
    Ok((response, workdir))
}

/// Expose the provider boundary only to the peer adapter. A failed handshake
/// may have created a session, so it must never be classified by its error text.
pub(super) async fn create_peer_session(
    state: AppState,
    body: CreateAgentSessionRequest,
    request: &medousa_types::coordination::ExternalPeerAssignmentRequest,
) -> Result<CreateAgentSessionResponse, anyhow::Error> {
    let mut uncertain = false;
    create_agent_session_service_with_contract(state, body, false, Some((request, &mut uncertain)))
        .await
        .map(|(response, _)| response)
        .map_err(|(_, message)| {
            if uncertain {
                anyhow::anyhow!(message)
            } else {
                anyhow::Error::new(super::coordination::LaunchRejected(message))
            }
        })
}

async fn create_agent_session_service_with_contract(
    state: AppState,
    body: CreateAgentSessionRequest,
    fresh_per_job: bool,
    mut peer: Option<(
        &medousa_types::coordination::ExternalPeerAssignmentRequest,
        &mut bool,
    )>,
) -> Result<(CreateAgentSessionResponse, Option<String>), (StatusCode, String)> {
    let command = CreateAgentSessionCommand::try_from(body)
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    let session_id = command.session_id.into_string();
    let kind = command.runtime;
    if matches!(kind, AgentRuntimeKind::Medousa) {
        return Err((
            StatusCode::BAD_REQUEST,
            "medousa runtime uses /v1/turns — choose an external coding agent for /v1/agents"
                .into(),
        ));
    }

    let mode_session = session_id.clone();
    let session_mode = admit_agent_blocking(&state, move || {
        crate::agent_mode_state::get_session_mode(&mode_session)
    })
    .await
    .map_err(agent_admission_error)?
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    if coder_session_missing_project(session_mode.effective_mode, command.work_id.is_some()) {
        return Err((
            StatusCode::CONFLICT,
            "choose or create a project before starting an external agent in Coder mode".into(),
        ));
    }

    {
        let guard = AGENT_SESSIONS.read().await;
        if guard.by_chat_session.contains_key(&session_id) {
            return Err((
                StatusCode::CONFLICT,
                format!("session '{session_id}' already has an active agent session"),
            ));
        }
    }

    let agent_session_id = format!("agent-{}", Uuid::new_v4());
    let prepare_state = state.clone();
    let prepare_session_id = session_id.clone();
    let prepare_agent_id = agent_session_id.clone();
    let (config, forge_work_id, forge_lease, resume_token, initial_prompt, code_context) =
        admit_agent_blocking(&state, move || -> Result<_, (StatusCode, String)> {
    let state = prepare_state;
    let session_id = prepare_session_id;
    let agent_session_id = prepare_agent_id;
    let mut config =
        external_runtime_config(kind).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if let Some(cwd) = command.cwd.as_ref().map(TrimmedText::as_str) {
        config.cwd = Some(cwd.to_string());
    }
    if let Some(command) = command.command.as_ref().map(TrimmedText::as_str) {
        config.command = command.to_string();
    }
    if let Some(args) = command.args.clone() {
        config.args = args;
    }

    // Fail before taking Forge custody when the provider cannot start.
    let probe = runtime_auth_probe(kind);
    if probe.binary_present && matches!(probe.status, RuntimeAuthStatus::SignedOut) {
        let hint = probe
            .detail
            .unwrap_or_else(|| "vendor CLI not signed in".into());
        return Err((
            StatusCode::UNAUTHORIZED,
            format!("{hint} — sign in from Settings → Connections"),
        ));
    }

    let mut forge_lease = None;

    // Forge undertaking binding: acquire the selected workspace lease before
    // provider creation so the provider starts inside that authority boundary.
    let forge_work_id = if let Some(work_id_raw) = command.work_id.as_ref() {
        let work_id = WorkId::from(work_id_raw.as_str().to_string());
        let item = state.forge.load(&work_id).map_err(|e| {
            (
                StatusCode::NOT_FOUND,
                format!("forge work '{work_id_raw}' not found: {e}"),
            )
        })?;
        if !matches!(
            item.state,
            medousa_forge::model::WorkState::Ready | medousa_forge::model::WorkState::Executing
        ) {
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "forge work '{work_id_raw}' is {} — provision it before starting an agent",
                    item.state
                ),
            ));
        }
        let executor = medousa_forge::model::ExecutorDescriptor {
            kind: format!("acp-{}", kind.as_str()),
            detail: json!({
                "agent_session_id": agent_session_id,
                "chat_session_id": session_id,
                "runtime": kind.as_str(),
                "phase": "provider_starting",
            }),
        };
        let (item, lease) = state
            .forge
            .begin_workspace_attempt(
                &work_id,
                executor,
                None,
                &medousa_forge::forge::Forge::system_actor(),
            )
            .map_err(|error| (StatusCode::CONFLICT, error.to_string()))?;
        let env = match item.environment_for_attempt(&lease.attempt_id).cloned() {
            Some(environment) => environment,
            None => {
                let _ = state.forge.interrupt_attempt(
                    &lease,
                    medousa_forge::model::RecoveryDisposition::RestartAllowed,
                    &medousa_forge::forge::Forge::system_actor(),
                );
                return Err((
                    StatusCode::CONFLICT,
                    format!("forge attempt for '{work_id_raw}' has no governed environment"),
                ));
            }
        };
        if !env.worktree.exists() {
            let _ = state.forge.interrupt_attempt(
                &lease,
                medousa_forge::model::RecoveryDisposition::RestartAllowed,
                &medousa_forge::forge::Forge::system_actor(),
            );
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "forge worktree missing for '{work_id_raw}': {}",
                    env.worktree.display()
                ),
            ));
        }
        config.cwd = Some(env.worktree.to_string_lossy().into_owned());
        forge_lease = Some(lease);
        Some(work_id)
    } else {
        None
    };

    // Resume token: explicit request wins; otherwise look up the latest
    // ResumeSupported token on the bound work item.
    let resume_token = {
        let explicit = command
            .resume_provider_token
            .as_ref()
            .map(TrimmedText::as_str)
            .map(str::to_string);
        if fresh_per_job {
            None
        } else if explicit.is_some() {
            explicit
        } else if let Some(ref work_id) = forge_work_id {
            state.forge.latest_resume_token(work_id).ok().flatten()
        } else {
            None
        }
    };

    Ok((config, forge_work_id, forge_lease, resume_token, command.prompt, command.code_context))
    }).await.map_err(agent_admission_error)??;

    let actual_workdir = config.cwd.clone();
    if let Some((_, uncertain)) = peer.as_mut() {
        **uncertain = true;
    }
    let provider_start = ACP_CLIENT
        .create_or_resume_session(&config, resume_token.as_deref())
        .await;
    let (acp_session, acp_wire_session_id, resumed) = match provider_start {
        Ok(started) => started,
        Err(e) => {
            if let Some(lease) = forge_lease.clone() {
                let forge = state.forge.clone();
                let _ = admit_agent_blocking(&state, move || {
                    forge.fail_attempt(
                        &lease,
                        "ACP provider session could not start",
                        &medousa_forge::forge::Forge::system_actor(),
                    )
                })
                .await;
            }
            let message = e.to_string();
            let lower = message.to_lowercase();
            if lower.contains("auth")
                || lower.contains("login")
                || lower.contains("unauthorized")
                || lower.contains("401")
            {
                return Err((
                    StatusCode::UNAUTHORIZED,
                    format!(
                        "{} sign-in expired or missing — sign in from Settings → Connections",
                        kind.as_str()
                    ),
                ));
            }
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("ACP create_or_resume_session failed: {e}"),
            ));
        }
    };
    let mut config_options =
        parse_config_options(ACP_CLIENT.session_config_options(&acp_session).await);
    // Negotiate before publishing the session or allowing any prompt. Never
    // reinterpret transport errors or an uncertain cleanup as a safe retry.
    if let Some((request, uncertain)) = peer.as_mut() {
        let id = &acp_session;
        config_options = match super::coordination::inference::configure_external(
            config_options,
            request.model.as_deref(),
            request.reasoning_effort.as_deref(),
            |key, value| async move {
                ACP_CLIENT
                    .set_session_config_option(id, &key, value.into())
                    .await
                    .map(parse_config_options)
            },
        )
        .await
        {
            Ok(options) => options,
            Err(error) => {
                let stopped = ACP_CLIENT.cancel(id).await.is_ok();
                let released = if let Some(lease) = forge_lease.clone() {
                    let forge = state.forge.clone();
                    admit_agent_blocking(&state, move || {
                        forge
                            .interrupt_attempt(
                                &lease,
                                medousa_forge::model::RecoveryDisposition::RestartAllowed,
                                &medousa_forge::forge::Forge::system_actor(),
                            )
                            .is_ok()
                    })
                    .await
                    .unwrap_or(false)
                } else {
                    true
                };
                if stopped
                    && released
                    && !resumed
                    && error.is::<super::coordination::LaunchRejected>()
                {
                    **uncertain = false;
                }
                return Err((StatusCode::BAD_REQUEST, error.to_string()));
            }
        };
    }

    let adapter = TurnStreamRegistryPortAdapter::new(state.interactive_turn_streams.clone());
    if !adapter.register_stream(&agent_session_id).await {
        let _ = ACP_CLIENT.cancel(&acp_session).await;
        if let Some(lease) = forge_lease.clone() {
            let forge = state.forge.clone();
            let _ = admit_agent_blocking(&state, move || {
                forge.interrupt_attempt(
                    &lease,
                    medousa_forge::model::RecoveryDisposition::RestartAllowed,
                    &medousa_forge::forge::Forge::system_actor(),
                )
            })
            .await;
        }
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to register agent stream".into(),
        ));
    }

    let mut capabilities = ACP_CLIENT.session_capabilities(&acp_session).await;
    // The current request contract sends text only, even if a vendor's wire
    // protocol advertises more content kinds.
    capabilities.images = false;
    capabilities.audio = false;
    let prompt_in_flight = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let initial_reservation = initial_prompt
        .as_ref()
        .map(|_| PromptReservation::acquire(&prompt_in_flight))
        .transpose()?;
    let live = LiveAgentSession {
        agent_session_id: agent_session_id.clone(),
        session_id: session_id.clone(),
        runtime: kind.as_str().to_string(),
        acp_session_id: acp_session.clone(),
        acp_wire_session_id: acp_wire_session_id.clone(),
        capabilities: capabilities.clone(),
        peer_owned: peer.is_some(),
        launch_catalog: Arc::new(super::coordination::inference::external_catalog(
            &config_options,
        )),
        cwd: actual_workdir.clone().unwrap_or_else(|| ".".to_string()),
        cancelled: Arc::new(Mutex::new(false)),
        forge_work_id: forge_work_id.clone(),
        forge_lease,
        peer_receipt: Arc::new(Mutex::new(None)),
        delegated_work_id: Arc::new(Mutex::new(None)),
        peer_terminal: Arc::new(Mutex::new(None)),
        peer_prompt_started: Arc::new(std::sync::atomic::AtomicBool::new(initial_prompt.is_some())),
        prompt_in_flight,
    };

    {
        let mut guard = AGENT_SESSIONS.write().await;
        guard
            .by_chat_session
            .insert(session_id.clone(), agent_session_id.clone());
        guard
            .by_agent_session
            .insert(agent_session_id.clone(), live.clone());
    }

    // Registration precedes the final fence check deliberately. A concurrent
    // attached-checkout close either sees this live provider and cancels it,
    // or wins first and makes the fence fail here; no provider can escape the
    // daemon registry with a released checkout.
    if let Some(lease) = live.forge_lease.clone() {
        let forge = state.forge.clone();
        let heartbeat = admit_agent_blocking(&state, move || {
            acp_forge_adapter::AcpForgeAdapter::new(&forge).heartbeat(&lease)
        })
        .await
        .and_then(|result| result.map_err(Into::into));
        if let Err(error) = heartbeat {
            let _ = cancel_live_agent_session(&state, &agent_session_id).await;
            return Err((
                StatusCode::CONFLICT,
                format!("Forge workspace authority changed while the provider started: {error}"),
            ));
        }
    }

    crate::agent_mode_state::observe_runtime(
        &state,
        session_id.clone(),
        crate::agent_mode_state::ObservedRuntime {
            runtime: live.runtime.clone(),
            mode: None,
            work_id: live.forge_work_id.as_ref().map(ToString::to_string),
        },
    )
    .await;

    let accepted_at_utc = Utc::now();
    let stream_url = format!("/v1/agents/sessions/{agent_session_id}/stream");

    // Opening status on the stream
    if let Some(entry) = state
        .interactive_turn_streams
        .read()
        .await
        .get(&agent_session_id)
    {
        publish_agent_event(
            entry,
            &agent_session_id,
            &session_id,
            kind.as_str(),
            "status",
            "accepted",
            "connected",
            false,
            None,
            None,
        )
        .await;
    }

    if let (Some(prompt), Some(reservation)) = (
        initial_prompt.map(RequiredContent::into_string),
        initial_reservation,
    ) {
        spawn_prompt_pump(
            state.clone(),
            live.clone(),
            prompt_with_code_context(prompt, code_context.as_ref()),
            reservation,
        );
    }

    Ok((
        CreateAgentSessionResponse {
            agent_session_id,
            session_id,
            runtime: kind.as_str().to_string(),
            phase: "accepted".into(),
            stream_url,
            stream_ready: true,
            accepted_at_utc,
            work_id: forge_work_id.map(|id| id.to_string()),
            resumed: Some(resumed),
            config_options,
            capabilities,
        },
        actual_workdir,
    ))
}

fn parse_config_options(values: Vec<serde_json::Value>) -> Vec<AgentSessionConfigOption> {
    values
        .into_iter()
        .filter_map(|value| match serde_json::from_value(value) {
            Ok(option) => Some(option),
            Err(error) => {
                tracing::warn!(%error, "ignoring malformed ACP session config option");
                None
            }
        })
        .collect()
}

pub async fn set_agent_session_config_option(
    AxumPath(agent_session_id): AxumPath<String>,
    Json(body): Json<SetAgentSessionConfigOptionRequest>,
) -> Result<Json<SetAgentSessionConfigOptionResponse>, (StatusCode, String)> {
    let config_id = TrimmedText::new(body.config_id)
        .map_err(|_| (StatusCode::BAD_REQUEST, "config_id is required".into()))?;
    let live = {
        let guard = AGENT_SESSIONS.read().await;
        guard
            .by_agent_session
            .get(agent_session_id.trim())
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("unknown agent session '{agent_session_id}'"),
                )
            })?
    };
    if live.peer_owned {
        return Err((
            StatusCode::CONFLICT,
            "Peer settings are fixed by the assignment".into(),
        ));
    }
    let values = ACP_CLIENT
        .set_session_config_option(&live.acp_session_id, config_id.as_str(), body.value)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    Ok(Json(SetAgentSessionConfigOptionResponse {
        agent_session_id: live.agent_session_id,
        config_options: parse_config_options(values),
    }))
}

pub async fn prompt_agent_session(
    State(state): State<AppState>,
    AxumPath(agent_session_id): AxumPath<String>,
    Json(body): Json<AgentSessionPromptRequest>,
) -> Result<Json<AgentSessionPromptResponse>, (StatusCode, String)> {
    prompt_agent_session_service(state, agent_session_id, body)
        .await
        .map(Json)
}

pub(crate) async fn prompt_agent_session_service(
    state: AppState,
    agent_session_id: String,
    body: AgentSessionPromptRequest,
) -> Result<AgentSessionPromptResponse, (StatusCode, String)> {
    let command = AgentSessionPromptCommand::try_from(body)
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    let prompt = command.prompt.into_string();
    let live = {
        let guard = AGENT_SESSIONS.read().await;
        guard
            .by_agent_session
            .get(agent_session_id.trim())
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("unknown agent session '{agent_session_id}'"),
                )
            })?
    };
    if *live.cancelled.lock().await {
        return Err((StatusCode::CONFLICT, "agent session cancelled".into()));
    }
    let reservation = reserve_agent_prompt(&live).await?;
    spawn_prompt_pump(
        state,
        live.clone(),
        prompt_with_code_context(prompt, command.code_context.as_ref()),
        reservation,
    );
    Ok(AgentSessionPromptResponse {
        accepted: true,
        agent_session_id: live.agent_session_id,
    })
}

pub(crate) async fn attach_peer_receipt_sink(
    agent_session_id: &str,
    sink: super::coordination::PeerReceiptSink,
) -> anyhow::Result<()> {
    let live = AGENT_SESSIONS
        .read()
        .await
        .by_agent_session
        .get(agent_session_id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("peer custody disappeared before observer attachment"))?;
    if *live.cancelled.lock().await {
        anyhow::bail!("peer custody cancelled before observer attachment");
    }
    let mut sink_slot = live.peer_receipt.lock().await;
    if sink_slot.is_some() {
        anyhow::bail!("peer observer already bound");
    }
    *sink_slot = Some(sink.clone());
    drop(sink_slot);
    if let Some((outcome, result)) = live.peer_terminal.lock().await.clone() {
        sink.terminal(outcome, result).await?;
    }
    Ok(())
}

pub(crate) async fn attach_delegated_work(
    agent_session_id: &str,
    work_id: &str,
) -> anyhow::Result<()> {
    let live = AGENT_SESSIONS
        .read()
        .await
        .by_agent_session
        .get(agent_session_id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("delegated agent session disappeared"))?;
    let peer_receipt = live.peer_receipt.lock().await;
    let mut slot = live.delegated_work_id.lock().await;
    if slot.is_some() || peer_receipt.is_some() {
        anyhow::bail!("agent session already has delegated custody");
    }
    *slot = Some(work_id.to_owned());
    Ok(())
}

async fn persist_peer_terminal(
    live: &LiveAgentSession,
    outcome: medousa_types::coordination::PeerAssignmentOutcome,
    result: String,
) -> anyhow::Result<()> {
    let terminal = (outcome, result);
    {
        let mut saved = live.peer_terminal.lock().await;
        if let Some(existing) = saved.as_ref() {
            if existing != &terminal {
                anyhow::bail!("agent session produced conflicting terminal observations");
            }
        } else {
            *saved = Some(terminal.clone());
        }
    }
    persist_saved_peer_terminal(live, terminal).await
}

async fn terminal_for_session_close(live: &LiveAgentSession) -> AgentTerminalObservation {
    let mut saved = live.peer_terminal.lock().await;
    // Closing an idle provider is transport cleanup, not a new failed or
    // cancelled prompt. If completion races cancellation, the first terminal
    // observation wins and remains available for delegated receipt adoption.
    saved
        .get_or_insert_with(|| {
            (
                medousa_types::coordination::PeerAssignmentOutcome::Cancelled,
                "agent session cancelled".into(),
            )
        })
        .clone()
}

async fn persist_saved_peer_terminal(
    live: &LiveAgentSession,
    terminal: AgentTerminalObservation,
) -> anyhow::Result<()> {
    let delegated_work_id = live.delegated_work_id.lock().await.clone();
    if let Some(work_id) = delegated_work_id {
        use crate::agent_runtime::turn_worker::{TurnWorkStatus, turn_worker_store};
        let (outcome, result) = terminal.clone();
        turn_worker_store().try_update(&work_id, |record| {
            if record.status != TurnWorkStatus::Running {
                return;
            }
            record.status = match outcome {
                medousa_types::coordination::PeerAssignmentOutcome::Completed => {
                    TurnWorkStatus::Completed
                }
                medousa_types::coordination::PeerAssignmentOutcome::Cancelled => {
                    TurnWorkStatus::Cancelled
                }
                medousa_types::coordination::PeerAssignmentOutcome::Failed
                | medousa_types::coordination::PeerAssignmentOutcome::Interrupted => {
                    TurnWorkStatus::Failed
                }
            };
            record.needs_synthesis = Some(false);
            record.synthesis_delivered = true;
            if record.status == TurnWorkStatus::Completed {
                record.result_text = Some(result.clone());
            } else {
                record.error = Some(result.clone());
            }
            record.termination_reason = Some(format!("acp_{outcome:?}").to_ascii_lowercase());
        })?;
        crate::workspace::flush_persist_writer().await?;
    }
    if let Some(sink) = live.peer_receipt.lock().await.clone() {
        let (outcome, result) = terminal.clone();
        sink.terminal(outcome, result).await?;
    }
    Ok(())
}

async fn publish_session_close_terminal(
    entry: &TurnStreamEntry,
    live: &LiveAgentSession,
    terminal: &AgentTerminalObservation,
) {
    use medousa_types::coordination::PeerAssignmentOutcome;
    let (event_type, phase, message) = match terminal.0 {
        PeerAssignmentOutcome::Completed => ("done", "completed", "agent prompt complete"),
        PeerAssignmentOutcome::Cancelled => ("error", "cancelled", terminal.1.as_str()),
        PeerAssignmentOutcome::Failed | PeerAssignmentOutcome::Interrupted => {
            ("error", "error", terminal.1.as_str())
        }
    };
    // The pump can save its result before publishing Done. Ensure its chosen
    // terminal reaches the journal before closing; sealed streams deduplicate
    // a terminal already published by the pump.
    publish_agent_event(
        entry,
        &live.agent_session_id,
        &live.session_id,
        &live.runtime,
        event_type,
        phase,
        message,
        true,
        None,
        None,
    )
    .await;
}

pub async fn cancel_agent_session(
    State(state): State<AppState>,
    AxumPath(agent_session_id): AxumPath<String>,
) -> Result<Json<CancelAgentSessionResponse>, (StatusCode, String)> {
    cancel_live_agent_session(&state, &agent_session_id)
        .await
        .map(Json)
}

pub(crate) async fn cancel_live_agent_session(
    state: &AppState,
    agent_session_id: &str,
) -> Result<CancelAgentSessionResponse, (StatusCode, String)> {
    let agent_session_id = agent_session_id.trim().to_string();
    let live = {
        let mut guard = AGENT_SESSIONS.write().await;
        let live = guard
            .by_agent_session
            .remove(&agent_session_id)
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("unknown agent session '{agent_session_id}'"),
                )
            })?;
        guard.by_chat_session.remove(&live.session_id);
        live
    };
    *live.cancelled.lock().await = true;
    let terminal = terminal_for_session_close(&live).await;
    let prompt_cancelled =
        terminal.0 == medousa_types::coordination::PeerAssignmentOutcome::Cancelled;
    agent_permission_request_store().deny_for_session(&agent_session_id);
    let _ = ACP_CLIENT.cancel(&live.acp_session_id).await;
    super::agent_client_requests::cleanup(state, &agent_session_id).await;

    // Interrupt the Forge attempt (if bound) — stash the ACP *wire* session id
    // so a future session/resume can reattach instead of restarting.
    let returned = terminal.0 == medousa_types::coordination::PeerAssignmentOutcome::Completed
        && (live.peer_receipt.lock().await.is_some()
            || live.delegated_work_id.lock().await.is_some());
    if !returned && let Some(lease) = live.forge_lease.clone() {
        let forge = state.forge.clone();
        let wire = live
            .capabilities
            .resume
            .then(|| live.acp_wire_session_id.clone())
            .flatten();
        let interrupted = admit_agent_blocking(state, move || {
            acp_forge_adapter::AcpForgeAdapter::new(&forge).interrupt_attempt(
                &lease,
                "agent session cancelled",
                wire.as_deref(),
            )
        })
        .await
        .map_err(agent_admission_error)?;
        match interrupted {
            Ok(_) => {
                update_registry_forge(&agent_session_id, live.forge_work_id.clone(), None).await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "forge interrupt_attempt on cancel");
            }
        }
    }

    if let Some(entry) = state
        .interactive_turn_streams
        .read()
        .await
        .get(&agent_session_id)
    {
        publish_session_close_terminal(entry, &live, &terminal).await;
        entry.channel.mark_closed();
    }

    super::agent_stream::release(&agent_session_id).await;

    persist_saved_peer_terminal(&live, terminal)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if prompt_cancelled {
        publish_acp_terminal(
            AcpTerminalKind::Cancelled,
            &live.session_id,
            Some(&agent_session_id),
            &agent_session_id,
            &live.runtime,
            "agent session cancelled",
            json!({}),
        )
        .await;
    }

    Ok(CancelAgentSessionResponse {
        cancelled: true,
        agent_session_id,
        message: "agent session cancelled".into(),
    })
}

/// Stop every live external provider bound to a Forge work item.
///
/// This is used before an attached checkout is released. The daemon registry,
/// rather than one Home window's local tab state, is the authority for which
/// provider processes still have access to that checkout.
pub(crate) async fn cancel_agent_session_for_chat(
    state: &AppState,
    session_id: &str,
) -> Result<(), (StatusCode, String)> {
    let agent = AGENT_SESSIONS
        .read()
        .await
        .by_chat_session
        .get(session_id)
        .cloned();
    if let Some(agent) = agent {
        cancel_live_agent_session(state, &agent).await?;
    }
    Ok(())
}

pub async fn cancel_agent_sessions_for_work(
    state: &AppState,
    work_id: &WorkId,
) -> Result<(), (StatusCode, String)> {
    let agent_session_ids = {
        let guard = AGENT_SESSIONS.read().await;
        guard
            .by_agent_session
            .values()
            .filter(|live| live.forge_work_id.as_ref() == Some(work_id))
            .map(|live| live.agent_session_id.clone())
            .collect::<Vec<_>>()
    };

    for agent_session_id in agent_session_ids {
        match cancel_live_agent_session(state, &agent_session_id).await {
            Ok(_) | Err((StatusCode::NOT_FOUND, _)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub async fn agent_session_stream(
    State(state): State<AppState>,
    AxumPath(agent_session_id): AxumPath<String>,
    Query(query): Query<crate::daemon::ingest::StreamSinceQuery>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let registry = state.interactive_turn_streams.clone();
    stream_events_from_registry(
        &registry,
        &agent_session_id,
        "agent session",
        query.since,
        &headers,
    )
    .await
}

pub async fn list_agent_permission_requests(
    Query(query): Query<AgentPermissionRequestListQuery>,
) -> Json<AgentPermissionRequestListResponse> {
    let limit = query.limit.unwrap_or(50);
    let pending_only = query
        .status
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case("pending"))
        .unwrap_or(true);
    let requests = if pending_only {
        agent_permission_request_store().list_pending(limit)
    } else {
        agent_permission_request_store().list_all(limit)
    };
    Json(AgentPermissionRequestListResponse { requests })
}

pub async fn approve_agent_permission_request(
    AxumPath(request_id): AxumPath<String>,
    Json(body): Json<AgentPermissionResolveRequest>,
) -> Result<Json<AgentPermissionResolveResponse>, (StatusCode, String)> {
    let request = match body.option_id {
        Some(option_id) => agent_permission_request_store().select_option(
            request_id.trim(),
            option_id,
            body.resolved_by,
        ),
        None => agent_permission_request_store().approve(request_id.trim(), body.resolved_by),
    }
    .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    Ok(Json(AgentPermissionResolveResponse { request }))
}

pub async fn deny_agent_permission_request(
    AxumPath(request_id): AxumPath<String>,
    Json(body): Json<AgentPermissionResolveRequest>,
) -> Result<Json<AgentPermissionResolveResponse>, (StatusCode, String)> {
    let request = agent_permission_request_store()
        .deny(request_id.trim(), body.resolved_by)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    Ok(Json(AgentPermissionResolveResponse { request }))
}

pub async fn list_agent_secret_requests(
    Query(query): Query<AgentSecretRequestListQuery>,
) -> Json<AgentSecretRequestListResponse> {
    let limit = query.limit.unwrap_or(50);
    let pending_only = query
        .status
        .as_deref()
        .map(|status| status.eq_ignore_ascii_case("pending"))
        .unwrap_or(true);
    let requests = if pending_only {
        agent_secret_request_store().list_pending(limit)
    } else {
        agent_secret_request_store().list_all(limit)
    };
    Json(AgentSecretRequestListResponse { requests })
}

pub async fn fulfill_agent_secret_request(
    AxumPath(request_id): AxumPath<String>,
    Json(body): Json<AgentSecretFulfillRequest>,
) -> Result<Json<AgentSecretResolveResponse>, (StatusCode, String)> {
    let request = agent_secret_request_store()
        .fulfill(request_id.trim(), body.value, body.resolved_by)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    Ok(Json(AgentSecretResolveResponse { request }))
}

pub async fn deny_agent_secret_request(
    AxumPath(request_id): AxumPath<String>,
    Json(body): Json<AgentSecretDenyRequest>,
) -> Result<Json<AgentSecretResolveResponse>, (StatusCode, String)> {
    let request = agent_secret_request_store()
        .deny(request_id.trim(), body.resolved_by)
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    Ok(Json(AgentSecretResolveResponse { request }))
}

fn spawn_prompt_pump(
    state: AppState,
    live: LiveAgentSession,
    prompt: String,
    reservation: PromptReservation,
) {
    tokio::spawn(async move {
        let _reservation = reservation;
        let fail_lease = live.forge_lease.clone();
        if let Err(err) = run_prompt_pump(state.clone(), live.clone(), prompt).await {
            // Explicit cancellation owns its interrupted/resumable lease and
            // terminal publication. A waiter waking during cancellation must
            // not race that path with a competing failed attempt.
            if *live.cancelled.lock().await {
                return;
            }
            tracing::warn!(error = %err, "agent prompt pump failed");
            *live.cancelled.lock().await = true;
            agent_permission_request_store().deny_for_session(&live.agent_session_id);
            let _ = ACP_CLIENT.cancel(&live.acp_session_id).await;
            super::agent_client_requests::cleanup(&state, &live.agent_session_id).await;
            let fail_lease = AGENT_SESSIONS
                .read()
                .await
                .by_agent_session
                .get(&live.agent_session_id)
                .and_then(|session| session.forge_lease.clone())
                .or(fail_lease);
            if let (Some(work_id), Some(lease)) = (live.forge_work_id.clone(), fail_lease) {
                let forge = state.forge.clone();
                let message = err.to_string();
                let failed = admit_agent_blocking(&state, move || {
                    acp_forge_adapter::AcpForgeAdapter::new(&forge).fail_attempt(&lease, &message)
                })
                .await;
                match failed {
                    Ok(Ok(_)) => {
                        update_registry_forge(&live.agent_session_id, Some(work_id), None).await;
                    }
                    other => {
                        tracing::warn!(error = ?other, "forge fail_attempt after pump error");
                    }
                }
            }
            // Surface the failure into the chat stream so the turn fails loudly
            // instead of dying silently (or looking like a stub/no-op).
            publish_agent_pump_error(&state, &live, &err.to_string()).await;
        }
    });
}

fn prompt_with_code_context(prompt: String, context: Option<&CodeIntentContext>) -> String {
    let Some(context) = context else {
        return prompt;
    };
    let mut lines = Vec::new();
    if let Some(value) = context
        .project_title
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        lines.push(format!("Project: {}", bounded_trimmed(value, 500)));
    }
    if let Some(value) = context.outcome.as_deref().filter(|v| !v.trim().is_empty()) {
        lines.push(format!(
            "Intended outcome: {}",
            bounded_trimmed(value, 4_000)
        ));
    }
    if let Some(path) = context
        .active_path
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        let path = bounded_trimmed(path, 1_000);
        let line = context.selection_start_line.or(context.cursor_line);
        let end = context.selection_end_line.filter(|end| Some(*end) != line);
        let location = match (line, end) {
            (Some(start), Some(end)) => format!("{path}:{start}-{end}"),
            (Some(start), None) => format!("{path}:{start}"),
            _ => path,
        };
        lines.push(format!("Current location: {location}"));
    }
    if let Some(value) = context
        .containing_symbol
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        lines.push(format!(
            "Containing symbol: {}",
            bounded_trimmed(value, 500)
        ));
    }
    let open_files = context
        .open_files
        .iter()
        .filter(|v| !v.trim().is_empty())
        .take(12)
        .map(|v| bounded_trimmed(v, 1_000))
        .collect::<Vec<_>>();
    if !open_files.is_empty() {
        lines.push(format!("Open files: {}", open_files.join(", ")));
    }
    let diagnostics = context
        .diagnostics
        .iter()
        .filter(|v| !v.trim().is_empty())
        .take(20)
        .map(|v| bounded_trimmed(v, 1_000))
        .collect::<Vec<_>>();
    if !diagnostics.is_empty() {
        lines.push(format!("Relevant issues:\n- {}", diagnostics.join("\n- ")));
    }
    if let Some(value) = context
        .last_verification
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        lines.push(format!(
            "Last project check: {}",
            bounded_trimmed(value, 2_000)
        ));
    }
    if let Some(value) = context.selected_text.as_deref().filter(|v| !v.is_empty()) {
        let bounded: String = value.chars().take(16_000).collect();
        lines.push(format!("Selected code:\n```\n{bounded}\n```"));
    }
    if lines.is_empty() {
        return prompt;
    }
    format!(
        "{prompt}\n\n<medousa_code_context>\n{}\n</medousa_code_context>",
        lines.join("\n")
    )
}

fn prompt_with_forge_workspace_policy(prompt: String, attached_checkout: bool) -> String {
    if !attached_checkout {
        return prompt;
    }
    format!(
        "{prompt}\n\n<medousa_workspace_policy>\nThis assignment edits the current checkout in place. Inspect the working tree and index and preserve unrelated files and existing staged changes.\n</medousa_workspace_policy>"
    )
}

fn bounded_trimmed(value: &str, max_chars: usize) -> String {
    value.trim().chars().take(max_chars).collect()
}

/// Clone the live session out of the registry, mutate its forge binding, and
/// write it back under the write lock.
async fn update_registry_forge(
    agent_session_id: &str,
    work_id: Option<medousa_forge::model::WorkId>,
    lease: Option<medousa_forge::model::ExecutionLease>,
) {
    let mut guard = AGENT_SESSIONS.write().await;
    if let Some(live) = guard.by_agent_session.get_mut(agent_session_id) {
        live.forge_work_id = work_id;
        live.forge_lease = lease;
    }
}

async fn publish_agent_pump_error(state: &AppState, live: &LiveAgentSession, message: &str) {
    if let Err(error) = persist_peer_terminal(
        live,
        medousa_types::coordination::PeerAssignmentOutcome::Failed,
        message.to_string(),
    )
    .await
    {
        tracing::warn!(error = %error, "peer terminal receipt not acknowledged");
    }
    let entry = {
        state
            .interactive_turn_streams
            .read()
            .await
            .get(&live.agent_session_id)
            .cloned()
    };
    if let Some(entry) = entry {
        publish_agent_event(
            &entry,
            &live.agent_session_id,
            &live.session_id,
            &live.runtime,
            "error",
            "error",
            message,
            true,
            None,
            None,
        )
        .await;
        entry.channel.mark_closed();
    }
    publish_acp_terminal(
        AcpTerminalKind::Failed,
        &live.session_id,
        Some(&live.agent_session_id),
        &live.agent_session_id,
        &live.runtime,
        message,
        json!({ "error": message }),
    )
    .await;
}

/// Operator decisions and long terminal waits must not suspend Forge custody
/// checks. The future is dropped as soon as cancellation or fencing wins.
async fn await_with_agent_custody<F, T>(
    state: &AppState,
    live: &LiveAgentSession,
    future: F,
) -> anyhow::Result<T>
where
    F: std::future::Future<Output = T>,
{
    if *live.cancelled.lock().await {
        anyhow::bail!("agent session cancelled");
    }
    if let Some(lease) = live.forge_lease.as_ref() {
        admit_agent_lease(state, lease, |forge, lease| {
            acp_forge_adapter::AcpForgeAdapter::new(forge).heartbeat(lease)
        })
        .await
        .map_err(|error| anyhow::anyhow!("Forge workspace authority changed: {error}"))?;
    }
    tokio::pin!(future);
    let period = std::time::Duration::from_secs(15);
    let mut heartbeat = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cancellation = tokio::time::interval(std::time::Duration::from_millis(100));
    cancellation.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            result = &mut future => {
                if *live.cancelled.lock().await {
                    anyhow::bail!("agent session cancelled");
                }
                return Ok(result);
            }
            _ = cancellation.tick() => {
                if *live.cancelled.lock().await {
                    anyhow::bail!("agent session cancelled");
                }
            }
            _ = heartbeat.tick() => {
                if let Some(lease) = live.forge_lease.as_ref() {
                    admit_agent_lease(state, lease, |forge, lease| {
                        acp_forge_adapter::AcpForgeAdapter::new(forge).heartbeat(lease)
                    })
                    .await
                    .map_err(|error| anyhow::anyhow!("Forge workspace authority changed: {error}"))?;
                }
            }
        }
    }
}

async fn run_prompt_pump(
    state: AppState,
    live: LiveAgentSession,
    prompt: String,
) -> anyhow::Result<()> {
    let entry = state
        .interactive_turn_streams
        .read()
        .await
        .get(&live.agent_session_id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("stream missing"))?;

    publish_agent_event(
        &entry,
        &live.agent_session_id,
        &live.session_id,
        &live.runtime,
        "status",
        "running",
        "working",
        false,
        None,
        None,
    )
    .await;

    // Forge lease begins on the first prompt of a bound session.
    let mut live = live;
    if let (Some(work_id), None) = (live.forge_work_id.clone(), live.forge_lease.clone()) {
        let forge = state.forge.clone();
        let start_live = live.clone();
        let start_work = work_id.clone();
        let begun = admit_agent_blocking(&state, move || {
            let wire = start_live
                .acp_wire_session_id
                .clone()
                .unwrap_or_else(|| start_live.acp_session_id.0.clone());
            let ctx = acp_forge_adapter::AcpForgeContext {
                agent_session_id: &start_live.agent_session_id,
                acp_session_id: &wire,
                chat_session_id: &start_live.session_id,
                runtime: &start_live.runtime,
                pid: None,
            };
            acp_forge_adapter::AcpForgeAdapter::new(&forge).begin_attempt(&start_work, &ctx)
        })
        .await?;
        match begun {
            Ok((_item, lease)) => {
                live.forge_lease = Some(lease.clone());
                update_registry_forge(&live.agent_session_id, Some(work_id), Some(lease)).await;
            }
            Err(err) => {
                tracing::warn!(error = %err, work_id = %work_id, "forge begin_attempt failed");
                publish_agent_event(
                    &entry,
                    &live.agent_session_id,
                    &live.session_id,
                    &live.runtime,
                    "error",
                    "error",
                    &format!("forge lease begin failed: {err}"),
                    true,
                    None,
                    None,
                )
                .await;
                entry.channel.mark_closed();
                return Err(anyhow::anyhow!("forge begin_attempt: {err}"));
            }
        }
    }
    let mut last_heartbeat = std::time::Instant::now();
    let provider_prompt = match live.forge_work_id.as_ref() {
        Some(work_id) => {
            let forge = state.forge.clone();
            let work_id = work_id.clone();
            let prompt = prompt.clone();
            admit_agent_blocking(&state, move || {
                let item = forge.load(&work_id)?;
                Ok::<_, medousa_forge::error::ForgeError>(prompt_with_forge_workspace_policy(
                    prompt,
                    item.uses_attached_checkout(),
                ))
            })
            .await??
        }
        None => prompt.clone(),
    };

    if let Some(lease) = live.forge_lease.as_ref() {
        let length = provider_prompt.len();
        admit_agent_lease(&state, lease, move |forge, lease| {
            acp_forge_adapter::AcpForgeAdapter::new(forge).record_prompt(lease, length)
        })
        .await?;
    }

    // Durable transcript (Synara/T3 reopen gap). SSE path unchanged.
    crate::daemon::acp_turn_persist::persist_user_prompt(&live.session_id, &prompt).await?;
    let mut persist = crate::daemon::acp_turn_persist::AcpPromptPersistState::new();

    ACP_CLIENT
        .prompt(&live.acp_session_id, &provider_prompt)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;

    loop {
        if *live.cancelled.lock().await {
            break;
        }
        if let Some(lease) = live.forge_lease.as_ref()
            && last_heartbeat.elapsed() >= std::time::Duration::from_secs(15)
        {
            if let Err(err) = admit_agent_lease(&state, lease, |forge, lease| {
                acp_forge_adapter::AcpForgeAdapter::new(forge).heartbeat(lease)
            })
            .await
            {
                return Err(anyhow::anyhow!("Forge workspace authority changed: {err}"));
            } else {
                last_heartbeat = std::time::Instant::now();
            }
        }
        let event = ACP_CLIENT.next_event(&live.acp_session_id).await?;
        if *live.cancelled.lock().await {
            break;
        }
        let Some(event) = event else {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            continue;
        };
        persist.observe(&event);
        match event {
            AcpEvent::MessageDelta { text } => {
                publish_agent_event(
                    &entry,
                    &live.agent_session_id,
                    &live.session_id,
                    &live.runtime,
                    "content_delta",
                    "streaming",
                    "",
                    false,
                    Some(text),
                    None,
                )
                .await;
            }
            AcpEvent::ReasoningDelta { text } => {
                publish_agent_reasoning_event(&entry, &live.agent_session_id, &live.runtime, text)
                    .await;
            }
            AcpEvent::MessageDone { text } => {
                publish_agent_event(
                    &entry,
                    &live.agent_session_id,
                    &live.session_id,
                    &live.runtime,
                    "assistant_message",
                    "streaming",
                    &text,
                    false,
                    None,
                    Some(text.clone()),
                )
                .await;
            }
            AcpEvent::ToolCall { id, name, input } => {
                if let Some(lease) = live.forge_lease.as_ref() {
                    let tool_name = name.clone();
                    let tool_id = id.clone();
                    admit_agent_lease(&state, lease, move |forge, lease| {
                        acp_forge_adapter::AcpForgeAdapter::new(forge)
                            .record_tool(lease, &tool_name, &tool_id)
                    })
                    .await?;
                }
                publish_agent_tool_event(&entry, &live, id, name, input).await;
            }
            AcpEvent::PermissionRequest {
                id,
                summary,
                options,
            } => {
                let record =
                    agent_permission_request_store().create(CreateAgentPermissionRequest {
                        agent_session_id: live.agent_session_id.clone(),
                        session_id: live.session_id.clone(),
                        runtime: live.runtime.clone(),
                        summary: summary.clone(),
                        options,
                    });
                publish_permission_event(
                    &entry,
                    &live,
                    &record.request_id,
                    &summary,
                    &record.options,
                )
                .await;
                let resolution = await_with_agent_custody(
                    &state,
                    &live,
                    agent_permission_request_store().wait_for_resolution(&record.request_id),
                )
                .await?
                .unwrap_or(PermissionResolution::Denied);
                let approved = match &resolution {
                    PermissionResolution::Selected(id) => !record
                        .options
                        .iter()
                        .any(|option| option.option_id == *id && option.kind.starts_with("reject")),
                    PermissionResolution::Approved => true,
                    PermissionResolution::Denied => false,
                };
                let response = match resolution {
                    PermissionResolution::Selected(option_id) => {
                        ACP_CLIENT
                            .respond_permission_choice(&live.acp_session_id, &id, Some(&option_id))
                            .await
                    }
                    PermissionResolution::Approved => {
                        ACP_CLIENT
                            .respond_permission(&live.acp_session_id, &id, true)
                            .await
                    }
                    PermissionResolution::Denied => {
                        ACP_CLIENT
                            .respond_permission_choice(&live.acp_session_id, &id, None)
                            .await
                    }
                };
                if let Err(err) = response {
                    tracing::warn!(
                        error = %err,
                        acp_permission_id = %id,
                        "failed to reply to ACP permission request"
                    );
                }
                let msg = if approved {
                    "permission approved"
                } else {
                    "permission denied"
                };
                publish_agent_event(
                    &entry,
                    &live.agent_session_id,
                    &live.session_id,
                    &live.runtime,
                    "status",
                    "permission_resolved",
                    msg,
                    false,
                    None,
                    None,
                )
                .await;
            }
            AcpEvent::ClientRequest { id, method, params } => {
                let needs_approval =
                    matches!(method.as_str(), "terminal/create" | "fs/write_text_file");
                let approved = if needs_approval {
                    let summary = format!(
                        "Allow agent {method}: {}?",
                        bounded_trimmed(&params.to_string(), 1000)
                    );
                    let record =
                        agent_permission_request_store().create(CreateAgentPermissionRequest {
                            agent_session_id: live.agent_session_id.clone(),
                            session_id: live.session_id.clone(),
                            runtime: live.runtime.clone(),
                            summary: summary.clone(),
                            options: Vec::new(),
                        });
                    publish_permission_event(&entry, &live, &record.request_id, &summary, &[])
                        .await;
                    matches!(
                        await_with_agent_custody(
                            &state,
                            &live,
                            agent_permission_request_store()
                                .wait_for_resolution(&record.request_id),
                        )
                        .await?,
                        Ok(PermissionResolution::Approved)
                    )
                } else {
                    true
                };
                let result = if approved {
                    await_with_agent_custody(
                        &state,
                        &live,
                        super::agent_client_requests::handle(
                            &state,
                            &live.agent_session_id,
                            &live.cwd,
                            &method,
                            params,
                            &live.cancelled,
                        ),
                    )
                    .await?
                } else {
                    Err("operator declined the agent request".to_string())
                };
                ACP_CLIENT
                    .respond_client_request(&live.acp_session_id, id, result)
                    .await?;
            }
            AcpEvent::Error { message } => {
                agent_permission_request_store().deny_for_session(&live.agent_session_id);
                super::agent_client_requests::cleanup(&state, &live.agent_session_id).await;
                crate::daemon::acp_turn_persist::persist_assistant_if_needed(
                    &live.session_id,
                    &mut persist,
                    Some("error"),
                )
                .await?;
                persist_peer_terminal(
                    &live,
                    medousa_types::coordination::PeerAssignmentOutcome::Failed,
                    message.clone(),
                )
                .await?;
                if let Some(lease) = live.forge_lease.as_ref() {
                    let failure = message.clone();
                    match admit_agent_lease(&state, lease, move |forge, lease| {
                        acp_forge_adapter::AcpForgeAdapter::new(forge).fail_attempt(lease, &failure)
                    })
                    .await
                    {
                        Ok(_) => {
                            update_registry_forge(
                                &live.agent_session_id,
                                live.forge_work_id.clone(),
                                None,
                            )
                            .await;
                            live.forge_lease = None;
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "forge fail_attempt on ACP error");
                        }
                    }
                }
                publish_agent_event(
                    &entry,
                    &live.agent_session_id,
                    &live.session_id,
                    &live.runtime,
                    "error",
                    "error",
                    &message,
                    false,
                    None,
                    None,
                )
                .await;
                publish_acp_terminal(
                    AcpTerminalKind::Failed,
                    &live.session_id,
                    Some(&live.agent_session_id),
                    &live.agent_session_id,
                    &live.runtime,
                    &message,
                    json!({ "error": message }),
                )
                .await;
                break;
            }
            AcpEvent::Done => {
                // Verify the workspace before accepting the result. Interactive sessions
                // keep custody across prompts. Delegated sessions return it after persistence.
                crate::daemon::acp_turn_persist::persist_assistant_if_needed(
                    &live.session_id,
                    &mut persist,
                    None,
                )
                .await?;
                if let Some(lease) = live.forge_lease.as_ref()
                    && let Err(err) = admit_agent_lease(&state, lease, |forge, lease| {
                        acp_forge_adapter::AcpForgeAdapter::new(forge).heartbeat(lease)
                    })
                    .await
                {
                    return Err(anyhow::anyhow!("Forge workspace authority changed: {err}"));
                }
                persist_peer_terminal(
                    &live,
                    medousa_types::coordination::PeerAssignmentOutcome::Completed,
                    persist.result_text(),
                )
                .await?;
                if live.delegated_work_id.lock().await.is_some()
                    && let Some(lease) = live.forge_lease.as_ref()
                {
                    if let Err(error) = admit_agent_lease(&state, lease, |forge, lease| {
                        forge.return_attempt(lease, &medousa_forge::forge::Forge::system_actor())
                    })
                    .await
                    {
                        tracing::warn!(%error, agent_session_id = %live.agent_session_id, "completed worker lease pending reconciliation");
                    } else {
                        update_registry_forge(
                            &live.agent_session_id,
                            live.forge_work_id.clone(),
                            None,
                        )
                        .await;
                    }
                }
                publish_agent_event(
                    &entry,
                    &live.agent_session_id,
                    &live.session_id,
                    &live.runtime,
                    "done",
                    "completed",
                    "agent prompt complete",
                    true,
                    None,
                    None,
                )
                .await;
                publish_acp_terminal(
                    AcpTerminalKind::Completed,
                    &live.session_id,
                    Some(&live.agent_session_id),
                    &live.agent_session_id,
                    &live.runtime,
                    "agent prompt complete",
                    json!({}),
                )
                .await;
                break;
            }
        }
    }
    Ok(())
}

async fn publish_external_event(entry: &TurnStreamEntry, event: InteractiveTurnStreamEvent) {
    if let Err(error) = super::agent_stream::publish(entry, event).await {
        tracing::error!(%error, "external agent stream publication failed");
        entry.channel.mark_closed();
    }
}

async fn publish_permission_event(
    entry: &TurnStreamEntry,
    live: &LiveAgentSession,
    permission_request_id: &str,
    summary: &str,
    options: &[medousa_types::AgentPermissionOption],
) {
    let event = InteractiveTurnStreamEvent {
        turn_id: live.agent_session_id.clone(),
        seq: 0,
        event_type: "permission_request".into(),
        phase: "permission".into(),
        message: summary.to_string(),
        content_delta: None,
        reasoning_delta: None,
        reaction: None,
        final_text: None,
        tool_names: None,
        response_provider: None,
        response_model: None,
        terminal: false,
        emitted_at_utc: Utc::now(),
        budget_request_id: None,
        requested_rounds: None,
        work_id: None,
        tool_run_id: None,
        tool_name: None,
        tool_status: None,
        tool_input_summary: None,
        tool_input_params: None,
        tool_output_summary: None,
        tool_round: None,
        tool_artifact_refs: None,
        ui_artifact: None,
        previous_artifact_id: None,
        root_artifact_id: None,
        ui_scene: None,
        operator_message: Some(summary.to_string()),
        debug_message: None,
        browser_session_id: None,
        browser_challenge_url: None,
        context_usage: None,
        permission_request_id: Some(permission_request_id.to_string()),
        permission_options: Some(options.to_vec()),
        agent_session_id: Some(live.agent_session_id.clone()),
        agent_runtime: Some(live.runtime.clone()),
        secret_request_id: None,
        secret_label: None,
        secret_provider_type: None,
        secret_credential_key: None,
        secret_backend: None,
        secret_allowed_hosts: None,
    };
    publish_external_event(entry, event).await;
}

#[allow(clippy::too_many_arguments)]
async fn publish_agent_event(
    entry: &TurnStreamEntry,
    agent_session_id: &str,
    _session_id: &str,
    runtime: &str,
    event_type: &str,
    phase: &str,
    message: &str,
    terminal: bool,
    content_delta: Option<String>,
    final_text: Option<String>,
) {
    let event = agent_event(
        agent_session_id,
        runtime,
        event_type,
        phase,
        message,
        terminal,
        content_delta,
        final_text,
    );
    publish_external_event(entry, event).await;
}

#[allow(clippy::too_many_arguments)]
fn agent_event(
    agent_session_id: &str,
    runtime: &str,
    event_type: &str,
    phase: &str,
    message: &str,
    terminal: bool,
    content_delta: Option<String>,
    final_text: Option<String>,
) -> InteractiveTurnStreamEvent {
    InteractiveTurnStreamEvent {
        turn_id: agent_session_id.to_string(),
        seq: 0,
        event_type: event_type.to_string(),
        phase: phase.to_string(),
        message: message.to_string(),
        content_delta,
        reasoning_delta: None,
        reaction: None,
        final_text,
        tool_names: None,
        response_provider: None,
        response_model: None,
        terminal,
        emitted_at_utc: Utc::now(),
        budget_request_id: None,
        requested_rounds: None,
        work_id: None,
        tool_run_id: None,
        tool_name: None,
        tool_status: None,
        tool_input_summary: None,
        tool_input_params: None,
        tool_output_summary: None,
        tool_round: None,
        tool_artifact_refs: None,
        ui_artifact: None,
        previous_artifact_id: None,
        root_artifact_id: None,
        ui_scene: None,
        operator_message: None,
        debug_message: None,
        browser_session_id: None,
        browser_challenge_url: None,
        context_usage: None,
        permission_request_id: None,
        permission_options: None,
        agent_session_id: Some(agent_session_id.to_string()),
        agent_runtime: Some(runtime.to_string()),
        secret_request_id: None,
        secret_label: None,
        secret_provider_type: None,
        secret_credential_key: None,
        secret_backend: None,
        secret_allowed_hosts: None,
    }
}

async fn publish_agent_tool_event(
    entry: &TurnStreamEntry,
    live: &LiveAgentSession,
    id: String,
    name: String,
    input: serde_json::Value,
) {
    let status = input
        .get("status")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("in_progress");
    let terminal = matches!(status, "completed" | "failed" | "cancelled");
    let summary = bounded_trimmed(&input.to_string(), 2000);
    let mut event = agent_event(
        &live.agent_session_id,
        &live.runtime,
        if terminal {
            "tool_finished"
        } else {
            "tool_started"
        },
        "tool",
        &name,
        false,
        None,
        None,
    );
    event.tool_run_id = Some(id);
    event.tool_name = Some(name);
    event.tool_status = Some(
        if status == "completed" {
            "completed"
        } else if terminal {
            "failed"
        } else {
            "running"
        }
        .into(),
    );
    if terminal {
        event.tool_output_summary = Some(summary);
    } else {
        event.tool_input_summary = Some(summary);
    }
    publish_external_event(entry, event).await;
}

/// Forward an ACP thinking/reasoning trace chunk into the chat stream's
/// `reasoning_delta` channel so Home renders it in the collapsed thinking tray.
async fn publish_agent_reasoning_event(
    entry: &TurnStreamEntry,
    agent_session_id: &str,
    runtime: &str,
    text: String,
) {
    let event = InteractiveTurnStreamEvent {
        turn_id: agent_session_id.to_string(),
        seq: 0,
        event_type: "reasoning_delta".into(),
        phase: "thinking".into(),
        message: String::new(),
        content_delta: None,
        reasoning_delta: Some(text),
        reaction: None,
        final_text: None,
        tool_names: None,
        response_provider: None,
        response_model: None,
        terminal: false,
        emitted_at_utc: Utc::now(),
        budget_request_id: None,
        requested_rounds: None,
        work_id: None,
        tool_run_id: None,
        tool_name: None,
        tool_status: None,
        tool_input_summary: None,
        tool_input_params: None,
        tool_output_summary: None,
        tool_round: None,
        tool_artifact_refs: None,
        ui_artifact: None,
        previous_artifact_id: None,
        root_artifact_id: None,
        ui_scene: None,
        operator_message: None,
        debug_message: None,
        browser_session_id: None,
        browser_challenge_url: None,
        context_usage: None,
        permission_request_id: None,
        permission_options: None,
        agent_session_id: Some(agent_session_id.to_string()),
        agent_runtime: Some(runtime.to_string()),
        secret_request_id: None,
        secret_label: None,
        secret_provider_type: None,
        secret_credential_key: None,
        secret_backend: None,
        secret_allowed_hosts: None,
    };
    publish_external_event(entry, event).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unowned_test_session() -> LiveAgentSession {
        LiveAgentSession {
            agent_session_id: "agent-repeat-test".into(),
            session_id: "chat-repeat-test".into(),
            runtime: "codex".into(),
            acp_session_id: medousa_acp_client::AcpSessionId("provider-repeat-test".into()),
            acp_wire_session_id: None,
            capabilities: medousa_types::AgentRuntimeCapabilities::default(),
            peer_owned: false,
            launch_catalog: Arc::new(serde_json::Value::Null),
            cwd: ".".into(),
            cancelled: Arc::new(Mutex::new(false)),
            forge_work_id: None,
            forge_lease: None,
            peer_receipt: Arc::new(Mutex::new(None)),
            delegated_work_id: Arc::new(Mutex::new(None)),
            peer_terminal: Arc::new(Mutex::new(None)),
            peer_prompt_started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            prompt_in_flight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    #[tokio::test]
    async fn reused_chat_session_retains_each_prompts_distinct_completed_result() {
        use medousa_types::coordination::PeerAssignmentOutcome;
        let live = unowned_test_session();
        let first = reserve_agent_prompt(&live).await.unwrap();
        persist_peer_terminal(
            &live,
            PeerAssignmentOutcome::Completed,
            "first answer".into(),
        )
        .await
        .unwrap();
        drop(first);
        // Completion remains adoptable until another prompt is admitted.
        assert_eq!(
            live.peer_terminal.lock().await.as_ref().unwrap().1,
            "first answer"
        );
        let second = reserve_agent_prompt(&live).await.unwrap();
        assert!(live.peer_terminal.lock().await.is_none());
        persist_peer_terminal(
            &live,
            PeerAssignmentOutcome::Completed,
            "second answer".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            live.peer_terminal.lock().await.as_ref().unwrap().1,
            "second answer"
        );
        assert!(!*live.cancelled.lock().await);
        drop(second);
    }

    #[tokio::test]
    async fn conflicting_terminals_within_one_prompt_are_still_rejected() {
        use medousa_types::coordination::PeerAssignmentOutcome;
        let live = unowned_test_session();
        let _prompt = reserve_agent_prompt(&live).await.unwrap();
        persist_peer_terminal(&live, PeerAssignmentOutcome::Completed, "answer".into())
            .await
            .unwrap();
        let error = persist_peer_terminal(&live, PeerAssignmentOutcome::Failed, "failure".into())
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("conflicting terminal observations")
        );
        assert_eq!(
            live.peer_terminal.lock().await.as_ref().unwrap().1,
            "answer"
        );
    }

    #[tokio::test]
    async fn rejected_concurrent_prompt_cannot_clear_the_current_terminal() {
        use medousa_types::coordination::PeerAssignmentOutcome;
        let live = unowned_test_session();
        let _prompt = reserve_agent_prompt(&live).await.unwrap();
        persist_peer_terminal(&live, PeerAssignmentOutcome::Completed, "answer".into())
            .await
            .unwrap();
        assert_eq!(
            reserve_agent_prompt(&live).await.unwrap_err().0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            live.peer_terminal.lock().await.as_ref().unwrap().1,
            "answer"
        );
    }

    #[tokio::test]
    async fn adopting_a_completed_ordinary_prompt_preserves_one_shot_custody() {
        use medousa_types::coordination::PeerAssignmentOutcome;
        let live = unowned_test_session();
        let prompt = reserve_agent_prompt(&live).await.unwrap();
        persist_peer_terminal(
            &live,
            PeerAssignmentOutcome::Completed,
            "adopted answer".into(),
        )
        .await
        .unwrap();
        drop(prompt);
        *live.delegated_work_id.lock().await = Some("delegated-work".into());
        let rejected = reserve_agent_prompt(&live).await.unwrap_err();
        assert_eq!(rejected.0, StatusCode::CONFLICT);
        assert!(
            rejected
                .1
                .contains("delegated peer prompt has already started")
        );
        assert_eq!(
            live.peer_terminal.lock().await.as_ref().unwrap().1,
            "adopted answer"
        );
        assert!(
            !live
                .prompt_in_flight
                .load(std::sync::atomic::Ordering::Acquire)
        );
    }

    #[tokio::test]
    async fn closing_completed_session_preserves_its_prompt_receipt() {
        use medousa_types::coordination::PeerAssignmentOutcome;
        let live = unowned_test_session();
        let prompt = reserve_agent_prompt(&live).await.unwrap();
        persist_peer_terminal(
            &live,
            PeerAssignmentOutcome::Completed,
            "finished answer".into(),
        )
        .await
        .unwrap();
        drop(prompt);
        *live.cancelled.lock().await = true;
        let terminal = terminal_for_session_close(&live).await;
        assert_eq!(
            terminal,
            (PeerAssignmentOutcome::Completed, "finished answer".into())
        );
        persist_saved_peer_terminal(&live, terminal.clone())
            .await
            .unwrap();
        assert_eq!(*live.peer_terminal.lock().await, Some(terminal));
        assert_eq!(
            reserve_agent_prompt(&live).await.unwrap_err().0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            live.peer_terminal.lock().await.as_ref().unwrap().0,
            PeerAssignmentOutcome::Completed
        );
    }

    #[tokio::test]
    async fn closing_active_session_records_cancelled_and_rejects_late_done() {
        use medousa_types::coordination::PeerAssignmentOutcome;
        let live = unowned_test_session();
        let _prompt = reserve_agent_prompt(&live).await.unwrap();
        *live.cancelled.lock().await = true;
        let terminal = terminal_for_session_close(&live).await;
        assert_eq!(terminal.0, PeerAssignmentOutcome::Cancelled);
        persist_saved_peer_terminal(&live, terminal.clone())
            .await
            .unwrap();
        assert!(
            persist_peer_terminal(
                &live,
                PeerAssignmentOutcome::Completed,
                "late answer".into()
            )
            .await
            .is_err()
        );
        assert_eq!(*live.peer_terminal.lock().await, Some(terminal));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_done_and_session_close_retain_exactly_the_first_terminal() {
        use medousa_types::coordination::PeerAssignmentOutcome;
        for _ in 0..32 {
            let live = unowned_test_session();
            let _prompt = reserve_agent_prompt(&live).await.unwrap();
            let barrier = Arc::new(tokio::sync::Barrier::new(3));
            let done_live = live.clone();
            let done_barrier = barrier.clone();
            let done = tokio::spawn(async move {
                done_barrier.wait().await;
                persist_peer_terminal(
                    &done_live,
                    PeerAssignmentOutcome::Completed,
                    "racing answer".into(),
                )
                .await
            });
            let close_live = live.clone();
            let close_barrier = barrier.clone();
            let close = tokio::spawn(async move {
                close_barrier.wait().await;
                *close_live.cancelled.lock().await = true;
                terminal_for_session_close(&close_live).await
            });
            barrier.wait().await;
            let (done, close) = tokio::join!(done, close);
            let done = done.unwrap();
            let close = close.unwrap();
            let saved = live.peer_terminal.lock().await.clone().unwrap();
            assert_eq!(saved, close);
            if done.is_ok() {
                assert_eq!(
                    saved,
                    (PeerAssignmentOutcome::Completed, "racing answer".into())
                );
            } else {
                assert_eq!(saved.0, PeerAssignmentOutcome::Cancelled);
            }
        }
    }

    #[tokio::test]
    async fn session_close_publishes_saved_completion_before_closing_the_stream() {
        use medousa_engine::{Principal, TurnEnvelope, TurnEventLog};
        use medousa_types::coordination::PeerAssignmentOutcome;
        use medousa_types::{TurnCompletionOutcomeV3, TurnStreamEventV3};
        let mut live = unowned_test_session();
        live.agent_session_id = format!("agent-close-race-{}", Uuid::new_v4());
        let root = tempfile::tempdir().unwrap();
        let entry = TurnStreamEntry {
            log: Arc::new(
                TurnEventLog::open_in(
                    root.path(),
                    TurnEnvelope::new(&live.agent_session_id, Principal::operator()),
                )
                .unwrap(),
            ),
            channel: crate::turn_event_channel::TurnEventChannel::new(32),
        };
        publish_agent_event(
            &entry,
            &live.agent_session_id,
            &live.session_id,
            &live.runtime,
            "status",
            "running",
            "working",
            false,
            None,
            None,
        )
        .await;
        publish_agent_event(
            &entry,
            &live.agent_session_id,
            &live.session_id,
            &live.runtime,
            "content_delta",
            "streaming",
            "",
            false,
            Some("finished answer".into()),
            None,
        )
        .await;
        persist_peer_terminal(
            &live,
            PeerAssignmentOutcome::Completed,
            "finished answer".into(),
        )
        .await
        .unwrap();
        // The provider has saved completion, but its Done callback has not yet
        // reached the stream when the user closes this idle transport.
        let terminal = terminal_for_session_close(&live).await;
        publish_session_close_terminal(&entry, &live, &terminal).await;
        let completed_fence = entry.log.replay_fence();
        // Publishing the same terminal again is harmless if the pump won too.
        publish_session_close_terminal(&entry, &live, &terminal).await;
        assert_eq!(entry.log.replay_fence(), completed_fence);
        entry.channel.mark_closed();
        super::super::agent_stream::release(&live.agent_session_id).await;
        let replay = entry.log.snapshot_since(0);
        let completed = replay
            .iter()
            .filter_map(|record| match record.stream_event_v3.as_ref()? {
                TurnStreamEventV3::TurnCompleted {
                    outcome,
                    aggregate_text,
                    ..
                } => Some((outcome, aggregate_text.as_str())),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            completed,
            [(&TurnCompletionOutcomeV3::Completed, "finished answer")]
        );
    }

    #[test]
    fn concurrent_prompts_are_rejected_without_releasing_the_first_reservation() {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let first = PromptReservation::acquire(&flag).unwrap();
        let rejected = PromptReservation::acquire(&flag).unwrap_err();
        assert_eq!(rejected.0, StatusCode::CONFLICT);
        assert!(flag.load(std::sync::atomic::Ordering::Acquire));
        drop(first);
        let next = PromptReservation::acquire(&flag).unwrap();
        drop(next);
        assert!(!flag.load(std::sync::atomic::Ordering::Acquire));
    }

    #[tokio::test]
    async fn aborting_a_pump_task_releases_its_prompt_reservation() {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reservation = PromptReservation::acquire(&flag).unwrap();
        let task = tokio::spawn(async move {
            let _reservation = reservation;
            std::future::pending::<()>().await;
        });
        task.abort();
        let _ = task.await;
        assert!(PromptReservation::acquire(&flag).is_ok());
    }

    #[test]
    fn permission_inventory_requires_execution_administration() {
        let entries = permission_surface()
            .inventory()
            .entries()
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 6);
        assert!(entries.iter().all(|entry| {
            entry.group == RouteGroup::Administration
                && entry.required_capability == Some("admin.execute")
                && entry.rate_limit_class == RateLimitClass::Administration
        }));
    }

    #[test]
    fn code_context_is_structured_and_bounded() {
        let context = CodeIntentContext {
            project_title: Some("Keep the engineer in flow".into()),
            outcome: Some("Preserve intent across handoff".into()),
            active_path: Some("src/flow.rs".into()),
            cursor_line: Some(14),
            selection_start_line: Some(12),
            selection_end_line: Some(15),
            selected_text: Some("fn handoff() {}".into()),
            open_files: vec!["src/flow.rs".into(), "src/lib.rs".into()],
            diagnostics: vec!["line 14: unused result".into()],
            ..CodeIntentContext::default()
        };

        let prompt = prompt_with_code_context("Fix this".into(), Some(&context));
        assert!(prompt.starts_with("Fix this\n\n<medousa_code_context>"));
        assert!(prompt.contains("Current location: src/flow.rs:12-15"));
        assert!(prompt.contains("Open files: src/flow.rs, src/lib.rs"));
        assert!(prompt.contains("Relevant issues:\n- line 14: unused result"));
        assert!(prompt.ends_with("</medousa_code_context>"));
    }

    #[test]
    fn empty_code_context_does_not_change_prompt() {
        assert_eq!(
            prompt_with_code_context("Keep going".into(), Some(&CodeIntentContext::default())),
            "Keep going"
        );
    }

    #[test]
    fn attached_checkout_policy_is_explicit_and_isolated_prompts_stay_unchanged() {
        let prompt = prompt_with_forge_workspace_policy("Fix this".into(), true);
        assert!(prompt.starts_with("Fix this\n\n<medousa_workspace_policy>"));
        assert!(prompt.contains("edits the current checkout in place"));
        assert!(prompt.ends_with("</medousa_workspace_policy>"));
        assert_eq!(
            prompt_with_forge_workspace_policy("Fix this".into(), false),
            "Fix this"
        );
    }

    #[test]
    fn agent_commands_normalize_session_and_runtime_identifiers() {
        let raw_prompt = "  Fix the provider handoff.  \n";
        let command = CreateAgentSessionCommand::try_from(CreateAgentSessionRequest {
            session_id: " chat-1 ".to_string(),
            runtime: " codex ".to_string(),
            prompt: Some(raw_prompt.to_string()),
            cwd: Some(" /worktree ".to_string()),
            command: Some(" codex-cli ".to_string()),
            args: Some(vec!["--resume".to_string()]),
            surface: None,
            work_id: Some(" work-1 ".to_string()),
            resume_provider_token: Some(" token-1 ".to_string()),
            code_context: Some(CodeIntentContext::default()),
        })
        .expect("agent session command");
        assert_eq!(command.session_id.as_str(), "chat-1");
        assert_eq!(command.runtime.as_str(), "codex");
        assert_eq!(
            command.prompt.as_ref().map(RequiredContent::as_str),
            Some(raw_prompt)
        );
        assert_eq!(
            command.cwd.as_ref().map(TrimmedText::as_str),
            Some("/worktree")
        );
        assert_eq!(
            command.work_id.as_ref().map(TrimmedText::as_str),
            Some("work-1")
        );

        let prompt = AgentSessionPromptCommand::try_from(AgentSessionPromptRequest {
            prompt: raw_prompt.to_string(),
            code_context: None,
        })
        .expect("prompt command");
        assert_eq!(prompt.prompt.as_str(), raw_prompt);
    }

    #[test]
    fn agent_commands_reject_blank_required_values() {
        let runtime_error = CreateAgentSessionCommand::try_from(CreateAgentSessionRequest {
            session_id: "chat-1".to_string(),
            runtime: "unknown".to_string(),
            prompt: None,
            cwd: None,
            command: None,
            args: None,
            surface: None,
            work_id: None,
            resume_provider_token: None,
            code_context: None,
        })
        .expect_err("unknown runtime should fail");
        assert!(runtime_error.contains("unknown runtime"));

        let prompt_error = AgentSessionPromptCommand::try_from(AgentSessionPromptRequest {
            prompt: " \n\t".to_string(),
            code_context: None,
        })
        .expect_err("blank prompt should fail");
        assert_eq!(prompt_error, "prompt is required");
    }

    #[test]
    fn coder_external_agents_require_a_project_binding() {
        assert!(coder_session_missing_project(AgentModeId::Coder, false));
        assert!(!coder_session_missing_project(AgentModeId::Coder, true));
        assert!(!coder_session_missing_project(AgentModeId::General, false));
    }
}
