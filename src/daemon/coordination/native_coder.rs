//! Native Coder adapter: independent Forge-fenced turns and native receipts.
use super::*;
use crate::agent_runtime::coder_tools::CoderExecutionGuard;
use anyhow::Context;
use stasis::prelude::StasisError;

struct NativeCoderGuard {
    host: LocalPeerDispatcher,
    request: ExternalPeerAssignmentRequest,
    project_id: String,
}

impl CoderExecutionGuard for NativeCoderGuard {
    fn pins_inference_target(&self) -> bool {
        self.request.model.is_some() || self.request.reasoning_effort.is_some()
    }
    fn allows_worker_spawns(&self) -> bool {
        false
    }
    fn admission_service(&self) -> Option<Arc<medousa_forge::execution::ForgeExecutionService>> {
        Some(self.host.state.forge_execution.clone())
    }
    fn verify_tool(&self, tool: &str) -> stasis::prelude::Result<()> {
        self.verify()?;
        if !self
            .request
            .owner_session
            .session_id
            .as_str()
            .starts_with("session_peer_")
        {
            return Ok(());
        }
        let check = || -> Result<()> {
            let route = crate::peer_coordination_mesh::remote_assignment_source(&self.request)?;
            let identity = crate::pairing::DeviceIdentity::load_existing()?;
            let pairs = crate::pairing::store::PairingStore::new(identity.signing_key());
            let pair = pairs
                .get_by_phone_id(&route.source_device_id)?
                .context("source pairing removed")?;
            if route.pairing_id.as_deref() != Some(&pair.pairing_id)
                || pairs.is_revoked(&pair.pairing_id)?
                || !crate::pairing::service::pairing_trust_active(&pair, Utc::now())
                || !crate::mesh::grants::record_has_capability(
                    &pair,
                    crate::mesh::grants::CAP_TASK_REQUEST,
                )
            {
                bail!("source pairing no longer permits Coder execution");
            }
            if pair.role.allows_full_portal() {
                return Ok(());
            }
            let policy = crate::peer_execution_policy::PeerExecutionPolicyStore::default()
                .policy_for_peer(&pair.phone_id, &pair.pairing_id, true)?
                .policy;
            let domain = crate::peer_execution_policy::execution_tool_domain(tool);
            if !policy.enabled
                || policy.is_expired_at(Utc::now())
                || !policy.allow_agent_targeting
                || !policy.coder_work
                || !policy.allowed_tool_domains.contains(domain)
                || (!policy.host_shell
                    && (tool.starts_with("cognition_coder_shell_")
                        || tool.starts_with("cognition_shell_")))
                || (!policy.sandbox_execution && domain == "sandbox")
                || !policy.allowed_project_ids.contains(&self.project_id)
                || (domain == "web"
                    && policy.network_policy
                        == crate::peer_execution_policy::PeerNetworkPolicy::Deny)
            {
                bail!("current peer policy denies {tool} for this Coder assignment");
            }
            Ok(())
        };
        check().map_err(|error| StasisError::PortFailure(error.to_string()))
    }
    fn verify(&self) -> stasis::prelude::Result<()> {
        let verify = || -> Result<()> {
            self.host.verify_assignment_authority(&self.request)?;
            if !crate::session_catalog::session_visible_to_profile(
                self.request.owner_session.session_id.as_str(),
                &self.request.owner_principal_id,
            ) || self.request.context.sources.iter().any(|source| {
                !crate::session_catalog::session_visible_to_profile(
                    source.selection.session.session_id.as_str(),
                    &self.request.owner_principal_id,
                )
            }) {
                bail!("native Coder source context is no longer visible");
            }
            Ok(())
        };
        verify().map_err(|error| StasisError::PortFailure(error.to_string()))
    }
}

impl LocalPeerDispatcher {
    /// The grant deadline applies to starting an assignment. Once a local native
    /// Coder has started, each tool and message follows its owner's current access.
    pub(super) fn verify_assignment_authority(
        &self,
        request: &ExternalPeerAssignmentRequest,
    ) -> Result<()> {
        if request.target.runtime == ExternalPeerRuntime::Medousa
            && !request
                .owner_session
                .session_id
                .as_str()
                .starts_with("session_peer_")
            && let Some(record) = self
                .store
                .handoff(&request.channel, &request.assignment_id)?
            && record.work_unit_id.is_some()
            && self
                .store
                .peer_if_recorded(&request.channel, &request.assignment_id)?
                .is_some()
        {
            self.store.require_exact_grant(request)?;
            anyhow::ensure!(
                record.request == *request,
                "running handoff differs from its assignment"
            );
            super::super::owner_turn::verify_running_delegate(
                &record,
                &self.state.local_credentials,
            )
        } else {
            self.store.require_assignment_grant(request, Utc::now())
        }
    }

