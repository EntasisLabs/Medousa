//! Model intent compilation. No approval or execution occurs here.
use super::*;
use medousa_types::coordination::context::conversation_range_digest;
use medousa_types::{
    ContextManifest, ContextManifestId, ConversationRangeSelection, ResolvedConversationRange,
    TranscriptEntryRef,
};

pub use medousa_types::work_participant::PeerProposalIntent;

fn identity(owner: &str, session: &SessionRef, key: &str) -> String {
    intent_identity(owner, session, key, false)
}

fn intent_identity(owner: &str, session: &SessionRef, key: &str, handoff: bool) -> String {
    let mut digest = Sha256::new();
    digest.update(if handoff {
        b"medousa/sender-handoff/v1\0".as_slice()
    } else {
        b"medousa/conversational-peer/v1\0".as_slice()
    });
    digest.update(serde_json::to_vec(&(owner, session, key)).expect("identity tuple"));
    format!("{:x}", digest.finalize())
}

impl LocalPeerDispatcher {
    pub(crate) async fn create_undertaking_for_owner(
        &self,
        owner: String,
        input: crate::daemon::work_units::WorkProjectCreateInput,
    ) -> Result<medousa_forge::model::WorkItem> {
        crate::daemon::forge_api::create_owned_undertaking(&self.state, owner, input)
            .await
            .map_err(anyhow::Error::msg)
    }

    pub async fn execution_target_inventory(
        &self,
    ) -> crate::workshop_contract::ExecutionTargetInventory {
        crate::daemon::core::execution_target_inventory_for_state(&self.state).await
    }

