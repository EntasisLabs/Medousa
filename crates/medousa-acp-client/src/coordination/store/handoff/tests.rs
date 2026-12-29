use super::*;
use medousa_types::work_unit::WorkContactPreference;
use medousa_types::{ContextManifest, ConversationRangeSelection, ResolvedConversationRange};

fn fixture(
    path: &std::path::Path,
    policy: PeerHandoffPolicy,
) -> (
    CoordinationStore,
    PeerHandoffRecord,
    ExternalPeerAssignmentBinding,
) {
    fixture_with_admission(path, policy, PeerHandoffAdmission::Delegate)
}

fn fixture_with_admission(
    path: &std::path::Path,
    policy: PeerHandoffPolicy,
    admission: PeerHandoffAdmission,
) -> (
    CoordinationStore,
    PeerHandoffRecord,
    ExternalPeerAssignmentBinding,
) {
    fixture_with_route(path, policy, admission, None)
}

fn fixture_with_route(
    path: &std::path::Path,
    policy: PeerHandoffPolicy,
    admission: PeerHandoffAdmission,
    route: Option<NativeCoderRoute>,
) -> (
    CoordinationStore,
    PeerHandoffRecord,
    ExternalPeerAssignmentBinding,
) {
    let store = CoordinationStore::open(path).unwrap();
    let authority = format!("auth_{}", "a".repeat(64)).parse().unwrap();
    let owner_session = SessionRef {
        authority_id: authority,
        session_id: "ses_sender".parse().unwrap(),
    };
    let channel = CoordinationChannelRef {
        authority_id: owner_session.authority_id.clone(),
        channel_id: "handoff".into(),
    };
    store
        .create_channel(&CoordinationChannelRecord {
            channel: channel.clone(),
            owner_principal_id: "owner".into(),
            member_principal_ids: vec!["owner".into()],
            attached_sessions: vec![owner_session.clone()],
        })
        .unwrap();
    let request = ExternalPeerAssignmentRequest {
        assignment_id: "assignment".into(),
        idempotency_key: "command".into(),
        owner_principal_id: "owner".into(),
        owner_session: owner_session.clone(),
        channel: channel.clone(),
        target: ExternalPeerTarget {
            authority_id: owner_session.authority_id.clone(),
            execution_runtime_id: "local".into(),
            runtime: ExternalPeerRuntime::Medousa,
        },
        context: ContextManifest {
            manifest_id: format!("ctx_{}", "b".repeat(32)).parse().unwrap(),
            sources: vec![ResolvedConversationRange {
                selection: ConversationRangeSelection {
                    session: owner_session.clone(),
                    after_entry_seq: None,
                    through_entry_seq: 1,
                },
                selection_digest: "sha256:source".into(),
            }],
            created_by: "owner".into(),
            created_at: chrono::Utc::now(),
        },
        execution_session: SessionRef {
            authority_id: owner_session.authority_id.clone(),
            session_id: "ses_worker".parse().unwrap(),
        },
        instructions: "Implement".into(),
        execution_grant_id: "grant".into(),
        forge_work_id: "work-1".into(),
        existing_agent_session_id: None,
        model: None,
        reasoning_effort: None,
    };
    let mut proposal = PeerAssignmentProposal {
        proposal_id: String::new(),
        request: request.clone(),
        expires_at: if admission == PeerHandoffAdmission::Propose {
            chrono::Utc::now() - chrono::Duration::days(30)
        } else {
            chrono::Utc::now() + chrono::Duration::hours(1)
        },
        continue_owner: false,
    };
    proposal.proposal_id = super::super::proposals::proposal_identity(&proposal).unwrap();
    store.record_proposal(&proposal).unwrap();
    let record = PeerHandoffRecord {
        work_unit_id: None,
        origin_turn: None,
        session_title: None,
        request: request.clone(),
        policy,
        admission,
        source: medousa_types::TranscriptEntryRef {
            session: owner_session,
            entry_id: format!("ent_{}", "c".repeat(32)).parse().unwrap(),
            entry_seq: 1,
        },
        source_digest: "sha256:user".into(),
        sender_bot_id: None,
        expires_at: proposal.expires_at,
    };
    store
        .record_handoff_snapshot(&record, false, route)
        .unwrap();
    let binding = ExternalPeerAssignmentBinding {
        assignment_id: request.assignment_id.clone(),
        owner_principal_id: "owner".into(),
        channel: channel.clone(),
        target: request.target.clone(),
        execution_session: request.execution_session.clone(),
        agent_session_id: "native-worker".into(),
    };
    store
        .decide_proposal(
            &channel,
            &PeerProposalDecision {
                proposal_id: proposal.proposal_id.clone(),
                owner_principal_id: "owner".into(),
                approved: true,
            },
        )
        .unwrap();
    store
        .approve_assignment(&ExternalPeerAssignmentGrant {
            request: request.clone(),
            expires_at: if admission == PeerHandoffAdmission::Propose {
                store.proposal_execution_deadline(&proposal).unwrap()
            } else {
                proposal.expires_at
            },
        })
        .unwrap();
    if admission.dispatches_immediately() {
        store.claim_assignment(&request).unwrap();
    }
    (store, record, binding)
}
#[test]
fn rejected_before_start_survives_restart_without_a_fake_worker_or_replay() {
    use medousa_types::assistant_assignment::AssistantAssignmentStatus;
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(root.path(), PeerHandoffPolicy::default());
    let r = record.request;
    let id = &r.assignment_id;
    let ch = &r.channel;
    assert_eq!(
        store.handoff_view(ch, id).unwrap().unwrap().state,
        PeerHandoffState::AwaitingAcceptance
    );
    let mut mismatched = r.clone();
    mismatched.instructions.push('!');
    assert!(store.record_rejected_launch(&mismatched).is_err());
    store.record_rejected_launch(&r).unwrap();
    drop(store);
    let store = CoordinationStore::open(root.path()).unwrap();
    assert_eq!(
        store.pending_launch_waits(&ch.authority_id).unwrap(),
        vec![r.clone()]
    );
    assert!(store.record_peer(&binding).is_err());
    assert_eq!(
        store.claim_assignment(&r).unwrap(),
        super::super::AssignmentClaim::Existing
    );
    let state = store.handoff_view(ch, id).unwrap().unwrap();
    assert_eq!(state.state, PeerHandoffState::NotStarted);
    assert!(state.binding.is_none() && state.receipt.is_none() && state.review.is_none());
    let view = store.assistant_assignment(&ch.authority_id, id).unwrap();
    assert_eq!(view.assignment.status, AssistantAssignmentStatus::Failed);
    assert_eq!(view.event_count, 1);
    store.acknowledge_launch_wait(&r).unwrap();
    store.record_rejected_launch(&r).unwrap();
    assert!(
        store
            .pending_launch_waits(&ch.authority_id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn native_route_survives_reopen_and_conflicting_retry() {
    let root = tempfile::tempdir().unwrap();
    let route = NativeCoderRoute {
        provider: "openai-codex".into(),
        model: "sol".into(),
        response_depth_mode: "deep".into(),
        reasoning_effort: "high".into(),
        stage_routing: medousa_types::StageRoutingMatrix::default_for("openai-codex", "sol"),
    };
    let (_, record, _) = fixture_with_route(
        root.path(),
        PeerHandoffPolicy::default(),
        PeerHandoffAdmission::Delegate,
        Some(route.clone()),
    );
    let store = CoordinationStore::open(root.path()).unwrap();
    assert!(
        !store
            .record_handoff_snapshot(&record, false, Some(route.clone()))
            .unwrap()
    );
    let mut changed = route.clone();
    changed.model = "different".into();
    assert!(
        store
            .record_handoff_snapshot(&record, false, Some(changed))
            .is_err()
    );
    let request = &record.request;
    let saved = store
        .handoff_with_route(&request.channel, &request.assignment_id)
        .unwrap()
        .unwrap();
    assert_eq!(saved, (record.clone(), Some(route)));
    // An older daemon can still deserialize the unmodified public handoff.
    let path = object_path(&request.channel, "handoff", &request.assignment_id).unwrap();
    let legacy: PeerHandoffRecord = store.read(&path).unwrap();
    assert_eq!(legacy, record);
}

#[test]
fn aged_proposal_handoff_callbacks_use_the_fresh_approved_execution_window() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture_with_admission(
        root.path(),
        PeerHandoffPolicy {
            wake_on_accepted: true,
            ..Default::default()
        },
        PeerHandoffAdmission::Propose,
    );
    assert!(record.expires_at < chrono::Utc::now());
    store.claim_assignment(&record.request).unwrap();
    store.record_peer(&binding).unwrap();
    store.record_handoff_acceptance(&binding).unwrap();
    let event = store.handoff_acceptance(&record).unwrap().unwrap();
    assert_eq!(store.require_handoff_event(&event).unwrap(), record);
    store
        .revoke_assignment_grant(&binding.channel, &record.request.execution_grant_id)
        .unwrap();
    assert!(store.require_handoff_event(&event).is_err());
}

#[test]
fn staged_handoff_and_exact_grant_survive_reopen_without_dispatch_or_acceptance() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture_with_admission(
        root.path(),
        PeerHandoffPolicy::default(),
        PeerHandoffAdmission::Stage,
    );
    assert!(record.admission.requires_human_admission());
    assert!(!record.admission.dispatches_immediately());
    let grant = store
        .assignment_grant(&binding.channel, &record.request.execution_grant_id)
        .unwrap();
    assert_eq!(grant.request, record.request);
    assert_eq!(grant.expires_at, record.expires_at);
    drop(store);

    let store = CoordinationStore::open(root.path()).unwrap();
    assert_eq!(
        store
            .handoff(&binding.channel, &binding.assignment_id)
            .unwrap(),
        Some(record.clone())
    );
    assert!(!store.record_handoff(&record).unwrap());
    assert!(!store.approve_assignment(&grant).unwrap());
    store
        .require_assignment_grant(&record.request, chrono::Utc::now())
        .unwrap();
    let mut different_request = record.request.clone();
    different_request
        .instructions
        .push_str(" and unrelated work");
    assert!(
        store
            .require_assignment_grant(&different_request, chrono::Utc::now())
            .is_err()
    );
    let view = store
        .handoff_view(&binding.channel, &binding.assignment_id)
        .unwrap()
        .unwrap();
    assert_eq!(view.handoff, record);
    assert_eq!(view.state, PeerHandoffState::AwaitingAcceptance);
    assert_eq!(view.responsible_session, record.request.owner_session);
    assert!(view.binding.is_none());
    assert!(view.receipt.is_none());
    assert!(view.review.is_none());
    assert!(store.handoff_acceptance(&record).unwrap().is_none());
    // Approval alone has not even claimed the assignment for native dispatch.
    assert!(store.record_peer(&binding).is_err());
    assert!(
        store
            .peer_if_recorded(&binding.channel, &binding.assignment_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn staged_handoff_retry_cannot_change_source_policy_or_admission() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture_with_admission(
        root.path(),
        PeerHandoffPolicy::default(),
        PeerHandoffAdmission::Stage,
    );
    let mut changed = record.clone();
    changed.source.entry_id = format!("ent_{}", "d".repeat(32)).parse().unwrap();
    assert!(store.record_handoff(&changed).is_err());
    changed = record.clone();
    changed.source_digest = "sha256:other-human-turn".into();
    assert!(store.record_handoff(&changed).is_err());
    changed = record.clone();
    changed.policy.completion = HandoffCompletion::WorkerResult;
    assert!(store.record_handoff(&changed).is_err());
    for admission in [
        PeerHandoffAdmission::Delegate,
        PeerHandoffAdmission::Propose,
    ] {
        changed = record.clone();
        changed.admission = admission;
        assert!(store.record_handoff(&changed).is_err());
    }
    assert_eq!(
        store
            .handoff(&binding.channel, &binding.assignment_id)
            .unwrap(),
        Some(record.clone())
    );
    assert!(!store.record_handoff(&record).unwrap());
}

#[test]
fn staged_grant_expiry_and_revocation_cannot_be_bypassed_by_exact_replay() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture_with_admission(
        root.path(),
        PeerHandoffPolicy::default(),
        PeerHandoffAdmission::Stage,
    );
    let grant = store
        .assignment_grant(&binding.channel, &record.request.execution_grant_id)
        .unwrap();
    store
        .require_assignment_grant(
            &record.request,
            grant.expires_at - chrono::Duration::seconds(1),
        )
        .unwrap();
    assert!(
        store
            .require_assignment_grant(&record.request, grant.expires_at)
            .is_err()
    );
    assert!(
        store
            .require_assignment_grant(
                &record.request,
                grant.expires_at + chrono::Duration::seconds(1)
            )
            .is_err()
    );
    store
        .revoke_assignment_grant(&binding.channel, &record.request.execution_grant_id)
        .unwrap();
    drop(store);

    let store = CoordinationStore::open(root.path()).unwrap();
    assert!(!store.record_handoff(&record).unwrap());
    assert!(!store.approve_assignment(&grant).unwrap());
    assert!(
        store
            .require_assignment_grant(&record.request, chrono::Utc::now())
            .is_err()
    );
    // Even a later controller claim cannot turn revoked approval into custody.
    store.claim_assignment(&record.request).unwrap();
    assert!(store.record_peer(&binding).is_err());
    assert!(
        store
            .peer_if_recorded(&binding.channel, &binding.assignment_id)
            .unwrap()
            .is_none()
    );
    assert!(store.handoff_acceptance(&record).unwrap().is_none());
}

#[test]
fn existing_delegate_handoff_is_never_upgraded_to_stage_on_retry() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(root.path(), PeerHandoffPolicy::default());
    drop(store);
    let store = CoordinationStore::open(root.path()).unwrap();
    let mut staged = record.clone();
    staged.admission = PeerHandoffAdmission::Stage;
    assert!(store.record_handoff(&staged).is_err());
    assert_eq!(
        store
            .handoff(&binding.channel, &binding.assignment_id)
            .unwrap(),
        Some(record.clone())
    );
    assert_eq!(record.admission, PeerHandoffAdmission::Delegate);
    assert!(!store.record_handoff(&record).unwrap());
}

fn terminal(store: &CoordinationStore, binding: &ExternalPeerAssignmentBinding) -> OwnerEvent {
    let receipt = ExternalPeerAssignmentReceipt {
        receipt_id: super::super::intake::terminal_receipt_id(binding),
        binding: binding.clone(),
        outcome: PeerAssignmentOutcome::Completed,
        result: "Completed; no review needed!".into(),
    };
    store.observe_receipt_once(&receipt).unwrap();
    store.peer_owner_event(&receipt).unwrap()
}
#[test]
fn worker_completion_cannot_waive_sender_review_and_only_sender_can_accept() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(root.path(), PeerHandoffPolicy::default());
    store.record_peer(&binding).unwrap();
    store.record_handoff_acceptance(&binding).unwrap();
    let event = terminal(&store, &binding);
    let view = store
        .handoff_view(&binding.channel, &binding.assignment_id)
        .unwrap()
        .unwrap();
    assert_eq!(view.state, PeerHandoffState::AwaitingSenderReview);
    let assignment_status = || {
        store
            .assistant_assignment(&binding.channel.authority_id, &binding.assignment_id)
            .unwrap()
            .assignment
            .status
    };
    assert_eq!(
        assignment_status(),
        medousa_types::assistant_assignment::AssistantAssignmentStatus::AwaitingReview
    );
    assert_eq!(view.responsible_session, record.request.owner_session);
    let OwnerEventPayload::AssignmentTerminal { receipt, .. } = event.payload else {
        unreachable!()
    };
    let decision = PeerHandoffReview {
        reviewed_at: None,
        receipt_id: receipt.receipt_id,
        verdict: PeerHandoffVerdict::Accept,
        reason: "Checked the result".into(),
        sender_session: record.request.owner_session.clone(),
        turn_id: "sender-review".into(),
    };
    assert!(
        store
            .review_handoff(
                &binding.channel,
                &binding.assignment_id,
                &binding.execution_session,
                "owner",
                &decision
            )
            .is_err()
    );
    assert!(
        store
            .review_handoff(
                &binding.channel,
                &binding.assignment_id,
                &record.request.owner_session,
                "other-owner",
                &decision
            )
            .is_err()
    );
    store
        .review_handoff(
            &binding.channel,
            &binding.assignment_id,
            &record.request.owner_session,
            "owner",
            &decision,
        )
        .unwrap();
    let mut repeated = decision.clone();
    repeated.reason = "Verified again".into();
    repeated.turn_id = "later".into();
    assert!(
        !store
            .review_handoff(
                &binding.channel,
                &binding.assignment_id,
                &record.request.owner_session,
                "owner",
                &repeated
            )
            .unwrap()
    );
    assert_eq!(
        store
            .handoff_view(&binding.channel, &binding.assignment_id)
            .unwrap()
            .unwrap()
            .review
            .unwrap(),
        decision
    );
    assert!(store.record_rejected_launch(&record.request).is_err());
    assert_eq!(
        store
            .handoff_view(&binding.channel, &binding.assignment_id)
            .unwrap()
            .unwrap()
            .state,
        PeerHandoffState::Accepted
    );
    assert_eq!(
        assignment_status(),
        medousa_types::assistant_assignment::AssistantAssignmentStatus::Completed
    );
}
#[test]
fn legacy_transfer_keeps_the_sender_responsible_before_and_after_worker_admission() {
    let root = tempfile::tempdir().unwrap();
    let policy = PeerHandoffPolicy {
        responsibility: HandoffResponsibility::Transfer,
        completion: HandoffCompletion::WorkerResult,
        wake_on_accepted: false,
        wake_on_terminal: false,
        ..Default::default()
    };
    let (store, record, binding) = fixture(root.path(), policy);
    store.record_peer(&binding).unwrap();
    assert_eq!(
        store
            .handoff_view(&binding.channel, &binding.assignment_id)
            .unwrap()
            .unwrap()
            .responsible_session,
        record.request.owner_session
    );
    store.record_handoff_acceptance(&binding).unwrap();
    let event = store.handoff_acceptance(&record).unwrap().unwrap();
    assert!(store.require_handoff_event(&event).is_err());
    assert_eq!(
        store
            .handoff_view(&binding.channel, &binding.assignment_id)
            .unwrap()
            .unwrap()
            .responsible_session,
        record.request.owner_session
    );
    terminal(&store, &binding);
    assert_eq!(
        store
            .handoff_view(&binding.channel, &binding.assignment_id)
            .unwrap()
            .unwrap()
            .state,
        PeerHandoffState::AwaitingSenderReview
    );
}
#[test]
fn silent_handoffs_return_to_the_origin_and_reconcile_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(
        root.path(),
        PeerHandoffPolicy {
            contact: WorkContactPreference::Silent,
            ..Default::default()
        },
    );
    store.record_peer(&binding).unwrap();
    store.record_handoff_acceptance(&binding).unwrap();
    let event = terminal(&store, &binding);
    // Upgrade an old flat store after the Coder finished but before owner intake.
    drop(store);
    std::fs::remove_dir_all(root.path().join("pending-owner-v1")).unwrap();
    for i in 0..10_001 {
        std::fs::File::create(root.path().join(format!("c1-{i:064x}.json"))).unwrap();
    }
    let store = CoordinationStore::open(root.path()).unwrap();
    let recovered = store
        .pending_local_owner_events(&binding.channel.authority_id, "local", 1, None)
        .unwrap();
    assert_eq!(recovered, vec![event.clone()]);
    let cursor = super::super::owner_inbox::owner_event_cursor_key(&event);
    assert!(
        store
            .pending_local_owner_events(&binding.channel.authority_id, "local", 1, Some(&cursor))
            .unwrap()
            .is_empty()
    );
    let session = CoordinationStore::handoff_wake_session(&record).unwrap();
    assert_eq!(session, record.request.owner_session);
    let lease = store.try_handoff_event_lease(&event).unwrap().unwrap();
    assert!(store.try_handoff_event_lease(&event).unwrap().is_none());
    let OwnerEventIntakeClaim::Started(attempt) =
        store.begin_handoff_event(&event, &lease).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        store.handoff_for_wake(&session, &attempt.turn_id).unwrap(),
        record
    );
    assert!(
        store
            .handoff_for_wake(&record.request.execution_session, &attempt.turn_id)
            .is_err()
    );
    drop(lease);
    drop(store);
    let store = CoordinationStore::open(root.path()).unwrap();
    let lease = store.try_handoff_event_lease(&event).unwrap().unwrap();
    assert_eq!(
        store.begin_handoff_event(&event, &lease).unwrap(),
        OwnerEventIntakeClaim::Unresolved(attempt.clone())
    );
    let ack = OwnerEventIntakeAcknowledgment {
        intake: attempt,
        decision: medousa_types::TranscriptEntryRef {
            session,
            entry_id: format!("ent_{}", "d".repeat(32)).parse().unwrap(),
            entry_seq: 1,
        },
        decision_digest: "sha256:decision".into(),
        command_refs: vec![],
        terminal_delivery_ref: None,
    };
    store.acknowledge_handoff_event(&ack, &lease).unwrap();
    assert!(matches!(
        store.begin_handoff_event(&event, &lease).unwrap(),
        OwnerEventIntakeClaim::Consumed(_)
    ));
    assert!(
        !store
            .pending_local_owner_events(&binding.channel.authority_id, "local", 10, None)
            .unwrap()
            .iter()
            .any(|e| e.event_id == event.event_id)
    );
    let view = store
        .list_owner_events(&binding.channel.authority_id, "owner", 10, None)
        .unwrap()
        .into_iter()
        .find(|v| v.event.event_id == event.event_id)
        .unwrap();
    assert_eq!(view.status, OwnerEventStatus::Consumed);
}
#[test]
fn handoff_retry_cannot_change_review_policy_or_sender_and_revocation_blocks_wakes() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(
        root.path(),
        PeerHandoffPolicy {
            wake_on_accepted: true,
            ..Default::default()
        },
    );
    assert!(!store.record_handoff(&record).unwrap());
    let mut changed = record.clone();
    changed.policy.completion = HandoffCompletion::WorkerResult;
    assert!(store.record_handoff(&changed).is_err());
    changed = record.clone();
    changed.source.session = binding.execution_session.clone();
    assert!(store.record_handoff(&changed).is_err());
    store.record_peer(&binding).unwrap();
    store.record_handoff_acceptance(&binding).unwrap();
    let event = store.handoff_acceptance(&record).unwrap().unwrap();
    store
        .revoke_assignment_grant(&binding.channel, &record.request.execution_grant_id)
        .unwrap();
    assert!(store.try_handoff_event_lease(&event).is_err());
}

