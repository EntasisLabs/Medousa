//! Approval binds a persisted snapshot, not a mutable client request. Async
//! hosts must admit storage calls and authenticate the deciding operator.
use super::{CoordinationStore, MAX_RECORD_BYTES, object_path};
use anyhow::{Result, bail};
use medousa_types::coordination::*;
use sha2::{Digest, Sha256};

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct ProposalIndex {
    channel: CoordinationChannelRef,
    proposal_id: String,
    owner: String,
    owner_session: medousa_types::SessionRef,
    #[serde(default)]
    projected_source_session_ids: Vec<medousa_types::SessionId>,
}

pub fn proposal_identity(proposal: &PeerAssignmentProposal) -> Result<String> {
    let bytes = serde_json::to_vec(&(
        &proposal.request,
        proposal.expires_at,
        proposal.continue_owner,
    ))?;
    let mut digest = Sha256::new();
    digest.update(b"medousa/peer-proposal/v1\0");
    digest.update(bytes);
    Ok(format!("peer_proposal_{:x}", digest.finalize()))
}

pub struct SidebarAssignment {
    pub binding: ExternalPeerAssignmentBinding,
    pub parent: String,
    pub title: String,
    pub work: String,
    pub source_sequence: Option<u64>,
    pub state: medousa_types::work_handoff::PeerHandoffState,
}

impl CoordinationStore {
    /// Visit compact, authenticated bindings in a single index pass. Never return
    /// proposal payloads, grants, or receipts to the session catalog.
    pub fn sidebar_bindings(
        &self,
        owner: &str,
        authority: &medousa_types::AuthorityId,
        runtime_id: &str,
        sessions: &std::collections::HashSet<String>,
    ) -> Result<Vec<SidebarAssignment>> {
        let mut rows = Vec::new();
        for name in self.record_names(&["p1-"])? {
            let name = name?;
            let index: ProposalIndex = self.read(&medousa_store::StorePath::parse(&name)?)?;
            if index.owner != owner
                || &index.owner_session.authority_id != authority
                || &index.channel.authority_id != authority
            {
                continue;
            }
            if object_path(&index.channel, "proposal-index", &index.proposal_id)?.file_name()
                != name
            {
                bail!("proposal index identity mismatch");
            }
            self.require_owner(&index.channel, owner)?;
            let proposal = self.proposal(&index.channel, &index.proposal_id)?;
            let req = &proposal.request;
            if req.owner_session != index.owner_session
                || req.owner_principal_id != owner
                || req.channel != index.channel
                || &req.target.authority_id != authority
                || req.target.execution_runtime_id != runtime_id
            {
                continue;
            }
            if !sessions.contains(req.owner_session.session_id.as_str())
                && !sessions.contains(req.execution_session.session_id.as_str())
            {
                continue;
            }
            let receipt = self.receipt_if_recorded(&req.channel, &req.assignment_id)?;
            let Some(binding) = self
                .peer_if_recorded(&req.channel, &req.assignment_id)?
                .or_else(|| receipt.as_ref().map(|r| r.binding.clone()))
            else {
                continue;
            };
            if receipt.as_ref().is_some_and(|r| r.binding != binding) {
                continue;
            }
            if binding.execution_session != req.execution_session
                || binding.execution_session == req.owner_session
                || &binding.execution_session.authority_id != authority
                || binding.target != req.target
                || binding.owner_principal_id != owner
                || binding.channel != req.channel
                || binding.assignment_id != req.assignment_id
            {
                continue;
            }
            let handoff = self.handoff(&req.channel, &req.assignment_id)?;
            if handoff
                .as_ref()
                .is_some_and(|h| h.request != *req || h.source.session != req.owner_session)
            {
                continue;
            }
            let review = self
                .assignment_reviews(&req.channel, &req.assignment_id)?
                .pop();
            let title = handoff
                .as_ref()
                .and_then(|h| h.session_title.as_deref())
                .unwrap_or(&req.instructions)
                .lines()
                .map(str::trim)
                .find(|s| !s.is_empty())
                .unwrap_or("")
                .chars()
                .take(100)
                .collect();
            rows.push(SidebarAssignment {
                binding,
                parent: req.owner_session.session_id.to_string(),
                title,
                work: req.forge_work_id.clone(),
                source_sequence: handoff.map(|h| h.source.entry_seq),
                state: super::handoff::review_state(receipt.as_ref(), review.as_ref(), true),
            });
        }
        Ok(rows)
    }

