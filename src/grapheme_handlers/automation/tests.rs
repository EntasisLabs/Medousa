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
        let worker = runtime.block_on(async { host.spawn() });
        finish(&host.forge, &item.id, true);
        for _ in 0..100 {
            if !history(&host).is_empty() {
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
            Arc::new(LostConfirmation),
        );
        let error = host
            .transact(&item.id.storage_key(), None, &lost)
            .unwrap_err();
        assert!(error.to_string().contains("confirmation lost"), "{error}");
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
        control(&host, replay("policy"));
        fs::write(&policy, "[grapheme]\nallowed_modules=[\"core\"]").unwrap();
        assert!(call(&host, &p, replay("blocked")).is_err());
        runtime.block_on(host.sweep()).unwrap();
        assert_eq!(history(&host)[2]["status"]["state"], "failed");
        fs::write(&policy, allowed).unwrap();
        control(
            &host,
            json!({"op":"replay","id":"review","revision":3,"event_id":completed,"request_id":"cancel"}),
        );
        control(&host, json!({"op":"disable","id":"review","revision":3}));
        control(&host, json!({"op":"remove","id":"review","revision":6}));
        assert_eq!(history(&host)[3]["status"]["error"], "subscription revoked");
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
        assert_eq!(runs["runs"][4]["status"]["state"], "failed");
        assert_eq!(runs["runs"][5]["status"]["error"], "credential revoked");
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

struct LostConfirmation;
impl medousa_store::TransactionFaults for LostConfirmation {
    fn check(
        &self,
        point: medousa_store::TransactionFaultPoint,
    ) -> Result<(), medousa_store::PersistenceError> {
        if matches!(
            point,
            medousa_store::TransactionFaultPoint::AfterSnapshotPublish
        ) {
            return Err(medousa_store::PersistenceError::new(
                medousa_store::PersistenceErrorKind::PermanentIo,
                "confirmation lost",
            ));
        }
        Ok(())
    }
}
