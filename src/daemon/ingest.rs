//! Channel ingest (`POST /v1/ingest`), SSE stream, and delivery webhook handlers.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Result as AnyhowResult;
use async_trait::async_trait;
use axum::Json;
use axum::extract::{Path as AxumPath, Query as AxumQuery, State};
use axum::http::{
    HeaderMap, StatusCode,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, VARY},
};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use futures_util::stream;
use serde_json::Value;
use stasis::prelude::{JobState, RuntimeComposition};
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore, broadcast};
use uuid::Uuid;

use crate::agent_runtime::stream_sink::AgentStreamSink;
use crate::channel_delivery;
use crate::daemon::bounded_set::BoundedDedupSet;
use crate::daemon::heartbeat::is_missing_runtime_table_error;
use crate::daemon::state::{AgentTurnJobRecord, AppState};
use crate::runtime_composition_ext::RuntimeCompositionExt;
use medousa_engine::TurnStreamRegistryPort;
use medousa_types::turn_stream::TURN_STREAM_V2_MEDIA_TYPE;

use crate::daemon::turn_event_channel::{
    PublishedTurnEvent, TurnEventChannel, TurnEventSubscription,
};
use crate::daemon::turn_stream_registry::{TurnStreamEntry, TurnStreamRegistry};
use crate::daemon_api::{
    DeliverPollResponse, DeliveryHealthResponse, IngestRequest, IngestResponse,
    InteractiveTurnStreamEvent, RuntimeConfigCommandRequest, RuntimeConfigCommandResponse,
    RuntimeConfigCommandSpec,
};
use crate::session_mapping;
use medousa_engine::TurnEventLog;

fn internal_error(err: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
}

/// `?since=<seq>` query param shared by the interactive-turn and ingest SSE
/// routes. A reconnecting client passes the last seq it rendered so the server
/// replays exactly the events it missed.
#[derive(Debug, Default, serde::Deserialize)]
pub struct StreamSinceQuery {
    #[serde(default)]
    pub since: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamWireVersion {
    V1,
    V2,
    V3,
}

fn requested_stream_version(
    headers: &HeaderMap,
) -> Result<StreamWireVersion, (StatusCode, String)> {
    let mut accepts_v1 = false;
    let mut unsupported_version = false;
    for value in headers.get_all(ACCEPT) {
        let Ok(value) = value.to_str() else {
            continue;
        };
        for media_range in value.split(',') {
            let mut parts = media_range.split(';').map(str::trim);
            let Some(media_type) = parts.next() else {
                continue;
            };
            if !media_type.eq_ignore_ascii_case("text/event-stream") {
                continue;
            }
            let mut version = None;
            let mut disabled = false;
            for parameter in parts {
                let Some((name, value)) = parameter.split_once('=') else {
                    continue;
                };
                let value = value.trim().trim_matches('"');
                if name.trim().eq_ignore_ascii_case("medousa-version") {
                    version = Some(value);
                } else if name.trim().eq_ignore_ascii_case("q") && value == "0" {
                    disabled = true;
                }
            }
            if disabled {
                continue;
            }
            match version {
                Some("3") => return Ok(StreamWireVersion::V3),
                Some("2") => return Ok(StreamWireVersion::V2),
                Some(_) => unsupported_version = true,
                None => accepts_v1 = true,
            }
        }
    }
    if unsupported_version && !accepts_v1 {
        return Err((
            StatusCode::NOT_ACCEPTABLE,
            "unsupported Medousa turn stream version".into(),
        ));
    }
    Ok(StreamWireVersion::V1)
}

pub async fn ingest_stream(
    State(state): State<AppState>,
    AxumPath(stream_id): AxumPath<String>,
    AxumQuery(query): AxumQuery<StreamSinceQuery>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let registry = state.interactive_turn_streams.clone();
    stream_events_from_registry(
        &registry,
        &stream_id,
        "ingest stream",
        query.since,
        &headers,
    )
    .await
}

/// State carried through the SSE unfold: live fan-out channel, durable replay log,
/// broadcast receiver, pending replay queue, and dedupe cursor.
struct SseUnfoldState {
    /// Kept alive so the broadcast channel is not dropped while streaming.
    _channel: Arc<TurnEventChannel>,
    log: Arc<TurnEventLog>,
    receiver: TurnEventSubscription,
    replay_permit: Option<OwnedSemaphorePermit>,
    pending: VecDeque<PublishedTurnEvent>,
    wire_version: StreamWireVersion,
    last_seq: u64,
    replay_until: Option<u64>,
    drain_after_replay: bool,
    drained: bool,
}

const MAX_CONCURRENT_TURN_REPLAY_READERS: usize = 32;
static TURN_REPLAY_READER_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

fn try_acquire_replay_reader() -> Option<OwnedSemaphorePermit> {
    TURN_REPLAY_READER_PERMITS
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_TURN_REPLAY_READERS)))
        .clone()
        .try_acquire_owned()
        .ok()
}

fn sse_event_from_payload(
    payload: PublishedTurnEvent,
    version: StreamWireVersion,
) -> Option<Event> {
    let encoded = match version {
        StreamWireVersion::V1 => {
            let v1 = payload.v1?;
            Event::default().event(v1.event_type.clone()).json_data(v1)
        }
        StreamWireVersion::V2 => Event::default()
            .event("turn_stream_v2")
            .json_data(payload.v2?),
        StreamWireVersion::V3 => Event::default()
            .event("turn_stream_v3")
            .json_data(payload.v3?),
    };
    Some(match encoded {
        Ok(value) => value,
        Err(err) => Event::default()
            .event("error")
            .data(format!("stream serialization error: {err}")),
    })
}

