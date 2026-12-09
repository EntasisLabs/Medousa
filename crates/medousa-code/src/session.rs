//! Session pool: one language-server backend per governed project, resolved
//! language root, and language.
//!
//! HTTP agent callers share a backend; outbound broadcast fans notifications
//! (diagnostics, etc.) to every subscribed internal request listener.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use notify::{EventKind, RecursiveMode, Watcher, event::ModifyKind};
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock, broadcast};
use url::Url;

use crate::backend::{LanguageServerBackend, spawn_backend};
use crate::language_session::{
    LanguageSessionHandle, LanguageSessionIdentity, LanguageSessionKind, LanguageSessionStore,
};
use crate::registry::{LanguageId, ServerRegistry};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub folder_id: Option<String>,
    pub project_root: PathBuf,
    pub language_root: PathBuf,
    pub language: LanguageId,
}

pub struct LiveSession {
    pub key: SessionKey,
    pub backend: Arc<dyn LanguageServerBackend>,
    /// Fan-out of raw LSP JSON bodies from the server to all clients.
    pub outbound: broadcast::Sender<String>,
    /// Latest publishDiagnostics payloads keyed by document URI.
    pub diagnostics: RwLock<HashMap<String, Value>>,
    /// Capabilities advertised by the active language server.
    pub capabilities: RwLock<Value>,
    lifecycle: LanguageSessionHandle,
    initialized: AtomicBool,
    closed: AtomicBool,
    last_used_millis: AtomicU64,
    active_requests: AtomicUsize,
    next_id: AtomicU64,
    write_lock: Mutex<()>,
    reader_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Version of the last editor draft. Held while one is open, so drafts of
    /// the same document never overlap.
    draft: Mutex<i64>,
    started: Instant,
    /// Tells an editor's server about changes on disk.
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
}

/// An unsaved buffer to query without writing it to disk.
pub struct Draft {
    pub uri: String,
    pub language_id: String,
    pub text: String,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn path_to_file_uri(path: &Path) -> String {
    Url::from_file_path(path)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| format!("file:///{}", path.to_string_lossy().replace('\\', "/")))
}

pub(crate) fn initialization_options(language: &LanguageId) -> Value {
    match language.as_str() {
        "rust" => json!({
            "cachePriming": { "enable": false },
            "cargo": {
                "allTargets": false,
                "autoreload": false,
                "buildScripts": { "enable": false }
            },
            "checkOnSave": false,
            "lru": { "capacity": 64 },
            "numThreads": 2,
            "procMacro": { "enable": false }
        }),
        // Prefer MSBuild/SDK project load over single-file script/"program"
        // analysis so non-entry .cs files parse as ordinary compilation units.
        "csharp" => json!({
            "RoslynExtensionsOptions": {
                "EnableAnalyzersSupport": true,
                "EnableImportCompletion": true
            },
            "FormattingOptions": {
                "EnableEditorConfigSupport": true
            },
            "MsBuild": {
                "LoadProjectsOnDemand": false
            },
            "Sdk": {
                "IncludePrereleases": true
            }
        }),
        _ => Value::Null,
    }
}

pub(crate) fn workspace_settings(language: &LanguageId) -> Value {
    match language.as_str() {
        "rust" => json!({ "rust-analyzer": initialization_options(language) }),
        "csharp" => json!({
            "csharp": {
                "enable": true
            },
            "omnisharp": initialization_options(language)
        }),
        "svelte" => json!({
            "svelte": {
                "plugin": {
                    "typescript": { "enable": true },
                    "css": { "enable": true },
                    "html": { "enable": true }
                }
            }
        }),
        _ => json!({}),
    }
}

pub(crate) fn workspace_configuration_response(language: &LanguageId, params: &Value) -> Value {
    configuration_response(workspace_settings(language), params)
}

fn configuration_response(settings: Value, params: &Value) -> Value {
    let Some(items) = params.get("items").and_then(Value::as_array) else {
        return json!([]);
    };
    Value::Array(
        items
            .iter()
            .map(|item| {
                let Some(section) = item.get("section").and_then(Value::as_str) else {
                    return settings.clone();
                };
                if section.is_empty() {
                    return settings.clone();
                }
                section
                    .split('.')
                    .try_fold(&settings, |value, part| value.get(part))
                    .cloned()
                    .unwrap_or_else(|| json!({}))
            })
            .collect(),
    )
}

