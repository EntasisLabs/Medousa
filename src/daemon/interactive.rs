//! Interactive turns, turn tickets, and session active-turn handlers.

use std::sync::Arc;

use medousa_engine::{
    Principal, TurnEnvelope, TurnLifecyclePorts, TurnStreamRegistryPort, run_turn,
};

use axum::Json;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use crate::channel_delivery;
use crate::daemon::ingest::{
    record_job_delivery_pending, resolve_api_model_routing, resolve_session_runtime_config,
    stream_events_from_registry,
};
use crate::daemon_api::{
    CreateTurnTicketRequest, InteractiveTurnRequest, InteractiveTurnResponse,
    SessionActiveTurnsResponse, SessionDeleteQuery, SessionDeleteResponse, TurnTicketRecord,
    TurnTicketResponse,
};
use axum::response::Response;

use crate::daemon::state::AppState;

fn apply_bot_world_continuity(
    surface: &mut Option<medousa_types::TurnSurfaceContext>,
    binding: Option<&medousa_types::BotWorldBinding>,
) -> Result<(), String> {
    let Some(binding) = binding else {
        return Ok(());
    };
    let surface = surface.get_or_insert_with(medousa_types::TurnSurfaceContext::default);
    // An explicit per-turn user selection wins without mutating the durable
    // Bot preference. Omission is the only path that inherits continuity.
    if !surface.selected_worlds.is_empty() {
        return Ok(());
    }
    surface.selected_worlds = crate::turn_scope::normalize_turn_world_selections(vec![
        medousa_types::TurnWorldSelection {
            world_id: binding.world_id.clone(),
            execution_runtime_id: binding.execution_runtime_id.clone(),
        },
    ])?;
    Ok(())
}

fn ticket_record_from_ticket(ticket: &crate::turn_ticket::TurnTicket) -> TurnTicketRecord {
    TurnTicketRecord {
        turn_id: ticket.turn_id.clone(),
        session_id: ticket.session_id.clone(),
        mode: ticket.mode,
        phase: ticket.phase,
        stream_url: ticket.stream_url.clone(),
        prompt_preview: ticket.prompt_preview.clone(),
        workspace_card_id: ticket.workspace_card_id.clone(),
        composer_handoff: ticket.composer_handoff(),
        started_at: ticket.started_at,
        updated_at: ticket.updated_at,
    }
}

pub fn build_interactive_request_from_ticket(
    request: &CreateTurnTicketRequest,
    provider: String,
    model: String,
    stage_routing: crate::stage_routing::StageRoutingMatrix,
) -> InteractiveTurnRequest {
    InteractiveTurnRequest {
        session_id: request.session_id.clone(),
        prompt: request.prompt.clone(),
        agent_mode: request.agent_mode,
        code_context: request.code_context.clone(),
        code_project_setup_authorized: request.code_project_setup_authorized,
        worker_execution_target: request.worker_execution_target.clone(),
        persist_user_turn: request.persist_user_turn,
        response_depth_mode: request.response_depth_mode.clone(),
        reasoning_effort: request.reasoning_effort.clone(),
        provider,
        model,
        stage_routing,
        surface: request.surface.clone(),
        host_context: request.host_context.clone(),
        max_tool_rounds: None,
        retry_runtime_max_rounds: None,
        manuscript_id: request.manuscript_id.clone(),
        additional_manuscript_ids: request.additional_manuscript_ids.clone(),
        suggested_capability_ids: request.suggested_capability_ids.clone(),
        scheduled_tool_allowlist: None,
        voice_preset_id: request.voice_preset_id.clone(),
        voice_appendix: request.voice_appendix.clone(),
        media_refs: request.media_refs.clone(),
        liquid_interactions: request.liquid_interactions.clone(),
        identity_user_id: request.identity_user_id.clone(),
        wake: None,
    }
}