    /// Resolve an explicit image export through the same authority as an
    /// assignment message. The model never chooses the destination.
    pub(crate) async fn image_recipient(
        &self,
        owner: &str,
        session: &str,
        execution: &str,
    ) -> Result<String> {
        let authority = crate::workshop_authority::current()
            .map_err(anyhow::Error::msg)?
            .clone();
        let id = execution.to_owned();
        let parent = self
            .stored(move |store| {
                let request = store.native_coder_request(&authority, &id)?;
                if request.owner_session.authority_id != authority
                    || !crate::session_catalog::session_visible_to_profile(
                        request.owner_session.session_id.as_str(),
                        &request.owner_principal_id,
                    )
                {
                    bail!("Image recipient is unavailable");
                }
                Ok(request.owner_session.session_id.to_string())
            })
            .await?;
        self.verify_coder_message(owner, &parent, session, execution, None)
            .await?;
        Ok(parent)
    }

    pub(crate) async fn verify_coder_message(
        &self,
        owner: &str,
        sender: &str,
        target: &str,
        execution: &str,
        source_device: Option<&str>,
    ) -> Result<()> {
        let authority = crate::workshop_authority::current()
            .map_err(anyhow::Error::msg)?
            .clone();
        let id = execution.to_owned();
        let source_device = source_device.map(str::to_owned);
        let sender = sender.to_owned();
        let request = self
            .stored(move |store| {
                let request = store.native_coder_request(&authority, &id)?;
                if store
                    .receipt_if_recorded(&request.channel, &request.assignment_id)?
                    .is_some()
                {
                    bail!("Coder assignment has finished");
                }
                let owns_assignment = match source_device {
                    Some(device) => crate::peer_coordination_mesh::remote_sender_owns_assignment(
                        &device, &sender, &request,
                    )?,
                    None => request.owner_session.session_id.as_str() == sender,
                };
                if !owns_assignment {
                    bail!("only the originating session can address this assignment")
                }
                Ok(request)
            })
            .await?;
        if request.owner_principal_id != owner
            || request.execution_session.session_id.as_str() != target
        {
            bail!("message does not belong to this Coder assignment");
        }
        self.hydrate(&RequestPrincipal::worker(owner.to_string()), &request, true)
            .await?;
        Ok(())
    }

    pub(crate) async fn coding_preferences(&self) -> Result<CodingRuntimePreferences> {
        self.state
            .forge_execution
            .run(ExecutionClass::StoreIo, 64 * 1024, || {
                Ok((|| -> Result<_> {
                    let preferences = crate::session::load_tui_defaults()
                        .coding_runtime
                        .unwrap_or_default();
                    preferences.validate().map_err(anyhow::Error::msg)?;
                    Ok(preferences)
                })())
            })
            .await?
    }