#[test]
fn only_definitively_rejected_attempts_can_retry_and_stale_turns_cannot_reenter() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(
        root.path(),
        PeerHandoffPolicy {
            wake_on_accepted: true,
            ..Default::default()
        },
    );
    store.record_peer(&binding).unwrap();
    store.record_handoff_acceptance(&binding).unwrap();
    let event = store.handoff_acceptance(&record).unwrap().unwrap();
    let lease = store.try_handoff_event_lease(&event).unwrap().unwrap();
    let OwnerEventIntakeClaim::Started(first) = store.begin_handoff_event(&event, &lease).unwrap()
    else {
        panic!()
    };
    store.reject_handoff_event(&first, &lease).unwrap();
    let session = CoordinationStore::handoff_wake_session(&record).unwrap();
    assert!(store.handoff_for_wake(&session, &first.turn_id).is_err());
    let OwnerEventIntakeClaim::Started(second) = store.begin_handoff_event(&event, &lease).unwrap()
    else {
        panic!()
    };
    assert_eq!(second.attempt, 1);
    assert_ne!(second.turn_id, first.turn_id);
    assert!(store.handoff_for_wake(&session, &second.turn_id).is_ok());
    // Losing the ticket is unresolved custody, never a reason to issue a third turn.
    assert!(matches!(
        store.begin_handoff_event(&event, &lease).unwrap(),
        OwnerEventIntakeClaim::Unresolved(_)
    ));
}

