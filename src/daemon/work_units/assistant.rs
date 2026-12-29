//! Durable responsibility for ordinary Assistant handoffs, including work across repositories.
use super::*;
use medousa_acp_client::coordination::store::CoordinationStore;
use medousa_types::work_handoff::{PeerHandoffRecord, PeerHandoffReview, PeerHandoffState};
use sha2::{Digest, Sha256};

const WORKER_ADAPTER: &str = "adapter:workshop-workers";

pub(super) fn worker_reference(domain: &UserDomainRef, unit: &WorkUnit) -> Result<ResourceRef> {
    let key = serde_json::to_vec(&(domain, &unit.origin, &unit.owner_turn, &unit.work_unit_id))?;
    Ok(ResourceRef {
        authority_id: domain.authority_id.clone(),
        kind: ResourceKind::Job,
        id: format!("worker-results:{:x}", Sha256::digest(key)),
    })
}

pub(super) fn worker_evidence(
    store: &WorkGraphStore,
    domain: &UserDomainRef,
    unit: &WorkUnit,
) -> Result<Option<(ResourceRef, u64)>> {
    if unit.owner_turn.is_none() {
        return Ok(None);
    }
    let reference = worker_reference(domain, unit)?;
    let page = store.query(
        domain,
        WorkGraphQuery {
            anchor: Some(reference.clone()),
            ..Default::default()
        },
    )?;
    Ok(
        matches!(page.items.first(), Some(WorkGraphItem::Resource(r))
        if r.reference == reference && r.provenance.actor_id == WORKER_ADAPTER
            && r.provenance.source == RecordSource::SystemEvent
            && r.resolution == ResourceResolution::Available)
        .then_some((reference, page.revision)),
    )
}

fn publish_worker_results(
    store: &WorkGraphStore,
    domain: &UserDomainRef,
    origin: &medousa_types::SessionRef,
    turn: &str,
    revision: &str,
    count: usize,
    succeeded: bool,
) -> Result<()> {
    // A request can own multiple goals. Deliver the results in that case
    // without guessing which goal the workers were meant to support.
    let mut matches = store
        .active_assistant_units(domain, &origin.session_id, usize::MAX)?
        .into_iter()
        .filter(|unit| {
            unit.origin.as_ref() == Some(origin) && unit.owner_turn.as_deref() == Some(turn)
        });
    let (Some(unit), None) = (matches.next(), matches.next()) else {
        return Ok(());
    };
    native_graph::publish(
        store,
        domain,
        worker_reference(domain, &unit)?,
        serde_json::json!({"work_unit_id":unit.work_unit_id, "reports":count, "receipt":revision})
            .to_string(),
        revision.to_owned(),
        if succeeded {
            ResourceResolution::Available
        } else {
            ResourceResolution::Unavailable
        },
        WORKER_ADAPTER,
    )?;
    Ok(())
}

impl WorkUnitHost {
    /// Only the native terminal intake may attest to the committed reports.
    /// This records execution evidence, never acceptance of the deliverables.
    pub(crate) async fn register_worker_results(
        &self,
        owner: &str,
        session: &str,
        turn: &str,
        revision: &str,
        count: usize,
        succeeded: bool,
    ) -> Result<()> {
        let domain = UserDomainRef {
            authority_id: crate::workshop_authority::current()
                .map_err(anyhow::Error::msg)?
                .clone(),
            user_id: owner.into(),
        };
        let origin = medousa_types::SessionRef {
            authority_id: domain.authority_id.clone(),
            session_id: medousa_types::SessionId::parse(session)?,
        };
        let turn = turn.to_owned();
        let revision = revision.to_owned();
        self.with_store(move |store| {
            publish_worker_results(store, &domain, &origin, &turn, &revision, count, succeeded)
        })
        .await
    }

    pub(crate) async fn assistant_turn_context(
        &self,
        turn: &TurnExecutionContext,
    ) -> Result<Option<String>> {
        let domain = admitted_domain(turn, false)?;
        let session = turn.session_id().clone();
        self.with_store(move |store| {
            let rows: Vec<_> = store.active_assistant_units(&domain, &session, 4)?.into_iter().map(|unit| {
                serde_json::json!({
                    "work_unit_id":unit.work_unit_id, "state":unit.state, "revision":unit.revision,
                    "intent":crate::text_budget::truncate_text_for_budget(&unit.intent, 1200),
                    "completion_condition":crate::text_budget::truncate_text_for_budget(&unit.completion_condition, 500),
                    "assignments":unit.assignments.len()
                })
            }).collect();
            Ok((!rows.is_empty()).then(|| format!("Current responsibilities in this chat (latest first, details in work.get): {}", serde_json::Value::Array(rows))))
        }).await
    }

