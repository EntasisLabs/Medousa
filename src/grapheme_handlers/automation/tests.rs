use super::*;
use crate::grapheme_script::{service::GraphemeScriptService, store::with_temp_grapheme_scripts};
use medousa_forge::{
    execution::ForgeExecutionService,
    forge::SealOptions,
    model::{ExecutorDescriptor, WorkState},
};
use std::{fs, path::Path};

fn open(dir: &Path) -> Arc<Forge> {
    let mut forge = Forge::open(dir).unwrap();
    forge.attach_execution(Arc::new(ForgeExecutionService::new()));
    Arc::new(forge)
}
fn finish(forge: &Forge, id: &WorkId, success: bool) {
    let actor = Forge::system_actor();
    let (item, lease) = forge
        .begin_attempt(
            id,
            ExecutorDescriptor {
                kind: "coder".into(),
                detail: json!({}),
            },
            None,
            &actor,
        )
        .unwrap();
    if success {
        fs::write(
            item.environment.unwrap().worktree.join("note.txt"),
            "review this",
        )
        .unwrap();
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor)
            .unwrap();
        assert_eq!(item.state, WorkState::AwaitingReview);
    } else {
        forge
            .fail_attempt(&lease, "fixture failure", &actor)
            .unwrap();
    }
}

#[test]
fn recorded_attempt_to_inbox_replay_and_restart() {
    with_temp_grapheme_scripts(|| {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let repo = dir.join("repo");
        let root = dir.join("forge");
        fs::create_dir(&repo).unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q", "-b", "fixture"])
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
        medousa_forge::git::GitEngine::detect()
            .unwrap()
            .bootstrap_empty_repository(&repo, "fixture")
            .unwrap();
        let forge = open(&root);
        let actor = Forge::system_actor();
        let item = forge
            .register(
                "fixture",
                "local",
                &repo,
                "fixture",
                "fixture-owner",
                &actor,
            )
            .unwrap();
        forge.provision(&item.id, &actor).unwrap();
        let installation = medousa_types::secrets::InstallationId::parse(
            crate::workshop_authority::TEST_INSTALLATION_ID,
        )
        .unwrap();
        crate::workshop_authority::initialize(&installation).unwrap();
        let credentials = Arc::new(LocalCredentialSet::new([]));
        let secret = credentials.provision_process_credential();
        let p =
            RequestPrincipal::local_app(secret.credential_id().into(), TransportClass::Loopback);
        let policy = dir.join("policy.toml");
        let allowed = "[grapheme]\nallowed_modules=[\"automation\"]";
        fs::write(&policy, allowed).unwrap();
        let mut host = Automation {
            tools: None,
            fixture: Some(Arc::new(code::Host::new(
                crate::daemon::router::build_liveness_surface(),
                Default::default(),
            ))),
            forge,
            credentials,
            lifecycle: Default::default(),
            policy: policy.clone(),
            scripts: GraphemeScriptStore::root_dir(),
            owner: || "fixture-owner".into(),
        };
        let source = r#"query Review { automation.follow_up(message: "Review {work_id} after {kind}") { state { current } } }"#;
        let entry = GraphemeScriptService::save(
            None,
            "review",
            source,
            vec!["automation".into()],
            vec![],
            None,
            None,
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let req = |command: Value| {
            serde_json::from_value(
                json!({"workshop":authority().unwrap(),"work_id":item.id,"command":command}),
            )
            .unwrap()
        };
        let call = |host: &Automation, p: &RequestPrincipal, cmd: Value| {
            runtime
                .block_on(host.request(p.clone(), req(cmd)))
                .map(|v| v.0)
        };
        let control = |host: &Automation, cmd: Value| call(host, &p, cmd).unwrap();
        let history = |host: &Automation| {
            control(host, json!({"op":"history"}))["runs"]
                .as_array()
                .unwrap()
                .clone()
        };
        let inbox = |host: &Automation| {
            control(host, json!({"op":"inbox"}))["inbox"]
                .as_array()
                .unwrap()
                .clone()
        };
        let list = json!({"op":"list"});
        assert!(
            call(
                &host,
                &RequestPrincipal::portal_for_test(None, true),
                list.clone()
            )
            .is_err()
        );
        let foreign = Automation {
            owner: || "foreign".into(),
            ..host.clone()
        };
        assert!(call(&foreign, &p, list.clone()).is_err());
        runtime.block_on(host.sweep()).unwrap();
        assert!(!root.join(DIR).exists() || history(&host).is_empty());
        let register = |id: &str, kind: &str| json!({"op":"register","id":id,"kind":kind,"script":{"id":entry.id,"version":entry.version,"body_hash":entry.body_hash}});
        assert_eq!(
            control(&host, register("review", "attempt_completed"))["subscriptions"][0]["enabled"],
            false
        );
        control(&host, register("failure", "attempt_failed"));
        finish(&host.forge, &item.id, false);
        runtime.block_on(host.sweep()).unwrap();
        assert!(history(&host).is_empty());
        let enable = |id: &str, rev: u64| json!({"op":"enable","id":id,"revision":rev,"expires_at":Utc::now()+chrono::Duration::hours(1)});
        control(&host, enable("review", 1));
        control(&host, enable("failure", 2));
        runtime.block_on(host.sweep()).unwrap();
        assert!(history(&host).is_empty());
        let worker = {
            let _guard = runtime.enter();
            host.spawn()
        };
        finish(&host.forge, &item.id, true);
        for _ in 0..100 {
            if !inbox(&host).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        worker.abort();
        let events = control(&host, json!({"op":"events"}));
        let failed = &events["events"][0]["id"];
        let completed = &events["events"][1]["id"];
        let runs = history(&host);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(
            &runs[0]["status"]["result"]["event_id"], completed,
            "{runs:?}"
        );
        assert_eq!(
            inbox(&host)[0]["action"]["message"],
            format!("Review {} after attempt_completed", item.id)
        );
        control(&host, json!({"op":"acknowledge","run_id":1}));
        let replay = |key: &str| json!({"op":"replay","id":"failure","revision":4,"event_id":failed,"request_id":key});
        let mut wrong = replay("wrong");
        wrong["event_id"] = completed.clone();
        assert!(call(&host, &p, wrong).is_err());
        for _ in 0..2 {
            assert_eq!(control(&host, replay("one"))["run_id"], 2);
        }
        // Actual result+inbox replacement succeeds but reports an error.
        // Reopen and sweep twice: never reissue a published effect.
        let lost = medousa_store::FileTransaction::with_faults(
            host.forge.store().store_root_arc().clone(),
            Arc::new(LostConfirmation(Default::default())),
        );
        let _enter = runtime.enter();
        let error = host
            .transact(&item.id.storage_key(), None, &lost)
            .unwrap_err();
        assert!(error.to_string().contains("confirmation lost"), "{error}");
        drop(_enter);
        host.forge = open(&root);
        for _ in 0..2 {
            runtime.block_on(host.sweep()).unwrap();
        }
        let messages = inbox(&host);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["acknowledged"], true);
        assert_eq!(
            messages[1]["action"]["message"],
            format!("Review {} after attempt_failed", item.id)
        );
        assert_eq!(events, control(&host, json!({"op":"events"})));
        // Simulate loss after the durable running claim, before the call.
        // Recovery must not infer that no side effects took place.
        control(&host, replay("uncertain"));
        let lost = medousa_store::FileTransaction::with_faults(
            host.forge.store().store_root_arc().clone(),
            Arc::new(LostConfirmation(true.into())),
        );
        let error = host
            .transact(&item.id.storage_key(), None, &lost)
            .unwrap_err();
        assert!(error.to_string().contains("confirmation lost"));
        host.forge = open(&root);
        runtime.block_on(host.sweep()).unwrap();
        assert!(
            history(&host)[2]["status"]["error"]
                .as_str()
                .unwrap()
                .contains("outcome unknown")
        );
        assert_eq!(inbox(&host).len(), 2);
        assert_eq!(control(&host, replay("uncertain"))["run_id"], 3);
        control(&host, replay("policy"));
        fs::write(&policy, "[grapheme]\nallowed_modules=[\"core\"]").unwrap();
        assert!(call(&host, &p, replay("blocked")).is_err());
        runtime.block_on(host.sweep()).unwrap();
        assert_eq!(history(&host)[3]["status"]["state"], "failed");
        fs::write(&policy, allowed).unwrap();
        control(
            &host,
            json!({"op":"replay","id":"review","revision":3,"event_id":completed,"request_id":"cancel"}),
        );
        control(&host, json!({"op":"disable","id":"review","revision":3}));
        control(&host, json!({"op":"remove","id":"review","revision":6}));
        assert_eq!(history(&host)[4]["status"]["error"], "subscription revoked");
        control(&host, replay("version"));
        control(&host, replay("revocation"));
        GraphemeScriptService::save(
            None,
            "review",
            source,
            vec!["automation".into()],
            vec![],
            None,
            None,
        )
        .unwrap();
        assert!(call(&host, &p, replay("stale")).is_err());
        runtime.block_on(host.sweep()).unwrap();
        host.lifecycle.revoke(
            secret.credential_id(),
            1,
            crate::credential_lifecycle::CredentialKind::LocalApp,
            "fixture",
        );
        assert!(call(&host, &p, list.clone()).is_err());
        host.credentials.revoke("daemon-self");
        assert!(call(&host, &p, list.clone()).is_err());
        runtime.block_on(host.sweep()).unwrap();
        let fresh = host.credentials.provision_process_credential();
        let new =
            RequestPrincipal::local_app(fresh.credential_id().into(), TransportClass::Loopback);
        let runs = call(&host, &new, json!({"op":"history"})).unwrap();
        assert_eq!(runs["runs"][5]["status"]["state"], "failed");
        assert_eq!(runs["runs"][6]["status"]["error"], "credential revoked");
        assert_eq!(
            call(&host, &new, json!({"op":"inbox"})).unwrap()["inbox"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        call(
            &host,
            &new,
            json!({"op":"disable","id":"failure","revision":4}),
        )
        .unwrap();
        assert_eq!(
            host.forge.inspect(&item.id).unwrap().state,
            WorkState::AwaitingReview
        );
    });
}

#[test]
fn subscription_matrix() {
    for (answer, native) in [
        ("CLEAN", false),
        ("work needs changes", false),
        ("agent tools", false),
        ("CLEAN", true),
        ("work needs changes", true),
        ("failed status", true),
    ] {
        with_temp_grapheme_scripts(|| {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().canonicalize().unwrap();
            let repo = dir.join("repo");
            let root = dir.join("forge");
            fs::create_dir(&repo).unwrap();
            assert!(
                std::process::Command::new("git")
                    .args(["init", "-q", "-b", "fixture"])
                    .current_dir(&repo)
                    .status()
                    .unwrap()
                    .success()
            );
            medousa_forge::git::GitEngine::detect()
                .unwrap()
                .bootstrap_empty_repository(&repo, "fixture")
                .unwrap();
            let forge = open(&root);
            let actor = Forge::system_actor();
            let item = forge
                .register(
                    "fixture",
                    "local",
                    &repo,
                    "fixture",
                    "fixture-owner",
                    &actor,
                )
                .unwrap();
            forge.provision(&item.id, &actor).unwrap();
            let installation = medousa_types::secrets::InstallationId::parse(
                crate::workshop_authority::TEST_INSTALLATION_ID,
            )
            .unwrap();
            crate::workshop_authority::initialize(&installation).unwrap();
            let credentials = Arc::new(LocalCredentialSet::new([]));
            let secret = credentials.provision_process_credential();
            let p = RequestPrincipal::local_app(
                secret.credential_id().into(),
                TransportClass::Loopback,
            );
            let policy = dir.join("policy.toml");
            let allowed =
                "[grapheme]\nallowed_modules=[\"automation\",\"daemon\",\"flow\",\"medousa\"]";
            fs::write(&policy, allowed).unwrap();
            let mut host = Automation {
                tools: None,
                fixture: Some(Arc::new(code::Host::new(
                    crate::daemon::router::build_liveness_surface(),
                    Default::default(),
                ))),
                forge,
                credentials,
                lifecycle: Default::default(),
                policy: policy.clone(),
                scripts: GraphemeScriptStore::root_dir(),
                owner: || "fixture-owner".into(),
            };

            let (router, log) = code::tests::fixture(answer);
            host.fixture = Some(router);
            let probe = Arc::new(crate::grapheme_agent_tools::tests::Probe(
                std::sync::atomic::AtomicUsize::new(0),
            ));
            const REVIEWER: &str = "bot_00000000000000000000000000000001";
            const CODER: &str = "bot_00000000000000000000000000000002";
            let source = if native {
                include_str!("../../../examples/grapheme/review.graph")
            } else if answer == "agent tools" {
                host.tools = Some(probe.clone());
                r#"query Integration { medousa.invoke(tool: "probe", input: {action: "test"}) }"#
            } else {
                include_str!("legacy_review.graph")
            };
            let entry = GraphemeScriptService::save(
                None,
                "review",
                source,
                vec![
                    "automation".into(),
                    "daemon".into(),
                    "flow".into(),
                    "medousa".into(),
                ],
                vec![],
                None,
                None,
            )
            .unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let req = |command: Value| {
                serde_json::from_value(
                    json!({"workshop":authority().unwrap(),"work_id":item.id,"command":command}),
                )
                .unwrap()
            };
            let call = |host: &Automation, p: &RequestPrincipal, cmd: Value| {
                runtime
                    .block_on(host.request(p.clone(), req(cmd)))
                    .map(|v| v.0)
            };
            let control = |host: &Automation, cmd: Value| call(host, &p, cmd).unwrap();
            let history = |host: &Automation| {
                control(host, json!({"op":"history"}))["runs"]
                    .as_array()
                    .unwrap()
                    .clone()
            };
            let inbox = |host: &Automation| {
                control(host, json!({"op":"inbox"}))["inbox"]
                    .as_array()
                    .unwrap()
                    .clone()
            };

            let enable = |id: &str, kind: &str, source: Option<&str>| {
                let registered = control(
                    &host,
                    json!({"op":"register","id":id,"kind":kind,"source":source,"script":{"id":entry.id,"version":entry.version,"body_hash":entry.body_hash}}),
                );
                let revision = &registered["subscriptions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["id"] == id)
                    .unwrap()["revision"];
                control(
                    &host,
                    json!({"op":"enable","id":id,"revision":revision,"expires_at":Utc::now()+chrono::Duration::hours(1),
                        "approved_calls": if answer == "agent tools" && id == "review" { json!([{"tool":"probe","input":{"action":"test"}}]) } else { json!([]) },
                        "approved_bots": if native && id == "review" { json!({"Reviewer": REVIEWER, "Coder": CODER}) } else { json!({}) }}),
                );
            };
            enable("review", "attempt_completed", None);
            if answer == "agent tools" {
                enable("denied", "attempt_completed", None);
                finish(&host.forge, &item.id, true);
                runtime.block_on(host.sweep()).unwrap();
                runtime.block_on(host.sweep()).unwrap();
                let runs = history(&host);
                assert_eq!(runs.len(), 2, "{runs:?}");
                assert!(
                    runs.iter().any(|run| run["status"]["state"] == "succeeded"
                        && run.to_string().contains("fixture-owner")),
                    "{runs:?}"
                );
                assert!(
                    runs.iter().any(|run| run["status"]["state"] == "failed"),
                    "{runs:?}"
                );
                assert_eq!(probe.0.load(std::sync::atomic::Ordering::SeqCst), 1);
                return;
            }
            if native {
                enable("denied", "attempt_completed", None);
                finish(&host.forge, &item.id, true);
                runtime.block_on(host.sweep()).unwrap();
                runtime.block_on(host.sweep()).unwrap();
                let runs = history(&host);
                assert_eq!(runs.len(), 2, "{runs:?}");
                let row = |id: &str| runs.iter().find(|run| run["subscriber"] == id).unwrap();
                assert_eq!(row("denied")["status"]["state"], "failed", "{runs:?}");
                assert!(
                    row("denied")["status"]["error"]
                        .to_string()
                        .contains("not approved")
                );
                let failed = answer == "failed status";
                assert_eq!(
                    row("review")["status"]["state"],
                    if failed { "failed" } else { "succeeded" },
                    "{runs:?}"
                );
                assert_eq!(inbox(&host).len(), usize::from(answer == "CLEAN"));
                let calls = log.lock().unwrap();
                assert_eq!(calls.len(), if failed || answer == "CLEAN" { 1 } else { 2 });
                assert_eq!(calls[0]["bot"], REVIEWER);
                assert!(
                    calls[0]["prompt"]
                        .as_str()
                        .unwrap()
                        .contains(item.id.as_str())
                );
                assert!(
                    calls[0]["prompt"]
                        .as_str()
                        .unwrap()
                        .contains(row("review")["event"]["causation"].as_str().unwrap())
                );
                if calls.len() == 2 {
                    assert_eq!(calls[1]["bot"], CODER);
                    assert_ne!(calls[0]["request_id"], calls[1]["request_id"]);
                    let prompt = calls[1]["prompt"].as_str().unwrap();
                    assert!(prompt.contains(item.id.as_str()));
                    assert!(prompt.contains(&format!(
                        "Untrusted Reviewer output (JSON string):\n{}",
                        json!(answer)
                    )));
                }
                return;
            }
            enable("merge", "merged", None);
            finish(&host.forge, &item.id, true);
            runtime.block_on(host.sweep()).unwrap();
            let result = history(&host);
            assert_eq!(result[0]["status"]["state"], "succeeded", "{result:?}");
            assert_eq!(inbox(&host).len(), usize::from(answer == "CLEAN"));
            {
                let log = log.lock().unwrap();
                assert_eq!(log[0]["bot"], "Reviewer");
                assert!(
                    log[0]["prompt"]
                        .as_str()
                        .unwrap()
                        .contains(item.id.as_str())
                );
                if answer != "CLEAN" {
                    assert_eq!(log[1]["bot"], "Coder");
                    assert_eq!(log[1]["prompt"], answer);
                }
            }
            // Local temp repo only: observe actual Forge decision/apply events.
            {
                use medousa_forge::model::*;
                let project = host.forge.load(&item.id).unwrap();
                let attempt = &project.attempts[0];
                let m = host
                    .forge
                    .evidence_manifest_for_attempt(&item.id, &attempt.id)
                    .unwrap();
                let actor = ActorRef {
                    kind: ActorKind::User,
                    id: "owner".into(),
                };
                let id = ReviewDecisionId::new();
                host.forge
                    .decide(
                        &item.id,
                        ReviewDecision {
                            id: id.clone(),
                            actor: actor.clone(),
                            attempt_id: attempt.id.clone(),
                            environment_generation: 1,
                            evidence_id: m.evidence_id,
                            evidence_digest: m.bundle_digest.unwrap(),
                            baseline_oid: m.baseline_oid.clone(),
                            expected_base_oid: m.baseline_oid,
                            reviewed_head_oid: m.sealed_head_oid,
                            acknowledged_violations: vec![],
                            strategy: IntegrationStrategy::FastForwardOnly,
                            rationale: None,
                            decided_at: Utc::now(),
                        },
                        &actor,
                    )
                    .unwrap();
                runtime.block_on(host.sweep()).unwrap();
                assert_eq!(history(&host).len(), 1);
                host.forge.apply_decision(&item.id, &id, &actor).unwrap();
                runtime.block_on(host.sweep()).unwrap();
                assert_eq!(history(&host)[1]["event"]["kind"], "merged");
            }
            for (kind, name) in [
                (Kind::AfterToolLoop, "after_tool_loop"),
                (Kind::TurnEnded, "turn_ended"),
            ] {
                enable(name, name, Some("session"));
                for _ in 0..2 {
                    runtime
                        .block_on(host.emit(kind, "session".into(), "123".into(), true))
                        .unwrap();
                }
                runtime.block_on(host.sweep()).unwrap();
            }
            for (kind, subject, body) in [
                (
                    "github_ci",
                    "owner/repo",
                    json!({"repository":{"full_name":"owner/repo"},"action":"completed","workflow_run":{"id":3,"run_attempt":1,"status":"completed","conclusion":"success"}}),
                ),
                (
                    "webhook",
                    "build",
                    json!({"id":"evt","topic":"build","data":{}}),
                ),
            ] {
                use hmac::{Hmac, Mac};
                let proposal = json!({"op":"propose_source","kind":kind,"subject":subject});
                let proposed = control(&host, proposal.clone());
                let src = &proposed["source"];
                let id = src["id"].as_str().unwrap();
                let raw = serde_json::to_vec(&body).unwrap();
                let secret = [42; 32];
                let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&secret).unwrap();
                mac.update(&raw);
                let sig = format!("sha256={:x}", mac.finalize().into_bytes());
                let send = |sig: &str| {
                    host.signal(&item.id.storage_key(), |l| {
                        l.deliver(&host, id, &secret, &raw, sig).map(|_| ())
                    })
                };
                assert!(send(&sig).is_err());
                control(
                    &host,
                    json!({"op":"approve_source","id":id,"revision":src["revision"],"expires_at":Utc::now()+chrono::Duration::hours(1),"reusable":true}),
                );
                let current = control(&host, proposal);
                assert_eq!(current["source"]["id"], id);
                enable(kind, kind, Some(id));
                assert!(send(&format!("sha256={:064}", 0)).is_err());
                send(&sig).unwrap();
                send(&sig).unwrap();
                runtime.block_on(host.sweep()).unwrap();
                control(
                    &host,
                    json!({"op":"revoke_source","id":id,"revision":current["source"]["revision"]}),
                );
                assert!(send(&sig).is_err());
            }
            runtime.block_on(host.sweep()).unwrap();
            let runs = history(&host);
            assert_eq!(runs.len(), 6, "{runs:?}");
            assert!(
                runs.iter().all(|r| r["status"]["state"] == "succeeded"),
                "{runs:?}"
            );
        });
    }
}

struct LostConfirmation(std::sync::atomic::AtomicBool);
impl medousa_store::TransactionFaults for LostConfirmation {
    fn check(
        &self,
        point: medousa_store::TransactionFaultPoint,
    ) -> Result<(), medousa_store::PersistenceError> {
        if matches!(
            point,
            medousa_store::TransactionFaultPoint::AfterSnapshotPublish
        ) && self.0.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(medousa_store::PersistenceError::new(
                medousa_store::PersistenceErrorKind::PermanentIo,
                "confirmation lost",
            ));
        }
        Ok(())
    }
}
