//! HTTP/WS surface for the session host.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use medousa_forge::{
    execution::{ExecutionClass, ForgeExecutionService},
    forge::Forge,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower_http::cors::CorsLayer;

use crate::session::{SessionId, SessionManager, SessionMeta, SessionRootKind};
use crate::{ENGINE_API_REVISION, ENGINE_NAME, ENGINE_VERSION};

#[derive(Clone)]
pub struct SessionHostConfig {
    pub bind: SocketAddr,
    pub workspace_root: PathBuf,
    /// Additional allowed cwd roots. The workspace root is always allowed.
    pub allowed_roots: Vec<PathBuf>,
    /// Daemon-owned Forge store. Required only for attached-checkout sessions.
    pub forge_root: Option<PathBuf>,
    /// Daemon-owned SSH state directory; never a generic shell cwd grant.
    pub ssh_root: Option<PathBuf>,
}

#[derive(Clone)]
pub struct SessionHostState {
    pub config: SessionHostConfig,
    pub manager: Arc<SessionManager>,
    pub started: Instant,
    forge_execution: Arc<ForgeExecutionService>,
}

impl SessionHostState {
    pub fn new(config: SessionHostConfig) -> Self {
        Self {
            manager: SessionManager::new(config.workspace_root.clone()),
            config,
            started: Instant::now(),
            forge_execution: Arc::new(ForgeExecutionService::new()),
        }
    }

    fn effective_allowed_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.config.workspace_root.clone()];
        for root in &self.config.allowed_roots {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        roots
    }

    pub fn cwd_allowed(&self, path: &std::path::Path) -> bool {
        let Ok(canon) = path.canonicalize() else {
            return false;
        };
        self.effective_allowed_roots()
            .iter()
            .filter_map(|root| root.canonicalize().ok())
            .any(|root| canon.starts_with(root))
    }

    async fn resolve_session_cwd(
        &self,
        cwd: PathBuf,
        work_id: Option<String>,
    ) -> Result<PathBuf, String> {
        let state = self.clone();
        self.forge_execution
            .run(ExecutionClass::RepositoryMetadata, 16 * 1024, move || {
                if state.cwd_allowed(&cwd) {
                    return Ok(cwd.canonicalize()?);
                }
                if let (Some(forge_root), Some(work_id)) = (&state.config.forge_root, work_id) {
                    return Ok(Forge::open(forge_root)?
                        .workspace_shell_context(&work_id.into(), Some(&cwd))?
                        .cwd);
                }
                Err(medousa_forge::error::ForgeError::EnvironmentDrift(format!(
                    "cwd not allowed: {}",
                    cwd.display()
                )))
            })
            .await
            .map_err(|error| error.to_string())
    }

    async fn workspace_shell_context(
        &self,
        work_id: String,
        cwd: Option<PathBuf>,
    ) -> Result<medousa_forge::forge::WorkspaceShellContext, String> {
        let forge_root = self.config.forge_root.clone();
        self.forge_execution
            .run(ExecutionClass::RepositoryMetadata, 16 * 1024, move || {
                let forge_root = forge_root.ok_or_else(|| {
                    medousa_forge::error::ForgeError::EnvironmentDrift(
                        "project shells require the workshop's Forge store".into(),
                    )
                })?;
                Forge::open(forge_root)?.workspace_shell_context(&work_id.into(), cwd.as_deref())
            })
            .await
            .map_err(|error| error.to_string())
    }
}

#[derive(Serialize)]
pub struct HealthResponse {
    pub name: String,
    pub version: String,
    pub api_revision: u32,
    pub uptime_secs: u64,
    pub active_sessions: usize,
    pub resources: crate::session::SessionResources,
    pub workspace_root: String,
    pub allowed_roots: Vec<String>,
    pub forge_root: Option<PathBuf>,
    pub ssh_root: Option<PathBuf>,
}