    pub(crate) fn assistant_unit_for_turn(
        &self,
        owner: &str,
        origin: &medousa_types::SessionRef,
        turn: &str,
    ) -> Result<Option<String>> {
        Ok(self.store.assistant_unit_for_turn(
            &UserDomainRef {
                authority_id: origin.authority_id.clone(),
                user_id: owner.into(),
            },
            origin,
            turn,
        )?)
    }

    pub(crate) fn bind_assistant_assignment(&self, record: &PeerHandoffRecord) -> Result<()> {
        let request = &record.request;
        let id = record
            .work_unit_id
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing work unit"))?;
        let domain = UserDomainRef {
            authority_id: request.owner_session.authority_id.clone(),
            user_id: request.owner_principal_id.clone(),
        };
        let default_id = format!(
            "assistant-{:x}",
            Sha256::digest(serde_json::to_vec(&record.source)?)
        );
        let intent = if id == &default_id {
            let entries = crate::session_store::get_session_store()
                .load_transcript_entries(&record.source.session.session_id);
            let entry = entries
                .iter()
                .find(|entry| {
                    entry.entry_id == record.source.entry_id
                        && entry.content_digest == record.source_digest
                })
                .ok_or_else(|| anyhow::anyhow!("original work request unavailable"))?;
            let content = &entry.turn.content;
            let limit = content.floor_char_boundary(8000);
            Some(if limit == content.len() {
                content.clone()
            } else {
                format!(
                    "{}… [full request in originating chat entry {}]",
                    &content[..limit],
                    entry.entry_seq
                )
            })
        } else {
            None
        };
        self.store.apply_native_command(
            &domain,
            format!("bind-assignment:{}", request.assignment_id),
            WorkGraphMutation::BindAssignment {
                work_unit_id: id.clone(),
                origin: request.owner_session.clone(),
                owner_turn: record
                    .origin_turn
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("missing owner turn"))?,
                assignment: WorkAssignmentRef {
                    channel: request.channel.clone(),
                    assignment_id: request.assignment_id.clone(),
                },
                intent,
            },
            RecordProvenance {
                actor_id: "adapter:handoff".into(),
                source: RecordSource::SystemEvent,
                evidence: vec![],
            },
        )?;
        let unit = self.store.work_unit(&domain, id)?;
        anyhow::ensure!(
            !unit.state.is_terminal() && unit.state != WorkUnitState::Paused,
            "work unit is paused or closed"
        );
        Ok(())
    }

    /// Native stop for the Assistant loop: no blocker audit, the system observed it.
    pub(crate) fn flag_needs_attention(
        &self,
        domain: &UserDomainRef,
        id: &str,
        reason: &str,
    ) -> Result<()> {
        let unit = self.store.work_unit(domain, id)?;
        if !matches!(
            unit.state,
            WorkUnitState::Active | WorkUnitState::Waiting | WorkUnitState::Accepted
        ) {
            return Ok(());
        }
        self.store.apply_native_command(
            domain,
            format!("assistant-attention:{id}:{}", unit.revision),
            WorkGraphMutation::SetState {
                work_unit_id: id.into(),
                state: WorkUnitState::NeedsAttention,
                reason: reason.into(),
                evidence: vec![],
            },
            RecordProvenance {
                actor_id: "adapter:assistant-loop".into(),
                source: RecordSource::SystemEvent,
                evidence: vec![],
            },
        )?;
        Ok(())
    }

    fn review_evidence(
        &self,
        domain: &UserDomainRef,
        id: &str,
        review: &PeerHandoffReview,
    ) -> Result<(ResourceRef, String, bool)> {
        let reference = ResourceRef {
            authority_id: domain.authority_id.clone(),
            kind: ResourceKind::Assignment,
            id: id.into(),
        };
        let revision = format!(
            "sender-review:{:x}",
            Sha256::digest(serde_json::to_vec(review)?)
        );
        let observed = self.store.query(
            domain,
            WorkGraphQuery {
                anchor: Some(reference.clone()),
                ..Default::default()
            },
        )?;
        let current = matches!(observed.items.first(), Some(WorkGraphItem::Resource(r))
            if r.provenance.actor_id == "adapter:handoff" && r.resolution == ResourceResolution::Available && r.native_revision.as_ref() == Some(&revision));
        Ok((reference, revision, current))
    }

    pub(crate) fn publish_assignment_review(
        &self,
        record: &PeerHandoffRecord,
        review: &PeerHandoffReview,
    ) -> Result<()> {
        let request = &record.request;
        let domain = UserDomainRef {
            authority_id: request.channel.authority_id.clone(),
            user_id: request.owner_principal_id.clone(),
        };
        let (reference, revision, current) =
            self.review_evidence(&domain, &request.assignment_id, review)?;
        if current {
            return Ok(());
        }
        native_graph::publish(&self.store, &domain, reference,
            serde_json::json!({"work_unit_id":record.work_unit_id, "forge_work_id":request.forge_work_id,
                "receipt_id":review.receipt_id, "verdict":review.verdict}).to_string(),
            revision,
            ResourceResolution::Available, "adapter:handoff")?;
        Ok(())
    }
}