/// Source files and project manifests, outside build output and hidden folders.
fn reportable(root: &Path, path: &Path, extensions: &[String]) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let skipped = relative.components().any(|part| {
        let part = part.as_os_str().to_string_lossy();
        part.starts_with('.') || matches!(&*part, "target" | "node_modules")
    });
    !skipped
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(extension, "toml" | "json" | "lock" | "mod")
                    || extensions.iter().any(|known| known == extension)
            })
}

struct ActiveRequest<'a>(&'a LiveSession);

impl Drop for ActiveRequest<'_> {
    fn drop(&mut self) {
        self.0.active_requests.fetch_sub(1, Ordering::SeqCst);
        self.0.touch();
    }
}

/// Scope prefix of the servers that answer an editor's unsaved drafts.
pub(crate) const EDITOR_SCOPE: &str = "editor:";
/// How long a draft query waits for a project that is still loading.
const DRAFT_WAIT: Duration = Duration::from_secs(20);
/// Servers announce indexing shortly after they start, not at once.
const WARM_UP: Duration = Duration::from_secs(5);

impl LiveSession {
    fn new(
        key: SessionKey,
        backend: Arc<dyn LanguageServerBackend>,
        lifecycle: LanguageSessionHandle,
    ) -> Arc<Self> {
        let (outbound, _) = broadcast::channel(256);
        Arc::new(Self {
            key,
            backend,
            outbound,
            diagnostics: RwLock::new(HashMap::new()),
            capabilities: RwLock::new(Value::Null),
            lifecycle,
            initialized: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            last_used_millis: AtomicU64::new(now_millis()),
            active_requests: AtomicUsize::new(0),
            next_id: AtomicU64::new(1),
            write_lock: Mutex::new(()),
            reader_task: Mutex::new(None),
            draft: Mutex::new(0),
            started: Instant::now(),
            watcher: Mutex::new(None),
        })
    }

    /// Editors have servers of their own, apart from the ones agents share.
    fn for_editor(&self) -> bool {
        self.key
            .folder_id
            .as_deref()
            .is_some_and(|scope| scope.starts_with(EDITOR_SCOPE))
    }

    /// rust-analyzer needs `autoreload` to finish loading a large workspace:
    /// without it, every answer about the project stays empty.
    fn initialization_options(&self) -> Value {
        let mut options = initialization_options(&self.key.language);
        if self.for_editor()
            && let Some(reload) = options.pointer_mut("/cargo/autoreload")
        {
            *reload = json!(true);
        }
        options
    }

    fn workspace_settings(&self) -> Value {
        let mut settings = workspace_settings(&self.key.language);
        if let Some(rust) = settings.get_mut("rust-analyzer") {
            *rust = self.initialization_options();
        }
        settings
    }

