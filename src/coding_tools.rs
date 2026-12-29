//! Opt-in coding domain cognition tools (Medousa is not a default coding agent).
//!
//! These tools unlock only when a session surface opts in (manuscript / Forge
//! work bind / Settings) — they are never in the default interactive palette.
//! `code_read` / `code_search` / `code_apply_patch` are rooted at the scripts
//! library or an explicit `root` under the workshop; `shell_session_*` drive
//! the workshop-owned PTY sessions on the daemon.

mod shell_output;
mod shell_state;

use shell_output::ShellOutput;
use shell_state::{CODER_SHELL_STATE, ShellCommand};
pub(crate) use shell_state::{CoderShellState, with_coder_shell_state};

use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use stasis::prelude::{Result as StasisResult, StasisError};

use crate::typed_tools::{
    CompatOption, ExternalJson, ToolId, TypedTool, medousa_tool, serialize_output,
};

pub const COGNITION_CODE_READ: &str = "cognition_code_read";
pub const COGNITION_CODE_SEARCH: &str = "cognition_code_search";
pub const COGNITION_CODE_APPLY_PATCH: &str = "cognition_code_apply_patch";
pub const COGNITION_SHELL_SESSION_STATUS: &str = "cognition_shell_session_status";
pub const COGNITION_SHELL_SESSION_RUN: &str = "cognition_shell_session_run";
pub const COGNITION_SHELL_SESSION_INTERRUPT: &str = "cognition_shell_session_interrupt";
/// One-shot shell for Coder — Forge-bound PTY facade (not OS `cognition_shell_run`).
pub const COGNITION_CODER_SHELL_RUN: &str = "cognition_coder_shell_run";
pub const COGNITION_CODER_SHELL_STATUS: &str = "cognition_coder_shell_status";

const COGNITION_CODE_READ_ID: ToolId = ToolId::new(COGNITION_CODE_READ);
const COGNITION_CODE_SEARCH_ID: ToolId = ToolId::new(COGNITION_CODE_SEARCH);
const COGNITION_CODE_APPLY_PATCH_ID: ToolId = ToolId::new(COGNITION_CODE_APPLY_PATCH);
const COGNITION_SHELL_SESSION_STATUS_ID: ToolId = ToolId::new(COGNITION_SHELL_SESSION_STATUS);
const COGNITION_SHELL_SESSION_RUN_ID: ToolId = ToolId::new(COGNITION_SHELL_SESSION_RUN);
const COGNITION_SHELL_SESSION_INTERRUPT_ID: ToolId = ToolId::new(COGNITION_SHELL_SESSION_INTERRUPT);
const COGNITION_CODER_SHELL_RUN_ID: ToolId = ToolId::new(COGNITION_CODER_SHELL_RUN);
const COGNITION_CODER_SHELL_STATUS_ID: ToolId = ToolId::new(COGNITION_CODER_SHELL_STATUS);

pub const CODING_COGNITION_TOOLS: &[&str] = &[
    COGNITION_SHELL_SESSION_STATUS,
    COGNITION_SHELL_SESSION_RUN,
    COGNITION_SHELL_SESSION_INTERRUPT,
    COGNITION_CODER_SHELL_RUN,
    COGNITION_CODER_SHELL_STATUS,
];

const MAX_CODE_READ_BYTES: u64 = 128 * 1024;
const MAX_CODE_RANGE_BYTES: usize = 64 * 1024;
const MAX_CODE_RANGE_LINES: usize = 1_000;
const DEFAULT_CODE_RANGE_LINES: usize = 200;
const MAX_CODE_ORIENTATION_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CODE_WRITE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SHELL_OUTPUT_BYTES: usize = shell_output::OUTPUT_LIMIT;

pub fn is_coding_cognition_tool(name: &str) -> bool {
    CODING_COGNITION_TOOLS.contains(&name)
}

pub fn is_coder_shell_tool(name: &str) -> bool {
    matches!(
        name,
        COGNITION_CODER_SHELL_RUN | COGNITION_CODER_SHELL_STATUS
    )
}

pub fn is_shell_session_tool(name: &str) -> bool {
    matches!(
        name,
        COGNITION_SHELL_SESSION_STATUS
            | COGNITION_SHELL_SESSION_RUN
            | COGNITION_SHELL_SESSION_INTERRUPT
            | COGNITION_CODER_SHELL_RUN
            | COGNITION_CODER_SHELL_STATUS
    )
}

/// Sidecar sessions retain their existing executor/admin boundary. Publishing
/// terminal controls for native Assistant commands must not let a continuation
/// use the daemon's self credential to take over an unrelated human terminal.
fn ensure_shared_shell_authority() -> StasisResult<()> {
    if CODER_SHELL_STATE.try_with(|_| ()).is_ok() {
        return Ok(());
    }
    let allowed = crate::agent_runtime::execution_context::active_turn_execution_context()
        .is_some_and(|turn| {
            turn.principal()
                .capabilities()
                .contains(crate::request_principal::Capability::AdminExecute)
        });
    if allowed {
        Ok(())
    } else {
        Err(StasisError::PortFailure("shared shell sessions require an admitted Coder or execution administration; native Assistant terminals are controlled by their owning turn. Allowed path: use cognition_shell_run, or admit a Coder with a bound undertaking.".into()))
    }
}

fn daemon_base() -> String {
    crate::daemon_self_url::daemon_self_base_url()
}

fn allowed_roots() -> Vec<PathBuf> {
    let mut roots = vec![crate::grapheme_script::store::GraphemeScriptStore::root_dir()];
    roots.extend(crate::daemon::shell_session_host::forge_worktree_roots_for_tools());
    roots
}

tokio::task_local! {
    // Set only by the native Coder registry after Forge admission. This is not
    // model input and does not grant other sessions access to this checkout.
    static CODER_TOOL_ROOT: PathBuf;
}

pub(crate) async fn with_coder_tool_root<T>(
    root: PathBuf,
    invocation: impl std::future::Future<Output = T>,
) -> T {
    CODER_TOOL_ROOT.scope(root, invocation).await
}

pub(crate) fn admitted_coder_tool_root() -> Option<PathBuf> {
    CODER_TOOL_ROOT.try_with(Clone::clone).ok()
}

fn resolve_root(root: Option<&str>) -> StasisResult<PathBuf> {
    resolve_read_root(root, admitted_coder_tool_root())
}

pub(crate) fn resolve_read_root(
    root: Option<&str>,
    coder_root: Option<PathBuf>,
) -> StasisResult<PathBuf> {
    let base = match root.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => PathBuf::from(raw),
        None => crate::grapheme_script::store::GraphemeScriptStore::root_dir(),
    };
    let canon = base.canonicalize().map_err(|err| {
        StasisError::PortFailure(format!(
            "cannot resolve coding root {}: {err}",
            base.display()
        ))
    })?;
    if let Some(root) = coder_root {
        let root = root.canonicalize().map_err(|err| {
            StasisError::PortFailure(format!("cannot resolve admitted Coder root: {err}"))
        })?;
        if !canon.starts_with(&root) {
            return Err(StasisError::PortFailure(format!(
                "root escapes admitted Coder checkout: {}",
                canon.display()
            )));
        }
        return Ok(canon);
    }
    let allowed: Vec<PathBuf> = allowed_roots()
        .into_iter()
        .filter_map(|root| root.canonicalize().ok())
        .collect();
    if !allowed.iter().any(|root| canon.starts_with(root)) {
        return Err(StasisError::PortFailure(format!(
            "root not under allowed workshop roots: {}",
            canon.display()
        )));
    }
    Ok(canon)
}

fn resolve_path(root: &Path, rel: &str) -> StasisResult<PathBuf> {
    if rel.trim().is_empty() {
        return Err(StasisError::PortFailure("path is required".into()));
    }
    let path = if Path::new(rel).is_absolute() {
        PathBuf::from(rel)
    } else {
        root.join(rel)
    };
    let authority_path = if path.exists() {
        path.canonicalize().map_err(|err| {
            StasisError::PortFailure(format!("cannot resolve {}: {err}", path.display()))
        })?
    } else {
        let mut ancestor = path.parent();
        let mut resolved_parent = None;
        while let Some(candidate) = ancestor {
            if candidate.exists() {
                resolved_parent = Some(candidate.canonicalize().map_err(|err| {
                    StasisError::PortFailure(format!(
                        "cannot resolve parent {}: {err}",
                        candidate.display()
                    ))
                })?);
                break;
            }
            ancestor = candidate.parent();
        }
        resolved_parent.ok_or_else(|| {
            StasisError::PortFailure(format!("path has no existing parent: {}", path.display()))
        })?
    };
    if !authority_path.starts_with(root) {
        return Err(StasisError::PortFailure(format!(
            "path escapes root: {}",
            path.display()
        )));
    }
    Ok(path)
}

fn content_digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn accept_shell_ready_watermark(next_sequence: &mut u64, sequence: u64) {
    // The host is authoritative here: a replacement may restart sequencing.
    *next_sequence = sequence;
}

fn verify_expected_digest(path: &Path, expected: &str) -> StasisResult<Option<Vec<u8>>> {
    let expected = expected.trim();
    let expected = expected.strip_prefix("sha256:").unwrap_or(expected);
    let expected = if expected.len() == 64 && expected.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        format!("sha256:{}", expected.to_ascii_lowercase())
    } else {
        expected.to_owned()
    };
    match std::fs::read(path) {
        Ok(bytes) => {
            let actual = content_digest(&bytes);
            if expected != actual {
                return Err(StasisError::PortFailure(format!(
                    "file {} changed since it was read: expected digest {expected}, current digest is {actual}; read it again before retrying",
                    path.display(),
                )));
            }
            Ok(Some(bytes))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && expected == "missing" => Ok(None),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(StasisError::PortFailure(format!(
                "file {} no longer exists: expected digest {expected}; for an intended creation, retry with expected_sha256: 'missing'",
                path.display(),
            )))
        }
        Err(err) => Err(StasisError::PortFailure(format!(
            "read {}: {err}",
            path.display()
        ))),
    }
}

async fn daemon_post(path: &str, body: Value) -> StasisResult<Value> {
    decode_daemon_response(post_session_request(path, body).await?).await
}

async fn post_session_request(path: &str, body: Value) -> StasisResult<reqwest::Response> {
    let client = crate::daemon_self_url::authenticated_http_client().map_err(|error| {
        StasisError::PortFailure(format!("daemon session authorization: {error}"))
    })?;
    let url = format!("{}{path}", daemon_base().trim_end_matches('/'));
    client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| StasisError::PortFailure(format!("daemon session proxy: {e}")))
}

async fn daemon_get(path: &str) -> StasisResult<Value> {
    let client = crate::daemon_self_url::authenticated_http_client().map_err(|error| {
        StasisError::PortFailure(format!("daemon session authorization: {error}"))
    })?;
    let url = format!("{}{path}", daemon_base().trim_end_matches('/'));
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| StasisError::PortFailure(format!("daemon session proxy: {e}")))?;
    decode_daemon_response(resp).await
}

async fn decode_daemon_response(response: reqwest::Response) -> StasisResult<Value> {
    let status = response.status();
    let bytes = response.bytes().await.map_err(|error| {
        StasisError::PortFailure(format!("daemon response read failed: {error}"))
    })?;
    decode_daemon_response_bytes(status, &bytes)
}

fn decode_daemon_response_bytes(status: reqwest::StatusCode, bytes: &[u8]) -> StasisResult<Value> {
    if status.is_success() {
        return serde_json::from_slice(bytes).map_err(|error| {
            StasisError::PortFailure(format!("daemon {status} returned invalid JSON: {error}"))
        });
    }

    let detail = serde_json::from_slice::<Value>(bytes)
        .map(|value| value.to_string())
        .unwrap_or_else(|_| String::from_utf8_lossy(bytes).trim().to_string());
    let detail = if detail.is_empty() {
        "empty response body".to_string()
    } else {
        detail
    };
    Err(StasisError::PortFailure(format!(
        "daemon {status}: {detail}"
    )))
}

pub(crate) async fn destroy_turn_shell_session(session_id: &str) -> StasisResult<()> {
    let response = daemon_post(
        &format!("/v1/sessions/shell/{session_id}/signal"),
        json!({ "signal": "destroy" }),
    )
    .await?;
    if response.get("terminated").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(StasisError::PortFailure(
            "host did not confirm PTY termination".into(),
        ))
    }
}

