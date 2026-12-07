//! Exact-snapshot operator approval service. Public UI/HTTP adapters must never
//! expose grant issuance as a model action.
use super::{LocalPeerDispatcher, MAX_CONTEXT_BYTES, actor};
use crate::request_principal::{Capability, RequestPrincipal};
use anyhow::{Result, bail};
use medousa_acp_client::coordination::store::proposals::proposal_identity;
use medousa_forge::execution::ExecutionClass;
use medousa_types::coordination::*;

impl LocalPeerDispatcher {
    pub async fn proposal_inbox(
        &self,
        principal: &RequestPrincipal,
        session_id: medousa_types::SessionId,
        after: Option<String>,
        selected_proposal_id: Option<String>,
    ) -> Result<PeerProposalInboxResponse> {
        let owner = actor(principal)?;
        let authority = crate::workshop_authority::current()
            .map_err(anyhow::Error::msg)?
            .clone();
        let store = self.store.clone();
        let (mut rows, mut tracked_proposal) = self
            .state
            .forge_execution
            .run(
                ExecutionClass::StoreIo,
                medousa_forge::execution::MAX_STORE_PAYLOAD_BYTES,
                move || {
                    Ok((|| -> Result<_> {
                        let visible = crate::session_catalog::session_visible_to_profile(
                            session_id.as_str(),
                            &owner,
                        );
                        let session = medousa_types::SessionRef {
                            authority_id: authority,
                            session_id,
                        };
                        let rows = if visible {
                            store.proposal_inbox(&owner, &session, after.as_deref())?
                        } else {
                            store.proposal_inbox_for_source_session(
                                &owner,
                                &session.session_id,
                                after.as_deref(),
                            )?
                        };
                        let tracked = selected_proposal_id
                            .as_deref()
                            .map(|id| {
                                store.tracked_proposal_for_session(&owner, &session, id, !visible)
                            })
                            .transpose()?
                            .flatten();
                        Ok((rows, tracked))
                    })())
                },
            )
            .await??;
        // Review does not expose source bodies. Full visibility is rechecked at approval.
        for row in rows.iter().chain(tracked_proposal.iter()) {
            self.local_request(principal, &row.proposal.request).await?;
        }
        let next_cursor =
            (rows.len() == 8).then(|| rows.last().unwrap().proposal.proposal_id.clone());
        for row in rows.iter_mut().chain(tracked_proposal.iter_mut()) {
            if row.receipt.is_none() && row.binding.is_some() {
                row.progress = Some(self.assignment_progress(row).await?);
            }
        }
        let response = PeerProposalInboxResponse {
            proposals: rows,
            next_cursor,
            tracked_proposal,
        };
        if serde_json::to_vec(&response)?.len() > 2 * 1024 * 1024 {
            bail!("proposal observation response budget exhausted");
        }
        Ok(response)
    }