    /// Report changes on disk to the server. Editor sessions offer to do this,
    /// so their servers don't watch the project themselves.
    pub async fn watch_files(self: &Arc<Self>, extensions: &[String]) -> anyhow::Result<()> {
        let mut watcher = self.watcher.lock().await;
        if watcher.is_some() {
            return Ok(());
        }
        let root = self.key.language_root.clone();
        let extensions = extensions.to_vec();
        let (send, mut changes) = tokio::sync::mpsc::unbounded_channel();
        let watched = root.clone();
        let mut started =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                if event.kind.is_access() {
                    return;
                }
                let created = event.kind.is_create()
                    || matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
                for path in event.paths {
                    if reportable(&watched, &path, &extensions) {
                        let _ = send.send((path, created));
                    }
                }
            })?;
        started.watch(&root, RecursiveMode::Recursive)?;
        *watcher = Some(started);
        drop(watcher);
        let session = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some((path, created)) = changes.recv().await {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let mut batch = HashMap::from([(path, created)]);
                while let Ok((path, created)) = changes.try_recv() {
                    *batch.entry(path).or_default() |= created;
                }
                let rows = batch
                    .into_iter()
                    .map(|(path, created)| {
                        let kind = match (path.exists(), created) {
                            (false, _) => 3,
                            (true, true) => 1,
                            (true, false) => 2,
                        };
                        json!({"uri": path_to_file_uri(&path), "type": kind})
                    })
                    .collect::<Vec<_>>();
                let Some(session) = session.upgrade() else {
                    break;
                };
                // Not `write_raw`: a busy disk must not keep an idle server alive.
                let message = json!({
                    "jsonrpc": "2.0",
                    "method": "workspace/didChangeWatchedFiles",
                    "params": { "changes": rows }
                });
                if session.write_message(&message.to_string()).await.is_err() {
                    break;
                }
            }
        });
        Ok(())
    }

    async fn loading(&self) -> bool {
        self.started.elapsed() < WARM_UP || self.lifecycle.busy().await
    }

    /// Open `draft` in memory, ask about it and close it again. The server and
    /// its project index stay warm for the next query. Without a request, the
    /// answer is the draft's diagnostics. `None` means the project is still
    /// loading.
    pub async fn query_draft(
        &self,
        draft: &Draft,
        request: Option<(&str, Value)>,
    ) -> anyhow::Result<Option<Value>> {
        let mut version = self.draft.lock().await;
        *version += 1;
        self.diagnostics.write().await.remove(&draft.uri);
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument":{
                "uri": draft.uri,
                "languageId": draft.language_id,
                "version": *version,
                "text": draft.text,
            }}),
        )
        .await?;
        let answer = match request {
            Some((method, params)) => self.draft_answer(method, params).await,
            None => self.draft_diagnostics(&draft.uri, *version).await,
        };
        self.notify(
            "textDocument/didClose",
            json!({"textDocument":{"uri": draft.uri}}),
        )
        .await?;
        answer
    }

    async fn notify(&self, method: &str, params: Value) -> anyhow::Result<()> {
        self.write_raw(&json!({"jsonrpc":"2.0","method":method,"params":params}).to_string())
            .await
    }

    async fn draft_answer(&self, method: &str, params: Value) -> anyhow::Result<Option<Value>> {
        let deadline = Instant::now() + DRAFT_WAIT;
        loop {
            let answer = self.request(method, params.clone()).await;
            let empty = match &answer {
                Ok(value) => value.is_null() || value.as_array().is_some_and(Vec::is_empty),
                Err(_) => true,
            };
            if !empty || self.is_closed() || !self.loading().await {
                return answer.map(Some);
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }

    async fn draft_diagnostics(&self, uri: &str, version: i64) -> anyhow::Result<Option<Value>> {
        let deadline = Instant::now() + DRAFT_WAIT;
        let mut clean_since = None;
        loop {
            self.ensure_open()?;
            let found = self
                .diagnostics
                .read()
                .await
                .get(uri)
                .filter(|params| params["version"].as_i64().is_none_or(|v| v == version))
                .map(|params| params["diagnostics"].clone());
            if let Some(rows) = found {
                // The first report is often empty, before analysis finishes.
                let since = *clean_since.get_or_insert_with(Instant::now);
                let settled = since.elapsed() >= Duration::from_secs(1) && !self.loading().await;
                if settled || rows.as_array().is_some_and(|rows| !rows.is_empty()) {
                    return Ok(Some(rows));
                }
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn touch(&self) {
        self.last_used_millis.store(now_millis(), Ordering::Relaxed);
    }

    fn idle_for(&self) -> Duration {
        Duration::from_millis(
            now_millis().saturating_sub(self.last_used_millis.load(Ordering::Relaxed)),
        )
    }

    fn is_idle(&self, max_idle: Duration) -> bool {
        self.active_requests.load(Ordering::SeqCst) == 0 && self.idle_for() >= max_idle
    }

    pub async fn start_reader(self: &Arc<Self>) {
        let mut guard = self.reader_task.lock().await;
        if guard.is_some() {
            return;
        }
        let session = Arc::clone(self);
        *guard = Some(tokio::spawn(async move {
            loop {
                let msg = match session.backend.read_message().await {
                    Ok(msg) => msg,
                    Err(err) => {
                        tracing::warn!(error = %err, "language server reader stopped");
                        session
                            .lifecycle
                            .failed(format!("Language server stopped: {err}"))
                            .await;
                        break;
                    }
                };
                session.lifecycle.record_lsp_message(&msg).await;
                if let Ok(value) = serde_json::from_str::<Value>(&msg) {
                    match session.answer_server_request(&value).await {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(err) => {
                            session
                                .lifecycle
                                .failed(format!("Could not answer language server: {err}"))
                                .await;
                            break;
                        }
                    }
                    if value.get("method").and_then(|m| m.as_str())
                        == Some("textDocument/publishDiagnostics")
                        && let Some(uri) = value.pointer("/params/uri").and_then(|v| v.as_str())
                    {
                        let params = value.get("params").cloned().unwrap_or(Value::Null);
                        session
                            .diagnostics
                            .write()
                            .await
                            .insert(uri.to_string(), params);
                    }
                }
                let _ = session.outbound.send(msg);
            }
            session.closed.store(true, Ordering::SeqCst);
        }));
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    async fn answer_server_request(&self, value: &Value) -> anyhow::Result<bool> {
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return Ok(false);
        };
        let Some(id) = value.get("id").cloned() else {
            return Ok(false);
        };
        let result = match method {
            "workspace/configuration" => configuration_response(
                self.workspace_settings(),
                value.get("params").unwrap_or(&Value::Null),
            ),
            "workspace/workspaceFolders" => json!([{
                "uri": path_to_file_uri(&self.key.language_root),
                "name": self
                    .key
                    .language_root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("workspace"),
            }]),
            "window/workDoneProgress/create" => {
                if let Some(token) = value.pointer("/params/token") {
                    self.lifecycle.create_progress(token).await;
                }
                Value::Null
            }
            "client/registerCapability" | "client/unregisterCapability" => Value::Null,
            _ => return Ok(false),
        };
        self.write_message(
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            })
            .to_string(),
        )
        .await?;
        Ok(true)
    }

    fn ensure_open(&self) -> anyhow::Result<()> {
        if self.is_closed() {
            anyhow::bail!("language server session closed");
        }
        Ok(())
    }

    async fn write_message(&self, message: &str) -> anyhow::Result<()> {
        self.ensure_open()?;
        if let Err(err) = self.backend.write_message(message).await {
            self.closed.store(true, Ordering::SeqCst);
            return Err(anyhow::anyhow!(err));
        }
        Ok(())
    }

    pub async fn ensure_initialized(&self, root_uri: &str) -> anyhow::Result<()> {
        self.touch();
        self.ensure_open()?;
        if self.initialized.load(Ordering::SeqCst) {
            return Ok(());
        }
        let _guard = self.write_lock.lock().await;
        if self.initialized.load(Ordering::SeqCst) {
            return Ok(());
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        self.lifecycle
            .initializing(format!("Initializing {}", self.key.language))
            .await;
        let language_root = &self.key.language_root;
        let root_name = language_root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("workspace");
        let init = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "rootUri": root_uri,
                "rootPath": language_root.to_string_lossy(),
                "workspaceFolders": [{
                    "uri": root_uri,
                    "name": root_name
                }],
                "initializationOptions": self.initialization_options(),
                "capabilities": {
                    "textDocument": {
                        "hover": { "contentFormat": ["markdown", "plaintext"] },
                        "definition": {},
                        "references": {},
                        "rename": { "prepareSupport": true },
                        "formatting": {},
                        "rangeFormatting": {},
                        "codeAction": {
                            "codeActionLiteralSupport": {
                                "codeActionKind": {
                                    "valueSet": ["", "quickfix", "refactor", "source", "source.organizeImports"]
                                }
                            }
                        },
                        // Nested symbols carry the position of the name itself.
                        "documentSymbol": {
                            "hierarchicalDocumentSymbolSupport": self.for_editor()
                        },
                        "publishDiagnostics": {}
                    },
                    "workspace": {
                        "symbol": {},
                        "diagnostics": {},
                        "configuration": true,
                        "didChangeWatchedFiles": { "dynamicRegistration": self.for_editor() },
                        "workspaceFolders": true
                    },
                    "window": { "workDoneProgress": true }
                },
                "clientInfo": { "name": "medousa-code", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        // Subscribe before sending so a fast language server cannot race its
        // initialize response past this listener.
        let mut rx = self.outbound.subscribe();
        self.write_message(&init.to_string()).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let capabilities = loop {
            self.ensure_open()?;
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                anyhow::bail!("language server initialize timed out");
            }
            match tokio::time::timeout(remaining.min(Duration::from_millis(100)), rx.recv()).await {
                Ok(Ok(msg)) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&msg)
                        && v.get("id").and_then(|x| x.as_u64()) == Some(id)
                    {
                        if let Some(error) = v.get("error") {
                            anyhow::bail!("language server initialize failed: {error}");
                        }
                        break v
                            .pointer("/result/capabilities")
                            .cloned()
                            .unwrap_or(Value::Null);
                    }
                }
                Ok(Err(_)) => anyhow::bail!("language server session closed"),
                Err(_) => continue,
            }
        };
        *self.capabilities.write().await = capabilities;
        let initialized = json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {}
        });
        self.write_message(&initialized.to_string()).await?;
        let configuration = json!({
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": { "settings": self.workspace_settings() }
        });
        self.write_message(&configuration.to_string()).await?;
        self.initialized.store(true, Ordering::SeqCst);
        self.lifecycle
            .ready(format!("{} language server ready", self.key.language))
            .await;
        Ok(())
    }

    /// Send a JSON-RPC request and wait for the matching response.
    pub async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.ensure_open()?;
        self.touch();
        self.active_requests.fetch_add(1, Ordering::SeqCst);
        let _active_request = ActiveRequest(self);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut rx = self.outbound.subscribe();
        {
            let _guard = self.write_lock.lock().await;
            self.write_message(&msg.to_string()).await?;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            self.ensure_open()?;
            if remaining.is_zero() {
                anyhow::bail!("LSP request {method} timed out");
            }
            match tokio::time::timeout(remaining.min(Duration::from_millis(100)), rx.recv()).await {
                Ok(Ok(raw)) => {
                    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                        continue;
                    };
                    if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                        if let Some(err) = v.get("error") {
                            anyhow::bail!("LSP error: {err}");
                        }
                        return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
                Ok(Err(_)) => anyhow::bail!("LSP session closed"),
                Err(_) => continue,
            }
        }
    }

    pub async fn write_raw(&self, json_body: &str) -> anyhow::Result<()> {
        self.touch();
        let _guard = self.write_lock.lock().await;
        if let Ok(v) = serde_json::from_str::<Value>(json_body)
            && v.get("method").and_then(|m| m.as_str()) == Some("initialized")
        {
            self.initialized.store(true, Ordering::SeqCst);
        }
        self.write_message(json_body).await
    }

    async fn shutdown(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.watcher.lock().await.take();
        self.backend.shutdown().await;
        if let Some(reader) = self.reader_task.lock().await.take() {
            reader.abort();
        }
        self.lifecycle.stopped("Language session stopped").await;
    }
}