pub(super) fn validate_owner_state(
    unit: &WorkUnit,
    session: Option<&str>,
    state: WorkUnitState,
    native: Option<&CoordinationStore>,
) -> Result<()> {
    if unit.owner_turn.is_none() {
        return Ok(());
    }
    anyhow::ensure!(
        session.is_some() && unit.origin.as_ref().map(|s| s.session_id.as_str()) == session,
        PersistenceError::precondition_failed(
            "only the assigning Assistant session can change the work unit state"
        )
    );
    if state == WorkUnitState::Satisfied {
        let native = native.ok_or_else(|| anyhow::anyhow!("assignment registry unavailable"))?;
        for assignment in &unit.assignments {
            let view = native
                .handoff_view(&assignment.channel, &assignment.assignment_id)?
                .ok_or_else(|| anyhow::anyhow!("assignment unavailable"))?;
            if !matches!(
                view.state,
                PeerHandoffState::Accepted | PeerHandoffState::NotStarted
            ) {
                let next = match view.state {
                    PeerHandoffState::ChangesRequested => {
                        "Check the original request against the correction and combined evidence. If fully resolved, use cognition_peer_review with accept on this ORIGINAL receipt and cite the correction in reason. Accepting another assignment does not clear this review. Otherwise keep it open."
                    }
                    PeerHandoffState::Failed | PeerHandoffState::AwaitingSenderReview => {
                        "Inspect the receipt with assignment.get and record the sender's verdict with cognition_peer_review."
                    }
                    _ => "Wait for the existing assignment to return. Do not dispatch it again.",
                };
                let coordinates = serde_json::json!({
                    "assignment_id": assignment.assignment_id,
                    "channel": assignment.channel,
                    "receipt_id": view.receipt.as_ref().map(|r| &r.receipt_id),
                    "state": view.state,
                });
                // This is inside apply_checked_from_turn's pre-write check. Never
                // infer rejection from a store error or a failed commit.
                return Err(medousa_store::PersistenceError::precondition_failed(format!(
                    "Work remains open. {next} Check ALL outstanding reviews before closing. {coordinates}"
                )).into());
            }
        }
    }
    Ok(())
}

/// Read current state from the two authoritative stores. Reading a receipt here
/// never claims, dispatches or relaunches the worker.
impl WorkUnitHost {
    pub(crate) fn recover_native_returns(
        &self,
        native: &CoordinationStore,
        domain: &UserDomainRef,
        id: &str,
    ) -> Result<()> {
        use medousa_types::coordination::*;
        let unit = self.store.work_unit(domain, id)?;
        for assignment in &unit.assignments {
            let Some(view) = native.handoff_view(&assignment.channel, &assignment.assignment_id)?
            else {
                continue;
            };
            if view.review.is_some() {
                native.project_handoff_review(
                    &assignment.channel,
                    &assignment.assignment_id,
                    |record, review| self.publish_assignment_review(record, review),
                )?;
            }
            let Some(binding) = view.binding else {
                continue;
            };
            if binding.target.authority_id != domain.authority_id
                || binding.target.runtime != ExternalPeerRuntime::Medousa
                || view.receipt.is_some()
            {
                continue;
            }
            let Some(_lease) = native.try_native_execution_lock(&binding)? else {
                continue;
            };
            if native
                .receipt_if_recorded(&assignment.channel, &assignment.assignment_id)?
                .is_none()
            {
                native.observe_receipt_once(&ExternalPeerAssignmentReceipt {
                    receipt_id: peer_terminal_receipt_id(&binding), binding, outcome: PeerAssignmentOutcome::Interrupted,
                    result: "Native Coder stopped before recording a receipt. Inspect the existing workspace and continue unfinished work there.".into(),
                })?;
            }
        }
        Ok(())
    }

