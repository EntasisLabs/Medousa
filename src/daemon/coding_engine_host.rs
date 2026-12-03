//! Daemon-side host for the LSP Interoperability Orchestrator (`medousa-code`).
//!
//! Discovers / lazily spawns the coding engine beside the workshop and advertises
//! its URL to Home. Path policy: engine always sees workshop disk.
//! Home connects via daemon `/v1/code/lsp` (proxied) so remote Connection works.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use axum::Json;
use axum::extract::ws::{Message as AxumMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, Query, State};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio_tungstenite::{connect_async, tungstenite::Message as TungsteniteMessage};

use crate::credential_lifecycle::CredentialLease;
use crate::daemon::route_policy::{
    BrowserPolicy, DeclaredRouter, RateLimitClass, RouteGroup, RoutePolicy,
};
use crate::daemon::state::AppState;
use crate::grapheme_script::store::GraphemeScriptStore;
use crate::paths::medousa_data_dir;

const DEFAULT_BIND: &str = "127.0.0.1:7861";
const EXPECTED_API_REVISION: u32 = 3;
/// Windows Defender / cold start often exceeds the old 1s probe window.
const HEALTH_WAIT_ATTEMPTS: u32 = 100;
const HEALTH_WAIT_INTERVAL_MS: u64 = 50;

#[derive(Default)]
pub struct CodingEngineHost {
    child: Mutex<Option<Child>>,
    folder_secret: std::sync::OnceLock<String>,
}

impl std::fmt::Debug for CodingEngineHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodingEngineHost").finish_non_exhaustive()
    }
}
impl CodingEngineHost {
    fn folder_secret(&self) -> &str {
        self.folder_secret
            .get_or_init(|| format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4()))
    }

    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CodingEngineInfo {
    pub available: bool,
    pub starting: bool,
    pub url: String,
    pub health_url: String,
    /// Direct orchestrator WS (local workshop only). Prefer `daemon_lsp_path`.
    pub lsp_url: String,
    /// Path on the daemon to proxy LSP WebSocket (works for remote Home).
    pub daemon_lsp_path: String,
    pub workspace_root: String,
    pub workspace_root_uri: String,
    pub bind: String,
    pub message: String,
}

fn engine_bind() -> String {
    std::env::var("MEDOUSA_CODE_BIND").unwrap_or_else(|_| DEFAULT_BIND.into())
}

fn engine_http_base(bind: &str) -> String {
    format!("http://{bind}")
}

fn path_to_file_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

fn resolve_engine_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("MEDOUSA_CODE_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(binary_name());
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let data_bin = medousa_data_dir().join("bin").join(binary_name());
    if data_bin.is_file() {
        return Some(data_bin);
    }
    which_bin(binary_name())
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "medousa-code.exe"
    } else {
        "medousa-code"
    }
}

fn which_bin(name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("/usr/local/bin").join(name));
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
    }
    if cfg!(target_os = "linux") {
        candidates.push(PathBuf::from("/usr/local/bin").join(name));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join(name));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn forge_worktree_roots() -> Vec<PathBuf> {
    let forge_root = medousa_data_dir().join("forge").join("worktrees");
    vec![forge_root]
}

fn forge_root() -> PathBuf {
    medousa_data_dir().join("forge")
}

/// Resolve the worktree Home and coding tools should use for a work id.
///
/// Must match forge projections (`workspace_environment`), not the durable
/// staging `item.environment` alone — after an isolated attempt the client
/// document URIs live under the attempt worktree, which is a sibling of staging.
fn worktree_for_work(forge: &medousa_forge::forge::Forge, work_id: &str) -> Option<PathBuf> {
    let id = medousa_forge::model::WorkId::from(work_id.trim().to_owned());
    forge
        .load(&id)
        .ok()
        .and_then(|item| item.workspace_environment().map(|env| env.worktree.clone()))
}

/// Resolve one exact attempt when an execution boundary supplies it. Falling
/// back to the undertaking projection is retained for Home and older clients,
/// but Coder tools must address their leased attempt so concurrent siblings do
/// not silently query a different worktree.
fn worktree_for_request(
    forge: &medousa_forge::forge::Forge,
    work_id: &str,
    attempt_id: Option<&str>,
) -> Option<PathBuf> {
    let Some(attempt_id) = attempt_id
        .map(str::trim)
        .filter(|attempt_id| !attempt_id.is_empty())
    else {
        return worktree_for_work(forge, work_id);
    };
    let id = medousa_forge::model::WorkId::from(work_id.trim().to_owned());
    let attempt_id = medousa_forge::model::AttemptId::from(attempt_id.to_owned());
    forge.load(&id).ok().and_then(|item| {
        item.attempt(&attempt_id)?;
        item.environment_for_attempt(&attempt_id)
            .map(|environment| environment.worktree.clone())
    })
}

#[derive(Debug, Deserialize)]
struct EngineHealth {
    name: String,
    api_revision: Option<u32>,
    allowed_roots: Vec<PathBuf>,
    #[serde(default)]
    forge_root: Option<PathBuf>,
}

enum HealthProbe {
    Compatible,
    Unreachable,
    Incompatible(String),
}

