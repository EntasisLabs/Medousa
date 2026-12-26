use super::*;
use crate::automation::{Dispatch, Fact, Predicate, Projector, Status, script_source};
use medousa_store::{
    FileTransaction, PersistenceError, PersistenceErrorKind, TransactionFaultPoint as Point,
    TransactionFaults,
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn open(fx: &Fixture, id: &WorkId, fault: Option<Fail>) -> Projector {
    let mut forge = Forge::open(&fx.forge_root).unwrap();
    if let Some(fault) = fault {
        let tx =
            FileTransaction::with_faults(forge.store.store_root_arc().clone(), Arc::new(fault));
        forge.store.set_transaction(tx);
    }
    forge.attach_execution(Arc::new(ForgeExecutionService::new()));
    Projector::new(Arc::new(forge), "shop".into(), id.clone()).unwrap()
}
struct Fail(Point, AtomicUsize);
impl TransactionFaults for Fail {
    fn check(&self, p: Point) -> std::result::Result<(), PersistenceError> {
        if p == self.0 && self.1.fetch_sub(1, Ordering::SeqCst) == 1 {
            return Err(PersistenceError::new(
                PersistenceErrorKind::RetryableIo,
                "interrupted",
            ));
        }
        Ok(())
    }
}
fn saved(fx: &Fixture, id: &WorkId) -> Vec<Dispatch> {
    let file = fx
        .forge_root
        .join(format!("automation/{}.json", id.storage_key()));
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    serde_json::from_value(json["dispatches"].take()).unwrap()
}
fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn fast_forward_recovers_each_subscriber_and_replays_once() {
    let fx = fixture();
    let forge = Forge::open(&fx.forge_root).unwrap();
    let (item, _, head, manifest) = to_awaiting_review(&fx, &forge);
    let id = &item.id;
    let rt = rt();
    let p = open(&fx, id, None);
    rt.block_on(async {
        for name in ["one", "two"] {
            assert_eq!(p.stage(name.into(), 0, Predicate::Merged).await.unwrap(), 1);
        }
        assert!(p.stage("one".into(), 0, Predicate::Merged).await.is_err());
        assert_eq!(
            p.stage("two".into(), 1, Predicate::Merged).await.unwrap(),
            2
        );
        p.stage(
            "export".into(),
            0,
            Predicate::Accepted {
                disposition: Some(AcceptedDisposition::PatchExported),
            },
        )
        .await
        .unwrap();
    });
    let d = decision_for(
        &item,
        &head,
        &manifest,
        IntegrationStrategy::FastForwardOnly,
        &fx,
    );
    let decision = d.id.clone();
    forge.decide(id, d, &actor()).unwrap();
    assert!(rt.block_on(p.reconcile()).unwrap().is_empty());
    drop(p);
    forge.apply_decision(id, &decision, &actor()).unwrap();
    drop(forge); // no wake after journal commit
    for (point, pending) in [
        (Point::BeforeSnapshotPublish, 0),
        (Point::AfterSnapshotPublish, 2),
        (Point::AfterSnapshotPublish, 1),
    ] {
        let p = open(&fx, id, Some(Fail(point, AtomicUsize::new(1))));
        assert!(rt.block_on(p.reconcile()).is_err());
        drop(p);
        let rows = saved(&fx, id);
        assert_eq!(
            rows.iter().filter(|d| d.status == Status::Pending).count(),
            pending
        );
        if pending == 0 {
            assert!(rows.is_empty());
        }
        if pending == 1 {
            assert_eq!(rows[0].status, Status::DeniedNoGrant);
        }
    }
    let p = open(&fx, id, None);
    let mut startup = Forge::open(&fx.forge_root).unwrap();
    startup.attach_execution(Arc::new(ForgeExecutionService::new()));
    let startup = Arc::new(startup);
    assert!(
        rt.block_on(crate::automation::recover_workshop(
            startup.clone(),
            "other".into()
        ))
        .is_err()
    );
    assert_eq!(
        rt.block_on(crate::automation::recover_workshop(startup, "shop".into()))
            .unwrap(),
        1
    );
    assert!(
        saved(&fx, id)
            .iter()
            .all(|row| row.status == Status::DeniedNoGrant)
    );
    let other = open(&fx, id, None);
    let (a, b) = rt.block_on(async { tokio::join!(p.reconcile(), other.reconcile()) });
    let rows = a.unwrap();
    assert_eq!(rows, b.unwrap());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].subscription, "one");
    assert_eq!(rows[1].subscription, "two");
    assert_eq!((rows[0].revision, rows[1].revision), (1, 2));
    assert_eq!(rows[0].event, rows[1].event);
    assert_eq!(
        rows[0].event.fact,
        Fact::Merged {
            old_oid: fx.baseline.clone(),
            new_oid: head
        }
    );
    assert!(rows.iter().all(|r| r.status == Status::DeniedNoGrant));
    rt.block_on(p.stage("one".into(), 1, Predicate::Merged))
        .unwrap();
    drop((p, other));
    assert_eq!(rows, rt.block_on(open(&fx, id, None).reconcile()).unwrap());
    assert_eq!(saved(&fx, id), rows);
}