async fn create_bound_shell_session(
    work_id: Option<&str>,
    lease_id: Option<&str>,
    lease_generation: Option<u64>,
    attempt_id: Option<&str>,
) -> StasisResult<Value> {
    let turn_owner = if let Ok(state) = CODER_SHELL_STATE.try_with(Clone::clone) {
        state.lock().await.owner_path.clone()
    } else {
        None
    };
    let mut created = daemon_post(
        "/v1/sessions/shell",
        json!({
            "work_id": work_id.filter(|value| !value.trim().is_empty()),
            "lease_id": lease_id.filter(|value| !value.trim().is_empty()),
            "lease_generation": lease_generation,
            "attempt_id": attempt_id,
            "cwd": Value::Null,
            "argv": agent_shell_argv(&std::env::var("SHELL").unwrap_or_default()),
            "turn_owner": turn_owner,
        }),
    )
    .await?;
    let session_id = daemon_session_id(&created)?;
    // Register ownership before awaiting startup so cancellation can unwind it.
    if let Ok(state) = CODER_SHELL_STATE.try_with(Clone::clone) {
        state.lock().await.owned_sessions.insert(session_id.clone());
    }
    if !cfg!(windows) {
        match wait_for_agent_shell(&session_id).await {
            Ok(sequence) => created["next_sequence"] = Value::from(sequence),
            Err(error) => {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    destroy_turn_shell_session(&session_id),
                )
                .await
                {
                    Ok(Ok(())) => {
                        if let Ok(state) = CODER_SHELL_STATE.try_with(Clone::clone) {
                            state.lock().await.forget_confirmed_session(&session_id);
                        }
                    }
                    _ => tracing::warn!(%session_id, "failed shell startup cleanup unconfirmed"),
                }
                return Err(error);
            }
        }
    }
    Ok(created)
}

// Only agent-created sessions use this profile. Home's human Terminal still
// opens the configured login shell through the unchanged session API.
const AGENT_SHELL_READY: &str = "__MEDOUSA_SHELL_READY__";
const AGENT_SHELL_STARTUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

async fn wait_for_agent_shell(session_id: &str) -> StasisResult<u64> {
    // Replay from creation so a fast shell can become ready before attachment.
    let mut readiness = ShellCommand::new(String::new(), Some(AGENT_SHELL_READY), 0);
    let deadline = tokio::time::Instant::now() + AGENT_SHELL_STARTUP_TIMEOUT;
    loop {
        let cursor = readiness.next_sequence;
        let observe = observe_session_input(session_id, None, 1_000, Some(cursor), &mut readiness);
        tokio::time::timeout_at(deadline, observe).await.map_err(|_| {
            StasisError::PortFailure(format!(
                "shell startup timed out after {} seconds before command submission. Check the workshop shell login profile for prompts or stalled commands.",
                AGENT_SHELL_STARTUP_TIMEOUT.as_secs(),
            ))
        })??;
        if readiness.output.exit_code() == Some(0) {
            return Ok(readiness.next_sequence);
        }
        if readiness.completed() {
            return Err(StasisError::PortFailure(
                "shell exited before startup completed".into(),
            ));
        }
    }
}

fn agent_shell_argv(shell: &str) -> Vec<String> {
    if cfg!(windows) {
        return Vec::new();
    }
    // Load login PATH exports without inviting interactive plugins to prompt
    // before the agent can observe readiness or send its first command.
    let (program, flags) = if shell.ends_with("/bash") || shell.ends_with("/zsh") {
        (shell, "-lc")
    } else {
        ("/bin/sh", "-c")
    };
    let setup = concat!(
        "stty -echo -icanon min 1 time 0 || exit 1; ",
        "export PAGER=cat GIT_PAGER=cat SYSTEMD_PAGER=cat LESS=FRX ",
        "TERM=dumb NO_COLOR=1 CLICOLOR=0 FORCE_COLOR=0 ",
        "PS1='' PS2='' ENV=/dev/null BASH_ENV=/dev/null; "
    );
    vec![
        program.into(),
        flags.into(),
        format!(
            "{setup}printf '\\n%s:begin\\n%s:0\\n' '{AGENT_SHELL_READY}' '{AGENT_SHELL_READY}'; exec /bin/sh -i"
        ),
    ]
}

fn daemon_session_id(response: &Value) -> StasisResult<String> {
    response
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| StasisError::PortFailure("daemon did not return session_id".into()))
}