    pub(crate) fn assistant_decision(
        &self,
        native: &CoordinationStore,
        domain: &UserDomainRef,
        id: &str,
    ) -> Result<Option<(String, String, String)>> {
        let unit = self.store.work_unit(domain, id)?;
        let (Some(origin), Some(turn)) = (&unit.origin, &unit.owner_turn) else {
            return Ok(None);
        };
        if !matches!(
            unit.state,
            WorkUnitState::Active | WorkUnitState::Waiting | WorkUnitState::Accepted
        ) {
            return Ok(None);
        }
        if unit.budget.is_some() {
            return Ok(None);
        }
        if let Some(plan) = native.plan_for_work_generation(domain, id, unit.scope_revision)? {
            // A registered sequence owns its stages until the review has been projected.
            if !native.work_projection_recorded(&plan)? {
                return Ok(None);
            }
        }
        // A pending worker owns its return. Don't spend the owner's quiet
        // recovery attempts while a local wave is still settling.
        if crate::agent_runtime::turn_worker::turn_worker_store()
            .request_workers(origin.session_id.as_str(), &domain.user_id, turn)
            .iter()
            .any(|worker| {
                worker.identity_user_id.as_deref() == Some(&domain.user_id)
                    && !worker.synthesis_delivered
            })
        {
            return Ok(None);
        }
        let mut assignments = Vec::new();
        let mut review_due = false;
        let mut running = false;
        for assignment in &unit.assignments {
            let view = native
                .handoff_view(&assignment.channel, &assignment.assignment_id)?
                .ok_or_else(|| anyhow::anyhow!("linked assignment is unavailable"))?;
            anyhow::ensure!(
                view.responsible_session == *origin
                    && view.handoff.request.owner_principal_id == domain.user_id,
                "assignment owner changed"
            );
            running |= view.state == PeerHandoffState::Working
                || (view.binding.is_some() && view.receipt.is_none());
            review_due |= matches!(
                view.state,
                PeerHandoffState::AwaitingSenderReview | PeerHandoffState::Failed
            );
            // A repaired projection gives the owner fresh, citable evidence and
            // a new decision body even when the native verdict did not change.
            let evidence = if let Some(review) = &view.review {
                let (reference, _, current) =
                    self.review_evidence(domain, &assignment.assignment_id, review)?;
                current.then_some(reference)
            } else {
                None
            };
            assignments.push(serde_json::json!({
                "assignment_id": assignment.assignment_id, "channel":assignment.channel,
                "forge_work_id": view.handoff.request.forge_work_id, "state":view.state,
                "session": view.handoff.request.execution_session,
                "receipt_id":view.receipt.as_ref().map(|r| &r.receipt_id),
                "original_entry":view.handoff.source.entry_seq, "review_evidence":evidence,
                "report":view.receipt.as_ref().map(|r| crate::text_budget::truncate_text_for_budget(&r.result, 480)),
            }));
        }
        if !review_due
            && (running
                || !self.store.assistant_members_ready(domain, id)?
                || self.store.provider_is_running(domain, id)?
                || (unit.assignments.is_empty()
                    && unit.state == WorkUnitState::Waiting
                    && unit.provenance.source == RecordSource::ModelInferred))
        {
            return Ok(None);
        }
        let states_digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&assignments)?));
        // The inbox persists bounded messages. Put decisions first and leave all
        // exact assignment IDs available through work.get on very large units.
        assignments.sort_by_key(|a| matches!(a["state"].as_str(), Some("accepted" | "working")));
        let snapshot = serde_json::json!({"work_unit_id":id, "intent":unit.intent, "completion_condition":unit.completion_condition,
            "state":unit.state, "reason":unit.state_reason, "blocker_audit":unit.blocker_audit, "revision":unit.revision,
            "worker_evidence":worker_evidence(&self.store, domain, &unit)?.map(|(reference, _)| reference),
            "evidence":unit.state_evidence.iter().take(12).collect::<Vec<_>>(),
            "total_assignments":assignments.len(), "assignment_digest":states_digest,
            "assignments":[]});
        let body = decision_message_body(snapshot, assignments);
        Ok(Some((origin.session_id.to_string(), turn.clone(), body)))
    }
}