#[test]
fn actual_dispositions_and_approval_are_not_merge_proof() {
    let rt = rt();
    for (strategy, disposition) in [
        (
            IntegrationStrategy::ExportPatch,
            AcceptedDisposition::PatchExported,
        ),
        (
            IntegrationStrategy::KeepCheckout,
            AcceptedDisposition::CheckoutRetained,
        ),
        (
            IntegrationStrategy::PreserveBranch,
            AcceptedDisposition::BranchPreserved,
        ),
    ] {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, manifest) = if strategy == IntegrationStrategy::KeepCheckout {
            let item = forge
                .register_with_workspace_mode(
                    "Keep",
                    "review",
                    &fx.repo,
                    "main",
                    "user-1",
                    WorkspaceMode::AttachedCheckout,
                    &actor(),
                )
                .unwrap();
            forge.provision(&item.id, &actor()).unwrap();
            let (_, lease) = forge
                .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
                .unwrap();
            fs::write(fx.repo.join("coder.txt"), "edit").unwrap();
            let item = forge
                .complete_attempt(&lease, &SealOptions::default(), &actor())
                .unwrap();
            let manifest = forge
                .evidence_manifest_for_attempt(&item.id, &lease.attempt_id)
                .unwrap();
            (item, manifest)
        } else {
            let (item, _, _, manifest) = to_awaiting_review(&fx, &forge);
            (item, manifest)
        };
        let p = open(&fx, &item.id, None);
        rt.block_on(p.stage("m".into(), 0, Predicate::Merged))
            .unwrap();
        rt.block_on(p.stage("a".into(), 0, Predicate::Accepted { disposition: None }))
            .unwrap();
        let d = decision_for(&item, &manifest.sealed_head_oid, &manifest, strategy, &fx);
        let id = d.id.clone();
        forge.decide(&item.id, d, &actor()).unwrap();
        assert!(rt.block_on(p.reconcile()).unwrap().is_empty());
        assert!(
            script_source(&forge, "shop", &item.id, "user-1")
                .unwrap()
                .facts
                .is_empty()
        );
        STOP_INTEGRATION.set("disposition");
        assert!(forge.apply_decision(&item.id, &id, &actor()).is_err());
        drop(forge);
        let boot = Forge::open(&fx.forge_root).unwrap();
        let report = boot.reconcile_on_boot(&Boot).unwrap();
        assert!(report.item_errors.is_empty(), "{report:?}");
        let rows = rt.block_on(p.reconcile()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].event.fact, Fact::Accepted { disposition });
        let source = script_source(&boot, "shop", &item.id, "user-1").unwrap();
        assert_eq!(source.facts.len(), 1);
        assert_eq!(source.facts[0].1, rows[0].event);
    }
}

#[test]
fn script_source_validates_owner_and_workshop() {
    let fx = fixture();
    let forge = Forge::open(&fx.forge_root).unwrap();
    let (item, _, _, _) = to_awaiting_review(&fx, &forge);
    assert!(script_source(&forge, "", &item.id, "user-1").is_err());
    assert!(script_source(&forge, "shop", &item.id, "other-owner").is_err());
    assert!(
        script_source(&forge, "shop", &item.id, "user-1")
            .unwrap()
            .facts
            .is_empty()
    );
}

#[test]
fn isolation_and_corrupt_state_fail_closed() {
    let fx = fixture();
    let mut forge = Forge::open(&fx.forge_root).unwrap();
    let (item, _, _, _) = to_awaiting_review(&fx, &forge);
    forge.attach_execution(Arc::new(ForgeExecutionService::new()));
    let forge = Arc::new(forge);
    let rt = rt();
    let p = open(&fx, &item.id, None);
    rt.block_on(p.stage("one".into(), 0, Predicate::Merged))
        .unwrap();
    let wrong = Projector::new(forge.clone(), "other".into(), item.id.clone()).unwrap();
    assert!(rt.block_on(wrong.reconcile()).is_err());
    assert!(wrong.script_source("user-1").is_err());
    assert!(
        rt.block_on(wrong.stage("one".into(), 0, Predicate::Merged))
            .is_err()
    );
    assert!(Projector::new(forge.clone(), "".into(), item.id.clone()).is_err());
    assert!(
        rt.block_on(p.stage("../bad".into(), 0, Predicate::Merged))
            .is_err()
    );
    let second = forge
        .register(
            "another",
            "test scope",
            &fx.repo,
            "main",
            "user-1",
            &actor(),
        )
        .unwrap();
    let another = Projector::new(forge.clone(), "shop".into(), second.id.clone()).unwrap();
    assert!(rt.block_on(another.reconcile()).unwrap().is_empty());
    let file = fx
        .forge_root
        .join(format!("automation/{}.json", item.id.storage_key()));
    let second_file = fx
        .forge_root
        .join(format!("automation/{}.json", second.id.storage_key()));
    fs::copy(&file, &second_file).unwrap();
    assert!(rt.block_on(another.reconcile()).is_err());
    fs::remove_file(second_file).unwrap();
    rt.block_on(another.stage("one".into(), 0, Predicate::Merged))
        .unwrap();
    fs::write(&file, b"{").unwrap();
    assert!(rt.block_on(p.reconcile()).is_err());
    assert_eq!(fs::read(file).unwrap(), b"{");
}

