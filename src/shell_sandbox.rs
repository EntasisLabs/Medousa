//! OS-native process sandbox for Medousa agent / Grapheme shell runs.
//!
//! Default backends (no Docker / OpenShell):
//! - Linux: bubblewrap when available, else systemd-run hardening
//! - macOS: Seatbelt via `sandbox-exec`
//! - Windows: AppContainer (preferred) or Job Object fallback

use std::io::Read;
#[cfg(target_os = "macos")]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(windows)]
#[path = "shell_sandbox_windows.rs"]
mod windows_job;

const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellPermissionProfile {
    /// Working directory inside the jail (must exist).
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Paths the process may write (and read). Others are read-only or denied per backend.
    #[serde(default)]
    pub writable_roots: Vec<PathBuf>,
    /// Extra read-only bind paths (Linux bwrap). Empty = broad host read where backend allows.
    #[serde(default)]
    pub readonly_roots: Vec<PathBuf>,
    /// Network access. Default deny.
    #[serde(default)]
    pub network: bool,
    /// Optional command execution deadline. `None` leaves execution lifetime
    /// to the owning workflow/job rather than imposing an implicit 30s cutoff.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: usize,
    /// Optional allowlist of executable basenames (e.g. `["ls", "git"]`). Empty = any.
    #[serde(default)]
    pub allowed_binaries: Vec<String>,
}

fn default_max_output_bytes() -> usize {
    DEFAULT_MAX_OUTPUT_BYTES
}

impl Default for ShellPermissionProfile {
    fn default() -> Self {
        Self {
            cwd: None,
            writable_roots: Vec::new(),
            readonly_roots: Vec::new(),
            network: false,
            timeout_ms: None,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            allowed_binaries: Vec::new(),
        }
    }
}

impl ShellPermissionProfile {
    pub fn from_args(args: &Value) -> Result<Self, String> {
        Self::from_args_with_charter(args, &ShellCharterDefaults::from_tui_defaults())
    }

    pub fn from_args_with_charter(
        args: &Value,
        charter: &ShellCharterDefaults,
    ) -> Result<Self, String> {
        let mut profile = Self {
            cwd: None,
            writable_roots: charter.writable_roots.clone(),
            readonly_roots: Vec::new(),
            network: charter.network,
            timeout_ms: charter.timeout_ms,
            max_output_bytes: charter.max_output_bytes,
            allowed_binaries: charter.allowed_binaries.clone(),
        };

        if let Some(cwd) = args
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            profile.cwd = Some(PathBuf::from(cwd));
        }

        // Network: call may only tighten (AND with charter).
        if let Some(network) = args.get("network").and_then(Value::as_bool) {
            profile.network = charter.network && network;
        }

        if let Some(timeout_ms) = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .or_else(|| args.get("timeout").and_then(Value::as_u64))
        {
            let requested = timeout_ms.max(100);
            profile.timeout_ms = Some(
                charter
                    .timeout_ms
                    .map_or(requested, |ceiling| requested.min(ceiling)),
            );
        }

        if let Some(max_output) = args.get("max_output_bytes").and_then(Value::as_u64) {
            profile.max_output_bytes = (max_output as usize)
                .max(1024)
                .min(charter.max_output_bytes);
        }

        let call_writable = path_list_from_args(args, &["writable_roots", "writable"]);
        if !call_writable.is_empty() {
            if charter.writable_roots.is_empty() {
                profile.writable_roots = call_writable;
            } else {
                profile.writable_roots = call_writable
                    .into_iter()
                    .filter(|path| {
                        charter
                            .writable_roots
                            .iter()
                            .any(|root| path.starts_with(root) || root.starts_with(path))
                    })
                    .collect();
                if profile.writable_roots.is_empty() {
                    return Err(
                        "writable_roots must stay within Settings → Shell charter roots"
                            .to_string(),
                    );
                }
            }
        }

        profile.readonly_roots = path_list_from_args(args, &["readonly_roots", "readonly"]);