async fn probe_health(
    health_url: &str,
    required_roots: &[PathBuf],
    forge_root: &Path,
) -> HealthProbe {
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(400))
        .build()
    else {
        return HealthProbe::Unreachable;
    };
    let Ok(response) = client.get(health_url).send().await else {
        return HealthProbe::Unreachable;
    };
    if !response.status().is_success() {
        return HealthProbe::Unreachable;
    }
    let Ok(health) = response.json::<EngineHealth>().await else {
        return HealthProbe::Incompatible("health response uses an unknown format".into());
    };
    if health.name != "medousa-code" {
        return HealthProbe::Incompatible(format!("unexpected service {}", health.name));
    }
    if health.api_revision != Some(EXPECTED_API_REVISION) {
        return HealthProbe::Incompatible(format!(
            "API revision {:?}; expected {EXPECTED_API_REVISION}",
            health.api_revision
        ));
    }
    if health.forge_root.as_deref() != Some(forge_root) {
        return HealthProbe::Incompatible(
            "attached-checkout authority uses a different or missing Forge store".into(),
        );
    }
    if let Some(missing) = required_roots.iter().find(|required| {
        !health
            .allowed_roots
            .iter()
            .any(|allowed| required.starts_with(allowed))
    }) {
        return HealthProbe::Incompatible(format!(
            "workspace root {} is not allowed",
            missing.display()
        ));
    }
    HealthProbe::Compatible
}

/// Ensure the coding engine is running; return connection info.
pub async fn ensure_coding_engine(host: &CodingEngineHost) -> CodingEngineInfo {
    let bind = engine_bind();
    let base = engine_http_base(&bind);
    let health_url = format!("{base}/health");
    let lsp_url = format!("ws://{bind}/v1/lsp");
    let workspace_root = GraphemeScriptStore::root_dir();
    let workspace_str = workspace_root.to_string_lossy().into_owned();
    let workspace_root_uri = path_to_file_uri(&workspace_root);
    let required_roots = forge_worktree_roots();
    let forge_root = tokio::fs::canonicalize(forge_root())
        .await
        .unwrap_or_else(|_| forge_root());

    let info = |available: bool, message: String| CodingEngineInfo {
        available,
        starting: false,
        url: base.clone(),
        health_url: health_url.clone(),
        lsp_url: lsp_url.clone(),
        daemon_lsp_path: "/v1/code/lsp".into(),
        workspace_root: workspace_str.clone(),
        workspace_root_uri: workspace_root_uri.clone(),
        bind: bind.clone(),
        message,
    };

    match probe_health(&health_url, &required_roots, &forge_root).await {
        HealthProbe::Compatible => return info(true, "coding engine reachable".into()),
        HealthProbe::Incompatible(reason) => {
            return info(
                false,
                format!(
                    "incompatible medousa-code is already listening on {bind}: {reason}; restart it with the current Medousa package"
                ),
            );
        }
        HealthProbe::Unreachable => {}
    }

    let Some(bin) = resolve_engine_binary() else {
        return info(
            false,
            "medousa-code binary not found — install coding-engine from Settings → Packages or build crates/medousa-code".into(),
        );
    };

    {
        let mut guard = host.child.lock().await;
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    tracing::warn!(%status, "previous medousa-code process exited");
                    *guard = None;
                }
                Ok(None) => {}
                Err(err) => {
                    return info(
                        false,
                        format!("failed to inspect medousa-code process: {err}"),
                    );
                }
            }
        }
        if guard.is_none() {
            let mut cmd = Command::new(&bin);
            cmd.arg("--bind")
                .arg(&bind)
                .arg("--workspace")
                .arg(&workspace_root)
                .arg("--forge-root")
                .arg(&forge_root)
                .env("MEDOUSA_INTERNAL_FOLDER_LSP", host.folder_secret())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .kill_on_drop(true);
            medousa_host::hide_tokio_subprocess_window(&mut cmd);
            for root in &required_roots {
                cmd.arg("--allow-root").arg(root);
            }
            match cmd.spawn() {
                Ok(child) => {
                    *guard = Some(child);
                    tracing::info!(binary = %bin.display(), %bind, "spawned medousa-code");
                }
                Err(err) => {
                    return info(false, format!("failed to spawn medousa-code: {err}"));
                }
            }
        }
    }

    for _ in 0..HEALTH_WAIT_ATTEMPTS {
        {
            let mut guard = host.child.lock().await;
            if let Some(child) = guard.as_mut() {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        *guard = None;
                        return info(
                            false,
                            format!(
                                "medousa-code exited during startup: {status}; see daemon logs"
                            ),
                        );
                    }
                    Err(error) => {
                        return info(false, format!("cannot inspect medousa-code: {error}"));
                    }
                    Ok(None) => {}
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(HEALTH_WAIT_INTERVAL_MS)).await;
        match probe_health(&health_url, &required_roots, &forge_root).await {
            HealthProbe::Compatible => return info(true, "coding engine started".into()),
            HealthProbe::Incompatible(reason) => {
                return info(
                    false,
                    format!("medousa-code started incompatibly: {reason}"),
                );
            }
            HealthProbe::Unreachable => {}
        }
    }

    let mut pending = info(
        false,
        "medousa-code is starting; its process is still alive".into(),
    );
    pending.starting = true;
    pending
}