struct Boot;
impl crate::reconcile::LivenessProbe for Boot {
    fn current_instance_id(&self) -> &str {
        "restart"
    }
    fn is_process_alive(&self, _: u32, _: Option<&str>) -> bool {
        false
    }
}

#[test]
fn witnessed_crash_recovers_only_the_authorized_transition() {
    for (point, movement, merged) in [
        ("before", "none", false),
        ("before", "equal", false),
        ("after", "none", true),
        ("journal", "none", true),
        ("disposition", "none", true),
        ("commit", "none", true),
        ("after", "rewind", false),
        ("disposition", "rewind", false),
        ("after", "invalidate", false),
    ] {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _, head, manifest) = to_awaiting_review(&fx, &forge);
        let id = &item.id;
        let rt = rt();
        let p = open(&fx, id, None);
        for name in ["one", "two"] {
            rt.block_on(p.stage(name.into(), 0, Predicate::Merged))
                .unwrap();
        }
        let d = decision_for(
            &item,
            &head,
            &manifest,
            IntegrationStrategy::FastForwardOnly,
            &fx,
        );
        forge.decide(id, d.clone(), &actor()).unwrap();
        STOP_INTEGRATION.set(point);
        let err = forge.apply_decision(id, &d.id, &actor()).unwrap_err();
        assert!(err.to_string().contains("integration interrupted"), "{err}");
        assert_eq!(
            rt.block_on(p.reconcile()).unwrap().len(),
            if point == "commit" { 2 } else { 0 }
        );
        match movement {
            "equal" => fx
                .git
                .update_ref_cas(&fx.repo, "refs/heads/main", &head, &fx.baseline)
                .unwrap(),
            "rewind" => fx
                .git
                .update_ref_cas(&fx.repo, "refs/heads/main", &fx.baseline, &head)
                .unwrap(),
            "invalidate" => {
                forge
                    .store()
                    .append(
                        id,
                        &actor(),
                        EventPayload::DecisionInvalidated {
                            decision_id: d.id,
                            reason: "revoked".into(),
                        },
                    )
                    .unwrap();
            }
            _ => (),
        }
        drop(forge);
        drop(p);
        let tip = fx.git.head_oid(&fx.repo).unwrap();
        fs::write(fx.repo.join("feature.txt"), "owner edit").unwrap();
        let mut previous = None;
        for _ in 0..3 {
            let boot = Forge::open(&fx.forge_root).unwrap();
            let report = boot.reconcile_on_boot(&Boot).unwrap();
            assert!(report.item_errors.is_empty(), "{report:?}");
            assert_eq!(
                boot.load(id).unwrap().state,
                if merged {
                    WorkState::Accepted
                } else {
                    WorkState::AwaitingReview
                }
            );
            assert_eq!(
                boot.load(id).unwrap().disposition,
                merged.then_some(AcceptedDisposition::BaseFastForwarded)
            );
            if merged {
                let events = boot.store().replay(id).unwrap();
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| matches!(e.payload, EventPayload::DispositionApplied { .. }))
                        .count(),
                    1
                );
            }
            assert_eq!(fx.git.head_oid(&fx.repo).unwrap(), tip);
            assert_eq!(
                fs::read_to_string(fx.repo.join("feature.txt")).unwrap(),
                "owner edit"
            );
            let rows = rt.block_on(open(&fx, id, None).reconcile()).unwrap();
            let facts = script_source(&boot, "shop", id, "user-1").unwrap().facts;
            let merged_facts: Vec<_> = facts
                .iter()
                .filter(|(_, e)| matches!(e.fact, Fact::Merged { .. }))
                .collect();
            assert_eq!(merged_facts.len(), usize::from(merged));
            assert_eq!(rows.len(), if merged { 2 } else { 0 });
            if merged {
                assert_eq!(merged_facts[0].1, rows[0].event);
                assert_ne!(rows[0].subscription, rows[1].subscription);
                assert_eq!(rows[0].event, rows[1].event);
                assert_eq!(
                    rows[0].event.fact,
                    Fact::Merged {
                        old_oid: fx.baseline.clone(),
                        new_oid: head.clone()
                    }
                );
            }
            if let Some(last) = previous.replace((facts.clone(), rows.clone())) {
                assert_eq!(last, (facts, rows));
            }
        }
    }
}
