use super::process::{OUTPUT_LIMIT, argv, drain, validate};
use super::*;
use crate::request_principal::{RequestPrincipal, TransportClass};
use tempfile::TempDir;

fn config() -> TargetConfig {
    TargetConfig {
        name: "Lab".into(),
        host: "lab.local".into(),
        port: 22,
        username: "ops".into(),
        identity_file: None,
        agent_access: true,
    }
}
fn keys() -> Vec<String> {
    use base64::Engine;
    vec![format!(
        "ssh-ed25519 {}",
        base64::engine::general_purpose::STANDARD.encode([1; 48])
    )]
}
async fn host(root: &TempDir) -> Arc<SshHost> {
    SshHost::open(
        Arc::new(ForgeExecutionService::new()),
        root.path().into(),
        super::super::shell_session_host::ShellSessionHost::new(),
    )
    .await
    .unwrap()
}
async fn save(host: &SshHost) -> String {
    host.save(
        "user:alice".into(),
        SaveTarget {
            config: config(),
            host_keys: keys(),
        },
    )
    .await
    .unwrap()["target_id"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn personal_portal_without_a_profile_can_use_ssh() {
    let owner = super::owner_in_mode(&RequestPrincipal::portal_for_test(None, true), None, false)
        .expect("personal portal");
    assert_eq!(
        owner,
        crate::user_profiles::resolve_workshop_identity_user_id()
    );
}

#[test]
fn shared_portal_without_a_profile_cannot_use_ssh() {
    let error = super::owner_in_mode(
        &RequestPrincipal::portal_for_test(None, true),
        Some("user:admitted"),
        true,
    )
    .expect_err("shared portal");
    assert!(
        error
            .to_string()
            .contains("SSH requires a bound owner identity"),
        "{error}"
    );
}

#[test]
fn unbound_non_portal_principals_cannot_use_ssh() {
    let member = super::owner_in_mode(&RequestPrincipal::portal_for_test(None, false), None, false);
    assert!(
        member
            .unwrap_err()
            .to_string()
            .contains("bound owner identity")
    );
    for principal in [
        RequestPrincipal::anonymous(TransportClass::Direct),
        RequestPrincipal::peer_for_test(None),
        RequestPrincipal::external_agent_without_profile_for_test(),
    ] {
        assert!(
            super::owner_in_mode(&principal, None, false).is_err(),
            "{:?} used SSH",
            principal.kind()
        );
    }
}

#[test]
fn a_bound_portal_profile_owns_ssh() {
    let owner = super::owner_in_mode(
        &RequestPrincipal::portal_for_test(Some("user:seat"), true),
        None,
        false,
    )
    .expect("bound portal");
    assert_eq!(owner, "user:seat");
}

#[test]
fn local_app_ssh_owner_stays_the_admitted_turn_identity() {
    let owner = super::owner_in_mode(
        &RequestPrincipal::local_app(std::sync::Arc::from("home-local"), TransportClass::Loopback),
        Some("user:admitted"),
        false,
    )
    .expect("local app");
    assert_eq!(owner, "user:admitted");
    assert!(
        super::owner_in_mode(
            &RequestPrincipal::local_app(
                std::sync::Arc::from("home-local"),
                TransportClass::Loopback,
            ),
            None,
            false,
        )
        .is_err()
    );
}

#[tokio::test]
async fn keyscan_banner_comments_are_excluded_from_keys_saved_by_home() {
    let key = &keys()[0];
    let scan = format!(
        "# lab.local:22 SSH-2.0-OpenSSH_10.0\n\nlab.local {key}\n  # lab.local:22 SSH-2.0-OpenSSH_10.0\r\n[lab.local]:22 {key}\r\n"
    );
    let inspected_keys = process::parse_keyscan(&scan).unwrap();
    assert_eq!(inspected_keys, keys());
    // Exercise the JSON round trip used by inspection -> Home -> save.
    let inspection = serde_json::json!({"host_keys": inspected_keys});
    let save_input: SaveTarget = serde_json::from_value(serde_json::json!({
        "config": config(), "host_keys": inspection["host_keys"]
    }))
    .unwrap();
    let root = TempDir::new().unwrap();
    let host = host(&root).await;
    let saved = host.save("user:alice".into(), save_input).await.unwrap();
    let target = host
        .access("user:alice", saved["target_id"].as_str().unwrap(), true)
        .await
        .unwrap();
    assert_eq!(target.host_keys, keys());
}

#[test]
fn keyscan_comments_do_not_hide_missing_or_invalid_host_keys() {
    for scan in [
        "# lab.local:22 SSH-2.0-OpenSSH_10.0\n\n",
        "lab.local ssh-ed25519",
        "lab.local unsupported-key AAAA",
        "lab.local ssh-ed25519 invalid!",
    ] {
        assert!(process::parse_keyscan(scan).is_err(), "accepted {scan:?}");
    }
}

#[test]
fn endpoint_options_and_relative_credentials_are_rejected() {
    for hostname in [
        "-oProxyCommand=evil",
        "ops@lab",
        "lab;echo bad",
        "lab\nother",
        "lab/else",
    ] {
        assert!(
            validate(&TargetConfig {
                host: hostname.into(),
                ..config()
            })
            .is_err()
        );
    }
    assert!(
        validate(&TargetConfig {
            identity_file: Some("../key".into()),
            ..config()
        })
        .is_err()
    );
    assert!(
        validate(&TargetConfig {
            host: "2001:db8::1".into(),
            ..config()
        })
        .is_ok()
    );
    assert!(process::normalize_keys(&[format!("lab {}", keys()[0])]).is_err());
}

#[test]
fn commands_and_identity_stay_separate_from_ssh_options() {
    let target = Target {
        id: "ssh-target".into(),
        owner: "alice".into(),
        config: config(),
        host_keys: keys(),
    };
    let command = "printf '%s' '$HOME'; docker ps";
    let args = argv(
        &target,
        std::path::Path::new("/workshop/known_hosts"),
        Some(command),
    );
    assert_eq!(args.last().unwrap(), command);
    assert!(args.iter().any(|a| a == "StrictHostKeyChecking=yes"));
    assert!(args.iter().any(|a| a == "ForwardAgent=no"));
    assert!(args.iter().any(|a| a == "HostKeyAlias=ssh-target"));
    assert!(!target.summary().to_string().contains("host_keys"));
    assert!(!target.summary().to_string().contains("identity_file"));
}

#[tokio::test]
async fn targets_survive_restart_and_require_the_saved_owner_grant() {
    let root = TempDir::new().unwrap();
    let first = host(&root).await;
    let id = save(&first).await;
    assert!(first.access("user:bob", &id, true).await.is_err());
    first.set_access("user:alice", &id, false).await.unwrap();
    assert!(first.access("user:alice", &id, true).await.is_err());
    assert!(first.access("user:alice", &id, false).await.is_ok());
    assert_eq!(
        first.targets("user:alice", true).await["targets"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let next = host(&root).await;
    assert_eq!(
        next.targets("user:alice", false).await["targets"][0]["name"],
        "Lab"
    );
    next.remove("user:alice", &id).await.unwrap();
    assert!(next.access("user:alice", &id, false).await.is_err());
}

#[tokio::test]
async fn retries_reuse_receipts_and_restart_never_replays_remote_work() {
    let root = TempDir::new().unwrap();
    let first = host(&root).await;
    let id = save(&first).await;
    let (receipt, fresh) = first
        .reserve("user:alice", &id, "deploy-1", Some("deploy".into()), None)
        .await
        .unwrap();
    assert!(fresh);
    assert!(
        !first
            .reserve("user:alice", &id, "deploy-1", Some("deploy".into()), None)
            .await
            .unwrap()
            .1
    );
    assert!(
        first
            .reserve(
                "user:alice",
                &id,
                "deploy-1",
                Some("deploy-again".into()),
                None
            )
            .await
            .is_err()
    );
    assert!(
        first
            .status("user:bob", &receipt.execution_id)
            .await
            .is_err()
    );
    assert!(
        first
            .status("user:alice", "../../connections")
            .await
            .is_err()
    );
    let next = host(&root).await;
    let (recovered, fresh) = next
        .reserve("user:alice", &id, "deploy-1", Some("deploy".into()), None)
        .await
        .unwrap();
    assert!(!fresh);
    assert_eq!(recovered.status, "unknown");
    assert_eq!(recovered.execution_id, receipt.execution_id);
    assert_eq!(
        next.status("user:alice", &receipt.execution_id)
            .await
            .unwrap()["remote_outcome_unknown"],
        true
    );
}

#[tokio::test]
async fn output_is_bounded_but_the_pipe_is_fully_drained() {
    let (mut writer, reader) = tokio::io::duplex(8192);
    let task = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        writer
            .write_all(&vec![b'x'; OUTPUT_LIMIT * 3])
            .await
            .unwrap();
    });
    let (output, truncated) = drain(reader).await.unwrap();
    task.await.unwrap();
    assert!(truncated);
    assert_eq!(output.len(), OUTPUT_LIMIT);
}

#[test]
fn agent_schemas_cannot_supply_credentials_or_grants() {
    let mut input = serde_json::json!({"target_id": "saved", "request_key": "one", "command": "uptime", "timeout_ms": null});
    for field in [
        "host",
        "owner",
        "identity_file",
        "agent_access",
        "host_keys",
    ] {
        input[field] = "forged".into();
        assert!(serde_json::from_value::<RunInput>(input.clone()).is_err());
        input.as_object_mut().unwrap().remove(field);
    }
    assert!(
        owner(
            &RequestPrincipal::anonymous(crate::request_principal::TransportClass::Loopback),
            Some("user:alice")
        )
        .is_err()
    );
}

#[cfg(unix)]
async fn fake_host(root: &TempDir, script: &str) -> Arc<SshHost> {
    use std::os::unix::fs::PermissionsExt;
    let program = root.path().join("fake-ssh");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut host = host(root).await;
    Arc::get_mut(&mut host).unwrap().ssh_program = program;
    host
}

#[cfg(unix)]
#[tokio::test]
async fn command_completion_is_persisted_and_a_retry_does_not_execute_twice() {
    let root = TempDir::new().unwrap();
    let count = root.path().join("count");
    let first = fake_host(
        &root,
        &format!(
            "printf x >> '{}'; printf 'remote output'; printf 'diagnostic' >&2; exit 0",
            count.display()
        ),
    )
    .await;
    let id = save(&first).await;
    let input = RunInput {
        target_id: id,
        request_key: "run-once".into(),
        command: "uptime".into(),
        timeout_ms: None,
    };
    let started = first.run("user:alice", input.clone(), true).await.unwrap();
    let execution_id = started["execution_id"].as_str().unwrap();
    let finished = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let receipt = first.status("user:alice", execution_id).await.unwrap();
            if receipt["status"] == "succeeded" {
                break receipt;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(finished["stdout"], "remote output");
    assert_eq!(finished["stderr"], "diagnostic");
    assert_eq!(finished["exit_code"], 0);
    let reopened = host(&root).await;
    let replay = reopened.run("user:alice", input, true).await.unwrap();
    assert_eq!(replay, finished);
    assert_eq!(std::fs::read_to_string(count).unwrap(), "x");
}

#[cfg(unix)]
#[tokio::test]
async fn ssh_transport_failure_is_unknown_and_an_exit_failure_is_failed() {
    for (code, expected) in [(255, "unknown"), (7, "failed")] {
        let root = TempDir::new().unwrap();
        let first = fake_host(&root, &format!("exit {code}")).await;
        let id = save(&first).await;
        let (job, _) = first
            .reserve(
                "user:alice",
                &id,
                "failure",
                Some("remote-operation".into()),
                None,
            )
            .await
            .unwrap();
        first
            .execute(
                first.access("user:alice", &id, true).await.unwrap(),
                job.clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            first.status("user:alice", &job.execution_id).await.unwrap()["status"],
            expected
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn remote_timeout_never_claims_the_operation_was_cancelled() {
    let root = TempDir::new().unwrap();
    let first = fake_host(&root, "exec sleep 5").await;
    let id = save(&first).await;
    let (job, _) = first
        .reserve(
            "user:alice",
            &id,
            "slow",
            Some("slow remote operation".into()),
            Some(10),
        )
        .await
        .unwrap();
    first
        .execute(
            first.access("user:alice", &id, true).await.unwrap(),
            job.clone(),
        )
        .await
        .unwrap();
    let receipt = first.status("user:alice", &job.execution_id).await.unwrap();
    assert_eq!(receipt["status"], "unknown");
    assert_eq!(receipt["remote_outcome_unknown"], true);
}

#[test]
fn setup_routes_require_native_operator_access() {
    for entry in surface().inventory().entries() {
        assert_eq!(entry.required_capability, Some("admin.runtime"));
        assert_eq!(
            entry.browser_policy,
            crate::daemon::route_policy::BrowserPolicy::NativeOnly
        );
        assert!(!entry.bootstrap_public);
    }
}

#[cfg(unix)]
async fn await_transfer(host: &SshHost, id: &str) -> serde_json::Value {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let receipt = host.transfer_status("user:alice", id, false).await.unwrap();
            if !matches!(receipt["status"].as_str(), Some("starting" | "running"))
                && !host.transfers.lock().await.contains_key(id)
            {
                return receipt;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn managed_transfer_binary_roundtrip_and_grant_fences() {
    use medousa_types::ssh_transfer::Direction;
    use sha2::{Digest, Sha256};
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // The fake SSH only executes the daemon's fixed command, locally; no network.
    let host = fake_host(&temp, "for last do :; done; exec /bin/sh -c \"$last\"").await;
    let id = save(&host).await;
    let bytes: Vec<u8> = (0..200_000).map(|i| (i % 256) as u8).collect();
    let local = root.join("source");
    let remote = root.join("remote 'file");
    std::fs::write(&local, &bytes).unwrap();
    let file = FileGrant {
        direction: Direction::Upload,
        local_path: local.to_str().unwrap().into(),
        remote_path: remote.to_str().unwrap().into(),
        size_bytes: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
    };
    let mut input = TransferInput {
        target_id: id.clone(),
        request_key: "upload".into(),
        file: file.clone().into(),
    };
    assert!(host.transfer("user:alice", input.clone()).await.is_err());
    let download = FileGrant {
        direction: Direction::Download,
        local_path: root.join("download").to_str().unwrap().into(),
        ..file.clone()
    };
    host.test_set_transfer_policy(
        "user:alice",
        &id,
        TransferPolicy::Restricted {
            rules: vec![],
            legacy_grants: vec![file.clone(), download.clone()],
        },
    )
    .await
    .unwrap();
    assert!(host.transfer("user:bob", input.clone()).await.is_err());
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    let tid = start["transfer_id"].as_str().unwrap();
    assert_eq!(await_transfer(&host, tid).await["status"], "succeeded");
    assert_eq!(std::fs::read(&remote).unwrap(), bytes);
    assert_eq!(
        host.transfer("user:alice", input.clone()).await.unwrap()["status"],
        "succeeded"
    );
    assert!(host.transfer_status("user:bob", tid, true).await.is_err());
    input.file = download.into();
    assert!(host.transfer("user:alice", input.clone()).await.is_err());
    input.request_key = "download".into();
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    assert_eq!(
        await_transfer(&host, start["transfer_id"].as_str().unwrap()).await["status"],
        "succeeded"
    );
    assert_eq!(std::fs::read(&input.file.local_path).unwrap(), bytes);
    input.file = file.into();
    input.request_key = "no-clobber".into();
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    assert_eq!(
        await_transfer(&host, start["transfer_id"].as_str().unwrap()).await["status"],
        "failed"
    );
    std::fs::write(&local, b"wrong").unwrap();
    input.request_key = "checksum".into();
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    assert_eq!(
        await_transfer(&host, start["transfer_id"].as_str().unwrap()).await["status"],
        "failed"
    );
    std::fs::remove_file(&local).unwrap();
    std::os::unix::fs::symlink(&remote, &local).unwrap();
    input.request_key = "symlink".into();
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    assert_eq!(
        await_transfer(&host, start["transfer_id"].as_str().unwrap()).await["status"],
        "failed"
    );
    host.test_set_transfer_policy("user:alice", &id, TransferPolicy::Off)
        .await
        .unwrap();
    input.request_key = "revoked".into();
    assert!(host.transfer("user:alice", input).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn managed_transfer_cancel_and_restart_never_replay() {
    use medousa_types::ssh_transfer::Direction;
    use sha2::{Digest, Sha256};
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let host = fake_host(&temp, "exec sleep 30").await;
    let id = save(&host).await;
    let path = root.join("source");
    std::fs::write(&path, b"binary\0").unwrap();
    let file = FileGrant {
        direction: Direction::Upload,
        local_path: path.to_str().unwrap().into(),
        remote_path: root.join("destination").to_str().unwrap().into(),
        size_bytes: 7,
        sha256: format!("{:x}", Sha256::digest(b"binary\0")),
    };
    host.test_set_transfer_policy(
        "user:alice",
        &id,
        TransferPolicy::Restricted {
            rules: vec![],
            legacy_grants: vec![file.clone()],
        },
    )
    .await
    .unwrap();
    let input = TransferInput {
        target_id: id,
        request_key: "cancel".into(),
        file: file.into(),
    };
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    let tid = start["transfer_id"].as_str().unwrap();
    host.transfer_status("user:alice", tid, true).await.unwrap();
    let terminal = await_transfer(&host, tid).await;
    assert!(matches!(
        terminal["status"].as_str(),
        Some("cancelled" | "unknown")
    ));
    let reopened = super::tests::host(&temp).await;
    assert_eq!(
        reopened.transfer("user:alice", input).await.unwrap(),
        terminal
    );
    assert!(!root.join("destination").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn full_policy_without_hashes_roundtrip_and_independent_terminal() {
    use medousa_types::ssh_transfer::{Direction, TransferFile};
    use sha2::{Digest, Sha256};
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let host = fake_host(&temp, "for last do :; done; exec /bin/sh -c \"$last\"").await;
    let id = save(&host).await;
    let bytes = b"binary\0payload\xff";
    let mut input = TransferInput {
        target_id: id.clone(),
        request_key: "broad-upload".into(),
        file: TransferFile {
            direction: Direction::Upload,
            local_path: root.join("source").display().to_string(),
            remote_path: root.join("remote").display().to_string(),
            size_bytes: None,
            sha256: None,
        },
    };
    std::fs::write(&input.file.local_path, bytes).unwrap();
    assert!(host.transfer("user:alice", input.clone()).await.is_err());
    assert!(
        host.test_set_transfer_policy("user:bob", &id, TransferPolicy::Full)
            .await
            .is_err()
    );
    host.test_set_transfer_policy(
        "user:alice",
        &id,
        TransferPolicy::Restricted {
            rules: vec![],
            legacy_grants: vec![],
        },
    )
    .await
    .unwrap();
    assert!(host.transfer("user:alice", input.clone()).await.is_err());
    host.test_set_transfer_policy("user:alice", &id, TransferPolicy::Full)
        .await
        .unwrap();
    host.set_access("user:alice", &id, false).await.unwrap();
    assert!(host.access("user:alice", &id, true).await.is_err());
    assert!(
        host.set_transfer_grants("user:alice", &id, true, Some(vec![]))
            .await
            .is_err()
    );
    assert_eq!(
        host.targets("user:alice", true).await["targets"][0]["transfer_policy"]["mode"],
        "full"
    );
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    let receipt = await_transfer(&host, start["transfer_id"].as_str().unwrap()).await;
    assert_eq!(receipt["status"], "succeeded", "{receipt}");
    assert_eq!(
        receipt["verified_content"]["digest"]["hex"],
        format!("{:x}", Sha256::digest(bytes))
    );
    input.file.direction = Direction::Download;
    input.file.local_path = root.join("download").display().to_string();
    input.request_key = "broad-download".into();
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    let receipt = await_transfer(&host, start["transfer_id"].as_str().unwrap()).await;
    assert_eq!(receipt["status"], "succeeded", "{receipt}");
    assert_eq!(std::fs::read(&input.file.local_path).unwrap(), bytes);
    assert_eq!(receipt["verified_content"]["size_bytes"], bytes.len());
    input.request_key = "wrong-hash".into();
    input.file.local_path = root.join("wrong").display().to_string();
    input.file.size_bytes = Some(bytes.len() as u64);
    input.file.sha256 = Some("0".repeat(64));
    let start = host.transfer("user:alice", input.clone()).await.unwrap();
    assert_ne!(
        await_transfer(&host, start["transfer_id"].as_str().unwrap()).await["status"],
        "succeeded"
    );
    assert!(!std::path::Path::new(&input.file.local_path).exists());
    host.test_set_transfer_policy("user:alice", &id, TransferPolicy::Off)
        .await
        .unwrap();
    input.request_key = "off".into();
    assert!(host.transfer("user:alice", input).await.is_err());
}

#[tokio::test]
async fn migration_preserves_only_previously_effective_exact_grants() {
    use medousa_types::ssh_transfer::Direction;
    let temp = TempDir::new().unwrap();
    let original = host(&temp).await;
    let on = save(&original).await;
    let off = save(&original).await;
    let grant = FileGrant {
        direction: Direction::Upload,
        local_path: "/tmp/local".into(),
        remote_path: "/tmp/remote".into(),
        size_bytes: 0,
        sha256: "0".repeat(64),
    };
    let mut old = original.store.lock().await.clone();
    old.transfer_policies.clear();
    old.transfer_policy_revisions.clear();
    old.targets.get_mut(&off).unwrap().config.agent_access = false;
    old.transfer_grants.insert(on.clone(), vec![grant.clone()]);
    old.transfer_grants.insert(off.clone(), vec![grant.clone()]);
    original.persist(&old).await.unwrap();
    let upgraded = host(&temp).await;
    let exact = TransferInput {
        target_id: on.clone(),
        request_key: "migration".into(),
        file: grant.into(),
    };
    assert!(
        upgraded
            .authorize_transfer("user:alice", &exact)
            .await
            .is_ok()
    );
    let mut broad = exact.clone();
    broad.file.size_bytes = None;
    broad.file.sha256 = None;
    assert!(
        upgraded
            .authorize_transfer("user:alice", &broad)
            .await
            .is_err()
    );
    upgraded.set_access("user:alice", &on, false).await.unwrap();
    upgraded.set_access("user:alice", &off, true).await.unwrap();
    assert!(
        upgraded
            .authorize_transfer("user:alice", &exact)
            .await
            .is_ok()
    );
    let disabled = TransferInput {
        target_id: off,
        ..exact
    };
    assert!(
        upgraded
            .authorize_transfer("user:alice", &disabled)
            .await
            .is_err()
    );
    assert!(upgraded.store.lock().await.transfer_grants.is_empty());
}

#[tokio::test]
async fn restricted_policy_matches_both_paths_and_direction_not_prefixes() {
    use medousa_types::ssh_transfer::{Direction, TransferFile};
    let temp = TempDir::new().unwrap();
    let host = host(&temp).await;
    let id = save(&host).await;
    let policy = serde_json::from_value(serde_json::json!({"mode":"restricted","rules":[{"local":{"kind":"directory","path":"/data/local"},"remote":{"kind":"exact","path":"/data/remote/file"},"direction":"upload"}]})).unwrap();
    host.test_set_transfer_policy("user:alice", &id, policy)
        .await
        .unwrap();
    let mut input = TransferInput {
        target_id: id,
        request_key: "rule".into(),
        file: TransferFile {
            direction: Direction::Upload,
            local_path: "/data/local/nested/file".into(),
            remote_path: "/data/remote/file".into(),
            size_bytes: None,
            sha256: None,
        },
    };
    assert!(host.authorize_transfer("user:alice", &input).await.is_ok());
    input.file.direction = Direction::Download;
    assert!(host.authorize_transfer("user:alice", &input).await.is_err());
    input.file.direction = Direction::Upload;
    input.file.local_path = "/data/local-other/file".into();
    assert!(host.authorize_transfer("user:alice", &input).await.is_err());
    input.file.local_path = "/data/local/../outside".into();
    assert!(host.transfer("user:alice", input.clone()).await.is_err());
    input.file.local_path = "/data/local/file".into();
    input.file.remote_path = "/data/remote/other".into();
    assert!(host.authorize_transfer("user:alice", &input).await.is_err());
}

impl SshHost {
    async fn test_set_transfer_policy(
        &self,
        owner: &str,
        id: &str,
        policy: TransferPolicy,
    ) -> Result<()> {
        let revision = self.store.lock().await.transfer_policy_revisions[id].clone();
        self.set_transfer_policy(owner, id, &revision, policy).await
    }
}

#[tokio::test]
async fn policy_revision_is_atomic_persisted_and_never_reused() {
    use medousa_types::ssh_transfer::TransferPolicyUpdate;
    let temp = TempDir::new().unwrap();
    let original = host(&temp).await;
    let id = save(&original).await;
    let revision = original.store.lock().await.transfer_policy_revisions[&id].clone();
    let wire = serde_json::json!({"expected_revision": revision, "mode": "full"});
    let update: TransferPolicyUpdate = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&update).unwrap(), wire);
    assert!(
        serde_json::from_value::<TransferPolicyUpdate>(serde_json::json!({"mode":"off"})).is_err()
    );
    assert!(
        serde_json::from_value::<TransferPolicyUpdate>(
            serde_json::json!({"mode":"off", "expected_revision": 1})
        )
        .is_err()
    );
    let (a, b) = tokio::join!(
        original.set_transfer_policy("user:alice", &id, &revision, TransferPolicy::Full),
        original.set_transfer_policy("user:alice", &id, &revision, TransferPolicy::Off)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(
        a.err()
            .or_else(|| b.err())
            .unwrap()
            .is::<transfer::StaleTransferPolicy>()
    );
    let before = original.targets("user:alice", false).await;
    let bytes = std::fs::read(temp.path().join("connections.json")).unwrap();
    assert!(
        original
            .set_transfer_policy("user:alice", &id, &revision, TransferPolicy::Off)
            .await
            .unwrap_err()
            .is::<transfer::StaleTransferPolicy>()
    );
    assert_eq!(
        std::fs::read(temp.path().join("connections.json")).unwrap(),
        bytes
    );
    assert_eq!(original.targets("user:alice", false).await, before);
    let current = before["targets"][0]["transfer_policy_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(revision, current);
    drop(original);
    let reopened = host(&temp).await;
    assert_eq!(reopened.targets("user:alice", false).await, before);
    reopened
        .set_transfer_policy("user:alice", &id, &current, TransferPolicy::Off)
        .await
        .unwrap();
    let off = reopened.store.lock().await.transfer_policy_revisions[&id].clone();
    assert_ne!(off, current);
    reopened.set_access("user:alice", &id, false).await.unwrap();
    assert!(
        reopened
            .set_transfer_grants("user:alice", &id, true, Some(vec![]))
            .await
            .is_err()
    );
    assert_eq!(
        reopened.store.lock().await.transfer_policy_revisions[&id],
        off
    );
    reopened.remove("user:alice", &id).await.unwrap();
    let replacement = save(&reopened).await;
    assert_ne!(replacement, id);
    assert!(
        reopened
            .set_transfer_policy("user:alice", &replacement, &off, TransferPolicy::Full)
            .await
            .unwrap_err()
            .is::<transfer::StaleTransferPolicy>()
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn restricted_home_paths_roundtrip_and_reject_escapes() {
    use medousa_types::ssh_transfer::{Direction, TransferFile};
    use std::os::unix::fs::symlink;
    let temp = TempDir::new().unwrap();
    let home = std::env::var_os("HOME").expect("home");
    let files = tempfile::tempdir_in(home).unwrap();
    let base = files.path().canonicalize().unwrap();
    let local = base.join("local");
    let remote = base.join("remote");
    let outside = base.join("outside");
    for path in [&local, &remote, &outside] {
        std::fs::create_dir(path).unwrap();
    }
    std::fs::create_dir(local.join("nested")).unwrap();
    std::fs::create_dir(remote.join("nested")).unwrap();
    std::fs::write(local.join("nested/source"), b"hello\0").unwrap();
    std::fs::write(outside.join("secret"), b"secret").unwrap();
    symlink(&outside, local.join("escape")).unwrap();
    symlink(&outside, remote.join("escape")).unwrap();
    symlink(outside.join("secret"), local.join("leaf-link")).unwrap();
    symlink(outside.join("secret"), remote.join("leaf-link")).unwrap();
    std::fs::hard_link(outside.join("secret"), local.join("hard-link")).unwrap();
    std::fs::hard_link(outside.join("secret"), remote.join("hard-link")).unwrap();
    let host = fake_host(&temp, "for last do :; done; exec /bin/sh -c \"$last\"").await;
    let id = save(&host).await;
    let policy = serde_json::from_value(serde_json::json!({"mode":"restricted","rules":[{"local":{"kind":"directory","path":local},"remote":{"kind":"directory","path":remote},"direction":"both"}]})).unwrap();
    host.test_set_transfer_policy("user:alice", &id, policy)
        .await
        .unwrap();
    for (index, (direction, l, r, success)) in [
        (Direction::Upload, "nested/source", "nested/file", true),
        (Direction::Download, "nested/result", "nested/file", true),
        (Direction::Upload, "escape/secret", "bad1", false),
        (Direction::Upload, "nested/source", "escape/bad2", false),
        (Direction::Download, "bad3", "escape/secret", false),
        (Direction::Download, "escape/bad4", "nested/file", false),
        (Direction::Upload, "leaf-link", "bad5", false),
        (Direction::Download, "bad6", "leaf-link", false),
        (Direction::Upload, "hard-link", "bad7", false),
        (Direction::Download, "bad8", "hard-link", false),
        (Direction::Upload, "nested/source", "leaf-link", false),
        (Direction::Download, "leaf-link", "nested/file", false),
        (Direction::Upload, "nested/source", "nested/file", false),
    ]
    .into_iter()
    .enumerate()
    {
        let input = TransferInput {
            target_id: id.clone(),
            request_key: format!("restricted-{index}"),
            file: TransferFile {
                direction,
                local_path: local.join(l).display().to_string(),
                remote_path: remote.join(r).display().to_string(),
                size_bytes: None,
                sha256: None,
            },
        };
        let start = host.transfer("user:alice", input).await.unwrap();
        let receipt = await_transfer(&host, start["transfer_id"].as_str().unwrap()).await;
        assert_eq!(
            receipt["status"] == "succeeded",
            success,
            "{index}: {receipt}"
        );
    }
    assert_eq!(
        std::fs::read(local.join("nested/result")).unwrap(),
        b"hello\0"
    );
    assert_eq!(std::fs::read(outside.join("secret")).unwrap(), b"secret");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
}

#[tokio::test]
async fn revoke_fences_new_admission_and_cancels_only_matching_target() {
    use tokio_util::sync::CancellationToken;
    let temp = TempDir::new().unwrap();
    let host = host(&temp).await;
    let id = save(&host).await;
    let other = save(&host).await;
    host.test_set_transfer_policy("user:alice", &id, TransferPolicy::Full)
        .await
        .unwrap();
    let revision = host.store.lock().await.transfer_policy_revisions[&id].clone();
    let token = CancellationToken::new();
    let other_token = CancellationToken::new();
    host.transfers.lock().await.extend([
        ("first".into(), (id.clone(), token.clone())),
        ("second".into(), (other, other_token.clone())),
    ]);
    assert!(
        host.set_transfer_policy("user:alice", &id, "stale", TransferPolicy::Off)
            .await
            .unwrap_err()
            .is::<transfer::StaleTransferPolicy>()
    );
    assert!(!token.is_cancelled());
    assert!(
        host.set_transfer_policy("user:alice", &id, &revision, TransferPolicy::Full)
            .await
            .is_err()
    );
    host.set_transfer_policy("user:alice", &id, &revision, TransferPolicy::Off)
        .await
        .unwrap();
    assert!(token.is_cancelled());
    assert!(!other_token.is_cancelled());
    assert_eq!(
        host.targets("user:alice", false).await["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["target_id"] == id)
            .unwrap()["transfer_policy"]["mode"],
        "off"
    );
    assert!(
        host.test_set_transfer_policy("user:alice", &id, TransferPolicy::Full)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn only_proven_ssh_rejections_can_be_corrected_in_the_same_turn() {
    use medousa_runtime::tool_loop::{CheckedToolOutput, checked_tool_call};
    let root = TempDir::new().unwrap();
    let host = host(&root).await;
    let id = save(&host).await;
    let owner = "user:alice";
    let invalid = [
        host.reserve(owner, &id, "a", Some("".into()), None)
            .await
            .unwrap_err(),
        host.reserve(owner, &id, "", None, None).await.unwrap_err(),
        host.transfer_status(owner, "bad", true).await.unwrap_err(),
        host.terminal_input(
            owner,
            TerminalWriteInput {
                execution_id: "bad".into(),
                input: Some("test".into()),
                after_sequence: None,
                wait_ms: None,
            },
        )
        .await
        .unwrap_err(),
    ];
    for err in invalid {
        let message = err.to_string();
        let result = checked_tool_call(crate::public_api::COGNITION_RUNTIME_MUTATE, async {
            Err(crate::runtime_api::ssh_mutation_error(err))
        })
        .await
        .unwrap();
        assert!(matches!(result, CheckedToolOutput::Rejected(_)));
        // Identical text from the transport or store proves nothing.
        assert!(
            checked_tool_call(crate::public_api::COGNITION_RUNTIME_MUTATE, async {
                Err(crate::runtime_api::ssh_mutation_error(anyhow::anyhow!(
                    message
                )))
            })
            .await
            .is_err()
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn invalid_transfer_can_be_corrected_without_replaying_a_sibling() {
    use medousa_types::ssh_transfer::{Direction, TransferFile};
    let root = TempDir::new().unwrap();
    let folder = root.path().canonicalize().unwrap();
    let host = fake_host(&root, "for last do :; done; exec /bin/sh -c \"$last\"").await;
    let id = save(&host).await;
    host.test_set_transfer_policy("user:alice", &id, TransferPolicy::Full)
        .await
        .unwrap();
    let source = folder.join("source");
    std::fs::write(&source, b"payload").unwrap();
    let mut input = TransferInput {
        target_id: id,
        request_key: "one".into(),
        file: TransferFile {
            direction: Direction::Upload,
            local_path: source.display().to_string(),
            remote_path: folder.join("one").display().to_string(),
            size_bytes: None,
            sha256: None,
        },
    };
    let first = host.transfer("user:alice", input.clone()).await.unwrap();
    input.request_key = "two".into();
    input.file.remote_path = "C:relative".into();
    let err = host
        .transfer("user:alice", input.clone())
        .await
        .unwrap_err();
    assert!(err.is::<SshRejection>());
    assert_eq!(
        await_transfer(&host, first["transfer_id"].as_str().unwrap()).await["status"],
        "succeeded"
    );
    input.file.remote_path = folder.join("two").display().to_string();
    let second = host.transfer("user:alice", input).await.unwrap();
    assert_eq!(
        await_transfer(&host, second["transfer_id"].as_str().unwrap()).await["status"],
        "succeeded"
    );
    assert_eq!(std::fs::read(folder.join("one")).unwrap(), b"payload");
    assert_eq!(std::fs::read(folder.join("two")).unwrap(), b"payload");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_tmp_upload_and_download_still_reject_child_links() {
    use medousa_types::ssh_transfer::{Direction, TransferFile};
    let root = TempDir::new().unwrap();
    let files = tempfile::tempdir_in("/tmp").unwrap();
    let folder = files.path();
    let remote = folder.canonicalize().unwrap().join("remote");
    let host = fake_host(&root, "for last do :; done; exec /bin/sh -c \"$last\"").await;
    let id = save(&host).await;
    host.test_set_transfer_policy("user:alice", &id, TransferPolicy::Full)
        .await
        .unwrap();
    std::fs::write(folder.join("source"), b"test\0data").unwrap();
    std::os::unix::fs::symlink(folder, folder.join("link")).unwrap();
    for (name, direction, success) in [
        ("source", Direction::Upload, true),
        ("copy", Direction::Download, true),
        ("link/source", Direction::Upload, false),
        ("link/other", Direction::Download, false),
    ] {
        let input = TransferInput {
            target_id: id.clone(),
            request_key: name.into(),
            file: TransferFile {
                direction,
                local_path: folder.join(name).display().to_string(),
                remote_path: remote.display().to_string(),
                size_bytes: None,
                sha256: None,
            },
        };
        assert!(input.file.local_path.starts_with("/tmp/"));
        let start = host.transfer("user:alice", input).await.unwrap();
        let result = await_transfer(&host, start["transfer_id"].as_str().unwrap()).await;
        assert_eq!(
            result["status"],
            if success { "succeeded" } else { "failed" }
        );
    }
    assert_eq!(std::fs::read(folder.join("copy")).unwrap(), b"test\0data");
    assert!(!folder.join("other").exists());
}