    pub(crate) async fn native_coder_contract(
        &self,
        turn_id: &str,
        session_id: &str,
        owner: &str,
        work_id: Option<&str>,
    ) -> Result<Option<(Arc<dyn CoderExecutionGuard>, PeerReceiptSink)>> {
        if !turn_id.starts_with("medousa_coder_") {
            return Ok(None);
        }
        let store = self.store.clone();
        let authority = crate::workshop_authority::current()
            .map_err(anyhow::Error::msg)?
            .clone();
        let id = turn_id.to_string();
        let request = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok(store.native_coder_request(&authority, &id))
            })
            .await??;
        if request.execution_session.session_id.as_str() != session_id
            || request.owner_principal_id != owner
            || work_id != Some(request.forge_work_id.as_str())
        {
            bail!("native Coder turn does not match its admitted assignment");
        }
        self.hydrate(&RequestPrincipal::worker(owner.to_string()), &request, true)
            .await?;
        let project = self.owned_work(owner, &request.forge_work_id).await?;
        let project_id = project
            .workspace_environment()
            .context("assigned project has no working folder")?
            .repo
            .repo_id
            .to_string();
        let binding = native_binding(&request);
        Ok(Some((
            Arc::new(NativeCoderGuard {
                host: self.clone(),
                request,
                project_id,
            }),
            PeerReceiptSink {
                host: self.clone(),
                binding,
            },
        )))
    }

    pub(super) async fn assign_native_coder(
        &self,
        principal: &RequestPrincipal,
        request: &ExternalPeerAssignmentRequest,
        mut prompt: String,
    ) -> Result<ExternalPeerAssignmentBinding> {
        // Standalone proposals lack a captured parent turn. Resolve before custody
        // so unsupported choices never produce a running native assignment.
        let channel = request.channel.clone();
        let id = request.assignment_id.clone();
        let captured = self
            .stored(move |store| {
                Ok(store
                    .handoff_with_route(&channel, &id)?
                    .and_then(|(_, route)| route))
            })
            .await?;
        let route = if let Some(route) = captured {
            route
        } else {
            let config = super::super::ingest::resolve_session_runtime_config(
                &self.state,
                request.owner_session.session_id.as_str(),
            )
            .await?;
            inference::validate_native(
                &config.draft_provider,
                &config.draft_model,
                request.model.as_deref(),
                request.reasoning_effort.as_deref(),
            )?;
            let mut route = medousa_acp_client::coordination::store::handoff::NativeCoderRoute {
                stage_routing: medousa_types::StageRoutingMatrix::default_for(
                    &config.draft_provider,
                    &config.draft_model,
                ),
                provider: config.draft_provider,
                model: config.draft_model,
                reasoning_effort: config.reasoning_effort,
                response_depth_mode: config.response_depth_mode,
            };
            inference::apply_native(
                &mut route,
                request.model.as_deref(),
                request.reasoning_effort.as_deref(),
            );
            route
        };
        let inference = inference::native_snapshot(&route);
        let binding = native_binding(request);
        let store = self.store.clone();
        let saved = request.clone();
        let saved_binding = binding.clone();
        let forge = self.state.forge.clone();
        let turn_id = binding.agent_session_id.clone();
        let lease = self
            .state
            .forge_execution
            .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                Ok((|| -> Result<_> {
                    // Reject known lifecycle blockers before recording custody or
                    // advertising a running peer. The real lease acquisition still
                    // checks state atomically, so this does not bypass fencing.
                    let work = forge.load(&medousa_forge::model::WorkId::from(
                        saved.forge_work_id.clone(),
                    ))?;
                    validate_native_work_state(work.state)?;
                    let lease = store
                        .try_native_execution_lock(&saved_binding)?
                        .context("native Coder execution is already held")?;
                    store.record_native_coder(&turn_id, &saved)?;
                    // Native custody is committed before a fast turn can finish.
                    store.record_peer_inference(&saved, &inference)?;
                    store.record_peer(&saved_binding)?;
                    let handoff = store.handoff(&saved.channel, &saved.assignment_id)?;
                    crate::session_catalog::ensure_named_session_for_profile(
                        saved.execution_session.session_id.as_str(),
                        Some(
                            handoff
                                .and_then(|handoff| handoff.session_title)
                                .or_else(|| {
                                    crate::session_history::display_name(
                                        saved.execution_session.session_id.as_str(),
                                    )
                                })
                                .unwrap_or_else(|| "Medousa Coder".into()),
                        ),
                        &saved.owner_principal_id,
                    )
                    .map_err(anyhow::Error::msg)?;
                    Ok(lease)
                })())
            })
            .await??;
        self.native_executions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(binding.agent_session_id.clone(), lease);
        let launch = async {
            prompt.push_str(concat!(
                "\n\nNative assignment execution policy: complete this work in the current admitted Coder turn. ",
                "Do not spawn child workers or use turn.begin_work; their assignment grant is not inherited. ",
                "Additional parallel work requires separate scoped assignments from the coordinator.",
            ));
            let origin = request.owner_session.session_id.as_str();
            if !origin.starts_with("session_peer_") {
                prompt.push_str(&format!(
                    " During this assignment you can contact the originating chat directly with cognition_agent_message action=send target={origin:?} for questions or material updates. You may send first."
                ));
            }
            let execution_session = request.execution_session.session_id.to_string();
            let mut turn = self
                .state
                .forge_execution
                .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                    Ok(
                        crate::session_mapping::build_interactive_turn_request_for_ingest(
                            &execution_session,
                            prompt,
                            &route.provider,
                            &route.model,
                            &route.response_depth_mode,
                            &route.reasoning_effort,
                            None,
                            None,
                            None,
                            None,
                        ),
                    )
                })
                .await?;
            turn.stage_routing = route.stage_routing;
            turn.persist_user_turn = false;
            turn.identity_user_id = Some(request.owner_principal_id.clone());
            turn.agent_mode = Some(medousa_types::AgentModeId::Coder);
            turn.code_context = Some(medousa_types::CodeIntentContext {
                work_id: Some(request.forge_work_id.clone()),
                ..Default::default()
            });
            self.hydrate(principal, request, true).await?;
            // Ticket admission constructs another agent turn. Poll it as its own
            // task so the assigning Assistant's tool and provider frames have
            // unwound before constructing Coder. Dropping the pending handoff
            // also cancels unfinished admission.
            let state = self.state.clone();
            let owner = request.owner_principal_id.clone();
            let turn_id = binding.agent_session_id.clone();
            let mut admission = tokio::task::JoinSet::new();
            admission.spawn(async move {
                super::super::interactive::spawn_turn_ticket(
                    &state,
                    RequestPrincipal::worker(owner),
                    turn_id,
                    crate::turn_ticket::TurnTicketMode::Interactive,
                    turn,
                    None,
                    None,
                )
                .await
            });
            admission.join_next().await.expect("one ticket admission task")?
                .map_err(|(_, message)| anyhow::anyhow!(message))?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = launch {
            let failure = crate::turn_failure::TurnFailure::from_debug(&format!("{error:#}"));
            let diagnostic =
                crate::agent_runtime::coder_evidence::redact_evidence_text(&failure.debug_message);
            tracing::warn!(
                target: "medousa::turn",
                turn_id = %binding.agent_session_id,
                session_id = %request.execution_session.session_id,
                category = failure.category_label(),
                retryable = failure.retryable,
                debug_message = %crate::text_budget::truncate_text_for_budget(&diagnostic, 4096),
                "native_coder_launch_failed"
            );
            let result = terminal_result(
                medousa_types::TurnCompletionOutcomeV3::Failed,
                "",
                Some(&failure.operator_message),
                &binding.agent_session_id,
                request.execution_session.session_id.as_str(),
            );
            PeerReceiptSink {
                host: self.clone(),
                binding: binding.clone(),
            }
            .terminal(PeerAssignmentOutcome::Interrupted, result.clone())
            .await?;
            return Err(anyhow::anyhow!(result));
        }
        Ok(binding)
    }
}

