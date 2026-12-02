//! Read-only sidebar projection. Scope the page before joining any operator records.
use super::state::AppState;
use crate::request_principal::{Capability, RequestPrincipal};
use axum::{
    Json,
    extract::{Extension, Query, State},
    http::StatusCode,
};
use medousa_forge::{
    execution::{ExecutionClass, MAX_STORE_PAYLOAD_BYTES},
    model::{WorkId, WorkTarget},
};
use medousa_types::{
    SessionHistoryListRequest, SessionHistoryListResponse, SessionSidebar,
    SessionSidebarActivity as Activity, turn_ticket::TurnTicketPhase,
    work_handoff::PeerHandoffState, work_unit::UserDomainRef,
};
use std::collections::{HashMap, HashSet};

fn owner(principal: &RequestPrincipal) -> Option<String> {
    principal
        .capabilities()
        .contains(Capability::AdminExecute)
        .then(|| super::coordination::actor(principal).ok())
        .flatten()
}

fn phase(value: TurnTicketPhase) -> Option<Activity> {
    match value {
        TurnTicketPhase::Accepted | TurnTicketPhase::Streaming => Some(Activity::Running),
        TurnTicketPhase::WorkerHandoff | TurnTicketPhase::WorkshopHandoff => {
            Some(Activity::Waiting)
        }
        TurnTicketPhase::BudgetBlocked => Some(Activity::Blocked),
        _ => None,
    }
}

pub(crate) async fn list(
    State(state): State<AppState>,
    Extension(principal): Extension<RequestPrincipal>,
    Query(request): Query<SessionHistoryListRequest>,
) -> Result<Json<SessionHistoryListResponse>, (StatusCode, String)> {
    if request.include_sidebar != Some(true) {
        return crate::daemon_handlers::list_session_history(Extension(principal), Query(request))
            .await;
    }
    let Some(owner) = owner(&principal) else {
        return crate::daemon_handlers::list_session_history(Extension(principal), Query(request))
            .await;
    };
    let authority = crate::workshop_authority::current()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
        .clone();
    let domain = UserDomainRef {
        authority_id: authority.clone(),
        user_id: owner.clone(),
    };
    let execution = state.forge_execution.clone();
    let tickets = crate::turn_ticket::sidebar_phases(&state.turn_tickets).await;
    let adapters = super::agents::sidebar_sessions().await;
    let mut page = execution
        .run(
            ExecutionClass::StoreIo,
            MAX_STORE_PAYLOAD_BYTES,
            move || {
                Ok(read_page(
                    &state, &request, &owner, &authority, &tickets, &adapters,
                ))
            },
        )
        .await
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Session catalog temporarily unavailable".into(),
            )
        })?;
    if let Some(host) = super::work_units::local_work_unit_host()
        && !page.sessions.is_empty()
        && let Ok(states) = host
            .sidebar_states(
                domain,
                page.sessions.iter().map(|r| r.session_id.clone()).collect(),
            )
            .await
    {
        for row in &mut page.sessions {
            if let Some(f) = &mut row.sidebar {
                f.work_state = states.get(&row.session_id).copied();
            }
        }
    }
    Ok(Json(page))
}

