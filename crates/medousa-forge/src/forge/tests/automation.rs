use super::*;
use crate::automation::{Fact, script_source};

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
fn actual_dispositions_and_approval_are_not_merge_proof() {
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
        let d = decision_for(&item, &manifest.sealed_head_oid, &manifest, strategy, &fx);
        let id = d.id.clone();
        forge.decide(&item.id, d, &actor()).unwrap();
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
        let source = script_source(&boot, "shop", &item.id, "user-1").unwrap();
        assert_eq!(source.facts.len(), 1);
        assert_eq!(source.facts[0].1.fact, Fact::Accepted { disposition });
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
        let pre_boot = script_source(&forge, "shop", id, "user-1").unwrap().facts;
        assert_eq!(
            pre_boot
                .iter()
                .filter(|(_, e)| matches!(e.fact, Fact::Merged { .. }))
                .count(),
            usize::from(point == "commit")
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
            let facts = script_source(&boot, "shop", id, "user-1").unwrap().facts;
            let merged_facts: Vec<_> = facts
                .iter()
                .filter(|(_, e)| matches!(e.fact, Fact::Merged { .. }))
                .cloned()
                .collect();
            assert_eq!(merged_facts.len(), usize::from(merged));
            if merged {
                assert_eq!(
                    merged_facts[0].1.fact,
                    Fact::Merged {
                        old_oid: fx.baseline.clone(),
                        new_oid: head.clone()
                    }
                );
            }
            if let Some(last) = previous.replace(facts.clone()) {
                assert_eq!(last, facts);
            }
        }
    }
}