#[test]
fn concurrent_acceptance_keeps_one_event_and_reviews_keep_the_first_attribution() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(root.path(), PeerHandoffPolicy::default());
    store.record_peer(&binding).unwrap();
    let store = std::sync::Arc::new(store);
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let store = store.clone();
            let binding = binding.clone();
            std::thread::spawn(move || store.record_handoff_acceptance(&binding).unwrap())
        })
        .collect();
    assert_eq!(
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|created| *created)
            .count(),
        1
    );
    let event = terminal(&store, &binding);
    let OwnerEventPayload::AssignmentTerminal { receipt, .. } = event.payload else {
        panic!()
    };
    let mut review = PeerHandoffReview {
        reviewed_at: None,
        receipt_id: receipt.receipt_id,
        verdict: PeerHandoffVerdict::ChangesRequested,
        reason: "Missing checks".into(),
        sender_session: record.request.owner_session.clone(),
        turn_id: "first".into(),
    };
    store
        .review_handoff(
            &binding.channel,
            &binding.assignment_id,
            &record.request.owner_session,
            "owner",
            &review,
        )
        .unwrap();
    review.turn_id = "retry".into();
    assert!(
        !store
            .review_handoff(
                &binding.channel,
                &binding.assignment_id,
                &record.request.owner_session,
                "owner",
                &review
            )
            .unwrap()
    );
    review.verdict = PeerHandoffVerdict::Accept;
    review.reason = "Verified the revisions".into();
    assert!(
        store
            .review_handoff(
                &binding.channel,
                &binding.assignment_id,
                &record.request.owner_session,
                "owner",
                &review
            )
            .unwrap()
    );
    let view = store
        .handoff_view(&binding.channel, &binding.assignment_id)
        .unwrap()
        .unwrap();
    assert_eq!(view.state, PeerHandoffState::Accepted);
    assert_eq!(view.review.unwrap().turn_id, "retry");
    review.reason = "A second verification of the same acceptance".into();
    review.turn_id = "later".into();
    assert!(
        !store
            .review_handoff(
                &binding.channel,
                &binding.assignment_id,
                &record.request.owner_session,
                "owner",
                &review
            )
            .unwrap()
    );
    let saved = store
        .handoff_view(&binding.channel, &binding.assignment_id)
        .unwrap()
        .unwrap()
        .review
        .unwrap();
    assert_eq!(saved.turn_id, "retry");
    assert_eq!(saved.reason, "Verified the revisions");
    let events = store
        .assistant_assignment_events(
            &binding.channel.authority_id,
            &binding.assignment_id,
            10,
            None,
        )
        .unwrap();
    use medousa_types::assistant_assignment::AssistantAssignmentStatus as Status;
    let returned = events
        .iter()
        .find(|event| event.native_sequence == 2)
        .unwrap();
    assert_eq!(returned.status, Status::AwaitingReview);
    let reviewed: Vec<_> = events
        .iter()
        .filter(|event| event.native_sequence > 2)
        .map(|event| (event.status, event.actor_id.as_str()))
        .collect();
    let sender = record.request.owner_session.session_id.as_str();
    assert_eq!(
        reviewed,
        [
            (Status::ChangesRequested, sender),
            (Status::Completed, sender)
        ]
    );
}