    /// Exact selected-assignment projection, including a terminal receipt.
    /// Source shadows use their immutable source association, never a caller
    /// supplied execution session or channel.
    pub fn tracked_proposal_for_session(
        &self,
        owner: &str,
        session: &medousa_types::SessionRef,
        proposal_id: &str,
        source_only: bool,
    ) -> Result<Option<PeerProposalReviewRecord>> {
        for name in self.record_names(&["p1-"])? {
            let name = name?;
            let index: ProposalIndex = self.read(&medousa_store::StorePath::parse(&name)?)?;
            if index.owner != owner || index.proposal_id != proposal_id {
                continue;
            }
            if (!source_only && index.owner_session == *session)
                || index
                    .projected_source_session_ids
                    .contains(&session.session_id)
            {
                if object_path(&index.channel, "proposal-index", &index.proposal_id)?.file_name()
                    != name
                {
                    bail!("proposal index identity mismatch");
                }
                self.require_owner(&index.channel, owner)?;
                let proposal = self.proposal(&index.channel, proposal_id)?;
                if proposal.request.owner_principal_id != owner
                    || proposal.request.owner_session != index.owner_session
                {
                    bail!("proposal index scope mismatch");
                }
                let decision = self.proposal_decision(&proposal)?;
                if decision.as_ref().is_some_and(|decision| !decision.approved) {
                    return Ok(None);
                }
                let binding =
                    self.peer_if_recorded(&index.channel, &proposal.request.assignment_id)?;
                let receipt =
                    self.receipt_if_recorded(&index.channel, &proposal.request.assignment_id)?;
                return Ok(Some(PeerProposalReviewRecord {
                    handoff: self.handoff_summary(
                        &proposal.request.channel,
                        &proposal.request.assignment_id,
                    )?,
                    proposal,
                    decision,
                    binding,
                    receipt,
                    progress: None,
                }));
            }
        }
        Ok(None)
    }