pub async fn spawn_turn_ticket(
    state: &AppState,
    principal: crate::request_principal::RequestPrincipal,
    turn_id: String,
    mode: crate::turn_ticket::TurnTicketMode,
    mut interactive_request: InteractiveTurnRequest,
    workspace_card_id: Option<String>,
    request_fingerprint: Option<String>,
) -> Result<TurnTicketResponse, (StatusCode, String)> {
    if let Some(context) = interactive_request.host_context.as_ref() {
        crate::agent_runtime::host_context::validate_references(context)
            .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    }
    // Every admission path, including background jobs, must carry the bound
    // profile into runtime identity and durable continuations.
    apply_principal_identity(&principal, &mut interactive_request.identity_user_id);
    let session_id = crate::session_storage::SessionId::parse(&interactive_request.session_id)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    if let Some(surface) = interactive_request.surface.as_mut() {
        surface.selected_worlds = crate::turn_scope::normalize_turn_world_selections(
            std::mem::take(&mut surface.selected_worlds),
        )
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    }
    let principal_profile_id = principal
        .profile_id()
        .map(str::to_string)
        .unwrap_or_else(|| state.workshop_identity_user_id());
    if turn_id.starts_with(crate::creative_jobs::TURN_PREFIX) {
        crate::creative_jobs::verify_admission(&principal, &turn_id, &interactive_request).await?;
    }
    let callback_origin = if turn_id.starts_with("agent_message_") {
        crate::agent_messaging::verify_admission(&principal, &turn_id, &interactive_request)
            .await
            .map_err(|error| (StatusCode::CONFLICT, error.to_string()))?
    } else if principal.kind() == crate::request_principal::PrincipalKind::Continuation
        && let Some(handle) = turn_id.strip_prefix("process_")
    {
        crate::process_supervisor::owner_turn_for_result(
            handle,
            session_id.as_str(),
            &principal_profile_id,
        )
        .map(|turn| crate::agent_messaging::CallbackOrigin {
            turn,
            recovery: None,
        })
    } else {
        None
    };
    if turn_id.starts_with("handoff_wake_") || session_id.as_str().starts_with("ses_handoff_") {
        return Err((
            StatusCode::CONFLICT,
            "handoff results are delivered to the originating session".into(),
        ));
    }
    let native_model_wake = turn_id
        .starts_with(medousa_types::work_coordinator::WORK_COORDINATOR_TURN_PREFIX)
        || session_id
            .as_str()
            .starts_with(medousa_types::work_coordinator::WORK_COORDINATOR_SESSION_PREFIX);
    let bot_identity = if native_model_wake {
        crate::daemon::work_units::model_wake::verify_admission(
            &principal,
            &turn_id,
            &interactive_request,
        )
        .await
        .map_err(|error| (StatusCode::CONFLICT, error.to_string()))?;
        None
    } else {
        let session_id_for_bot = session_id.to_string();
        let bot_resolution = tokio::task::spawn_blocking(move || {
            crate::bot_profiles::BotProfileStore::daemon_default()
                .resolve_session(&principal_profile_id, &session_id_for_bot)
        })
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("resolve Bot binding: {error}"),
            )
        })?;
        if let Some(bot) = bot_resolution.bot.as_ref() {
            crate::identity_manuscript::build_manuscript_context(&bot.primary_manuscript_id)
                .map_err(|error| {
                    (
                        StatusCode::CONFLICT,
                        format!(
                            "Bot '{}' references an unavailable primary Specialist: {error}",
                            bot.display_name
                        ),
                    )
                })?;
            for manuscript_id in &bot.additional_manuscript_ids {
                crate::identity_manuscript::build_manuscript_context(manuscript_id).map_err(
                |error| {
                    (
                        StatusCode::CONFLICT,
                        format!(
                            "Bot '{}' references unavailable Specialist '{manuscript_id}': {error}",
                            bot.display_name
                        ),
                    )
                },
            )?;
            }
            interactive_request.manuscript_id = Some(bot.primary_manuscript_id.clone());
            interactive_request.additional_manuscript_ids =
                (!bot.additional_manuscript_ids.is_empty())
                    .then(|| bot.additional_manuscript_ids.clone());
            apply_bot_world_continuity(
                &mut interactive_request.surface,
                bot.world_binding.as_ref(),
            )
            .map_err(|error| {
                (
                    StatusCode::CONFLICT,
                    format!(
                        "Bot '{}' has invalid world continuity: {error}",
                        bot.display_name
                    ),
                )
            })?;
            Some(crate::agent_runtime::execution_context::BotTurnIdentity::from_profile(bot))
        } else {
            None
        }
    };
    let native_coder = if turn_id.starts_with("medousa_coder_") {
        let host = crate::daemon::coordination::local_coordination_host().ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                "native Coder host unavailable".to_string(),
            )
        })?;
        host.native_coder_contract(
            &turn_id,
            session_id.as_str(),
            interactive_request
                .identity_user_id
                .as_deref()
                .unwrap_or_default(),
            interactive_request
                .code_context
                .as_ref()
                .and_then(|context| context.work_id.as_deref()),
        )
        .await
        .map_err(|error| (StatusCode::CONFLICT, error.to_string()))?
    } else {
        None
    };
    let admission = crate::session_deletion::acquire_mutation(&session_id)
        .map_err(|error| (StatusCode::CONFLICT, error))?;
    let session_id_text = session_id.to_string();
    let delivery_target =
        channel_delivery::delivery_target_from_interactive_turn(&interactive_request, &turn_id);
    let continuation_scope = crate::turn_continuation::TurnContinuationScope {
        turn_correlation_id: turn_id.clone(),
        session_id: interactive_request.session_id.clone(),
        identity_user_id: Some(
            interactive_request
                .identity_user_id
                .clone()
                .unwrap_or_else(|| state.workshop_identity_user_id()),
        ),
        original_prompt: interactive_request.prompt.clone(),
        delivery_target: Some(delivery_target.clone()),
        provider: interactive_request.provider.clone(),
        model: interactive_request.model.clone(),
        response_depth_mode: interactive_request.response_depth_mode.clone(),
        supports_ui_artifacts: crate::ui_present_tools::surface_supports_ui_artifacts(
            interactive_request.surface.as_ref(),
        ),
        supports_liquid_markdown: interactive_request
            .surface
            .as_ref()
            .is_some_and(|surface| surface.supports_liquid_markdown),
        supports_browser_host: crate::browser_tools::surface_supports_browser_host(
            interactive_request.surface.as_ref(),
        ),
        browser_driver_id: interactive_request
            .surface
            .as_ref()
            .and_then(|surface| surface.browser_driver_id.clone()),
        selected_worlds: interactive_request
            .surface
            .as_ref()
            .map(|surface| surface.selected_worlds.clone())
            .unwrap_or_default(),
        channel_surface: interactive_request
            .surface
            .as_ref()
            .and_then(|surface| surface.channel_surface.clone()),
    };
    let (principal, owner_request_turn) = if callback_origin.is_some()
        || (interactive_request.persist_user_turn && principal.credential_id().is_some())
    {
        let owner = continuation_scope
            .identity_user_id
            .clone()
            .unwrap_or_default();
        super::owner_turn::bind(
            state,
            principal,
            owner,
            session_id.to_string(),
            turn_id.clone(),
            callback_origin.as_ref().map(|origin| origin.turn.clone()),
            callback_origin
                .as_ref()
                .is_some_and(|origin| origin.recovery.is_some()),
        )
        .await
        .map_err(|error| (StatusCode::FORBIDDEN, error.to_string()))?
    } else {
        (principal, None)
    };
    let mut execution_context = crate::agent_runtime::execution_context::TurnExecutionContext::new(
        turn_id.clone(),
        turn_id.clone(),
        session_id,
        principal,
        crate::agent_runtime::execution_context::ProviderRoute::new(
            interactive_request.provider.clone(),
            interactive_request.model.clone(),
        )
        .with_settings(
            interactive_request.stage_routing.clone(),
            &interactive_request.reasoning_effort,
        ),
        crate::agent_runtime::execution_context::SurfaceCapabilities {
            ui_artifacts: continuation_scope.supports_ui_artifacts,
            liquid_markdown: continuation_scope.supports_liquid_markdown,
            browser_host: continuation_scope.supports_browser_host,
        },
        tokio_util::sync::CancellationToken::new(),
        turn_id
            .starts_with(crate::creative_jobs::TURN_PREFIX)
            .then(|| std::time::Instant::now() + std::time::Duration::from_secs(30 * 60)),
        continuation_scope.clone(),
    )
    .with_owner_request_turn(owner_request_turn)
    .with_wake_source(
        interactive_request
            .wake
            .as_ref()
            .map(|wake| wake.source)
            .unwrap_or(medousa_types::wake::WakeSource::Human),
    );
    execution_context = execution_context.with_resource_references(
        interactive_request
            .host_context
            .as_ref()
            .map(|context| context.references.clone())
            .unwrap_or_default(),
    );
    if let Some(bot_identity) = bot_identity {
        execution_context = execution_context.with_bot_identity(bot_identity);
    }
    if let Some(target) = interactive_request.worker_execution_target.clone() {
        execution_context = execution_context.with_worker_execution_target(target);
    }
    let execution_lease = state
        .platform
        .agent_handle()
        .execution_registry
        .admit(execution_context)
        .map_err(|error| (StatusCode::TOO_MANY_REQUESTS, error.to_string()))?;
    let execution_context = execution_lease.context().clone();

    let stream_port = crate::engine_adapters::turn_stream_registry_adapter(
        state.interactive_turn_streams.clone(),
    );
    if !stream_port
        .register_stream_for_session(&turn_id, &session_id_text)
        .await
    {
        return Err((
            StatusCode::CONFLICT,
            format!("turn stream already registered for '{turn_id}'"),
        ));
    }
    let stream_entry = state
        .interactive_turn_streams
        .read()
        .await
        .get(&turn_id)
        .cloned()
        .expect("turn stream registered");

    let stream_url = format!(
        "{}/v1/interactive/turn/{}/stream",
        state.daemon_base_url.trim_end_matches('/'),
        turn_id
    );
    let now = Utc::now();
    let recovery = callback_origin.and_then(|origin| origin.recovery);
    let prompt_preview = if recovery.is_some() {
        String::new()
    } else {
        crate::turn_ticket::prompt_preview(&interactive_request.prompt)
    };
    let ticket = crate::turn_ticket::TurnTicket {
        turn_id: turn_id.clone(),
        session_id: session_id_text.clone(),
        mode,
        phase: crate::turn_ticket::TurnTicketPhase::Accepted,
        stream_url: stream_url.clone(),
        prompt_preview: prompt_preview.clone(),
        workspace_card_id: workspace_card_id.clone(),
        started_at: now,
        updated_at: now,
    };

    if let Err(conflict) = crate::turn_ticket::register_with_visibility(
        &state.turn_tickets,
        ticket,
        recovery.is_some(),
    )
    .await
    {
        stream_port.drop_stream(&turn_id).await;
        return Err((StatusCode::CONFLICT, conflict.message));
    }
    drop(admission);

    if mode == crate::turn_ticket::TurnTicketMode::Background
        && let Some(job_id) = workspace_card_id.as_deref()
    {
        let store = crate::workspace::ask_job_store::ask_job_store();
        let persisted = async {
            store.try_register_pending(crate::workspace::ask_job_store::AskJobRecord {
                job_id: job_id.to_string(),
                request_fingerprint,
                prompt: interactive_request.prompt.clone(),
                status: crate::workspace::ask_job_store::AskJobStatus::Pending,
                output_text: None,
                interim_text: None,
                error: None,
                session_id: session_id_text.clone(),
                manuscript_id: interactive_request.manuscript_id.clone(),
                additional_manuscript_ids: interactive_request.additional_manuscript_ids.clone(),
                suggested_capability_ids: interactive_request.suggested_capability_ids.clone(),
                model_hint: None,
                created_at_utc: now,
                updated_at_utc: now,
                finished_at_utc: None,
                archived: false,
                journal_path: None,
                notified_channel: None,
            })?;
            store.try_mark_running(job_id)?;
            crate::workspace::persist::flush_persist_writer().await?;
            Ok::<(), crate::persistence::PersistenceError>(())
        }
        .await;
        if let Err(error) = persisted {
            let message = format!("background work could not be durably accepted: {error}");
            store.mark_failed(job_id, message.clone());
            stream_port.drop_stream(&turn_id).await;
            crate::turn_ticket::clear_turn(&state.turn_tickets, &turn_id).await;
            return Err((StatusCode::SERVICE_UNAVAILABLE, message));
        }
    }

    state
        .channel_deliveries
        .write()
        .await
        .insert(turn_id.clone(), delivery_target.clone());
    record_job_delivery_pending(state, &turn_id).await;

    let stream_registry = state.interactive_turn_streams.clone();
    let stream_port_for_task = stream_port.clone();
    let turn_tickets = state.turn_tickets.clone();
    let cancelled_interactive_turns = state.cancelled_interactive_turns.clone();
    let cancelled_turns_cleanup = state.cancelled_interactive_turns.clone();
    let _composition = state.composition().clone();
    let agent_runtime = state.platform.agent_handle();
    let backend = state.backend.clone();
    let delivery_records = state.job_delivery_records.clone();
    let channel_deliveries = state.channel_deliveries.clone();
    let last_agent_turn_at = state.last_agent_turn_at.clone();
    let last_agent_turn_latency_ms = state.last_agent_turn_latency_ms.clone();
    let delivery = crate::agent_runtime::InteractiveTurnDeliveryContext {
        turn_key: turn_id.clone(),
        delivery_records,
        channel_deliveries,
        last_turn_at: last_agent_turn_at,
        last_turn_latency_ms: last_agent_turn_latency_ms,
        started: std::time::Instant::now(),
        delivery_target: delivery_target.clone(),
        dispatch_client: state.channel_dispatch_client.clone(),
    };
    let ask_job_id = workspace_card_id.clone();
    let ask_job_id_for_notify = ask_job_id.clone();
    let session_hooks = crate::agent_runtime::InteractiveTurnSessionHooks {
        recovery,
        cancelled_turns: Some(cancelled_interactive_turns),
        turn_ticket_registry: Some(turn_tickets.clone()),
        ask_job_id,
        native_coder_guard: native_coder.as_ref().map(|(guard, _)| guard.clone()),
        peer_receipt_sink: native_coder.map(|(_, sink)| sink),
        context_usage_by_session: Some(state.last_context_usage_by_session.clone()),
    };

    let turn_id_for_task = turn_id.clone();
    let project_state = state.clone();
    let envelope = TurnEnvelope::new(turn_id_for_task.clone(), Principal::operator())
        .with_correlation_id(turn_id_for_task.clone());
    let lifecycle_ports = TurnLifecyclePorts {
        tickets: Arc::new(crate::engine_adapters::TurnTicketPortAdapter(
            turn_tickets.clone(),
        )),
        streams: Arc::new(stream_port_for_task),
    };
    tokio::spawn(async move {
        let _execution_lease = execution_lease;
        let _handle = run_turn(lifecycle_ports, envelope, || async {
            Box::pin(crate::agent_runtime::run_daemon_interactive_turn(
                &turn_id_for_task,
                interactive_request,
                &backend,
                agent_runtime.as_ref(),
                project_state,
                stream_entry,
                Some(delivery),
                Some(continuation_scope),
                execution_context,
                Some(session_hooks),
            ))
            .await;

            if let Some(job_id) = ask_job_id_for_notify.as_deref() {
                crate::workspace::notify_workspace_event(
                    crate::workspace::WorkspaceDomainEvent::AskJobChanged {
                        job_id: job_id.to_string(),
                    },
                );
            } else {
                crate::workspace::notify_workspace_invalidate();
            }
        })
        .await;
        // The cancellation tombstone is only meaningful while this turn runs;
        // drop it now that the turn is finalized (the bounded set also caps it).
        cancelled_turns_cleanup
            .write()
            .await
            .remove(&turn_id_for_task);
        let _ = stream_registry;
    });

    let notice = match mode {
        crate::turn_ticket::TurnTicketMode::Interactive => {
            Some("interactive turn accepted; daemon agent runtime streaming active".to_string())
        }
        crate::turn_ticket::TurnTicketMode::Background => {
            Some("background turn accepted; streaming to attached clients".to_string())
        }
    };

    Ok(TurnTicketResponse {
        turn_id,
        session_id: session_id_text,
        mode,
        phase: crate::turn_ticket::TurnTicketPhase::Accepted,
        accepted_at_utc: now,
        stream_url,
        stream_ready: true,
        workspace_card_id,
        daemon_notice: notice,
    })
}