fn decision_message_body(
    mut snapshot: serde_json::Value,
    mut assignments: Vec<serde_json::Value>,
) -> String {
    use crate::agent_messaging::MAX_MESSAGE_BODY_BYTES;
    let mut used = snapshot.to_string().len();
    let rows_size: usize = assignments.iter().map(|row| row.to_string().len()).sum();
    if used + rows_size + assignments.len().saturating_sub(1) <= MAX_MESSAGE_BODY_BYTES {
        snapshot["assignments"] = assignments.into();
        return snapshot.to_string();
    }

    // Keep the full-state digest for change detection even when details need
    // to be fetched. Bound the serialized JSON (including escaping and commas).
    snapshot["details"] = "Use work.get for the full work unit and assignment IDs.".into();
    used = snapshot.to_string().len();
    if used > MAX_MESSAGE_BODY_BYTES / 2 {
        snapshot = serde_json::json!({
            "work_unit_id": snapshot["work_unit_id"], "state": snapshot["state"],
            "revision": snapshot["revision"], "assignment_digest": snapshot["assignment_digest"],
            "total_assignments": snapshot["total_assignments"], "details": snapshot["details"],
            "assignments": [],
        });
        used = snapshot.to_string().len();
    }
    // Prefer the newest returns that still need a decision when space is tight.
    assignments.reverse();
    assignments.sort_by_key(|row| match row["state"].as_str() {
        Some("awaiting_sender_review" | "failed") => 0,
        Some("changes_requested") => 1,
        _ => 2,
    });
    let mut included = Vec::new();
    for mut row in assignments {
        // Keep the original review coordinates together even when several
        // large reports would crowd older change requests out of the wake.
        if row["state"] == "changes_requested"
            && let Some(fields) = row.as_object_mut()
        {
            fields.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "assignment_id" | "channel" | "receipt_id" | "state" | "forge_work_id"
                )
            });
        }
        let bytes = row.to_string().len() + usize::from(!included.is_empty());
        if used + bytes <= MAX_MESSAGE_BODY_BYTES {
            used += bytes;
            included.push(row);
        }
    }
    snapshot["assignments"] = included.into();
    snapshot.to_string()
}

#[cfg(test)]
mod loop_tests {
    use super::*;
    use medousa_types::coordination::*;
    use medousa_types::work_handoff::*;
    use medousa_types::{
        ContextManifest, ConversationRangeSelection, ResolvedConversationRange, SessionRef,
    };

    struct Outcome {
        native: CoordinationStore,
        host: WorkUnitHost,
        domain: UserDomainRef,
        origin: SessionRef,
        channel: CoordinationChannelRef,
        _dir: tempfile::TempDir,
    }

    const UNIT: &str = "ship-feature";

    #[test]
    fn decision_at_inbox_limit_keeps_its_original_body() {
        use serde_json::json;
        let snapshot = json!({"work_unit_id": UNIT, "assignments": []});
        let mut rows = vec![json!({"report": "完成"}), json!({"report": ""})];
        let mut expected = snapshot.clone();
        expected["assignments"] = json!(rows);
        let remaining = crate::agent_messaging::MAX_MESSAGE_BODY_BYTES - expected.to_string().len();
        rows[1]["report"] = "x".repeat(remaining).into();
        expected["assignments"] = json!(rows);
        let body = decision_message_body(snapshot, rows);
        assert_eq!(body.len(), crate::agent_messaging::MAX_MESSAGE_BODY_BYTES);
        assert_eq!(body, expected.to_string());
    }

    #[test]
    fn large_corrections_keep_original_review_coordinates() {
        use serde_json::json;
        let rows = (0..9)
            .map(|id| {
                json!({
                    "assignment_id":id, "channel":"owner", "receipt_id":format!("r{id}"),
                    "state":if id < 5 {"changes_requested"} else {"accepted"},
                    "report":"x".repeat(2000)
                })
            })
            .collect();
        let body = decision_message_body(json!({"assignments":[]}), rows);
        let wake: serde_json::Value = serde_json::from_str(&body).unwrap();
        for id in 0..5 {
            assert!(
                wake["assignments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["assignment_id"] == id
                        && row["channel"] == "owner"
                        && row["receipt_id"] == format!("r{id}")
                        && row["state"] == "changes_requested")
            );
        }
        assert!(body.len() <= crate::agent_messaging::MAX_MESSAGE_BODY_BYTES);
    }

    #[test]
    fn large_decisions_fit_inbox_and_keep_pending_reviews() {
        use serde_json::json;
        let report = "检查\n\"".repeat(100);
        let mut rows: Vec<_> = (0..18)
            .map(|id| {
                json!({
                    "assignment_id":id, "state":"accepted", "report":report,
                })
            })
            .collect();
        rows.push(json!({"assignment_id":18,"state":"awaiting_sender_review","report":report}));
        for intent in ["ordinary work".to_owned(), "\u{0001}".repeat(4000)] {
            let snapshot = json!({"work_unit_id":UNIT, "revision":7, "state":"active",
                "assignment_digest":"full-state-digest", "total_assignments":rows.len(),
                "intent":intent, "assignments":[]});
            let body = decision_message_body(snapshot.clone(), rows.clone());
            assert!(body.len() <= crate::agent_messaging::MAX_MESSAGE_BODY_BYTES);
            assert_eq!(body, decision_message_body(snapshot, rows.clone()));
            let wake: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(wake["assignments"][0]["assignment_id"], 18);
            assert!(wake["assignments"].as_array().unwrap().len() < rows.len());
            assert_eq!(wake["total_assignments"], rows.len());
            assert_eq!(wake["assignment_digest"], "full-state-digest");
            assert_eq!(wake["work_unit_id"], UNIT);
        }
    }