pub async fn stream_events_from_registry(
    registry: &TurnStreamRegistry,
    stream_id: &str,
    label: &str,
    since: Option<u64>,
    headers: &HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let wire_version = requested_stream_version(headers)?;
    let (channel, log) = {
        let guard = registry.read().await;
        guard
            .get(stream_id)
            .map(|entry| (entry.channel.clone(), entry.log.clone()))
    }
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("unknown {} id '{}'", label, stream_id),
        )
    })?;

    // Subscribe BEFORE snapshotting so no event can slip between the snapshot
    // and the live subscription. Any event in both is deduped by seq below.
    let receiver = channel.try_subscribe().ok_or_else(|| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            "turn stream subscriber limit reached".to_string(),
        )
    })?;
    let since = since.unwrap_or(0);
    let replay_fence = log.replay_fence();
    if since > replay_fence {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("stream cursor {since} is beyond current sequence {replay_fence}"),
        ));
    }
    let replay_permit = if replay_fence > since {
        Some(try_acquire_replay_reader().ok_or_else(|| {
            (
                StatusCode::TOO_MANY_REQUESTS,
                "turn stream replay reader limit reached".to_string(),
            )
        })?)
    } else {
        None
    };

    let initial = SseUnfoldState {
        _channel: channel,
        log,
        receiver,
        replay_permit,
        pending: VecDeque::new(),
        wire_version,
        last_seq: since,
        replay_until: (replay_fence > since).then_some(replay_fence),
        drain_after_replay: false,
        drained: false,
    };

    let stream = stream::unfold(initial, |mut state| async move {
        loop {
            // 1) Flush any buffered/replayed events first (exactly-once by seq).
            if let Some(payload) = state.pending.pop_front() {
                if payload.seq() != 0 && payload.seq() <= state.last_seq {
                    continue;
                }
                state.last_seq = state.last_seq.max(payload.seq());
                if let Some(event) = sse_event_from_payload(payload, state.wire_version) {
                    return Some((Ok::<Event, Infallible>(event), state));
                }
                continue;
            }
            if state.drained {
                return None;
            }

            // 2) Pull at most one bounded journal page through the captured
            // replay fence. Disk work stays off the async runtime worker.
            if let Some(fence) = state.replay_until {
                if state.last_seq >= fence {
                    state.replay_until = None;
                    state.replay_permit = None;
                    if state.drain_after_replay {
                        state.drained = true;
                    }
                    continue;
                }
                let log = Arc::clone(&state.log);
                let since = state.last_seq;
                let replay =
                    tokio::task::spawn_blocking(move || log.replay_page(since, fence)).await;
                match replay {
                    Ok(Ok(page)) => {
                        let projected = page
                            .events
                            .iter()
                            .map(|event| {
                                let (v1, v2, v3) = match state.wire_version {
                                    StreamWireVersion::V1 => {
                                        let v2 =
                                            crate::sse_turn_projection::sequenced_to_v2_optional(
                                                event,
                                            )?;
                                        let v1 =
                                            v2.as_ref().map(crate::sse_turn_projection::v2_to_v1);
                                        (v1, v2, None)
                                    }
                                    StreamWireVersion::V2 => (
                                        None,
                                        crate::sse_turn_projection::sequenced_to_v2_optional(
                                            event,
                                        )?,
                                        None,
                                    ),
                                    StreamWireVersion::V3 => (
                                        None,
                                        None,
                                        Some(crate::sse_turn_projection::sequenced_to_v3(event)?),
                                    ),
                                };
                                Ok::<PublishedTurnEvent, String>(PublishedTurnEvent {
                                    seq: event.seq(),
                                    v1,
                                    v2,
                                    v3,
                                })
                            })
                            .collect::<Result<VecDeque<_>, _>>();
                        let Ok(projected) = projected else {
                            state.drained = true;
                            return Some((
                                Ok::<Event, Infallible>(
                                    Event::default()
                                        .event("error")
                                        .data("turn replay has no requested stream projection"),
                                ),
                                state,
                            ));
                        };
                        state.pending = projected;
                        if !page.has_more {
                            state.replay_until = None;
                            state.replay_permit = None;
                            if state.drain_after_replay && state.pending.is_empty() {
                                state.drained = true;
                            }
                        }
                        continue;
                    }
                    Ok(Err(error)) => {
                        state.drained = true;
                        return Some((
                            Ok::<Event, Infallible>(
                                Event::default()
                                    .event("error")
                                    .data(format!("turn replay failed: {error}")),
                            ),
                            state,
                        ));
                    }
                    Err(error) => {
                        state.drained = true;
                        return Some((
                            Ok::<Event, Infallible>(
                                Event::default()
                                    .event("error")
                                    .data(format!("turn replay worker stopped: {error}")),
                            ),
                            state,
                        ));
                    }
                }
            }

            // 3) Otherwise pull the next live event.
            match state.receiver.recv().await {
                Ok(payload) => {
                    // Skip anything already covered by the replay snapshot / prior emits.
                    if payload.seq() != 0 && payload.seq() <= state.last_seq {
                        continue;
                    }
                    state.last_seq = state.last_seq.max(payload.seq());
                    if let Some(event) = sse_event_from_payload(payload, state.wire_version) {
                        return Some((Ok::<Event, Infallible>(event), state));
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // We fell behind the live ring; recover the gap from the
                    // durable spine rather than dropping events outright.
                    let fence = state.log.replay_fence();
                    if fence > state.last_seq {
                        let Some(permit) = try_acquire_replay_reader() else {
                            state.drained = true;
                            return Some((
                                Ok::<Event, Infallible>(
                                    Event::default()
                                        .event("error")
                                        .data("turn stream replay reader limit reached"),
                                ),
                                state,
                            ));
                        };
                        state.replay_permit = Some(permit);
                        state.replay_until = Some(fence);
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => {
                    // Senders gone: drain any buffered tail from the spine so a
                    // client reconnecting right at the end still sees it.
                    let fence = state.log.replay_fence();
                    if fence > state.last_seq {
                        let Some(permit) = try_acquire_replay_reader() else {
                            state.drained = true;
                            return Some((
                                Ok::<Event, Infallible>(
                                    Event::default()
                                        .event("error")
                                        .data("turn stream replay reader limit reached"),
                                ),
                                state,
                            ));
                        };
                        state.replay_permit = Some(permit);
                        state.replay_until = Some(fence);
                    }
                    state.drain_after_replay = true;
                    if state.replay_until.is_none() {
                        state.drained = true;
                    }
                    continue;
                }
            }
        }
    });

    let mut response = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keep-alive"),
        )
        .into_response();
    response
        .headers_mut()
        .insert(VARY, axum::http::HeaderValue::from_static("Accept"));
    match wire_version {
        StreamWireVersion::V1 => {}
        StreamWireVersion::V2 => {
            response.headers_mut().insert(
                CONTENT_TYPE,
                axum::http::HeaderValue::from_static(TURN_STREAM_V2_MEDIA_TYPE),
            );
        }
        StreamWireVersion::V3 => {
            response.headers_mut().insert(
                CONTENT_TYPE,
                axum::http::HeaderValue::from_static(
                    medousa_types::turn_stream::TURN_STREAM_V3_MEDIA_TYPE,
                ),
            );
        }
    }
    Ok(response)
}

pub fn publish_interactive_turn_event(
    entry: &TurnStreamEntry,
    event: AnyhowResult<InteractiveTurnStreamEvent>,
) {
    if let Ok(mut payload) = event {
        let journal = crate::sse_turn_projection::journal_turn_event_for_stream(&payload, None);
        match entry.log.append(journal) {
            Ok(receipt) => {
                payload.seq = receipt.seq();
                entry.channel.publish(payload);
            }
            Err(error) => tracing::error!(%error, "interactive turn journal append failed"),
        }
    }
}

pub fn publish_interactive_turn_event_legacy(
    channel: &TurnEventChannel,
    event: AnyhowResult<InteractiveTurnStreamEvent>,
) {
    if let Ok(mut payload) = event {
        if payload.seq == 0 {
            payload.seq = 1;
        }
        channel.publish(payload);
    }
}

/// POST /v1/ingest — centralized ingester handler.
pub async fn ingest_handler(
    State(state): State<AppState>,
    Json(request): Json<IngestRequest>,
) -> Result<Json<IngestResponse>, (StatusCode, String)> {
    if request.channel.trim().is_empty() || request.text.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "channel and text are required".to_string(),
        ));
    }

    let product_config = crate::load_product_config();
    if !crate::ingest_sender_allowed(&request.channel, &request.user_id, &product_config) {
        let mapping_key = format!(
            "{}:{}:{}",
            request.channel, request.channel_id, request.user_id
        );
        let session_id = crate::channel_session_store::channel_session_store()
            .get_session_id(&mapping_key)
            .await
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        return Ok(build_ingest_response(
            session_id,
            None,
            denied_sender_reply(&request.channel).to_string(),
            false,
            None,
            None,
            false,
        ));
    }

    let mapping_key = format!(
        "{}:{}:{}",
        request.channel, request.channel_id, request.user_id
    );
    let existing_session_id = crate::channel_session_store::channel_session_store()
        .get_session_id(&mapping_key)
        .await;

    if request.text.trim().eq_ignore_ascii_case("/new")
        && let Some(old_session_id) = existing_session_id.clone()
    {
        push_channel_session_history(&mapping_key, old_session_id).await;
    }

    let outcome =
        session_mapping::process_ingest(&request, &mapping_key, existing_session_id.clone());

    let mut job_id = None;
    let mut stream_id = None;
    let mut stream_url = None;
    let mut stream_ready = false;
    let mut reply = outcome.reply.clone();

    match outcome.action {
        session_mapping::IngestAction::Reply => {}
        session_mapping::IngestAction::EnqueueAsk {
            prompt,
            manuscript_id,
        } => {
            let stream = start_ingest_ask_stream(
                &state,
                &mapping_key,
                &outcome.session_id,
                prompt,
                manuscript_id,
                &request,
            )
            .await?;
            job_id = Some(stream.job_id);
            stream_id = Some(stream.stream_id);
            stream_url = Some(stream.stream_url);
            stream_ready = true;
            reply.clear();
        }
        session_mapping::IngestAction::CancelActiveJob => {
            reply = cancel_active_ingest_job(&state, &mapping_key).await;
        }
        session_mapping::IngestAction::Regenerate => {
            let Some(prompt) = session_mapping::last_user_prompt_for_regen(&outcome.session_id)
            else {
                reply = "no user prompt available to regenerate".to_string();
                return Ok(build_ingest_response(
                    outcome.session_id,
                    job_id,
                    reply,
                    outcome.is_new_session,
                    stream_id,
                    stream_url,
                    stream_ready,
                ));
            };
            let stream = start_ingest_ask_stream(
                &state,
                &mapping_key,
                &outcome.session_id,
                prompt,
                None,
                &request,
            )
            .await?;
            job_id = Some(stream.job_id);
            stream_id = Some(stream.stream_id);
            stream_url = Some(stream.stream_url);
            stream_ready = true;
            reply.clear();
        }
        session_mapping::IngestAction::ListHistory => {
            reply = format_channel_session_history(&mapping_key, &outcome.session_id).await;
        }
        session_mapping::IngestAction::ResumeSession { target_session_id } => {
            push_channel_session_history(&mapping_key, outcome.session_id.clone()).await;
            crate::channel_session_store::channel_session_store()
                .set_session_id(&mapping_key, target_session_id.clone())
                .await;
            reply = format!("resumed session {target_session_id}");
            return Ok(build_ingest_response(
                target_session_id,
                job_id,
                reply,
                false,
                stream_id,
                stream_url,
                stream_ready,
            ));
        }
        session_mapping::IngestAction::ConfigureModel { args } => {
            reply = apply_session_model_config(&state, &outcome.session_id, args).await?;
        }
        session_mapping::IngestAction::ConfigureDepth { mode } => {
            reply = apply_session_depth_config(&state, &outcome.session_id, mode).await?;
        }
        session_mapping::IngestAction::SetDisplayName { .. } => {
            // Reply text already set in process_ingest (name show/set).
        }
        session_mapping::IngestAction::QueryHealth => {
            reply = format!(
                "daemon status=ok backend={} worker={} now={}",
                state.backend,
                state.worker_id,
                Utc::now()
            );
        }
        session_mapping::IngestAction::QueryHeartbeat => {
            reply = format_ingest_heartbeat_reply(&state).await;
        }
        session_mapping::IngestAction::QueryContextUsage => {
            reply = format_ingest_context_usage_reply(&state, &outcome.session_id).await;
        }
    }

    crate::channel_session_store::channel_session_store()
        .set_session_id(&mapping_key, outcome.session_id.clone())
        .await;

    Ok(build_ingest_response(
        outcome.session_id,
        job_id,
        reply,
        outcome.is_new_session,
        stream_id,
        stream_url,
        stream_ready,
    ))
}

fn denied_sender_reply(channel: &str) -> &'static str {
    match channel.to_ascii_lowercase().as_str() {
        // The linked WhatsApp account also carries the owner's normal chats.
        // Unknown contacts must never receive an unsolicited bot reply.
        "whatsapp" => "",
        "slack" => "This sender is not on the Slack allowlist for this bot.",
        _ => "This sender is not on the Telegram allowlist for this bot.",
    }
}

struct IngestAskStream {
    job_id: String,
    stream_id: String,
    stream_url: String,
}

fn build_ingest_response(
    session_id: String,
    job_id: Option<String>,
    reply: String,
    is_new_session: bool,
    stream_id: Option<String>,
    stream_url: Option<String>,
    stream_ready: bool,
) -> Json<IngestResponse> {
    Json(IngestResponse {
        session_id,
        job_id,
        reply,
        is_new_session,
        stream_id,
        stream_url,
        stream_ready,
    })
}

async fn push_channel_session_history(mapping_key: &str, session_id: String) {
    crate::channel_session_store::channel_session_store()
        .push_session_history(mapping_key, session_id)
        .await;
}

async fn format_channel_session_history(mapping_key: &str, active_session_id: &str) -> String {
    let entries = crate::channel_session_store::channel_session_store()
        .list_session_history(mapping_key, 20)
        .await;

    let active_label = crate::session::format_session_history_label(
        active_session_id,
        crate::session::get_session_display_name(active_session_id).as_deref(),
    );
    let mut lines = vec![format!(
        "* {active_label} (active, {} turns)",
        crate::session::session_turn_count(active_session_id)
    )];

    for session_id in entries.into_iter().take(9) {
        if session_id == active_session_id {
            continue;
        }
        let label = crate::session::format_session_history_label(
            &session_id,
            crate::session::get_session_display_name(&session_id).as_deref(),
        );
        lines.push(format!(
            "* {label} ({} turns)",
            crate::session::session_turn_count(&session_id)
        ));
    }

    format!(
        "Recent sessions for this channel/user:\n{}\n\nUse /history <name or session id> to resume.",
        lines.join("\n")
    )
}