fn apply_principal_identity(
    principal: &crate::request_principal::RequestPrincipal,
    request_identity: &mut Option<String>,
) {
    // Bound profiles (including external agents) win over client-supplied identity.
    if let Some(bound) = principal.profile_id() {
        *request_identity = Some(bound.to_string());
    }
}

pub async fn create_turn_ticket(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::request_principal::RequestPrincipal>,
    Json(mut request): Json<CreateTurnTicketRequest>,
) -> Result<Json<TurnTicketResponse>, (StatusCode, String)> {
    let session_id = crate::session_storage::validate_session_id(&request.session_id)
        .map(str::to_string)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    if request.prompt.trim().is_empty() && request.media_refs.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "prompt is required".to_string()));
    }
    apply_principal_identity(&principal, &mut request.identity_user_id);

    let runtime_config = resolve_session_runtime_config(&state, &session_id)
        .await
        .map_err(|err| (StatusCode::SERVICE_UNAVAILABLE, err.to_string()))?;
    let (provider, model) = if request.provider.trim().is_empty() || request.model.trim().is_empty()
    {
        resolve_api_model_routing(request.model_hint.as_deref(), &runtime_config)
    } else {
        (request.provider.clone(), request.model.clone())
    };
    let stage_routing = request.stage_routing.clone().unwrap_or_else(|| {
        crate::stage_routing::StageRoutingMatrix::default_for(
            if provider.is_empty() {
                "openai"
            } else {
                provider.as_str()
            },
            if model.is_empty() {
                "gpt-4o-mini"
            } else {
                model.as_str()
            },
        )
    });

    let mut interactive_request =
        build_interactive_request_from_ticket(&request, provider, model, stage_routing);

    if interactive_request.reasoning_effort.trim().is_empty() {
        interactive_request.reasoning_effort = runtime_config.reasoning_effort.clone();
    }

    let (turn_id, workspace_card_id) = match request.mode {
        crate::turn_ticket::TurnTicketMode::Interactive => {
            (format!("daemon-turn-{}", Uuid::new_v4().simple()), None)
        }
        crate::turn_ticket::TurnTicketMode::Background => {
            let job_id = format!("medousa-daemon-ask-{}", Uuid::new_v4().simple());
            (job_id.clone(), Some(job_id))
        }
    };

    if request.mode == crate::turn_ticket::TurnTicketMode::Background
        && let Some(job_id) = workspace_card_id.as_deref()
    {
        interactive_request.session_id =
            crate::workspace::ask_job_store::ask_job_session_id(job_id);
    }

    spawn_turn_ticket(
        &state,
        principal,
        turn_id,
        request.mode,
        interactive_request,
        workspace_card_id,
        None,
    )
    .await
    .map(Json)
}