fn validate_native_work_state(state: medousa_forge::model::WorkState) -> Result<()> {
    use medousa_forge::model::WorkState;
    if !matches!(
        state,
        WorkState::Ready | WorkState::Executing | WorkState::AwaitingReview
    ) {
        let failure = crate::turn_failure::TurnFailure::from_debug(&format!(
            "invalid transition: work is {state}, cannot begin attempt"
        ));
        bail!("{}", failure.operator_message);
    }
    Ok(())
}

fn native_binding(request: &ExternalPeerAssignmentRequest) -> ExternalPeerAssignmentBinding {
    ExternalPeerAssignmentBinding {
        assignment_id: request.assignment_id.clone(),
        owner_principal_id: request.owner_principal_id.clone(),
        channel: request.channel.clone(),
        target: request.target.clone(),
        execution_session: request.execution_session.clone(),
        agent_session_id: format!("medousa_coder_{}", request.assignment_id),
    }
}

/// Keep raw errors out of coordinator/model context, but never return an
/// untraceable generic failure. The reference joins to the daemon diagnostic.
pub(crate) fn terminal_result(
    outcome: medousa_types::TurnCompletionOutcomeV3,
    aggregate_text: &str,
    operator_message: Option<&str>,
    turn_id: &str,
    session_id: &str,
) -> String {
    if matches!(
        outcome,
        medousa_types::TurnCompletionOutcomeV3::Failed
            | medousa_types::TurnCompletionOutcomeV3::Fatal
            | medousa_types::TurnCompletionOutcomeV3::FuseExhausted
    ) {
        // A failure without explicit operator copy must not expose partial
        // model output or a raw provider error as its explanation.
        let fallback = crate::turn_failure::TurnFailure::from_debug(aggregate_text);
        let message = operator_message
            .filter(|message| !message.trim().is_empty())
            .unwrap_or(&fallback.operator_message);
        return format!(
            "{message}\nFailure reference: turn_id={turn_id} session_id={session_id}. Inspect this assignment's recorded activity and current worktree before continuing. Do not replay actions that may have completed."
        );
    }
    operator_message.unwrap_or(aggregate_text).to_string()
}

