//! Boot reconciliation: classify and preserve, roll forward idempotently,
//! never auto-start an executor and never auto-delete anything user-visible.
//!
//! Inputs are the per-item event logs (the operation journal), on-disk
//! reality (worktrees, refs), and a caller-provided [`LivenessProbe`]. Every
//! partial-operation boundary is handled: crash after `operation_started`,
//! crash after each side effect, crash before `operation_committed`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ForgeError;
use crate::error::Result;
use crate::events::{EventPayload, OperationKind, SideEffect, TransitionEvent};
use crate::forge::Forge;
use crate::model::{AttemptId, AttemptState, OperationId, RecoveryDisposition, WorkId, WorkState};

/// Caller-provided liveness knowledge. Forge cannot know whether a provider's
/// subprocesses or sessions outlived a daemon restart — the host answers.
pub trait LivenessProbe {
    /// The booting daemon's instance identity.
    fn current_instance_id(&self) -> &str;
    /// Is this pid alive *and* the same process (start marker guards reuse)?
    fn is_process_alive(&self, pid: u32, process_start_marker: Option<&str>) -> bool;
}

/// What reconciliation found and did. Classification is always reported;
/// automatic action is limited to journaling (roll-forward) and attempt
/// interruption — environments and dirty work are preserved untouched.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReconcileReport {
    /// Items that could not be reconciled. Ownership is incomplete on this
    /// boot, so the orphan scan is skipped if this list is nonempty.
    #[serde(default)]
    pub item_errors: Vec<(WorkId, String)>,
    /// Operations completed (rolled forward) from their journal records.
    pub rolled_forward: Vec<RolledForward>,
    /// Running attempts whose lease belonged to a prior boot: interrupted,
    /// item returned to Ready, work preserved.
    pub interrupted_attempts: Vec<InterruptedAttempt>,
    /// Items whose environment is missing on disk (environment failure, not
    /// executor failure) — marked Failed.
    pub environment_failures: Vec<WorkId>,
    /// Forge worktrees on disk that no live item owns. Reported only — never
    /// auto-deleted.
    pub orphaned_worktrees: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RolledForward {
    pub work_id: WorkId,
    pub operation_id: OperationId,
    pub kind: OperationKind,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterruptedAttempt {
    pub work_id: WorkId,
    pub attempt_id: AttemptId,
    pub reason: String,
}

/// An operation that started but never committed or aborted.
struct OpenOperation {
    operation_id: OperationId,
    kind: OperationKind,
    attempt_id: Option<AttemptId>,
    effects: Vec<SideEffect>,
}

impl Forge {
    /// Reconcile after boot. Idempotent: running it twice is a no-op the
    /// second time.
    pub fn reconcile_on_boot(&self, probe: &dyn LivenessProbe) -> Result<ReconcileReport> {
        let mut report = ReconcileReport::default();
        for work_id in self.store.list_item_ids()? {
            if let Err(err) = self.reconcile_stored_item(&work_id, probe, &mut report) {
                report.item_errors.push((work_id, err.to_string()));
            }
        }
        if report.item_errors.is_empty() {
            report.orphaned_worktrees = self.scan_orphaned_worktrees()?;
        }
        Ok(report)
    }

    fn reconcile_stored_item(
        &self,
        work_id: &WorkId,
        probe: &dyn LivenessProbe,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let _lock = self.store.lock_item(work_id)?;
        let events = self.store.replay(work_id)?;
        if events.is_empty() {
            return Ok(());
        }
        // Clear the snapshot cache so recovery folds the authoritative log.
        match std::fs::remove_file(self.store.snapshot_path(work_id)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        self.reconcile_item(work_id, &events, probe, report)
    }

    fn reconcile_item(
        &self,
        work_id: &WorkId,
        events: &[TransitionEvent],
        probe: &dyn LivenessProbe,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let actor = Forge::system_actor();
        let mut item = crate::forge::fold(events)?;
        if item.state.is_terminal() {
            // Terminal items still may have an open discard operation.
            if let Some(open) = open_operation(events)
                && open.kind == OperationKind::Discard
            {
                self.roll_forward_discard(work_id, &open, &actor, report)?;
            }
            return Ok(());
        }

        // 1. Roll forward any open operation first — it owns the transition.
        if let Some(open) = open_operation(events) {
            match open.kind {
                OperationKind::Provision => {
                    self.roll_forward_provision(work_id, &item, &open, &actor, report)?
                }
                OperationKind::Seal => {
                    self.roll_forward_seal(work_id, &item, &open, &actor, report)?
                }
                OperationKind::Integrate => {
                    self.roll_forward_integrate(work_id, item, &open, &actor, report)?
                }
                OperationKind::Discard => {
                    self.roll_forward_discard(work_id, &open, &actor, report)?
                }
            }
            return Ok(());
        }

        // A state append can be lost on either side of an integration.
        if item.state == WorkState::ApplyingDecision {
            let committed = matches!(
                events.last().map(|e| &e.payload),
                Some(EventPayload::OperationCommitted {
                    resulting_state: WorkState::Accepted,
                    ..
                })
            );
            let state = if committed {
                WorkState::Accepted
            } else {
                WorkState::AwaitingReview
            };
            if !committed {
                item.disposition = None;
            }
            return self.transition(&mut item, state, None, &actor);
        }

        // 2. Executing attempt from a previous boot → interrupt, preserve work.
        if item.state == WorkState::Executing {
            let running: Vec<_> = item
                .active_attempt_ids()
                .into_iter()
                .filter_map(|id| item.attempt(id))
                .filter(|attempt| attempt.state == AttemptState::Running)
                .cloned()
                .collect();
            for attempt in running {
                let lease = attempt.lease.clone();
                let stale = match &lease {
                    Some(l) => {
                        l.owner_instance_id != probe.current_instance_id()
                            || !l
                                .pid
                                .map(|pid| {
                                    probe.is_process_alive(pid, l.process_start_marker.as_deref())
                                })
                                .unwrap_or(false)
                    }
                    None => true,
                };
                if stale {
                    let mut item = self.load(work_id)?;
                    let attempt_id = attempt.id.clone();
                    self.end_attempt(
                        &mut item,
                        &attempt_id,
                        AttemptState::Interrupted,
                        RecoveryDisposition::RestartAllowed,
                        &actor,
                    )?;
                    self.transition_to_attempt_state(
                        &mut item,
                        Some("executor lost across restart; work preserved".into()),
                        &actor,
                    )?;
                    report.interrupted_attempts.push(InterruptedAttempt {
                        work_id: work_id.clone(),
                        attempt_id,
                        reason: "lease owned by a prior boot or dead process".into(),
                    });
                }
            }
        }

        // 3. A missing private environment fails only its addressed attempt;
        //    healthy peers retain custody of their own worktrees.
        let item = self.load(work_id)?;
        let missing_attempts: Vec<_> = item
            .active_attempt_ids()
            .into_iter()
            .filter_map(|id| item.attempt(id))
            .filter(|attempt| {
                attempt.state == AttemptState::Running
                    && attempt
                        .environment
                        .as_ref()
                        .is_some_and(|env| !env.worktree.exists())
            })
            .map(|attempt| attempt.id.clone())
            .collect();
        for attempt_id in missing_attempts {
            let mut item = self.load(work_id)?;
            self.end_attempt(
                &mut item,
                &attempt_id,
                AttemptState::Failed,
                RecoveryDisposition::RestartAllowed,
                &actor,
            )?;
            self.transition_to_attempt_state(
                &mut item,
                Some(format!(
                    "attempt {attempt_id} environment missing; healthy peers preserved"
                )),
                &actor,
            )?;
            report.environment_failures.push(work_id.clone());
        }

        // 4. The staging anchor must exist on disk for non-terminal items past
        //    provisioning. Missing worktree = environment failure.
        let item = self.load(work_id)?;
        let missing_env = item
            .environment
            .as_ref()
            .filter(|env| {
                matches!(item.state, WorkState::Ready | WorkState::Executing)
                    && !env.worktree.exists()
            })
            .map(|env| env.worktree.display().to_string());
        if let Some(missing) = missing_env {
            let mut item = item;
            self.transition(
                &mut item,
                WorkState::Failed,
                Some(format!("environment worktree missing: {missing}")),
                &actor,
            )?;
            report.environment_failures.push(work_id.clone());
        }
        Ok(())
    }

    // ---------------------------------------------------------------
    // Roll-forward handlers
    // ---------------------------------------------------------------

    fn roll_forward_provision(
        &self,
        work_id: &WorkId,
        _item: &crate::model::WorkItem,
        open: &OpenOperation,
        actor: &crate::model::ActorRef,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let added = open.effects.iter().find_map(|e| match e {
            SideEffect::WorktreeAdded {
                path,
                branch,
                baseline_oid,
            } => Some((
                crate::model::EnvironmentKind::GitWorktree,
                path.clone(),
                branch.clone(),
                baseline_oid.clone(),
                None,
                None,
            )),
            SideEffect::CheckoutAttached {
                path,
                branch,
                baseline_oid,
                attached_index_oid,
                snapshot_ref,
            } => Some((
                crate::model::EnvironmentKind::AttachedCheckout,
                path.clone(),
                branch.clone(),
                baseline_oid.clone(),
                Some(attached_index_oid.clone()),
                Some(snapshot_ref.clone()),
            )),
            _ => None,
        });
        let mut item = self.load(work_id)?;
        match added {
            Some((kind, path, branch, baseline_oid, attached_index_oid, snapshot_ref))
                if path.exists() =>
            {
                if let Some(snapshot_ref) = snapshot_ref
                    && self.git.ref_oid(&path, &snapshot_ref)? != baseline_oid
                {
                    return Err(ForgeError::EnvironmentDrift(
                        "attached checkout snapshot ref changed during recovery".into(),
                    ));
                }
                // Governed root exists: complete the provisioning record.
                let target = crate::forge::git_target(&item)?;
                let repo = self.git.repo_identity(&target.repo_path)?;
                let generation = 1;
                let env = crate::model::GovernedEnv {
                    kind,
                    repo,
                    worktree: path,
                    branch,
                    baseline_oid,
                    attached_index_oid,
                    generation,
                    derived_from: None,
                };
                if env.kind == crate::model::EnvironmentKind::AttachedCheckout {
                    self.verify_attached_checkout(&item, &env)?;
                }
                item.environment = Some(env.clone());
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::EnvironmentProvisioned { env: Box::new(env) },
                )?;
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::OperationCommitted {
                        operation_id: open.operation_id.clone(),
                        resulting_state: WorkState::Ready,
                    },
                )?;
                self.transition(&mut item, WorkState::Ready, None, actor)?;
                report.rolled_forward.push(RolledForward {
                    work_id: work_id.clone(),
                    operation_id: open.operation_id.clone(),
                    kind: OperationKind::Provision,
                    outcome: "governed workspace existed; provisioning completed".into(),
                });
            }
            _ => {
                // No governed root on disk: nothing happened for real; back to Draft.
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::OperationAborted {
                        operation_id: open.operation_id.clone(),
                        reason: "crashed before workspace provisioning".into(),
                    },
                )?;
                self.transition(&mut item, WorkState::Draft, None, actor)?;
                report.rolled_forward.push(RolledForward {
                    work_id: work_id.clone(),
                    operation_id: open.operation_id.clone(),
                    kind: OperationKind::Provision,
                    outcome: "no governed workspace; rolled back to draft".into(),
                });
            }
        }
        Ok(())
    }

    fn roll_forward_seal(
        &self,
        work_id: &WorkId,
        _item: &crate::model::WorkItem,
        open: &OpenOperation,
        actor: &crate::model::ActorRef,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let checkpoint = open.effects.iter().find_map(|e| match e {
            SideEffect::CheckpointCommitCreated { oid, .. } => Some(oid.clone()),
            _ => None,
        });
        let mut item = self.load(work_id)?;
        let attempt_id = open
            .attempt_id
            .clone()
            .or_else(|| {
                open.effects.iter().find_map(|effect| match effect {
                    SideEffect::CheckpointCommitCreated { branch, .. } => item
                        .attempts
                        .iter()
                        .find(|attempt| {
                            attempt.environment.as_ref().map(|env| env.branch.as_str())
                                == Some(branch.as_str())
                        })
                        .map(|attempt| attempt.id.clone()),
                    _ => None,
                })
            })
            .or_else(|| {
                item.latest_active_attempt()
                    .map(|attempt| attempt.id.clone())
            })
            .ok_or_else(|| {
                ForgeError::EnvironmentDrift("seal op has no addressed attempt".into())
            })?;
        match checkpoint {
            Some(sealed_head) => {
                // Commit exists: complete evidence + close the attempt.
                let env = item
                    .environment_for_attempt(&attempt_id)
                    .cloned()
                    .ok_or_else(|| ForgeError::EnvironmentDrift("no environment".into()))?;
                let attempt = item
                    .attempt(&attempt_id)
                    .ok_or_else(|| ForgeError::AttemptNotFound(attempt_id.clone()))?
                    .clone();
                // Re-derive evidence deterministically (idempotent: same
                // inputs, same digest, files overwritten).
                let pre_changed = if env.kind == crate::model::EnvironmentKind::AttachedCheckout {
                    self.changed_files_between(&env, &env.baseline_oid, &sealed_head)?
                } else {
                    self.worktree_changed_files(&env)?
                };
                let violations = crate::policy::evaluate_paths(&item.policy, &pre_changed)?;
                let evidence = self.capture_evidence(
                    &item,
                    &env,
                    &attempt,
                    &sealed_head,
                    violations,
                    Vec::new(),
                )?;
                if let Some(att) = item.attempt_mut(&attempt_id) {
                    att.evidence_id = Some(evidence.evidence_id.clone());
                }
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::EvidenceSealed {
                        attempt_id: attempt_id.clone(),
                        evidence_id: evidence.evidence_id,
                        evidence_digest: evidence.bundle_digest.unwrap(),
                    },
                )?;
                self.end_attempt(
                    &mut item,
                    &attempt_id,
                    AttemptState::Completed,
                    RecoveryDisposition::NotResumable,
                    actor,
                )?;
                let resulting_state = item.state_after_attempts();
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::OperationCommitted {
                        operation_id: open.operation_id.clone(),
                        resulting_state,
                    },
                )?;
                self.transition_to_attempt_state(&mut item, None, actor)?;
                report.rolled_forward.push(RolledForward {
                    work_id: work_id.clone(),
                    operation_id: open.operation_id.clone(),
                    kind: OperationKind::Seal,
                    outcome: "checkpoint existed; evidence captured, awaiting review".into(),
                });
            }
            None => {
                // Crash before the checkpoint: abort the seal, then classify
                // the still-Running attempt as interrupted (the executor was
                // sealing when the process died).
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::OperationAborted {
                        operation_id: open.operation_id.clone(),
                        reason: "crashed before checkpoint commit".into(),
                    },
                )?;
                self.end_attempt(
                    &mut item,
                    &attempt_id,
                    AttemptState::Interrupted,
                    RecoveryDisposition::RestartAllowed,
                    actor,
                )?;
                self.transition_to_attempt_state(
                    &mut item,
                    Some("seal interrupted by crash; work preserved".into()),
                    actor,
                )?;
                report.rolled_forward.push(RolledForward {
                    work_id: work_id.clone(),
                    operation_id: open.operation_id.clone(),
                    kind: OperationKind::Seal,
                    outcome: "no checkpoint; seal aborted, attempt interrupted".into(),
                });
            }
        }
        Ok(())
    }

    fn roll_forward_integrate(
        &self,
        work_id: &WorkId,
        mut item: crate::model::WorkItem,
        open: &OpenOperation,
        actor: &crate::model::ActorRef,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        use crate::model::IntegrationStrategy as Strategy;
        let abort = |mut item: crate::model::WorkItem, reason: &str| -> Result<()> {
            self.commit_event(
                work_id,
                actor,
                EventPayload::OperationAborted {
                    operation_id: open.operation_id.clone(),
                    reason: reason.into(),
                },
            )?;
            item.disposition = None;
            self.transition(
                &mut item,
                WorkState::AwaitingReview,
                Some(reason.into()),
                actor,
            )
        };
        // Never guess the decision from the latest approval, or infer preserve
        // from silence. Legacy open operations without a binding need review.
        let Some((SideEffect::IntegrationPrepared { decision_id }, effects)) =
            open.effects.split_first()
        else {
            return abort(item, "integration has no bound approval");
        };
        let mut decisions = item
            .review_decisions
            .iter()
            .filter(|d| &d.id == decision_id);
        let Some(decision) = decisions.next() else {
            return abort(item, "integration approval missing");
        };
        if decisions.next().is_some()
            || item.state != WorkState::ApplyingDecision
            || item.uses_attached_checkout() != (decision.strategy == Strategy::KeepCheckout)
        {
            return abort(item, "ambiguous integration approval or scope");
        }
        if let Err(error) = self.verify_decision(&item, decision) {
            // A transient read failure is not a negative authorization finding.
            return match error {
                ForgeError::DecisionInvalid { .. }
                | ForgeError::EnvironmentDrift(_)
                | ForgeError::EvidenceMismatch { .. }
                | ForgeError::PolicyViolation(_) => abort(item, &error.to_string()),
                other => Err(other),
            };
        }
        let (disposition, outcome) = match (decision.strategy, effects) {
            (Strategy::FastForwardOnly, [] | [SideEffect::BaseRefAdvanced { .. }]) => {
                let target = crate::forge::git_target(&item)?;
                let witness =
                    crate::forge::integration_witness(&item, &open.operation_id, decision)?;
                let new = &decision.reviewed_head_oid;
                let old = &decision.expected_base_oid;
                let ref_name = format!("refs/heads/{}", target.base_ref);
                if old == new
                    || !self.git.confirms_integration(
                        &target.repo_path,
                        &ref_name,
                        &witness,
                        new,
                    )?
                    || !self.git.is_ancestor(&target.repo_path, old, new)?
                {
                    return abort(
                        item,
                        "fast-forward not confirmed; inspect repository before review",
                    );
                }
                let effect = SideEffect::BaseRefAdvanced {
                    ref_name,
                    old_oid: old.clone(),
                    new_oid: new.clone(),
                };
                if effects.is_empty() {
                    self.commit_event(
                        work_id,
                        actor,
                        EventPayload::OperationSideEffect {
                            operation_id: open.operation_id.clone(),
                            effect,
                        },
                    )?;
                } else if effects[0] != effect {
                    return abort(item, "inconsistent recorded ref update");
                }
                (
                    crate::model::AcceptedDisposition::BaseFastForwarded,
                    format!(
                        "witnessed {} at {new}; inspect checkout sync",
                        target.base_ref
                    ),
                )
            }
            (Strategy::ExportPatch, [SideEffect::PatchExported { path, .. }]) if path.exists() => (
                crate::model::AcceptedDisposition::PatchExported,
                format!("patch verified at {}", path.display()),
            ),
            (Strategy::KeepCheckout, []) => (
                crate::model::AcceptedDisposition::CheckoutRetained,
                "reviewed checkout retained".into(),
            ),
            (Strategy::PreserveBranch, []) => (
                crate::model::AcceptedDisposition::BranchPreserved,
                "branch preserved".into(),
            ),
            _ => return abort(item, "missing or inconsistent integration evidence"),
        };

        match item.disposition {
            Some(recorded) if recorded != disposition => {
                return abort(item, "conflicting disposition");
            }
            Some(_) => (),
            None => {
                item.disposition = Some(disposition);
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::DispositionApplied {
                        disposition,
                        detail: Some(outcome.clone()),
                    },
                )?;
            }
        }
        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationCommitted {
                operation_id: open.operation_id.clone(),
                resulting_state: WorkState::Accepted,
            },
        )?;
        self.transition(&mut item, WorkState::Accepted, None, actor)?;
        report.rolled_forward.push(RolledForward {
            work_id: work_id.clone(),
            operation_id: open.operation_id.clone(),
            kind: OperationKind::Integrate,
            outcome,
        });
        Ok(())
    }

    fn roll_forward_discard(
        &self,
        work_id: &WorkId,
        open: &OpenOperation,
        actor: &crate::model::ActorRef,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let mut item = self.load(work_id)?;
        if let Some(env) = item.environment.clone() {
            let target = crate::forge::git_target(&item)?;
            match env.kind {
                crate::model::EnvironmentKind::GitWorktree => {
                    if env.worktree.exists() {
                        self.git.worktree_remove(&target.repo_path, &env.worktree)?;
                    }
                    if self.git.branch_exists(&target.repo_path, &env.branch) {
                        self.git.branch_delete(&target.repo_path, &env.branch)?;
                    }
                }
                crate::model::EnvironmentKind::AttachedCheckout => {
                    if env.worktree.exists() {
                        let _ = self
                            .git
                            .delete_ref(&env.worktree, &Self::attached_snapshot_ref(work_id));
                    }
                }
            }
        }
        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationCommitted {
                operation_id: open.operation_id.clone(),
                resulting_state: WorkState::Discarded,
            },
        )?;
        self.transition(&mut item, WorkState::Discarded, None, actor)?;
        report.rolled_forward.push(RolledForward {
            work_id: work_id.clone(),
            operation_id: open.operation_id.clone(),
            kind: OperationKind::Discard,
            outcome: "discard completed".into(),
        });
        Ok(())
    }

    /// Forge worktrees on disk that no live item owns. Reported, never
    /// auto-deleted.
    fn scan_orphaned_worktrees(&self) -> Result<Vec<PathBuf>> {
        use std::collections::{HashMap, HashSet};
        let mut orphaned = Vec::new();
        let mut live = HashSet::new();
        let mut adjacent: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        for id in self.store.list_item_ids()? {
            let item = self.load(&id)?;
            let crate::model::WorkTarget::Git(target) = &item.target;
            if item.workspace_mode == crate::model::WorkspaceMode::Isolated
                && let Some(parent) = target.repo_path.parent()
            {
                adjacent
                    .entry(parent.to_owned())
                    .or_default()
                    .insert(Self::worktree_prefix(&id, &target.repo_path));
            }
            live.extend(
                item.environment
                    .into_iter()
                    .chain(
                        item.attempts
                            .into_iter()
                            .filter_map(|attempt| attempt.environment),
                    )
                    .map(|env| env.worktree),
            );
        }
        // A crash can leave a reserved sibling before Git or the event journal
        // records it. Inspect names only in parents that contain our projects.
        for (parent, prefixes) in adjacent {
            let Ok(entries) = std::fs::read_dir(parent) else {
                continue;
            };
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name();
                let Some((prefix, _)) = name.to_str().and_then(|name| name.rsplit_once('.')) else {
                    continue;
                };
                if prefixes.contains(prefix) && !live.contains(&entry.path()) {
                    orphaned.push(entry.path());
                }
            }
        }
        let root = self.store.root().join("worktrees");
        if !root.exists() {
            return Ok(orphaned);
        }
        for repo_dir in std::fs::read_dir(&root)? {
            let repo_dir = repo_dir?;
            if !repo_dir.file_type()?.is_dir() {
                continue;
            }
            for wt in std::fs::read_dir(repo_dir.path())? {
                let wt = wt?;
                let path = wt.path();
                if !live.contains(&path) {
                    orphaned.push(path);
                }
            }
        }
        Ok(orphaned)
    }
}