async fn wait_for_coding_engine(host: &CodingEngineHost) -> CodingEngineInfo {
    loop {
        let info = ensure_coding_engine(host).await;
        if !info.starting {
            return info;
        }
    }
}

pub fn coding_engine_surface() -> DeclaredRouter<AppState> {
    DeclaredRouter::default()
        .route(
            coding_engine_read_policy("/v1/coding-engine"),
            get(coding_engine_info),
        )
        .route(
            coding_engine_policy(
                axum::http::Method::GET,
                "/v1/code/lsp",
                1024,
                RateLimitClass::Stream,
            ),
            get(code_lsp_ws),
        )
        .route(coding_engine_read_policy("/v1/code/hover"), get(code_hover))
        .route(
            coding_engine_read_policy("/v1/code/definition"),
            get(code_definition),
        )
        .route(
            coding_engine_read_policy("/v1/code/diagnostics"),
            get(code_diagnostics),
        )
        .route(
            coding_engine_read_policy("/v1/code/workspace-diagnostics"),
            get(code_workspace_diagnostics),
        )
        .route(
            coding_engine_read_policy("/v1/code/symbols"),
            get(code_symbols),
        )
        .route(
            coding_engine_read_policy("/v1/code/workspace-symbols"),
            get(code_workspace_symbols),
        )
        .route(
            coding_engine_read_policy("/v1/code/capabilities"),
            get(code_capabilities),
        )
        .route(
            coding_engine_read_policy("/v1/code/conventions"),
            get(code_conventions),
        )
        .route(
            coding_engine_read_policy("/v1/code/language-root"),
            get(code_language_root),
        )
        .route(
            coding_engine_read_policy("/v1/code/language-sessions"),
            get(code_language_sessions),
        )
        .route(
            coding_engine_read_policy("/v1/code/language-matrix"),
            get(code_language_matrix),
        )
        .route(
            coding_engine_policy(
                axum::http::Method::POST,
                "/v1/code/request",
                1024 * 1024,
                RateLimitClass::Administration,
            ),
            post(code_request),
        )
}

fn coding_engine_read_policy(path: &'static str) -> RoutePolicy {
    coding_engine_policy(
        axum::http::Method::GET,
        path,
        1024,
        RateLimitClass::Administration,
    )
}

fn coding_engine_policy(
    method: axum::http::Method,
    path: &'static str,
    body_limit: usize,
    rate_limit_class: RateLimitClass,
) -> RoutePolicy {
    RoutePolicy {
        method,
        path,
        group: RouteGroup::Administration,
        required_capability: Some(crate::request_principal::Capability::AdminExecute),
        bootstrap_public: false,
        browser_policy: BrowserPolicy::NativeOnly,
        body_limit,
        rate_limit_class,
    }
}

pub async fn coding_engine_info(State(state): State<AppState>) -> Json<CodingEngineInfo> {
    let host = state.coding_engine.clone().unwrap_or_default();
    Json(ensure_coding_engine(&host).await)
}

#[derive(Debug, serde::Deserialize)]
pub struct CodeLspQuery {
    folder_id: Option<String>,
    path: Option<String>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub work_id: Option<String>,
    #[serde(default)]
    pub attempt_id: Option<String>,
    #[serde(default)]
    pub document_uri: Option<String>,
}

fn default_language() -> String {
    "grapheme".into()
}

pub async fn code_lsp_ws(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(q): Query<CodeLspQuery>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
) -> axum::response::Response {
    let host = state.coding_engine.clone().unwrap_or_default();
    let info = wait_for_coding_engine(&host).await;
    if !info.available {
        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, info.message).into_response();
    }
    let folder = match q.folder_id {
        Some(id)
            if !folder_principal(principal.as_ref())
                || lease.is_some()
                || q.work_id.is_some()
                || q.attempt_id.is_some() =>
        {
            let _ = id;
            return (
                axum::http::StatusCode::FORBIDDEN,
                "Folder language sessions require native authority and cannot use a Forge lease",
            )
                .into_response();
        }
        Some(id) => match folder_scope(id, q.path).await {
            Ok(folder) => Some(folder),
            Err(error) => return error.into_response(),
        },
        None => None,
    };
    ws.on_upgrade(move |socket| {
        proxy_lsp_socket(
            socket,
            state,
            q.language,
            q.work_id,
            q.attempt_id,
            if folder.is_some() {
                None
            } else {
                q.document_uri
            },
            lease.map(|Extension(lease)| lease),
            folder,
        )
    })
    .into_response()
}