    pub async fn propose_assignment(
        &self,
        principal: &RequestPrincipal,
        request: ExternalPeerAssignmentRequest,
        expires_at: chrono::DateTime<chrono::Utc>,
        continue_owner: bool,
        projected_source_session_ids: Vec<medousa_types::SessionId>,
    ) -> Result<PeerAssignmentProposal> {
        self.local_request(principal, &request).await?;
        self.hydrate(principal, &request, false).await?;
        let mut proposal = PeerAssignmentProposal {
            proposal_id: String::new(),
            request,
            expires_at,
            continue_owner,
        };
        proposal.proposal_id = proposal_identity(&proposal)?;
        let saved = proposal.clone();
        let store = self.store.clone();
        self.state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok(store
                    .record_proposal_with_source_sessions(&saved, &projected_source_session_ids))
            })
            .await??;
        Ok(proposal)
    }

    pub async fn review_proposal(
        &self,
        principal: &RequestPrincipal,
        channel: CoordinationChannelRef,
        proposal_id: String,
    ) -> Result<PeerAssignmentProposal> {
        let owner = actor(principal)?;
        let store = self.store.clone();
        let proposal = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    store.require_owner(&channel, &owner)?;
                    store.proposal(&channel, &proposal_id)
                })())
            })
            .await??;
        self.local_request(principal, &proposal.request).await?;
        Ok(proposal)
    }

    /// Persist the exact decision first; grant compilation is idempotent so a
    /// partial approval write can be finished without changing the snapshot.
    pub async fn decide_proposal(
        &self,
        principal: &RequestPrincipal,
        channel: CoordinationChannelRef,
        proposal_id: String,
        approved: bool,
    ) -> Result<()> {
        if !principal.capabilities().contains(Capability::AdminExecute) {
            bail!("proposal decision requires an operator");
        }
        let proposal = self
            .review_proposal(principal, channel.clone(), proposal_id.clone())
            .await?;
        if approved {
            self.hydrate(principal, &proposal.request, false).await?;
        }
        let decision = PeerProposalDecision {
            proposal_id,
            owner_principal_id: actor(principal)?,
            approved,
        };
        let store = self.store.clone();
        let snapshot = proposal.clone();
        let expires_at = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    store.decide_proposal(&channel, &decision)?;
                    if approved {
                        Ok(Some(store.proposal_execution_deadline(&snapshot)?))
                    } else {
                        Ok(None)
                    }
                })())
            })
            .await??;
        if let Some(expires_at) = expires_at {
            self.approve(
                principal,
                ExternalPeerAssignmentGrant {
                    request: proposal.request.clone(),
                    expires_at,
                },
            )
            .await?;
            if proposal.continue_owner {
                self.approve_owner_continuation(
                    principal,
                    PeerOwnerContinuationGrant {
                        request: proposal.request,
                        expires_at,
                    },
                )
                .await?;
            }
        }
        self.wake.notify_one();
        Ok(())
    }

    /// The operator's No. Before approval it records the denial; after
    /// approval, while the work has not started, it withdraws the approval by
    /// revoking its execution grant (a decision is never rewritten). Refusing
    /// grants nothing, so unlike approval it does not re-review the request:
    /// a request that no longer passes review can still be refused.
    pub async fn refuse_proposal(
        &self,
        principal: &RequestPrincipal,
        channel: CoordinationChannelRef,
        proposal_id: String,
    ) -> Result<()> {
        if !principal.capabilities().contains(Capability::AdminExecute) {
            bail!("proposal decision requires an operator");
        }
        let owner = actor(principal)?;
        let store = self.store.clone();
        self.state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    store.require_owner(&channel, &owner)?;
                    let proposal = store.proposal(&channel, &proposal_id)?;
                    if store
                        .proposal_decision(&proposal)?
                        .is_some_and(|decision| decision.approved)
                    {
                        store.withdraw_approved_proposal(&channel, &proposal_id, &owner)?;
                    } else {
                        store.decide_proposal(
                            &channel,
                            &PeerProposalDecision {
                                proposal_id,
                                owner_principal_id: owner,
                                approved: false,
                            },
                        )?;
                    }
                    Ok(())
                })())
            })
            .await??;
        self.wake.notify_one();
        Ok(())
    }

    pub async fn dispatch_approved_proposal(
        &self,
        principal: &RequestPrincipal,
        channel: CoordinationChannelRef,
        proposal_id: String,
    ) -> Result<Option<ExternalPeerAssignmentBinding>> {
        let owner = actor(principal)?;
        let store = self.store.clone();
        let proposal = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok(store.require_approved_proposal(&channel, &proposal_id, &owner))
            })
            .await??;
        // Repair partial grant compilation using only the already approved
        // snapshot. This cannot turn a pending/denied proposal into approval.
        self.decide_proposal(
            principal,
            proposal.request.channel.clone(),
            proposal.proposal_id.clone(),
            true,
        )
        .await?;
        let native = self.store.clone();
        let request = proposal.request.clone();
        let registered = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    if native.work_plan_for_assignment(&request)?.is_some() {
                        return Ok(Some(
                            native.peer_if_recorded(&request.channel, &request.assignment_id)?,
                        ));
                    }
                    Ok(None)
                })())
            })
            .await??;
        if let Some(binding) = registered {
            // Existing approval UI submits approve then dispatch. Accept work
            // into the durable controller; a reviewer waits for its dependency.
            self.wake.notify_one();
            return Ok(binding);
        }
        let binding = self.dispatch(principal, &proposal.request).await?;
        crate::peer_coordination_mesh::record_remote_peer_completion_destination_binding_admitted(
            &proposal.proposal_id,
            &binding,
        )
        .await?;
        Ok(Some(binding))
    }
}