pub(crate) async fn workshop_runtime_config(
    execution: &medousa_forge::execution::ForgeExecutionService,
) -> anyhow::Result<session_mapping::IngestSessionRuntimeConfig> {
    Ok(execution
        .run(
            medousa_forge::execution::ExecutionClass::StoreIo,
            64 * 1024,
            || {
                let saved =
                    crate::session::read_tui_defaults(&crate::session::tui_defaults_path())?;
                Ok(session_mapping::IngestSessionRuntimeConfig::from_defaults(
                    &saved,
                ))
            },
        )
        .await?)
}

pub async fn resolve_session_runtime_config(
    state: &AppState,
    session_id: &str,
) -> anyhow::Result<session_mapping::IngestSessionRuntimeConfig> {
    if let Some(config) = state
        .session_runtime_configs
        .read()
        .await
        .get(session_id)
        .cloned()
    {
        return Ok(config);
    }
    workshop_runtime_config(&state.forge_execution).await
}

async fn apply_session_model_config(
    state: &AppState,
    session_id: &str,
    args: Vec<String>,
) -> Result<String, (StatusCode, String)> {
    let current = resolve_session_runtime_config(state, session_id)
        .await
        .map_err(internal_error)?;
    let request = RuntimeConfigCommandRequest {
        current_provider: current.draft_provider.clone(),
        current_model: current.draft_model.clone(),
        draft_provider: current.draft_provider.clone(),
        draft_model: current.draft_model.clone(),
        current_response_depth_mode: current.response_depth_mode.clone(),
        current_reasoning_effort: current.reasoning_effort.clone(),
        command: RuntimeConfigCommandSpec::Model { args },
    };
    let response = crate::runtime_config_command_runtime::execute_runtime_config_command(request)
        .map_err(internal_error)?;
    persist_session_runtime_config(state, session_id, &current, &response).await;
    Ok(response.rendered_output.unwrap_or_else(|| {
        format!(
            "model {}:{}",
            response.next_draft_provider, response.next_draft_model
        )
    }))
}

async fn apply_session_depth_config(
    state: &AppState,
    session_id: &str,
    mode: Option<String>,
) -> Result<String, (StatusCode, String)> {
    let current = resolve_session_runtime_config(state, session_id)
        .await
        .map_err(internal_error)?;
    let request = RuntimeConfigCommandRequest {
        current_provider: current.draft_provider.clone(),
        current_model: current.draft_model.clone(),
        draft_provider: current.draft_provider.clone(),
        draft_model: current.draft_model.clone(),
        current_response_depth_mode: current.response_depth_mode.clone(),
        current_reasoning_effort: current.reasoning_effort.clone(),
        command: RuntimeConfigCommandSpec::Depth { mode },
    };
    let response = crate::runtime_config_command_runtime::execute_runtime_config_command(request)
        .map_err(internal_error)?;
    persist_session_runtime_config(state, session_id, &current, &response).await;
    Ok(response
        .rendered_output
        .unwrap_or_else(|| format!("depth mode={}", response.next_response_depth_mode)))
}

async fn persist_session_runtime_config(
    state: &AppState,
    session_id: &str,
    _current: &session_mapping::IngestSessionRuntimeConfig,
    response: &RuntimeConfigCommandResponse,
) {
    let next = session_mapping::IngestSessionRuntimeConfig {
        draft_provider: response.next_draft_provider.clone(),
        draft_model: response.next_draft_model.clone(),
        response_depth_mode: response.next_response_depth_mode.clone(),
        reasoning_effort: response.next_reasoning_effort.clone(),
    };
    state
        .session_runtime_configs
        .write()
        .await
        .insert(session_id.to_string(), next);
}

async fn cancel_active_ingest_job(state: &AppState, mapping_key: &str) -> String {
    let active = state.active_ingest_jobs.write().await.remove(mapping_key);
    let Some(active) = active else {
        return "no active ingest job to stop".to_string();
    };

    state
        .cancelled_ingest_streams
        .write()
        .await
        .insert(active.stream_id.clone());
    state
        .channel_deliveries
        .write()
        .await
        .remove(&active.job_id);
    state
        .job_delivery_records
        .write()
        .await
        .remove(&active.job_id);

    format!("stopped active job {}", active.job_id)
}

async fn format_ingest_heartbeat_reply(state: &AppState) -> String {
    let now_utc = Utc::now();
    let last_tick_at_utc = *state.last_tick_at.read().await;
    let report = state.last_heartbeat_report.read().await.clone();
    let metrics = state.heartbeat_metrics.read().await.clone();

    if let Some(report) = report {
        format!(
            "heartbeat action={} significance={:.2} reason={}\nfailed={} dead_letter={} outbox_pending={}\ndelivery dispatched={} suppressed_quiet={} suppressed_interval={} last_tick={:?} now={}",
            report.heartbeat_action.as_str(),
            report.heartbeat_significance,
            report.heartbeat_reason,
            report.failed_jobs,
            report.dead_letter_jobs,
            report.pending_outbox_events,
            metrics.dispatched_notifications,
            metrics.suppressed_quiet_hours,
            metrics.suppressed_min_interval,
            last_tick_at_utc,
            now_utc,
        )
    } else {
        format!("heartbeat status unavailable last_tick={last_tick_at_utc:?} now={now_utc}")
    }
}

async fn format_ingest_context_usage_reply(state: &AppState, session_id: &str) -> String {
    let report = state
        .last_context_usage_by_session
        .read()
        .await
        .get(session_id)
        .cloned();
    match report {
        Some(report) => crate::agent_runtime::context_usage::format_context_usage_text(&report),
        None => "No context usage snapshot yet — send a message first.".to_string(),
    }
}

pub async fn deliver_outbox_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<channel_delivery::OutboxDeliveryWebhook>,
) -> Result<StatusCode, (StatusCode, String)> {
    let auth = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if !channel_delivery::verify_deliver_webhook_bearer(
        auth,
        state.deliver_webhook_token.as_deref(),
    ) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "deliver webhook bearer token required".to_string(),
        ));
    }

    {
        let mut delivered = state.delivered_outbox_events.write().await;
        if !delivered.insert(payload.event_id.clone()) {
            return Ok(StatusCode::OK);
        }
    }

    let started = std::time::Instant::now();
    let target = {
        let per_job = state.channel_deliveries.read().await;
        crate::recurring_delivery::resolve_delivery_target_for_job(
            state.composition(),
            &payload.job_id,
            &per_job,
        )
        .await
    };

    // Observe the authoritative native state even if no client is watching.
    // The outbox message alone is not terminal evidence and never creates an owner.
    if let Ok(Some(job)) = state.composition().get_job(&payload.job_id).await {
        let _ = crate::assistant_assignments::project_job_snapshot(&job).await;
    }

    match payload.event_type.as_str() {
        "job_succeeded" => {
            if maybe_resume_agent_turn_from_child_job(&state, &payload.job_id).await {
                return Ok(StatusCode::OK);
            }

            let job_title =
                resolve_job_title_for_vault_footer(state.composition(), &payload.job_id)
                    .await
                    .unwrap_or_else(|| payload.job_id.clone());
            let appended = crate::vault::job_footer::maybe_append_job_success_footers(
                &payload.job_id,
                &job_title,
                Utc::now(),
            );
            if appended > 0 {
                eprintln!(
                    "vault job_success_footer appended job_id={} notes={appended}",
                    payload.job_id
                );
            }

            let Some(target) = target else {
                eprintln!(
                    "deliver/outbox job_succeeded missing delivery target job_id={}",
                    payload.job_id
                );
                return Ok(StatusCode::OK);
            };

            let output = if let Some(message) = payload
                .message
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                message.to_string()
            } else {
                resolve_job_output_text(state.composition(), &payload.job_id).await?
            };

            channel_delivery::dispatch_channel_message(
                &state.channel_dispatch_client,
                &target,
                &output,
            )
            .await
            .map_err(|err| {
                eprintln!(
                    "deliver/outbox channel dispatch failed job_id={} channel={}: {err:#}",
                    payload.job_id, target.channel
                );
                (StatusCode::BAD_GATEWAY, err.to_string())
            })?;

            if let Some(stream_id) = target.stream_id.as_deref()
                && let Some(entry) = state
                    .interactive_turn_streams
                    .read()
                    .await
                    .get(stream_id)
                    .cloned()
            {
                publish_interactive_turn_event(
                    &entry,
                    crate::interactive_turn_runtime::final_stream_event(stream_id, &output),
                );
            }

            record_job_delivery_success(
                &state,
                &payload.job_id,
                started.elapsed().as_millis() as u64,
                None,
            )
            .await;
            state
                .channel_deliveries
                .write()
                .await
                .remove(&payload.job_id);
            Ok(StatusCode::OK)
        }
        "job_dead_lettered" => {
            let _ = crate::turn_continuation::turn_continuation_store()
                .mark_child_dead_letter(&payload.job_id)
                .await;

            if let Some(target) = target {
                let error_text = payload
                    .message
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "your request could not be completed".to_string());
                let user_message = format!("Sorry — {error_text}");
                let _ = channel_delivery::dispatch_channel_message(
                    &state.channel_dispatch_client,
                    &target,
                    &user_message,
                )
                .await;
                record_job_delivery_success(
                    &state,
                    &payload.job_id,
                    started.elapsed().as_millis() as u64,
                    Some(error_text),
                )
                .await;
                state
                    .channel_deliveries
                    .write()
                    .await
                    .remove(&payload.job_id);
            }
            Ok(StatusCode::OK)
        }
        _ => Ok(StatusCode::OK),
    }
}