fn root_and_path(path: &str, requested_root: Option<&str>) -> StasisResult<(PathBuf, PathBuf)> {
    let root = resolve_root(requested_root)?;
    let resolved = resolve_path(&root, path)?;
    Ok((root, resolved))
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

struct CognitionCodeReadTool;
struct CognitionCodeSearchTool;
struct CognitionCodeApplyPatchTool;
struct CognitionShellSessionStatusTool;
struct CognitionShellSessionRunTool;
struct CognitionShellSessionInterruptTool;
struct CognitionCoderShellRunTool;
struct CognitionCoderShellStatusTool;

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct CodeReadInput {
    /// Absolute or root-relative file path
    pub(crate) path: String,
    /// Optional explicit root (default: scripts library)
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) root: CompatOption<String>,
    /// Optional 1-based inclusive line start
    #[serde(default)]
    #[schemars(
        with = "u64",
        range(min = 1),
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) line_start: CompatOption<u64>,
    /// Optional 1-based inclusive line end
    #[serde(default)]
    #[schemars(
        with = "u64",
        range(min = 1),
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) line_end: CompatOption<u64>,
    /// Optional 0-based byte start; cannot be combined with line ranges
    #[serde(default)]
    #[schemars(
        with = "u64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) byte_start: CompatOption<u64>,
    /// Optional exclusive byte end; cannot be combined with line ranges
    #[serde(default)]
    #[schemars(
        with = "u64",
        range(min = 1),
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) byte_end: CompatOption<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum CodeReadStatus {
    Complete,
    OrientationRequired,
    Range,
    Partial,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum CodeReadEncoding {
    Utf8,
    Utf8Lossy,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadSuggestion {
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
    path: String,
    root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line_start: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line_end: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    byte_start: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    byte_end: Option<u64>,
}

impl CodeReadSuggestion {
    fn byte(path: &Path, root: &Path, byte_start: u64, byte_end: u64) -> Self {
        Self {
            purpose: None,
            path: path.display().to_string(),
            root: root.display().to_string(),
            line: None,
            line_start: None,
            line_end: None,
            byte_start: Some(byte_start),
            byte_end: Some(byte_end),
        }
    }

    fn line(
        purpose: &'static str,
        path: &Path,
        root: &Path,
        line_start: usize,
        line_end: usize,
    ) -> Self {
        Self {
            purpose: Some(purpose.to_string()),
            path: path.display().to_string(),
            root: root.display().to_string(),
            line: None,
            line_start: Some(line_start),
            line_end: Some(line_end),
            byte_start: None,
            byte_end: None,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadObservedCoverage {
    complete: bool,
    observed_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_bytes: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadCompleteCoverage {
    complete: bool,
    byte_start: usize,
    byte_end: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadLineRequest {
    line_start: usize,
    line_end: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadByteRequest {
    byte_start: u64,
    byte_end: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadLineCoverage {
    complete: bool,
    line_start: Option<usize>,
    line_end: Option<usize>,
    byte_start: Option<u64>,
    byte_end: Option<u64>,
    returned_bytes: usize,
    metadata_complete: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadByteCoverage {
    complete: bool,
    byte_start: u64,
    byte_end: u64,
    returned_bytes: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadNonUtf8Orientation {
    reason: String,
    message: String,
    suggested_reads: Vec<CodeReadSuggestion>,
    invalid_utf8_at: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadOversizedOrientation {
    reason: String,
    message: String,
    whole_read_limit_bytes: u64,
    range_read_limit_bytes: usize,
    max_range_lines: usize,
    metadata_complete: bool,
    suggested_reads: Vec<CodeReadSuggestion>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadLineScanOrientation {
    reason: String,
    message: String,
    suggested_reads: Vec<CodeReadSuggestion>,
    metadata_scan_limit_bytes: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadLineOrientation {
    reason: String,
    next_read: Option<CodeReadSuggestion>,
    max_range_bytes: usize,
    max_range_lines: usize,
    file_ended_with_newline: Option<bool>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeReadByteOrientation {
    reason: String,
    next_read: Option<CodeReadSuggestion>,
    max_range_bytes: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
enum CodeReadOutput {
    NonUtf8 {
        ok: bool,
        read_status: CodeReadStatus,
        path: String,
        root: String,
        bytes: u64,
        digest: String,
        content: Option<String>,
        coverage: CodeReadObservedCoverage,
        orientation: CodeReadNonUtf8Orientation,
    },
    Complete {
        ok: bool,
        read_status: CodeReadStatus,
        path: String,
        root: String,
        bytes: usize,
        total_lines: usize,
        digest: String,
        coverage: CodeReadCompleteCoverage,
        content: String,
    },
    Oversized {
        ok: bool,
        read_status: CodeReadStatus,
        path: String,
        root: String,
        bytes: u64,
        total_lines: Option<usize>,
        digest: Option<String>,
        content: Option<String>,
        coverage: CodeReadObservedCoverage,
        orientation: CodeReadOversizedOrientation,
    },
    LineScanBudget {
        ok: bool,
        read_status: CodeReadStatus,
        path: String,
        root: String,
        bytes: u64,
        total_lines: Option<usize>,
        digest: Option<String>,
        content: Option<String>,
        coverage: CodeReadObservedCoverage,
        orientation: CodeReadLineScanOrientation,
    },
    LineRange {
        ok: bool,
        read_status: CodeReadStatus,
        path: String,
        root: String,
        bytes: u64,
        total_lines: Option<usize>,
        digest: Option<String>,
        requested: CodeReadLineRequest,
        coverage: CodeReadLineCoverage,
        encoding: CodeReadEncoding,
        content: String,
        orientation: CodeReadLineOrientation,
    },
    ByteRange {
        ok: bool,
        read_status: CodeReadStatus,
        path: String,
        root: String,
        bytes: u64,
        total_lines: Option<usize>,
        digest: Option<String>,
        requested: CodeReadByteRequest,
        coverage: CodeReadByteCoverage,
        encoding: CodeReadEncoding,
        content: String,
        orientation: CodeReadByteOrientation,
    },
}

#[medousa_tool(id = COGNITION_CODE_READ_ID)]
impl CognitionCodeReadTool {
    /// Read a whole text file or a bounded line or byte range. Oversized requests return range guidance.
    async fn invoke_typed(&self, input: CodeReadInput) -> stasis::prelude::Result<CodeReadOutput> {
        let requested_root = input.root.as_ref().cloned();
        let (root, path) = root_and_path(&input.path, requested_root.as_deref())?;
        tokio::task::spawn_blocking(move || code_read_observation(&root, &path, &input))
            .await
            .map_err(|err| StasisError::PortFailure(format!("code_read task failed: {err}")))?
    }
}

fn code_read_observation(
    root: &Path,
    path: &Path,
    input: &CodeReadInput,
) -> StasisResult<CodeReadOutput> {
    let line_start = input.line_start.as_ref().copied();
    let line_end = input.line_end.as_ref().copied();
    let byte_start = input.byte_start.as_ref().copied();
    let byte_end = input.byte_end.as_ref().copied();
    let has_line_range = line_start.is_some() || line_end.is_some();
    let has_byte_range = byte_start.is_some() || byte_end.is_some();
    if has_line_range && has_byte_range {
        return Err(StasisError::PortFailure(
            "code_read accepts either a line range or a byte range, not both".into(),
        ));
    }

    let metadata = std::fs::metadata(path)
        .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
    if !metadata.is_file() {
        return Err(StasisError::PortFailure(format!(
            "code_read target is not a file: {}",
            path.display()
        )));
    }
    let file_bytes = metadata.len();
    if !has_line_range && !has_byte_range && file_bytes <= MAX_CODE_READ_BYTES {
        let bytes = std::fs::read(path)
            .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
        let digest = content_digest(&bytes);
        let content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(error) => {
                return Ok(CodeReadOutput::NonUtf8 {
                    ok: true,
                    read_status: CodeReadStatus::OrientationRequired,
                    path: path.display().to_string(),
                    root: root.display().to_string(),
                    bytes: file_bytes,
                    digest,
                    content: None,
                    coverage: CodeReadObservedCoverage {
                        complete: false,
                        observed_bytes: 0,
                        file_bytes: None,
                    },
                    orientation: CodeReadNonUtf8Orientation {
                        reason: "file_is_not_utf8_text".to_string(),
                        message: "Whole-file text decoding is unavailable. Use a bounded byte range for lossy orientation or a binary-aware domain tool.".to_string(),
                        suggested_reads: vec![CodeReadSuggestion::byte(
                            path,
                            root,
                            0,
                            (MAX_CODE_RANGE_BYTES as u64).min(file_bytes),
                        )],
                        invalid_utf8_at: error.utf8_error().valid_up_to(),
                    },
                });
            }
        };
        return Ok(CodeReadOutput::Complete {
            ok: true,
            read_status: CodeReadStatus::Complete,
            path: path.display().to_string(),
            root: root.display().to_string(),
            bytes: content.len(),
            total_lines: text_line_count(&content),
            digest,
            coverage: CodeReadCompleteCoverage {
                complete: true,
                byte_start: 0,
                byte_end: content.len(),
            },
            content,
        });
    }

    if has_line_range {
        return read_line_range(root, path, file_bytes, line_start, line_end);
    }
    if has_byte_range {
        return read_byte_range(root, path, file_bytes, byte_start, byte_end);
    }

    oversized_file_orientation(root, path, file_bytes)
}

fn oversized_file_orientation(
    root: &Path,
    path: &Path,
    file_bytes: u64,
) -> StasisResult<CodeReadOutput> {
    let metadata = scan_text_metadata(path, file_bytes <= MAX_CODE_ORIENTATION_SCAN_BYTES)?;
    let suggested_reads = if let Some(total_lines) = metadata.total_lines {
        let tail_start = total_lines
            .saturating_sub(DEFAULT_CODE_RANGE_LINES)
            .saturating_add(1)
            .max(1);
        let middle_start = (total_lines / 2)
            .saturating_sub(DEFAULT_CODE_RANGE_LINES / 2)
            .max(1);
        vec![
            CodeReadSuggestion::line(
                "orient_from_file_start",
                path,
                root,
                1,
                DEFAULT_CODE_RANGE_LINES.min(total_lines),
            ),
            CodeReadSuggestion::line(
                "inspect_file_middle",
                path,
                root,
                middle_start,
                middle_start
                    .saturating_add(DEFAULT_CODE_RANGE_LINES - 1)
                    .min(total_lines),
            ),
            CodeReadSuggestion::line("orient_from_file_end", path, root, tail_start, total_lines),
        ]
    } else {
        let tail_start = file_bytes.saturating_sub(MAX_CODE_RANGE_BYTES as u64);
        let mut start =
            CodeReadSuggestion::byte(path, root, 0, (MAX_CODE_RANGE_BYTES as u64).min(file_bytes));
        start.purpose = Some("inspect_file_start".to_string());
        let mut end = CodeReadSuggestion::byte(path, root, tail_start, file_bytes);
        end.purpose = Some("inspect_file_end".to_string());
        vec![start, end]
    };
    Ok(CodeReadOutput::Oversized {
        ok: true,
        read_status: CodeReadStatus::OrientationRequired,
        path: path.display().to_string(),
        root: root.display().to_string(),
        bytes: file_bytes,
        total_lines: metadata.total_lines,
        digest: metadata.digest,
        content: None,
        coverage: CodeReadObservedCoverage {
            complete: false,
            observed_bytes: 0,
            file_bytes: Some(file_bytes),
        },
        orientation: CodeReadOversizedOrientation {
            reason: "file_exceeds_whole_read_budget".to_string(),
            message: "The file is available, but a whole-file response would exceed the model-safe read budget. Continue with one of the suggested line or byte ranges.".to_string(),
            whole_read_limit_bytes: MAX_CODE_READ_BYTES,
            range_read_limit_bytes: MAX_CODE_RANGE_BYTES,
            max_range_lines: MAX_CODE_RANGE_LINES,
            metadata_complete: metadata.complete,
            suggested_reads,
        },
    })
}

fn read_line_range(
    root: &Path,
    path: &Path,
    file_bytes: u64,
    requested_start: Option<u64>,
    requested_end: Option<u64>,
) -> StasisResult<CodeReadOutput> {
    let start = requested_start.unwrap_or(1).max(1) as usize;
    let requested_end = requested_end
        .map(|value| value.max(start as u64) as usize)
        .unwrap_or_else(|| start.saturating_add(DEFAULT_CODE_RANGE_LINES - 1));
    if file_bytes > MAX_CODE_ORIENTATION_SCAN_BYTES {
        return Ok(CodeReadOutput::LineScanBudget {
            ok: true,
            read_status: CodeReadStatus::OrientationRequired,
            path: path.display().to_string(),
            root: root.display().to_string(),
            bytes: file_bytes,
            total_lines: None,
            digest: None,
            content: None,
            coverage: CodeReadObservedCoverage {
                complete: false,
                observed_bytes: 0,
                file_bytes: None,
            },
            orientation: CodeReadLineScanOrientation {
                reason: "line_index_scan_budget_exceeded".to_string(),
                message: "This file is too large for a bounded line-index scan. Continue with byte ranges or search for a narrower anchor.".to_string(),
                suggested_reads: vec![CodeReadSuggestion::byte(
                    path,
                    root,
                    0,
                    (MAX_CODE_RANGE_BYTES as u64).min(file_bytes),
                )],
                metadata_scan_limit_bytes: MAX_CODE_ORIENTATION_SCAN_BYTES,
            },
        });
    }
    let effective_end = requested_end.min(start.saturating_add(MAX_CODE_RANGE_LINES - 1));
    let file = std::fs::File::open(path)
        .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = Vec::new();
    let mut content = Vec::new();
    let mut line_number = 0usize;
    let mut returned_start = None;
    let mut returned_end = None;
    let mut byte_offset = 0u64;
    let mut returned_byte_start = None;
    let mut returned_byte_end = None;
    let request_clamped = requested_end > effective_end;
    let mut output_limited = false;
    let mut oversized_line = None;
    let mut last_byte = None;

    let scan_complete = loop {
        buffer.clear();
        let read = reader
            .read_until(b'\n', &mut buffer)
            .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
        if read == 0 {
            break true;
        }
        line_number = line_number.saturating_add(1);
        last_byte = buffer.last().copied();
        hasher.update(&buffer);
        let next_offset = byte_offset.saturating_add(read as u64);
        if line_number >= start && line_number <= effective_end {
            if content.len().saturating_add(buffer.len()) > MAX_CODE_RANGE_BYTES {
                output_limited = true;
                oversized_line.get_or_insert((line_number, byte_offset, next_offset));
            } else if !output_limited {
                returned_start.get_or_insert(line_number);
                returned_end = Some(line_number);
                returned_byte_start.get_or_insert(byte_offset);
                returned_byte_end = Some(next_offset);
                content.extend_from_slice(&buffer);
            }
        }
        byte_offset = next_offset;
        if line_number >= effective_end {
            break byte_offset >= file_bytes;
        }
    };

    let encoding = if std::str::from_utf8(&content).is_ok() {
        CodeReadEncoding::Utf8
    } else {
        CodeReadEncoding::Utf8Lossy
    };
    let returned_bytes = content.len();
    let content = String::from_utf8_lossy(&content).into_owned();
    let total_lines = scan_complete.then_some(line_number);
    let digest = scan_complete.then(|| format!("sha256:{:x}", hasher.finalize()));
    let returned_end_value = returned_end.unwrap_or(start.saturating_sub(1));
    let has_more = total_lines
        .map(|total| returned_end_value < total)
        .unwrap_or(returned_end_value <= effective_end);
    let next_line = if has_more {
        Some(returned_end_value.saturating_add(1).max(start))
    } else {
        None
    };
    let file_complete =
        returned_start == Some(1) && total_lines.is_some_and(|total| returned_end == Some(total));
    let continuation = oversized_line
        .map(|(line, byte_start, byte_end)| {
            let mut suggestion = CodeReadSuggestion::byte(
                path,
                root,
                byte_start,
                byte_start
                    .saturating_add(MAX_CODE_RANGE_BYTES as u64)
                    .min(byte_end),
            );
            suggestion.purpose = Some("continue_within_oversized_line".to_string());
            suggestion.line = Some(line);
            suggestion
        })
        .or_else(|| {
            next_line.map(|line_start| {
                CodeReadSuggestion::line(
                    "continue_by_line",
                    path,
                    root,
                    line_start,
                    line_start.saturating_add(DEFAULT_CODE_RANGE_LINES - 1),
                )
            })
        });
    Ok(CodeReadOutput::LineRange {
        ok: true,
        read_status: if request_clamped || output_limited {
            CodeReadStatus::Partial
        } else {
            CodeReadStatus::Range
        },
        path: path.display().to_string(),
        root: root.display().to_string(),
        bytes: file_bytes,
        total_lines,
        digest,
        requested: CodeReadLineRequest {
            line_start: start,
            line_end: requested_end,
        },
        coverage: CodeReadLineCoverage {
            complete: file_complete,
            line_start: returned_start,
            line_end: returned_end,
            byte_start: returned_byte_start,
            byte_end: returned_byte_end,
            returned_bytes,
            metadata_complete: scan_complete,
        },
        encoding,
        content,
        orientation: CodeReadLineOrientation {
            reason: if request_clamped || output_limited {
                "range_bounded_by_response_budget"
            } else {
                "requested_range_returned"
            }
            .to_string(),
            next_read: continuation,
            max_range_bytes: MAX_CODE_RANGE_BYTES,
            max_range_lines: MAX_CODE_RANGE_LINES,
            file_ended_with_newline: scan_complete.then_some(last_byte == Some(b'\n')),
        },
    })
}

fn read_byte_range(
    root: &Path,
    path: &Path,
    file_bytes: u64,
    requested_start: Option<u64>,
    requested_end: Option<u64>,
) -> StasisResult<CodeReadOutput> {
    let start = requested_start.unwrap_or(0).min(file_bytes);
    let requested_end = requested_end
        .unwrap_or_else(|| start.saturating_add(MAX_CODE_RANGE_BYTES as u64))
        .max(start)
        .min(file_bytes);
    let effective_end = requested_end.min(start.saturating_add(MAX_CODE_RANGE_BYTES as u64));
    let mut file = std::fs::File::open(path)
        .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
    file.seek(SeekFrom::Start(start))
        .map_err(|err| StasisError::PortFailure(format!("seek {}: {err}", path.display())))?;
    let mut bytes = vec![0u8; effective_end.saturating_sub(start) as usize];
    file.read_exact(&mut bytes)
        .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
    let encoding = if std::str::from_utf8(&bytes).is_ok() {
        CodeReadEncoding::Utf8
    } else {
        CodeReadEncoding::Utf8Lossy
    };
    let content = String::from_utf8_lossy(&bytes).into_owned();
    let next_read = (effective_end < file_bytes).then(|| {
        CodeReadSuggestion::byte(
            path,
            root,
            effective_end,
            effective_end
                .saturating_add(MAX_CODE_RANGE_BYTES as u64)
                .min(file_bytes),
        )
    });
    Ok(CodeReadOutput::ByteRange {
        ok: true,
        read_status: if effective_end < requested_end {
            CodeReadStatus::Partial
        } else {
            CodeReadStatus::Range
        },
        path: path.display().to_string(),
        root: root.display().to_string(),
        bytes: file_bytes,
        total_lines: None,
        digest: None,
        requested: CodeReadByteRequest {
            byte_start: start,
            byte_end: requested_end,
        },
        coverage: CodeReadByteCoverage {
            complete: start == 0 && effective_end == file_bytes,
            byte_start: start,
            byte_end: effective_end,
            returned_bytes: bytes.len(),
        },
        encoding,
        content,
        orientation: CodeReadByteOrientation {
            reason: if effective_end < requested_end {
                "range_bounded_by_response_budget"
            } else {
                "requested_range_returned"
            }
            .to_string(),
            next_read,
            max_range_bytes: MAX_CODE_RANGE_BYTES,
        },
    })
}

struct CodeFileMetadata {
    digest: Option<String>,
    total_lines: Option<usize>,
    complete: bool,
}

fn scan_text_metadata(path: &Path, scan: bool) -> StasisResult<CodeFileMetadata> {
    if !scan {
        return Ok(CodeFileMetadata {
            digest: None,
            total_lines: None,
            complete: false,
        });
    }
    let mut file = std::fs::File::open(path)
        .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut bytes = 0usize;
    let mut newline_count = 0usize;
    let mut last_byte = None;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|err| StasisError::PortFailure(format!("read {}: {err}", path.display())))?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        hasher.update(chunk);
        bytes = bytes.saturating_add(read);
        newline_count =
            newline_count.saturating_add(chunk.iter().filter(|byte| **byte == b'\n').count());
        last_byte = chunk.last().copied();
    }
    let total_lines = if bytes == 0 {
        0
    } else {
        newline_count + usize::from(last_byte != Some(b'\n'))
    };
    Ok(CodeFileMetadata {
        digest: Some(format!("sha256:{:x}", hasher.finalize())),
        total_lines: Some(total_lines),
        complete: true,
    })
}

fn text_line_count(content: &str) -> usize {
    if content.is_empty() {
        0
    } else {
        content
            .as_bytes()
            .iter()
            .filter(|byte| **byte == b'\n')
            .count()
            + usize::from(!content.ends_with('\n'))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct CodeSearchInput {
    pub(crate) query: String,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) root: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "i64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) max_results: CompatOption<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeSearchMatch {
    path: String,
    lines: Vec<usize>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeSearchOutput {
    ok: bool,
    root: String,
    query: String,
    results: Vec<CodeSearchMatch>,
}

#[medousa_tool(id = COGNITION_CODE_SEARCH_ID)]
impl CognitionCodeSearchTool {
    /// Search for a substring under the scripts root or a Forge worktree.
    async fn invoke_typed(
        &self,
        input: CodeSearchInput,
    ) -> stasis::prelude::Result<CodeSearchOutput> {
        if input.query.chars().count() > 512 {
            return Err(StasisError::PortFailure(
                "query exceeds 512 characters".into(),
            ));
        }
        let requested_root = input.root.into_option();
        let root = resolve_root(requested_root.as_deref())?;
        let max = input.max_results.into_option().unwrap_or(50).clamp(1, 500) as usize;

        let mut results = Vec::new();
        let mut scanned = 0usize;
        search_dir(&root, &root, &input.query, max, &mut scanned, &mut results)
            .map_err(|e| StasisError::PortFailure(e.to_string()))?;
        Ok(CodeSearchOutput {
            ok: true,
            root: root.display().to_string(),
            query: input.query,
            results,
        })
    }
}

fn search_dir(
    dir: &Path,
    root: &Path,
    query: &str,
    max: usize,
    scanned: &mut usize,
    out: &mut Vec<CodeSearchMatch>,
) -> std::io::Result<()> {
    const MAX_SCANNED_FILES: usize = 20_000;
    const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
    if out.len() >= max || *scanned >= MAX_SCANNED_FILES {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            search_dir(&path, root, query, max, scanned, out)?;
        } else if path.is_file() {
            *scanned += 1;
            if entry.metadata()?.len() > MAX_SEARCH_FILE_BYTES {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            if content.contains(query) {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                let lines: Vec<usize> = content
                    .lines()
                    .enumerate()
                    .filter(|(_, l)| l.contains(query))
                    .map(|(i, _)| i + 1)
                    .take(5)
                    .collect();
                out.push(CodeSearchMatch {
                    path: rel.display().to_string(),
                    lines,
                });
                if out.len() >= max || *scanned >= MAX_SCANNED_FILES {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct CodeApplyPatchInput {
    #[serde(default)]
    pub(crate) edits: Option<Vec<crate::code_edits::CodeEdit>>,
    pub(crate) path: String,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) root: CompatOption<String>,
    /// Full file content (write)
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) content: CompatOption<String>,
    /// Exact snippet to replace
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) find: CompatOption<String>,
    /// Replacement for `find`
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) replace: CompatOption<String>,
    /// Digest returned by code_read, or `missing` for a new file. Null/missing
    /// values receive a recoverable tool error rather than a schema failure.
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    pub(crate) expected_sha256: CompatOption<String>,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum CodeApplyMode {
    Write,
    Patch,
    Batch,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CodeApplyPatchOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    applied_edits: Option<usize>,
    ok: bool,
    mode: CodeApplyMode,
    path: String,
    root: String,
    bytes: usize,
    digest: String,
}

/// Remove staged bytes if the caller is cancelled before publication.
struct BatchStagingFile(Option<PathBuf>);

impl Drop for BatchStagingFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                let _ = tokio::fs::remove_file(path).await;
            });
        }
    }
}

/// Stage and publish one complete replacement, preserving file permissions.
async fn atomic_batch_write(path: &Path, original: &[u8], next: &str) -> StasisResult<()> {
    use tokio::io::AsyncWriteExt;
    // Concurrent native batch commits cannot publish against the same revision.
    static COMMITS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _commit = COMMITS.lock().await;
    let temp = path.with_file_name(format!(".medousa-edit-{}", uuid::Uuid::new_v4()));
    let mut staging = BatchStagingFile(None);
    let result: std::io::Result<()> = async {
        let metadata = tokio::fs::symlink_metadata(path).await?;
        if !metadata.file_type().is_file() {
            return Err(std::io::Error::other(
                "batch edit target must remain a regular file",
            ));
        }
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .await?;
        staging.0 = Some(temp.clone());
        file.set_permissions(metadata.permissions()).await?;
        file.write_all(next.as_bytes()).await?;
        file.sync_all().await?;
        drop(file);
        if tokio::fs::read(path).await? != original {
            return Err(std::io::Error::other(
                "file changed during batch edit; read the current revision before retrying",
            ));
        }
        tokio::fs::rename(&temp, path).await
    }
    .await;
    if result.is_err() && staging.0.is_some() {
        let _ = tokio::fs::remove_file(&temp).await;
    }
    staging.0 = None;
    result.map_err(|error| StasisError::PortFailure(format!("batch edit commit failed: {error}")))
}

#[medousa_tool(id = COGNITION_CODE_APPLY_PATCH_ID)]
impl CognitionCodeApplyPatchTool {
    /// Write full content or replace an exact snippet in a file under the session root or Forge worktree.
    async fn invoke_typed(
        &self,
        input: CodeApplyPatchInput,
    ) -> stasis::prelude::Result<CodeApplyPatchOutput> {
        let requested_root = input.root.into_option();
        let content = input.content.into_option();
        let find = input.find.into_option();
        let replace = input.replace.into_option();
        crate::code_edits::validate_edit_mode(
            input.edits.as_deref(),
            content.as_deref(),
            find.as_deref(),
            replace.as_deref(),
        )
        .map_err(crate::code_edits::rejected)?;
        let (root, path) = root_and_path(&input.path, requested_root.as_deref())?;
        let expected_digest = input.expected_sha256.into_option().unwrap_or_default();
        let expected_digest = expected_digest.trim();
        if expected_digest.is_empty() {
            return Err(crate::code_edits::rejected(
                "expected_sha256 must be the digest returned by code_read, or 'missing' for a new file; read the file and retry",
            ));
        }
        let existing =
            verify_expected_digest(&path, expected_digest).map_err(crate::code_edits::rejected)?;
        if let Some(edits) = input.edits {
            let existing = existing
                .ok_or_else(|| crate::code_edits::rejected("cannot batch edit a missing file"))?;
            let original = std::str::from_utf8(&existing)
                .map_err(|_| crate::code_edits::rejected("patch target is not UTF-8 text"))?;
            let next = crate::code_edits::apply_edits(original, &edits, MAX_CODE_WRITE_BYTES)
                .map_err(crate::code_edits::rejected)?;
            atomic_batch_write(&path, &existing, &next).await?;
            return Ok(CodeApplyPatchOutput {
                ok: true,
                mode: CodeApplyMode::Batch,
                applied_edits: Some(edits.len()),
                path: path.display().to_string(),
                root: root.display().to_string(),
                bytes: next.len(),
                digest: content_digest(next.as_bytes()),
            });
        }
        if let Some(content) = content {
            if content.len() > MAX_CODE_WRITE_BYTES {
                return Err(crate::code_edits::rejected(format!(
                    "content exceeds code_apply_patch limit of {MAX_CODE_WRITE_BYTES} bytes"
                )));
            }
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| StasisError::PortFailure(e.to_string()))?;
            }
            tokio::fs::write(&path, &content)
                .await
                .map_err(|e| StasisError::PortFailure(format!("write {}: {e}", path.display())))?;
            return Ok(CodeApplyPatchOutput {
                ok: true,
                mode: CodeApplyMode::Write,
                applied_edits: None,
                path: path.display().to_string(),
                root: root.display().to_string(),
                bytes: content.len(),
                digest: content_digest(content.as_bytes()),
            });
        }
        let (find, replace) = match (find, replace) {
            (Some(find), Some(replace)) => (find, replace),
            _ => {
                return Err(crate::code_edits::rejected(
                    "provide `content` (write) or `find` + `replace` (patch)",
                ));
            }
        };
        let existing = existing.ok_or_else(|| {
            crate::code_edits::rejected("cannot replace a snippet in a missing file")
        })?;
        let existing = String::from_utf8(existing)
            .map_err(|_| crate::code_edits::rejected("patch target is not UTF-8 text"))?;
        if !existing.contains(&find) {
            return Err(crate::code_edits::rejected(
                "find snippet not present in file",
            ));
        }
        let next = existing.replacen(&find, &replace, 1);
        if next.len() > MAX_CODE_WRITE_BYTES {
            return Err(crate::code_edits::rejected(format!(
                "patched content exceeds code_apply_patch limit of {MAX_CODE_WRITE_BYTES} bytes"
            )));
        }
        tokio::fs::write(&path, &next)
            .await
            .map_err(|e| StasisError::PortFailure(format!("write {}: {e}", path.display())))?;
        Ok(CodeApplyPatchOutput {
            ok: true,
            mode: CodeApplyMode::Patch,
            applied_edits: None,
            path: path.display().to_string(),
            root: root.display().to_string(),
            bytes: next.len(),
            digest: content_digest(next.as_bytes()),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ShellSessionStatusInput {
    /// Optional Forge work id — session cwd binds to the worktree
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    work_id: CompatOption<String>,
    /// Forge lease fencing token supplied by the runtime
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_id: CompatOption<String>,
    /// Forge lease generation supplied by the runtime
    #[serde(default)]
    #[schemars(
        with = "i64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_generation: CompatOption<u64>,
    /// Forge attempt id supplied by the runtime
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    attempt_id: CompatOption<String>,
    /// Create a session (default: list only)
    #[serde(default)]
    #[schemars(
        with = "bool",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    create: CompatOption<bool>,
}

#[medousa_tool(id = COGNITION_SHELL_SESSION_STATUS_ID)]
impl CognitionShellSessionStatusTool {
    /// List or create a shared workshop shell session (PTY).
    async fn invoke_typed(
        &self,
        input: ShellSessionStatusInput,
    ) -> stasis::prelude::Result<ExternalJson> {
        if crate::work_environment_tools::EnvironmentToolInvocation::active(
            COGNITION_SHELL_SESSION_STATUS,
        )
        .is_some()
        {
            return Err(crate::work_environment_tools::pty_unavailable());
        }
        ensure_shared_shell_authority()?;
        let create = input.create.into_option().unwrap_or(false);
        let work_id = input.work_id.into_option();
        let lease_id = input.lease_id.into_option();
        let lease_generation = input.lease_generation.into_option();
        let attempt_id = input.attempt_id.into_option();
        let output = if create {
            create_bound_shell_session(
                work_id.as_deref(),
                lease_id.as_deref(),
                lease_generation,
                attempt_id.as_deref(),
            )
            .await?
        } else {
            daemon_get("/v1/sessions/shell").await?
        };
        Ok(ExternalJson::new(output))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ShellSessionRunInput {
    /// Existing session id
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    session_id: CompatOption<String>,
    /// Create/bind a session for this Forge work id
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    work_id: CompatOption<String>,
    /// Forge lease fencing token supplied by the runtime
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_id: CompatOption<String>,
    /// Forge lease generation supplied by the runtime
    #[serde(default)]
    #[schemars(
        with = "i64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_generation: CompatOption<u64>,
    /// Forge attempt id supplied by the runtime
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    attempt_id: CompatOption<String>,
    /// Command line to run (newline appended)
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    command: CompatOption<String>,
    /// Raw bytes to write (base64 not required)
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    input: CompatOption<String>,
    /// Read pending output without writing more input
    #[serde(default)]
    #[schemars(
        with = "bool",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    poll: CompatOption<bool>,
    /// How long to stream output (default 1500, max 15000)
    #[serde(default)]
    #[schemars(
        with = "i64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    wait_ms: CompatOption<u64>,
    /// Runtime-managed output cursor; intentionally absent from the model schema
    #[serde(default)]
    #[schemars(skip)]
    after_sequence: CompatOption<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct ShellSessionRunOutput {
    ok: bool,
    session_id: String,
    output: String,
    input_written: bool,
    next_sequence: u64,
    replay_truncated: bool,
    output_truncated: bool,
    completed: Option<bool>,
    exit_code: Option<i32>,
}

#[medousa_tool(id = COGNITION_SHELL_SESSION_RUN_ID)]
impl CognitionShellSessionRunTool {
    /// Write a command or raw input into a workshop shell session, or set poll to read pending output. Streams output for wait_ms.
    async fn invoke_typed(
        &self,
        input: ShellSessionRunInput,
    ) -> stasis::prelude::Result<ShellSessionRunOutput> {
        if crate::work_environment_tools::EnvironmentToolInvocation::active(
            COGNITION_SHELL_SESSION_RUN,
        )
        .is_some()
        {
            return Err(crate::work_environment_tools::pty_unavailable());
        }
        let session_id_input = input.session_id.into_option();
        if let Some(id) = session_id_input.as_deref() {
            reject_process_target(COGNITION_SHELL_SESSION_RUN, id.trim())?;
        }
        let work_id = input.work_id.into_option();
        let lease_id = input.lease_id.into_option();
        let lease_generation = input.lease_generation.into_option();
        let attempt_id = input.attempt_id.into_option();
        let command = input.command.into_option();
        let raw_input = input.input.into_option();
        let poll = input.poll.into_option().unwrap_or(false);
        let mut after_sequence = input.after_sequence.into_option();
        let wait_ms = input
            .wait_ms
            .into_option()
            .unwrap_or(1500)
            .clamp(100, 15_000);
        if !session_id_input
            .as_deref()
            .is_some_and(crate::native_shell::is_native_session)
        {
            ensure_shared_shell_authority()?;
        }
        let session_id = match session_id_input
            .as_deref()
            .filter(|session_id| !session_id.trim().is_empty())
        {
            Some(session_id) => session_id.to_string(),
            None if poll => {
                return Err(StasisError::PortFailure(
                    "poll requires an existing session_id".into(),
                ));
            }
            None if command.is_none() && raw_input.is_none() => {
                return Err(StasisError::PortFailure(
                    "provide command or input to start a shell session".into(),
                ));
            }
            None => {
                let created = create_bound_shell_session(
                    work_id.as_deref(),
                    lease_id.as_deref(),
                    lease_generation,
                    attempt_id.as_deref(),
                )
                .await?;
                after_sequence = created.get("next_sequence").and_then(Value::as_u64);
                daemon_session_id(&created)?
            }
        };
        if crate::native_shell::is_native_session(&session_id) {
            let payload = if poll {
                None
            } else {
                command.map(|command| format!("{command}\n")).or(raw_input)
            };
            let value =
                crate::native_shell::observe(&session_id, payload, wait_ms, after_sequence).await?;
            return serde_json::from_value(value)
                .map_err(|error| StasisError::PortFailure(error.to_string()));
        }
        if let Ok(state) = CODER_SHELL_STATE.try_with(Clone::clone) {
            let slot = state.lock().await.commands.get(&session_id).cloned();
            if let Some(slot) = slot {
                let mut slot = slot.try_lock().map_err(|_| {
                    StasisError::PortFailure(
                        "this shell is already being observed; wait for that call to return".into(),
                    )
                })?;
                if let Some(tracked) = slot.as_mut() {
                    if command.is_some() && tracked.active() {
                        return Err(StasisError::PortFailure(
                            "session has a running command; use poll to observe it or input to send stdin".into(),
                        ));
                    }
                    if poll || raw_input.is_some() {
                        let input_written = if !tracked.completed() {
                            let cursor = tracked.next_sequence;
                            observe_session_input(
                                &session_id,
                                raw_input.as_deref().map(str::as_bytes),
                                wait_ms,
                                Some(cursor),
                                tracked,
                            )
                            .await?
                        } else {
                            false
                        };
                        if !tracked.active() {
                            state.lock().await.busy_sessions.remove(&session_id);
                        }
                        let (output, output_truncated) = tracked.output.take_output();
                        return Ok(ShellSessionRunOutput {
                            ok: true,
                            session_id,
                            output,
                            output_truncated,
                            input_written,
                            next_sequence: tracked.next_sequence,
                            replay_truncated: tracked.replay_truncated,
                            completed: Some(tracked.completed()),
                            exit_code: tracked.output.exit_code(),
                        });
                    }
                }
                if command.is_some() {
                    *slot = None;
                }
            }
        }
        let payload = if let Some(command) = command {
            Some(format!("{command}\n"))
        } else if let Some(raw_input) = raw_input {
            Some(raw_input)
        } else if poll {
            None
        } else {
            return Err(StasisError::PortFailure(
                "provide `command` or `input`, or set `poll` to true".into(),
            ));
        };
        if payload.is_some()
            && let Ok(state) = CODER_SHELL_STATE.try_with(Clone::clone)
        {
            // Raw interactive input has no command boundary. Never auto-reuse
            // that session for a managed command while its program may be alive.
            let mut state = state.lock().await;
            state.busy_sessions.insert(session_id.clone());
            if state.preferred_session.as_deref() == Some(&session_id) {
                state.preferred_session = None;
            }
        }
        let polling = payload.is_none();
        let stream = stream_session_input(
            &session_id,
            payload.as_deref().map(str::as_bytes),
            wait_ms,
            after_sequence,
            None,
        )
        .await?;
        Ok(ShellSessionRunOutput {
            ok: polling || stream.input_written,
            session_id,
            output: stream.output,
            input_written: stream.input_written,
            next_sequence: stream.next_sequence,
            replay_truncated: stream.replay_truncated,
            output_truncated: stream.output_truncated,
            completed: None,
            exit_code: None,
        })
    }
}

pub(crate) struct SessionStreamOutput {
    pub(crate) output: String,
    pub(crate) input_written: bool,
    pub(crate) next_sequence: u64,
    pub(crate) replay_truncated: bool,
    pub(crate) output_truncated: bool,
}

fn shell_websocket_request(
    url: &str,
    authorization: Option<reqwest::header::HeaderValue>,
) -> StasisResult<tokio_tungstenite::tungstenite::http::Request<()>> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

    let mut request = url
        .into_client_request()
        .map_err(|error| StasisError::PortFailure(format!("session ws request: {error}")))?;
    if let Some(value) = authorization {
        request.headers_mut().insert(AUTHORIZATION, value);
    }
    Ok(request)
}

pub(crate) async fn stream_session_input(
    session_id: &str,
    input: Option<&[u8]>,
    wait_ms: u64,
    after_sequence: Option<u64>,
    completion_marker: Option<&str>,
) -> StasisResult<SessionStreamOutput> {
    let mut state = ShellCommand::new(
        String::new(),
        completion_marker,
        after_sequence.unwrap_or(0),
    );
    observe_session_input(session_id, input, wait_ms, after_sequence, &mut state).await?;
    let (output, output_truncated) = state.output.finish();
    Ok(SessionStreamOutput {
        output,
        output_truncated,
        input_written: state.input_written,
        next_sequence: state.next_sequence,
        replay_truncated: state.replay_truncated,
    })
}

async fn observe_session_input(
    session_id: &str,
    input: Option<&[u8]>,
    wait_ms: u64,
    after_sequence: Option<u64>,
    state: &mut ShellCommand,
) -> StasisResult<bool> {
    let base = daemon_base().replacen("http", "ws", 1);
    let attach_query = after_sequence.map_or_else(
        || "?replay=tail".to_string(),
        |sequence| format!("?after_sequence={sequence}"),
    );
    let url = format!(
        "{}/v1/sessions/shell/{}{attach_query}",
        base.trim_end_matches('/'),
        urlencoding::encode(session_id)
    );
    let authorization = crate::daemon_self_url::self_authorization_header()
        .map_err(|error| StasisError::PortFailure(format!("session ws authorization: {error}")))?;
    let request = shell_websocket_request(&url, authorization)?;
    observe_session_request(request, input, wait_ms, state).await
}

async fn observe_session_request(
    request: tokio_tungstenite::tungstenite::http::Request<()>,
    input: Option<&[u8]>,
    wait_ms: u64,
    state: &mut ShellCommand,
) -> StasisResult<bool> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let (mut ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .map_err(|e| StasisError::PortFailure(format!("session ws connect: {e}")))?;
    let mut pending_input = input.map(|input| {
        serde_json::json!({
            "type": "stdin",
            "data": base64::engine::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                input
            )
        })
        .to_string()
    });

    let mut input_written = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
    while std::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match tokio::time::timeout(remaining, ws.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    match v.get("type").and_then(Value::as_str) {
                        Some("stdout") => {
                            if let Some(data) = v.get("data").and_then(Value::as_str)
                                && let Ok(bytes) = base64::engine::Engine::decode(
                                    &base64::engine::general_purpose::STANDARD,
                                    data,
                                )
                            {
                                state.output.push(&bytes);
                                if let Some(sequence) = v.get("sequence").and_then(Value::as_u64) {
                                    state.next_sequence = state.next_sequence.max(sequence);
                                }
                                if state.output.exit_code().is_some() {
                                    break;
                                }
                            }
                        }
                        Some("ready") => {
                            if let Some(sequence) = v.get("sequence").and_then(Value::as_u64) {
                                accept_shell_ready_watermark(&mut state.next_sequence, sequence);
                            }
                            state.replay_truncated |= v
                                .get("replay_truncated")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if let Some(frame) = pending_input.take() {
                                state.input_attempted = true;
                                ws.send(Message::Text(frame.into())).await.map_err(|e| {
                                    StasisError::PortFailure(format!("session ws send: {e}"))
                                })?;
                                state.input_written = true;
                                input_written = true;
                            }
                        }
                        Some("output_gap") => state.replay_truncated = true,
                        Some("exit") => {
                            state.exited = true;
                            break;
                        }
                        Some("error") => {
                            if v.get("code").and_then(Value::as_str) == Some("session_not_found") {
                                state.exited = true;
                            }
                            return Err(StasisError::PortFailure(format!(
                                "session stream: {}",
                                v.get("message").unwrap_or(&Value::Null)
                            )));
                        }
                        _ => {}
                    }
                }
            }
            Ok(Some(Ok(Message::Binary(bytes)))) => {
                state.output.push(&bytes);
                if state.output.exit_code().is_some() {
                    break;
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                return Err(StasisError::PortFailure(
                    "session stream disconnected; poll to reconnect without resubmitting".into(),
                ));
            }
            Ok(Some(Err(error))) => {
                return Err(StasisError::PortFailure(format!(
                    "session stream: {error}; poll to reconnect"
                )));
            }
            Ok(Some(Ok(_))) => {}
            Err(_) => break,
        }
    }
    let _ = ws.close(None).await;
    Ok(input_written)
}

fn one_shot_completion_marker() -> String {
    format!("__MEDOUSA_COMMAND_DONE_{}__", uuid::Uuid::new_v4().simple())
}

fn wrap_one_shot_command(command: &str, marker: &str) -> String {
    // A child shell isolates syntax errors, `exit`, and shell state. Quote the
    // script as data; never paste it as syntax into an interactive editor.
    // CAN + ST close unfinished terminal escapes before the completion line.
    let quoted = command.replace('\'', "'\"'\"'");
    format!(
        "printf '\\n%s:begin\\n' '{marker}'; /bin/sh -c '{quoted}'; __medousa_command_status=$?; printf '\\030\\033\\\\\\n%s:%d\\n' '{marker}' \"$__medousa_command_status\"\n"
    )
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ShellSessionInterruptInput {
    session_id: String,
}

fn reject_process_target(tool: &str, id: &str) -> StasisResult<()> {
    if id.starts_with("proc_")
        || (!id.is_empty() && id.len() <= 10 && id.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(medousa_runtime::tool_loop::reject_tool_input(
            tool,
            "No terminal action was sent. A background process handle or PID is not a terminal session_id. Use cognition_process_status with the original proc_ handle. If still running, finish the turn and wait for the completion wake. Do not restart the command or signal a PID.",
        ));
    }
    Ok(())
}

fn decode_interrupt_response(
    session_id: &str,
    status: reqwest::StatusCode,
    bytes: &[u8],
) -> StasisResult<Value> {
    if status == reqwest::StatusCode::NOT_FOUND
        && let Ok(error) = serde_json::from_slice::<medousa_types::ApiErrorEnvelope>(bytes)
        && error.schema_version == medousa_types::API_ERROR_SCHEMA_VERSION
        && error.code == medousa_types::ERROR_NOT_FOUND
        && error.details["signal_sent"] == false
        && error.details["signal"] == "interrupt"
        && error.details["session_id"] == session_id
    {
        return Err(medousa_runtime::tool_loop::reject_tool_input(
            COGNITION_SHELL_SESSION_INTERRUPT,
            "No interrupt was sent. The terminal was not found. This does not confirm process exit. Check cognition_shell_session_status for terminals or cognition_process_status with the original proc_ handle for background work. Do not repeat the command.",
        ));
    }
    decode_daemon_response_bytes(status, bytes)
}

#[medousa_tool(id = COGNITION_SHELL_SESSION_INTERRUPT_ID)]
impl CognitionShellSessionInterruptTool {
    /// Send SIGINT only to a terminal session_id. For background proc_ handles use cognition_process_status and await completion.
    async fn invoke_typed(
        &self,
        input: ShellSessionInterruptInput,
    ) -> stasis::prelude::Result<ExternalJson> {
        if crate::work_environment_tools::EnvironmentToolInvocation::active(
            COGNITION_SHELL_SESSION_INTERRUPT,
        )
        .is_some()
        {
            return Err(crate::work_environment_tools::pty_unavailable());
        }
        let session_id = input.session_id.trim();
        reject_process_target(COGNITION_SHELL_SESSION_INTERRUPT, session_id)?;
        if session_id.is_empty()
            || !session_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(medousa_runtime::tool_loop::reject_tool_input(
                COGNITION_SHELL_SESSION_INTERRUPT,
                "No interrupt was sent. Provide the exact terminal session_id.",
            ));
        }
        if crate::native_shell::is_native_session(session_id) {
            return crate::native_shell::interrupt(session_id)
                .await
                .map(ExternalJson::new);
        }
        ensure_shared_shell_authority()?;
        let response = post_session_request(
            &format!("/v1/sessions/shell/{session_id}/signal"),
            json!({ "signal": "interrupt" }),
        )
        .await?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(|error| {
            StasisError::PortFailure(format!("daemon response read failed: {error}"))
        })?;
        let response = decode_interrupt_response(session_id, status, &bytes)?;
        if let Ok(state) = CODER_SHELL_STATE.try_with(Clone::clone) {
            let slot = state.lock().await.commands.get(session_id).cloned();
            if let Some(slot) = slot
                && let Some(command) = slot.lock().await.as_mut()
            {
                command.interrupted = true;
            }
        }
        Ok(ExternalJson::new(response))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CoderShellStatusInput {
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    work_id: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_id: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "i64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_generation: CompatOption<u64>,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    attempt_id: CompatOption<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CoderShellStatusOutput {
    ok: bool,
    surface: String,
    session_id: Option<String>,
    session: ExternalJson,
}

/// Keep the first-open behavior of readiness, but let overlapping probes see
/// the same ready PTY. The ordinary state lock stays available to I/O and cleanup.
async fn coder_readiness_session(
    state: &tokio::sync::Mutex<CoderShellState>,
    work_id: Option<&str>,
    list: impl Future<Output = StasisResult<Value>>,
    create: impl Future<Output = StasisResult<Value>>,
) -> StasisResult<Value> {
    let gate = state.lock().await.readiness_gate.clone();
    let _probe = gate.lock().await;
    let preferred = {
        let state = state.lock().await;
        state
            .preferred_session
            .as_ref()
            .filter(|id| state.owned_sessions.contains(*id) && !state.busy_sessions.contains(*id))
            .cloned()
    };
    if let Some(id) = preferred {
        let response = list.await?;
        let sessions = response["sessions"].as_array().ok_or_else(|| {
            StasisError::PortFailure("session host did not return a session list".into())
        })?;
        if let Some(session) = sessions.iter().find(|session| {
            session["session_id"].as_str() == Some(&id)
                && session["work_id"].as_str() == work_id
                && session["exited"].as_bool() == Some(false)
        }) {
            return Ok(session.clone());
        }
    }
    let session = create.await?;
    let id = daemon_session_id(&session)?;
    state.lock().await.preferred_session = Some(id);
    Ok(session)
}

#[medousa_tool(id = COGNITION_CODER_SHELL_STATUS_ID)]
impl CognitionCoderShellStatusTool {
    /// Report shell readiness for the active Coder worktree.
    async fn invoke_typed(
        &self,
        input: CoderShellStatusInput,
    ) -> stasis::prelude::Result<CoderShellStatusOutput> {
        if let Some(invocation) = crate::work_environment_tools::EnvironmentToolInvocation::active(
            COGNITION_CODER_SHELL_STATUS,
        ) {
            let (ready, phase) = crate::work_environment_tools::status(&invocation).await?;
            return Ok(CoderShellStatusOutput {
                ok: ready,
                surface: "work_environment".to_string(),
                session_id: None,
                session: ExternalJson::new(json!({
                    "environment_id": invocation.binding().handle.environment_id(),
                    "phase": format!("{phase:?}").to_ascii_lowercase(),
                    "pty": false,
                })),
            });
        }
        // Ensure a bound session exists so status reflects the undertaking Terminal.
        let work_id = input.work_id.into_option();
        let lease_id = input.lease_id.into_option();
        let lease_generation = input.lease_generation.into_option();
        let attempt_id = input.attempt_id.into_option();
        let create = create_bound_shell_session(
            work_id.as_deref(),
            lease_id.as_deref(),
            lease_generation,
            attempt_id.as_deref(),
        );
        let session = match CODER_SHELL_STATE.try_with(Clone::clone) {
            Ok(state) => {
                coder_readiness_session(
                    &state,
                    work_id.as_deref(),
                    daemon_get("/v1/sessions/shell"),
                    create,
                )
                .await?
            }
            Err(_) => create.await?,
        };
        let session_id = session
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok(CoderShellStatusOutput {
            ok: true,
            surface: "coder_pty".to_string(),
            session_id,
            session: ExternalJson::new(session),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CoderShellRunInput {
    /// POSIX shell script to start. Omit when polling an existing command.
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    command: CompatOption<String>,
    /// Observe the existing command without submitting it again. Supply its session_id.
    #[serde(default)]
    #[schemars(
        with = "bool",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    poll: CompatOption<bool>,
    /// Reuse a turn-owned session when provided by the runtime
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    session_id: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    work_id: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_id: CompatOption<String>,
    #[serde(default)]
    #[schemars(
        with = "i64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    lease_generation: CompatOption<u64>,
    #[serde(default)]
    #[schemars(
        with = "String",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    attempt_id: CompatOption<String>,
    /// Observation window in milliseconds (default 15000, max 15000). Expiry leaves the command running; poll its session_id.
    #[serde(default)]
    #[schemars(
        with = "i64",
        skip_serializing_if = "crate::typed_tools::CompatOption::is_none"
    )]
    wait_ms: CompatOption<u64>,
    /// Runtime-managed output cursor; intentionally absent from the model schema
    #[serde(default)]
    #[schemars(skip)]
    after_sequence: CompatOption<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CoderShellRunOutput {
    ok: bool,
    surface: String,
    session_id: String,
    command: String,
    output: String,
    input_written: bool,
    next_sequence: u64,
    replay_truncated: bool,
    output_truncated: bool,
    completed: bool,
    exit_code: Option<i32>,
    interrupted: bool,
    status: String,
    error: Option<String>,
}

#[medousa_tool(id = COGNITION_CODER_SHELL_RUN_ID)]
impl CognitionCoderShellRunTool {
    /// Start a POSIX command, or poll its session_id with poll=true and no command. `wait_ms` bounds PTY observation only; a one-shot work-environment command waits for completion and currently has no per-call timeout. For OCI work environments, interrupting the request does not guarantee the container command stopped, and an unknown outcome is not replayed. Use shell_session_interrupt to cancel PTY sessions.
    async fn invoke_typed(
        &self,
        input: CoderShellRunInput,
    ) -> stasis::prelude::Result<CoderShellRunOutput> {
        let poll = input.poll.into_option().unwrap_or(false);
        let command = input.command.as_ref().map(|value| value.trim().to_string());
        if poll == command.as_ref().is_some_and(|command| !command.is_empty()) {
            return Err(StasisError::PortFailure(
                "provide command, or poll=true without command".into(),
            ));
        }
        if let Some(invocation) = crate::work_environment_tools::EnvironmentToolInvocation::active(
            COGNITION_CODER_SHELL_RUN,
        ) {
            let command = command.ok_or_else(|| {
                StasisError::PortFailure(
                    "this work environment does not support PTY command polling".into(),
                )
            })?;
            let result = crate::work_environment_tools::shell_exec(
                &invocation,
                "/bin/sh".to_string(),
                vec!["-lc".to_string(), command.clone()],
                None,
                None,
                None,
                MAX_SHELL_OUTPUT_BYTES as u64,
            )
            .await?;
            let mut output = result.stdout;
            if !result.stderr.is_empty() {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(&result.stderr);
            }
            let mut projection = ShellOutput::new(None);
            projection.push(output.as_bytes());
            let (output, projection_truncated) = projection.finish();
            return Ok(CoderShellRunOutput {
                ok: result.exit_code == Some(0),
                surface: "work_environment".to_string(),
                session_id: invocation.binding().handle.environment_id().to_string(),
                command,
                output,
                input_written: true,
                next_sequence: 0,
                replay_truncated: false,
                output_truncated: result.output_truncated || projection_truncated,
                completed: result.exit_code.is_some(),
                exit_code: result.exit_code,
                interrupted: false,
                status: if result.exit_code.is_some() {
                    "completed"
                } else {
                    "unknown"
                }
                .into(),
                error: None,
            });
        }
        let state = CODER_SHELL_STATE.try_with(Clone::clone).map_err(|_| {
            StasisError::PortFailure("Coder shell requires a turn-owned session context".into())
        })?;
        let session_id_input = input.session_id.into_option();
        let wait_ms = input
            .wait_ms
            .into_option()
            .unwrap_or(15_000)
            .clamp(100, 15_000);
        let mut after_sequence = input.after_sequence.into_option();
        let session_id = match session_id_input.filter(|id| !id.trim().is_empty()) {
            Some(id) => id,
            None if poll => {
                return Err(StasisError::PortFailure(
                    "poll requires a command session_id".into(),
                ));
            }
            None => {
                let created = create_bound_shell_session(
                    input.work_id.as_ref().map(String::as_str),
                    input.lease_id.as_ref().map(String::as_str),
                    input.lease_generation.into_option(),
                    input.attempt_id.as_ref().map(String::as_str),
                )
                .await?;
                after_sequence = created.get("next_sequence").and_then(Value::as_u64);
                daemon_session_id(&created)?
            }
        };
        let command_slot = {
            let mut state = state.lock().await;
            state
                .commands
                .entry(session_id.clone())
                .or_default()
                .clone()
        };
        let mut slot = command_slot.try_lock().map_err(|_| {
            StasisError::PortFailure(
                "this shell is already being observed; poll again after that call returns".into(),
            )
        })?;
        if !poll && slot.is_none() && state.lock().await.busy_sessions.contains(&session_id) {
            return Err(StasisError::PortFailure(
                "this interactive session may be busy; start a command without session_id".into(),
            ));
        }
        let payload = if poll {
            None
        } else {
            if slot.as_ref().is_some_and(ShellCommand::active) {
                return Err(StasisError::PortFailure(
                    "this session has a running command; poll it or start a command without session_id".into(),
                ));
            }
            let command = command.unwrap_or_default();
            let marker = one_shot_completion_marker();
            let payload = wrap_one_shot_command(&command, &marker);
            *slot = Some(ShellCommand::new(
                command,
                Some(&marker),
                after_sequence.unwrap_or(0),
            ));
            Some(payload)
        };
        let command = slot.as_mut().ok_or_else(|| StasisError::PortFailure(
            "no tracked command in this session; use shell_session_run for an interactive session".into(),
        ))?;
        // Reserve the session before the first suspension. Another tool call must
        // never write its script into the stdin of this command.
        state.lock().await.busy_sessions.insert(session_id.clone());
        let error = if !command.completed() && (payload.is_some() || command.input_attempted) {
            let cursor = command.next_sequence;
            observe_session_input(
                &session_id,
                payload.as_deref().map(str::as_bytes),
                wait_ms,
                Some(cursor),
                command,
            )
            .await
            .err()
            .map(|error| error.to_string())
        } else {
            None
        };
        if !command.active() {
            state.lock().await.busy_sessions.remove(&session_id);
        }
        let completed = command.completed();
        let exit_code = command.output.exit_code();
        let status = if completed && exit_code.is_some() {
            "completed"
        } else if command.exited {
            "exited"
        } else if error.is_some() && command.input_attempted {
            "unknown"
        } else if !command.input_attempted {
            "not_started"
        } else {
            "running"
        };
        let (output, output_truncated) = command.output.take_output();
        Ok(CoderShellRunOutput {
            ok: error.is_none() && command.input_written && (!completed || exit_code == Some(0)),
            surface: "coder_pty".into(),
            session_id,
            command: command.command.clone(),
            output,
            input_written: command.input_written,
            next_sequence: command.next_sequence,
            replay_truncated: command.replay_truncated,
            output_truncated,
            completed,
            exit_code,
            interrupted: command.interrupted,
            status: status.into(),
            error,
        })
    }
}

pub(crate) async fn invoke_code_read(input: CodeReadInput) -> StasisResult<serde_json::Value> {
    serialize_output(
        CognitionCodeReadTool::tool_id(),
        CognitionCodeReadTool.invoke_typed(input).await?,
    )
}

pub(crate) async fn invoke_code_search(input: CodeSearchInput) -> StasisResult<serde_json::Value> {
    serialize_output(
        CognitionCodeSearchTool::tool_id(),
        CognitionCodeSearchTool.invoke_typed(input).await?,
    )
}

pub(crate) async fn invoke_code_apply_patch(
    input: CodeApplyPatchInput,
) -> StasisResult<serde_json::Value> {
    serialize_output(
        CognitionCodeApplyPatchTool::tool_id(),
        CognitionCodeApplyPatchTool.invoke_typed(input).await?,
    )
}

pub fn register_coding_tools(
    registry: &mut impl crate::typed_tools::ToolRegistration,
) -> stasis::prelude::Result<()> {
    registry.register_typed_tool(CognitionShellSessionStatusTool)?;
    registry.register_typed_tool(CognitionShellSessionRunTool)?;
    registry.register_typed_tool(CognitionShellSessionInterruptTool)?;
    registry.register_typed_tool(CognitionCoderShellRunTool)?;
    registry.register_typed_tool(CognitionCoderShellStatusTool)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn batch_tool_rejects_invalid_last_hunk_and_stale_replay_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        crate::grapheme_script::store::set_test_grapheme_script_root_override(Some(
            dir.path().to_path_buf(),
        ));
        struct ResetRoot;
        impl Drop for ResetRoot {
            fn drop(&mut self) {
                crate::grapheme_script::store::set_test_grapheme_script_root_override(None);
            }
        }
        let _reset = ResetRoot;
        let path = dir.path().join("source.rs");
        let original = "first\nsecond\n";
        std::fs::write(&path, original).unwrap();
        let digest = super::content_digest(original.as_bytes());
        let input = |second: &str| {
            serde_json::from_value::<super::CodeApplyPatchInput>(serde_json::json!({
            "path": "source.rs", "expected_sha256": digest,
            "edits": [{"find": "first", "replace": "FIRST"}, {"find": second, "replace": "SECOND"}]
        })).unwrap()
        };
        assert!(
            super::invoke_code_apply_patch(input("absent"))
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        use medousa_runtime::tool_loop::{CheckedToolOutput, checked_tool_call};
        let tool = crate::public_api::COGNITION_STORE_WRITE;
        for invalid in ["absent", "irst"] {
            let result =
                checked_tool_call(tool, super::invoke_code_apply_patch(input(invalid))).await;
            assert!(matches!(result, Ok(CheckedToolOutput::Rejected(_))));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        }
        let output = super::invoke_code_apply_patch(input("second"))
            .await
            .unwrap();
        assert_eq!(output["mode"], "batch");
        assert_eq!(output["applied_edits"], 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "FIRST\nSECOND\n");
        let stale = checked_tool_call(tool, super::invoke_code_apply_patch(input("second"))).await;
        assert!(matches!(stale, Ok(CheckedToolOutput::Rejected(_))));
        let uncertain = checked_tool_call(tool, async {
            Err(stasis::prelude::StasisError::PortFailure(
                "batch edit commit failed".into(),
            ))
        })
        .await;
        assert!(uncertain.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "FIRST\nSECOND\n");
    }

    #[tokio::test]
    async fn batch_commit_preserves_contents_on_stale_revision_and_cleans_staging() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("code.rs");
        std::fs::write(&path, "newer revision").unwrap();
        assert!(
            super::atomic_batch_write(&path, b"old revision", "replacement")
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "newer revision");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        super::atomic_batch_write(&path, b"newer revision", "α\r\nnew\r\n")
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "α\r\nnew\r\n");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn concurrent_batch_commits_have_one_revision_winner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source");
        std::fs::write(&path, "original").unwrap();
        let (a, b) = tokio::join!(
            super::atomic_batch_write(&path, b"original", "first"),
            super::atomic_batch_write(&path, b"original", "second"),
        );
        assert_ne!(a.is_ok(), b.is_ok());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            if a.is_ok() { "first" } else { "second" }
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn batch_commit_preserves_executable_mode_and_rejects_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script");
        std::fs::write(&path, "original").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o751)).unwrap();
        super::atomic_batch_write(&path, b"original", "updated")
            .await
            .unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o751
        );
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(
            super::atomic_batch_write(&link, b"updated", "bad")
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "updated");
    }

    use super::*;

    #[tokio::test]
    async fn terminal_control_rejects_process_handles_before_dispatch() {
        use medousa_runtime::tool_loop::{CheckedToolOutput, checked_tool_call};
        for id in ["proc_123456", "56103", " proc_123456 "] {
            let result = checked_tool_call(COGNITION_SHELL_SESSION_INTERRUPT, async {
                CognitionShellSessionInterruptTool
                    .invoke_typed(ShellSessionInterruptInput {
                        session_id: id.into(),
                    })
                    .await?;
                panic!("process handle reached terminal dispatch")
            })
            .await
            .unwrap();
            let CheckedToolOutput::Rejected(value) = result else {
                panic!("expected a proven pre-dispatch rejection")
            };
            assert_eq!(value["recoverable"], true);
            assert!(
                value["error"]
                    .as_str()
                    .unwrap()
                    .contains("cognition_process_status")
            );
            let input = serde_json::from_value(json!({"session_id": id, "poll": true})).unwrap();
            let result = checked_tool_call(COGNITION_SHELL_SESSION_RUN, async {
                CognitionShellSessionRunTool.invoke_typed(input).await?;
                panic!("process handle reached a terminal poll")
            })
            .await
            .unwrap();
            assert!(matches!(result, CheckedToolOutput::Rejected(_)));
        }
    }

    #[tokio::test]
    async fn terminal_control_only_recovers_confirmed_missing_interrupt_target() {
        use medousa_runtime::tool_loop::{CheckedToolOutput, checked_tool_call};
        use reqwest::StatusCode;
        let check = |status, bytes: Vec<u8>| {
            checked_tool_call(COGNITION_SHELL_SESSION_INTERRUPT, async move {
                decode_interrupt_response("shell-a", status, &bytes)
            })
        };
        let failure = |id, interrupt, status| {
            let error = crate::daemon::shell_session_host::signal_failure(
                id,
                interrupt,
                &Default::default(),
                (status, "session not found".to_string()),
            );
            serde_json::to_vec(&error.envelope).unwrap()
        };
        let missing = StatusCode::NOT_FOUND;
        let proof = failure("shell-a", true, missing);
        assert!(matches!(
            check(missing, proof.clone()).await.unwrap(),
            CheckedToolOutput::Rejected(_)
        ));
        for (status, bytes) in [
            (missing, failure("shell-b", true, missing)),
            (missing, failure("shell-a", false, missing)),
            (missing, b"session not found".to_vec()),
            (StatusCode::BAD_GATEWAY, proof),
            (StatusCode::OK, b"lost reply".to_vec()),
        ] {
            assert!(check(status, bytes).await.is_err());
        }
        assert!(matches!(
            check(StatusCode::OK, br#"{"ok":true}"#.to_vec())
                .await
                .unwrap(),
            CheckedToolOutput::Returned(_)
        ));
    }

    #[test]
    fn shell_websocket_request_carries_sensitive_authorization() {
        let mut authorization = reqwest::header::HeaderValue::from_static("Bearer self-secret");
        authorization.set_sensitive(true);

        let request = shell_websocket_request(
            "ws://127.0.0.1:7419/v1/sessions/shell/example",
            Some(authorization),
        )
        .expect("valid shell WebSocket request");
        let actual = request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .expect("authorization header");

        assert_eq!(actual, "Bearer self-secret");
        assert!(actual.is_sensitive());
    }

    #[test]
    fn daemon_response_preserves_plain_text_error_details() {
        let error = decode_daemon_response_bytes(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            b"incompatible medousa-session: API revision 2; expected 3",
        )
        .expect_err("503 should fail");
        assert_eq!(
            error.to_string(),
            "port failure: daemon 503 Service Unavailable: incompatible medousa-session: API revision 2; expected 3"
        );
    }

    #[test]
    fn daemon_response_decodes_successful_json() {
        let value =
            decode_daemon_response_bytes(reqwest::StatusCode::OK, br#"{"ok":true,"sessions":[]}"#)
                .expect("valid daemon JSON");
        assert_eq!(value, json!({ "ok": true, "sessions": [] }));
    }

    #[test]
    fn shell_ready_watermark_can_reset_a_stale_cursor() {
        let mut next_sequence = 42;
        accept_shell_ready_watermark(&mut next_sequence, 10);
        assert_eq!(next_sequence, 10);
    }

    #[cfg(unix)]
    #[test]
    fn agent_login_loads_profiles_without_interactive_startup() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".zprofile"),
            "export MEDOUSA_TEST_PROFILE=loaded\n",
        )
        .unwrap();
        // An interactive Zsh would enter the plugin hook before running -c.
        std::fs::write(home.path().join(".zshrc"), "exit 42\n").unwrap();
        for (shell, check) in [
            ("/bin/bash", "shopt -q login_shell"),
            ("/bin/zsh", r#"test "$MEDOUSA_TEST_PROFILE" = loaded"#),
        ] {
            if !Path::new(shell).exists() {
                continue;
            }
            let argv = agent_shell_argv(shell);
            let result = std::process::Command::new(&argv[0])
                .args(&argv[1..argv.len() - 1])
                .arg(format!("case $- in *i*) exit 42;; esac; {check}"))
                .env("HOME", home.path())
                .env("ZDOTDIR", home.path())
                .env_remove("BASH_ENV")
                .env_remove("MEDOUSA_TEST_PROFILE")
                .status()
                .unwrap();
            assert!(result.success(), "{shell} agent login: {result}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn one_shot_scripts_preserve_quoting_and_isolate_exit_and_syntax_errors() {
        for (command, expected_code, expected_text) in [
            ("printf '%s' \"quotes ' and $HOME\"", 0, "quotes ' and"),
            (
                "cat <<'EOF'\n$(not-a-command) ' \" λ\nEOF",
                0,
                "$(not-a-command) ' \" λ",
            ),
            ("printf 'before exit'; exit 7", 7, "before exit"),
            ("if then", 2, ""),
            ("printf '\\033]0;unfinished title'", 0, ""),
            ("printf '\\033['", 0, ""),
            (
                "printf '%s' 'value with ) and ; and `literal`'",
                0,
                "value with ) and ; and `literal`",
            ),
        ] {
            let marker = one_shot_completion_marker();
            let raw = std::process::Command::new("/bin/sh")
                .args(["-c", &wrap_one_shot_command(command, &marker)])
                .output()
                .unwrap();
            assert!(raw.status.success(), "wrapper survives child: {command}");
            let mut output = ShellOutput::new(Some(&marker));
            for chunk in raw.stdout.chunks(3) {
                output.push(chunk);
            }
            assert_eq!(output.exit_code(), Some(expected_code), "{command}");
            assert!(output.finish().0.contains(expected_text), "{command}");
        }
    }

    #[test]
    fn shell_run_schema_exposes_poll_but_hides_runtime_cursor() {
        let schema = crate::typed_tools::normalize_input_schema::<ShellSessionRunInput>()
            .expect("shell session run schema");
        assert!(schema["properties"].get("poll").is_some());
        assert!(schema["properties"].get("after_sequence").is_none());
        let schema = crate::typed_tools::normalize_input_schema::<CoderShellRunInput>()
            .expect("coder shell run schema");
        assert!(schema["properties"].get("poll").is_some());
        assert!(schema["properties"].get("after_sequence").is_none());
        let poll: CoderShellRunInput = serde_json::from_value(json!({
            "session_id": "running-command", "poll": true
        }))
        .unwrap();
        assert!(poll.command.is_none());
    }

    #[tokio::test]
    async fn poll_and_empty_calls_without_a_session_fail_before_opening_a_shell() {
        for (input, message) in [
            (
                json!({"poll": true, "session_id": " "}),
                "poll requires an existing session_id",
            ),
            (json!({}), "provide command or input"),
        ] {
            let input = serde_json::from_value(input).unwrap();
            let error = with_coder_shell_state(
                Default::default(),
                CognitionShellSessionRunTool.invoke_typed(input),
            )
            .await
            .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }

    #[tokio::test]
    async fn readiness_reuses_only_a_live_owned_shell_and_coalesces_concurrent_opens() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let state = Arc::new(tokio::sync::Mutex::new(CoderShellState::default()));
        let spawns = AtomicUsize::new(0);
        let probe = |sessions: Value| {
            coder_readiness_session(
                &state,
                Some("work"),
                async move { Ok(json!({ "sessions": sessions })) },
                async {
                    tokio::task::yield_now().await;
                    let id = format!("pty-{}", spawns.fetch_add(1, Ordering::Relaxed));
                    state.lock().await.owned_sessions.insert(id.clone());
                    Ok(json!({ "session_id": id }))
                },
            )
        };
        let live = json!([{"session_id":"pty-0", "work_id":"work", "exited":false}]);
        let (first, second) = tokio::join!(probe(live.clone()), probe(live));
        assert_eq!(first.unwrap()["session_id"], "pty-0");
        assert_eq!(second.unwrap()["session_id"], "pty-0");
        let replacement = probe(json!([
            {"session_id":"pty-0", "work_id":"work", "exited":true},
            {"session_id":"other", "work_id":"work", "exited":false}
        ]))
        .await
        .unwrap();
        assert_eq!(replacement["session_id"], "pty-1");
        state.lock().await.busy_sessions.insert("pty-1".into());
        let available = probe(json!([{"session_id":"pty-1", "work_id":"work", "exited":false}]))
            .await
            .unwrap();
        assert_eq!(available["session_id"], "pty-2");
        assert_eq!(spawns.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn shell_observation_reconnects_without_resubmitting_and_retains_partial_completion() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            ws.send(Message::Text(
                json!({"type": "ready", "sequence": 0}).to_string().into(),
            ))
            .await
            .unwrap();
            let input = ws.next().await.unwrap().unwrap();
            assert!(input.to_text().unwrap().contains("stdin"));
            let stdout = |sequence, bytes: &[u8]| {
                Message::Text(json!({
                "type": "stdout", "sequence": sequence,
                "data": base64::engine::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)
            }).to_string().into())
            };
            ws.send(stdout(1, b"__DONE__:begin\nworking\n__DONE__:"))
                .await
                .unwrap();
            ws.close(None).await.unwrap();
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            ws.send(Message::Text(
                json!({"type": "ready", "sequence": 1}).to_string().into(),
            ))
            .await
            .unwrap();
            ws.send(stdout(2, b"0\n")).await.unwrap();
            // A reconnect must only observe, never write the command again.
            while let Some(Ok(message)) = ws.next().await {
                assert!(!matches!(message, Message::Text(_)));
                if matches!(message, Message::Close(_)) {
                    break;
                }
            }
        });
        let mut command = ShellCommand::new("echo working".into(), Some("__DONE__"), 0);
        let first = observe_session_request(
            shell_websocket_request(&url, None).unwrap(),
            Some(b"wrapped command"),
            1_000,
            &mut command,
        )
        .await;
        assert!(first.is_err());
        assert!(command.active());
        assert_eq!(command.next_sequence, 1);
        assert_eq!(command.output.take_output().0, "working\n");
        observe_session_request(
            shell_websocket_request(&url, None).unwrap(),
            None,
            1_000,
            &mut command,
        )
        .await
        .unwrap();
        assert_eq!(command.output.exit_code(), Some(0));
        assert!(!command.active());
        assert!(!command.interrupted);
        server.await.unwrap();
    }

    fn code_read_observation(root: &Path, path: &Path, input: &Value) -> StasisResult<Value> {
        let mut wire_input = input.clone();
        wire_input
            .as_object_mut()
            .expect("code read test input object")
            .insert(
                "path".to_string(),
                Value::String(path.display().to_string()),
            );
        let input = serde_json::from_value::<CodeReadInput>(wire_input)
            .expect("valid typed code read input");
        super::code_read_observation(root, path, &input).and_then(|output| {
            serde_json::to_value(output)
                .map_err(|error| StasisError::PortFailure(error.to_string()))
        })
    }

    #[test]
    fn digest_fence_rejects_stale_content_and_allows_missing_sentinel() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("file.txt");
        std::fs::write(&path, "current").expect("write fixture");
        let digest = content_digest(b"current");
        assert_eq!(
            verify_expected_digest(&path, &digest).expect("matching digest"),
            Some(b"current".to_vec())
        );
        assert_eq!(
            verify_expected_digest(&path, digest.trim_start_matches("sha256:"))
                .expect("bare SHA-256 hex is accepted"),
            Some(b"current".to_vec())
        );
        assert!(verify_expected_digest(&path, "sha256:stale").is_err());
        assert_eq!(
            verify_expected_digest(&temp.path().join("new.txt"), "missing")
                .expect("missing sentinel"),
            None
        );
        let null_digest = serde_json::from_value::<CodeApplyPatchInput>(json!({
            "path": "new.txt", "content": "text", "expected_sha256": null
        }))
        .expect("null digest reaches recoverable tool validation");
        assert!(null_digest.expected_sha256.into_option().is_none());
    }

    #[test]
    fn code_read_optional_controls_absorb_wrong_wire_types() {
        let input: CodeReadInput = serde_json::from_value(json!({
            "path": "src/lib.rs",
            "root": 7,
            "line_start": "first",
            "line_end": null,
            "byte_start": false,
            "byte_end": -1
        }))
        .expect("compatible code read input");

        assert!(input.root.is_none());
        assert!(input.line_start.is_none());
        assert!(input.line_end.is_none());
        assert!(input.byte_start.is_none());
        assert!(input.byte_end.is_none());
    }

    #[test]
    fn code_read_keeps_whole_file_as_the_default() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("small.rs");
        std::fs::write(&path, "fn one() {}\nfn two() {}\n").expect("write fixture");
        let result = code_read_observation(temp.path(), &path, &json!({})).expect("read");
        assert_eq!(result["ok"], true);
        assert_eq!(result["read_status"], "complete");
        assert_eq!(result["total_lines"], 2);
        assert_eq!(result["content"], "fn one() {}\nfn two() {}\n");
        assert_eq!(result["coverage"]["complete"], true);
    }

    #[test]
    fn oversized_whole_file_returns_actionable_range_orientation() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("large.rs");
        let content = (1..=20_000)
            .map(|line| format!("pub const VALUE_{line}: usize = {line}; // bounded fixture\n"))
            .collect::<String>();
        assert!(content.len() as u64 > MAX_CODE_READ_BYTES);
        std::fs::write(&path, content).expect("write fixture");

        let result = code_read_observation(temp.path(), &path, &json!({})).expect("orient");
        assert_eq!(result["ok"], true);
        assert_eq!(result["read_status"], "orientation_required");
        assert_eq!(
            result["orientation"]["reason"],
            "file_exceeds_whole_read_budget"
        );
        assert_eq!(result["content"], Value::Null);
        assert!(
            result["digest"]
                .as_str()
                .is_some_and(|digest| digest.starts_with("sha256:"))
        );
        assert!(
            result["orientation"]["suggested_reads"]
                .as_array()
                .is_some_and(|reads| reads.len() >= 2)
        );
        assert_eq!(
            result["orientation"]["suggested_reads"][0]["root"],
            temp.path().display().to_string()
        );

        let ranged = code_read_observation(
            temp.path(),
            &path,
            &json!({ "line_start": 101, "line_end": 103 }),
        )
        .expect("range");
        assert_eq!(ranged["read_status"], "range");
        assert_eq!(ranged["coverage"]["line_start"], 101);
        assert_eq!(ranged["coverage"]["line_end"], 103);
        assert!(
            ranged["content"]
                .as_str()
                .is_some_and(|text| { text.contains("VALUE_101") && text.contains("VALUE_103") })
        );
        assert!(ranged["orientation"]["next_read"].is_object());

        let clamped = code_read_observation(
            temp.path(),
            &path,
            &json!({ "line_start": 1, "line_end": 5_000 }),
        )
        .expect("clamped range");
        assert_eq!(clamped["read_status"], "partial");
        assert!(!clamped["content"].as_str().unwrap_or_default().is_empty());
        assert!(
            clamped["coverage"]["returned_bytes"]
                .as_u64()
                .is_some_and(|bytes| bytes <= MAX_CODE_RANGE_BYTES as u64)
        );
        assert!(clamped["orientation"]["next_read"].is_object());
    }

    #[test]
    fn oversized_line_orients_to_a_byte_range_without_looping() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("minified.js");
        std::fs::write(&path, "x".repeat(MAX_CODE_RANGE_BYTES + 4_096)).expect("write fixture");
        let result = code_read_observation(
            temp.path(),
            &path,
            &json!({ "line_start": 1, "line_end": 1 }),
        )
        .expect("line orientation");
        assert_eq!(result["read_status"], "partial");
        assert_eq!(
            result["orientation"]["next_read"]["purpose"],
            "continue_within_oversized_line"
        );
        assert!(result["orientation"]["next_read"]["byte_end"].is_number());
        let byte_start = result["orientation"]["next_read"]["byte_start"]
            .as_u64()
            .expect("byte start");
        let byte_end = result["orientation"]["next_read"]["byte_end"]
            .as_u64()
            .expect("byte end");
        assert!(byte_end.saturating_sub(byte_start) <= MAX_CODE_RANGE_BYTES as u64);
    }

    #[test]
    fn non_utf8_file_returns_byte_orientation_instead_of_a_dead_end() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("binary.dat");
        std::fs::write(&path, [0xff, 0xfe, b'a', b'b']).expect("write fixture");
        let result = code_read_observation(temp.path(), &path, &json!({})).expect("orientation");
        assert_eq!(result["ok"], true);
        assert_eq!(result["read_status"], "orientation_required");
        assert_eq!(result["orientation"]["reason"], "file_is_not_utf8_text");
        let ranged = code_read_observation(
            temp.path(),
            &path,
            &json!({ "byte_start": 0, "byte_end": 4 }),
        )
        .expect("byte range");
        assert_eq!(ranged["read_status"], "range");
        assert_eq!(ranged["encoding"], "utf8_lossy");
        assert_eq!(ranged["coverage"]["byte_start"], 0);
        assert_eq!(ranged["coverage"]["byte_end"], 4);
    }

    #[cfg(unix)]
    #[test]
    fn new_file_cannot_escape_through_a_symlinked_parent() {
        use std::os::unix::fs::symlink;

        let root = tempfile::TempDir::new().expect("root");
        let outside = tempfile::TempDir::new().expect("outside");
        symlink(outside.path(), root.path().join("escape")).expect("symlink");
        let canonical_root = root.path().canonicalize().expect("canonical root");
        let error = resolve_path(&canonical_root, "escape/new.txt").expect_err("escape rejected");
        assert!(error.to_string().contains("escapes root"));
    }
}