#[derive(Deserialize)]
pub struct CreateSessionBody {
    #[serde(default)]
    pub turn_owner: Option<PathBuf>,
    #[serde(default)]
    pub work_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// When present, host this command directly in the PTY instead of spawning a shell.
    #[serde(default)]
    pub argv: Option<Vec<String>>,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSshSessionBody {
    argv: Vec<String>,
    #[serde(default = "default_cols")]
    cols: u16,
    #[serde(default = "default_rows")]
    rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateWorkspaceSessionBody {
    work_id: String,
    cwd: Option<String>,
    #[serde(default = "default_cols")]
    cols: u16,
    #[serde(default = "default_rows")]
    rows: u16,
}

#[derive(Serialize)]
pub struct CreateSessionResponse {
    pub ok: bool,
    pub session_id: String,
    pub cwd: String,
    pub root_kind: String,
    pub work_id: Option<String>,
    pub argv: Vec<String>,
    pub ws_path: String,
    pub cols: u16,
    pub rows: u16,
    pub message: String,
}

fn default_cols() -> u16 {
    80
}

fn default_rows() -> u16 {
    24
}

pub fn app(state: SessionHostState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route(
            "/v1/sessions/shell",
            get(list_sessions).post(create_session),
        )
        .route(
            "/v1/sessions/workspace-shell",
            post(create_workspace_session),
        )
        .route("/v1/sessions/ssh", post(create_ssh_session))
        .route("/v1/sessions/shell/{id}", get(session_ws))
        .route("/v1/sessions/shell/{id}/signal", post(signal_session))
        .layer(CorsLayer::permissive())
        .with_state(Arc::new(state))
}

pub async fn serve(state: SessionHostState) -> anyhow::Result<()> {
    let addr = state.config.bind;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "medousa-session host listening");
    axum::serve(listener, app(state)).await?;
    Ok(())
}

async fn health(State(state): State<Arc<SessionHostState>>) -> Json<HealthResponse> {
    Json(HealthResponse {
        name: ENGINE_NAME.into(),
        version: ENGINE_VERSION.into(),
        api_revision: ENGINE_API_REVISION,
        uptime_secs: state.started.elapsed().as_secs(),
        active_sessions: state.manager.list().await.len(),
        resources: state.manager.resources().await,
        workspace_root: state.config.workspace_root.display().to_string(),
        allowed_roots: state
            .effective_allowed_roots()
            .iter()
            .map(|p| p.display().to_string())
            .collect(),
        forge_root: state.config.forge_root.clone(),
        ssh_root: state.config.ssh_root.clone(),
    })
}

fn meta_json(m: &SessionMeta) -> Value {
    json!({
        "session_id": m.session_id.as_str(),
        "cwd": m.cwd.display().to_string(),
        "root_kind": match m.root_kind {
            SessionRootKind::Scripts => "scripts",
            SessionRootKind::Forge => "forge",
            SessionRootKind::Workspace => "workspace",
            SessionRootKind::Ssh => "ssh",
        },
        "work_id": m.work_id,
        "argv": m.argv,
    })
}

async fn list_sessions(State(state): State<Arc<SessionHostState>>) -> Json<Value> {
    let mut sessions = Vec::new();
    for meta in state.manager.list().await {
        let mut value = meta_json(&meta);
        if let Some(session) = state.manager.get(&meta.session_id).await {
            value["exited"] = json!(session.exited());
            value["exit_code"] = json!(session.exit_code());
            value["foreground"] = json!(session.foreground());
        }
        if meta.root_kind == SessionRootKind::Workspace
            && let Some(work_id) = meta.work_id.clone()
        {
            match state
                .workspace_shell_context(work_id, Some(meta.cwd.clone()))
                .await
            {
                Ok(context) => value["workspace_context"] = json!(context),
                Err(error) => value["workspace_context_error"] = json!(error),
            }
        }
        sessions.push(value);
    }
    Json(json!({ "ok": true, "sessions": sessions }))
}

async fn create_workspace_session(
    State(state): State<Arc<SessionHostState>>,
    Json(body): Json<CreateWorkspaceSessionBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, String)> {
    let context = state
        .workspace_shell_context(body.work_id.clone(), body.cwd.map(PathBuf::from))
        .await
        .map_err(|error| (axum::http::StatusCode::FORBIDDEN, error))?;
    let session = state
        .manager
        .create_with_size(
            SessionRootKind::Workspace,
            Some(context.cwd.clone()),
            Some(body.work_id),
            body.cols,
            body.rows,
        )
        .await
        .map_err(|error| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                error.to_string(),
            )
        })?;
    let mut response = meta_json(&session.meta);
    response["ok"] = json!(true);
    response["workspace_context"] = json!(context);
    Ok(Json(response))
}

async fn create_session(
    State(state): State<Arc<SessionHostState>>,
    Json(body): Json<CreateSessionBody>,
) -> Result<Json<CreateSessionResponse>, (axum::http::StatusCode, String)> {
    let cwd = body.cwd.as_deref().map(PathBuf::from);
    let root_kind = if body.work_id.is_some() {
        SessionRootKind::Forge
    } else {
        SessionRootKind::Scripts
    };
    let cwd = state
        .resolve_session_cwd(
            cwd.unwrap_or_else(|| state.config.workspace_root.clone()),
            body.work_id.clone(),
        )
        .await
        .map_err(|error| (axum::http::StatusCode::FORBIDDEN, error))?;
    let argv = body.argv.unwrap_or_default();
    validate_hosted_argv(&argv)?;
    if let Some(owner) = body.turn_owner {
        let session = state
            .manager
            .create_turn_command(
                owner,
                root_kind,
                cwd,
                body.work_id,
                argv.clone(),
                body.cols,
                body.rows,
            )
            .await
            .map_err(|e| (axum::http::StatusCode::CONFLICT, e.to_string()))?;
        return hosted_session_response(&session, argv);
    }
    create_hosted_session(
        &state,
        root_kind,
        cwd,
        body.work_id,
        argv,
        body.cols,
        body.rows,
    )
    .await
}