pub async fn deliver_poll(
    State(state): State<AppState>,
    AxumPath(job_id): AxumPath<String>,
) -> Result<Json<DeliverPollResponse>, (StatusCode, String)> {
    let job_id = job_id.trim().to_string();
    if job_id.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "job_id is required".to_string()));
    }

    Ok(Json(build_deliver_poll_response(&state, &job_id).await))
}

pub async fn delivery_status(State(state): State<AppState>) -> Json<DeliveryHealthResponse> {
    let pending_job_deliveries = state
        .job_delivery_records
        .read()
        .await
        .values()
        .filter(|record| record.state == channel_delivery::JobDeliveryState::Pending)
        .count();

    Json(DeliveryHealthResponse {
        endpoint_id: channel_delivery::INTERNAL_OUTBOX_ENDPOINT_ID.to_string(),
        endpoint_seeded: true,
        endpoint_target: state.deliver_webhook_target.clone(),
        deliver_webhook_auth_configured: state.deliver_webhook_token.is_some(),
        pending_job_deliveries,
        last_delivery_at_utc: *state.last_delivery_at.read().await,
        last_delivery_latency_ms: *state.last_delivery_latency_ms.read().await,
    })
}
async fn build_deliver_poll_response(state: &AppState, job_id: &str) -> DeliverPollResponse {
    if let Some(record) = state.job_delivery_records.read().await.get(job_id) {
        return DeliverPollResponse {
            job_id: job_id.to_string(),
            status: job_delivery_status_label(&record.state).to_string(),
            delivered_at_utc: record.delivered_at,
            error: record.error.clone(),
        };
    }

    DeliverPollResponse {
        job_id: job_id.to_string(),
        status: "not_registered".to_string(),
        delivered_at_utc: None,
        error: None,
    }
}

fn job_delivery_status_label(state: &channel_delivery::JobDeliveryState) -> &'static str {
    match state {
        channel_delivery::JobDeliveryState::Pending => "pending",
        channel_delivery::JobDeliveryState::Delivered => "delivered",
        channel_delivery::JobDeliveryState::Failed => "failed",
    }
}

pub async fn record_job_delivery_pending(state: &AppState, job_id: &str) {
    state.job_delivery_records.write().await.insert(
        job_id.to_string(),
        channel_delivery::JobDeliveryRecord {
            state: channel_delivery::JobDeliveryState::Pending,
            delivered_at: None,
            error: None,
            latency_ms: None,
        },
    );
}

async fn record_job_delivery_success(
    state: &AppState,
    job_id: &str,
    latency_ms: u64,
    error: Option<String>,
) {
    let now = Utc::now();
    let failed = error.as_ref().is_some_and(|value| !value.trim().is_empty());
    state.job_delivery_records.write().await.insert(
        job_id.to_string(),
        channel_delivery::JobDeliveryRecord {
            state: if failed {
                channel_delivery::JobDeliveryState::Failed
            } else {
                channel_delivery::JobDeliveryState::Delivered
            },
            delivered_at: Some(now),
            error,
            latency_ms: Some(latency_ms),
        },
    );
    *state.last_delivery_at.write().await = Some(now);
    *state.last_delivery_latency_ms.write().await = Some(latency_ms);
}

async fn resolve_job_output_text(
    runtime: &RuntimeComposition,
    job_id: &str,
) -> Result<String, (StatusCode, String)> {
    let attempts = get_job_attempts_graceful(runtime, job_id).await?;
    let output = attempts.iter().rev().find_map(|attempt| {
        channel_delivery::extract_output_text_from_diagnostics(attempt.diagnostics.as_deref())
    });

    output.ok_or_else(|| {
        (
            StatusCode::BAD_GATEWAY,
            format!("job {job_id} succeeded but no output text was found"),
        )
    })
}

async fn mark_job_delivery_success(
    job_id: &str,
    latency_ms: u64,
    error: Option<String>,
    delivery_records: &Arc<RwLock<HashMap<String, channel_delivery::JobDeliveryRecord>>>,
    last_delivery_at: &Arc<RwLock<Option<DateTime<Utc>>>>,
    last_delivery_latency_ms: &Arc<RwLock<Option<u64>>>,
) {
    let now = Utc::now();
    let failed = error.as_ref().is_some_and(|value| !value.trim().is_empty());
    delivery_records.write().await.insert(
        job_id.to_string(),
        channel_delivery::JobDeliveryRecord {
            state: if failed {
                channel_delivery::JobDeliveryState::Failed
            } else {
                channel_delivery::JobDeliveryState::Delivered
            },
            delivered_at: Some(now),
            error,
            latency_ms: Some(latency_ms),
        },
    );
    *last_delivery_at.write().await = Some(now);
    *last_delivery_latency_ms.write().await = Some(latency_ms);
}

pub fn resolve_api_model_routing(
    model_hint: Option<&str>,
    defaults: &session_mapping::IngestSessionRuntimeConfig,
) -> (String, String) {
    if let Some((provider, model)) =
        crate::model_route::resolve_model_hint(model_hint, &defaults.draft_provider)
    {
        return (provider, model);
    }

    (
        defaults.draft_provider.clone(),
        defaults.draft_model.clone(),
    )
}
async fn resolve_job_title_for_vault_footer(
    runtime: &RuntimeComposition,
    job_id: &str,
) -> Option<String> {
    crate::workspace::WorkspaceService::get_card_detail(
        std::sync::Arc::new(runtime.clone()),
        job_id,
    )
    .await
    .ok()
    .flatten()
    .map(|detail| detail.card.title)
}

pub async fn job_succeeded(runtime: &RuntimeComposition, job_id: &str) -> bool {
    runtime
        .get_job(job_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|job| job.state == JobState::Succeeded)
}

pub async fn maybe_resume_agent_turn_from_child_job(state: &AppState, child_job_id: &str) -> bool {
    let _admission = crate::turn_continuation::RESUME_ADMISSION.lock().await;
    let store = crate::turn_continuation::turn_continuation_store();
    let Some(record) = store.get(child_job_id).await else {
        return false;
    };
    if !record.should_resume() {
        return false;
    }
    if !record.resume_authorized_by(crate::session_catalog::session_visible_to_profile) {
        let _ = store.mark_abandoned(child_job_id).await;
        tracing::warn!(
            child_job_id,
            session_id = %record.session_id,
            version = record.version,
            "turn continuation abandoned after authority revalidation"
        );
        return false;
    }
    if !store.mark_resumed(child_job_id).await.unwrap_or(false) {
        return false;
    }

    let job_output = crate::turn_continuation::resolve_succeeded_job_output_text(
        state.composition(),
        child_job_id,
    )
    .await
    .unwrap_or_else(|| "Job succeeded but output text was unavailable.".to_string());

    let resume_prompt = crate::turn_continuation::build_turn_resume_prompt(
        &record.original_prompt,
        &record.tool_name,
        &record.job_type,
        child_job_id,
        &job_output,
    );

    eprintln!(
        "turn continuation resume child_job_id={child_job_id} turn_correlation_id={}",
        record.turn_correlation_id
    );

    if let Err(error) = spawn_continuation_agent_turn(state, &record, resume_prompt).await {
        let _ = store.mark_abandoned(child_job_id).await;
        tracing::warn!(
            child_job_id,
            session_id = %record.session_id,
            %error,
            "turn continuation abandoned after replay admission failed"
        );
        return false;
    }
    crate::turn_continuation::record_continuation_resume(
        crate::turn_continuation::TurnContinuationResumeEvent {
            child_job_id: child_job_id.to_string(),
            turn_correlation_id: record.turn_correlation_id.clone(),
            session_id: record.session_id.clone(),
            resumed_at: Utc::now(),
        },
    );
    true
}