    fn outcome() -> Outcome {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let native = CoordinationStore::open(&root.join("native")).unwrap();
        let authority: medousa_types::AuthorityId =
            format!("auth_{}", "a".repeat(64)).parse().unwrap();
        let origin = SessionRef {
            authority_id: authority.clone(),
            session_id: "ses_assistant".parse().unwrap(),
        };
        let channel = CoordinationChannelRef {
            authority_id: authority.clone(),
            channel_id: "handoff".into(),
        };
        native
            .create_channel(&CoordinationChannelRecord {
                channel: channel.clone(),
                owner_principal_id: "owner".into(),
                member_principal_ids: vec!["owner".into()],
                attached_sessions: vec![origin.clone()],
            })
            .unwrap();
        let host = WorkUnitHost {
            store: Arc::new(WorkGraphStore::open(&root.join("work")).unwrap()),
            execution: Arc::new(ForgeExecutionService::new()),
            forge: Arc::new(medousa_forge::forge::Forge::open(root.join("forge")).unwrap()),
        };
        let domain = UserDomainRef {
            authority_id: authority,
            user_id: "owner".into(),
        };
        host.store
            .apply_native_command(
                &domain,
                "accept-outcome".into(),
                WorkGraphMutation::AcceptWork {
                    owner_turn: Some("human".into()),
                    work_unit_id: UNIT.into(),
                    intent: "Build the feature with two Coders, integrate and test it".into(),
                    kind: WorkUnitKind::Finite,
                    scope: WorkScope::default(),
                    completion_condition: "Integrated change passes the test suite".into(),
                    contact: WorkContactPreference::ReturnToOrigin,
                    origin: Some(origin.clone()),
                    budget: None,
                },
                system(),
            )
            .unwrap();
        Outcome {
            native,
            host,
            domain,
            origin,
            channel,
            _dir: dir,
        }
    }

    fn system() -> RecordProvenance {
        RecordProvenance {
            actor_id: "test".into(),
            source: RecordSource::SystemEvent,
            evidence: vec![],
        }
    }

    impl Outcome {
        /// Delegate one Coder under the unit and start it running.
        fn delegate(&self, id: &str) -> ExternalPeerAssignmentBinding {
            let request = ExternalPeerAssignmentRequest {
                assignment_id: id.into(),
                idempotency_key: format!("key-{id}"),
                owner_principal_id: "owner".into(),
                owner_session: self.origin.clone(),
                channel: self.channel.clone(),
                target: ExternalPeerTarget {
                    authority_id: self.origin.authority_id.clone(),
                    execution_runtime_id: "local".into(),
                    runtime: ExternalPeerRuntime::Medousa,
                },
                context: ContextManifest {
                    manifest_id: format!("ctx_{}", "b".repeat(32)).parse().unwrap(),
                    sources: vec![ResolvedConversationRange {
                        selection: ConversationRangeSelection {
                            session: self.origin.clone(),
                            after_entry_seq: None,
                            through_entry_seq: 1,
                        },
                        selection_digest: "sha256:source".into(),
                    }],
                    created_by: "owner".into(),
                    created_at: chrono::Utc::now(),
                },
                execution_session: SessionRef {
                    authority_id: self.origin.authority_id.clone(),
                    session_id: format!("ses_{id}").parse().unwrap(),
                },
                instructions: format!("Implement part {id}"),
                execution_grant_id: format!("grant-{id}"),
                forge_work_id: "work-1".into(),
                existing_agent_session_id: None,
                model: None,
                reasoning_effort: None,
            };
            let mut proposal = PeerAssignmentProposal {
                proposal_id: String::new(),
                request: request.clone(),
                expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
                continue_owner: false,
            };
            proposal.proposal_id =
                medousa_acp_client::coordination::store::proposals::proposal_identity(&proposal)
                    .unwrap();
            self.native.record_proposal(&proposal).unwrap();
            let record = PeerHandoffRecord {
                work_unit_id: Some(UNIT.into()),
                origin_turn: Some("human".into()),
                session_title: None,
                request: request.clone(),
                policy: PeerHandoffPolicy::default(),
                admission: PeerHandoffAdmission::Delegate,
                source: medousa_types::TranscriptEntryRef {
                    session: self.origin.clone(),
                    entry_id: format!("ent_{}", "c".repeat(32)).parse().unwrap(),
                    entry_seq: 1,
                },
                source_digest: "sha256:user".into(),
                sender_bot_id: None,
                expires_at: proposal.expires_at,
            };
            self.native.record_handoff(&record).unwrap();
            self.host.bind_assistant_assignment(&record).unwrap();
            self.native
                .decide_proposal(
                    &self.channel,
                    &PeerProposalDecision {
                        proposal_id: proposal.proposal_id,
                        owner_principal_id: "owner".into(),
                        approved: true,
                    },
                )
                .unwrap();
            self.native
                .approve_assignment(&ExternalPeerAssignmentGrant {
                    request: request.clone(),
                    expires_at: record.expires_at,
                })
                .unwrap();
            self.native.claim_assignment(&request).unwrap();
            let binding = ExternalPeerAssignmentBinding {
                assignment_id: id.into(),
                owner_principal_id: "owner".into(),
                channel: self.channel.clone(),
                target: request.target,
                execution_session: request.execution_session,
                agent_session_id: format!("native-{id}"),
            };
            self.native.record_peer(&binding).unwrap();
            binding
        }