fn validate_hosted_argv(argv: &[String]) -> Result<(), (axum::http::StatusCode, String)> {
    if argv.len() > 64
        || argv
            .iter()
            .any(|value| value.is_empty() || value.len() > 16 * 1024)
        || argv.iter().map(String::len).sum::<usize>() > 64 * 1024
    {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "argv is empty or exceeds the hosted-command limit".into(),
        ));
    }
    Ok(())
}

async fn create_ssh_session(
    State(state): State<Arc<SessionHostState>>,
    Json(body): Json<CreateSshSessionBody>,
) -> Result<Json<CreateSessionResponse>, (axum::http::StatusCode, String)> {
    validate_hosted_argv(&body.argv)?;
    if body.argv.first().map(String::as_str) != Some("ssh") {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "SSH sessions require the ssh program".into(),
        ));
    }
    let root = state.config.ssh_root.as_ref().ok_or((
        axum::http::StatusCode::FORBIDDEN,
        "SSH session hosting is not configured".into(),
    ))?;
    let cwd = tokio::fs::canonicalize(root).await.map_err(|error| {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            format!("SSH state directory is unavailable: {error}"),
        )
    })?;
    create_hosted_session(
        &state,
        SessionRootKind::Ssh,
        cwd,
        None,
        body.argv,
        body.cols,
        body.rows,
    )
    .await
}

async fn create_hosted_session(
    state: &SessionHostState,
    root_kind: SessionRootKind,
    cwd: PathBuf,
    work_id: Option<String>,
    argv: Vec<String>,
    cols: u16,
    rows: u16,
) -> Result<Json<CreateSessionResponse>, (axum::http::StatusCode, String)> {
    let session = state
        .manager
        .create_command_with_size(root_kind, Some(cwd), work_id, argv.clone(), cols, rows)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    hosted_session_response(&session, argv)
}