fn read_page(
    state: &AppState,
    request: &SessionHistoryListRequest,
    owner: &str,
    authority: &medousa_types::AuthorityId,
    tickets: &[(String, TurnTicketPhase)],
    adapters: &HashMap<String, super::agents::SidebarAgent>,
) -> SessionHistoryListResponse {
    let mut page = crate::daemon_handlers::history_page(request, Some(owner));
    let scoped = crate::shared_mode::is_shared_mode()
        || owner != crate::user_profiles::resolve_workshop_identity_user_id();
    let ids: Vec<_> = page
        .sessions
        .iter()
        .filter(|row| {
            !scoped || crate::session_catalog::session_visible_to_profile(&row.session_id, owner)
        })
        .map(|row| row.session_id.clone())
        .collect();
    if ids.is_empty() {
        return page;
    }
    let modes = crate::agent_mode_state::sidebar_bindings(&ids);
    let ids: HashSet<_> = ids.into_iter().collect();
    let local = super::coordination::local_coordination_host();
    let mut facts: HashMap<String, SessionSidebar> = HashMap::new();
    let mut projects = HashMap::new();
    let mut project = |id: &str, session: &str, agent: Option<&str>, row: &mut SessionSidebar| {
        let item = projects.entry(id.to_owned()).or_insert_with(|| {
            let key = WorkId::parse_storage(id).ok()?;
            state
                .forge
                .inspect(&key)
                .ok()
                .filter(|item| item.owner == owner && item.id == key)
        });
        let Some(item) = item else { return };
        apply_environment(item, session, agent, row);
    };
    for row in &page.sessions {
        let id = &row.session_id;
        if !ids.contains(id) {
            continue;
        }
        let f = facts.entry(id.clone()).or_default();
        if let Some(binding) = modes.get(id) {
            f.runtime = binding
                .observed
                .as_ref()
                .map(|o| o.runtime.clone())
                .or_else(|| binding.mode.map(|_| "medousa".into()));
            if f.runtime.as_deref() == Some("medousa") {
                f.mode = binding
                    .observed
                    .as_ref()
                    .and_then(|o| o.mode)
                    .or(binding.mode);
            }
            if let Some(work) = &binding.work
                && binding.bound_runtime_id.as_ref().is_none_or(|r| {
                    local
                        .as_ref()
                        .is_some_and(|host| host.local_runtime_id == *r)
                })
            {
                project(work, id, None, f);
            } else if let Some(work) = binding.observed.as_ref().and_then(|o| o.work_id.as_ref()) {
                project(work, id, None, f);
            }
        }
        if let Some(agent) = adapters.get(id) {
            f.runtime = Some(agent.runtime.clone());
            f.mode = None;
            f.activity = agent.activity;
            if let Some(work) = &agent.work {
                project(work.as_str(), id, Some(&agent.handle), f);
            }
        }
    }
    // Fold durable custody into the same session identities as the live registries.
    let assignments = local
        .as_ref()
        .and_then(|host| {
            host.store
                .sidebar_bindings(owner, authority, &host.local_runtime_id, &ids)
                .ok()
        })
        .unwrap_or_default();
    let mut groups = HashMap::<String, Vec<_>>::new();
    for assignment in assignments {
        groups
            .entry(assignment.binding.execution_session.session_id.to_string())
            .or_default()
            .push(assignment);
    }
    let mut parents = Vec::new();
    for (child, mut group) in groups {
        let parent = group[0].parent.clone();
        if !group.iter().all(|r| r.parent == parent) {
            continue;
        }
        let f = facts.entry(child.clone()).or_default();
        if let Some(agent) = adapters.get(&child) {
            f.runtime = Some(agent.runtime.clone());
            f.mode = None;
            f.activity = agent.activity;
        }
        f.parent_session_id = Some(parent.clone());
        parents.push((child.clone(), parent));
        // Reused execution chats can have several assignments. Use the owner's
        // transcript sequence, and decline ambiguous same-entry/legacy ties.
        group.sort_by_key(|r| std::cmp::Reverse(r.source_sequence));
        if group.len() > 1 && group[0].source_sequence == group[1].source_sequence {
            continue;
        }
        let row = &group[0];
        let runtime = row.binding.target.runtime.as_str();
        if !adapters.contains_key(&child) && modes.get(&child).is_none_or(|m| m.observed.is_none())
        {
            f.runtime = Some(runtime.into());
            if runtime != "medousa" {
                f.mode = None;
            }
        }
        if f.runtime.as_deref() != Some(runtime) {
            continue;
        }
        if runtime == "medousa" && f.mode.is_none() {
            f.mode = Some(medousa_types::AgentModeId::Coder);
        }
        f.assignment_title = Some(row.title.clone());
        if ids.contains(&child) {
            project(&row.work, &child, Some(&row.binding.agent_session_id), f);
        }
        f.activity = adapters
            .get(&child)
            .filter(|agent| {
                agent.handle == row.binding.agent_session_id && agent.runtime == runtime
            })
            .and_then(|agent| agent.activity)
            .or(f.activity)
            .or(match row.state {
                PeerHandoffState::AwaitingSenderReview => Some(Activity::AwaitingReview),
                PeerHandoffState::ChangesRequested => Some(Activity::ChangesRequested),
                _ => None,
            });
    }
    merge_activity(
        &mut facts,
        tickets,
        crate::turn_budget_request::turn_budget_request_store().pending_sessions(),
        parents,
    );
    for row in &mut page.sessions {
        if ids.contains(&row.session_id) {
            row.sidebar = facts.remove(&row.session_id);
        }
    }
    page
}