    pub(crate) async fn owned_work(
        &self,
        owner: &str,
        work_id: &str,
    ) -> Result<medousa_forge::model::WorkItem> {
        let forge = self.state.forge.clone();
        let owner = owner.to_string();
        let work_id = work_id.to_string();
        self.state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    let governed = forge.load(&medousa_forge::model::WorkId::from(work_id))?;
                    if governed.owner != owner {
                        bail!("governed Forge work does not belong to the authenticated owner");
                    }
                    Ok(governed)
                })())
            })
            .await?
    }

    pub async fn active_work_for_turn(
        &self,
        principal: &RequestPrincipal,
        include_terminal: bool,
    ) -> Result<serde_json::Value> {
        let owner = actor(principal)?;
        self.active_work_for_owner(owner, include_terminal).await
    }

    pub(crate) async fn active_work_for_owner(
        &self,
        owner: String,
        include_terminal: bool,
    ) -> Result<serde_json::Value> {
        let authority = crate::workshop_authority::current()
            .map_err(anyhow::Error::msg)?
            .clone();
        let runtime_id = self.local_runtime_id.clone();
        let forge = self.state.forge.clone();
        let owner_for_items = owner.clone();
        let (mut projects, truncated) = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                let mut items = forge
                    .list()?
                    .into_iter()
                    .filter(|item| {
                        item.owner == owner_for_items
                            && (include_terminal || !item.state.is_terminal())
                    })
                    .collect::<Vec<_>>();
                items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
                let truncated = items.len() > 128;
                items.truncate(128);
                let projects = items
                    .into_iter()
                    .map(|item| {
                        serde_json::json!({
                            "forge_work_id": item.id.to_string(),
                            "title": item.title,
                            "brief": item.brief,
                            "state": item.state.to_string(),
                            "workspace_mode": item.workspace_mode,
                            "active_attempt_count": item.active_attempts.len(),
                            "created_at": item.created_at,
                            "updated_at": item.updated_at,
                            "agent_sessions": [],
                        })
                    })
                    .collect::<Vec<_>>();
                Ok((projects, truncated))
            })
            .await?;
        let sessions = super::super::agents::discover_visible_agent_sessions(&owner).await;
        let mut unbound_agent_sessions = Vec::new();
        for session in sessions {
            if !include_terminal && (session.terminal || session.cancelled) {
                continue;
            }
            let Some(work_id) = session.forge_work_id.as_deref() else {
                unbound_agent_sessions.push(serde_json::to_value(session)?);
                continue;
            };
            if let Some(project) = projects.iter_mut().find(|project| {
                project
                    .get("forge_work_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(work_id)
            }) {
                project["agent_sessions"]
                    .as_array_mut()
                    .expect("project agent_sessions is an array")
                    .push(serde_json::to_value(session)?);
            }
        }
        Ok(serde_json::json!({
            "coverage": {
                "kind": "current_workshop",
                "complete_mesh": false,
                "authority_id": authority,
                "execution_runtime_id": runtime_id,
                "sources": ["forge", "acp_live_registry"],
                "note": "This inventory covers the current workshop. Connected-workshop federation is not yet included."
            },
            "generated_at": Utc::now(),
            "projects": projects,
            "coding_runtime_preferences": self.coding_preferences().await?,
            "coding_runtimes": LocalPeerCall { host: self, principal: RequestPrincipal::worker(owner.clone()) }.discover().await?,
            "unbound_agent_sessions": unbound_agent_sessions,
            "truncated": truncated,
            "policy": "Read-only inventory. Discovery does not adopt, delegate, cancel, steer, or grant authority."
        }))
    }

    pub async fn proposal_tool_result(
        &self,
        principal: &RequestPrincipal,
        proposal: PeerAssignmentProposal,
    ) -> Result<serde_json::Value> {
        let owner = self.local_request(principal, &proposal.request).await?;
        let store = self.store.clone();
        self.state.forge_execution.run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
            Ok((|| -> Result<_> {
                store.require_owner(&proposal.request.channel, &owner)?;
                let decision = store.proposal_decision(&proposal)?;
                    let binding = store.peer_if_recorded(&proposal.request.channel, &proposal.request.assignment_id)?;
                let status = proposal_status(decision.as_ref().map(|decision| decision.approved), binding.is_some());
                let handoff = store.handoff_view(&proposal.request.channel, &proposal.request.assignment_id)?;
                let inference = store.peer_inference(&proposal.request.channel, &proposal.request.assignment_id)?;
                Ok(serde_json::json!({"status": status, "inference": inference, "proposal": proposal, "decision": decision, "binding": binding, "started": binding.is_some(), "handoff": handoff}))
            })())
        }).await?
    }
    pub async fn discover_for_turn(
        &self,
        principal: &RequestPrincipal,
        session: SessionId,
    ) -> Result<serde_json::Value> {
        let owner = actor(principal)?;
        let discovery_session = session.clone();
        let owner_for_scope = owner.clone();
        let runtime = self.local_runtime_id.clone();
        let scope = self.state.forge_execution.run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
            Ok((|| -> Result<_> {
                if !crate::session_catalog::session_visible_to_profile(session.as_str(), &owner_for_scope) {
                    bail!("owner session is not visible");
                }
                let binding = crate::agent_mode_state::get_session_code_binding(session.as_str()).ok();
                let work = binding.filter(|binding| binding.execution_runtime_id.as_deref() == Some(runtime.as_str()))
                    .and_then(|binding| binding.work_id);
                let entries = crate::session_store::get_session_store().load_transcript_entries(&session);
                let through = entries.last().map_or(0, |entry| entry.entry_seq);
                Ok(serde_json::json!({"forge_work_id": work, "after_entry_seq": through.saturating_sub(32), "through_entry_seq": through}))
            })())
        }).await??;
        let peers = LocalPeerCall {
            host: self,
            principal: principal.clone(),
        }
        .discover()
        .await?;
        let adoptable = match scope.get("forge_work_id").and_then(|value| value.as_str()) {
            Some(work_id) => {
                super::super::agents::discover_adoptable_agent_sessions(&owner, work_id).await
            }
            None => Vec::new(),
        };
        let authority = crate::workshop_authority::current()
            .map_err(anyhow::Error::msg)?
            .clone();
        let external = super::super::agents::peer_catalogs(&owner).await;
        let native = if let Some(turn) =
            crate::agent_runtime::execution_context::active_turn_execution_context()
                .filter(|turn| turn.session_id().as_str() == discovery_session.as_str())
        {
            inference::native_models(turn.route().provider(), turn.route().model())
        } else {
            let config = super::super::ingest::resolve_session_runtime_config(
                &self.state,
                discovery_session.as_str(),
            )
            .await?;
            inference::native_models(&config.draft_provider, &config.draft_model)
        };
        // The ChatGPT account catalog is only a hint before the first Codex session.
        // Its app-server still has to advertise and confirm the exact selection.
        let codex_candidates = if !external.contains_key("codex")
            && peers.iter().any(|peer| {
                peer.target.runtime == ExternalPeerRuntime::Codex
                    && peer.availability == PeerAvailability::Ready
            }) {
            Some(inference::native_models("openai-codex", "")["models"].clone())
        } else {
            None
        };
        let reusable_sessions = self.stored(move |store| {
            let mut rows = Vec::new();
            let mut sessions = std::collections::HashSet::new();
            let mut requests = store.native_coder_sessions_for_owner_chat(&authority, &discovery_session, &owner)?;
            requests.sort_by_key(|request| std::cmp::Reverse(request.context.created_at));
            for request in requests {
                if !crate::session_catalog::session_visible_to_profile(request.execution_session.session_id.as_str(), &owner)
                    || !sessions.insert(request.execution_session.clone()) {
                    continue;
                }
                let terminal = store.receipt_if_recorded(&request.channel, &request.assignment_id)?.is_some();
                rows.push(serde_json::json!({
                    "agent_session_id": format!("medousa_coder_{}", request.assignment_id),
                    "session_id": request.execution_session.session_id,
                    "title": crate::session_history::display_name(request.execution_session.session_id.as_str()),
                    "forge_work_id": request.forge_work_id,
                    "runtime": "medousa", "terminal": terminal,
                    "inference":store.peer_inference(&request.channel, &request.assignment_id)?,
                    "continuation_route": "peer_handoff.existing_agent_session_id"
                }));
            }
            Ok(rows)
        }).await?;
        Ok(
            serde_json::json!({"peers": peers, "handoff_admissions": super::handoff::handoff_admissions(principal),
                "model_choices":{"medousa":native,"external_session_examples":external,"unverified_codex_candidates":codex_candidates,
                "policy":"Use exact model IDs. Native choices stay on the parent provider. External menus are session-specific and rechecked before prompting. Omit settings for defaults. Never change an adopted external session."}, "adoptable_sessions": adoptable, "reusable_sessions": reusable_sessions, "scope": scope, "coding_runtime_preferences": self.coding_preferences().await?, "policy": "Local workshop only. Propose may name an owned Forge project independently of the source chat. Omit runtime to use saved preferences; set it only for an explicit runtime request. Proposal is not approval or execution. Adopt only an exact agent_session_id returned here."}),
        )
    }

    pub async fn propose_for_turn(
        &self,
        principal: &RequestPrincipal,
        session_id: SessionId,
        intent: PeerProposalIntent,
    ) -> Result<PeerAssignmentProposal> {
        self.compile_proposal_for_turn(
            principal,
            session_id,
            intent,
            chrono::Duration::hours(1),
            None,
            None,
        )
        .await
    }

    pub(super) async fn compile_proposal_for_turn(
        &self,
        principal: &RequestPrincipal,
        session_id: SessionId,
        intent: PeerProposalIntent,
        ttl: chrono::Duration,
        admission: Option<medousa_types::work_handoff::PeerHandoffAdmission>,
        parent: Option<&crate::agent_runtime::execution_context::ProviderRoute>,
    ) -> Result<PeerAssignmentProposal> {
        let owner = actor(principal)?;
        if intent.request_key.trim().is_empty()
            || intent.request_key.len() > 128
            || intent.instructions.trim().is_empty()
            || intent.instructions.len() > 16 * 1024
            || intent.through_entry_seq <= intent.after_entry_seq
            || intent.through_entry_seq - intent.after_entry_seq > 256
        {
            bail!("proposal requires a bounded key, instructions, and 1-256 committed entries");
        }
        let authority = crate::workshop_authority::current()
            .map_err(anyhow::Error::msg)?
            .clone();
        let session = SessionRef {
            authority_id: authority.clone(),
            session_id,
        };
        let source_session = session.session_id.clone();
        let source_owner = owner.clone();
        let projected_source_session_ids = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<Vec<SessionId>> {
                    if !crate::session_catalog::session_visible_to_profile(
                        source_session.as_str(),
                        &source_owner,
                    ) {
                        bail!("owner session is not visible");
                    }
                    Ok(crate::session_store::get_session_store()
                        .load_derivation(&source_session)?
                        .map(|derived| {
                            derived
                                .derivation
                                .manifest
                                .sources
                                .into_iter()
                                .map(|source| source.selection.session.session_id)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default())
                })())
            })
            .await??;
        let channel = CoordinationChannelRef {
            authority_id: authority.clone(),
            channel_id: format!("peer_chat_{}", identity(&owner, &session, "channel")),
        };
        // New sender contracts cannot reinterpret legacy proposal/grant identities.
        let id = intent_identity(&owner, &session, &intent.request_key, admission.is_some());
        let assignment_id = format!("peer_assignment_{id}");
        let store = self.store.clone();
        let channel_copy = channel.clone();
        let saved_id = assignment_id.clone();
        let owner_copy = owner.clone();
        let session_copy = session.clone();
        let runtime = self.local_runtime_id.clone();
        let forge = self.state.forge.clone();
        let after = intent.after_entry_seq;
        let through = intent.through_entry_seq;
        let explicit_work = intent.forge_work_id.clone();
        let (work_id, work_state, source, previous) = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    if !crate::session_catalog::session_visible_to_profile(
                        session_copy.session_id.as_str(),
                        &owner_copy,
                    ) {
                        bail!("owner session is not visible");
                    }
                    let binding = explicit_work
                        .is_none()
                        .then(|| {
                            crate::agent_mode_state::get_session_code_binding(
                                session_copy.session_id.as_str(),
                            )
                        })
                        .transpose()
                        .map_err(anyhow::Error::msg)?;
                    let work =
                        proposal_work_id(explicit_work.as_deref(), binding.as_ref(), &runtime)?;
                    let governed = forge.load(&medousa_forge::model::WorkId::from(work.clone()))?;
                    if governed.owner != owner_copy {
                        bail!("governed Forge work does not belong to the authenticated owner");
                    }
                    let entries: Vec<_> = crate::session_store::get_session_store()
                        .load_transcript_entries(&session_copy.session_id)
                        .into_iter()
                        .filter(|entry| entry.entry_seq > after && entry.entry_seq <= through)
                        .collect();
                    if entries.len() as u64 != through - after
                        || entries
                            .iter()
                            .enumerate()
                            .any(|(offset, entry)| entry.entry_seq != after + offset as u64 + 1)
                    {
                        bail!("selected context is not contiguous committed history");
                    }
                    let refs: Vec<_> = entries
                        .iter()
                        .map(|entry| {
                            (
                                TranscriptEntryRef {
                                    session: session_copy.clone(),
                                    entry_id: entry.entry_id.clone(),
                                    entry_seq: entry.entry_seq,
                                },
                                entry.content_digest.clone(),
                            )
                        })
                        .collect();
                    let source = ResolvedConversationRange {
                        selection: ConversationRangeSelection {
                            session: session_copy.clone(),
                            after_entry_seq: Some(after),
                            through_entry_seq: through,
                        },
                        selection_digest: conversation_range_digest(
                            &session_copy,
                            refs.iter()
                                .map(|(reference, digest)| (reference, digest.as_str())),
                        ),
                    };
                    store.create_channel(&CoordinationChannelRecord {
                        channel: channel_copy.clone(),
                        owner_principal_id: owner_copy.clone(),
                        member_principal_ids: vec![owner_copy],
                        attached_sessions: vec![session_copy],
                    })?;
                    let previous = store.proposal_for_assignment(&channel_copy, &saved_id)?;
                    Ok((work, governed.state, source, previous))
                })())
            })
            .await??;
        // Exact retry keeps its already selected executor even when preferences
        // or availability have changed. Fallback is a pre-proposal decision only.
        let selected_runtime = match intent.runtime {
            Some(runtime) => runtime,
            None if previous.is_some() => previous.as_ref().unwrap().request.target.runtime,
            None if intent
                .existing_agent_session_id
                .as_deref()
                .is_some_and(|id| id.starts_with("medousa_coder_")) =>
            {
                ExternalPeerRuntime::Medousa
            }
            None => {
                let peers = LocalPeerCall {
                    host: self,
                    principal: principal.clone(),
                }
                .discover()
                .await?;
                self.coding_preferences().await?.select(&peers).ok_or_else(|| anyhow::anyhow!("none of the preferred coding runtimes are available; update coding runtime preferences or request an explicit runtime"))?
            }
        };
        // Inspect only new direct launches. Replays still need access to their
        // original receipt even after Forge has closed the work.
        if previous.is_none()
            && admission.is_some_and(|a| a.dispatches_immediately())
            && intent.existing_agent_session_id.is_none()
        {
            super::handoff::require_launchable_work(selected_runtime, work_state)?;
        }
        if let Some(agent_session_id) = intent.existing_agent_session_id.as_deref()
            && selected_runtime != ExternalPeerRuntime::Medousa
        {
            super::super::agents::require_adoptable_agent_session(
                &owner,
                &work_id,
                super::runtime_kind(selected_runtime).as_str(),
                agent_session_id,
            )
            .await?;
        }
        let created_at = previous
            .as_ref()
            .map_or_else(Utc::now, |proposal| proposal.request.context.created_at);
        let mut request = ExternalPeerAssignmentRequest {
            assignment_id,
            idempotency_key: format!("peer_command_{id}"),
            owner_principal_id: owner.clone(),
            owner_session: session,
            execution_session: self
                .execution_session(&channel, &format!("peer_assignment_{id}"))?,
            channel,
            target: ExternalPeerTarget {
                authority_id: authority,
                execution_runtime_id: self.local_runtime_id.clone(),
                runtime: selected_runtime,
            },
            context: ContextManifest {
                manifest_id: ContextManifestId::parse(format!("ctx_{}", &id[..32]))
                    .map_err(anyhow::Error::msg)?,
                sources: vec![source],
                created_by: owner,
                created_at,
            },
            instructions: intent.instructions,
            execution_grant_id: format!("peer_grant_{id}"),
            forge_work_id: work_id,
            existing_agent_session_id: intent.existing_agent_session_id,
            model: intent.model,
            reasoning_effort: intent.reasoning_effort,
        };
        // Validate before publishing a proposal, issuing a grant or claiming work.
        // An exact replay is bound to its original route even after a catalog change.
        if previous.is_none() && (request.model.is_some() || request.reasoning_effort.is_some()) {
            validate_assignment_request(&request).map_err(|e| LaunchRejected(e.to_string()))?;
            if selected_runtime == ExternalPeerRuntime::Medousa {
                let config;
                let (provider, model) = if let Some(route) = parent {
                    (route.provider(), route.model())
                } else {
                    config = super::super::ingest::resolve_session_runtime_config(
                        &self.state,
                        request.owner_session.session_id.as_str(),
                    )
                    .await?;
                    (config.draft_provider.as_str(), config.draft_model.as_str())
                };
                inference::validate_native(
                    provider,
                    model,
                    request.model.as_deref(),
                    request.reasoning_effort.as_deref(),
                )?;
            }
        }
        if request.target.runtime == ExternalPeerRuntime::Medousa
            && let Some(previous_turn) = request.existing_agent_session_id.clone()
        {
            let candidate = request.clone();
            request.execution_session = self
                .stored(move |store| {
                    Ok(store
                        .native_coder_reuse(&candidate, &previous_turn)?
                        .execution_session)
                })
                .await?;
        }
        if let Some(proposal) = previous {
            if proposal.request != request || proposal.continue_owner != intent.continue_owner {
                bail!("request key already belongs to a different immutable proposal");
            }
            self.hydrate(principal, &request, false).await?;
            // Repair an interrupted index write without altering the snapshot.
            let store = self.store.clone();
            let saved = proposal.clone();
            self.state
                .forge_execution
                .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                    Ok(store.record_proposal_with_source_sessions(
                        &saved,
                        &projected_source_session_ids,
                    ))
                })
                .await??;
            return Ok(proposal);
        }
        self.propose_assignment(
            principal,
            request,
            created_at + ttl,
            intent.continue_owner,
            projected_source_session_ids,
        )
        .await
    }
}