async fn spawn_continuation_agent_turn(
    state: &AppState,
    record: &crate::turn_continuation::TurnContinuationRecord,
    resume_prompt: String,
) -> Result<(), String> {
    let now = Utc::now();
    let job_id = format!(
        "medousa-daemon-continue-{}-{}",
        now.timestamp_millis(),
        &record.session_id[..record.session_id.len().min(8)]
    );

    let mut interactive_request = session_mapping::build_interactive_turn_request_for_ingest(
        &record.session_id,
        resume_prompt,
        &record.provider,
        &record.model,
        &record.response_depth_mode,
        crate::reasoning_effort::REASONING_EFFORT_DEFAULT,
        None,
        None,
        None,
        None,
    );
    interactive_request.persist_user_turn = false;
    interactive_request.wake = Some(medousa_types::wake::WakeGrant::for_source(
        medousa_types::wake::WakeSource::ProcessCompleted,
    ));

    let identity_user_id = record
        .identity_user_id
        .clone()
        .ok_or_else(|| "continuation identity missing after authorization".to_string())?;
    interactive_request.identity_user_id = Some(identity_user_id.clone());
    let continuation_scope = crate::turn_continuation::TurnContinuationScope {
        turn_correlation_id: job_id.clone(),
        session_id: record.session_id.clone(),
        identity_user_id: Some(identity_user_id.clone()),
        original_prompt: record.original_prompt.clone(),
        delivery_target: record
            .delivery_target
            .as_ref()
            .map(channel_delivery::ChannelDeliveryTarget::from),
        provider: record.provider.clone(),
        model: record.model.clone(),
        response_depth_mode: record.response_depth_mode.clone(),
        supports_ui_artifacts: false,
        supports_liquid_markdown: false,
        supports_browser_host: false,
        browser_driver_id: None,
        selected_worlds: Vec::new(),
        channel_surface: interactive_request
            .surface
            .as_ref()
            .and_then(|surface| surface.channel_surface.clone()),
    };
    let session_id = crate::session_storage::SessionId::parse(&record.session_id)
        .map_err(|error| error.to_string())?;
    let (principal, origin) = super::owner_turn::bind(
        state,
        crate::request_principal::RequestPrincipal::continuation(identity_user_id.clone()),
        identity_user_id,
        session_id.to_string(),
        job_id.clone(),
        Some(record.turn_correlation_id.clone()),
        false,
    )
    .await
    .map_err(|error| error.to_string())?;
    let execution = crate::agent_runtime::execution_context::TurnExecutionContext::new(
        job_id.clone(),
        record.turn_correlation_id.clone(),
        session_id,
        principal,
        crate::agent_runtime::execution_context::ProviderRoute::new(
            record.provider.clone(),
            record.model.clone(),
        ),
        crate::agent_runtime::execution_context::SurfaceCapabilities::default(),
        tokio_util::sync::CancellationToken::new(),
        std::time::Instant::now() + std::time::Duration::from_secs(2 * 60 * 60),
        continuation_scope.clone(),
    )
    .with_owner_request_turn(origin)
    .with_wake_source(medousa_types::wake::WakeSource::ProcessCompleted);
    let execution_lease = state
        .platform
        .agent_handle()
        .execution_registry
        .admit(execution)
        .map_err(|error| error.to_string())?;
    let execution_context = execution_lease.context().clone();
    crate::turn_continuation::register_live_resume(record.child_job_id.clone(), &execution_context);

    if let Some(target) = record
        .delivery_target
        .as_ref()
        .map(channel_delivery::ChannelDeliveryTarget::from)
    {
        state
            .channel_deliveries
            .write()
            .await
            .insert(job_id.clone(), target.clone());
        record_job_delivery_pending(state, &job_id).await;

        let stream_id = format!("continue-{}", Uuid::new_v4().simple());
        {
            let port = crate::engine_adapters::turn_stream_registry_adapter(
                state.interactive_turn_streams.clone(),
            );
            port.register_stream(&stream_id).await;
        }
        let stream_entry = state
            .interactive_turn_streams
            .read()
            .await
            .get(&stream_id)
            .cloned()
            .expect("continue stream registered");

        let sink: Arc<dyn AgentStreamSink> = Arc::new(IngestAgentStreamSink {
            stream_id: stream_id.clone(),
            session_id: record.session_id.clone(),
            job_id: job_id.clone(),
            stream: stream_entry,
            delivery_target: target,
            dispatch_client: state.channel_dispatch_client.clone(),
            delivery_records: state.job_delivery_records.clone(),
            channel_deliveries: state.channel_deliveries.clone(),
            last_delivery_at: state.last_delivery_at.clone(),
            last_delivery_latency_ms: state.last_delivery_latency_ms.clone(),
            cancelled_streams: state.cancelled_ingest_streams.clone(),
            delivery_started: std::time::Instant::now(),
            parts: std::sync::Mutex::new(crate::turn_parts::TurnPartsAccumulator::default()),
            reactions: std::sync::Mutex::new(Vec::new()),
        });

        let agent_runtime = state.platform.agent_handle();
        let backend = state.backend.clone();
        tokio::spawn(async move {
            let _execution_lease = execution_lease;
            crate::agent_runtime::run_agent_turn(
                &stream_id,
                interactive_request,
                &backend,
                agent_runtime.as_ref(),
                sink,
                Some(continuation_scope),
                execution_context,
                None,
                None,
            )
            .await;
        });
        return Ok(());
    }

    spawn_daemon_api_agent_turn_with_scope(
        state,
        job_id,
        record.session_id.clone(),
        interactive_request.prompt,
        record.response_depth_mode.clone(),
        interactive_request.reasoning_effort.clone(),
        record.provider.clone(),
        record.model.clone(),
        continuation_scope,
        interactive_request.manuscript_id.clone(),
        interactive_request.additional_manuscript_ids.clone(),
        interactive_request.suggested_capability_ids.clone(),
        (execution_lease, execution_context),
    )
    .await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn spawn_daemon_api_agent_turn(
    state: &AppState,
    job_id: String,
    session_id: String,
    prompt: String,
    response_depth_mode: String,
    reasoning_effort: String,
    provider: String,
    model: String,
    manuscript_id: Option<String>,
    additional_manuscript_ids: Option<Vec<String>>,
    suggested_capability_ids: Option<Vec<String>>,
) {
    let identity_user_id = crate::user_profiles::resolve_workshop_identity_user_id();
    let continuation_scope = crate::turn_continuation::TurnContinuationScope {
        turn_correlation_id: job_id.clone(),
        session_id: session_id.clone(),
        identity_user_id: Some(identity_user_id.clone()),
        original_prompt: prompt.clone(),
        delivery_target: None,
        provider: provider.clone(),
        model: model.clone(),
        response_depth_mode: response_depth_mode.clone(),
        supports_ui_artifacts: false,
        supports_liquid_markdown: false,
        supports_browser_host: false,
        browser_driver_id: None,
        selected_worlds: Vec::new(),
        channel_surface: Some("api".to_string()),
    };
    let execution = match crate::agent_runtime::execution_context::TurnExecutionContext::from_scope(
        job_id.clone(),
        crate::request_principal::RequestPrincipal::continuation(identity_user_id),
        tokio_util::sync::CancellationToken::new(),
        std::time::Instant::now() + std::time::Duration::from_secs(2 * 60 * 60),
        continuation_scope.clone(),
    ) {
        Ok(execution) => execution,
        Err(error) => {
            tracing::warn!(job_id = %job_id, error = %error, "rejecting invalid API agent turn admission");
            return;
        }
    };
    let execution_lease = match state
        .platform
        .agent_handle()
        .execution_registry
        .admit(execution)
    {
        Ok(lease) => lease,
        Err(error) => {
            tracing::warn!(job_id = %job_id, error = %error, "rejecting API agent turn admission");
            return;
        }
    };
    let execution_context = execution_lease.context().clone();
    spawn_daemon_api_agent_turn_with_scope(
        state,
        job_id,
        session_id,
        prompt,
        response_depth_mode,
        reasoning_effort,
        provider,
        model,
        continuation_scope,
        manuscript_id,
        additional_manuscript_ids,
        suggested_capability_ids,
        (execution_lease, execution_context),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
pub async fn spawn_daemon_api_agent_turn_with_scope(
    state: &AppState,
    job_id: String,
    session_id: String,
    prompt: String,
    response_depth_mode: String,
    reasoning_effort: String,
    provider: String,
    model: String,
    continuation_scope: crate::turn_continuation::TurnContinuationScope,
    manuscript_id: Option<String>,
    additional_manuscript_ids: Option<Vec<String>>,
    suggested_capability_ids: Option<Vec<String>>,
    admitted_execution: (
        crate::agent_runtime::execution_context::TurnExecutionLease,
        Arc<crate::agent_runtime::execution_context::TurnExecutionContext>,
    ),
) {
    state
        .agent_turn_jobs
        .write()
        .await
        .insert(job_id.clone(), AgentTurnJobRecord::pending());

    if crate::workspace::ask_job_store::AskJobStore::is_ask_job_id(&job_id) {
        crate::workspace::ask_job_store::ask_job_store().mark_running(&job_id);
    }

    let interactive_request = session_mapping::build_interactive_turn_request_for_ingest(
        &session_id,
        prompt,
        &provider,
        &model,
        &response_depth_mode,
        &reasoning_effort,
        None,
        manuscript_id,
        additional_manuscript_ids,
        suggested_capability_ids,
    );

    let agent_runtime = state.platform.agent_handle();
    let backend = state.backend.clone();
    let agent_turn_jobs = state.agent_turn_jobs.clone();
    let last_agent_turn_at = state.last_agent_turn_at.clone();
    let last_agent_turn_latency_ms = state.last_agent_turn_latency_ms.clone();
    let job_id_for_task = job_id.clone();
    let session_id_for_sink = session_id.clone();
    let execution_context = admitted_execution.1.clone();

    tokio::spawn(async move {
        let _execution_lease = admitted_execution.0;
        let sink: Arc<dyn AgentStreamSink> = Arc::new(ApiAgentStreamSink {
            job_id: job_id_for_task.clone(),
            session_id: session_id_for_sink,
            agent_turn_jobs,
            last_agent_turn_at,
            last_agent_turn_latency_ms,
            started: std::time::Instant::now(),
        });

        crate::agent_runtime::run_agent_turn(
            &job_id_for_task,
            interactive_request,
            &backend,
            agent_runtime.as_ref(),
            sink,
            Some(continuation_scope),
            execution_context,
            None,
            None,
        )
        .await;
    });
}

struct ApiAgentStreamSink {
    job_id: String,
    session_id: String,
    agent_turn_jobs: Arc<RwLock<HashMap<String, AgentTurnJobRecord>>>,
    last_agent_turn_at: Arc<RwLock<Option<DateTime<Utc>>>>,
    last_agent_turn_latency_ms: Arc<RwLock<Option<u64>>>,
    started: std::time::Instant,
}

#[async_trait]
impl AgentStreamSink for ApiAgentStreamSink {
    async fn content_chunk(&self, _turn_id: u64, _delta: String) {}

    async fn reasoning_chunk(&self, _turn_id: u64, _delta: String) {}

    async fn agent_worker_ack(
        &self,
        _turn_id: u64,
        text: String,
        tool_names: Vec<String>,
        _work_id: Option<String>,
    ) {
        if let Err(error) = crate::session::append_turn(
            &self.session_id,
            &crate::turn_parts::conversation_turn_from_parts(
                "assistant",
                text.clone(),
                tool_names.clone(),
                None,
                vec![crate::turn_parts::TurnPart::Text {
                    markdown: text.clone(),
                    segment_id: None,
                    model_round: None,
                }],
            ),
        )
        .await
        {
            tracing::error!(session_id = %self.session_id, %error, "API worker acknowledgement persistence failed");
            return;
        }

        if crate::workspace::ask_job_store::AskJobStore::is_ask_job_id(&self.job_id) {
            crate::workspace::ask_job_store::ask_job_store().set_interim_text(&self.job_id, text);
            return;
        }

        self.agent_turn_jobs.write().await.insert(
            self.job_id.clone(),
            AgentTurnJobRecord {
                status: "running".to_string(),
                output_text: None,
                error: None,
                finished_at: None,
            },
        );
    }

    async fn agent_response(&self, _turn_id: u64, text: String, _tool_names: Vec<String>) {
        if let Err(error) = crate::session::append_turn(
            &self.session_id,
            &crate::session::ConversationTurn::plain(
                "assistant",
                text.clone(),
                Utc::now(),
                _tool_names,
                None,
            ),
        )
        .await
        {
            tracing::error!(session_id = %self.session_id, %error, "API terminal turn persistence failed");
            return;
        }

        if crate::workspace::ask_job_store::AskJobStore::is_ask_job_id(&self.job_id) {
            crate::workspace::ask_job_store::ask_job_store()
                .mark_succeeded(&self.job_id, text.clone());
        }

        let latency_ms = self.started.elapsed().as_millis() as u64;
        let now = Utc::now();
        self.agent_turn_jobs.write().await.insert(
            self.job_id.clone(),
            AgentTurnJobRecord {
                status: "succeeded".to_string(),
                output_text: Some(text),
                error: None,
                finished_at: Some(now),
            },
        );
        *self.last_agent_turn_at.write().await = Some(now);
        *self.last_agent_turn_latency_ms.write().await = Some(latency_ms);
    }

    async fn agent_error(&self, _turn_id: u64, message: String) {
        if crate::workspace::ask_job_store::AskJobStore::is_ask_job_id(&self.job_id) {
            crate::workspace::ask_job_store::ask_job_store()
                .mark_failed(&self.job_id, message.clone());
        }

        let latency_ms = self.started.elapsed().as_millis() as u64;
        let now = Utc::now();
        self.agent_turn_jobs.write().await.insert(
            self.job_id.clone(),
            AgentTurnJobRecord {
                status: "failed".to_string(),
                output_text: None,
                error: Some(message),
                finished_at: Some(now),
            },
        );
        *self.last_agent_turn_at.write().await = Some(now);
        *self.last_agent_turn_latency_ms.write().await = Some(latency_ms);
    }

    async fn notice(&self, _message: String) {}

    async fn tool_invoked(&self, _tool_name: String, _input_summary: String) {}

    async fn tool_payload(
        &self,
        _tool_name: String,
        _tool_input: Value,
        _tool_output: Value,
        _input_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
        _output_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
    ) {
    }
}

struct IngestAgentStreamSink {
    stream_id: String,
    session_id: String,
    job_id: String,
    stream: TurnStreamEntry,
    delivery_target: channel_delivery::ChannelDeliveryTarget,
    dispatch_client: reqwest::Client,
    delivery_records: Arc<RwLock<HashMap<String, channel_delivery::JobDeliveryRecord>>>,
    channel_deliveries: Arc<RwLock<HashMap<String, channel_delivery::ChannelDeliveryTarget>>>,
    last_delivery_at: Arc<RwLock<Option<DateTime<Utc>>>>,
    last_delivery_latency_ms: Arc<RwLock<Option<u64>>>,
    cancelled_streams: Arc<RwLock<BoundedDedupSet>>,
    delivery_started: std::time::Instant,
    parts: std::sync::Mutex<crate::turn_parts::TurnPartsAccumulator>,
    reactions: std::sync::Mutex<Vec<medousa_types::MessageReaction>>,
}

impl IngestAgentStreamSink {
    async fn persist_assistant_turn(
        &self,
        content: String,
        tool_names: Vec<String>,
        answer_state: Option<String>,
    ) {
        let turn = self
            .parts
            .lock()
            .map(|mut parts| {
                parts.finalize_assistant_turn(
                    content.clone(),
                    tool_names.clone(),
                    answer_state.clone(),
                )
            })
            .unwrap_or_else(|_| {
                crate::turn_parts::conversation_turn_from_parts(
                    "assistant",
                    content,
                    tool_names,
                    answer_state,
                    vec![],
                )
            });
        // The reaction effect is persisted with the immutable assistant turn
        // that produced it; it does not become conversation prose.
        let reactions = self
            .reactions
            .lock()
            .map(|reactions| reactions.clone())
            .unwrap_or_default();
        let mut turn = turn;
        turn.reactions = reactions;
        if let Err(error) = crate::session::append_turn(&self.session_id, &turn).await {
            tracing::error!(session_id = %self.session_id, %error, "ingest assistant turn persistence failed");
        }
    }
}

#[async_trait]
impl AgentStreamSink for IngestAgentStreamSink {
    async fn agent_reaction(&self, _turn_id: u64, reaction: medousa_types::MessageReaction) {
        if let Ok(mut reactions) = self.reactions.lock()
            && reactions
                .iter()
                .all(|existing| existing.effect_id != reaction.effect_id)
        {
            reactions.push(reaction.clone());
        }
        if let Err(err) = channel_delivery::dispatch_channel_reaction(
            &self.dispatch_client,
            &self.delivery_target,
            &reaction,
        )
        .await
        {
            tracing::warn!(job_id = %self.job_id, %err, "ingest reaction delivery failed");
        }
    }

    async fn content_chunk(&self, _turn_id: u64, delta: String) {
        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::content_delta_stream_event(&self.stream_id, &delta),
        );
    }

    async fn reasoning_chunk(&self, _turn_id: u64, delta: String) {
        if let Ok(mut parts) = self.parts.lock() {
            parts.push_reasoning_delta(&delta);
        }
        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::reasoning_delta_stream_event(&self.stream_id, &delta),
        );
    }

    async fn agent_worker_ack(
        &self,
        _turn_id: u64,
        text: String,
        tool_names: Vec<String>,
        work_id: Option<String>,
    ) {
        if self
            .cancelled_streams
            .read()
            .await
            .contains(&self.stream_id)
        {
            return;
        }

        let assistant_turn = self
            .parts
            .lock()
            .map(|mut parts| {
                parts.finalize_worker_ack_turn(text.clone(), tool_names.clone(), work_id.clone())
            })
            .unwrap_or_else(|_| {
                crate::turn_parts::conversation_turn_from_parts(
                    "assistant",
                    text.clone(),
                    tool_names.clone(),
                    Some("worker_ack".to_string()),
                    vec![crate::turn_parts::TurnPart::Text {
                        markdown: text.clone(),
                        segment_id: None,
                        model_round: None,
                    }],
                )
            });
        if let Err(error) = crate::session::append_turn(&self.session_id, &assistant_turn).await {
            tracing::error!(session_id = %self.session_id, %error, "ingest worker acknowledgement persistence failed");
            return;
        }

        if crate::channel_delivery::is_external_push_channel(&self.delivery_target.channel) {
            let payload = crate::turn_worker_notify::TurnWorkerSpawnNotifyPayload {
                work_id: work_id.clone().unwrap_or_else(|| self.job_id.clone()),
                user_ack: text.clone(),
                intent: None,
            };
            if let Err(err) = crate::turn_worker_notify::notify_turn_worker_spawned(
                &self.dispatch_client,
                &self.delivery_target,
                payload,
            )
            .await
            {
                eprintln!(
                    "ingest worker spawn channel notify failed job_id={} channel={}: {err:#}",
                    self.job_id, self.delivery_target.channel
                );
            }
        }

        if let Ok(event) = crate::interactive_turn_runtime::worker_ack_stream_event_with_tools(
            &self.stream_id,
            &text,
            tool_names,
            work_id.as_deref(),
        ) {
            publish_interactive_turn_event(&self.stream, Ok(event));
        }
    }

    async fn agent_turn_progress(&self, _turn_id: u64, message: String, tool_names: Vec<String>) {
        if self
            .cancelled_streams
            .read()
            .await
            .contains(&self.stream_id)
        {
            return;
        }

        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::turn_progress_stream_event(
                &self.stream_id,
                &message,
                tool_names,
            ),
        );
    }

    async fn agent_needs_input(&self, _turn_id: u64, text: String, tool_names: Vec<String>) {
        if self
            .cancelled_streams
            .read()
            .await
            .contains(&self.stream_id)
        {
            publish_interactive_turn_event(
                &self.stream,
                crate::interactive_turn_runtime::error_stream_event(
                    &self.stream_id,
                    "ingest turn cancelled by /stop",
                ),
            );
            return;
        }

        self.persist_assistant_turn(
            text.clone(),
            tool_names.clone(),
            Some("needs_input".to_string()),
        )
        .await;

        let latency_ms = self.delivery_started.elapsed().as_millis() as u64;
        let delivery_text = crate::agent_runtime::format_channel_delivery_text(
            &text,
            &tool_names,
            &self.delivery_target.channel,
        );
        if delivery_text.trim().is_empty() {
            // A reaction-only turn has already delivered its provider effect.
            mark_job_delivery_success(
                &self.job_id,
                latency_ms,
                None,
                &self.delivery_records,
                &self.last_delivery_at,
                &self.last_delivery_latency_ms,
            )
            .await;
        } else {
            if let Err(err) = channel_delivery::dispatch_channel_message(
                &self.dispatch_client,
                &self.delivery_target,
                &delivery_text,
            )
            .await
            {
                eprintln!(
                    "ingest agent turn channel dispatch failed job_id={} channel={}: {err:#}",
                    self.job_id, self.delivery_target.channel
                );
                mark_job_delivery_success(
                    &self.job_id,
                    latency_ms,
                    Some(err.to_string()),
                    &self.delivery_records,
                    &self.last_delivery_at,
                    &self.last_delivery_latency_ms,
                )
                .await;
            } else {
                mark_job_delivery_success(
                    &self.job_id,
                    latency_ms,
                    None,
                    &self.delivery_records,
                    &self.last_delivery_at,
                    &self.last_delivery_latency_ms,
                )
                .await;
            }
        }

        self.channel_deliveries.write().await.remove(&self.job_id);

        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::needs_input_stream_event_with_tools(
                &self.stream_id,
                &text,
                tool_names,
            ),
        );
    }

    async fn agent_response(&self, _turn_id: u64, text: String, tool_names: Vec<String>) {
        if self
            .cancelled_streams
            .read()
            .await
            .contains(&self.stream_id)
        {
            publish_interactive_turn_event(
                &self.stream,
                crate::interactive_turn_runtime::error_stream_event(
                    &self.stream_id,
                    "ingest turn cancelled by /stop",
                ),
            );
            return;
        }

        self.persist_assistant_turn(text.clone(), tool_names.clone(), None)
            .await;

        let latency_ms = self.delivery_started.elapsed().as_millis() as u64;
        let delivery_text = crate::agent_runtime::format_channel_delivery_text(
            &text,
            &tool_names,
            &self.delivery_target.channel,
        );
        if let Err(err) = channel_delivery::dispatch_channel_message(
            &self.dispatch_client,
            &self.delivery_target,
            &delivery_text,
        )
        .await
        {
            eprintln!(
                "ingest agent turn channel dispatch failed job_id={} channel={}: {err:#}",
                self.job_id, self.delivery_target.channel
            );
            mark_job_delivery_success(
                &self.job_id,
                latency_ms,
                Some(err.to_string()),
                &self.delivery_records,
                &self.last_delivery_at,
                &self.last_delivery_latency_ms,
            )
            .await;
        } else {
            mark_job_delivery_success(
                &self.job_id,
                latency_ms,
                None,
                &self.delivery_records,
                &self.last_delivery_at,
                &self.last_delivery_latency_ms,
            )
            .await;
        }

        self.channel_deliveries.write().await.remove(&self.job_id);

        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::final_stream_event_with_tools(
                &self.stream_id,
                &text,
                tool_names,
            ),
        );
    }

    async fn agent_error(&self, _turn_id: u64, message: String) {
        let failure = crate::turn_failure::TurnFailure::from_debug(&message);
        let latency_ms = self.delivery_started.elapsed().as_millis() as u64;
        let user_message = format!("Sorry — {}", failure.operator_message);
        let _ = channel_delivery::dispatch_channel_message(
            &self.dispatch_client,
            &self.delivery_target,
            &user_message,
        )
        .await;
        mark_job_delivery_success(
            &self.job_id,
            latency_ms,
            Some(failure.debug_message.clone()),
            &self.delivery_records,
            &self.last_delivery_at,
            &self.last_delivery_latency_ms,
        )
        .await;
        self.channel_deliveries.write().await.remove(&self.job_id);

        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::error_stream_event_from_failure(
                &self.stream_id,
                &failure,
            ),
        );
    }

    async fn notice(&self, message: String) {
        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::debug_status_stream_event(
                &self.stream_id,
                "orchestration",
                &message,
            ),
        );
    }

    async fn tool_invoked(&self, tool_name: String, input_summary: String) {
        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::debug_status_stream_event(
                &self.stream_id,
                "tool",
                &format!("tool={tool_name} {input_summary}"),
            ),
        );
    }

    async fn tool_run_started(
        &self,
        tool_run_id: String,
        tool_name: String,
        input_summary: String,
        input_params: Vec<medousa_types::daemon_api::ToolInputParam>,
        tool_round: usize,
    ) {
        if let Ok(mut parts) = self.parts.lock() {
            parts.tool_started_with_params(
                &tool_run_id,
                &tool_name,
                &input_summary,
                input_params.clone(),
                tool_round,
            );
        }
        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::tool_started_stream_event(
                &self.stream_id,
                &tool_run_id,
                &tool_name,
                &input_summary,
                input_params,
                tool_round,
            ),
        );
    }

    async fn tool_run_finished(
        &self,
        tool_run_id: String,
        tool_name: String,
        status: String,
        input_summary: String,
        output_summary: Option<String>,
        tool_input: Value,
        tool_output: Value,
        input_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
        output_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
        tool_round: usize,
    ) {
        let safe_input = crate::settings_guard::redact_json_value(&tool_input);
        let safe_output = crate::settings_guard::redact_json_value(&tool_output);
        let input_receipt = input_receipt.or_else(|| {
            crate::payload_receipt::receipt_meta(
                &safe_input,
                crate::payload_receipt::DEFAULT_MAX_INLINE_BYTES,
            )
        });
        let output_receipt = output_receipt.or_else(|| {
            crate::payload_receipt::receipt_meta(
                &safe_output,
                crate::payload_receipt::DEFAULT_MAX_INLINE_BYTES,
            )
        });
        let artifact_refs = crate::agent_runtime::tool_stream::artifact_refs_from_receipts(
            input_receipt.as_ref(),
            output_receipt.as_ref(),
        );
        if let Ok(mut parts) = self.parts.lock() {
            parts.tool_finished(
                &tool_run_id,
                &status,
                output_summary.clone(),
                crate::turn_parts::artifact_refs_from_stream(&artifact_refs),
            );
        }
        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::tool_finished_stream_event(
                &self.stream_id,
                &tool_run_id,
                &tool_name,
                &status,
                &input_summary,
                crate::agent_runtime::tool_stream::preview_tool_input(&tool_input),
                output_summary.as_deref(),
                tool_round,
                artifact_refs,
            ),
        );
    }

    async fn tool_payload(
        &self,
        tool_name: String,
        _tool_input: Value,
        _tool_output: Value,
        _input_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
        _output_receipt: Option<crate::payload_receipt::ArtifactReceiptMeta>,
    ) {
        publish_interactive_turn_event(
            &self.stream,
            crate::interactive_turn_runtime::status_stream_event(
                &self.stream_id,
                "tool",
                &format!("tool_payload={tool_name}"),
            ),
        );
    }
}