async fn proxy_lsp_socket(
    client: WebSocket,
    state: AppState,
    language: String,
    work_id: Option<String>,
    attempt_id: Option<String>,
    document_uri: Option<String>,
    lease: Option<CredentialLease>,
    folder: Option<FolderScope>,
) {
    let host = state.coding_engine.clone().unwrap_or_default();
    let info = wait_for_coding_engine(&host).await;
    if !info.available {
        tracing::warn!(message = %info.message, "coding engine unavailable for LSP proxy");
        return;
    }
    let workspace_root = work_id
        .as_deref()
        .and_then(|raw| worktree_for_request(state.forge.as_ref(), raw, attempt_id.as_deref()));
    if work_id.is_some() && workspace_root.is_none() {
        tracing::warn!(
            work_id,
            "rejected LSP request for unknown or unprepared undertaking"
        );
        return;
    }
    let upstream = lsp_upstream_url(
        &info.lsp_url,
        &language,
        workspace_root.as_deref(),
        document_uri.as_deref(),
        work_id.as_deref(),
        attempt_id.as_deref(),
    );
    let upstream = if let Some(folder) = &folder {
        let Ok(mut url) = reqwest::Url::parse(&upstream) else {
            return;
        };
        url.query_pairs_mut()
            .append_pair("folder_id", &folder.id)
            .append_pair("workspace_root", &folder.root.to_string_lossy())
            .append_pair("document_uri", &folder.uri)
            .append_pair("folder_token", host.folder_secret());
        url.to_string()
    } else {
        upstream
    };

    let Ok((upstream_ws, _)) = connect_async(&upstream).await else {
        tracing::warn!("failed to connect to medousa-code LSP");
        return;
    };

    let (mut up_tx, mut up_rx) = upstream_ws.split();
    let (mut client_tx, mut client_rx) = client.split();

    let client_to_up = tokio::spawn(async move {
        while let Some(Ok(msg)) = client_rx.next().await {
            let out = match msg {
                AxumMessage::Text(t) => TungsteniteMessage::Text(t.to_string().into()),
                AxumMessage::Binary(b) => TungsteniteMessage::Binary(b),
                AxumMessage::Ping(p) => TungsteniteMessage::Ping(p),
                AxumMessage::Pong(p) => TungsteniteMessage::Pong(p),
                AxumMessage::Close(_) => {
                    let _ = up_tx.close().await;
                    break;
                }
            };
            if up_tx.send(out).await.is_err() {
                break;
            }
        }
    });

    let mut watcher = lease.map(|lease| lease.watcher());
    loop {
        let msg = tokio::select! {
            _ = wait_for_revocation(&mut watcher) => {
                let _ = client_tx.send(AxumMessage::Close(None)).await;
                break;
            }
            msg = up_rx.next() => msg,
        };
        let Some(Ok(msg)) = msg else { break };
        let out = match msg {
            TungsteniteMessage::Text(t) => AxumMessage::Text(t.to_string().into()),
            TungsteniteMessage::Binary(b) => AxumMessage::Binary(b),
            TungsteniteMessage::Ping(p) => AxumMessage::Ping(p),
            TungsteniteMessage::Pong(p) => AxumMessage::Pong(p),
            TungsteniteMessage::Close(_) => break,
            TungsteniteMessage::Frame(_) => continue,
        };
        if client_tx.send(out).await.is_err() {
            break;
        }
    }
    client_to_up.abort();
}

async fn wait_for_revocation(
    watcher: &mut Option<crate::credential_lifecycle::CredentialRevocationWatcher>,
) {
    match watcher {
        Some(watcher) => watcher.revoked().await,
        None => futures_util::future::pending().await,
    }
}

fn lsp_upstream_url(
    lsp_url: &str,
    language: &str,
    workspace_root: Option<&Path>,
    document_uri: Option<&str>,
    work_id: Option<&str>,
    attempt_id: Option<&str>,
) -> String {
    let base = if lsp_url.contains("/v1/lsp") {
        lsp_url.trim_end_matches('/').to_string()
    } else {
        format!("{}/v1/lsp", lsp_url.trim_end_matches('/'))
    };
    let mut query = format!("language={}", urlencoding::encode(language));
    if let Some(root) = workspace_root {
        query.push_str("&workspace_root=");
        query.push_str(&urlencoding::encode(&root.to_string_lossy()));
    }
    if let Some(uri) = document_uri.filter(|uri| !uri.trim().is_empty()) {
        query.push_str("&document_uri=");
        query.push_str(&urlencoding::encode(uri));
    }
    if let Some(work_id) = work_id {
        query.push_str("&work_id=");
        query.push_str(&urlencoding::encode(work_id));
    }
    if let Some(attempt_id) = attempt_id {
        query.push_str("&attempt_id=");
        query.push_str(&urlencoding::encode(attempt_id));
    }
    format!("{base}?{query}")
}

