//! Native sender contracts. Worker outcomes never rewrite responsibility or waive review.
use super::{
    CoordinationStore,
    intake::{OwnerEventIntakeClaim, OwnerIntakeLease},
    object_path,
};
use anyhow::{Result, bail};
use medousa_store::StorePath;
use medousa_types::work_unit::WorkAssignmentRef;
use medousa_types::{SessionRef, coordination::*, work_handoff::*};
use sha2::{Digest, Sha256};

/// Routing admitted by the host for a local native child. Kept out of peer
/// requests and model-facing handoff views.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeCoderRoute {
    pub provider: String,
    pub model: String,
    pub response_depth_mode: String,
    pub reasoning_effort: String,
    pub stage_routing: medousa_types::StageRoutingMatrix,
}

/// The settings used at dispatch, separate from the immutable requested preferences.
/// Adapters without introspection leave unknown fields unset.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PeerInference {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
}

impl CoordinationStore {
    pub fn record_peer_inference(
        &self,
        request: &ExternalPeerAssignmentRequest,
        settings: &PeerInference,
    ) -> Result<()> {
        self.require_owner(&request.channel, &request.owner_principal_id)?;
        if self.assignment(&request.channel, &request.assignment_id)? != *request {
            bail!("peer inference does not match the claimed assignment");
        }
        self.create(
            &object_path(&request.channel, "inference", &request.assignment_id)?,
            settings,
        )?;
        Ok(())
    }

    pub fn peer_inference(
        &self,
        channel: &CoordinationChannelRef,
        assignment_id: &str,
    ) -> Result<Option<PeerInference>> {
        let path = object_path(channel, "inference", assignment_id)?;
        match self.root.metadata(&path) {
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e.into()),
            Ok(_) => Ok(Some(self.read(&path)?)),
        }
    }
}

const PENDING_REVIEWS: &str = "pending-review-projections";

fn projection_path(channel: &CoordinationChannelRef, id: &str) -> Result<StorePath> {
    Ok(StorePath::parse(PENDING_REVIEWS)?.join(&object_path(channel, "review-projection", id)?)?)
}

pub(super) fn review_state(
    receipt: Option<&ExternalPeerAssignmentReceipt>,
    review: Option<&PeerHandoffReview>,
    accepted: bool,
) -> PeerHandoffState {
    match (receipt, review) {
        (_, Some(r)) => match r.verdict {
            PeerHandoffVerdict::Accept => PeerHandoffState::Accepted,
            PeerHandoffVerdict::ChangesRequested => PeerHandoffState::ChangesRequested,
        },
        (Some(r), None) if r.outcome != PeerAssignmentOutcome::Completed => {
            PeerHandoffState::Failed
        }
        (Some(_), None) => PeerHandoffState::AwaitingSenderReview,
        (None, _) if accepted => PeerHandoffState::Working,
        _ => PeerHandoffState::AwaitingAcceptance,
    }
}

impl CoordinationStore {
    pub fn handoff(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
    ) -> Result<Option<PeerHandoffRecord>> {
        Ok(self
            .handoff_with_route(channel, id)?
            .map(|(record, _)| record))
    }