#[test]
fn inbox_metadata_stays_compact_even_when_a_worker_returns_a_large_result() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, binding) = fixture(root.path(), PeerHandoffPolicy::default());
    store.record_peer(&binding).unwrap();
    let receipt = ExternalPeerAssignmentReceipt {
        receipt_id: super::super::intake::terminal_receipt_id(&binding),
        binding: binding.clone(),
        outcome: PeerAssignmentOutcome::Completed,
        result: "z".repeat(32 * 1024),
    };
    store.observe_receipt_once(&receipt).unwrap();
    let summary = store
        .handoff_summary(&binding.channel, &binding.assignment_id)
        .unwrap()
        .unwrap();
    assert_eq!(summary.policy, record.policy);
    assert_eq!(summary.state, PeerHandoffState::AwaitingSenderReview);
    assert!(serde_json::to_vec(&summary).unwrap().len() < 1024);
    drop(store);
    let reopened = CoordinationStore::open(root.path()).unwrap();
    assert_eq!(
        reopened
            .handoff_summary(&binding.channel, &binding.assignment_id)
            .unwrap(),
        Some(summary)
    );
}

#[test]
fn inference_is_immutable_survives_restart_and_requires_the_original_assignment() {
    let root = tempfile::tempdir().unwrap();
    let (store, record, _) = fixture(root.path(), PeerHandoffPolicy::default());
    let r = &record.request;
    let json = serde_json::to_value(r).unwrap();
    assert!(json.get("model").is_none() && json.get("reasoning_effort").is_none());
    let settings = PeerInference {
        provider: Some("openai-codex".into()),
        model: Some("worker".into()),
        reasoning_effort: Some("medium".into()),
    };
    store.record_peer_inference(r, &settings).unwrap();
    store.record_peer_inference(r, &settings).unwrap();
    let mut changed = r.clone();
    changed.model = Some("another".into());
    assert!(store.record_peer_inference(&changed, &settings).is_err());
    assert!(store.claim_assignment(&changed).is_err());
    let mut other = settings.clone();
    other.reasoning_effort = Some("low".into());
    assert!(store.record_peer_inference(r, &other).is_err());
    drop(store);
    let reopened = CoordinationStore::open(root.path()).unwrap();
    assert_eq!(
        reopened
            .peer_inference(&r.channel, &r.assignment_id)
            .unwrap(),
        Some(settings)
    );
}

#[test]
fn adoption_cannot_change_an_existing_external_model_or_effort() {
    let root = tempfile::tempdir().unwrap();
    let (_, record, _) = fixture(root.path(), PeerHandoffPolicy::default());
    let mut request = record.request;
    request.target.runtime = ExternalPeerRuntime::Codex;
    request.existing_agent_session_id = Some("active".into());
    assert!(crate::coordination::validate_assignment_request(&request).is_ok());
    request.model = Some("other".into());
    assert!(crate::coordination::validate_assignment_request(&request).is_err());
    request.model = None;
    request.reasoning_effort = Some("high".into());
    assert!(crate::coordination::validate_assignment_request(&request).is_err());
    request.existing_agent_session_id = None;
    assert!(crate::coordination::validate_assignment_request(&request).is_ok());
    request.model = Some("bad\nvalue".into());
    assert!(crate::coordination::validate_assignment_request(&request).is_err());
}