pub(crate) fn terminal_outcome(
    outcome: medousa_types::TurnCompletionOutcomeV3,
) -> PeerAssignmentOutcome {
    match outcome {
        medousa_types::TurnCompletionOutcomeV3::Completed => PeerAssignmentOutcome::Completed,
        medousa_types::TurnCompletionOutcomeV3::Cancelled => PeerAssignmentOutcome::Cancelled,
        medousa_types::TurnCompletionOutcomeV3::Checkpointed
        | medousa_types::TurnCompletionOutcomeV3::NeedsInput => PeerAssignmentOutcome::Interrupted,
        _ => PeerAssignmentOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use medousa_types::TurnCompletionOutcomeV3 as Outcome;

    #[test]
    fn native_admission_rejects_non_executable_states() {
        use medousa_forge::model::WorkState;
        for state in [
            WorkState::Ready,
            WorkState::Executing,
            WorkState::AwaitingReview,
        ] {
            assert!(validate_native_work_state(state).is_ok());
        }
        for state in [
            WorkState::Draft,
            WorkState::Provisioning,
            WorkState::Sealing,
            WorkState::ApplyingDecision,
            WorkState::Accepted,
            WorkState::Discarded,
            WorkState::Failed,
        ] {
            assert!(validate_native_work_state(state).is_err(), "{state}");
        }
        assert!(
            validate_native_work_state(WorkState::Accepted)
                .unwrap_err()
                .to_string()
                .contains("already accepted")
        );
    }

    #[test]
    fn failed_receipt_without_operator_copy_never_exposes_raw_output() {
        let result = terminal_result(
            Outcome::Failed,
            "private partial output secret=do-not-surface",
            None,
            "turn-test",
            "session-test",
        );
        assert!(!result.contains("private partial output"));
        assert!(!result.contains("do-not-surface"));
        assert!(result.contains("turn_id=turn-test"));
        let failure = crate::turn_failure::TurnFailure::from_debug(
            "invalid transition: work work-test is accepted, cannot begin attempt",
        );
        let result = terminal_result(
            Outcome::Failed,
            "",
            Some(&failure.operator_message),
            "turn-test",
            "session-test",
        );
        assert!(result.contains("already accepted"));
        assert!(result.contains("new undertaking"));
    }

    #[test]
    fn failed_native_receipts_include_a_traceable_reference() {
        for outcome in [Outcome::Failed, Outcome::Fatal, Outcome::FuseExhausted] {
            let result = terminal_result(
                outcome,
                "partial work",
                Some("Medousa couldn't complete this turn."),
                "turn-test",
                "session-test",
            );
            assert!(result.contains("Medousa couldn't complete"));
            assert!(result.contains("turn_id=turn-test session_id=session-test"));
            assert!(!result.contains("partial work"));
            assert!(result.contains("Do not replay"));
        }
        assert_eq!(
            terminal_result(
                Outcome::Completed,
                "done",
                None,
                "turn-test",
                "session-test"
            ),
            "done"
        );
        assert_eq!(
            terminal_result(
                Outcome::NeedsInput,
                "question",
                None,
                "turn-test",
                "session-test"
            ),
            "question"
        );
    }

    #[test]
    fn only_completed_native_turns_satisfy_the_executor_stage() {
        assert_eq!(
            terminal_outcome(Outcome::Completed),
            PeerAssignmentOutcome::Completed
        );
        for outcome in [Outcome::Checkpointed, Outcome::NeedsInput] {
            assert_eq!(
                terminal_outcome(outcome),
                PeerAssignmentOutcome::Interrupted
            );
        }
        for outcome in [Outcome::Fatal, Outcome::Failed, Outcome::FuseExhausted] {
            assert_eq!(terminal_outcome(outcome), PeerAssignmentOutcome::Failed);
        }
        assert_eq!(
            terminal_outcome(Outcome::Cancelled),
            PeerAssignmentOutcome::Cancelled
        );
    }
}