    pub fn handoff_with_route(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
    ) -> Result<Option<(PeerHandoffRecord, Option<NativeCoderRoute>)>> {
        let path = object_path(channel, "handoff", id)?;
        match self.root.metadata(&path) {
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e.into()),
            Ok(_) => {
                let stored = self.read_record::<PeerHandoffRecord>(&path)?;
                let record = stored.value;
                if record.request.channel != *channel || record.request.assignment_id != id {
                    bail!("handoff identity mismatch");
                }
                self.require_owner(channel, &record.request.owner_principal_id)?;
                Ok(Some((
                    record,
                    stored.native_coder_route.map(|route| *route),
                )))
            }
        }
    }
    pub fn record_handoff(&self, record: &PeerHandoffRecord) -> Result<bool> {
        self.record_handoff_snapshot(record, false, None)
    }

    /// The daemon has verified the original human entry in the same chat.
    /// A revision can send a later context window to its worker.
    pub fn record_continued_handoff(&self, record: &PeerHandoffRecord) -> Result<bool> {
        self.record_handoff_snapshot(record, true, None)
    }

    pub fn record_handoff_snapshot(
        &self,
        record: &PeerHandoffRecord,
        continuing: bool,
        native_coder_route: Option<NativeCoderRoute>,
    ) -> Result<bool> {
        if continuing
            && record
                .origin_turn
                .as_ref()
                .is_none_or(|origin| origin.is_empty())
        {
            bail!("continued handoff requires its original turn");
        }
        let r = &record.request;
        self.require_owner(&r.channel, &r.owner_principal_id)?;
        let proposal = self
            .proposal_for_assignment(&r.channel, &r.assignment_id)?
            .ok_or_else(|| anyhow::anyhow!("handoff requires its immutable assignment snapshot"))?;
        if proposal.request != *r
            || record.expires_at != proposal.expires_at
            || record.source.session != r.owner_session
            || record.source.entry_seq == 0
            || record.source_digest.trim().is_empty()
            || !r.context.sources.iter().any(|s| {
                s.selection.session == record.source.session
                    && (continuing
                        || (record.source.entry_seq > s.selection.after_entry_seq.unwrap_or(0)
                            && record.source.entry_seq <= s.selection.through_entry_seq))
            })
        {
            bail!("handoff source or assignment differs from the native snapshot");
        }
        self.create_with_route(
            &object_path(&r.channel, "handoff", &r.assignment_id)?,
            record,
            native_coder_route.map(Box::new),
        )
    }
    pub fn handoff_view(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
    ) -> Result<Option<PeerHandoffView>> {
        let Some(handoff) = self.handoff(channel, id)? else {
            return Ok(None);
        };
        let binding = self.peer_if_recorded(channel, id)?;
        let receipt = self.receipt_if_recorded(channel, id)?;
        let accepted = self.handoff_acceptance(&handoff)?.is_some()
            || receipt
                .as_ref()
                .is_some_and(|r| r.outcome == PeerAssignmentOutcome::Completed);
        let review = self.assignment_reviews(channel, id)?.pop();
        let state =
            if binding.is_none() && receipt.is_none() && self.launch_rejected(&handoff.request)? {
                PeerHandoffState::NotStarted
            } else {
                review_state(receipt.as_ref(), review.as_ref(), accepted)
            };
        let responsible_session = handoff.request.owner_session.clone();
        Ok(Some(PeerHandoffView {
            handoff,
            state,
            responsible_session,
            binding,
            receipt,
            review,
        }))
    }
    pub fn handoff_summary(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
    ) -> Result<Option<PeerHandoffSummary>> {
        if let Some(view) = self.handoff_view(channel, id)? {
            return Ok(Some(view.into()));
        }
        let Some(receipt) = self.receipt_if_recorded(channel, id)? else {
            return Ok(None);
        };
        let Some(proposal) = self.proposal_for_assignment(channel, id)? else {
            return Ok(None);
        };
        let review = self.assignment_reviews(channel, id)?.pop();
        Ok(Some(PeerHandoffSummary {
            policy: PeerHandoffPolicy::default(),
            admission: PeerHandoffAdmission::Propose,
            responsible_session: proposal.request.owner_session,
            state: review_state(Some(&receipt), review.as_ref(), true),
            review,
        }))
    }
    pub(super) fn assignment_reviews(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
    ) -> Result<Vec<PeerHandoffReview>> {
        let mut reviews = Vec::new();
        for kind in ["handoff-review", "handoff-clear"] {
            let path = object_path(channel, kind, id)?;
            match self.root.metadata(&path) {
                Ok(_) => reviews.push(self.read(&path)?),
                Err(error) if error.is_not_found() => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(reviews)
    }

    fn review_projection_lock(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
    ) -> Result<std::fs::File> {
        let lock =
            self.root
                .open_lock_file(&object_path(channel, "review-projection-lock", id)?)?;
        // Only review publication takes this fence. It cannot contend with a
        // Coder's execution, a Forge lease, or acceptance of another return.
        fs2::FileExt::lock_exclusive(&lock)?;
        Ok(lock)
    }

    /// A cursor visits every pending assignment even if an earlier projection
    /// keeps failing. Only persisted native reviews can be published.
    pub fn pending_review_projections(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, WorkAssignmentRef)>> {
        let dir = StorePath::parse(PENDING_REVIEWS)?;
        let pending = match self.root.open_subroot(&dir) {
            Ok(root) => root,
            Err(e) if e.is_not_found() => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut names = pending.list_root_utf8()?;
        names.sort_by(|a, b| a.name.cmp(&b.name));
        let mut page = Vec::new();
        for entry in names.into_iter().filter(|e| {
            e.name.starts_with("c1-")
                && e.name.ends_with(".json")
                && after.is_none_or(|cursor| e.name.as_str() > cursor)
        }) {
            let path = dir.join(&StorePath::parse(&entry.name)?)?;
            let assignment: WorkAssignmentRef = match self.read(&path) {
                Ok(a) => a,
                Err(e)
                    if e.downcast_ref::<medousa_store::StoreRootError>()
                        .is_some_and(|e| e.is_not_found()) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            };
            anyhow::ensure!(
                path == projection_path(&assignment.channel, &assignment.assignment_id)?,
                "review projection identity mismatch"
            );
            page.push((entry.name, assignment));
            if page.len() == limit {
                break;
            }
        }
        Ok(page)
    }

    /// Reading the effective verdict, publishing it and removing its retry
    /// marker share a fence with corrections to the native review.
    pub fn project_handoff_review(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
        publish: impl FnOnce(&PeerHandoffRecord, &PeerHandoffReview) -> Result<()>,
    ) -> Result<()> {
        let _lock = self.review_projection_lock(channel, id)?;
        let record = self
            .handoff(channel, id)?
            .ok_or_else(|| anyhow::anyhow!("reviewed assignment missing"))?;
        if let Some(review) = self.assignment_reviews(channel, id)?.pop() {
            publish(&record, &review)?;
        }
        let path = projection_path(channel, id)?;
        if self.root.is_file(&path)? {
            self.root.remove_file(&path)?;
            self.root.sync_parent_of(&path)?;
        }
        Ok(())
    }

    pub fn review_handoff(
        &self,
        channel: &CoordinationChannelRef,
        id: &str,
        sender: &SessionRef,
        owner: &str,
        decision: &PeerHandoffReview,
    ) -> Result<bool> {
        self.require_owner(channel, owner)?;
        let record = self
            .proposal_for_assignment(channel, id)?
            .ok_or_else(|| anyhow::anyhow!("assignment has no originating proposal"))?;
        let receipt = self.receipt(channel, id)?;
        if record.request.owner_principal_id != owner
            || record.request.owner_session != *sender
            || decision.sender_session != *sender
            || decision.reason.trim().is_empty()
            || decision.reason.len() > 4096
            || decision.turn_id.trim().is_empty()
            || receipt.receipt_id != decision.receipt_id
            || (receipt.outcome != PeerAssignmentOutcome::Completed
                && self
                    .handoff(channel, id)?
                    .is_none_or(|r| r.work_unit_id.is_none()))
        {
            bail!("only the sender may review the exact completed handoff requiring review");
        }
        let linked = self
            .handoff(channel, id)?
            .is_some_and(|r| r.work_unit_id.is_some());
        let _lock = linked
            .then(|| self.review_projection_lock(channel, id))
            .transpose()?;
        if linked {
            // Persist the retry *before* the review. A crash in between leaves
            // a harmless marker which recovery checks against native custody.
            let dir = StorePath::parse(PENDING_REVIEWS)?;
            self.root.create_dir_all(&dir)?;
            self.root.sync_parent_of(&dir)?;
            let path = projection_path(channel, id)?;
            self.create(
                &path,
                &WorkAssignmentRef {
                    channel: channel.clone(),
                    assignment_id: id.into(),
                },
            )?;
            self.root.sync_parent_of(&path)?;
        }
        let path = object_path(channel, "handoff-review", id)?;
        match self.create(&path, decision) {
            Ok(created) => Ok(created),
            Err(error) => {
                let saved: PeerHandoffReview = self.read(&path)?;
                if saved.receipt_id == decision.receipt_id
                    && saved.verdict == decision.verdict
                    && (saved.verdict == PeerHandoffVerdict::Accept
                        || saved.reason == decision.reason)
                    && saved.sender_session == decision.sender_session
                {
                    Ok(false) // Keep the original approval, including its evidence and attribution.
                } else if saved.verdict == PeerHandoffVerdict::ChangesRequested
                    && decision.verdict == PeerHandoffVerdict::Accept
                {
                    let cleared = object_path(channel, "handoff-clear", id)?;
                    match self.create(&cleared, decision) {
                        Ok(created) => Ok(created),
                        Err(conflict) => {
                            let accepted: PeerHandoffReview = self.read(&cleared)?;
                            if accepted.verdict == PeerHandoffVerdict::Accept
                                && accepted.receipt_id == decision.receipt_id
                                && accepted.sender_session == *sender
                            {
                                Ok(false)
                            } else {
                                Err(conflict)
                            }
                        }
                    }
                } else {
                    Err(error)
                }
            }
        }
    }
    fn handoff_acceptance(&self, record: &PeerHandoffRecord) -> Result<Option<OwnerEvent>> {
        let id = format!("handoff-accepted:{}", record.request.assignment_id);
        let path = object_path(&record.request.channel, "owner-event", &id)?;
        match self.root.metadata(&path) {
            Ok(_) => {
                let event = self.owner_event(&record.request.channel, &id)?;
                let OwnerEventPayload::AssignmentAccepted { binding } = &event.payload else {
                    bail!("invalid handoff acceptance payload");
                };
                if event.owner_session != record.request.owner_session
                    || event.owner_principal_id != record.request.owner_principal_id
                    || binding.assignment_id != record.request.assignment_id
                    || self
                        .peer_if_recorded(&record.request.channel, &record.request.assignment_id)?
                        .as_ref()
                        != Some(binding.as_ref())
                {
                    bail!("handoff acceptance identity mismatch");
                }
                Ok(Some(event))
            }
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    pub fn record_handoff_acceptance(
        &self,
        binding: &ExternalPeerAssignmentBinding,
    ) -> Result<bool> {
        let Some(record) = self.handoff(&binding.channel, &binding.assignment_id)? else {
            return Ok(false);
        };
        if self
            .peer_if_recorded(&binding.channel, &binding.assignment_id)?
            .as_ref()
            != Some(binding)
        {
            bail!("handoff acceptance requires committed native custody");
        }
        if self.handoff_acceptance(&record)?.is_some() {
            return Ok(false);
        }
        let event = OwnerEvent {
            schema_version: 1,
            event_id: format!("handoff-accepted:{}", binding.assignment_id),
            owner_principal_id: record.request.owner_principal_id.clone(),
            owner_session: record.request.owner_session.clone(),
            channel: binding.channel.clone(),
            source: OwnerEventSource::Assignment {
                assignment_id: binding.assignment_id.clone(),
            },
            occurred_at: chrono::Utc::now(),
            payload: OwnerEventPayload::AssignmentAccepted {
                binding: Box::new(binding.clone()),
            },
            limits: OwnerContinuationLimits::default(),
        };
        match self.record_owner_event(&event) {
            Ok(created) => Ok(created),
            Err(error) => {
                let saved = self.handoff_acceptance(&record)?;
                let mut retry = event;
                if let Some(saved) = saved {
                    retry.occurred_at = saved.occurred_at;
                    if retry == saved {
                        return Ok(false);
                    }
                }
                Err(error)
            }
        }
    }
    pub fn handoff_wake_session(record: &PeerHandoffRecord) -> Result<SessionRef> {
        Ok(record.request.owner_session.clone())
    }
    pub fn require_handoff_event(&self, event: &OwnerEvent) -> Result<PeerHandoffRecord> {
        let id = match &event.payload {
            OwnerEventPayload::AssignmentAccepted { binding } => &binding.assignment_id,
            OwnerEventPayload::AssignmentTerminal { assignment_id, .. } => assignment_id,
            _ => bail!("not a native handoff lifecycle event"),
        };
        let record = self
            .handoff(&event.channel, id)?
            .ok_or_else(|| anyhow::anyhow!("handoff unavailable. Allowed path: use cognition_peer_propose, or wait until the handoff is admitted."))?;
        if record.request.owner_session != event.owner_session
            || record.request.owner_principal_id != event.owner_principal_id
        {
            bail!("handoff callback owner mismatch");
        }
        match &event.payload {
            OwnerEventPayload::AssignmentAccepted { binding } => {
                self.require_assignment_grant(&record.request, chrono::Utc::now())?;
                if !record.policy.wake_on_accepted
                    || (record.admission.dispatches_immediately()
                        && record.expires_at <= chrono::Utc::now())
                {
                    bail!("acceptance notification disabled or expired");
                }
                if self.handoff_acceptance(&record)?.as_ref() != Some(event)
                    || self.peer_if_recorded(&event.channel, id)?.as_ref() != Some(binding.as_ref())
                {
                    bail!("handoff acceptance evidence mismatch");
                }
            }
            OwnerEventPayload::AssignmentTerminal { receipt, .. } => {
                if self.receipt(&event.channel, id)? != **receipt
                    || self.peer_owner_event_for_receipt(receipt)? != *event
                {
                    bail!("handoff terminal evidence mismatch")
                }
            }
            _ => unreachable!(),
        }
        Ok(record)
    }

    pub fn handoff_for_wake(
        &self,
        session: &SessionRef,
        turn_id: &str,
    ) -> Result<PeerHandoffRecord> {
        for name in self.record_names(&["hf1-"])? {
            let name = name?;
            let record: PeerHandoffRecord = self.read(&medousa_store::StorePath::parse(&name)?)?;
            if Self::handoff_wake_session(&record)? != *session {
                continue;
            }
            let mut events = Vec::new();
            if let Some(e) = self.handoff_acceptance(&record)? {
                events.push(e)
            }
            if let Some(r) =
                self.receipt_if_recorded(&record.request.channel, &record.request.assignment_id)?
            {
                events.push(self.peer_owner_event(&r)?)
            }
            for event in events {
                for attempt in 0..8 {
                    let path = object_path(
                        &event.channel,
                        "owner-event-attempt",
                        &format!("{}:{attempt}", event.event_id),
                    )?;
                    match self.root.metadata(&path) {
                        Ok(_) => {
                            let intake: OwnerEventIntakeAttempt = self.read(&path)?;
                            if intake.turn_id == turn_id && intake.event == event {
                                self.validate_event_attempt(&intake)?;
                                let rejected = object_path(
                                    &event.channel,
                                    "owner-event-rejected",
                                    &format!("{}:{attempt}", event.event_id),
                                )?;
                                match self.root.metadata(&rejected) {
                                    Ok(_) => bail!("handoff callback admission was rejected"),
                                    Err(e) if e.is_not_found() => {}
                                    Err(e) => return Err(e.into()),
                                }
                                if self.owner_event_ack(&event)?.is_some()
                                    || self.owner_event_blocked(&event)?.is_some()
                                {
                                    bail!("handoff callback admission already settled");
                                }
                                self.require_handoff_event(&event)?;
                                return Ok(record);
                            }
                        }
                        Err(e) if e.is_not_found() => {}
                        Err(e) => return Err(e.into()),
                    }
                }
            }
        }
        bail!("no native handoff admission matches this callback turn")
    }

    pub fn try_handoff_event_lease(&self, event: &OwnerEvent) -> Result<Option<OwnerIntakeLease>> {
        let record = self.require_handoff_event(event)?;
        self.try_owner_session_intake_lease(
            &Self::handoff_wake_session(&record)?,
            &event.owner_principal_id,
        )
    }
    fn validate_handoff_lease(&self, event: &OwnerEvent, lease: &OwnerIntakeLease) -> Result<()> {
        let record = self.require_handoff_event(event)?;
        if !std::sync::Arc::ptr_eq(&self.intake_identity, &lease.store_identity)
            || lease.session != Self::handoff_wake_session(&record)?
            || lease.owner != event.owner_principal_id
        {
            bail!("handoff callback lease mismatch");
        }
        Ok(())
    }
    pub fn begin_handoff_event(
        &self,
        event: &OwnerEvent,
        lease: &OwnerIntakeLease,
    ) -> Result<OwnerEventIntakeClaim> {
        self.validate_handoff_lease(event, lease)?;
        // Persist legacy receipt projection before generic attempts/acknowledgments.
        self.record_owner_event(event)?;
        if let Some(ack) = self.owner_event_ack(event)? {
            return Ok(OwnerEventIntakeClaim::Consumed(ack));
        }
        for attempt in 0..8 {
            let key = format!("{}:{attempt}", event.event_id);
            let path = object_path(&event.channel, "owner-event-attempt", &key)?;
            let intake = OwnerEventIntakeAttempt {
                event: event.clone(),
                attempt,
                turn_id: format!(
                    "handoff_wake_{:x}",
                    Sha256::digest(serde_json::to_vec(&(&event.channel, &key))?)
                ),
            };
            match self.root.metadata(&path) {
                Ok(_) => {
                    let saved: OwnerEventIntakeAttempt = self.read(&path)?;
                    if saved != intake {
                        bail!("handoff wake attempt mismatch")
                    }
                    match self.root.metadata(&object_path(
                        &event.channel,
                        "owner-event-rejected",
                        &key,
                    )?) {
                        Ok(_) => {
                            let rejected: bool = self.read(&object_path(
                                &event.channel,
                                "owner-event-rejected",
                                &key,
                            )?)?;
                            if !rejected {
                                bail!("invalid handoff rejection marker");
                            }
                            continue;
                        }
                        Err(e) if e.is_not_found() => {
                            return Ok(OwnerEventIntakeClaim::Unresolved(saved));
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) if e.is_not_found() => {
                    return Ok(if self.create(&path, &intake)? {
                        OwnerEventIntakeClaim::Started(intake)
                    } else {
                        OwnerEventIntakeClaim::Unresolved(intake)
                    });
                }
                Err(e) => return Err(e.into()),
            }
        }
        bail!("handoff admission retry budget exhausted")
    }
    pub fn reject_handoff_event(
        &self,
        intake: &OwnerEventIntakeAttempt,
        lease: &OwnerIntakeLease,
    ) -> Result<bool> {
        self.validate_handoff_lease(&intake.event, lease)?;
        self.validate_event_attempt(intake)?;
        self.create(
            &object_path(
                &intake.event.channel,
                "owner-event-rejected",
                &format!("{}:{}", intake.event.event_id, intake.attempt),
            )?,
            &true,
        )
    }
    pub fn acknowledge_handoff_event(
        &self,
        ack: &OwnerEventIntakeAcknowledgment,
        lease: &OwnerIntakeLease,
    ) -> Result<bool> {
        self.validate_handoff_lease(&ack.intake.event, lease)?;
        self.validate_event_attempt(&ack.intake)?;
        if ack.decision.session != lease.session
            || ack.decision.entry_seq == 0
            || ack.decision_digest.trim().is_empty()
            || !ack.command_refs.is_empty()
            || ack.terminal_delivery_ref.is_some()
        {
            bail!("handoff acknowledgment requires the exact callback transcript");
        }
        self.create(
            &object_path(
                &ack.intake.event.channel,
                "owner-event-ack",
                &ack.intake.event.event_id,
            )?,
            ack,
        )
    }
}

#[cfg(test)]
mod tests;
