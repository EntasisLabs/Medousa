//! What a terminal is running right now, and where: the PTY's foreground
//! process. Plain kernel lookups on one pid; nothing is spawned or enumerated.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Foreground {
    /// Executable name, without a login shell's leading dash.
    pub program: String,
    /// The process's working directory, when the platform reports one.
    pub cwd: Option<String>,
}

impl Foreground {
    #[cfg(unix)]
    pub(crate) fn of(pid: libc::pid_t) -> Option<Self> {
        let program = program(pid)?;
        let program = program.trim_start_matches('-').to_owned();
        (!program.is_empty()).then(|| Self {
            program,
            cwd: cwd(pid),
        })
    }
}

#[cfg(target_os = "macos")]
fn program(pid: libc::pid_t) -> Option<String> {
    let mut buffer = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is writable for exactly the length passed.
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let path = buffer.get(..usize::try_from(length).ok()?)?;
    Some(executable_name(std::str::from_utf8(path).ok()?).to_owned())
}

/// The last path segment that names a program: installs such as
/// `claude/versions/2.1.0` call the executable after its version.
#[cfg(any(target_os = "macos", test))]
fn executable_name(path: &str) -> &str {
    let named = |segment: &&str| {
        !segment.starts_with(|c: char| c.is_ascii_digit())
            && !matches!(*segment, "" | "versions" | "bin")
    };
    path.rsplit('/')
        .find(named)
        .or_else(|| path.rsplit('/').next())
        .unwrap_or(path)
}

#[cfg(target_os = "macos")]
fn cwd(pid: libc::pid_t) -> Option<String> {
    // SAFETY: a plain-old-data out parameter, valid when zeroed, and the
    // length passed is its own size.
    let info = unsafe {
        let mut info: libc::proc_vnodepathinfo = std::mem::zeroed();
        let size = std::mem::size_of_val(&info) as libc::c_int;
        let read = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        );
        (read == size).then_some(info)?
    };
    let path: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .iter()
        .flatten()
        .map(|byte| *byte as u8)
        .take_while(|byte| *byte != 0)
        .collect();
    String::from_utf8(path).ok().filter(|path| !path.is_empty())
}

#[cfg(target_os = "linux")]
fn program(pid: libc::pid_t) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|name| name.trim_end().to_owned())
}

#[cfg(target_os = "linux")]
fn cwd(pid: libc::pid_t) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/cwd"))
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn program(_: libc::pid_t) -> Option<String> {
    None
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn cwd(_: libc::pid_t) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioned_executables_keep_their_program_name() {
        assert_eq!(executable_name("/bin/zsh"), "zsh");
        assert_eq!(
            executable_name("/Users/me/.local/share/claude/versions/2.1.0"),
            "claude"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_terminal_reports_its_program_and_live_folder() {
        use crate::session::{Session, SessionId, SessionRootKind};
        let root = tempfile::tempdir().unwrap();
        let inner = root.path().canonicalize().unwrap().join("inner");
        std::fs::create_dir(&inner).unwrap();
        let session = Session::spawn_command_with_size(
            SessionId::new(),
            root.path().to_owned(),
            SessionRootKind::Scripts,
            None,
            vec!["/bin/sh".into()],
            80,
            24,
        )
        .unwrap();
        session.write(b"cd inner && exec sleep 30\n").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let expected = Foreground {
            program: "sleep".into(),
            cwd: Some(inner.to_string_lossy().into_owned()),
        };
        while session.foreground().as_ref() != Some(&expected) {
            assert!(
                std::time::Instant::now() < deadline,
                "{:?}",
                session.foreground()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        session.kill();
    }
}
