use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

pub use medousa_types::daemon_api::{
    ActiveSessionTurn, ActiveSessionTurnResponse, CancelActiveSessionTurnResponse,
};
pub use medousa_types::turn_ticket::{
    TurnTicket, TurnTicketConflict, TurnTicketMode, TurnTicketPhase,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TurnTicketResponse {
    pub turn_id: String,
    pub session_id: String,
    pub mode: TurnTicketMode,
    pub phase: TurnTicketPhase,
    pub accepted_at_utc: DateTime<Utc>,
    pub stream_url: String,
    pub stream_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_card_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_notice: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionActiveTurnsResponse {
    pub session_id: String,
    pub turns: Vec<TurnTicket>,
}

pub struct TurnTicketRegistryInner {
    by_id: HashMap<String, TurnTicket>,
    quiet: HashSet<String>,
    interactive_by_session: HashMap<String, String>,
}

pub type TurnTicketRegistry = Arc<RwLock<TurnTicketRegistryInner>>;

pub fn new_registry() -> TurnTicketRegistry {
    Arc::new(RwLock::new(TurnTicketRegistryInner {
        by_id: HashMap::new(),
        quiet: HashSet::new(),
        interactive_by_session: HashMap::new(),
    }))
}

pub fn prompt_preview(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() <= 96 {
        line.to_string()
    } else {
        let mut preview = line.chars().take(95).collect::<String>();
        preview.push('…');
        preview
    }
}

#[cfg(test)]
mod prompt_preview_tests {
    use super::prompt_preview;

    #[test]
    fn truncates_by_characters() {
        let prompt = format!("{}tail", "a".repeat(96));
        let preview = prompt_preview(&prompt);

        assert_eq!(preview.chars().count(), 96);
        assert_eq!(preview, format!("{}…", "a".repeat(95)));
    }

    #[test]
    fn does_not_split_unicode() {
        let prompt = format!("{}👀 after the boundary", "a".repeat(93));
        let preview = prompt_preview(&prompt);

        assert_eq!(preview.chars().count(), 96);
        assert_eq!(preview, format!("{}👀 …", "a".repeat(93)));
    }
}

pub fn phase_from_stream_event(event_type: &str, terminal: bool) -> TurnTicketPhase {
    match event_type {
        "worker_ack" => TurnTicketPhase::WorkerHandoff,
        "workshop_ack" => TurnTicketPhase::WorkshopHandoff,
        "budget_approval" => TurnTicketPhase::BudgetBlocked,
        "error" => TurnTicketPhase::Error,
        _ if terminal => TurnTicketPhase::Done,
        _ => TurnTicketPhase::Streaming,
    }
}

pub async fn register_turn(
    registry: &TurnTicketRegistry,
    ticket: TurnTicket,
) -> Result<(), TurnTicketConflict> {
    register_with_visibility(registry, ticket, false).await
}

/// Recovery owns the session lock but clients must not attach to its internal
/// activity stream unless it reaches an operator interaction.
pub(crate) async fn register_with_visibility(
    registry: &TurnTicketRegistry,
    ticket: TurnTicket,
    quiet: bool,
) -> Result<(), TurnTicketConflict> {
    let mut guard = registry.write().await;
    if ticket.mode == TurnTicketMode::Interactive {
        if let Some(existing_id) = guard.interactive_by_session.get(&ticket.session_id) {
            let allow_fork = guard
                .by_id
                .get(existing_id)
                .is_some_and(|existing| existing.phase.composer_handoff());
            if !allow_fork {
                return Err(TurnTicketConflict {
                    message: "session already has an active interactive turn".to_string(),
                });
            }
        }
        guard
            .interactive_by_session
            .insert(ticket.session_id.clone(), ticket.turn_id.clone());
    }
    if quiet {
        guard.quiet.insert(ticket.turn_id.clone());
    }
    guard.by_id.insert(ticket.turn_id.clone(), ticket);
    Ok(())
}

pub async fn note_stream_event(
    registry: &TurnTicketRegistry,
    turn_id: &str,
    event_type: &str,
    phase: &str,
    terminal: bool,
) {
    let next = match (event_type, phase, terminal) {
        ("turn_completed", "failed", true) => TurnTicketPhase::Error,
        ("turn_completed", "cancelled", true) => TurnTicketPhase::Cancelled,
        _ => phase_from_stream_event(event_type, terminal),
    };
    let mut guard = registry.write().await;
    let Some(ticket) = guard.by_id.get_mut(turn_id) else {
        return;
    };
    ticket.phase = next;
    ticket.updated_at = Utc::now();
    let terminal = next.terminal();
    if terminal && ticket.mode == TurnTicketMode::Interactive {
        let session_id = ticket.session_id.clone();
        if guard
            .interactive_by_session
            .get(&session_id)
            .is_some_and(|active| active == turn_id)
        {
            guard.interactive_by_session.remove(&session_id);
        }
    }
    if terminal
        || matches!(
            event_type,
            "permission_request" | "secret_request" | "budget_approval" | "browser_challenge"
        )
    {
        guard.quiet.remove(turn_id);
    }
    drop(guard);
    #[cfg(feature = "full-daemon")]
    if terminal {
        crate::creative_jobs::observe_phase(turn_id, next.as_str()).await;
    }
    #[cfg(feature = "full-daemon")]
    if terminal && turn_id.starts_with("agent_message_") {
        crate::agent_messaging::observe_delivery_phase(turn_id, next.as_str()).await;
    }
}

pub async fn mark_cancelled(registry: &TurnTicketRegistry, turn_id: &str) {
    let mut guard = registry.write().await;
    let Some(ticket) = guard.by_id.get_mut(turn_id) else {
        return;
    };
    ticket.phase = TurnTicketPhase::Cancelled;
    ticket.updated_at = Utc::now();
    if ticket.mode == TurnTicketMode::Interactive {
        let session_id = ticket.session_id.clone();
        guard.interactive_by_session.remove(&session_id);
    }
    drop(guard);
    #[cfg(feature = "full-daemon")]
    crate::creative_jobs::observe_phase(turn_id, "cancelled").await;
}

pub async fn clear_turn(registry: &TurnTicketRegistry, turn_id: &str) {
    let phase = {
        let mut guard = registry.write().await;
        guard.quiet.remove(turn_id);
        let phase = guard.by_id.get(turn_id).map(|ticket| ticket.phase);
        if let Some(ticket) = guard.by_id.remove(turn_id)
            && ticket.mode == TurnTicketMode::Interactive
        {
            guard.interactive_by_session.remove(&ticket.session_id);
        }
        phase
    };
    #[cfg(feature = "full-daemon")]
    if let Some(phase) = phase {
        crate::creative_jobs::observe_phase(
            turn_id,
            if phase.terminal() {
                phase.as_str()
            } else {
                "interrupted"
            },
        )
        .await;
    }
    #[cfg(feature = "full-daemon")]
    if let Some(phase) = phase
        && turn_id.starts_with("agent_message_")
    {
        crate::agent_messaging::observe_delivery_phase(turn_id, phase.as_str()).await;
    }
    #[cfg(not(feature = "full-daemon"))]
    let _ = phase;
}

/// Drop the turn ticket after the orchestrator returns unless handoff is still active.
pub async fn clear_turn_after_run(registry: &TurnTicketRegistry, turn_id: &str) {
    let keep = get_turn(registry, turn_id).await.is_some_and(|ticket| {
        matches!(
            ticket.phase,
            TurnTicketPhase::WorkerHandoff | TurnTicketPhase::BudgetBlocked
        )
    });
    if !keep {
        clear_turn(registry, turn_id).await;
    }
}

pub async fn get_turn(registry: &TurnTicketRegistry, turn_id: &str) -> Option<TurnTicket> {
    registry.read().await.by_id.get(turn_id).cloned()
}

pub async fn list_active_for_session(
    registry: &TurnTicketRegistry,
    session_id: &str,
) -> Vec<TurnTicket> {
    let guard = registry.read().await;
    guard
        .by_id
        .values()
        .filter(|ticket| {
            ticket.session_id == session_id
                && !ticket.phase.terminal()
                && !guard.quiet.contains(&ticket.turn_id)
        })
        .cloned()
        .collect()
}

#[cfg(feature = "full-daemon")]
pub(crate) async fn sidebar_phases(
    registry: &TurnTicketRegistry,
) -> Vec<(String, TurnTicketPhase)> {
    let guard = registry.read().await;
    guard
        .by_id
        .values()
        .filter(|t| !t.phase.terminal() && !guard.quiet.contains(&t.turn_id))
        .map(|t| (t.session_id.clone(), t.phase))
        .collect()
}

pub async fn get_active_interactive_turn(
    registry: &TurnTicketRegistry,
    session_id: &str,
) -> ActiveSessionTurnResponse {
    interactive_turn(registry, session_id, false).await
}

#[cfg(any(test, feature = "full-daemon"))]
pub(crate) async fn visible_interactive_turn(
    registry: &TurnTicketRegistry,
    session_id: &str,
) -> ActiveSessionTurnResponse {
    interactive_turn(registry, session_id, true).await
}

async fn interactive_turn(
    registry: &TurnTicketRegistry,
    session_id: &str,
    visible_only: bool,
) -> ActiveSessionTurnResponse {
    let guard = registry.read().await;
    let turn_id = guard
        .interactive_by_session
        .get(session_id)
        .filter(|id| !visible_only || !guard.quiet.contains(*id));
    let Some(turn_id) = turn_id else {
        return ActiveSessionTurnResponse {
            active: false,
            turn: None,
        };
    };
    let Some(ticket) = guard.by_id.get(turn_id) else {
        return ActiveSessionTurnResponse {
            active: false,
            turn: None,
        };
    };
    ActiveSessionTurnResponse {
        active: true,
        turn: Some(active_session_turn_from_ticket(ticket)),
    }
}

pub async fn cancel_interactive_for_session(
    registry: &TurnTicketRegistry,
    session_id: &str,
) -> Option<TurnTicket> {
    let mut guard = registry.write().await;
    let turn_id = guard.interactive_by_session.remove(session_id)?;
    let ticket = guard.by_id.get_mut(&turn_id)?;
    ticket.phase = TurnTicketPhase::Cancelled;
    ticket.updated_at = Utc::now();
    Some(ticket.clone())
}

fn active_session_turn_from_ticket(ticket: &TurnTicket) -> ActiveSessionTurn {
    ActiveSessionTurn {
        turn_id: ticket.turn_id.clone(),
        session_id: ticket.session_id.clone(),
        stream_url: ticket.stream_url.clone(),
        phase: ticket.phase.as_str().to_string(),
        composer_handoff: ticket.composer_handoff(),
        started_at: ticket.started_at,
    }
}

// ── Tier 1 compat aliases ─────────────────────────────────────────────────────

pub type ActiveSessionTurnRegistry = TurnTicketRegistry;

pub async fn register_active_turn(
    registry: &TurnTicketRegistry,
    session_id: &str,
    turn_id: &str,
    stream_url: &str,
) {
    let _ = register_turn(
        registry,
        TurnTicket {
            turn_id: turn_id.to_string(),
            session_id: session_id.to_string(),
            mode: TurnTicketMode::Interactive,
            phase: TurnTicketPhase::Streaming,
            stream_url: stream_url.to_string(),
            prompt_preview: String::new(),
            workspace_card_id: None,
            started_at: Utc::now(),
            updated_at: Utc::now(),
        },
    )
    .await;
}

pub async fn clear_active_turn(registry: &TurnTicketRegistry, session_id: &str) {
    let turn_id = registry
        .read()
        .await
        .interactive_by_session
        .get(session_id)
        .cloned();
    if let Some(turn_id) = turn_id {
        clear_turn(registry, &turn_id).await;
    }
}

pub async fn clear_active_turn_by_turn_id(registry: &TurnTicketRegistry, turn_id: &str) {
    clear_turn(registry, turn_id).await;
}

pub async fn get_active_turn(
    registry: &TurnTicketRegistry,
    session_id: &str,
) -> ActiveSessionTurnResponse {
    get_active_interactive_turn(registry, session_id).await
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[tokio::test]
    async fn completed_stream_retains_actual_terminal_outcome() {
        for (phase, expected) in [
            ("failed", TurnTicketPhase::Error),
            ("cancelled", TurnTicketPhase::Cancelled),
            ("done", TurnTicketPhase::Done),
        ] {
            let registry = new_registry();
            let ticket = TurnTicket {
                turn_id: "recovery".into(),
                session_id: "s".into(),
                mode: TurnTicketMode::Interactive,
                phase: TurnTicketPhase::Streaming,
                stream_url: "/stream".into(),
                prompt_preview: String::new(),
                workspace_card_id: None,
                started_at: Utc::now(),
                updated_at: Utc::now(),
            };
            register_with_visibility(&registry, ticket, true)
                .await
                .unwrap();
            note_stream_event(&registry, "recovery", "turn_completed", phase, true).await;
            assert_eq!(
                get_turn(&registry, "recovery").await.unwrap().phase,
                expected
            );
            assert!(!get_active_interactive_turn(&registry, "s").await.active);
        }
    }
    #[tokio::test]
    async fn quiet_turn_keeps_session_lock_and_surfaces_only_for_input() {
        for action in [
            "permission_request",
            "browser_challenge",
            "budget_approval",
            "secret_request",
        ] {
            let registry = new_registry();
            let ticket = TurnTicket {
                turn_id: "recovery".into(),
                session_id: "s".into(),
                mode: TurnTicketMode::Interactive,
                phase: TurnTicketPhase::Streaming,
                stream_url: "/stream".into(),
                prompt_preview: String::new(),
                workspace_card_id: None,
                started_at: Utc::now(),
                updated_at: Utc::now(),
            };
            register_with_visibility(&registry, ticket.clone(), true)
                .await
                .unwrap();
            note_stream_event(&registry, "recovery", "tool_started", "tool_loop", false).await;
            assert!(get_active_interactive_turn(&registry, "s").await.active);
            assert!(register_turn(&registry, ticket).await.is_err());
            assert!(!visible_interactive_turn(&registry, "s").await.active);
            assert!(list_active_for_session(&registry, "s").await.is_empty());
            note_stream_event(&registry, "recovery", action, "awaiting_operator", false).await;
            assert!(visible_interactive_turn(&registry, "s").await.active);
            assert_eq!(list_active_for_session(&registry, "s").await.len(), 1);
            note_stream_event(&registry, "recovery", "turn_completed", "complete", true).await;
            assert!(!get_active_interactive_turn(&registry, "s").await.active);
        }
    }
}

#[cfg(all(test, feature = "full-daemon"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn interactive_mutex_and_stream_phases() {
        let registry = new_registry();
        register_turn(
            &registry,
            TurnTicket {
                turn_id: "turn-1".to_string(),
                session_id: "session-a".to_string(),
                mode: TurnTicketMode::Interactive,
                phase: TurnTicketPhase::Streaming,
                stream_url: "http://localhost/stream".to_string(),
                prompt_preview: "hello".to_string(),
                workspace_card_id: None,
                started_at: Utc::now(),
                updated_at: Utc::now(),
            },
        )
        .await
        .expect("register");

        let conflict = register_turn(
            &registry,
            TurnTicket {
                turn_id: "turn-2".to_string(),
                session_id: "session-a".to_string(),
                mode: TurnTicketMode::Interactive,
                phase: TurnTicketPhase::Streaming,
                stream_url: "http://localhost/stream2".to_string(),
                prompt_preview: "again".to_string(),
                workspace_card_id: None,
                started_at: Utc::now(),
                updated_at: Utc::now(),
            },
        )
        .await;
        assert!(conflict.is_err());

        note_stream_event(&registry, "turn-1", "worker_ack", "worker_ack", false).await;
        let active = get_active_interactive_turn(&registry, "session-a").await;
        let turn = active.turn.expect("turn");
        assert!(turn.composer_handoff);

        register_turn(
            &registry,
            TurnTicket {
                turn_id: "turn-2".to_string(),
                session_id: "session-a".to_string(),
                mode: TurnTicketMode::Interactive,
                phase: TurnTicketPhase::Streaming,
                stream_url: "http://localhost/stream2".to_string(),
                prompt_preview: "fork while worker runs".to_string(),
                workspace_card_id: None,
                started_at: Utc::now(),
                updated_at: Utc::now(),
            },
        )
        .await
        .expect("fork during worker handoff");

        let forked = get_active_interactive_turn(&registry, "session-a").await;
        assert_eq!(
            forked.turn.as_ref().map(|t| t.turn_id.as_str()),
            Some("turn-2")
        );

        note_stream_event(&registry, "turn-1", "final", "final", true).await;
        assert!(
            get_active_interactive_turn(&registry, "session-a")
                .await
                .active
        );
    }

    #[tokio::test]
    async fn background_turns_allow_multiple_per_session() {
        let registry = new_registry();
        for id in ["bg-1", "bg-2"] {
            register_turn(
                &registry,
                TurnTicket {
                    turn_id: id.to_string(),
                    session_id: "session-a".to_string(),
                    mode: TurnTicketMode::Background,
                    phase: TurnTicketPhase::Streaming,
                    stream_url: format!("http://localhost/{id}"),
                    prompt_preview: "ask".to_string(),
                    workspace_card_id: Some(id.to_string()),
                    started_at: Utc::now(),
                    updated_at: Utc::now(),
                },
            )
            .await
            .expect("register");
        }

        let active = list_active_for_session(&registry, "session-a").await;
        assert_eq!(active.len(), 2);
    }

    #[tokio::test]
    async fn worker_ack_stream_event_is_non_terminal_handoff() {
        let event = crate::interactive_turn_runtime::worker_ack_stream_event_with_tools(
            "turn-1",
            "On it.",
            vec![crate::public_api::COGNITION_WORKSHOP_MUTATE.to_string()],
            Some("work-1"),
        )
        .expect("event");
        assert_eq!(event.event_type, "worker_ack");
        assert_eq!(event.phase, "worker_ack");
        assert!(!event.terminal);
        assert_eq!(event.work_id.as_deref(), Some("work-1"));
    }

    #[tokio::test]
    async fn clear_turn_after_run_keeps_worker_handoff_ticket() {
        let registry = new_registry();
        register_turn(
            &registry,
            TurnTicket {
                turn_id: "turn-1".to_string(),
                session_id: "session-a".to_string(),
                mode: TurnTicketMode::Interactive,
                phase: TurnTicketPhase::Streaming,
                stream_url: "http://localhost/stream".to_string(),
                prompt_preview: "hello".to_string(),
                workspace_card_id: None,
                started_at: Utc::now(),
                updated_at: Utc::now(),
            },
        )
        .await
        .expect("register");

        note_stream_event(&registry, "turn-1", "worker_ack", "worker_ack", false).await;
        clear_turn_after_run(&registry, "turn-1").await;

        let active = get_active_interactive_turn(&registry, "session-a").await;
        assert!(active.active);
        let turn = active.turn.expect("turn");
        assert_eq!(turn.phase, "worker_handoff");
        assert!(turn.composer_handoff);
    }
}