async fn start_ingest_ask_stream(
    state: &AppState,
    mapping_key: &str,
    session_id: &str,
    prompt: String,
    manuscript_id: Option<String>,
    request: &IngestRequest,
) -> Result<IngestAskStream, (StatusCode, String)> {
    let runtime_config = resolve_session_runtime_config(state, session_id)
        .await
        .map_err(internal_error)?;

    let now = Utc::now();
    let job_id_str = format!(
        "medousa-daemon-ingest-{}-{}",
        now.timestamp_millis(),
        &session_id[..8.min(session_id.len())]
    );

    let interactive_request = session_mapping::build_interactive_turn_request_for_ingest(
        session_id,
        prompt,
        &runtime_config.draft_provider,
        &runtime_config.draft_model,
        &runtime_config.response_depth_mode,
        &runtime_config.reasoning_effort,
        Some(request),
        manuscript_id,
        None,
        None,
    );

    let stream_id = format!("ingest-{}", Uuid::new_v4().simple());
    {
        let port = crate::engine_adapters::turn_stream_registry_adapter(
            state.interactive_turn_streams.clone(),
        );
        port.register_stream(&stream_id).await;
    }
    let stream_entry = state
        .interactive_turn_streams
        .read()
        .await
        .get(&stream_id)
        .cloned()
        .expect("ingest stream registered");
    let stream_url =
        crate::ingest_stream::build_ingest_stream_url(&state.daemon_base_url, &stream_id);

    state.active_ingest_jobs.write().await.insert(
        mapping_key.to_string(),
        session_mapping::ActiveIngestJob {
            job_id: job_id_str.clone(),
            stream_id: stream_id.clone(),
            channel: request.channel.clone(),
            user_id: request.user_id.clone(),
            channel_id: request.channel_id.clone(),
            session_id: session_id.to_string(),
        },
    );
    state.channel_deliveries.write().await.insert(
        job_id_str.clone(),
        channel_delivery::ChannelDeliveryTarget::new(
            request.channel.clone(),
            request.user_id.clone(),
            request.channel_id.clone(),
            session_id.to_string(),
            Some(stream_id.clone()),
        ),
    );
    record_job_delivery_pending(state, &job_id_str).await;

    let stream_registry = state.interactive_turn_streams.clone();
    let cancelled_streams = state.cancelled_ingest_streams.clone();
    let cancelled_streams_cleanup = state.cancelled_ingest_streams.clone();
    let agent_runtime = state.platform.agent_handle();
    let backend = state.backend.clone();
    let dispatch_client = state.channel_dispatch_client.clone();
    let delivery_records = state.job_delivery_records.clone();
    let channel_deliveries = state.channel_deliveries.clone();
    let last_delivery_at = state.last_delivery_at.clone();
    let last_delivery_latency_ms = state.last_delivery_latency_ms.clone();
    let active_jobs = state.active_ingest_jobs.clone();
    let mapping_key_for_cleanup = mapping_key.to_string();
    let stream_id_for_task = stream_id.clone();
    let stream_id_for_cleanup = stream_id.clone();
    let session_id_owned = session_id.to_string();
    let delivery_target = channel_delivery::ChannelDeliveryTarget::new(
        request.channel.clone(),
        request.user_id.clone(),
        request.channel_id.clone(),
        session_id_owned.clone(),
        Some(stream_id.clone()),
    );

    let job_id_for_sink = job_id_str.clone();
    let continuation_scope = crate::turn_continuation::TurnContinuationScope {
        turn_correlation_id: job_id_str.clone(),
        session_id: session_id_owned.clone(),
        identity_user_id: interactive_request.identity_user_id.clone(),
        original_prompt: interactive_request.prompt.clone(),
        delivery_target: Some(channel_delivery::ChannelDeliveryTarget::new(
            request.channel.clone(),
            request.user_id.clone(),
            request.channel_id.clone(),
            session_id_owned.clone(),
            Some(stream_id.clone()),
        )),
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
    let execution = crate::agent_runtime::execution_context::TurnExecutionContext::from_scope(
        stream_id.clone(),
        crate::request_principal::RequestPrincipal::continuation(
            continuation_scope
                .identity_user_id
                .clone()
                .unwrap_or_else(crate::user_profiles::resolve_workshop_identity_user_id),
        ),
        tokio_util::sync::CancellationToken::new(),
        std::time::Instant::now() + std::time::Duration::from_secs(2 * 60 * 60),
        continuation_scope.clone(),
    )
    .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let execution_lease = agent_runtime
        .execution_registry
        .admit(execution)
        .map_err(|error| (StatusCode::TOO_MANY_REQUESTS, error.to_string()))?;
    let execution_context = execution_lease.context().clone();
    tokio::spawn(async move {
        let _execution_lease = execution_lease;
        // Brief guard so the client's SSE subscribe wins the race against the first
        // (cosmetic) status event; answer tokens arrive far later regardless.
        tokio::time::sleep(Duration::from_millis(25)).await;

        publish_interactive_turn_event(
            &stream_entry,
            crate::interactive_turn_runtime::status_stream_event(
                &stream_id_for_task,
                "accepted",
                "ingest accepted; agent runtime started",
            ),
        );

        let sink: Arc<dyn AgentStreamSink> = Arc::new(IngestAgentStreamSink {
            stream_id: stream_id_for_task.clone(),
            session_id: session_id_owned,
            job_id: job_id_for_sink,
            stream: stream_entry.clone(),
            delivery_target,
            dispatch_client,
            delivery_records,
            channel_deliveries,
            last_delivery_at,
            last_delivery_latency_ms,
            cancelled_streams,
            delivery_started: std::time::Instant::now(),
            parts: std::sync::Mutex::new(crate::turn_parts::TurnPartsAccumulator::default()),
            reactions: std::sync::Mutex::new(Vec::new()),
        });

        crate::agent_runtime::run_agent_turn(
            &stream_id_for_task,
            interactive_request,
            &backend,
            agent_runtime.as_ref(),
            sink,
            Some(continuation_scope),
            execution_context,
            None,
            None,
        )
        .await;

        active_jobs.write().await.remove(&mapping_key_for_cleanup);

        // The cancellation tombstone is only meaningful while this stream runs;
        // drop it now that the turn is finalized (the bounded set also caps it).
        cancelled_streams_cleanup
            .write()
            .await
            .remove(&stream_id_for_cleanup);

        // Mark the channel closed but keep it (and its replay buffer) in the
        // registry for a grace window so a client reconnecting right at the end
        // can still replay the terminal event with `?since=`.
        stream_entry.channel.mark_closed();
        tokio::time::sleep(Duration::from_secs(30)).await;
        let mut guard = stream_registry.write().await;
        guard.remove(&stream_id_for_cleanup);
    });

    Ok(IngestAskStream {
        job_id: job_id_str,
        stream_id,
        stream_url,
    })
}

pub async fn get_job_attempts_graceful(
    runtime: &RuntimeComposition,
    job_id: &str,
) -> std::result::Result<Vec<stasis::domain::runtime::job_attempt::JobAttempt>, (StatusCode, String)>
{
    match runtime.list_job_attempts(job_id).await {
        Ok(attempts) => Ok(attempts),
        Err(err) if is_missing_runtime_table_error(&err.to_string()) => Ok(Vec::new()),
        Err(err) => Err(internal_error(err)),
    }
}

#[cfg(test)]
mod stream_version_tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::HeaderValue;
    use medousa_engine::{Principal, TurnEnvelope};

    #[test]
    fn denied_whatsapp_sender_has_no_reply_or_delivery() {
        let Json(response) = build_ingest_response(
            "ignored-session".into(),
            None,
            denied_sender_reply("WhatsApp").into(),
            false,
            None,
            None,
            false,
        );
        assert!(response.reply.is_empty());
        assert!(!response.is_new_session);
        assert!(!response.stream_ready);
        assert!(response.job_id.is_none());
        assert_eq!(
            denied_sender_reply("telegram"),
            "This sender is not on the Telegram allowlist for this bot."
        );
    }

    #[test]
    fn stream_v1_remains_the_default() {
        assert_eq!(
            requested_stream_version(&HeaderMap::new()).unwrap(),
            StreamWireVersion::V1
        );
    }

    #[test]
    fn stream_v2_requires_an_explicit_accepted_media_type() {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("TEXT/EVENT-STREAM; Medousa-Version=\"2\""),
        );
        assert_eq!(
            requested_stream_version(&headers).unwrap(),
            StreamWireVersion::V2
        );
    }

    #[test]
    fn stream_v3_requires_an_explicit_accepted_media_type() {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("TEXT/EVENT-STREAM; Medousa-Version=\"3\""),
        );
        assert_eq!(
            requested_stream_version(&headers).unwrap(),
            StreamWireVersion::V3
        );
    }

    #[test]
    fn unsupported_explicit_stream_version_is_rejected() {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("text/event-stream; medousa-version=99"),
        );
        let (status, message) = requested_stream_version(&headers).unwrap_err();
        assert_eq!(status, StatusCode::NOT_ACCEPTABLE);
        assert!(message.contains("unsupported"));
    }

    #[test]
    fn compatible_fallback_wins_over_an_unsupported_alternative() {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("text/event-stream; medousa-version=99, text/event-stream"),
        );
        assert_eq!(
            requested_stream_version(&headers).unwrap(),
            StreamWireVersion::V1
        );
    }

    #[tokio::test]
    async fn replay_live_join_emits_each_sequence_exactly_once() {
        let root = std::env::temp_dir().join(format!("medousa-sse-join-{}", Uuid::new_v4()));
        let turn_id = "turn-replay-live-join";
        let entry = TurnStreamEntry {
            channel: TurnEventChannel::new(8),
            log: Arc::new(
                TurnEventLog::open_in(&root, TurnEnvelope::new(turn_id, Principal::operator()))
                    .unwrap(),
            ),
        };
        publish_interactive_turn_event(
            &entry,
            crate::interactive_turn_runtime::status_stream_event(turn_id, "one", "replay"),
        );
        let registry = crate::daemon::turn_stream_registry::new_turn_stream_registry();
        registry
            .write()
            .await
            .insert(turn_id.to_string(), entry.clone());

        let response = stream_events_from_registry(
            &registry,
            turn_id,
            "test stream",
            Some(0),
            &HeaderMap::new(),
        )
        .await
        .unwrap();

        publish_interactive_turn_event(
            &entry,
            crate::interactive_turn_runtime::status_stream_event(turn_id, "two", "live"),
        );
        entry.channel.mark_closed();

        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert_eq!(body.matches("\"seq\":1").count(), 1, "{body}");
        assert_eq!(body.matches("\"seq\":2").count(), 1, "{body}");
        assert!(body.find("\"seq\":1").unwrap() < body.find("\"seq\":2").unwrap());

        entry.log.close_journal();
        std::fs::remove_dir_all(root).ok();
    }

    #[tokio::test]
    async fn v2_replay_skips_v3_only_facts_without_fabricating_events() {
        let root = std::env::temp_dir().join(format!("medousa-v2-from-v3-{}", Uuid::new_v4()));
        let turn_id = "turn-v2-from-v3";
        let entry = TurnStreamEntry {
            channel: TurnEventChannel::new(8),
            log: Arc::new(
                TurnEventLog::open_in(&root, TurnEnvelope::new(turn_id, Principal::operator()))
                    .unwrap(),
            ),
        };
        let started = medousa_types::TurnStreamEventV3::AssistantTextStarted {
            segment_id: "segment-1".into(),
            model_round: 1,
        };
        entry
            .log
            .append_sequenced_with_stream_v3(
                1,
                medousa_engine::TurnEvent::StreamMirror(serde_json::to_value(&started).unwrap()),
                Some(Utc::now()),
                started,
                None,
            )
            .unwrap();
        let append = medousa_types::TurnStreamEventV3::ContentAppend {
            segment_id: "segment-1".into(),
            text: "visible".into(),
        };
        entry
            .log
            .append_sequenced_with_stream_v3(
                2,
                medousa_engine::TurnEvent::ContentDelta {
                    delta: "visible".into(),
                },
                Some(Utc::now()),
                append,
                None,
            )
            .unwrap();
        let registry = crate::daemon::turn_stream_registry::new_turn_stream_registry();
        registry
            .write()
            .await
            .insert(turn_id.to_string(), entry.clone());
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("text/event-stream; medousa-version=2"),
        );

        let response =
            stream_events_from_registry(&registry, turn_id, "test stream", Some(0), &headers)
                .await
                .unwrap();
        entry.channel.mark_closed();
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();

        assert!(!body.contains("assistant_text_started"), "{body}");
        assert!(!body.contains("\"seq\":1"), "{body}");
        assert_eq!(body.matches("\"seq\":2").count(), 1, "{body}");
        assert!(body.contains("\"text\":\"visible\""), "{body}");

        entry.log.close_journal();
        std::fs::remove_dir_all(root).ok();
    }

    #[tokio::test]
    async fn v3_replay_returns_native_facts_without_requiring_a_client_fold() {
        let root = std::env::temp_dir().join(format!("medousa-v3-replay-{}", Uuid::new_v4()));
        let turn_id = "turn-v3-replay";
        let entry = TurnStreamEntry {
            channel: TurnEventChannel::new(8),
            log: Arc::new(
                TurnEventLog::open_in(&root, TurnEnvelope::new(turn_id, Principal::operator()))
                    .unwrap(),
            ),
        };
        let started = medousa_types::TurnStreamEventV3::AssistantTextStarted {
            segment_id: "segment-1".into(),
            model_round: 1,
        };
        entry
            .log
            .append_sequenced_with_stream_v3(
                1,
                medousa_engine::TurnEvent::StreamMirror(serde_json::to_value(&started).unwrap()),
                Some(Utc::now()),
                started,
                None,
            )
            .unwrap();
        let append = medousa_types::TurnStreamEventV3::ContentAppend {
            segment_id: "segment-1".into(),
            text: "visible".into(),
        };
        entry
            .log
            .append_sequenced_with_stream_v3(
                2,
                medousa_engine::TurnEvent::ContentDelta {
                    delta: "visible".into(),
                },
                Some(Utc::now()),
                append,
                None,
            )
            .unwrap();
        let registry = crate::daemon::turn_stream_registry::new_turn_stream_registry();
        registry
            .write()
            .await
            .insert(turn_id.to_string(), entry.clone());
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("text/event-stream; medousa-version=3"),
        );

        let response =
            stream_events_from_registry(&registry, turn_id, "test stream", Some(0), &headers)
                .await
                .unwrap();
        assert_eq!(
            response.headers().get(CONTENT_TYPE).unwrap(),
            medousa_types::turn_stream::TURN_STREAM_V3_MEDIA_TYPE
        );
        entry.channel.mark_closed();
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();

        assert!(body.contains("event: turn_stream_v3"), "{body}");
        assert!(
            body.contains("\"type\":\"assistant_text_started\""),
            "{body}"
        );
        assert!(body.contains("\"seq\":1"), "{body}");
        assert!(body.contains("\"type\":\"content_append\""), "{body}");
        assert!(body.contains("\"seq\":2"), "{body}");

        entry.log.close_journal();
        std::fs::remove_dir_all(root).ok();
    }
}