fn apply_environment(
    item: &medousa_forge::model::WorkItem,
    session: &str,
    agent: Option<&str>,
    row: &mut SessionSidebar,
) {
    let WorkTarget::Git(target) = &item.target;
    row.project = target
        .repo_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned);
    let attempt = item.attempts.iter().rev().find(|attempt| {
        let d = &attempt.executor.detail;
        (d["chat_session_id"].as_str() == Some(session)
            || d["session_id"].as_str() == Some(session))
            && agent.is_some_and(|id| {
                d["agent_session_id"].as_str() == Some(id) || d["turn_id"].as_str() == Some(id)
            })
    });
    let environment = attempt
        .and_then(|a| a.environment.as_ref())
        .or(item.environment.as_ref());
    row.branch = environment.map(|env| env.branch.clone());
    row.worktree = environment
        .filter(|env| matches!(env.kind, medousa_forge::model::EnvironmentKind::GitWorktree))
        .and_then(|env| env.worktree.file_name())
        .and_then(|s| s.to_str())
        .map(str::to_owned);
}

fn merge_activity(
    facts: &mut HashMap<String, SessionSidebar>,
    tickets: &[(String, TurnTicketPhase)],
    decisions: HashSet<String>,
    parents: Vec<(String, String)>,
) {
    for (session, p) in tickets {
        if let Some(f) = facts.get_mut(session)
            && let Some(live) = phase(*p)
            && !matches!(f.activity, Some(Activity::NeedsDecision))
        {
            f.runtime.get_or_insert_with(|| "medousa".into());
            let rank = |a| match a {
                Activity::Running => 3,
                Activity::Blocked => 2,
                Activity::Waiting => 1,
                _ => 0,
            };
            if f.activity.is_none_or(|a| rank(live) > rank(a)) {
                f.activity = Some(live);
            }
        }
    }
    for session in decisions {
        if let Some(f) = facts.get_mut(&session) {
            f.activity = Some(Activity::NeedsDecision);
        }
    }
    for (child, parent) in parents {
        let f = &facts[&child];
        let activity = f.activity;
        if let Some(p) = facts.get_mut(&parent) {
            match activity {
                Some(Activity::Running) => p.running_children += 1,
                Some(Activity::NeedsDecision) => p.decision_children += 1,
                Some(Activity::AwaitingReview) => p.review_children += 1,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_counts_use_the_final_observation_and_include_off_page_children() {
        let mut facts: HashMap<_, _> = ["parent", "running", "returned", "pending"]
            .into_iter()
            .map(|id| (id.to_owned(), SessionSidebar::default()))
            .collect();
        facts.get_mut("returned").unwrap().activity = Some(Activity::AwaitingReview);
        let tickets = vec![
            ("pending".into(), TurnTicketPhase::Streaming),
            ("running".into(), TurnTicketPhase::Streaming),
            ("running".into(), TurnTicketPhase::WorkerHandoff),
        ];
        let links = ["running", "returned", "pending"]
            .into_iter()
            .map(|id| (id.into(), "parent".into()))
            .collect();
        merge_activity(
            &mut facts,
            &tickets,
            HashSet::from(["pending".into()]),
            links,
        );
        assert_eq!(facts["pending"].activity, Some(Activity::NeedsDecision));
        assert_eq!(facts["parent"].running_children, 1);
        assert_eq!(facts["parent"].review_children, 1);
        assert_eq!(facts["parent"].decision_children, 1);
        assert_eq!(facts["parent"].activity, None);
    }
}
