//! Native handoff admission from the originating turn and its committed source.
//! The model supplies intent, never approval.
use super::*;
use crate::agent_runtime::execution_context::TurnExecutionContext;
use medousa_types::{TranscriptEntry, TranscriptEntryRef, work_handoff::*};

#[derive(Debug)]
pub(crate) struct LaunchRejected(pub String);

impl std::fmt::Display for LaunchRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for LaunchRejected {}

pub(super) fn require_launchable_work(
    runtime: ExternalPeerRuntime,
    state: medousa_forge::model::WorkState,
) -> Result<()> {
    use medousa_forge::model::WorkState;
    if matches!(state, WorkState::Ready | WorkState::Executing)
        || (runtime == ExternalPeerRuntime::Medousa && state == WorkState::AwaitingReview)
    {
        return Ok(());
    }
    Err(LaunchRejected(format!(
        "Forge work is {state}. No agent started. Select ready or executing work in the authorized project before retrying."
    )).into())
}

fn source_for_admission<'a>(
    entries: &'a [TranscriptEntry],
    execution: &medousa_types::ExecutionRef,
    direct: bool,
    after: u64,
    through: u64,
) -> Result<&'a TranscriptEntry> {
    entries.iter().rev().find(|entry| entry.turn.role == "user" && entry.entry_seq > after
        && entry.entry_seq <= through && (!direct || entry.caused_by.as_ref() == Some(execution)))
        .ok_or_else(|| anyhow::anyhow!("direct delegation requires this admitted human request in its committed context; use a proposal for recommendations"))
}
/// Advertise the same turn-level gate that runs before proposal creation.
/// Source, project and assignment checks still apply to every request.
pub(super) fn handoff_admissions(principal: &RequestPrincipal) -> &'static [PeerHandoffAdmission] {
    use PeerHandoffAdmission::{Delegate, Propose, Stage};
    if principal.capabilities().contains(Capability::AdminExecute) {
        &[Delegate, Stage, Propose]
    } else {
        &[Propose]
    }
}

fn require_handoff_admission(
    principal: &RequestPrincipal,
    admission: PeerHandoffAdmission,
) -> Result<()> {
    if handoff_admissions(principal).contains(&admission) {
        return Ok(());
    }
    // No proposal, grant or dispatch has been attempted by this call. Never
    // extend this classification to errors after admission or to prior calls.
    let guidance = if principal.kind() == PrincipalKind::Continuation {
        "This callback cannot delegate or stage work. Leave running agents alone. Defer any follow-up to a verified work-unit callback or the next authorized user turn. Do not retry in this turn or ask the user to verify this rejection."
    } else {
        "This turn cannot delegate or stage work. Use admission=propose only for a recommendation that needs approval."
    };
    Err(LaunchRejected(format!("This call admitted no assignment. {guidance}")).into())
}