pub async fn get_turn_ticket(
    State(state): State<AppState>,
    AxumPath(turn_id): AxumPath<String>,
) -> Result<Json<TurnTicketRecord>, (StatusCode, String)> {
    let ticket = crate::turn_ticket::get_turn(&state.turn_tickets, &turn_id)
        .await
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("unknown turn id '{turn_id}'"),
            )
        })?;
    Ok(Json(ticket_record_from_ticket(&ticket)))
}

#[derive(Debug, Deserialize)]
pub struct ListSessionTurnsQuery {
    /// Accepted for API compatibility; listing currently always returns active turns.
    #[allow(dead_code)]
    active: Option<bool>,
}

pub async fn list_session_turns(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    Query(_query): Query<ListSessionTurnsQuery>,
) -> Result<Json<SessionActiveTurnsResponse>, (StatusCode, String)> {
    crate::session_storage::validate_session_id(&session_id)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let turns = crate::turn_ticket::list_active_for_session(&state.turn_tickets, &session_id).await;

    Ok(Json(SessionActiveTurnsResponse {
        session_id,
        turns: turns.iter().map(ticket_record_from_ticket).collect(),
    }))
}

pub async fn start_interactive_turn(
    State(state): State<AppState>,
    Extension(principal): Extension<crate::request_principal::RequestPrincipal>,
    Json(request): Json<InteractiveTurnRequest>,
) -> Result<Json<InteractiveTurnResponse>, (StatusCode, String)> {
    let mut identity_user_id = request.identity_user_id.clone();
    apply_principal_identity(&principal, &mut identity_user_id);
    let ticket_request = CreateTurnTicketRequest {
        session_id: request.session_id.clone(),
        prompt: request.prompt.clone(),
        agent_mode: request.agent_mode,
        code_context: request.code_context.clone(),
        code_project_setup_authorized: request.code_project_setup_authorized,
        worker_execution_target: request.worker_execution_target.clone(),
        mode: crate::turn_ticket::TurnTicketMode::Interactive,
        persist_user_turn: request.persist_user_turn,
        response_depth_mode: request.response_depth_mode.clone(),
        reasoning_effort: request.reasoning_effort.clone(),
        provider: request.provider.clone(),
        model: request.model.clone(),
        stage_routing: Some(request.stage_routing.clone()),
        surface: request.surface.clone(),
        host_context: request.host_context.clone(),
        model_hint: None,
        manuscript_id: request.manuscript_id.clone(),
        additional_manuscript_ids: request.additional_manuscript_ids.clone(),
        suggested_capability_ids: request.suggested_capability_ids.clone(),
        voice_preset_id: request.voice_preset_id.clone(),
        voice_appendix: request.voice_appendix.clone(),
        media_refs: request.media_refs.clone(),
        liquid_interactions: request.liquid_interactions.clone(),
        identity_user_id,
    };

    let (provider, model) = (
        ticket_request.provider.clone(),
        ticket_request.model.clone(),
    );
    let stage_routing = ticket_request
        .stage_routing
        .clone()
        .unwrap_or_else(|| request.stage_routing.clone());
    let interactive_request =
        build_interactive_request_from_ticket(&ticket_request, provider, model, stage_routing);
    let turn_id = format!("daemon-turn-{}", Uuid::new_v4().simple());

    let ticket = spawn_turn_ticket(
        &state,
        principal,
        turn_id,
        crate::turn_ticket::TurnTicketMode::Interactive,
        interactive_request,
        None,
        None,
    )
    .await?;

    Ok(Json(InteractiveTurnResponse {
        turn_id: ticket.turn_id,
        accepted_at_utc: ticket.accepted_at_utc,
        stream_url: ticket.stream_url,
        stream_ready: ticket.stream_ready,
        fallback_to_local: false,
        fallback_reason: None,
        daemon_notice: ticket.daemon_notice,
    }))
}