pub struct SessionPool {
    registry: ServerRegistry,
    lifecycle: Arc<LanguageSessionStore>,
    sessions: RwLock<HashMap<SessionKey, Arc<LiveSession>>>,
}

impl SessionPool {
    pub fn new(registry: ServerRegistry, lifecycle: Arc<LanguageSessionStore>) -> Arc<Self> {
        Arc::new(Self {
            registry,
            lifecycle,
            sessions: RwLock::new(HashMap::new()),
        })
    }

    pub fn registry(&self) -> &ServerRegistry {
        &self.registry
    }

    pub async fn get_or_spawn(
        &self,
        project_root: PathBuf,
        language_root: PathBuf,
        language: LanguageId,
    ) -> anyhow::Result<Arc<LiveSession>> {
        self.get_or_spawn_scoped(project_root, language_root, language, None)
            .await
    }
    pub async fn get_or_spawn_scoped(
        &self,
        project_root: PathBuf,
        language_root: PathBuf,
        language: LanguageId,
        folder_id: Option<String>,
    ) -> anyhow::Result<Arc<LiveSession>> {
        let key = SessionKey {
            folder_id,
            project_root,
            language_root: language_root.clone(),
            language: language.clone(),
        };
        {
            let guard = self.sessions.read().await;
            if let Some(existing) = guard.get(&key).filter(|session| !session.is_closed()) {
                existing.touch();
                return Ok(Arc::clone(existing));
            }
        }
        {
            let mut guard = self.sessions.write().await;
            if guard.get(&key).is_some_and(|session| session.is_closed()) {
                guard.remove(&key);
            }
        }
        let spec = self
            .registry
            .get(&language)
            .ok_or_else(|| anyhow::anyhow!("no language server registered for {language}"))?
            .clone();
        let lifecycle = self
            .lifecycle
            .begin(LanguageSessionIdentity {
                kind: LanguageSessionKind::Agent,
                project_root: key.project_root.clone(),
                language_root: key.language_root.clone(),
                language: language.to_string(),
            })
            .await;
        let backend = match spawn_backend(&spec, &language_root, lifecycle.logs()).await {
            Ok(backend) => backend,
            Err(err) => {
                lifecycle
                    .failed(format!("Failed to start language server: {err}"))
                    .await;
                return Err(err.into());
            }
        };
        let session = LiveSession::new(key.clone(), backend, lifecycle);
        session.start_reader().await;
        let existing = {
            let mut guard = self.sessions.write().await;
            let existing = guard
                .get(&key)
                .filter(|session| !session.is_closed())
                .cloned();
            if existing.is_none() {
                guard.insert(key, Arc::clone(&session));
            }
            existing
        };
        if let Some(existing) = existing {
            session.shutdown().await;
            return Ok(existing);
        }
        Ok(session)
    }