fn proposal_work_id(
    explicit: Option<&str>,
    binding: Option<&crate::daemon_api::SessionCodeBindingResponse>,
    runtime: &str,
) -> Result<String> {
    if let Some(work) = explicit {
        if work.is_empty() || work != work.trim() {
            bail!("explicit Forge work id must be nonempty and trimmed");
        }
        return Ok(work.to_string());
    }
    let binding = binding
        .filter(|binding| binding.execution_runtime_id.as_deref() == Some(runtime))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "select an owned Forge project on this workshop before proposing a coder"
            )
        })?;
    binding
        .work_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("select an owned Forge project before proposing a coder"))
}

fn proposal_status(approved: Option<bool>, has_custody: bool) -> &'static str {
    if has_custody {
        "peer_custody_recorded"
    } else if approved == Some(false) {
        "declined_requires_new_request_key"
    } else if approved == Some(true) {
        "approved_requires_operator_start"
    } else {
        "requires_operator_review"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_project_does_not_require_or_change_a_source_chat_binding() {
        assert_eq!(
            proposal_work_id(Some("work-selected"), None, "local").unwrap(),
            "work-selected"
        );
        assert!(proposal_work_id(None, None, "local").is_err());
        for invalid in ["", " work-selected", "work-selected "] {
            assert!(proposal_work_id(Some(invalid), None, "local").is_err());
        }
    }
    #[test]
    fn runtime_omission_uses_preferences_and_explicit_project_is_intent_only() {
        let intent: PeerProposalIntent = serde_json::from_value(serde_json::json!({"request_key":"code", "forge_work_id":"work-selected", "instructions":"Implement the change", "after_entry_seq":0, "through_entry_seq":1, "continue_owner":false})).unwrap();
        assert!(intent.runtime.is_none());
        assert_eq!(intent.forge_work_id.as_deref(), Some("work-selected"));
    }
    #[test]
    fn retries_report_custody_denial_and_pending_without_claiming_completion() {
        assert_eq!(proposal_status(None, false), "requires_operator_review");
        assert_eq!(
            proposal_status(Some(true), false),
            "approved_requires_operator_start"
        );
        assert_eq!(
            proposal_status(Some(false), false),
            "declined_requires_new_request_key"
        );
        assert_eq!(proposal_status(Some(true), true), "peer_custody_recorded");
    }
    #[test]
    fn model_intent_cannot_supply_execution_authority() {
        let base = serde_json::json!({"request_key":"review", "runtime":"cursor", "instructions":"Review changes", "after_entry_seq":0, "through_entry_seq":3, "continue_owner":true});
        assert!(serde_json::from_value::<PeerProposalIntent>(base.clone()).is_ok());
        let mut adoption = base.clone();
        adoption["existing_agent_session_id"] = serde_json::json!("agent-existing");
        assert!(serde_json::from_value::<PeerProposalIntent>(adoption).is_ok());
        for field in [
            "owner_principal_id",
            "session_id",
            "execution_runtime_id",
            "execution_grant_id",
            "approved",
            "context",
        ] {
            let mut spoofed = base.clone();
            spoofed[field] = serde_json::json!("spoofed");
            assert!(
                serde_json::from_value::<PeerProposalIntent>(spoofed).is_err(),
                "{field}"
            );
        }
    }
    #[test]
    fn request_identity_is_owner_session_and_authority_scoped() {
        let session = SessionRef {
            authority_id: AuthorityId::parse(format!("auth_{}", "a".repeat(64))).unwrap(),
            session_id: SessionId::parse("ses_owner").unwrap(),
        };
        assert_ne!(
            identity("owner", &session, "key"),
            intent_identity("owner", &session, "key", true)
        );
        assert_eq!(
            identity("owner", &session, "key"),
            identity("owner", &session, "key")
        );
        assert_ne!(
            identity("owner", &session, "key"),
            identity("other", &session, "key")
        );
        assert_ne!(
            identity("owner", &session, "key"),
            identity("owner", &session, "other")
        );
        let mut foreign = session.clone();
        foreign.authority_id = AuthorityId::parse(format!("auth_{}", "b".repeat(64))).unwrap();
        assert_ne!(
            identity("owner", &session, "key"),
            identity("owner", &foreign, "key")
        );
        foreign = session.clone();
        foreign.session_id = SessionId::parse("ses_other").unwrap();
        assert_ne!(
            identity("owner", &session, "key"),
            identity("owner", &foreign, "key")
        );
    }
}