pub async fn code_hover(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/hover",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_definition(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/definition",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_diagnostics(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/diagnostics",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_symbols(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/symbols",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_workspace_diagnostics(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/workspace-diagnostics",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_workspace_symbols(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/workspace-symbols",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_capabilities(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/capabilities",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_conventions(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/conventions",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_language_root(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/language-root",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_language_sessions(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/language-sessions",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

pub async fn code_language_matrix(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    proxy_agent_get(
        &state,
        "/v1/code/language-matrix",
        &q,
        lease.is_some() || !folder_principal(principal.as_ref()),
    )
    .await
}

#[derive(Deserialize)]
struct FolderEditorQuery {
    folder_id: String,
    path: String,
    action: FolderEditorAction,
    text: String,
    line: u32,
    character: u32,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FolderEditorAction {
    Hover,
    Definition,
    Symbols,
    Diagnostics,
}

type EditorError = (axum::http::StatusCode, String);

pub async fn code_request(
    State(state): State<AppState>,
    lease: Option<Extension<CredentialLease>>,
    principal: Option<Extension<crate::request_principal::RequestPrincipal>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, EditorError> {
    use axum::http::StatusCode;
    if body.get("folder_id").is_none() {
        return proxy_agent_post(&state, "/v1/code/request", body).await;
    }
    if !folder_principal(principal.as_ref())
        || lease.is_some()
        || [
            "work_id",
            "attempt_id",
            "folder_token",
            "workspace_root",
            "uri",
            "language",
        ]
        .iter()
        .any(|key| body.get(*key).is_some())
    {
        return Err((
            StatusCode::FORBIDDEN,
            "Folder queries require native authority without a Forge lease or root overrides"
                .into(),
        ));
    }
    let query: FolderEditorQuery = serde_json::from_value(body).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid folder editor query".into(),
        )
    })?;
    if query.text.len() > 512 * 1024 || query.text.contains('\0') {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "Language queries require a text buffer up to 512 KiB".into(),
        ));
    }
    let folder = folder_scope(query.folder_id.clone(), Some(query.path.clone())).await?;
    let language = match Path::new(&query.path)
        .extension()
        .and_then(|ext| ext.to_str())
    {
        Some("rs") => "rust",
        Some("ts" | "tsx" | "mts" | "cts") => "typescript",
        Some("js" | "jsx" | "mjs" | "cjs") => "javascript",
        Some("py") => "python",
        Some("go") => "go",
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                "No folder language server for this file type".into(),
            ));
        }
    };
    let document_language = match Path::new(&query.path)
        .extension()
        .and_then(|ext| ext.to_str())
    {
        Some("tsx") => "typescriptreact",
        Some("jsx") => "javascriptreact",
        _ => language,
    };
    let host = state.coding_engine.clone().unwrap_or_default();
    let info = wait_for_coding_engine(&host).await;
    if !info.available {
        return Err((StatusCode::SERVICE_UNAVAILABLE, info.message));
    }
    let base = lsp_upstream_url(&info.lsp_url, language, None, None, None, None);
    let mut url = reqwest::Url::parse(&base).map_err(|_| editor_connection_error())?;
    url.query_pairs_mut()
        .append_pair("folder_id", &folder.id)
        .append_pair("workspace_root", &folder.root.to_string_lossy())
        .append_pair("document_uri", &folder.uri)
        .append_pair("folder_token", host.folder_secret());
    // Use the existing one-client/one-server editor session. Never put a draft
    // into the pooled agent session, its diagnostics cache, or the filesystem.
    let result = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let (socket, _) = connect_async(url.as_str())
            .await
            .map_err(|_| editor_connection_error())?;
        run_folder_editor_query(socket, &folder.uri, document_language, &query).await
    })
    .await
    .map_err(|_| {
        (
            StatusCode::GATEWAY_TIMEOUT,
            "Language server did not answer in time".into(),
        )
    })??;
    if matches!(query.action, FolderEditorAction::Definition) {
        return Ok(Json(
            serde_json::json!({"result": relative_definitions(&folder, result).await}),
        ));
    }
    Ok(Json(serde_json::json!({"result": result})))
}

fn editor_connection_error() -> EditorError {
    (
        axum::http::StatusCode::BAD_GATEWAY,
        "Folder language server unavailable or query failed".into(),
    )
}

async fn run_folder_editor_query<S>(
    mut socket: tokio_tungstenite::WebSocketStream<S>,
    uri: &str,
    language: &str,
    query: &FolderEditorQuery,
) -> Result<serde_json::Value, EditorError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use serde_json::{Value, json};
    async fn send<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
        socket: &mut tokio_tungstenite::WebSocketStream<S>,
        value: Value,
    ) -> Result<(), EditorError> {
        socket
            .send(TungsteniteMessage::Text(value.to_string().into()))
            .await
            .map_err(|_| editor_connection_error())
    }
    send(
        &mut socket,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "capabilities":{"textDocument":{"publishDiagnostics":{"versionSupport":true}}}
        }}),
    )
    .await?;
    let reply = loop {
        let message = socket
            .next()
            .await
            .ok_or_else(editor_connection_error)?
            .map_err(|_| editor_connection_error())?;
        if let TungsteniteMessage::Text(text) = message {
            let value =
                serde_json::from_str::<Value>(&text).map_err(|_| editor_connection_error())?;
            if value["id"] == 1 && value.get("method").is_none() {
                break value;
            }
        }
    };
    if reply.get("result").is_none() {
        return Err(editor_connection_error());
    }
    send(
        &mut socket,
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    )
    .await?;
    send(
        &mut socket,
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":uri,"languageId":language,"version":1,"text":query.text}
        }}),
    )
    .await?;
    let method = match query.action {
        FolderEditorAction::Hover => Some("textDocument/hover"),
        FolderEditorAction::Definition => Some("textDocument/definition"),
        FolderEditorAction::Symbols => Some("textDocument/documentSymbol"),
        FolderEditorAction::Diagnostics => None,
    };
    if let Some(method) = method {
        let mut params = json!({"textDocument":{"uri":uri}});
        if !matches!(query.action, FolderEditorAction::Symbols) {
            params["position"] = json!({"line":query.line,"character":query.character});
        }
        send(
            &mut socket,
            json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}),
        )
        .await?;
    }
    let result = loop {
        let message = socket
            .next()
            .await
            .ok_or_else(editor_connection_error)?
            .map_err(|_| editor_connection_error())?;
        if let TungsteniteMessage::Text(text) = message {
            let value =
                serde_json::from_str::<Value>(&text).map_err(|_| editor_connection_error())?;
            if method.is_some() && value["id"] == 2 && value.get("method").is_none() {
                break value
                    .get("result")
                    .cloned()
                    .ok_or_else(editor_connection_error)?;
            }
            if method.is_none()
                && value["method"] == "textDocument/publishDiagnostics"
                && value["params"]["uri"] == uri
                && value["params"]["version"]
                    .as_i64()
                    .is_none_or(|version| version == 1)
            {
                break value["params"]["diagnostics"].clone();
            }
        }
    };
    let _ = socket.close(None).await;
    Ok(result)
}