pub async fn delete_session_handler(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    Query(query): Query<SessionDeleteQuery>,
) -> Result<Json<SessionDeleteResponse>, (StatusCode, String)> {
    crate::daemon_handlers::delete_session(
        State(crate::daemon_handlers::SessionDeleteState {
            memory_operations: Some(state.platform.memory_operations()),
            sticky_store: crate::chat_sticky_tools::store_for_runtime(state.platform.composition())
                .ok(),
            turn_tickets: state.turn_tickets.clone(),
            turn_streams: Some(state.interactive_turn_streams.clone()),
        }),
        AxumPath(session_id),
        Query(query),
    )
    .await
}

pub async fn get_active_session_turn(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<crate::turn_ticket::ActiveSessionTurnResponse>, (StatusCode, String)> {
    crate::session_storage::validate_session_id(&session_id)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    Ok(Json(
        crate::turn_ticket::visible_interactive_turn(&state.turn_tickets, &session_id).await,
    ))
}

pub async fn cancel_active_session_turn(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<crate::turn_ticket::CancelActiveSessionTurnResponse>, (StatusCode, String)> {
    cancel_active_session_turn_for_session(&state, &session_id)
        .await
        .map(Json)
}

pub async fn cancel_active_session_turn_for_session(
    state: &AppState,
    session_id: &str,
) -> Result<crate::turn_ticket::CancelActiveSessionTurnResponse, (StatusCode, String)> {
    let typed_session_id = crate::session_storage::SessionId::parse(session_id)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let active =
        crate::turn_ticket::cancel_interactive_for_session(&state.turn_tickets, session_id).await;

    let Some(active) = active else {
        return Ok(crate::turn_ticket::CancelActiveSessionTurnResponse {
            cancelled: false,
            turn_id: None,
            message: "no active turn for session".to_string(),
        });
    };

    state
        .cancelled_interactive_turns
        .write()
        .await
        .insert(active.turn_id.clone());
    state
        .platform
        .agent_handle()
        .execution_registry
        .cancel_matching_turn(&typed_session_id, &active.turn_id);
    crate::turn_ticket::mark_cancelled(&state.turn_tickets, &active.turn_id).await;

    // The running turn observes cancellation and publishes its terminal event
    // through the existing pipeline. Appending a second legacy event here races
    // that pipeline's journal sequence and cannot be replayed by v3 clients.

    state
        .channel_deliveries
        .write()
        .await
        .remove(&active.turn_id);
    state
        .job_delivery_records
        .write()
        .await
        .remove(&active.turn_id);

    Ok(crate::turn_ticket::CancelActiveSessionTurnResponse {
        cancelled: true,
        turn_id: Some(active.turn_id),
        message: "interactive turn cancelled".to_string(),
    })
}

pub async fn interactive_turn_stream(
    State(state): State<AppState>,
    AxumPath(turn_id): AxumPath<String>,
    Query(query): Query<crate::daemon::ingest::StreamSinceQuery>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let registry = state.interactive_turn_streams.clone();
    stream_events_from_registry(
        &registry,
        &turn_id,
        "interactive turn",
        query.since,
        &headers,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use medousa_types::{
        BotWorldBinding, BotWorldBindingKind, TurnSurfaceContext, TurnWorldSelection,
    };

    #[test]
    fn external_agent_work_keeps_its_owner_identity() {
        use crate::request_principal::{RequestPrincipal, TransportClass};
        let principal = RequestPrincipal::external_agent(
            Arc::from("external-agent:test"),
            "user:instinct-owner".to_string(),
            true,
            TransportClass::Iroh,
        );
        for mut identity in [None, Some("user:someone-else".to_string())] {
            apply_principal_identity(&principal, &mut identity);
            assert_eq!(identity.as_deref(), Some("user:instinct-owner"));
        }
        let local = RequestPrincipal::local_app(Arc::from("local:test"), TransportClass::Loopback);
        let mut identity = Some("user:chosen-locally".to_string());
        apply_principal_identity(&local, &mut identity);
        assert_eq!(identity.as_deref(), Some("user:chosen-locally"));
    }

    fn binding() -> BotWorldBinding {
        BotWorldBinding {
            kind: BotWorldBindingKind::PersistentBrowser,
            world_id: "world:browser:remote:persistent".to_string(),
            execution_runtime_id: "runtime-remote".to_string(),
        }
    }

    #[test]
    fn bot_world_continuity_fills_only_an_omitted_turn_selection() {
        let mut surface = None;
        apply_bot_world_continuity(&mut surface, Some(&binding())).unwrap();
        assert_eq!(
            surface.unwrap().selected_worlds,
            vec![TurnWorldSelection {
                world_id: "world:browser:remote:persistent".to_string(),
                execution_runtime_id: "runtime-remote".to_string(),
            }]
        );

        let explicit = TurnWorldSelection {
            world_id: "world:browser:local:one-turn".to_string(),
            execution_runtime_id: "runtime-local".to_string(),
        };
        let mut surface = Some(TurnSurfaceContext {
            selected_worlds: vec![explicit.clone()],
            ..TurnSurfaceContext::default()
        });
        apply_bot_world_continuity(&mut surface, Some(&binding())).unwrap();
        assert_eq!(surface.unwrap().selected_worlds, vec![explicit]);
    }
}