        fn returns(&self, binding: &ExternalPeerAssignmentBinding, result: &str) {
            self.native
                .observe_receipt_once(&ExternalPeerAssignmentReceipt {
                    receipt_id: peer_terminal_receipt_id(binding),
                    binding: binding.clone(),
                    outcome: PeerAssignmentOutcome::Completed,
                    result: result.into(),
                })
                .unwrap();
        }

        fn review(&self, binding: &ExternalPeerAssignmentBinding, verdict: PeerHandoffVerdict) {
            self.native
                .review_handoff(
                    &self.channel,
                    &binding.assignment_id,
                    &self.origin,
                    "owner",
                    &PeerHandoffReview {
                        reviewed_at: Some(chrono::Utc::now()),
                        receipt_id: peer_terminal_receipt_id(binding),
                        verdict,
                        reason: format!("{verdict:?} after checking the combined tests"),
                        sender_session: self.origin.clone(),
                        turn_id: "assistant-turn".into(),
                    },
                )
                .unwrap();
        }

        /// What the daemon would wake the Assistant with right now, if anything.
        fn wake(&self) -> Option<serde_json::Value> {
            self.host
                .assistant_decision(&self.native, &self.domain, UNIT)
                .unwrap()
                .map(|(session, turn, body)| {
                    assert_eq!(session, self.origin.session_id.to_string());
                    assert_eq!(turn, "human");
                    serde_json::from_str(&body).unwrap()
                })
        }

        fn may_satisfy(&self) -> Result<()> {
            let unit = self.host.store.work_unit(&self.domain, UNIT)?;
            validate_owner_state(
                &unit,
                Some(self.origin.session_id.as_str()),
                WorkUnitState::Satisfied,
                Some(&self.native),
            )
        }
    }