async fn relative_definitions(
    folder: &FolderScope,
    result: serde_json::Value,
) -> Vec<serde_json::Value> {
    let rows = match result {
        serde_json::Value::Array(rows) => rows,
        row => vec![row],
    };
    let mut output = Vec::new();
    for row in rows.into_iter().take(64) {
        let Some(uri) = row
            .get("targetUri")
            .or_else(|| row.get("uri"))
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        let Some(path) = reqwest::Url::parse(uri)
            .ok()
            .and_then(|uri| uri.to_file_path().ok())
        else {
            continue;
        };
        let Ok(relative) = path.strip_prefix(&folder.root) else {
            continue;
        };
        let Some(relative) = relative.to_str().map(|path| path.replace('\\', "/")) else {
            continue;
        };
        let Ok((root, admitted)) =
            crate::folders_handlers::language_document(folder.id.clone(), relative.clone()).await
        else {
            continue;
        };
        if root != folder.root || admitted != path {
            continue;
        }
        let line = row
            .pointer("/targetSelectionRange/start/line")
            .or_else(|| row.pointer("/range/start/line"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        output.push(serde_json::json!({"path": relative, "line": line}));
    }
    output
}

fn folder_principal(
    principal: Option<&Extension<crate::request_principal::RequestPrincipal>>,
) -> bool {
    use crate::request_principal::PrincipalKind;
    principal.is_some_and(|p| {
        p.capabilities()
            .contains(crate::request_principal::Capability::ContentRead)
            && matches!(
                p.kind(),
                PrincipalKind::LocalApp
                    | PrincipalKind::Root
                    | PrincipalKind::Portal
                    | PrincipalKind::Peer
            )
    })
}

struct FolderScope {
    id: String,
    root: PathBuf,
    uri: String,
}
async fn folder_scope(
    id: String,
    path: Option<String>,
) -> Result<FolderScope, (axum::http::StatusCode, String)> {
    let missing = || {
        (
            axum::http::StatusCode::BAD_REQUEST,
            "folder_id requires an existing root-relative path".into(),
        )
    };
    let (root, doc) =
        crate::folders_handlers::language_document(id.clone(), path.ok_or_else(missing)?)
            .await
            .map_err(|_| missing())?;
    let uri = reqwest::Url::from_file_path(doc)
        .map_err(|_| missing())?
        .to_string();
    Ok(FolderScope { id, root, uri })
}

async fn proxy_agent_get(
    state: &AppState,
    path: &str,
    q: &std::collections::HashMap<String, String>,
    leased: bool,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let host = state.coding_engine.clone().unwrap_or_default();
    let info = wait_for_coding_engine(&host).await;
    if !info.available {
        return Err((axum::http::StatusCode::SERVICE_UNAVAILABLE, info.message));
    }
    let mut forwarded = q.clone();
    // Workshop paths are daemon authority, never caller authority.
    forwarded.remove("workspace_root");
    forwarded.remove("folder_token");
    let folder = forwarded.remove("folder_id");
    let attempt_id = forwarded.remove("attempt_id");
    if let Some(id) = folder {
        if leased || forwarded.contains_key("work_id") || attempt_id.is_some() {
            return Err((
                axum::http::StatusCode::FORBIDDEN,
                "Plain folders cannot use Forge authority".into(),
            ));
        }
        if !matches!(
            path,
            "/v1/code/hover" | "/v1/code/definition" | "/v1/code/diagnostics" | "/v1/code/symbols"
        ) {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                "Unsupported folder language operation".into(),
            ));
        }
        let folder = folder_scope(id, forwarded.remove("path")).await?;
        forwarded.insert("uri".into(), folder.uri);
        forwarded.insert(
            "workspace_root".into(),
            folder.root.to_string_lossy().into_owned(),
        );
        forwarded.insert("folder_id".into(), folder.id);
        forwarded.insert("folder_token".into(), host.folder_secret().to_owned());
    }

    if attempt_id
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "attempt_id must be non-empty".to_string(),
        ));
    }
    if let Some(work_id) = forwarded.remove("work_id") {
        if work_id.trim().is_empty() {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                "work_id must be non-empty".to_string(),
            ));
        }
        let root = worktree_for_request(state.forge.as_ref(), &work_id, attempt_id.as_deref())
            .ok_or((
                axum::http::StatusCode::CONFLICT,
                "unknown undertaking, attempt, or governed worktree".to_string(),
            ))?;
        forwarded.insert("workspace_root".into(), root.to_string_lossy().into_owned());
        // The sidecar independently checks this exact governed root against the
        // daemon-owned Forge store before admitting a path outside static roots.
        forwarded.insert("work_id".into(), work_id);
        if let Some(attempt_id) = attempt_id {
            forwarded.insert("attempt_id".into(), attempt_id);
        }
    } else if attempt_id.is_some() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "attempt_id requires work_id".to_string(),
        ));
    }
    let mut url = reqwest::Url::parse(&format!("{}{path}", info.url))
        .map_err(|e| (axum::http::StatusCode::BAD_GATEWAY, e.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in &forwarded {
            pairs.append_pair(k, v);
        }
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let response = reqwest::Client::new().get(url.clone()).send().await;
        let result = match response {
            Ok(response) => decode_upstream_response(response).await,
            Err(err) => Err((
                axum::http::StatusCode::BAD_GATEWAY,
                err.without_url().to_string(),
            )),
        };
        match result {
            Ok(body) => return Ok(body),
            Err(error) if attempt == 0 && error.0 == axum::http::StatusCode::BAD_GATEWAY => {
                tracing::warn!(path, error = %error.1, "retrying idempotent coding engine request");
                last_error = Some(error);
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or((
        axum::http::StatusCode::BAD_GATEWAY,
        "coding engine request failed".into(),
    )))
}

async fn proxy_agent_post(
    state: &AppState,
    path: &str,
    mut body: serde_json::Value,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    if body.get("folder_id").is_some() || body.get("folder_token").is_some() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "Folder RPC is not available".into(),
        ));
    }
    let host = state.coding_engine.clone().unwrap_or_default();
    let info = wait_for_coding_engine(&host).await;
    if !info.available {
        return Err((axum::http::StatusCode::SERVICE_UNAVAILABLE, info.message));
    }
    let (work_id, attempt_id) = body
        .as_object_mut()
        .map(|object| {
            object.remove("workspace_root");
            (object.remove("work_id"), object.remove("attempt_id"))
        })
        .unwrap_or_default();
    let work_id = match work_id {
        Some(serde_json::Value::String(value)) if !value.trim().is_empty() => Some(value),
        Some(_) => {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                "work_id must be a non-empty string".to_string(),
            ));
        }
        None => None,
    };
    let attempt_id = match attempt_id {
        Some(serde_json::Value::String(value)) if !value.trim().is_empty() => Some(value),
        Some(_) => {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                "attempt_id must be a non-empty string".to_string(),
            ));
        }
        None => None,
    };
    if let Some(work_id) = work_id {
        let root = worktree_for_request(state.forge.as_ref(), &work_id, attempt_id.as_deref())
            .ok_or((
                axum::http::StatusCode::CONFLICT,
                "unknown undertaking, attempt, or governed worktree".to_string(),
            ))?;
        if let Some(object) = body.as_object_mut() {
            object.insert(
                "workspace_root".into(),
                serde_json::Value::String(root.to_string_lossy().into_owned()),
            );
            object.insert("work_id".into(), serde_json::Value::String(work_id.clone()));
            if let Some(attempt_id) = &attempt_id {
                object.insert(
                    "attempt_id".into(),
                    serde_json::Value::String(attempt_id.clone()),
                );
            }
        }
    } else if attempt_id.is_some() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "attempt_id requires work_id".to_string(),
        ));
    }
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}{path}", info.url))
        .json(&body)
        .send()
        .await
        .map_err(|e| (axum::http::StatusCode::BAD_GATEWAY, e.to_string()))?;
    decode_upstream_response(resp).await
}