fn hosted_session_response(
    session: &crate::Session,
    argv: Vec<String>,
) -> Result<Json<CreateSessionResponse>, (axum::http::StatusCode, String)> {
    let size = session
        .size()
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(CreateSessionResponse {
        ok: true,
        session_id: session.meta.session_id.as_str().to_string(),
        cwd: session.meta.cwd.display().to_string(),
        root_kind: match session.meta.root_kind {
            SessionRootKind::Scripts => "scripts".into(),
            SessionRootKind::Forge => "forge".into(),
            SessionRootKind::Workspace => "workspace".into(),
            SessionRootKind::Ssh => "ssh".into(),
        },
        work_id: session.meta.work_id.clone(),
        argv,
        ws_path: format!("/v1/sessions/shell/{}", session.meta.session_id),
        cols: size.cols,
        rows: size.rows,
        message: "session created".into(),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientFrame {
    Stdin { data: String },
    Resize { cols: u16, rows: u16 },
}

#[derive(Debug, Default, Deserialize)]
struct SessionAttachQuery {
    /// Resume after a previously consumed output chunk.
    #[serde(default)]
    after_sequence: Option<u64>,
    /// `tail` skips retained history and starts at the current output watermark.
    #[serde(default)]
    replay: Option<String>,
}

struct AttachReplay {
    chunks: Vec<crate::session::OutputChunk>,
    last_sequence: u64,
    oldest_sequence: Option<u64>,
    replay_truncated: bool,
}

fn attach_replay(
    snapshot: Vec<crate::session::OutputChunk>,
    query: &SessionAttachQuery,
) -> AttachReplay {
    let oldest_sequence = snapshot.first().map(|chunk| chunk.sequence);
    let latest_sequence = snapshot.last().map_or(0, |chunk| chunk.sequence);

    if let Some(requested) = query.after_sequence {
        // A cursor from a replaced session host must not suppress all future output.
        let cursor_reset = requested > latest_sequence;
        let baseline = requested.min(latest_sequence);
        let replay_truncated = cursor_reset
            || oldest_sequence.is_some_and(|oldest| baseline.saturating_add(1) < oldest);
        let chunks = snapshot
            .into_iter()
            .filter(|chunk| chunk.sequence > baseline)
            .collect::<Vec<_>>();
        let last_sequence = chunks.last().map_or(baseline, |chunk| chunk.sequence);
        return AttachReplay {
            chunks,
            last_sequence,
            oldest_sequence,
            replay_truncated,
        };
    }

    if query.replay.as_deref() == Some("tail") {
        return AttachReplay {
            chunks: Vec::new(),
            last_sequence: latest_sequence,
            oldest_sequence,
            replay_truncated: false,
        };
    }

    AttachReplay {
        last_sequence: latest_sequence,
        chunks: snapshot,
        oldest_sequence,
        replay_truncated: false,
    }
}

/// How soon an attached client hears that its terminal runs something else.
const FOREGROUND_POLL: std::time::Duration = std::time::Duration::from_millis(400);

async fn session_ws(
    ws: WebSocketUpgrade,
    State(state): State<Arc<SessionHostState>>,
    Path(id): Path<String>,
    Query(query): Query<SessionAttachQuery>,
) -> impl IntoResponse {
    let session_id = SessionId(id);
    let session = state.manager.get(&session_id).await;
    ws.on_upgrade(move |socket| handle_ws(socket, session, query))
}

async fn handle_ws(
    socket: WebSocket,
    session: Option<Arc<crate::session::Session>>,
    query: SessionAttachQuery,
) {
    let Some(session) = session else {
        let mut socket = socket;
        let _ = socket
            .send(Message::Text(
                json!({
                    "type": "error", "code": "session_not_found",
                    "message": "shell session no longer exists",
                })
                .to_string()
                .into(),
            ))
            .await;
        return;
    };
    session.touch().await;
    let mut output_rx = session.output.subscribe();
    let mut exit_poll = tokio::time::interval(std::time::Duration::from_millis(50));
    let (mut ws_tx, mut ws_rx) = socket.split();

    let replay = attach_replay(session.output_snapshot(), &query);
    let mut last_sequence = replay.last_sequence;
    for chunk in replay.chunks {
        if send_output_chunk(&mut ws_tx, &chunk).await.is_err() {
            return;
        }
    }
    if send_attach_ready(
        &mut ws_tx,
        last_sequence,
        replay.oldest_sequence,
        replay.replay_truncated,
    )
    .await
    .is_err()
    {
        return;
    }

    let mut foreground_poll = tokio::time::interval(FOREGROUND_POLL);
    foreground_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut foreground = None;

    loop {
        tokio::select! {
            output = output_rx.recv() => match output {
                Ok(chunk) if chunk.sequence > last_sequence => {
                    last_sequence = chunk.sequence;
                    if send_output_chunk(&mut ws_tx, &chunk).await.is_err() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let snapshot = session.output_snapshot();
                    let oldest_sequence = snapshot.first().map(|chunk| chunk.sequence);
                    if oldest_sequence
                        .is_some_and(|oldest| last_sequence.saturating_add(1) < oldest)
                        && send_output_gap(&mut ws_tx, last_sequence, oldest_sequence).await.is_err()
                    {
                        return;
                    }
                    for chunk in snapshot {
                        if chunk.sequence > last_sequence {
                            last_sequence = chunk.sequence;
                            if send_output_chunk(&mut ws_tx, &chunk).await.is_err() {
                                return;
                            }
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
            message = ws_rx.next() => {
                let Some(Ok(message)) = message else {
                    break;
                };
                session.touch().await;
                let parsed = match &message {
                    Message::Text(text) => serde_json::from_str::<ClientFrame>(text).ok(),
                    Message::Binary(bytes) => {
                        let _ = session.write(bytes);
                        None
                    }
                    Message::Close(_) => break,
                    _ => None,
                };
                match parsed {
                    Some(ClientFrame::Stdin { data }) => {
                        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&data) else {
                            continue;
                        };
                        let _ = session.write(&bytes);
                    }
                    Some(ClientFrame::Resize { cols, rows }) => {
                        match session.resize(cols, rows) {
                            Ok(size) => {
                                if send_resize_ack(&mut ws_tx, size.cols, size.rows).await.is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                if send_protocol_error(&mut ws_tx, "resize_failed", &error.to_string())
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                    None => {}
                }
            }
            _ = foreground_poll.tick() => {
                let now = session.foreground();
                if now.is_some() && now != foreground {
                    let frame = json!({ "type": "foreground", "foreground": now }).to_string();
                    if ws_tx.send(Message::Text(frame.into())).await.is_err() {
                        return;
                    }
                    foreground = now;
                }
            }
            _ = exit_poll.tick() => {
                // Always poll: exited is an atomic flag, not a wakeable future.
                // Gating this timer on the flag can leave an idle socket asleep
                // forever when a command exits without another output chunk.
                if !session.exited() {
                    continue;
                }
                // The child wait may win the race with the PTY reader. Replay
                // the final retained chunks before publishing terminal state.
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                for chunk in session.output_snapshot() {
                    if chunk.sequence > last_sequence {
                        last_sequence = chunk.sequence;
                        if send_output_chunk(&mut ws_tx, &chunk).await.is_err() {
                            return;
                        }
                    }
                }
                let _ = send_exit(&mut ws_tx, session.exit_code()).await;
                break;
            }
        }
    }
}

async fn send_output_chunk(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    chunk: &crate::session::OutputChunk,
) -> Result<(), axum::Error> {
    let frame = json!({
        "type": "stdout",
        "sequence": chunk.sequence,
        "data": base64::engine::general_purpose::STANDARD.encode(&chunk.bytes)
    })
    .to_string();
    ws_tx.send(Message::Text(frame.into())).await
}

async fn send_attach_ready(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    sequence: u64,
    oldest_sequence: Option<u64>,
    replay_truncated: bool,
) -> Result<(), axum::Error> {
    let frame = json!({
        "type": "ready",
        "sequence": sequence,
        "oldest_sequence": oldest_sequence,
        "replay_truncated": replay_truncated,
    })
    .to_string();
    ws_tx.send(Message::Text(frame.into())).await
}

async fn send_exit(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    exit_code: Option<i32>,
) -> Result<(), axum::Error> {
    ws_tx
        .send(Message::Text(
            json!({ "type": "exit", "exit_code": exit_code })
                .to_string()
                .into(),
        ))
        .await
}

async fn send_output_gap(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    after_sequence: u64,
    oldest_sequence: Option<u64>,
) -> Result<(), axum::Error> {
    let frame = json!({
        "type": "output_gap",
        "after_sequence": after_sequence,
        "oldest_sequence": oldest_sequence,
    })
    .to_string();
    ws_tx.send(Message::Text(frame.into())).await
}

async fn send_resize_ack(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    cols: u16,
    rows: u16,
) -> Result<(), axum::Error> {
    let frame = json!({
        "type": "resize",
        "cols": cols,
        "rows": rows
    })
    .to_string();
    ws_tx.send(Message::Text(frame.into())).await
}

async fn send_protocol_error(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    code: &str,
    message: &str,
) -> Result<(), axum::Error> {
    let frame = json!({
        "type": "error",
        "code": code,
        "message": message
    })
    .to_string();
    ws_tx.send(Message::Text(frame.into())).await
}

#[derive(Deserialize)]
pub struct SignalBody {
    #[serde(default = "default_signal")]
    pub signal: String,
}

fn default_signal() -> String {
    "interrupt".into()
}

async fn signal_session(
    State(state): State<Arc<SessionHostState>>,
    Path(id): Path<String>,
    Json(body): Json<SignalBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, String)> {
    let session_id = SessionId(id);
    if body.signal == "destroy" {
        let terminated = state.manager.destroy(&session_id).await;
        return if terminated {
            Ok(Json(json!({ "ok": true, "terminated": true })))
        } else {
            Err((
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "termination unconfirmed; retry destroy".into(),
            ))
        };
    }
    let Some(session) = state.manager.get(&session_id).await else {
        return Err((
            axum::http::StatusCode::NOT_FOUND,
            "session not found".into(),
        ));
    };
    match body.signal.as_str() {
        "interrupt" | "sigint" => session.signal_interrupt(),
        "kill" => session.kill(),
        other => {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                format!("unknown signal: {other}"),
            ));
        }
    }
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::{SessionAttachQuery, SessionHostConfig, SessionHostState, attach_replay};
    use crate::session::OutputChunk;

    fn state(root: &std::path::Path) -> SessionHostState {
        SessionHostState::new(SessionHostConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            workspace_root: root.join("scripts"),
            allowed_roots: vec![root.join("forge/worktrees")],
            forge_root: Some(root.join("forge")),
            ssh_root: Some(root.join("ssh")),
        })
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn destroy_signal_confirms_real_exit_and_is_idempotent() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("scripts")).unwrap();
        let host = std::sync::Arc::new(state(root.path()));
        let session = host
            .manager
            .create_command_with_size(
                crate::session::SessionRootKind::Scripts,
                None,
                None,
                vec!["/bin/sh".into(), "-i".into()],
                80,
                24,
            )
            .await
            .unwrap();
        let id = session.meta.session_id.to_string();
        for _ in 0..2 {
            let response = super::signal_session(
                axum::extract::State(host.clone()),
                axum::extract::Path(id.clone()),
                axum::Json(super::SignalBody {
                    signal: "destroy".into(),
                }),
            )
            .await
            .unwrap();
            assert_eq!(response.0["terminated"], true);
            assert!(session.exited() && session.output_finished());
            assert!(host.manager.list().await.is_empty());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn silent_process_exit_reaches_attached_clients_without_more_output() {
        use crate::session::SessionRootKind;
        use futures_util::StreamExt;
        use serde_json::Value;
        use tokio_tungstenite::tungstenite::Message as ClientMessage;
        let root = tempfile::tempdir().unwrap();
        let scripts = root.path().join("scripts");
        tokio::fs::create_dir_all(&scripts).await.unwrap();
        let host = state(root.path());
        let session = host
            .manager
            .create_command_with_size(
                SessionRootKind::Scripts,
                Some(scripts.clone()),
                None,
                vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "while [ ! -f exit-gate ]; do sleep 0.01; done; exit 7".into(),
                ],
                80,
                24,
            )
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = super::app(host.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let (mut socket, _) = tokio_tungstenite::connect_async(format!(
            "ws://{address}/v1/sessions/shell/{}",
            session.meta.session_id
        ))
        .await
        .unwrap();
        let ready = socket.next().await.unwrap().unwrap();
        let ClientMessage::Text(ready) = ready else {
            panic!("expected attach ready");
        };
        assert_eq!(
            serde_json::from_str::<Value>(&ready).unwrap()["type"],
            "ready"
        );
        assert!(!session.exited());
        // Let the socket enter its idle select before the child exits. No stdout,
        // stdin, or socket disconnect is allowed to wake it up afterward.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        tokio::fs::write(scripts.join("exit-gate"), b"exit")
            .await
            .unwrap();
        let exit = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let ClientMessage::Text(text) = socket.next().await.unwrap().unwrap() else {
                    continue;
                };
                let frame: Value = serde_json::from_str(&text).unwrap();
                if frame["type"] == "exit" {
                    break frame;
                }
            }
        })
        .await;
        let listed = super::list_sessions(axum::extract::State(std::sync::Arc::new(host.clone())))
            .await
            .0;
        let metadata = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["session_id"] == session.meta.session_id.as_str())
            .unwrap();
        assert_eq!(metadata["exited"], true);
        assert_eq!(metadata["exit_code"], 7);
        host.manager.destroy(&session.meta.session_id).await;
        server.abort();
        assert_eq!(
            exit.expect("silent child exit must reach the client")["exit_code"],
            7
        );
    }

    #[test]
    fn workspace_and_future_forge_worktrees_are_allowed() {
        let root = tempfile::tempdir().unwrap();
        let state = state(root.path());
        std::fs::create_dir_all(root.path().join("scripts")).unwrap();
        std::fs::create_dir_all(root.path().join("forge/worktrees/repo/work-new")).unwrap();
        assert!(state.cwd_allowed(&root.path().join("scripts")));
        assert!(state.cwd_allowed(&root.path().join("forge/worktrees/repo/work-new")));
        assert!(!state.cwd_allowed(root.path()));
        assert!(!state.cwd_allowed(&root.path().join("missing")));
    }

    #[tokio::test]
    async fn ssh_terminal_has_its_own_root_without_granting_local_shell_access() {
        let root = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(state(root.path()));
        let ssh_root = root.path().join("ssh");
        std::fs::create_dir_all(&ssh_root).unwrap();
        assert!(!state.cwd_allowed(&ssh_root));
        assert!(
            state
                .resolve_session_cwd(ssh_root.clone(), None)
                .await
                .is_err()
        );

        // -V prints the installed client version and exits without contacting a server.
        let response = super::create_ssh_session(
            axum::extract::State(state.clone()),
            axum::Json(super::CreateSshSessionBody {
                argv: vec!["ssh".into(), "-V".into()],
                cols: 101,
                rows: 31,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(response.root_kind, "ssh");
        assert_eq!(response.work_id, None);
        assert_eq!(
            std::path::PathBuf::from(&response.cwd),
            ssh_root.canonicalize().unwrap()
        );
        assert_eq!((response.cols, response.rows), (101, 31));
        let session = state
            .manager
            .get(&crate::session::SessionId(response.session_id.clone()))
            .await
            .unwrap();
        assert_eq!(super::meta_json(&session.meta)["root_kind"], "ssh");
        assert!(!state.cwd_allowed(&ssh_root));
        state
            .manager
            .destroy(&crate::session::SessionId(response.session_id))
            .await;
    }

    #[tokio::test]
    async fn ssh_terminal_rejects_local_commands_and_missing_authority() {
        let root = tempfile::tempdir().unwrap();
        let mut state = state(root.path());
        state.config.ssh_root = None;
        let state = std::sync::Arc::new(state);
        for argv in [
            vec![],
            vec!["sh".into()],
            vec!["/usr/bin/ssh".into()],
            vec!["ssh".into(), "".into()],
        ] {
            let error = super::create_ssh_session(
                axum::extract::State(state.clone()),
                axum::Json(super::CreateSshSessionBody {
                    argv,
                    cols: 80,
                    rows: 24,
                }),
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.0, axum::http::StatusCode::BAD_REQUEST);
        }
        let error = super::create_ssh_session(
            axum::extract::State(state.clone()),
            axum::Json(super::CreateSshSessionBody {
                argv: vec!["ssh".into(), "-V".into()],
                cols: 80,
                rows: 24,
            }),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.0, axum::http::StatusCode::FORBIDDEN);
        assert!(state.manager.list().await.is_empty());
    }

    #[test]
    fn ssh_requests_cannot_supply_project_authority_or_a_local_cwd() {
        for field in ["cwd", "work_id", "lease_id", "root_kind"] {
            let mut body = serde_json::json!({ "argv": ["ssh", "-V"] });
            body[field] = serde_json::json!("injected");
            assert!(serde_json::from_value::<super::CreateSshSessionBody>(body).is_err());
        }
    }

    #[tokio::test]
    async fn attached_project_created_after_host_start_is_scoped_and_revocable() {
        use medousa_forge::{
            forge::Forge,
            git::{CheckpointAuthor, GitEngine},
            model::WorkspaceMode,
        };
        let root = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let state = state(root.path());
        let git = GitEngine::detect().unwrap();
        for args in [
            vec!["init", "-b", "main", "--template="],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        ] {
            let output = std::process::Command::new(git.binary())
                .args(args)
                .current_dir(repo.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        std::fs::create_dir(repo.path().join("src")).unwrap();
        let forge = Forge::open(root.path().join("forge")).unwrap();
        let actor = Forge::system_actor();
        let item = forge
            .register_with_workspace_mode(
                "Selected checkout",
                "Use this checkout",
                repo.path(),
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor,
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor).unwrap();
        let wid = Some(item.id.to_string());
        let isolated = forge
            .register_with_workspace_mode(
                "Managed worktree",
                "Keep work isolated",
                repo.path(),
                "main",
                "user-1",
                WorkspaceMode::Isolated,
                &actor,
            )
            .unwrap();
        let isolated = forge.provision(&isolated.id, &actor).unwrap();
        let isolated_root = isolated.workspace_environment().unwrap().worktree.clone();
        assert_eq!(
            state
                .resolve_session_cwd(isolated_root.clone(), Some(isolated.id.to_string()))
                .await
                .unwrap(),
            isolated_root.canonicalize().unwrap(),
        );
        assert!(
            state
                .resolve_session_cwd(repo.path().to_owned(), Some(isolated.id.to_string()))
                .await
                .is_err(),
            "an isolated project must not authorize its source checkout"
        );
        assert_eq!(
            state
                .resolve_session_cwd(repo.path().join("src"), wid.clone())
                .await
                .unwrap(),
            repo.path().canonicalize().unwrap().join("src")
        );
        assert!(
            !state.cwd_allowed(repo.path()),
            "selected checkout never enters the global roots"
        );
        assert!(
            state
                .resolve_session_cwd(repo.path().to_owned(), None)
                .await
                .is_err()
        );
        assert!(
            state
                .resolve_session_cwd(repo.path().to_owned(), Some("unknown".into()))
                .await
                .is_err()
        );
        assert!(
            state
                .resolve_session_cwd(outside.path().to_owned(), wid.clone())
                .await
                .is_err()
        );
        assert!(
            state
                .resolve_session_cwd(repo.path().join("../"), wid.clone())
                .await
                .is_err()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), repo.path().join("escape")).unwrap();
            assert!(
                state
                    .resolve_session_cwd(repo.path().join("escape"), wid.clone())
                    .await
                    .is_err()
            );
            let response = super::create_session(
                axum::extract::State(std::sync::Arc::new(state.clone())),
                axum::Json(super::CreateSessionBody {
                    turn_owner: None,
                    work_id: wid.clone(),
                    cwd: Some(repo.path().to_string_lossy().into_owned()),
                    argv: Some(vec![
                        "/bin/sh".into(),
                        "-c".into(),
                        "printf checkout-ok".into(),
                    ]),
                    cols: 80,
                    rows: 24,
                }),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(
                response.cwd,
                repo.path().canonicalize().unwrap().to_string_lossy()
            );
            state
                .manager
                .destroy(&crate::session::SessionId(response.session_id))
                .await;
        }
        // An ordinary commit leaves shell access to the same repository intact.
        std::fs::write(repo.path().join("change.txt"), "new HEAD\n").unwrap();
        git.commit_checkpoint(repo.path(), "changed HEAD", &CheckpointAuthor::default())
            .unwrap();
        assert!(
            state
                .resolve_session_cwd(repo.path().to_owned(), wid.clone())
                .await
                .is_ok()
        );
        assert!(
            std::process::Command::new(git.binary())
                .args(["switch", "-c", "other"])
                .current_dir(repo.path())
                .output()
                .unwrap()
                .status
                .success()
        );
        let context = state
            .workspace_shell_context(item.id.to_string(), None)
            .await
            .unwrap();
        assert_eq!(context.cwd, repo.path().canonicalize().unwrap());
        assert_eq!(context.current_branch.as_deref(), Some("other"));
        assert_eq!(context.attached_branch.as_deref(), Some("main"));
        assert!(
            forge
                .load(&item.id)
                .unwrap()
                .active_attempt_ids()
                .is_empty()
        );
        assert!(
            forge
                .begin_workspace_attempt(
                    &item.id,
                    medousa_forge::model::ExecutorDescriptor {
                        kind: "human".into(),
                        detail: serde_json::json!({}),
                    },
                    None,
                    &actor
                )
                .is_err(),
            "human shell access must not renew stale Forge authority"
        );
        let isolated_context = state
            .workspace_shell_context(isolated.id.to_string(), None)
            .await
            .unwrap();
        assert_eq!(isolated_context.cwd, isolated_root.canonicalize().unwrap());
        assert_eq!(isolated_context.attached_branch, None);
        assert!(
            state
                .workspace_shell_context(isolated.id.to_string(), Some(repo.path().to_owned()))
                .await
                .is_err()
        );
        assert!(
            state
                .workspace_shell_context(item.id.to_string(), Some(outside.path().to_owned()))
                .await
                .is_err()
        );
        #[cfg(unix)]
        {
            assert!(
                state
                    .workspace_shell_context(item.id.to_string(), Some(repo.path().join("escape")))
                    .await
                    .is_err()
            );
            let response = super::create_workspace_session(
                axum::extract::State(std::sync::Arc::new(state.clone())),
                axum::Json(super::CreateWorkspaceSessionBody {
                    work_id: item.id.to_string(),
                    cwd: None,
                    cols: 80,
                    rows: 24,
                }),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(response["root_kind"], "workspace");
            assert_eq!(response["workspace_context"]["current_branch"], "other");
            assert!(
                forge
                    .load(&item.id)
                    .unwrap()
                    .active_attempt_ids()
                    .is_empty()
            );
            let session_id = response["session_id"].as_str().unwrap().to_owned();
            assert!(
                std::process::Command::new(git.binary())
                    .args(["switch", "main"])
                    .current_dir(repo.path())
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            let listed =
                super::list_sessions(axum::extract::State(std::sync::Arc::new(state.clone())))
                    .await
                    .0;
            assert_eq!(
                listed["sessions"][0]["workspace_context"]["current_branch"],
                "main"
            );
            state
                .manager
                .destroy(&crate::session::SessionId(session_id))
                .await;
        }
        forge.discard(&item.id, &actor).unwrap();
        assert!(
            state
                .workspace_shell_context(item.id.to_string(), None)
                .await
                .is_err()
        );
        assert!(
            state
                .resolve_session_cwd(repo.path().to_owned(), wid)
                .await
                .is_err()
        );
    }

    #[test]
    fn human_shell_requests_cannot_carry_forge_authority_or_task_commands() {
        for field in ["lease_id", "attempt_id", "argv"] {
            let mut body = serde_json::json!({"work_id": "work"});
            body[field] = serde_json::json!("not accepted");
            assert!(serde_json::from_value::<super::CreateWorkspaceSessionBody>(body).is_err());
        }
    }

    fn chunks(sequences: impl IntoIterator<Item = u64>) -> Vec<OutputChunk> {
        sequences
            .into_iter()
            .map(|sequence| OutputChunk {
                sequence,
                bytes: sequence.to_string().into_bytes(),
            })
            .collect()
    }

    #[test]
    fn human_attach_replays_retained_history() {
        let replay = attach_replay(chunks([3, 4, 5]), &SessionAttachQuery::default());
        assert_eq!(
            replay
                .chunks
                .iter()
                .map(|chunk| chunk.sequence)
                .collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(replay.last_sequence, 5);
        assert!(!replay.replay_truncated);
    }

    #[test]
    fn agent_tail_attach_skips_retained_history() {
        let replay = attach_replay(
            chunks([3, 4, 5]),
            &SessionAttachQuery {
                replay: Some("tail".into()),
                ..Default::default()
            },
        );
        assert!(replay.chunks.is_empty());
        assert_eq!(replay.last_sequence, 5);
        assert!(!replay.replay_truncated);
    }

    #[test]
    fn agent_cursor_replays_only_unconsumed_chunks() {
        let replay = attach_replay(
            chunks([3, 4, 5]),
            &SessionAttachQuery {
                after_sequence: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(
            replay
                .chunks
                .iter()
                .map(|chunk| chunk.sequence)
                .collect::<Vec<_>>(),
            vec![4, 5]
        );
        assert_eq!(replay.last_sequence, 5);
        assert!(!replay.replay_truncated);
    }

    #[test]
    fn stale_agent_cursor_reports_a_history_gap() {
        let replay = attach_replay(
            chunks([8, 9, 10]),
            &SessionAttachQuery {
                after_sequence: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(
            replay
                .chunks
                .iter()
                .map(|chunk| chunk.sequence)
                .collect::<Vec<_>>(),
            vec![8, 9, 10]
        );
        assert!(replay.replay_truncated);
    }

    #[test]
    fn cursor_from_a_replaced_host_resets_to_the_current_watermark() {
        let replay = attach_replay(
            chunks([8, 9, 10]),
            &SessionAttachQuery {
                after_sequence: Some(42),
                ..Default::default()
            },
        );
        assert!(replay.chunks.is_empty());
        assert_eq!(replay.last_sequence, 10);
        assert!(replay.replay_truncated);
    }
}
