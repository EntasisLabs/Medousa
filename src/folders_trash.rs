//! Native, recoverable trash only. No unlink fallback.

use std::path::Path;

use axum::http::StatusCode;

use crate::store_root::StoreRoot;

use super::folders_fs::{FolderError, Result};

pub(super) fn trash(parent: &StoreRoot, leaf: &str, absolute: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    let command = Some(("/usr/bin/gio", &["trash", "--"] as &[&str]));
    #[cfg(target_os = "macos")]
    let command = Some(("/usr/bin/trash", &["-s"] as &[&str]));
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let command: Option<(&str, &[&str])> = None;

    let unavailable = || {
        FolderError::new(
            StatusCode::NOT_IMPLEMENTED,
            "OS trash is unavailable for this file; no hard delete was attempted",
        )
    };
    let (program, args) = command.ok_or_else(unavailable)?;
    #[cfg(any(unix, windows))]
    {
        use std::process::{Command, Stdio};
        let mut command = Command::new(program);
        command
            .args(args)
            .arg(format!("./{leaf}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        parent.configure_command_current_dir(
            &mut command,
            absolute.parent().ok_or_else(unavailable)?,
        )?;
        // A trash backend may inspect a path after our digest check. Holding
        // the directory prevents an ancestor substitution, not a concurrent
        // same-directory leaf replacement by another process.
        use std::time::{Duration, Instant};
        let mut child = command.spawn().map_err(|_| unavailable())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => return Err(unavailable()),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(unavailable());
                }
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (program, args, parent, leaf, absolute);
        Err(unavailable())
    }
}