async fn decode_upstream_response(
    response: reqwest::Response,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let status = response.status();
    let bytes = response.bytes().await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_GATEWAY,
            format!("coding engine response read failed: {e}"),
        )
    })?;
    if !status.is_success() {
        let detail = String::from_utf8_lossy(&bytes);
        return Err((
            proxy_upstream_status(status),
            format!("coding engine returned {status}: {}", detail.trim()),
        ));
    }
    let body = serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| {
        (
            axum::http::StatusCode::BAD_GATEWAY,
            format!("coding engine returned invalid JSON: {e}"),
        )
    })?;
    Ok(Json(body))
}

fn proxy_upstream_status(status: axum::http::StatusCode) -> axum::http::StatusCode {
    if status.is_client_error() {
        status
    } else {
        axum::http::StatusCode::BAD_GATEWAY
    }
}

#[allow(dead_code)]
pub fn parse_bind(bind: &str) -> Option<SocketAddr> {
    bind.parse().ok()
}

#[allow(dead_code)]
pub fn workspace_is_under(root: &Path, candidate: &Path) -> bool {
    candidate.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::{lsp_upstream_url, proxy_upstream_status, worktree_for_request};
    use axum::http::StatusCode;
    use medousa_forge::forge::Forge;
    use medousa_forge::git::{CheckpointAuthor, GitEngine};
    use medousa_forge::model::{AttemptId, ExecutorDescriptor};
    use serde_json::Value;
    use std::path::Path;
    use tempfile::TempDir;

    #[test]
    fn coding_engine_client_errors_preserve_their_status() {
        assert_eq!(
            proxy_upstream_status(StatusCode::BAD_REQUEST),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            proxy_upstream_status(StatusCode::NOT_FOUND),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn coding_engine_server_errors_stop_at_the_gateway() {
        assert_eq!(
            proxy_upstream_status(StatusCode::INTERNAL_SERVER_ERROR),
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn lsp_proxy_forwards_the_document_and_daemon_owned_root() {
        let upstream = lsp_upstream_url(
            "ws://127.0.0.1:7861/v1/lsp",
            "typescript",
            Some(Path::new("/work trees/project")),
            Some("file:///work%20trees/project/packages/app/src/main.ts"),
            Some("work-1"),
            Some("attempt-1"),
        );
        let parsed = reqwest::Url::parse(&upstream).unwrap();
        let query = parsed
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(parsed.path(), "/v1/lsp");
        assert_eq!(query.get("language").unwrap(), "typescript");
        assert_eq!(query.get("workspace_root").unwrap(), "/work trees/project");
        assert_eq!(query.get("work_id").unwrap(), "work-1");
        assert_eq!(query.get("attempt_id").unwrap(), "attempt-1");
        assert_eq!(
            query.get("document_uri").unwrap(),
            "file:///work%20trees/project/packages/app/src/main.ts"
        );
    }

    #[test]
    fn coding_engine_attempt_resolution_never_falls_back_to_a_sibling() {
        let repo = TempDir::new().expect("repo");
        let forge_root = TempDir::new().expect("forge root");
        let git = GitEngine::detect().expect("git");
        assert!(
            std::process::Command::new("git")
                .args(["init", "-b", "main", "--template="])
                .current_dir(repo.path())
                .status()
                .expect("git init")
                .success()
        );
        std::fs::write(repo.path().join("seed.txt"), "seed\n").expect("seed");
        assert!(
            std::process::Command::new("git")
                .args(["add", "-A"])
                .current_dir(repo.path())
                .status()
                .expect("git add")
                .success()
        );
        git.commit_checkpoint(repo.path(), "initial", &CheckpointAuthor::default())
            .expect("initial commit");
        let forge = Forge::open(forge_root.path()).expect("forge");
        let item = forge
            .register(
                "Exact coding worktree",
                "Keep language actions attempt-scoped",
                repo.path(),
                "main",
                "user-1",
                &Forge::system_actor(),
            )
            .expect("register");
        forge
            .provision(&item.id, &Forge::system_actor())
            .expect("provision");
        let executor = || ExecutorDescriptor {
            kind: "test-coder".into(),
            detail: Value::Null,
        };
        let (item, first) = forge
            .begin_isolated_attempt(&item.id, executor(), None, &Forge::system_actor())
            .expect("first attempt");
        let (item, second) = forge
            .begin_isolated_attempt(&item.id, executor(), None, &Forge::system_actor())
            .expect("second attempt");
        let first_root =
            worktree_for_request(&forge, item.id.as_str(), Some(first.attempt_id.as_str()))
                .expect("first root");
        let second_root =
            worktree_for_request(&forge, item.id.as_str(), Some(second.attempt_id.as_str()))
                .expect("second root");
        assert_ne!(first_root, second_root);
        assert_eq!(
            first_root,
            item.environment_for_attempt(&first.attempt_id)
                .expect("first environment")
                .worktree
        );
        assert!(
            worktree_for_request(
                &forge,
                item.id.as_str(),
                Some(AttemptId::from("missing".to_string()).as_str()),
            )
            .is_none(),
            "an unknown attempt must not fall back to staging or a sibling"
        );
    }
}

#[cfg(test)]
mod folder_editor_test {
    use super::*;
    use serde_json::{Value, json};
    #[tokio::test]
    async fn draft_diagnostics_ignore_other_documents_and_versions() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (a, b) = tokio::io::duplex(16 * 1024);
        let mut server =
            tokio_tungstenite::WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let client =
            tokio_tungstenite::WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let uri = "file:///folder/test.rs";
        let query = FolderEditorQuery {
            folder_id: "folder".into(),
            path: "test.rs".into(),
            action: FolderEditorAction::Diagnostics,
            text: "unsaved text".into(),
            line: 0,
            character: 0,
        };
        let fake = async {
            let first = server.next().await.unwrap().unwrap();
            let init: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
            assert_eq!(init["method"], "initialize");
            server
                .send(TungsteniteMessage::Text(
                    json!({"id":1,"result":{}}).to_string().into(),
                ))
                .await
                .unwrap();
            for expected in ["initialized", "textDocument/didOpen"] {
                let msg = server.next().await.unwrap().unwrap();
                let value: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
                assert_eq!(value["method"], expected);
                if expected.ends_with("didOpen") {
                    assert_eq!(value["params"]["textDocument"]["text"], "unsaved text");
                    assert_eq!(value["params"]["textDocument"]["uri"], uri);
                }
            }
            for (document, version, label) in [
                ("file:///other/test.rs", 1, "other"),
                (uri, 0, "stale"),
                (uri, 1, "draft"),
            ] {
                server.send(TungsteniteMessage::Text(json!({"method":"textDocument/publishDiagnostics","params":{"uri":document,"version":version,"diagnostics":[{"message":label}]}}).to_string().into())).await.unwrap();
            }
            assert!(matches!(
                server.next().await.unwrap().unwrap(),
                TungsteniteMessage::Close(_)
            ));
        };
        let (_, result) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(fake, run_folder_editor_query(client, uri, "rust", &query))
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap(), json!([{"message":"draft"}]));
    }
}
