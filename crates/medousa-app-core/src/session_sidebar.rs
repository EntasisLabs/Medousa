//! Text shared by session navigators. Old catalogs may omit any of this context.
use medousa_types::{
    AgentModeId, SessionSidebar, SessionSidebarActivity as Activity, work_unit::WorkUnitState,
};

pub fn context(facts: &SessionSidebar) -> Option<String> {
    let agent = facts.runtime.as_deref().map(|runtime| match runtime {
        "medousa" => match facts.mode {
            Some(AgentModeId::Assistant) => "Medousa Assistant",
            Some(AgentModeId::Coder) => "Medousa Coder",
            Some(AgentModeId::Teacher) => "Medousa Teacher",
            Some(AgentModeId::Instant) => "Medousa Instant",
            Some(AgentModeId::General) | None => "Medousa",
        },
        "codex" => "Codex",
        "claude" | "claude-code" => "Claude",
        "hermes" => "Hermes",
        "muse_code" | "musecode" => "MuseCode",
        "cursor" => "Cursor",
        "hades" => "Hades",
        "devin" => "Devin",
        "pi" => "Pi",
        other => other,
    });
    let parts: Vec<_> = [
        agent,
        facts.project.as_deref(),
        facts.branch.as_deref().or(facts.worktree.as_deref()),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.trim().is_empty())
    .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Quiet,
    Running,
    Review,
    Attention,
}

pub struct Status {
    pub label: String,
    pub tone: StatusTone,
}

pub fn status(facts: &SessionSidebar, collapsed: bool) -> Option<Status> {
    use StatusTone::*;
    let (label, tone) = if facts.activity == Some(Activity::NeedsDecision) {
        ("Needs you".into(), Attention)
    } else if collapsed && facts.decision_children > 0 {
        let count = facts.decision_children;
        (
            if count == 1 {
                "1 needs input".into()
            } else {
                format!("{count} need input")
            },
            Attention,
        )
    } else if collapsed
        && matches!(facts.activity, None | Some(Activity::Waiting))
        && facts.running_children > 0
    {
        (format!("{} running", facts.running_children), Running)
    } else if collapsed
        && matches!(facts.activity, None | Some(Activity::Waiting))
        && facts.review_children > 0
    {
        (format!("{} in review", facts.review_children), Review)
    } else {
        let (label, tone) = match (facts.activity, facts.work_state) {
            (Some(Activity::Running), _) => ("Running", Running),
            (Some(Activity::Waiting), _) => ("Waiting", Quiet),
            (Some(Activity::Blocked), _) => ("Blocked", Attention),
            (Some(Activity::NeedsDecision), _) => ("Needs you", Attention),
            (Some(Activity::AwaitingReview), _) => ("In review", Review),
            (Some(Activity::ChangesRequested), _) => ("Changes requested", Attention),
            (None, Some(WorkUnitState::NeedsAttention)) => ("Needs attention", Attention),
            (None, Some(WorkUnitState::Waiting)) => ("Waiting", Quiet),
            (None, Some(WorkUnitState::Paused)) => ("Paused", Quiet),
            _ => return None,
        };
        (label.into(), tone)
    };
    Some(Status { label, tone })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_responsibility_and_live_execution_are_distinct() {
        let mut f = SessionSidebar {
            runtime: Some("codex".into()),
            mode: Some(AgentModeId::Coder),
            work_state: Some(WorkUnitState::Active),
            running_children: 2,
            ..Default::default()
        };
        assert_eq!(context(&f).as_deref(), Some("Codex"));
        assert!(status(&f, false).is_none());
        assert_eq!(
            status(&f, true).as_ref().map(|s| s.label.as_str()),
            Some("2 running")
        );
        f.activity = Some(Activity::NeedsDecision);
        assert_eq!(
            status(&f, true).as_ref().map(|s| s.label.as_str()),
            Some("Needs you")
        );
    }
}