    pub async fn get_existing(
        &self,
        project_root: PathBuf,
        language_root: PathBuf,
        language: LanguageId,
    ) -> Option<Arc<LiveSession>> {
        let key = SessionKey {
            folder_id: None,
            project_root,
            language_root,
            language,
        };
        self.sessions
            .read()
            .await
            .get(&key)
            .filter(|session| !session.is_closed())
            .map(|session| {
                session.touch();
                Arc::clone(session)
            })
    }

    pub async fn existing_for_workspace(&self, project_root: &Path) -> Vec<Arc<LiveSession>> {
        self.sessions
            .read()
            .await
            .values()
            .filter(|session| {
                !session.is_closed()
                    && session.key.folder_id.is_none()
                    && session.key.project_root == project_root
            })
            .map(|session| {
                session.touch();
                Arc::clone(session)
            })
            .collect()
    }

    pub async fn existing_for_workspace_language(
        &self,
        project_root: &Path,
        language: &LanguageId,
    ) -> Vec<Arc<LiveSession>> {
        self.sessions
            .read()
            .await
            .values()
            .filter(|session| {
                !session.is_closed()
                    && session.key.folder_id.is_none()
                    && session.key.project_root == project_root
                    && &session.key.language == language
            })
            .map(|session| {
                session.touch();
                Arc::clone(session)
            })
            .collect()
    }