/// Find an operation that started but never committed or aborted, collecting
/// its recorded side effects.
fn open_operation(events: &[TransitionEvent]) -> Option<OpenOperation> {
    let mut open: Option<OpenOperation> = None;
    for event in events {
        match &event.payload {
            EventPayload::OperationStarted {
                operation_id,
                kind,
                attempt_id,
            } => {
                open = Some(OpenOperation {
                    operation_id: operation_id.clone(),
                    kind: *kind,
                    attempt_id: attempt_id.clone(),
                    effects: Vec::new(),
                });
            }
            EventPayload::OperationSideEffect {
                operation_id,
                effect,
            } => {
                if let Some(o) = open.as_mut()
                    && o.operation_id == *operation_id
                {
                    o.effects.push(effect.clone());
                }
            }
            EventPayload::OperationCommitted { operation_id, .. }
            | EventPayload::OperationAborted { operation_id, .. } => {
                if let Some(o) = &open
                    && o.operation_id == *operation_id
                {
                    open = None;
                }
            }
            _ => {}
        }
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::SealOptions;
    use crate::git::{CheckpointAuthor, GitEngine};
    use crate::model::{ActorRef, ExecutorDescriptor};
    use std::fs;
    use std::path::Path;
    use tempfile::TempDir;

    struct Probe {
        instance: String,
        alive_pids: Vec<u32>,
    }

    impl LivenessProbe for Probe {
        fn current_instance_id(&self) -> &str {
            &self.instance
        }

        fn is_process_alive(&self, pid: u32, _marker: Option<&str>) -> bool {
            self.alive_pids.contains(&pid)
        }
    }

    struct Fx {
        _repo_tmp: TempDir,
        _forge_tmp: TempDir,
        repo: PathBuf,
        forge_root: PathBuf,
        git: GitEngine,
        baseline: crate::model::GitOid,
    }

    fn fixture() -> Fx {
        let repo_tmp = TempDir::new().unwrap();
        let repo = repo_tmp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let forge_tmp = TempDir::new().unwrap();
        let git = crate::git::isolated_git();
        git.run(&repo, &["init", "-b", "main"]).unwrap();
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        git.run(&repo, &["add", "-A"]).unwrap();
        let baseline = git
            .commit_checkpoint(&repo, "init", &CheckpointAuthor::default())
            .unwrap();
        Fx {
            repo,
            forge_root: forge_tmp.path().to_path_buf(),
            git,
            baseline,
            _repo_tmp: repo_tmp,
            _forge_tmp: forge_tmp,
        }
    }

    fn actor() -> ActorRef {
        Forge::system_actor()
    }

    fn executor() -> ExecutorDescriptor {
        ExecutorDescriptor {
            kind: "script".into(),
            detail: serde_json::json!({}),
        }
    }

    /// Forge whose instance id looks like a *new* boot.
    fn reopened(forge_root: &Path) -> Forge {
        Forge::open(forge_root).unwrap()
    }

    fn probe() -> Probe {
        Probe {
            instance: "boot-new".into(),
            alive_pids: Vec::new(),
        }
    }

    #[test]
    fn unreadable_snapshot_does_not_block_recovery_of_later_items() {
        let fx = fixture();
        let forge = reopened(&fx.forge_root);
        let mut items = ["one", "two"].map(|title| {
            forge
                .register(title, "b", &fx.repo, "main", "user-1", &actor())
                .unwrap()
        });
        items.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        let [broken, healthy] = items;
        forge.provision(&healthy.id, &actor()).unwrap();
        forge
            .begin_attempt(&healthy.id, executor(), Some(u32::MAX), &actor())
            .unwrap();
        // A directory in place of the cache makes removal fail even as root.
        let snapshot = forge.store.snapshot_path(&broken.id);
        fs::remove_file(&snapshot).unwrap();
        fs::create_dir(&snapshot).unwrap();
        let report = forge.reconcile_on_boot(&probe()).unwrap();
        assert_eq!(report.item_errors.len(), 1);
        assert_eq!(report.item_errors[0].0, broken.id);
        assert_eq!(report.interrupted_attempts.len(), 1);
        assert_eq!(forge.load(&healthy.id).unwrap().state, WorkState::Ready);

        fs::remove_dir(snapshot).unwrap();
        let retry = forge.reconcile_on_boot(&probe()).unwrap();
        assert!(retry.item_errors.is_empty());
        assert!(retry.interrupted_attempts.is_empty());
    }

    #[test]
    fn executing_attempt_from_prior_boot_is_interrupted_and_preserved() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, executor(), Some(u32::MAX), &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        fs::write(env.worktree.join("wip.txt"), "unsaved work\n").unwrap();

        // New boot: reconcile. The lease belongs to the old instance and the
        // pid is dead.
        let forge2 = reopened(&fx.forge_root);
        assert_ne!(forge2.instance_id(), lease.owner_instance_id);
        let report = forge2.reconcile_on_boot(&probe()).unwrap();
        assert_eq!(report.interrupted_attempts.len(), 1);
        let item = forge2.load(&item.id).unwrap();
        assert_eq!(item.state, WorkState::Ready);
        let attempt = item.attempt(&lease.attempt_id).unwrap();
        assert_eq!(attempt.state, AttemptState::Interrupted);
        // Dirty work preserved, untouched.
        assert_eq!(
            fs::read_to_string(env.worktree.join("wip.txt")).unwrap(),
            "unsaved work\n"
        );
        // Idempotent: second reconcile is a no-op.
        let report2 = forge2.reconcile_on_boot(&probe()).unwrap();
        assert!(report2.interrupted_attempts.is_empty());
        assert!(report2.rolled_forward.is_empty());
    }

    #[test]
    fn missing_worktree_is_environment_failure_not_executor_failure() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let env = forge.load(&item.id).unwrap().environment.unwrap();
        // The worktree vanishes while the daemon is down.
        fx.git.worktree_remove(&fx.repo, &env.worktree).unwrap();

        let forge2 = reopened(&fx.forge_root);
        let report = forge2.reconcile_on_boot(&probe()).unwrap();
        assert_eq!(report.environment_failures, vec![item.id.clone()]);
        assert!(report.interrupted_attempts.is_empty());
        assert_eq!(forge2.load(&item.id).unwrap().state, WorkState::Failed);
    }

    #[test]
    fn open_provision_with_worktree_rolls_forward_to_ready() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();

        // Simulate a crash mid-provision: journal records the worktree add
        // (and the worktree exists), but no EnvironmentProvisioned / commit.
        let worktree = fx.forge_root.join("worktrees/r1/w1");
        fx.git
            .worktree_add(&fx.repo, &worktree, "worktree/w1", &fx.baseline)
            .unwrap();
        let op = OperationId::new();
        let store = forge.store();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::StateChanged {
                    from: WorkState::Draft,
                    to: WorkState::Provisioning,
                    reason: None,
                },
            )
            .unwrap();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::OperationStarted {
                    operation_id: op.clone(),
                    kind: OperationKind::Provision,
                    attempt_id: None,
                },
            )
            .unwrap();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::OperationSideEffect {
                    operation_id: op.clone(),
                    effect: SideEffect::WorktreeAdded {
                        path: worktree.clone(),
                        branch: "worktree/w1".into(),
                        baseline_oid: fx.baseline.clone(),
                    },
                },
            )
            .unwrap();
        let snapshot = store.snapshot_path(&item.id);
        if snapshot.exists() {
            fs::remove_file(&snapshot).unwrap();
        }

        let forge2 = reopened(&fx.forge_root);
        let report = forge2.reconcile_on_boot(&probe()).unwrap();
        assert_eq!(report.rolled_forward.len(), 1);
        assert_eq!(report.rolled_forward[0].kind, OperationKind::Provision);
        let item = forge2.load(&item.id).unwrap();
        assert_eq!(item.state, WorkState::Ready);
        assert_eq!(item.environment.unwrap().worktree, worktree);
    }

    #[test]
    fn open_provision_without_worktree_rolls_back_to_draft() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        let op = OperationId::new();
        let store = forge.store();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::StateChanged {
                    from: WorkState::Draft,
                    to: WorkState::Provisioning,
                    reason: None,
                },
            )
            .unwrap();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::OperationStarted {
                    operation_id: op.clone(),
                    kind: OperationKind::Provision,
                    attempt_id: None,
                },
            )
            .unwrap();
        let snapshot = store.snapshot_path(&item.id);
        if snapshot.exists() {
            fs::remove_file(&snapshot).unwrap();
        }

        let forge2 = reopened(&fx.forge_root);
        let report = forge2.reconcile_on_boot(&probe()).unwrap();
        assert_eq!(report.rolled_forward.len(), 1);
        let item = forge2.load(&item.id).unwrap();
        assert_eq!(item.state, WorkState::Draft);
        assert!(item.environment.is_none());
        // Can provision cleanly afterwards.
        forge2.provision(&item.id, &actor()).unwrap();
        assert_eq!(forge2.load(&item.id).unwrap().state, WorkState::Ready);
    }

    #[test]
    fn legacy_open_advance_without_approval_returns_to_review() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, executor(), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        fs::write(env.worktree.join("f.txt"), "f\n").unwrap();
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let sealed_head = fx.git.head_oid(&env.worktree).unwrap();

        // Simulate crash mid-integrate: the ref moved, but the operation was
        // never committed.
        fx.git
            .update_ref_cas(&fx.repo, "refs/heads/main", &sealed_head, &fx.baseline)
            .unwrap();
        let op = OperationId::new();
        let store = forge.store();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::StateChanged {
                    from: WorkState::AwaitingReview,
                    to: WorkState::ApplyingDecision,
                    reason: None,
                },
            )
            .unwrap();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::OperationStarted {
                    operation_id: op.clone(),
                    kind: OperationKind::Integrate,
                    attempt_id: None,
                },
            )
            .unwrap();
        store
            .append(
                &item.id,
                &actor(),
                EventPayload::OperationSideEffect {
                    operation_id: op.clone(),
                    effect: SideEffect::BaseRefAdvanced {
                        ref_name: "refs/heads/main".into(),
                        old_oid: fx.baseline.clone(),
                        new_oid: sealed_head.clone(),
                    },
                },
            )
            .unwrap();
        let snapshot = store.snapshot_path(&item.id);
        if snapshot.exists() {
            fs::remove_file(&snapshot).unwrap();
        }

        let forge2 = reopened(&fx.forge_root);
        let report = forge2.reconcile_on_boot(&probe()).unwrap();
        assert!(report.item_errors.is_empty());
        let item = forge2.load(&item.id).unwrap();
        assert_eq!(item.state, WorkState::AwaitingReview);
        assert_eq!(item.disposition, None);
    }

    #[test]
    fn open_discard_is_completed() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let env = forge.load(&item.id).unwrap().environment.unwrap();

        // Crash right after the discard op started.
        let op = OperationId::new();
        forge
            .store()
            .append(
                &item.id,
                &actor(),
                EventPayload::OperationStarted {
                    operation_id: op.clone(),
                    kind: OperationKind::Discard,
                    attempt_id: None,
                },
            )
            .unwrap();

        let forge2 = reopened(&fx.forge_root);
        let report = forge2.reconcile_on_boot(&probe()).unwrap();
        assert_eq!(report.rolled_forward.len(), 1);
        let item = forge2.load(&item.id).unwrap();
        assert_eq!(item.state, WorkState::Discarded);
        assert!(!env.worktree.exists());
        assert!(!fx.git.branch_exists(&fx.repo, &env.branch));
    }

    #[test]
    fn orphaned_worktrees_are_reported_never_deleted() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        // A live item owns its worktree.
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let env = forge.load(&item.id).unwrap().environment.unwrap();
        // A ghost worktree from some forgotten life.
        let ghost = fx.forge_root.join("worktrees/ghost/ghost-gen1");
        fs::create_dir_all(&ghost).unwrap();

        let report = forge.reconcile_on_boot(&probe()).unwrap();
        assert_eq!(report.orphaned_worktrees, vec![ghost.clone()]);
        assert!(!report.orphaned_worktrees.contains(&env.worktree));
        // Sibling worktrees are identified by a prefix for this exact item,
        // including directories reserved just before a crash.
        let parent = env.worktree.parent().unwrap();
        let reserved = parent.join(format!(
            "{}.unfinished",
            Forge::worktree_prefix(&item.id, &fx.repo.canonicalize().unwrap())
        ));
        let unrelated = parent.join(".medousa-worktree-other.unrelated");
        fs::create_dir(&reserved).unwrap();
        fs::create_dir(&unrelated).unwrap();
        let report = forge.reconcile_on_boot(&probe()).unwrap();
        assert!(report.orphaned_worktrees.contains(&reserved));
        assert!(!report.orphaned_worktrees.contains(&unrelated));
        assert!(reserved.is_dir());
        // Reported, not deleted.
        assert!(ghost.exists());
        assert!(env.worktree.exists());
    }

    #[test]
    fn live_pid_keeps_attempt_running() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        // A live pid (init) stands in for the executor; the lease belongs to
        // the *current* boot instance.
        let (_item, lease) = forge
            .begin_attempt(&item.id, executor(), Some(1), &actor())
            .unwrap();
        let probe = Probe {
            instance: lease.owner_instance_id.clone(),
            alive_pids: vec![1],
        };
        let report = forge.reconcile_on_boot(&probe).unwrap();
        assert!(report.interrupted_attempts.is_empty());
        assert_eq!(forge.load(&item.id).unwrap().state, WorkState::Executing);
    }

    #[test]
    fn stale_peer_is_interrupted_without_disturbing_a_live_attempt() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register(
                "parallel",
                "recover one peer",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let (_, live) = forge
            .begin_isolated_attempt(&item.id, executor(), Some(1), &actor())
            .unwrap();
        let (_, stale) = forge
            .begin_isolated_attempt(&item.id, executor(), Some(2), &actor())
            .unwrap();
        let probe = Probe {
            instance: live.owner_instance_id.clone(),
            alive_pids: vec![1],
        };

        let report = forge.reconcile_on_boot(&probe).unwrap();
        assert_eq!(report.interrupted_attempts.len(), 1);
        assert_eq!(report.interrupted_attempts[0].attempt_id, stale.attempt_id);
        let item = forge.load(&item.id).unwrap();
        assert_eq!(item.state, WorkState::Executing);
        assert_eq!(item.active_attempt_ids(), vec![&live.attempt_id]);
        assert_eq!(
            item.attempt(&stale.attempt_id).unwrap().state,
            AttemptState::Interrupted
        );
        assert!(forge.heartbeat(&live).is_ok());
    }
}
