use super::*;
use stasis::domain::runtime::{
    execution::{CommitResult, JobExecutionOutcome},
    job::JobState,
};
use std::{sync::Arc, time::Duration};
use tempfile::TempDir;

async fn open(dir: &TempDir, event: &Envelope) -> InertAdmission {
    let endpoint = format!("surrealkv://{}", dir.path().join("test-db").display());
    // Final client drop closes embedded storage asynchronously.
    for attempt in 0..=60 {
        match surrealdb::engine::any::connect(endpoint.clone()).await {
            Ok(db) => {
                db.use_ns("test").use_db("disposable").await.unwrap();
                return InertAdmission::open(db, "shop".into(), event.work_id.clone())
                    .await
                    .unwrap();
            }
            Err(e) if attempt == 60 => panic!("could not reopen: {e}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    unreachable!()
}
fn merged() -> Envelope {
    serde_json::from_str::<Vec<Envelope>>(include_str!(
        "../../../architecture/event-automation/forge-v1.json"
    ))
    .unwrap()
    .pop()
    .unwrap()
}
async fn counts(a: &InertAdmission, n: usize) {
    let mut rows = a
        .jobs
        .db()
        .query(
            "SELECT VALUE binding FROM medousa_inert_receipt_v1;
        SELECT VALUE job_id FROM medousa_inert_job_v1",
        )
        .await
        .unwrap()
        .check()
        .unwrap();
    for i in 0..2 {
        assert_eq!(rows.take::<Vec<String>>(i).unwrap().len(), n);
    }
}
#[tokio::test]
async fn receipt_then_lost_ack_then_completed_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let e = merged();
    let a = open(&dir, &e).await;
    let job = a.reserve(&e, "a", 1).await.unwrap();
    assert_eq!(
        job.id,
        "automation-v1-89c852f2645ce770e622f56cf7712b9964d9470a82eedbb2878e5357b105775a"
    );
    assert_eq!(
        job.payload_ref,
        format!(
            "{}:sha256:fc61770850bf7168ca1234670b860cba20d01983acb76f7176ddea6d531967ea",
            job.id
        )
    );
    drop(a);
    let a = open(&dir, &e).await;
    assert!(a.jobs.get(&job.id).await.unwrap().is_none());
    let mut changed = e.clone();
    changed.at += chrono::Duration::seconds(1);
    assert!(matches!(
        a.admit_or_get(&changed, "a", 1).await,
        Err(Error::Conflict)
    ));
    assert!(a.jobs.get(&job.id).await.unwrap().is_none());
    assert_eq!(a.admit_or_get(&e, "a", 1).await.unwrap().id, job.id);
    drop(a);
    let a = open(&dir, &e).await;
    // Simulate a second subscriber dying immediately after the real CREATE.
    let other = a.reserve(&e, "b", 1).await.unwrap();
    a.jobs.insert(other.clone()).await.unwrap();
    drop(a);
    let a = open(&dir, &e).await;
    let actual = a.admit_or_get(&e, "b", 1).await.unwrap();
    assert_eq!(other.id, actual.id);
    assert_ne!(job.id, actual.id);
    assert!(actual.incarnation > 0);
    // Only the fixture simulates a terminal transition. Both jobs are due;
    // lease the other one too if it sorts first. No handler is registered.
    let worker = Default::default();
    let lease = || {
        a.jobs
            .lease_due(KIND, "fixture", chrono::Utc::now(), 60, &worker)
    };
    let mut snapshot = lease().await.unwrap().unwrap();
    if snapshot.id == job.id {
        snapshot = lease().await.unwrap().unwrap();
    }
    assert_eq!(snapshot.id, other.id);
    let result = a
        .jobs
        .commit_execution(
            &snapshot,
            JobExecutionOutcome::Success {
                output_provenance: None,
                execution_id: None,
                diagnostics: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(result, CommitResult::Committed);
    let completed = a.jobs.get(&other.id).await.unwrap().unwrap();
    assert_eq!(completed.state, JobState::Succeeded);
    assert!(completed.finished_at.is_some());
    drop(a);
    let a = open(&dir, &e).await;
    // A racing caller may already have observed absence before completion.
    assert!(a.jobs.insert(other).await.is_err());
    let replay = a.admit_or_get(&e, "b", 1).await.unwrap();
    assert_eq!(
        serde_json::to_value(replay).unwrap(),
        serde_json::to_value(completed).unwrap()
    );
    assert!(matches!(
        a.admit_or_get(&changed, "b", 1).await,
        Err(Error::Conflict)
    ));
    changed = e.clone();
    changed.workshop = "other".into();
    assert!(matches!(
        a.admit_or_get(&changed, "a", 1).await,
        Err(Error::Scope)
    ));
    changed = e.clone();
    changed.work_id = WorkId::new();
    assert!(matches!(
        a.admit_or_get(&changed, "a", 1).await,
        Err(Error::Scope)
    ));
    // Inject corruption directly: Stasis 0.16 rejects terminal save().
    a.jobs
        .db()
        .query("UPDATE type::record('medousa_inert_job_v1',$key) SET payload_ref = 'collision'")
        .bind(("key", actual.id))
        .await
        .unwrap()
        .check()
        .unwrap();
    assert!(matches!(
        a.admit_or_get(&e, "b", 1).await,
        Err(Error::Conflict)
    ));
    assert_eq!(a.admit_or_get(&e, "a", 1).await.unwrap().id, job.id);
    counts(&a, 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_first_admissions_converge() {
    let dir = tempfile::tempdir().unwrap();
    let e = merged();
    let a = open(&dir, &e).await;
    let gate = Arc::new(tokio::sync::Barrier::new(12));
    let mut calls = Vec::new();
    for _ in 0..12 {
        let (gate, a, e) = (gate.clone(), a.clone(), e.clone());
        calls.push(tokio::spawn(async move {
            gate.wait().await;
            a.admit_or_get(&e, "one", 1).await.unwrap().id
        }));
    }
    let mut ids = std::collections::HashSet::new();
    for task in calls {
        ids.insert(task.await.unwrap());
    }
    assert_eq!(ids.len(), 1);
    drop(a);
    let a = open(&dir, &e).await;
    counts(&a, 1).await;
    assert!(ids.contains(&a.admit_or_get(&e, "one", 1).await.unwrap().id));
    assert!(!ids.contains(&a.admit_or_get(&e, "one", 2).await.unwrap().id));
    counts(&a, 2).await;
}

use medousa_forge::{
    automation::{Predicate, Projector, Status},
    events::{EventPayload, SideEffect},
    execution::ForgeExecutionService,
    forge::{Forge, SealOptions},
    model::{ExecutorDescriptor, IntegrationStrategy, ReviewDecision, ReviewDecisionId},
    reconcile::LivenessProbe,
};
use std::{fs, process::Command};
struct Restart;
impl LivenessProbe for Restart {
    fn current_instance_id(&self) -> &str {
        "restart"
    }
    fn is_process_alive(&self, _: u32, _: Option<&str>) -> bool {
        false
    }
}

#[test]
fn recovered_forge_projection_drives_independent_inert_admissions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("forge");
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ],
    ] {
        let output = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CONFIG_GLOBAL", dir.path().join("empty-config"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let open_forge = || {
        let mut f = Forge::open(&root).unwrap();
        f.attach_execution(Arc::new(ForgeExecutionService::new()));
        Arc::new(f)
    };
    let f = open_forge();
    let actor = Forge::system_actor();
    let id = f
        .register("fixture", "test", &repo, "main", "owner", &actor)
        .unwrap()
        .id;
    let projector = Projector::new(f.clone(), "shop".into(), id.clone()).unwrap();
    for name in ["a", "b"] {
        rt.block_on(projector.stage(name.into(), 0, Predicate::Merged))
            .unwrap();
    }
    drop(projector);
    f.provision(&id, &actor).unwrap();
    let (item, lease) = f
        .begin_attempt(
            &id,
            ExecutorDescriptor {
                kind: "script".into(),
                detail: serde_json::json!({}),
            },
            None,
            &actor,
        )
        .unwrap();
    let env = item.environment.unwrap();
    fs::write(env.worktree.join("file.txt"), "fixture").unwrap();
    let item = f
        .complete_attempt(&lease, &SealOptions::default(), &actor)
        .unwrap();
    let m = f
        .evidence_manifest_for_attempt(&id, &item.attempts[0].id)
        .unwrap();
    let decision = ReviewDecisionId::new();
    f.decide(
        &id,
        ReviewDecision {
            id: decision.clone(),
            actor: actor.clone(),
            attempt_id: m.attempt_id,
            environment_generation: env.generation,
            evidence_id: m.evidence_id,
            evidence_digest: m.bundle_digest.unwrap(),
            baseline_oid: m.baseline_oid,
            reviewed_head_oid: m.sealed_head_oid,
            expected_base_oid: m.current_base_oid,
            acknowledged_violations: vec![],
            strategy: IntegrationStrategy::FastForwardOnly,
            rationale: None,
            decided_at: chrono::Utc::now(),
        },
        &actor,
    )
    .unwrap();
    f.apply_decision(&id, &decision, &actor).unwrap();
    // Reconstruct the disposable pre-advance journal prefix, retaining the
    // actual CAS + witness. Forge unit tests also stop at the live write site.
    let log = f.store().events_path(&id);
    let events = f.store().replay(&id).unwrap();
    let cut = events
        .iter()
        .position(|e| {
            matches!(
                e.payload,
                EventPayload::OperationSideEffect {
                    effect: SideEffect::BaseRefAdvanced { .. },
                    ..
                }
            )
        })
        .unwrap();
    drop(f);
    let prefix = fs::read_to_string(&log)
        .unwrap()
        .lines()
        .take(cut)
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(log, format!("{prefix}\n")).unwrap();
    let mut ids = std::collections::HashSet::new();
    for pass in 0..3 {
        let f = open_forge();
        let report = f.reconcile_on_boot(&Restart).unwrap();
        assert!(report.item_errors.is_empty(), "{report:?}");
        let p = Projector::new(f, "shop".into(), id.clone()).unwrap();
        rt.block_on(async {
            let rows = p.reconcile().await.unwrap();
            assert_eq!(rows.len(), 2);
            let a = open(&dir, &rows[0].event).await;
            for (i, row) in rows.iter().enumerate() {
                // Mirror identity only; never promote the denied ledger row.
                assert_eq!(row.status, Status::DeniedNoGrant);
                if pass == 0 && i == 1 {
                    a.reserve(&row.event, &row.subscription, row.revision)
                        .await
                        .unwrap();
                    break;
                }
                ids.insert(
                    a.admit_or_get(&row.event, &row.subscription, row.revision)
                        .await
                        .unwrap()
                        .id,
                );
            }
            if pass > 0 {
                counts(&a, 2).await;
                assert_eq!(ids.len(), 2);
            }
        });
    }
}