    fn state_of(wake: &serde_json::Value, id: &str) -> String {
        wake["assignments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["assignment_id"] == id)
            .unwrap()["state"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Delegate -> 2 Coders -> integrate -> failing test -> repair -> satisfied,
    /// driven only by what the daemon decides to wake the Assistant with.
    #[test]
    fn worker_receipt_requires_the_owning_turn_and_success_and_replays_exactly() {
        let o = outcome();
        let store = &o.host.store;
        let unit = store.work_unit(&o.domain, UNIT).unwrap();
        let publish = |turn, revision, success| {
            publish_worker_results(store, &o.domain, &o.origin, turn, revision, 24, success)
                .unwrap()
        };
        let evidence = || worker_evidence(store, &o.domain, &unit).unwrap();
        publish("unrelated", "worker-batch:other", true);
        assert!(evidence().is_none());
        publish("human", "worker-batch:mixed", false);
        assert!(evidence().is_none());
        publish("human", "worker-batch:complete", true);
        let (reference, revision) = evidence().unwrap();
        assert_eq!(reference.kind, ResourceKind::Job);
        publish("human", "worker-batch:complete", true);
        assert_eq!(evidence(), Some((reference.clone(), revision)));
        assert_eq!(store.work_unit(&o.domain, UNIT).unwrap().state, unit.state);
        assert_eq!(
            o.wake().unwrap()["worker_evidence"],
            serde_json::json!(reference)
        );
    }

    #[test]
    fn delegated_outcome_runs_to_satisfied_without_the_user() {
        let o = outcome();
        let a = o.delegate("coder-a");
        let b = o.delegate("coder-b");
        let unit = o.host.store.work_unit(&o.domain, UNIT).unwrap();
        assert_eq!(
            unit.assignments.len(),
            2,
            "both Coders belong to one outcome"
        );
        assert_eq!(unit.state, WorkUnitState::Active);

        // Both Coders running: nothing to decide, no wake.
        assert!(o.wake().is_none());
        assert!(o.may_satisfy().is_err());

        // First return wakes the Assistant to review it while B still runs.
        o.returns(&a, "part A done");
        let wake = o.wake().expect("a return needs review");
        assert_eq!(wake["work_unit_id"], UNIT);
        assert!(wake["intent"].as_str().unwrap().contains("two Coders"));
        assert_eq!(state_of(&wake, "coder-a"), "awaiting_sender_review");
        o.review(&a, PeerHandoffVerdict::Accept);
        assert!(o.wake().is_none(), "B still running, nothing to decide");

        // Second return: integration fails the combined tests.
        o.returns(&b, "part B done");
        assert!(o.wake().is_some());
        o.review(&b, PeerHandoffVerdict::ChangesRequested);
        let wake = o.wake().expect("a requested change keeps the outcome open");
        assert_eq!(state_of(&wake, "coder-b"), "changes_requested");
        assert!(
            o.may_satisfy().is_err(),
            "cannot finish with a failed integration"
        );

        // Repair under the same outcome; the unit stays open while it runs.
        let fix = o.delegate("coder-fix");
        assert_eq!(
            o.host
                .store
                .work_unit(&o.domain, UNIT)
                .unwrap()
                .assignments
                .len(),
            3
        );
        o.returns(&fix, "integration fixed, all tests pass");
        assert!(o.wake().is_some());
        o.review(&fix, PeerHandoffVerdict::Accept);
        let rejection = o
            .may_satisfy()
            .expect_err("B's requested change is still open");
        let rejection = rejection
            .downcast_ref::<medousa_store::PersistenceError>()
            .unwrap();
        assert!(rejection.rejected_before_write());
        assert!(
            rejection
                .to_string()
                .contains(&peer_terminal_receipt_id(&b))
        );
        assert!(rejection.to_string().contains("cognition_peer_review"));
        o.review(&b, PeerHandoffVerdict::Accept);
        o.may_satisfy().expect("every contribution is accepted");
    }

    #[test]
    fn saved_review_reconciles_after_restart_even_when_the_unit_stops_waking() {
        let o = outcome();
        let a = o.delegate("coder-a");
        o.returns(&a, "done");
        o.review(&a, PeerHandoffVerdict::Accept);
        let result = o
            .native
            .project_handoff_review(&a.channel, &a.assignment_id, |_, _| {
                anyhow::bail!("injected graph write failure")
            });
        assert!(result.is_err());
        o.host
            .flag_needs_attention(&o.domain, UNIT, "stopped")
            .unwrap();
        let reopened = CoordinationStore::open(&o._dir.path().join("native")).unwrap();
        let pending = reopened.pending_review_projections(None, 8).unwrap();
        assert_eq!(pending.len(), 1);
        let assignment = &pending[0].1;
        reopened
            .project_handoff_review(
                &assignment.channel,
                &assignment.assignment_id,
                |record, review| {
                    assert_eq!(review.verdict, PeerHandoffVerdict::Accept);
                    o.host.publish_assignment_review(record, review)
                },
            )
            .unwrap();
        assert!(
            reopened
                .pending_review_projections(None, 8)
                .unwrap()
                .is_empty()
        );
        let anchor = ResourceRef {
            authority_id: o.domain.authority_id.clone(),
            kind: ResourceKind::Assignment,
            id: a.assignment_id.clone(),
        };
        let page = o
            .host
            .store
            .query(
                &o.domain,
                WorkGraphQuery {
                    anchor: Some(anchor),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            matches!(page.items.first(), Some(WorkGraphItem::Resource(r)) if r.resolution == ResourceResolution::Available)
        );
        assert!(o.wake().is_none());
    }

    #[test]
    fn a_stalled_outcome_stops_waking_and_needs_attention() {
        let o = outcome();
        let a = o.delegate("coder-a");
        o.returns(&a, "done");
        assert!(o.wake().is_some());
        o.host
            .flag_needs_attention(&o.domain, UNIT, "no progress")
            .unwrap();
        let unit = o.host.store.work_unit(&o.domain, UNIT).unwrap();
        assert_eq!(unit.state, WorkUnitState::NeedsAttention);
        assert_eq!(unit.state_reason.as_deref(), Some("no progress"));
        assert!(o.wake().is_none(), "the loop stops once the user is needed");
        // Flagging an already stopped unit is a no-op, not an error.
        o.host
            .flag_needs_attention(&o.domain, UNIT, "again")
            .unwrap();
    }
}