impl LocalPeerDispatcher {
    pub(super) async fn accept_handoff(
        &self,
        binding: &ExternalPeerAssignmentBinding,
    ) -> Result<()> {
        let saved = binding.clone();
        self.stored(move |store| store.record_handoff_acceptance(&saved))
            .await?;
        self.wake.notify_one();
        Ok(())
    }
    pub async fn handoff_for_turn(
        &self,
        turn: &TurnExecutionContext,
        mut input: PeerHandoffIntent,
    ) -> Result<serde_json::Value> {
        if turn.cancellation().is_cancelled() {
            bail!("cancelled owner turn cannot delegate");
        }
        require_handoff_admission(turn.principal(), input.admission)?;
        let session_title = input
            .session_title
            .take()
            .map(|title| title.trim().to_string());
        if session_title.as_ref().is_some_and(|title| {
            title.is_empty() || title.len() > 160 || title.chars().any(char::is_control)
        }) {
            bail!("session_title must be 1–160 bytes without control characters");
        }
        // Accept legacy policy input while keeping final say with the assigning chat.
        input.handoff.wake_on_terminal = true;
        input.handoff.completion = HandoffCompletion::SenderReview;
        input.handoff.responsibility = HandoffResponsibility::Retain;
        let direct = input.admission.requires_human_admission();
        let dispatch_now = input.admission.dispatches_immediately();
        let owner = turn
            .principal()
            .profile_id()
            .or(turn.legacy_scope().identity_user_id.as_deref())
            .filter(|owner| !owner.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("handoff requires a frozen owner"))?
            .to_string();
        let principal = RequestPrincipal::worker(owner.clone());
        let session_id = SessionId::parse(turn.session_id().as_str())?;
        let execution = crate::workshop_authority::execution_ref(
            session_id.as_str(),
            turn.owner_request_turn(),
        )
        .map_err(anyhow::Error::msg)?;
        let source_session = session_id.clone();
        let source_owner = owner.clone();
        let after = input.after_entry_seq;
        let through = input.through_entry_seq;
        let (source, source_digest) = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    if !crate::session_catalog::session_visible_to_profile(
                        source_session.as_str(),
                        &source_owner,
                    ) {
                        bail!("handoff source is not visible")
                    }
                    let entries = crate::session_store::get_session_store()
                        .load_transcript_entries(&source_session);
                    let (first, last) = if direct {
                        (0, u64::MAX)
                    } else {
                        (after, through)
                    };
                    let entry = source_for_admission(&entries, &execution, direct, first, last)?;
                    if crate::session_store::transcript_content_digest(&entry.turn)?
                        != entry.content_digest
                    {
                        bail!("source digest mismatch")
                    }
                    Ok((
                        TranscriptEntryRef {
                            session: SessionRef {
                                authority_id: execution.authority_id,
                                session_id: source_session,
                            },
                            entry_id: entry.entry_id.clone(),
                            entry_seq: entry.entry_seq,
                        },
                        entry.content_digest.clone(),
                    ))
                })())
            })
            .await??;
        let default_unit = format!(
            "assistant-{:x}",
            Sha256::digest(serde_json::to_vec(&source)?)
        );
        if !dispatch_now && input.work_unit_id.is_some() {
            bail!(
                "work_unit_id applies to direct assignments; staged work selects its unit in work.coordinate"
            );
        }
        let requested_unit = input.work_unit_id;
        let proposal = self
            .compile_proposal_for_turn(
                &principal,
                session_id,
                PeerProposalIntent {
                    request_key: input.request_key,
                    runtime: input.runtime,
                    model: input.model,
                    reasoning_effort: input.reasoning_effort,
                    forge_work_id: Some(input.forge_work_id),
                    instructions: input.instructions,
                    after_entry_seq: after,
                    through_entry_seq: through,
                    continue_owner: false,
                    existing_agent_session_id: input.existing_agent_session_id,
                },
                chrono::Duration::hours(24),
                Some(input.admission),
                Some(turn.route()),
            )
            .await?;
        let work_unit_id = if dispatch_now && requested_unit.is_none() {
            let origin = source.session.clone();
            let turn_id = turn.owner_request_turn().to_owned();
            let owner = owner.clone();
            let existing = self
                .work_io(move |_, work, _| work.assistant_unit_for_turn(&owner, &origin, &turn_id))
                .await?;
            Some(existing.unwrap_or(default_unit))
        } else {
            requested_unit.clone()
        };
        let mut record = PeerHandoffRecord {
            work_unit_id,
            request: proposal.request.clone(),
            origin_turn: Some(turn.owner_request_turn().to_owned()),
            session_title,
            policy: input.handoff,
            admission: input.admission,
            source,
            source_digest,
            sender_bot_id: turn.bot_identity().map(|bot| bot.bot_id().clone()),
            // The expiry belongs to this exact assignment.
            expires_at: proposal.expires_at,
        };
        if turn.cancellation().is_cancelled() {
            bail!("cancelled owner turn cannot admit a handoff");
        }
        let route = (record.request.target.runtime == ExternalPeerRuntime::Medousa
            && record.request.target.execution_runtime_id == self.local_runtime_id)
            .then(|| {
                let mut route = turn
                    .route()
                    .native_coder_route(&turn.legacy_scope().response_depth_mode);
                inference::apply_native(
                    &mut route,
                    record.request.model.as_deref(),
                    record.request.reasoning_effort.as_deref(),
                );
                route
            });
        let saved = record.clone();
        let store = self.store.clone();
        let explicit_unit = requested_unit.clone();
        let forge = self.state.forge.clone();
        let preflight = dispatch_now && route.is_some();
        let execution_class = if preflight {
            ExecutionClass::RepositoryMetadata
        } else {
            ExecutionClass::StoreIo
        };
        record = self
            .state
            .forge_execution
            .run(execution_class, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    let mut saved = saved;
                    if let Some(previous) =
                        store.handoff(&saved.request.channel, &saved.request.assignment_id)?
                    {
                        // A retry in a later human turn keeps the original source authorization.
                        if explicit_unit.is_some() && explicit_unit != previous.work_unit_id {
                            bail!("handoff retry changed its work unit")
                        }
                        saved.work_unit_id = previous.work_unit_id.clone();
                        saved.origin_turn = previous.origin_turn.clone();
                        saved.source = previous.source.clone();
                        saved.source_digest = previous.source_digest.clone();
                        saved.expires_at = previous.expires_at;
                        saved.policy.responsibility = previous.policy.responsibility;
                        saved.policy.completion = previous.policy.completion;
                        saved.policy.wake_on_terminal = previous.policy.wake_on_terminal;
                        if saved != previous {
                            bail!("handoff retry changed its immutable policy or sender")
                        }
                        return Ok(previous);
                    }
                    // Reject before binding an assignment or scheduling a callback.
                    // Existing handoffs above must remain retrievable even after drift.
                    if preflight {
                        let item = forge.load(&medousa_forge::model::WorkId::from(saved.request.forge_work_id.clone()))?;
                        crate::agent_runtime::coder_mode::preflight_attached_workspace(&forge, &item)
                            .map_err(|error| LaunchRejected(format!(
                                "Attached Coder workspace is unavailable. No assignment started. Repair the checkout before dispatching another Coder for this work. {error}"
                            )))?;
                    }
                    store.record_handoff_snapshot(&saved, direct, route)?;
                    Ok(saved)
                })())
            })
            .await??;
        if direct {
            if turn.cancellation().is_cancelled() {
                bail!("cancelled owner turn cannot start delegation");
            }
            if record.work_unit_id.is_some() {
                let saved = record.clone();
                self.work_io(move |_, work, _| work.bind_assistant_assignment(&saved))
                    .await?;
            }
            // The original human admission and project bind this exact grant.
            self.hydrate(&principal, &record.request, false).await?;
            let store = self.store.clone();
            let saved = record.clone();
            let proposal_id = proposal.proposal_id.clone();
            self.state
                .forge_execution
                .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                    Ok((|| -> Result<()> {
                        if saved.expires_at <= Utc::now() {
                            bail!("delegation admission expired")
                        }
                        store.decide_proposal(
                            &saved.request.channel,
                            &PeerProposalDecision {
                                proposal_id,
                                owner_principal_id: saved.request.owner_principal_id.clone(),
                                approved: true,
                            },
                        )?;
                        store.approve_assignment(&ExternalPeerAssignmentGrant {
                            request: saved.request,
                            expires_at: saved.expires_at,
                        })?;
                        Ok(())
                    })())
                })
                .await??;
            if dispatch_now {
                self.handoff_wait(&record.request).await?;
                if let Err(error) = self.dispatch(&principal, &record.request).await {
                    if error.is::<LaunchRejected>() {
                        // The adapter proved no assignment prompt was sent.
                        // Retain the claim and settle the wait before allowing correction.
                        let request = record.request.clone();
                        self.stored(move |store| store.record_rejected_launch(&request))
                            .await?;
                        self.settle_rejected_launch(&record.request).await?;
                        return Err(LaunchRejected(format!(
                            "{error}. No worker ran. Inspect assignment {} and use a fresh key for corrected work.",
                            record.request.assignment_id
                        )).into());
                    }
                    return Err(error);
                }
                self.wake.notify_one();
            }
        }
        if dispatch_now {
            let channel = record.request.channel.clone();
            let id = record.request.assignment_id.clone();
            let inference = self
                .stored(move |store| store.peer_inference(&channel, &id))
                .await?;
            return Ok(
                serde_json::json!({"status": "accepted", "runtime": record.request.target.runtime, "inference": inference, "work_unit_id": record.work_unit_id, "request_id": record.request.assignment_id,
                "channel": record.request.channel, "session_id": record.request.execution_session.session_id,
                "session": record.request.execution_session, "proposal_id": proposal.proposal_id}),
            );
        }
        let store = self.store.clone();
        self.state.forge_execution.run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
            Ok((|| -> Result<_> {
                let view = store.handoff_view(&record.request.channel, &record.request.assignment_id)?;
                Ok(serde_json::json!({ "admission": record.admission, "proposal": proposal, "handoff": view,
                    "request_id": record.request.assignment_id, "session": record.request.execution_session,
                    "status": if direct { "staged" } else { "proposed" },
                    "next_action": if direct && !dispatch_now { Some("Register this exact proposal with work.coordinate before dispatch; admit the other requested stages within this authorized project.") } else { None } }))
            })())
        }).await?
    }
    pub async fn review_handoff_for_turn(
        &self,
        turn: &TurnExecutionContext,
        input: PeerHandoffReviewInput,
    ) -> Result<serde_json::Value> {
        let owner = turn
            .principal()
            .profile_id()
            .or(turn.legacy_scope().identity_user_id.as_deref())
            .ok_or_else(|| anyhow::anyhow!("handoff review requires a frozen owner"))?
            .to_string();
        if !matches!(
            turn.principal().kind(),
            PrincipalKind::LocalApp
                | PrincipalKind::Root
                | PrincipalKind::Portal
                | PrincipalKind::Continuation
        ) || !turn
            .principal()
            .capabilities()
            .contains(Capability::ContentWrite)
        {
            bail!("handoff review requires the assigning Assistant")
        }
        let session = SessionRef {
            authority_id: crate::workshop_authority::current()
                .map_err(anyhow::Error::msg)?
                .clone(),
            session_id: SessionId::parse(turn.session_id().as_str())?,
        };
        let bot_id = turn.bot_identity().map(|bot| bot.bot_id().clone());
        let decision = PeerHandoffReview {
            reviewed_at: Some(chrono::Utc::now()),
            receipt_id: input.receipt_id,
            verdict: input.verdict,
            reason: input.reason,
            sender_session: session.clone(),
            turn_id: turn.turn_id().to_string(),
        };
        let store = self.store.clone();
        self.state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    if let Some(record) = store.handoff(&input.channel, &input.assignment_id)?
                        && record.sender_bot_id != bot_id
                    {
                        bail!("review requires the originating sender Bot");
                    }
                    if !crate::session_catalog::session_visible_to_profile(
                        session.session_id.as_str(),
                        &owner,
                    ) {
                        bail!("sender session no longer visible")
                    }
                    store.review_handoff(
                        &input.channel,
                        &input.assignment_id,
                        &session,
                        &owner,
                        &decision,
                    )?;
                    if let Some(view) = store.handoff_view(&input.channel, &input.assignment_id)? {
                        let mut response = serde_json::to_value(&view)?;
                        if view.handoff.work_unit_id.is_some() {
                            let projection = store.project_handoff_review(&input.channel, &input.assignment_id, |record, review| {
                                crate::daemon::work_units::local_work_unit_host()
                                    .ok_or_else(|| anyhow::anyhow!("work unit host unavailable"))?
                                    .publish_assignment_review(record, review)
                            });
                            response["work_unit_projection"] = match projection {
                                Ok(()) => "recorded".into(),
                                Err(error) => {
                                    tracing::warn!(%error, assignment = %input.assignment_id, "review saved; Work Unit publication queued");
                                    super::host::wake_work_coordinator();
                                    "pending".into()
                                }
                            };
                        }
                        Ok(response)
                    } else {
                        Ok(serde_json::to_value(store.assistant_assignment(
                            &input.channel.authority_id,
                            &input.assignment_id,
                        )?)?)
                    }
                })())
            })
            .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_checks_match_runtime_workspace_rules() {
        use medousa_forge::model::WorkState::*;
        for state in [Ready, Executing] {
            require_launchable_work(ExternalPeerRuntime::Codex, state).unwrap();
        }
        for state in [Accepted, Draft, Provisioning, AwaitingReview, Failed] {
            assert!(
                require_launchable_work(ExternalPeerRuntime::Codex, state)
                    .unwrap_err()
                    .is::<LaunchRejected>()
            );
        }
        require_launchable_work(ExternalPeerRuntime::Medousa, AwaitingReview).unwrap();
    }

    #[test]
    fn direct_admission_requires_this_turns_committed_human_request() {
        let execution = medousa_types::ExecutionRef {
            authority_id: format!("auth_{}", "a".repeat(64)).parse().unwrap(),
            session_id: "ses_sender".parse().unwrap(),
            execution_id: medousa_types::ExecutionId::parse("human-turn").unwrap(),
        };
        let human = TranscriptEntry {
            entry_id: format!("ent_{}", "b".repeat(32)).parse().unwrap(),
            entry_seq: 2,
            caused_by: Some(execution.clone()),
            source: None,
            content_digest: "digest".into(),
            turn: medousa_types::ConversationTurn::plain(
                "user",
                "Send this work".into(),
                Utc::now(),
                vec![],
                None,
            ),
        };
        assert!(source_for_admission(std::slice::from_ref(&human), &execution, true, 1, 2).is_ok());
        let mut later = human.clone();
        later.entry_seq = 3;
        later.caused_by.as_mut().unwrap().execution_id =
            medousa_types::ExecutionId::parse("later-human-turn").unwrap();
        // Callback admission uses the saved originating execution, even if a
        // newer user message arrived while the worker was running.
        let entries = [human.clone(), later.clone()];
        assert_eq!(
            source_for_admission(&entries, &execution, true, 0, u64::MAX)
                .unwrap()
                .entry_seq,
            human.entry_seq,
        );
        assert!(source_for_admission(&[later], &execution, true, 0, u64::MAX).is_err());
        assert!(
            source_for_admission(std::slice::from_ref(&human), &execution, true, 2, 3).is_err()
        );
        let mut changed = human.clone();
        changed.caused_by.as_mut().unwrap().execution_id =
            medousa_types::ExecutionId::parse("earlier-turn").unwrap();
        assert!(source_for_admission(&[changed.clone()], &execution, true, 0, 2).is_err());
        assert!(source_for_admission(&[changed], &execution, false, 0, 2).is_ok());
        changed = human.clone();
        changed.turn.role = "assistant".into();
        assert!(source_for_admission(&[changed], &execution, true, 0, 2).is_err());
        changed = human;
        changed.caused_by = None;
        assert!(source_for_admission(&[changed], &execution, true, 0, 2).is_err());
    }
    #[test]
    fn deferred_stages_require_operator_admission_and_do_not_dispatch() {
        assert!(PeerHandoffAdmission::Stage.requires_human_admission());
        assert!(!PeerHandoffAdmission::Stage.dispatches_immediately());
        assert!(PeerHandoffAdmission::Delegate.requires_human_admission());
        assert!(PeerHandoffAdmission::Delegate.dispatches_immediately());
        assert!(!PeerHandoffAdmission::Propose.requires_human_admission());
        assert!(!PeerHandoffAdmission::Propose.dispatches_immediately());
        let intent: PeerHandoffIntent = serde_json::from_value(serde_json::json!({
            "request_key":"review-stage", "instructions":"Review the exact executor output",
            "forge_work_id":"work-1", "after_entry_seq":0, "through_entry_seq":2,
            "admission":"stage"
        }))
        .unwrap();
        assert_eq!(intent.admission, PeerHandoffAdmission::Stage);
        // Test the very same admission guard used before any native effect.
        let callback = RequestPrincipal::continuation("owner");
        assert!(require_handoff_admission(&callback, PeerHandoffAdmission::Stage).is_err());
        assert!(require_handoff_admission(&callback, PeerHandoffAdmission::Delegate).is_err());
        assert!(!callback.capabilities().contains(Capability::AdminExecute));
        let worker = RequestPrincipal::worker("owner");
        assert!(require_handoff_admission(&worker, PeerHandoffAdmission::Stage).is_err());
        assert!(require_handoff_admission(&worker, PeerHandoffAdmission::Delegate).is_err());
        assert!(require_handoff_admission(&worker, PeerHandoffAdmission::Propose).is_ok());
        let operator = RequestPrincipal::local_app(
            std::sync::Arc::from("test-operator"),
            crate::request_principal::TransportClass::Loopback,
        );
        assert!(require_handoff_admission(&operator, PeerHandoffAdmission::Stage).is_ok());
    }

    #[tokio::test]
    async fn inbox_handoff_defers_without_replaying_or_granting_authority() {
        use crate::coordination_tools::handoff_error;
        use PeerHandoffAdmission::{Delegate, Propose, Stage};
        use medousa_runtime::tool_loop::{CheckedToolOutput, checked_tool_call};

        let inbox = RequestPrincipal::continuation("owner");
        assert_eq!(handoff_admissions(&inbox), &[Propose]);
        assert!(require_handoff_admission(&inbox, Propose).is_ok());
        for admission in [Delegate, Stage] {
            let outcome = checked_tool_call("cognition_peer_handoff", async {
                require_handoff_admission(&inbox, admission).map_err(handoff_error)?;
                panic!("an ordinary inbox message reached dispatch")
            })
            .await
            .unwrap();
            let CheckedToolOutput::Rejected(value) = outcome else {
                panic!("the model must receive a proven pre-dispatch rejection")
            };
            assert_eq!(value["recoverable"], true);
            let message = value["error"].as_str().unwrap();
            assert!(message.contains("admitted no assignment"));
            assert!(message.contains("Defer"));
            assert!(message.contains("Do not retry in this turn"));
        }

        // Losing a receipt after dispatch is still uncertain, even with the
        // exact same text. Only the typed admission error carries proof.
        let text = require_handoff_admission(&inbox, Delegate)
            .unwrap_err()
            .to_string();
        assert!(
            checked_tool_call("cognition_peer_handoff", async {
                Err(handoff_error(anyhow::Error::msg(text)))
            })
            .await
            .is_err()
        );
        assert!(!inbox.capabilities().contains(Capability::AdminExecute));
        let owner = RequestPrincipal::local_app(
            std::sync::Arc::from("test-operator"),
            crate::request_principal::TransportClass::Loopback,
        );
        for admission in [Delegate, Stage] {
            assert!(handoff_admissions(&owner).contains(&admission));
            assert!(require_handoff_admission(&owner, admission).is_ok());
            assert!(
                require_handoff_admission(&RequestPrincipal::worker("owner"), admission).is_err()
            );
        }
    }

    #[test]
    fn handoff_intent_cannot_mint_authority_or_choose_a_sender() {
        let base = serde_json::json!({"request_key":"send", "instructions":"Implement", "forge_work_id":"work-1", "after_entry_seq":0, "through_entry_seq":2});
        let intent: PeerHandoffIntent = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(intent.handoff, PeerHandoffPolicy::default());
        for field in [
            "authorized",
            "approved",
            "continue_owner",
            "owner_principal_id",
            "sender_bot_id",
            "execution_grant_id",
            "existing_agent_session_id",
        ] {
            let mut forged = base.clone();
            forged[field] = serde_json::json!(true);
            assert!(
                serde_json::from_value::<PeerHandoffIntent>(forged).is_err(),
                "{field}"
            );
        }
    }
}