    pub fn proposal_for_assignment(
        &self,
        channel: &CoordinationChannelRef,
        assignment_id: &str,
    ) -> Result<Option<PeerAssignmentProposal>> {
        let id = match self.read::<String>(&object_path(channel, "proposal-slot", assignment_id)?) {
            Ok(id) => id,
            Err(error)
                if error
                    .downcast_ref::<medousa_store::StoreRootError>()
                    .is_some_and(|error| error.is_not_found()) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let proposal = self.proposal(channel, &id)?;
        if proposal.request.assignment_id != assignment_id {
            bail!("proposal slot assignment mismatch");
        }
        Ok(Some(proposal))
    }

    pub fn record_proposal(&self, proposal: &PeerAssignmentProposal) -> Result<bool> {
        self.record_proposal_with_source_sessions(proposal, &[])
    }

    pub fn record_proposal_with_source_sessions(
        &self,
        proposal: &PeerAssignmentProposal,
        projected_source_session_ids: &[medousa_types::SessionId],
    ) -> Result<bool> {
        self.require_owner(
            &proposal.request.channel,
            &proposal.request.owner_principal_id,
        )?;
        crate::coordination::validate_assignment_request(&proposal.request)?;
        if proposal.proposal_id != proposal_identity(proposal)? {
            bail!("proposal identity does not match its snapshot");
        }
        // An assignment cannot have competing approval snapshots or silently
        // change whether owner continuation was part of the operator's choice.
        self.create(
            &object_path(
                &proposal.request.channel,
                "proposal-slot",
                &proposal.request.assignment_id,
            )?,
            &proposal.proposal_id,
        )?;
        let created = self.create(
            &object_path(&proposal.request.channel, "proposal", &proposal.proposal_id)?,
            proposal,
        )?;
        let hint = object_path(
            &proposal.request.channel,
            "proposal-index",
            &proposal.proposal_id,
        )?;
        self.index_proposal_session(
            &proposal.request.owner_session.session_id,
            &proposal.proposal_id,
            hint.file_name(),
        )?;
        for source in projected_source_session_ids {
            self.index_proposal_session(source, &proposal.proposal_id, hint.file_name())?;
        }
        self.create(
            &object_path(
                &proposal.request.channel,
                "proposal-index",
                &proposal.proposal_id,
            )?,
            &ProposalIndex {
                channel: proposal.request.channel.clone(),
                proposal_id: proposal.proposal_id.clone(),
                owner: proposal.request.owner_principal_id.clone(),
                owner_session: proposal.request.owner_session.clone(),
                projected_source_session_ids: projected_source_session_ids.to_vec(),
            },
        )?;
        Ok(created)
    }

    pub fn proposal_decision(
        &self,
        proposal: &PeerAssignmentProposal,
    ) -> Result<Option<PeerProposalDecision>> {
        match self.read::<PeerProposalDecision>(&object_path(
            &proposal.request.channel,
            "proposal-decision",
            &proposal.proposal_id,
        )?) {
            Ok(decision)
                if decision.proposal_id == proposal.proposal_id
                    && decision.owner_principal_id == proposal.request.owner_principal_id =>
            {
                Ok(Some(decision))
            }
            Ok(_) => bail!("stored proposal decision identity mismatch"),
            Err(error)
                if error
                    .downcast_ref::<medousa_store::StoreRootError>()
                    .is_some_and(|error| error.is_not_found()) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    // Immutable lookup hints only. Read and authorize the original index and
    // assignment on every page. Publish the hint before the durable index.
    fn index_proposal_session(
        &self,
        session: &medousa_types::SessionId,
        id: &str,
        name: &str,
    ) -> Result<()> {
        self.publish_index_marker(
            "by-session-v1",
            &format!("{:x}", Sha256::digest(session.as_str().as_bytes())),
            &format!("{id}.{name}"),
        )
    }

    fn session_proposals<'a>(
        &'a self,
        session: &medousa_types::SessionId,
        after: Option<&str>,
    ) -> Result<impl Iterator<Item = Result<ProposalIndex>> + use<'a>> {
        use medousa_store::StorePath;
        let ready = StorePath::parse("by-session-v1/ready")?;
        if !self.root.is_file(&ready)? {
            for name in self.record_names(&["p1-"])? {
                let name = name?;
                let item: ProposalIndex = self.read(&StorePath::parse(&name)?)?;
                self.index_proposal_session(
                    &item.owner_session.session_id,
                    &item.proposal_id,
                    &name,
                )?;
                for source in &item.projected_source_session_ids {
                    self.index_proposal_session(source, &item.proposal_id, &name)?;
                }
            }
            let dir = StorePath::parse("by-session-v1")?;
            self.root.open_or_create_subroot(&dir)?;
            self.root.atomic_write(&ready, b"1")?;
            self.root.sync_parent_of(&ready)?;
        }
        let dir = StorePath::parse(&format!(
            "by-session-v1/{:x}",
            Sha256::digest(session.as_str().as_bytes())
        ))?;
        // Sort the small marker names, opening canonical records lazily only
        // until the authorized page is full. Earlier pages need no file reads.
        let mut names = match self.root.open_subroot(&dir) {
            Ok(bucket) => bucket.root_names()?.collect::<Result<Vec<_>, _>>()?,
            Err(e) if e.is_not_found() => vec![],
            Err(e) => return Err(e.into()),
        };
        names.retain(|leaf| {
            leaf.split_once('.').is_some_and(|(id, name)| {
                id.starts_with("peer_proposal_")
                    && after.is_none_or(|cursor| id > cursor)
                    && name.starts_with("p1-")
                    && name.ends_with(".json")
            })
        });
        names.sort_unstable();
        Ok(names.into_iter().filter_map(move |leaf| {
            let (id, name) = leaf.split_once('.')?;
            let read = || -> Result<Option<ProposalIndex>> {
                let path = StorePath::parse(name)?;
                // An interrupted publication may have left only the hint.
                if !self.root.is_file(&path)? {
                    return Ok(None);
                }
                let item: ProposalIndex = self.read(&path)?;
                if item.proposal_id != id
                    || object_path(&item.channel, "proposal-index", id)? != path
                {
                    bail!("proposal index identity mismatch");
                }
                Ok(Some(item))
            };
            read().transpose()
        }))
    }

    /// Operator inbox only. Indexed snapshots do not confer execution authority.
    pub fn proposal_inbox(
        &self,
        owner: &str,
        session: &medousa_types::SessionRef,
        after: Option<&str>,
    ) -> Result<Vec<PeerProposalReviewRecord>> {
        let mut page = std::collections::BTreeMap::new();
        for index in self.session_proposals(&session.session_id, after)? {
            let index = index?;
            if index.owner != owner || index.owner_session != *session {
                continue;
            }
            self.require_owner(&index.channel, owner)?;
            let proposal = self.proposal(&index.channel, &index.proposal_id)?;
            if proposal.request.owner_principal_id != owner
                || proposal.request.owner_session != *session
            {
                bail!("proposal index scope mismatch");
            }
            let decision = self.proposal_decision(&proposal)?;
            if decision.as_ref().is_some_and(|decision| !decision.approved) {
                continue;
            }
            let binding = self.peer_if_recorded(&index.channel, &proposal.request.assignment_id)?;
            let receipt =
                self.receipt_if_recorded(&index.channel, &proposal.request.assignment_id)?;
            // An approval that can no longer start leaves the inbox like a denial.
            if decision.is_some()
                && binding.is_none()
                && receipt.is_none()
                && self.approval_lapsed(&proposal, chrono::Utc::now())?
            {
                continue;
            }
            page.insert(
                proposal.proposal_id.clone(),
                PeerProposalReviewRecord {
                    handoff: self.handoff_summary(
                        &proposal.request.channel,
                        &proposal.request.assignment_id,
                    )?,
                    proposal,
                    decision,
                    binding,
                    receipt,
                    progress: None,
                },
            );
            if page.len() == 8 {
                break;
            }
        }
        let rows: Vec<_> = page.into_values().collect();
        if serde_json::to_vec(&rows)?.len() > 1024 * 1024 {
            bail!("proposal inbox page budget exhausted");
        }
        Ok(rows)
    }

    /// Operator inbox projected through an immutable source session. This is
    /// used when a paired workshop owns request-scoped shadow sessions while
    /// Home remains focused on the originating chat.
    pub fn proposal_inbox_for_source_session(
        &self,
        owner: &str,
        source_session_id: &medousa_types::SessionId,
        after: Option<&str>,
    ) -> Result<Vec<PeerProposalReviewRecord>> {
        let mut page = std::collections::BTreeMap::new();
        for index in self.session_proposals(source_session_id, after)? {
            let index = index?;
            if index.owner != owner {
                continue;
            }
            self.require_owner(&index.channel, owner)?;
            if !index
                .projected_source_session_ids
                .contains(source_session_id)
            {
                continue;
            }
            let proposal = self.proposal(&index.channel, &index.proposal_id)?;
            if proposal.request.owner_principal_id != owner {
                continue;
            }
            let decision = self.proposal_decision(&proposal)?;
            if decision.as_ref().is_some_and(|decision| !decision.approved) {
                continue;
            }
            let binding = self.peer_if_recorded(&index.channel, &proposal.request.assignment_id)?;
            let receipt =
                self.receipt_if_recorded(&index.channel, &proposal.request.assignment_id)?;
            // An approval that can no longer start leaves the inbox like a denial.
            if decision.is_some()
                && binding.is_none()
                && receipt.is_none()
                && self.approval_lapsed(&proposal, chrono::Utc::now())?
            {
                continue;
            }
            page.insert(
                proposal.proposal_id.clone(),
                PeerProposalReviewRecord {
                    handoff: self.handoff_summary(
                        &proposal.request.channel,
                        &proposal.request.assignment_id,
                    )?,
                    proposal,
                    decision,
                    binding,
                    receipt,
                    progress: None,
                },
            );
            if page.len() == 8 {
                break;
            }
        }
        let rows: Vec<_> = page.into_values().collect();
        if serde_json::to_vec(&rows)?.len() > 1024 * 1024 {
            bail!("proposal inbox page budget exhausted");
        }
        Ok(rows)
    }

    pub fn proposal(
        &self,
        channel: &CoordinationChannelRef,
        proposal_id: &str,
    ) -> Result<PeerAssignmentProposal> {
        let proposal: PeerAssignmentProposal =
            self.read(&object_path(channel, "proposal", proposal_id)?)?;
        if proposal.request.channel != *channel
            || proposal.proposal_id != proposal_id
            || proposal_identity(&proposal)? != proposal_id
        {
            bail!("stored proposal identity mismatch");
        }
        let slot: String = self.read(&object_path(
            channel,
            "proposal-slot",
            &proposal.request.assignment_id,
        )?)?;
        if slot != proposal_id {
            bail!("proposal slot identity mismatch");
        }
        Ok(proposal)
    }

    pub fn decide_proposal(
        &self,
        channel: &CoordinationChannelRef,
        decision: &PeerProposalDecision,
    ) -> Result<bool> {
        self.require_owner(channel, &decision.owner_principal_id)?;
        let proposal = self.proposal(channel, &decision.proposal_id)?;
        if proposal.request.owner_principal_id != decision.owner_principal_id {
            bail!("proposal decision owner mismatch");
        }
        let created = self.create(
            &object_path(channel, "proposal-decision", &decision.proposal_id)?,
            decision,
        )?;
        if decision.approved && proposal.continue_owner {
            let event = OwnerEvent {
                schema_version: 1,
                event_id: format!("proposal-approval:{}", proposal.proposal_id),
                owner_principal_id: proposal.request.owner_principal_id.clone(),
                owner_session: proposal.request.owner_session.clone(),
                channel: channel.clone(),
                source: OwnerEventSource::Approval {
                    approval_ref: proposal.proposal_id.clone(),
                },
                occurred_at: chrono::Utc::now(),
                payload: OwnerEventPayload::Approval {
                    assignment_id: Some(proposal.request.assignment_id.clone()),
                    approval_ref: proposal.proposal_id.clone(),
                },
                limits: OwnerContinuationLimits {
                    elapsed_seconds: 86_400,
                    ..OwnerContinuationLimits::default()
                },
            };
            match self.record_owner_event(&event) {
                Ok(_) => {}
                Err(error) => {
                    // The event id is proposal-scoped. A retry after the
                    // decision was committed may carry a later observation
                    // time; accept only an otherwise exact replay and retain
                    // the first timestamp on disk.
                    let existing = self.owner_event(channel, &event.event_id)?;
                    let mut comparable = event;
                    comparable.occurred_at = existing.occurred_at;
                    if existing != comparable {
                        return Err(error);
                    }
                }
            }
        }
        Ok(created)
    }

    /// Pin the execution window when approval is compiled, not when the
    /// non-expiring proposal was submitted. Retries cannot extend this window.
    pub fn proposal_execution_deadline(
        &self,
        proposal: &PeerAssignmentProposal,
    ) -> Result<chrono::DateTime<chrono::Utc>> {
        if self.require_approved_proposal(
            &proposal.request.channel,
            &proposal.proposal_id,
            &proposal.request.owner_principal_id,
        )? != *proposal
        {
            bail!("proposal execution deadline requires the exact approved snapshot");
        }
        let path = object_path(
            &proposal.request.channel,
            "proposal-execution-deadline",
            &proposal.proposal_id,
        )?;
        match self.root.metadata(&path) {
            Ok(_) => self.read(&path),
            Err(error) if error.is_not_found() => {
                // Preserve grants compiled by earlier versions as well: an
                // operator retry must never silently renew existing authority.
                let deadline = match self.assignment_grant(
                    &proposal.request.channel,
                    &proposal.request.execution_grant_id,
                ) {
                    Ok(grant) if grant.request == proposal.request => grant.expires_at,
                    Ok(_) => bail!("proposal execution grant snapshot mismatch"),
                    Err(error)
                        if error
                            .downcast_ref::<medousa_store::StoreRootError>()
                            .is_some_and(|error| error.is_not_found()) =>
                    {
                        chrono::Utc::now() + chrono::Duration::hours(24)
                    }
                    Err(error) => return Err(error),
                };
                // Another compiler may win the immutable create. Read its exact
                // value rather than renewing or replacing an existing grant.
                if let Err(error) = self.create(&path, &deadline) {
                    return self.read(&path).map_err(|_| error);
                }
                self.read(&path)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Whether an approved proposal can no longer start: its execution grant
    /// was withdrawn or has run out. An approval without a compiled grant has
    /// not lapsed; Start finishes compiling it.
    pub fn approval_lapsed(
        &self,
        proposal: &PeerAssignmentProposal,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<bool> {
        let request = &proposal.request;
        let revocation = object_path(&request.channel, "revocation", &request.execution_grant_id)?;
        match self.root.read_limited(&revocation, MAX_RECORD_BYTES) {
            Ok(_) => return Ok(true),
            Err(error) if error.is_not_found() => {}
            Err(error) => return Err(error.into()),
        }
        let path = object_path(&request.channel, "grant", &request.execution_grant_id)?;
        match self.root.metadata(&path) {
            Ok(_) => {}
            Err(error) if error.is_not_found() => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        let grant: ExternalPeerAssignmentGrant = self.read(&path)?;
        Ok(grant.request == *request && grant.expires_at <= now)
    }

    /// Take back an approval whose work has not started. The decision stays
    /// as recorded; the execution grant is revoked, so nothing can start it,
    /// and the proposal leaves the inbox. A grant the approval never compiled
    /// is compiled first, so a later Start cannot issue a fresh one.
    pub fn withdraw_approved_proposal(
        &self,
        channel: &CoordinationChannelRef,
        proposal_id: &str,
        owner: &str,
    ) -> Result<bool> {
        let proposal = self.require_approved_proposal(channel, proposal_id, owner)?;
        let assignment = &proposal.request.assignment_id;
        if self.peer_if_recorded(channel, assignment)?.is_some()
            || self.receipt_if_recorded(channel, assignment)?.is_some()
        {
            bail!("this work has already started; stop it from its thread");
        }
        let expires_at = self.proposal_execution_deadline(&proposal)?;
        self.approve_assignment(&ExternalPeerAssignmentGrant {
            request: proposal.request.clone(),
            expires_at,
        })?;
        self.revoke_assignment_grant(channel, &proposal.request.execution_grant_id)
    }

    pub fn require_approved_proposal(
        &self,
        channel: &CoordinationChannelRef,
        proposal_id: &str,
        owner: &str,
    ) -> Result<PeerAssignmentProposal> {
        self.require_owner(channel, owner)?;
        let proposal = self.proposal(channel, proposal_id)?;
        let decision: PeerProposalDecision =
            self.read(&object_path(channel, "proposal-decision", proposal_id)?)?;
        if !decision.approved
            || decision.proposal_id != proposal_id
            || decision.owner_principal_id != owner
            || proposal.request.owner_principal_id != owner
        {
            bail!("proposal has no current approval for this owner");
        }
        Ok(proposal)
    }
}
