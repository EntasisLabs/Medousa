#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn medousa_runs_client_commands_without_the_daemon_binary() {
    let directory = tempfile::tempdir().unwrap();
    let launcher = directory.path().join("medousa");
    fs::copy(env!("CARGO_BIN_EXE_medousa"), &launcher).unwrap();

    let help = Command::new(&launcher).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("doctor"));

    let project = Command::new(&launcher)
        .args([
            "project",
            "list",
            "--limit",
            "0",
            "--daemon-url",
            "https://workshop.invalid",
        ])
        .output()
        .unwrap();
    assert!(!project.status.success());
    assert!(String::from_utf8_lossy(&project.stderr).contains("--limit must be between 1 and 500"));
}

#[test]
fn medousa_forwards_maintenance_arguments_and_daemon_exit_status() {
    let directory = tempfile::tempdir().unwrap();
    let launcher = directory.path().join("medousa");
    fs::copy(env!("CARGO_BIN_EXE_medousa"), &launcher).unwrap();
    let daemon = directory.path().join("medousa_daemon");
    fs::write(
        &daemon,
        "#!/bin/sh\nif [ \"$1\" = __medousa_operator_v1 ]; then\n    printf '%s\\n' \"$1\"\n    exit 0\nfi\nprintf '%s\\n' \"$@\"\nexit 37\n",
    )
    .unwrap();
    fs::set_permissions(&daemon, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(&launcher)
        .env_remove("MEDOUSA_MEDOUSA_DAEMON_BIN")
        .args(["doctor", "--config", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37));
    assert_eq!(
        output.stdout,
        b"__medousa_operator\ndoctor\n--config\n--json\n"
    );

    let output = Command::new(&launcher)
        .env_remove("MEDOUSA_MEDOUSA_DAEMON_BIN")
        .args(["setup", "--yes", "--no-daemon", "--no-tui"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37));
    assert_eq!(
        output.stdout,
        b"__medousa_operator\nsetup\n--yes\n--no-daemon\n--no-tui\n"
    );

    let output = Command::new(&launcher).arg("setup").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires a TTY"));
}

#[test]
fn medousa_rejects_a_daemon_without_maintenance_support() {
    let directory = tempfile::tempdir().unwrap();
    let launcher = directory.path().join("medousa");
    fs::copy(env!("CARGO_BIN_EXE_medousa"), &launcher).unwrap();
    let daemon = directory.path().join("medousa_daemon");
    fs::write(
        &daemon,
        "#!/bin/sh\nif [ \"$2\" = --help ]; then\n    printf '%s\\n' 'Usage: medousa_daemon [OPTIONS]'\n    exit 0\nfi\nprintf '%s\\n' 'starting old daemon'\nexit 42\n",
    )
    .unwrap();
    fs::set_permissions(&daemon, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(&launcher)
        .env_remove("MEDOUSA_MEDOUSA_DAEMON_BIN")
        .arg("status")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Update the engine package"));
}