    pub async fn shutdown_idle(&self, max_idle: Duration) -> usize {
        let stale = {
            let mut sessions = self.sessions.write().await;
            let keys = sessions
                .iter()
                .filter(|(_, session)| session.is_closed() || session.is_idle(max_idle))
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            keys.into_iter()
                .filter_map(|key| sessions.remove(&key))
                .collect::<Vec<_>>()
        };
        let count = stale.len();
        for session in stale {
            session.shutdown().await;
        }
        count
    }

    pub async fn shutdown_all(&self) {
        let sessions = {
            let mut guard = self.sessions.write().await;
            guard
                .drain()
                .map(|(_, session)| session)
                .collect::<Vec<_>>()
        };
        for session in sessions {
            session.shutdown().await;
        }
    }

    pub async fn active_count(&self) -> usize {
        self.sessions
            .read()
            .await
            .values()
            .filter(|session| !session.is_closed())
            .count()
    }

    pub async fn list_keys(&self) -> Vec<SessionKey> {
        self.sessions.read().await.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers only once "indexing" ends, like a server on a real project.
    struct Indexing {
        replies: Mutex<tokio::sync::mpsc::UnboundedReceiver<String>>,
        send: tokio::sync::mpsc::UnboundedSender<String>,
        seen: std::sync::Mutex<Vec<String>>,
        hovers: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl LanguageServerBackend for Indexing {
        async fn write_message(&self, json: &str) -> Result<(), crate::backend::BackendError> {
            let value: Value = serde_json::from_str(json).unwrap();
            let method = value["method"].as_str().unwrap_or("").to_owned();
            if method == "textDocument/hover" {
                let first = self.hovers.fetch_add(1, Ordering::SeqCst) == 0;
                let result = if first {
                    Value::Null
                } else {
                    json!({"contents":"i32"})
                };
                let _ = self
                    .send
                    .send(json!({"id":value["id"],"result":result}).to_string());
            }
            if method == "textDocument/didOpen" {
                let uri = &value["params"]["textDocument"]["uri"];
                let version = &value["params"]["textDocument"]["version"];
                for (version, message) in [(json!(0), "stale"), (version.clone(), "draft")] {
                    let _ = self.send.send(json!({"method":"textDocument/publishDiagnostics","params":{"uri":uri,"version":version,"diagnostics":[{"message":message}]}}).to_string());
                }
            }
            self.seen.lock().unwrap().push(method);
            Ok(())
        }
        async fn read_message(&self) -> Result<String, crate::backend::BackendError> {
            match self.replies.lock().await.recv().await {
                Some(message) => Ok(message),
                None => std::future::pending().await,
            }
        }
        async fn shutdown(&self) {}
    }

    #[tokio::test]
    async fn draft_queries_reuse_one_server_and_wait_for_indexing() {
        let root = PathBuf::from("/folder");
        let key = SessionKey {
            folder_id: Some("editor:f".into()),
            project_root: root.clone(),
            language_root: root.clone(),
            language: LanguageId::new("rust"),
        };
        let lifecycle = LanguageSessionStore::new()
            .begin(LanguageSessionIdentity {
                kind: LanguageSessionKind::Editor,
                project_root: root.clone(),
                language_root: root,
                language: "rust".into(),
            })
            .await;
        let (send, replies) = tokio::sync::mpsc::unbounded_channel();
        let backend = Arc::new(Indexing {
            replies: Mutex::new(replies),
            send,
            seen: Default::default(),
            hovers: AtomicUsize::new(0),
        });
        let session = LiveSession::new(key, backend.clone(), lifecycle);
        session.start_reader().await;
        let draft = Draft {
            uri: "file:///folder/a.rs".into(),
            language_id: "rust".into(),
            text: "unsaved".into(),
        };
        let hover = session
            .query_draft(&draft, Some(("textDocument/hover", json!({}))))
            .await
            .unwrap();
        assert_eq!(hover, Some(json!({"contents":"i32"})));
        let diagnostics = session.query_draft(&draft, None).await.unwrap();
        assert_eq!(diagnostics, Some(json!([{"message":"draft"}])));
        assert_eq!(
            *backend.seen.lock().unwrap(),
            [
                "textDocument/didOpen",
                "textDocument/hover",
                "textDocument/hover",
                "textDocument/didClose",
                "textDocument/didOpen",
                "textDocument/didClose",
            ]
        );
    }

    #[test]
    fn rust_sessions_start_with_a_bounded_workload() {
        let options = initialization_options(&LanguageId::new("rust"));
        assert_eq!(options.pointer("/cachePriming/enable"), Some(&json!(false)));
        assert_eq!(
            options.pointer("/cargo/buildScripts/enable"),
            Some(&json!(false))
        );
        assert_eq!(options.pointer("/procMacro/enable"), Some(&json!(false)));
        assert_eq!(options.pointer("/checkOnSave"), Some(&json!(false)));
        assert_eq!(options.pointer("/lru/capacity"), Some(&json!(64)));
    }

    #[test]
    fn only_project_files_are_reported_to_servers() {
        let rust = ["rs".to_string()];
        let report = |path: &str| reportable(Path::new("/p"), Path::new(path), &rust);
        assert!(report("/p/src/a.rs"));
        assert!(report("/p/Cargo.toml"));
        assert!(!report("/p/target/debug/a.rs"));
        assert!(!report("/p/.git/a.lock"));
        assert!(!report("/p/notes.md"));
    }

    #[test]
    fn other_language_servers_keep_their_native_defaults() {
        assert_eq!(
            initialization_options(&LanguageId::new("typescript")),
            Value::Null
        );
    }

    #[test]
    fn csharp_sessions_request_project_aware_omnisharp_options() {
        let options = initialization_options(&LanguageId::new("csharp"));
        assert_eq!(
            options.pointer("/MsBuild/LoadProjectsOnDemand"),
            Some(&json!(false))
        );
        assert_eq!(
            options.pointer("/RoslynExtensionsOptions/EnableAnalyzersSupport"),
            Some(&json!(true))
        );
    }

    #[test]
    fn workspace_configuration_resolves_requested_sections_in_order() {
        let response = workspace_configuration_response(
            &LanguageId::new("rust"),
            &json!({
                "items": [
                    { "section": "rust-analyzer.cargo" },
                    { "section": "rust-analyzer.checkOnSave" },
                    { "section": "unknown" }
                ]
            }),
        );
        assert_eq!(response[0]["allTargets"], false);
        assert_eq!(response[1], false);
        assert_eq!(response[2], json!({}));
    }
}