        if let Some(arr) = args
            .get("allowed_binaries")
            .or_else(|| args.get("binaries"))
            .and_then(Value::as_array)
        {
            let call_bins: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect();
            if charter.allowed_binaries.is_empty() {
                profile.allowed_binaries = call_bins;
            } else if call_bins.is_empty() {
                profile.allowed_binaries = charter.allowed_binaries.clone();
            } else {
                let charter_set: std::collections::HashSet<_> = charter
                    .allowed_binaries
                    .iter()
                    .map(|s| s.to_ascii_lowercase())
                    .collect();
                profile.allowed_binaries = call_bins
                    .into_iter()
                    .filter(|bin| charter_set.contains(&bin.to_ascii_lowercase()))
                    .collect();
                if profile.allowed_binaries.is_empty() {
                    return Err(
                        "allowed_binaries must intersect Settings → Shell charter allowlist"
                            .to_string(),
                    );
                }
            }
        }

        Ok(profile)
    }

    pub fn resolve_cwd(&self) -> PathBuf {
        self.cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

/// Charter ceilings from Settings → Shell (`tui_defaults.json`).
#[derive(Debug, Clone)]
pub struct ShellCharterDefaults {
    pub network: bool,
    pub timeout_ms: Option<u64>,
    pub max_output_bytes: usize,
    pub allowed_binaries: Vec<String>,
    pub writable_roots: Vec<PathBuf>,
}

impl ShellCharterDefaults {
    pub fn sensitive() -> Self {
        Self {
            network: false,
            timeout_ms: None,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            allowed_binaries: Vec::new(),
            writable_roots: Vec::new(),
        }
    }

    pub fn from_tui_defaults() -> Self {
        Self::from_defaults(&crate::session::load_tui_defaults())
    }

    pub fn from_defaults(defaults: &crate::session::TuiDefaults) -> Self {
        let mut charter = Self::sensitive();
        if let Some(network) = defaults.shell_network_default {
            charter.network = network;
        }
        if let Some(timeout_ms) = defaults.shell_timeout_ms {
            charter.timeout_ms = Some(timeout_ms.max(100));
        }
        if let Some(max_output) = defaults.shell_max_output_bytes {
            charter.max_output_bytes = (max_output as usize).max(1024);
        }
        if let Some(bins) = &defaults.shell_allowed_binaries {
            charter.allowed_binaries = bins
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        if let Some(roots) = &defaults.shell_writable_roots {
            charter.writable_roots = roots
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
        }
        charter
    }
}

/// Whether Settings → Shell has opted into agent shell tools (default off).
pub fn shell_agent_tools_enabled() -> bool {
    crate::session::load_tui_defaults()
        .shell_agent_tools_enabled
        .unwrap_or(false)
}

fn path_list_from_args(args: &Value, keys: &[&str]) -> Vec<PathBuf> {
    for key in keys {
        if let Some(arr) = args.get(*key).and_then(Value::as_array) {
            return arr
                .iter()
                .filter_map(|v| v.as_str().map(PathBuf::from))
                .collect();
        }
        if let Some(s) = args.get(*key).and_then(Value::as_str)
            && !s.trim().is_empty()
        {
            return vec![PathBuf::from(s.trim())];
        }
    }
    Vec::new()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellRunRequest {
    pub argv: Vec<String>,
    pub profile: ShellPermissionProfile,
}

impl ShellRunRequest {
    pub fn from_args(args: &Value) -> Result<Self, String> {
        let argv = parse_argv(args)?;
        let mut profile = ShellPermissionProfile::from_args(args)?;
        if profile.writable_roots.is_empty() {
            // Default: allow writes only under cwd when cwd is set explicitly.
            if let Some(cwd) = profile.cwd.clone() {
                profile.writable_roots.push(cwd);
            }
        }
        Ok(Self { argv, profile })
    }
}

fn parse_argv(args: &Value) -> Result<Vec<String>, String> {
    if let Some(arr) = args.get("argv").and_then(Value::as_array) {
        let argv: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        if argv.is_empty() {
            return Err("shell.run argv must be a non-empty string array".to_string());
        }
        return Ok(argv);
    }
    if let Some(command) = args
        .get("command")
        .or_else(|| args.get("cmd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(shell_wrapper_argv(command));
    }
    Err("shell.run requires `command` (string) or `argv` (string array)".to_string())
}

fn shell_wrapper_argv(command: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        vec!["cmd.exe".to_string(), "/C".to_string(), command.to_string()]
    }
    #[cfg(not(windows))]
    {
        vec!["/bin/sh".to_string(), "-c".to_string(), command.to_string()]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellRunResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub backend: String,
    pub sandboxed: bool,
    pub timed_out: bool,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl ShellRunResult {
    pub fn to_json(&self) -> Value {
        json!(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShellSandboxStatus {
    pub os: String,
    pub backend: String,
    pub ready: bool,
    pub sandboxed: bool,
    pub detail: String,
}

pub fn probe_shell_sandbox() -> ShellSandboxStatus {
    #[cfg(target_os = "linux")]
    {
        let profile = ShellPermissionProfile::default();
        let cwd = Path::new("/");
        let result = select_linux_backend(&profile, cwd);
        let (backend, ready, detail) = match result {
            Ok(backend) => (
                backend.name(),
                true,
                format!("{} sandbox is usable", backend.name()),
            ),
            Err(detail) => ("unavailable", false, detail),
        };
        ShellSandboxStatus {
            os: "linux".to_string(),
            backend: backend.to_string(),
            ready,
            sandboxed: ready,
            detail,
        }
    }
    #[cfg(target_os = "macos")]
    {
        if Path::new("/usr/bin/sandbox-exec").is_file() {
            ShellSandboxStatus {
                os: "macos".to_string(),
                backend: "seatbelt".to_string(),
                ready: true,
                sandboxed: true,
                detail: "sandbox-exec Seatbelt available".to_string(),
            }
        } else {
            ShellSandboxStatus {
                os: "macos".to_string(),
                backend: "process".to_string(),
                ready: true,
                sandboxed: false,
                detail: "sandbox-exec missing — commands run unsandboxed with timeout only"
                    .to_string(),
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let (backend, sandboxed, detail) = windows_job::probe_backend();
        ShellSandboxStatus {
            os: "windows".to_string(),
            backend: backend.to_string(),
            ready: true,
            sandboxed,
            detail,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        ShellSandboxStatus {
            os: std::env::consts::OS.to_string(),
            backend: "process".to_string(),
            ready: true,
            sandboxed: false,
            detail: "unsupported OS for native jail — timeout only".to_string(),
        }
    }
}

pub fn run_sandboxed(request: &ShellRunRequest) -> Result<ShellRunResult, String> {
    #[cfg(not(windows))]
    {
        let launch = prepare_shell_command(request)?;
        wait_command(
            launch.command,
            &request.profile,
            launch.backend,
            launch.sandboxed,
            launch.warning,
        )
    }
    #[cfg(windows)]
    {
        run_windows(request)
    }
}

/// The same jail launch plan is used by Grapheme pipe runs and native PTYs.
#[cfg(not(windows))]
pub(crate) struct ShellLaunch {
    pub command: Command,
    pub backend: &'static str,
    pub sandboxed: bool,
    pub warning: Option<String>,
    #[cfg(target_os = "macos")]
    pub(crate) _profile_file: Option<TempSeatbelt>,
}

#[cfg(not(windows))]
pub(crate) fn prepare_shell_command(request: &ShellRunRequest) -> Result<ShellLaunch, String> {
    enforce_binary_allowlist(&request.argv, &request.profile.allowed_binaries)?;
    let cwd = request.profile.resolve_cwd();
    if !cwd.is_dir() {
        return Err(format!("shell.run cwd does not exist: {}", cwd.display()));
    }

    #[cfg(target_os = "linux")]
    {
        select_linux_backend(&request.profile, &cwd)?.prepare(request, &cwd)
    }
    #[cfg(target_os = "macos")]
    {
        if Path::new("/usr/bin/sandbox-exec").is_file() {
            return prepare_seatbelt(request, &cwd);
        }
        prepare_unsandboxed(
            request,
            &cwd,
            "process",
            Some("sandbox-exec missing; ran without OS jail".to_string()),
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        prepare_unsandboxed(
            request,
            &cwd,
            "process",
            Some("unsupported OS; timeout-only".to_string()),
        )
    }
}

#[cfg(windows)]
fn run_windows(request: &ShellRunRequest) -> Result<ShellRunResult, String> {
    enforce_binary_allowlist(&request.argv, &request.profile.allowed_binaries)?;
    let cwd = request.profile.resolve_cwd();
    if !cwd.is_dir() {
        return Err(format!("shell.run cwd does not exist: {}", cwd.display()));
    }
    #[cfg(target_os = "windows")]
    {
        match windows_job::run_with_job(request, &cwd) {
            Ok(result) => Ok(result),
            Err(err) => run_unsandboxed(
                request,
                &cwd,
                "process",
                Some(format!(
                    "Windows Job Object unavailable ({err}); ran with timeout only"
                )),
            ),
        }
    }
}

fn enforce_binary_allowlist(argv: &[String], allowlist: &[String]) -> Result<(), String> {
    if allowlist.is_empty() || argv.is_empty() {
        return Ok(());
    }
    // Skip shell wrappers when checking allowlist — check the script body is not feasible;
    // for argv form, check argv[0] basename.
    let program = Path::new(&argv[0])
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(argv[0].as_str());
    if matches!(
        program,
        "sh" | "bash" | "zsh" | "cmd.exe" | "cmd" | "powershell"
    ) {
        return Ok(());
    }
    let allowed = allowlist
        .iter()
        .any(|name| name == program || name == &argv[0]);
    if !allowed {
        return Err(format!(
            "binary '{program}' is not in allowed_binaries {:?}",
            allowlist
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn which_bin(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(windows)]
fn run_unsandboxed(
    request: &ShellRunRequest,
    cwd: &Path,
    backend: &str,
    warning: Option<String>,
) -> Result<ShellRunResult, String> {
    let mut cmd = Command::new(&request.argv[0]);
    if request.argv.len() > 1 {
        cmd.args(&request.argv[1..]);
    }
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("PATH", default_path())
        .env(
            "HOME",
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        )
        .env("TMPDIR", std::env::temp_dir())
        .env("LANG", "C.UTF-8");
    wait_command(cmd, &request.profile, backend, false, warning)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn prepare_unsandboxed(
    request: &ShellRunRequest,
    cwd: &Path,
    backend: &'static str,
    warning: Option<String>,
) -> Result<ShellLaunch, String> {
    let mut cmd = Command::new(&request.argv[0]);
    if request.argv.len() > 1 {
        cmd.args(&request.argv[1..]);
    }
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("PATH", default_path())
        .env(
            "HOME",
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        )
        .env("TMPDIR", std::env::temp_dir())
        .env("LANG", "C.UTF-8");
    Ok(ShellLaunch {
        command: cmd,
        backend,
        sandboxed: false,
        warning,
        #[cfg(target_os = "macos")]
        _profile_file: None,
    })
}

#[cfg(target_os = "linux")]
enum LinuxBackend {
    Bubblewrap(PathBuf),
    Systemd(PathBuf),
}

#[cfg(target_os = "linux")]
impl LinuxBackend {
    fn name(&self) -> &'static str {
        match self {
            Self::Bubblewrap(_) => "bubblewrap",
            Self::Systemd(_) => "systemd-run",
        }
    }

    fn prepare(&self, request: &ShellRunRequest, cwd: &Path) -> Result<ShellLaunch, String> {
        match self {
            Self::Bubblewrap(program) => prepare_bwrap(program, request, cwd),
            Self::Systemd(program) => prepare_systemd_run(program, request, cwd),
        }
    }
}

#[cfg(target_os = "linux")]
fn select_linux_backend(
    profile: &ShellPermissionProfile,
    cwd: &Path,
) -> Result<LinuxBackend, String> {
    let backend = if let Some(program) = which_bin("bwrap") {
        LinuxBackend::Bubblewrap(program)
    } else if let Some(program) = which_bin("systemd-run") {
        if !profile.readonly_roots.is_empty() {
            return Err(
                "Installed systemd-run backend cannot enforce this shell profile's read-only roots"
                    .into(),
            );
        }
        LinuxBackend::Systemd(program)
    } else {
        return Err("No Linux shell sandbox installed (bwrap or systemd-run required)".into());
    };
    check_linux_backend(backend, profile, cwd)
}

#[cfg(target_os = "linux")]
fn check_linux_backend(
    backend: LinuxBackend,
    profile: &ShellPermissionProfile,
    cwd: &Path,
) -> Result<LinuxBackend, String> {
    // Do not retry a weaker backend when the preferred sandbox fails. Probe
    // the same mounts, cwd and network policy, never the user's command.
    let probe = ShellRunRequest {
        argv: vec!["/bin/true".into()],
        profile: profile.clone(),
    };
    let mut launch = backend.prepare(&probe, cwd)?;
    if matches!(backend, LinuxBackend::Systemd(_)) {
        // The transient service is not a descendant of systemd-run.
        // Bound its lifetime independently if the client has to be killed.
        let program = launch.command.get_program().to_owned();
        let args: Vec<_> = launch
            .command
            .get_args()
            .map(|arg| arg.to_owned())
            .collect();
        launch.command = Command::new(program);
        launch
            .command
            .args(["-p", "RuntimeMaxSec=2s", "-p", "TimeoutStartSec=2s"])
            .args(args);
    }
    probe_linux_command(launch.command).map_err(|err| {
        format!(
            "Installed {} shell sandbox is unusable: {err}",
            backend.name()
        )
    })?;
    Ok(backend)
}

#[cfg(target_os = "linux")]
fn probe_linux_command(mut command: Command) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let deadline = Instant::now() + Duration::from_secs(2);
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|err| err.to_string())?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("probe exited with {status}")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                terminate_process_tree(&mut child);
                let _ = child.wait();
                return Err("probe timed out".into());
            }
            Err(err) => {
                terminate_process_tree(&mut child);
                let _ = child.wait();
                return Err(err.to_string());
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn prepare_bwrap(
    program: &Path,
    request: &ShellRunRequest,
    cwd: &Path,
) -> Result<ShellLaunch, String> {
    let mut args = vec![
        "--die-with-parent".to_string(),
        "--new-session".to_string(),
        "--ro-bind".to_string(),
        "/".to_string(),
        "/".to_string(),
        "--dev".to_string(),
        "/dev".to_string(),
        "--proc".to_string(),
        "/proc".to_string(),
        "--tmpfs".to_string(),
        "/tmp".to_string(),
    ];
    if !request.profile.network {
        args.push("--unshare-net".to_string());
    }
    for root in &request.profile.writable_roots {
        let canon = canonicalize_or_clone(root);
        args.push("--bind".to_string());
        args.push(canon.display().to_string());
        args.push(canon.display().to_string());
    }
    for root in &request.profile.readonly_roots {
        let canon = canonicalize_or_clone(root);
        args.push("--ro-bind".to_string());
        args.push(canon.display().to_string());
        args.push(canon.display().to_string());
    }
    args.push("--chdir".to_string());
    args.push(canonicalize_or_clone(cwd).display().to_string());
    args.push("--".to_string());
    args.extend(request.argv.iter().cloned());

    let mut cmd = Command::new(program);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(ShellLaunch {
        command: cmd,
        backend: "bubblewrap",
        sandboxed: true,
        warning: None,
    })
}

#[cfg(target_os = "linux")]
fn prepare_systemd_run(
    program: &Path,
    request: &ShellRunRequest,
    cwd: &Path,
) -> Result<ShellLaunch, String> {
    let mut args = vec![
        "--user".to_string(),
        "--wait".to_string(),
        "--collect".to_string(),
        "--pipe".to_string(),
        "-p".to_string(),
        "NoNewPrivileges=yes".to_string(),
        "-p".to_string(),
        "PrivateTmp=yes".to_string(),
        "-p".to_string(),
        "ProtectSystem=strict".to_string(),
        "-p".to_string(),
        "ProtectHome=read-only".to_string(),
    ];
    for root in &request.profile.writable_roots {
        args.push("-p".to_string());
        args.push(format!(
            "ReadWritePaths={}",
            canonicalize_or_clone(root).display()
        ));
    }
    if !request.profile.network {
        args.push("-p".to_string());
        args.push("PrivateNetwork=yes".to_string());
    }
    args.push("-p".to_string());
    args.push(format!(
        "WorkingDirectory={}",
        canonicalize_or_clone(cwd).display()
    ));
    args.push("--".to_string());
    args.extend(request.argv.iter().cloned());

    let mut cmd = Command::new(program);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(ShellLaunch {
        command: cmd,
        backend: "systemd-run",
        sandboxed: true,
        warning: None,
    })
}

#[cfg(target_os = "macos")]
fn prepare_seatbelt(request: &ShellRunRequest, cwd: &Path) -> Result<ShellLaunch, String> {
    let profile = build_seatbelt_profile(&request.profile, cwd)?;
    let profile_file = tempfile_seatbelt(&profile)?;
    let profile_path = profile_file.path().to_path_buf();

    let mut args = vec!["-f".to_string(), profile_path.display().to_string()];
    args.extend(request.argv.iter().cloned());

    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.args(&args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env(
            "HOME",
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        )
        .env("TMPDIR", std::env::temp_dir())
        .env("PATH", default_path())
        .env("LANG", "C.UTF-8");

    Ok(ShellLaunch {
        command: cmd,
        backend: "seatbelt",
        sandboxed: true,
        warning: None,
        _profile_file: Some(profile_file),
    })
}

#[cfg(target_os = "macos")]
fn build_seatbelt_profile(profile: &ShellPermissionProfile, cwd: &Path) -> Result<String, String> {
    let mut sb = String::from(
        "(version 1)\n\
         (deny default)\n\
         (allow process*)\n\
         (allow signal)\n\
         (allow sysctl-read)\n\
         (allow mach-lookup)\n\
         (allow file-read*)\n\
         (allow file-write* (literal \"/dev/null\"))\n\
         (allow file-write* (subpath \"/private/tmp\"))\n\
         (allow file-write* (subpath \"/tmp\"))\n",
    );
    let tmp = std::env::temp_dir();
    sb.push_str(&format!(
        "(allow file-write* (subpath \"{}\"))\n",
        escape_sb_path(&tmp)
    ));
    for root in &profile.writable_roots {
        sb.push_str(&format!(
            "(allow file-write* (subpath \"{}\"))\n",
            escape_sb_path(&canonicalize_or_clone(root))
        ));
    }
    sb.push_str(&format!(
        "(allow file-write* (subpath \"{}\"))\n",
        escape_sb_path(&canonicalize_or_clone(cwd))
    ));
    if profile.network {
        sb.push_str("(allow network*)\n");
    } else {
        sb.push_str("(deny network*)\n");
    }
    Ok(sb)
}

#[cfg(target_os = "macos")]
fn escape_sb_path(path: &Path) -> String {
    path.display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
pub(crate) struct TempSeatbelt {
    path: PathBuf,
}

#[cfg(target_os = "macos")]
impl TempSeatbelt {
    fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(target_os = "macos")]
impl Drop for TempSeatbelt {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(target_os = "macos")]
fn tempfile_seatbelt(contents: &str) -> Result<TempSeatbelt, String> {
    let path = std::env::temp_dir().join(format!(
        "medousa-shell-{}.sb",
        uuid::Uuid::new_v4().simple()
    ));
    let mut file = std::fs::File::create(&path)
        .map_err(|err| format!("failed to write seatbelt profile: {err}"))?;
    file.write_all(contents.as_bytes())
        .map_err(|err| format!("failed to write seatbelt profile: {err}"))?;
    Ok(TempSeatbelt { path })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn canonicalize_or_clone(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

pub(super) fn default_path() -> String {
    #[cfg(windows)]
    {
        r"C:\Windows\System32;C:\Windows".to_string()
    }
    #[cfg(not(windows))]
    {
        "/usr/bin:/bin:/usr/sbin:/sbin:/usr/local/bin".to_string()
    }
}

fn wait_command(
    mut cmd: Command,
    profile: &ShellPermissionProfile,
    backend: &str,
    sandboxed: bool,
    warning: Option<String>,
) -> Result<ShellRunResult, String> {
    let started = Instant::now();
    let max_output = profile.max_output_bytes;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed to spawn shell backend '{backend}': {err}"))?;

    let stdout_thread = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || read_limited(pipe, max_output)));
    let stderr_thread = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || read_limited(pipe, max_output)));

    let mut timed_out = false;
    let mut cancelled = false;
    let status = loop {
        if crate::shell_grapheme::workflow_cancellation_requested() {
            terminate_process_tree(&mut child);
            cancelled = true;
            break child.wait().unwrap_or_default();
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if profile.timeout_ms.is_some_and(|timeout_ms| {
                    started.elapsed() >= Duration::from_millis(timeout_ms)
                }) {
                    terminate_process_tree(&mut child);
                    timed_out = true;
                    break child.wait().unwrap_or_default();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(format!("shell.run wait failed: {err}")),
        }
    };

    // A shell can exit while a descendant still holds stdout/stderr open. Keep
    // supervising that owned process group through pipe drains so explicit
    // cancellation and operator deadlines remain effective during the drain.
    while stdout_thread
        .as_ref()
        .is_some_and(|handle| !handle.is_finished())
        || stderr_thread
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    {
        if crate::shell_grapheme::workflow_cancellation_requested() {
            terminate_process_tree(&mut child);
            cancelled = true;
            break;
        }
        if profile
            .timeout_ms
            .is_some_and(|timeout_ms| started.elapsed() >= Duration::from_millis(timeout_ms))
        {
            terminate_process_tree(&mut child);
            timed_out = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let stdout = stdout_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = if timed_out || cancelled {
        let mut msg = if cancelled {
            "shell.run cancelled with its owning Grapheme job".to_string()
        } else {
            format!(
                "shell.run timed out after {}ms",
                profile.timeout_ms.unwrap_or_default()
            )
        };
        let captured = stderr_thread
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        if !captured.is_empty() {
            msg.push('\n');
            msg.push_str(&captured);
        }
        msg
    } else {
        stderr_thread
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default()
    };

    Ok(ShellRunResult {
        exit_code: if timed_out || cancelled {
            -1
        } else {
            status.code().unwrap_or(-1)
        },
        stdout,
        stderr,
        backend: backend.to_string(),
        sandboxed,
        timed_out,
        duration_ms: started.elapsed().as_millis() as u64,
        warning,
    })
}

fn terminate_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    if child.id() != 0 {
        let _ = medousa_host::force_process_tree_stop_by_pid(child.id());
    }
    let _ = child.kill();
}

pub(super) fn read_limited(mut pipe: impl Read, max_bytes: usize) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if remaining > 0 {
                    buf.extend_from_slice(&chunk[..n.min(remaining)]);
                }
                // Continue draining after the retained output cap. Dropping
                // the pipe here can make a verbose child receive SIGPIPE and
                // fail even though only its captured output should truncate.
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_command_into_shell_argv() {
        let req = ShellRunRequest::from_args(&json!({
            "command": "echo hi",
            "network": false,
        }))
        .expect("parse");
        assert!(req.argv.len() >= 2);
        assert!(req.argv.last().is_some_and(|s| s == "echo hi"));
        assert!(!req.profile.network);
    }

    #[test]
    fn charter_blocks_network_enable() {
        let charter = ShellCharterDefaults {
            network: false,
            ..ShellCharterDefaults::sensitive()
        };
        let profile = ShellPermissionProfile::from_args_with_charter(
            &json!({
                "command": "echo hi",
                "network": true,
            }),
            &charter,
        )
        .expect("parse");
        assert!(!profile.network);
    }

    #[test]
    fn charter_intersects_binaries() {
        let charter = ShellCharterDefaults {
            allowed_binaries: vec!["git".to_string(), "ls".to_string()],
            ..ShellCharterDefaults::sensitive()
        };
        let profile = ShellPermissionProfile::from_args_with_charter(
            &json!({
                "argv": ["git", "status"],
                "allowed_binaries": ["git", "rm"],
            }),
            &charter,
        )
        .expect("parse");
        assert_eq!(profile.allowed_binaries, vec!["git".to_string()]);
    }

    #[test]
    fn charter_caps_timeout() {
        let charter = ShellCharterDefaults {
            timeout_ms: Some(5_000),
            ..ShellCharterDefaults::sensitive()
        };
        let profile = ShellPermissionProfile::from_args_with_charter(
            &json!({
                "command": "echo hi",
                "timeout_ms": 60_000,
            }),
            &charter,
        )
        .expect("parse");
        assert_eq!(profile.timeout_ms, Some(5_000));
    }

    #[test]
    fn shell_profile_has_no_implicit_execution_deadline() {
        let profile = ShellPermissionProfile::from_args_with_charter(
            &json!({"command":"sleep 1"}),
            &ShellCharterDefaults::sensitive(),
        )
        .expect("parse");
        assert_eq!(profile.timeout_ms, None);
    }

    #[test]
    fn output_limit_truncates_capture_but_still_drains_pipe() {
        let bytes = b"0123456789";
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let captured = read_limited(&mut cursor, 4);
        assert_eq!(captured, "0123");
        assert_eq!(cursor.position(), bytes.len() as u64);
    }

    #[test]
    fn charter_rejects_writable_outside_roots() {
        let charter = ShellCharterDefaults {
            writable_roots: vec![PathBuf::from("/tmp/allowed")],
            ..ShellCharterDefaults::sensitive()
        };
        let err = ShellPermissionProfile::from_args_with_charter(
            &json!({
                "command": "echo hi",
                "writable_roots": ["/tmp/elsewhere"],
            }),
            &charter,
        )
        .expect_err("outside charter");
        assert!(err.contains("writable_roots"));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn probe_reports_ready() {
        let status = probe_shell_sandbox();
        assert!(status.ready);
        assert!(!status.backend.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_sandbox_probe_rejects_unusable_backend() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("bwrap");
        let profile = ShellPermissionProfile::default();
        std::fs::write(
            &launcher,
            b"#!/bin/sh\nfor arg; do last=$arg; done\n[ \"$last\" = /bin/true ]\n",
        )
        .unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            check_linux_backend(
                LinuxBackend::Bubblewrap(launcher.clone()),
                &profile,
                Path::new("/")
            )
            .is_ok()
        );
        std::fs::write(&launcher, b"#!/bin/sh\nexit 42\n").unwrap();
        assert!(
            matches!(check_linux_backend(LinuxBackend::Bubblewrap(launcher), &profile, Path::new("/")), Err(error) if error.contains("unusable") && error.contains("42"))
        );
    }

    #[test]
    fn echo_runs_under_default_backend() {
        #[cfg(target_os = "linux")]
        if !probe_shell_sandbox().ready {
            return;
        }

        let req = ShellRunRequest::from_args(&json!({
            "command": "echo medousa-shell-ok",
            "timeout_ms": 10_000,
        }))
        .expect("parse");
        let result = run_sandboxed(&req).expect("run");
        assert!(!result.timed_out, "stderr={}", result.stderr);
        assert!(
            result.stdout.contains("medousa-shell-ok") || result.exit_code == 0,
            "stdout={} stderr={} backend={}",
            result.stdout,
            result.stderr,
            result.backend
        );
    }

    #[cfg(unix)]
    #[test]
    fn workflow_cancellation_stops_the_owned_shell_process_tree() {
        #[cfg(target_os = "linux")]
        if !probe_shell_sandbox().ready {
            return;
        }

        use std::sync::atomic::{AtomicBool, Ordering};

        let cancellation = std::sync::Arc::new(AtomicBool::new(false));
        let signal = std::sync::Arc::clone(&cancellation);
        let cancel_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            signal.store(true, Ordering::Release);
        });
        let request = ShellRunRequest::from_args(&json!({"command":"sleep 30"})).expect("parse");
        let result =
            crate::shell_grapheme::with_blocking_cancellation_scope(Some(cancellation), || {
                run_sandboxed(&request)
            })
            .expect("sandbox");
        cancel_thread.join().expect("cancellation signal");

        // A missed cancel runs `sleep 30` to a normal exit instead of -1.
        assert_eq!(result.exit_code, -1);
        assert!(result.stderr.contains("cancelled"));
        assert!(!result.timed_out);
    }
}
