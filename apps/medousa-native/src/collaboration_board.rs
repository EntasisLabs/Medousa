//! The conversation owns the tree. A row's identity survives status updates and selection.
use super::*;
use medousa_types::{coordination::*, work_handoff::PeerHandoffState};
use rndr_ui::Token;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Phase {
    Decision,
    Blocked,
    Running,
    Review,
    Waiting,
    Feedback,
    Unknown,
    Finished,
}

pub(super) fn peer_phase(row: &PeerProposalReviewRecord) -> (Phase, &'static str) {
    use PeerHandoffState as H;
    match row.handoff.as_ref().map(|handoff| handoff.state) {
        Some(H::Accepted) => return (Phase::Finished, "Result accepted"),
        Some(H::AwaitingSenderReview) => return (Phase::Review, "With Medousa for review"),
        // This verdict closes the reviewed attempt. A follow-up has its own execution status.
        Some(H::ChangesRequested) => return (Phase::Feedback, "Changes requested"),
        Some(H::Failed) => return (Phase::Finished, "Handoff failed"),
        _ => {}
    }
    if let Some(r) = &row.receipt {
        return (
            Phase::Finished,
            match r.outcome {
                PeerAssignmentOutcome::Completed => "Result returned",
                PeerAssignmentOutcome::Failed => "Execution failed",
                PeerAssignmentOutcome::Cancelled => "Cancelled",
                PeerAssignmentOutcome::Interrupted => "Interrupted",
            },
        );
    }
    match row.progress.as_ref().map(|p| p.state) {
        Some(PeerExecutionState::Running) => (Phase::Running, "Running"),
        Some(PeerExecutionState::Blocked) => (Phase::Blocked, "Blocked"),
        Some(PeerExecutionState::AwaitingReceipt) => (Phase::Waiting, "Awaiting result"),
        Some(PeerExecutionState::Unobserved) => (Phase::Unknown, "Status unavailable"),
        _ => (Phase::Waiting, "Assignment accepted"),
    }
}

#[derive(Clone, PartialEq)]
struct Branch {
    id: String,
    group: Option<String>,
    title: String,
    phase: Phase,
    status: String,
    activity: Option<String>,
    peer: Option<PeerDetail>,
    worker: bool,
}

#[derive(Clone, PartialEq)]
struct PeerDetail {
    task: String,
    created: chrono::DateTime<chrono::Utc>,
}
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Topic {
    section: Phase,
    parent: Option<String>,
    title: String,
}
impl Component for Topic {}

pub(super) fn toggle_topic(w: &mut World, entity: Entity) {
    let Some(topic) = w.get::<Topic>(entity).cloned() else {
        return;
    };
    let cache = &mut w.resource_mut::<Model>().unwrap().collaboration.board;
    if !cache.expanded.remove(&topic) {
        cache.expanded.insert(topic);
    }
    cache.painted = None;
}

#[derive(PartialEq)]
struct Presentation {
    open: bool,
    history_open: bool,
    feedback_open: bool,
    show_dismissed: bool,
    selected: Option<String>,
    dismissed: HashSet<String>,
}

#[derive(Default)]
pub(super) struct Cache {
    expanded: HashSet<Topic>,
    revision: Option<medousa_app_core::ChatRevision>,
    decisions: Vec<(String, String)>,
    branches: Vec<Branch>,
    painted: Option<Presentation>,
    summary: String,
    group_titles: HashMap<String, String>,
}
impl Cache {
    pub(super) fn invalidate(&mut self) {
        self.revision = None;
    }
}

fn collect(
    world: &World,
    snapshot: &ChatSnapshot,
    state: &State,
    decisions: &[(String, String)],
) -> Vec<Branch> {
    let mut branches = Vec::new();
    for (id, title) in decisions {
        branches.push(Branch {
            id: id.clone(),
            group: None,
            title: title.clone(),
            phase: Phase::Decision,
            status: "Needs you".into(),
            activity: None,
            peer: None,
            worker: false,
        });
    }
    for row in &state.rows {
        let (phase, status) = match row.card.column {
            WorkBoardColumn::InFlight => (Phase::Running, "Running"),
            WorkBoardColumn::Blocked => (Phase::Blocked, "Blocked"),
            WorkBoardColumn::WrappingUp => (Phase::Review, "With Medousa for summary"),
            WorkBoardColumn::Done if finished_history(row) => (Phase::Finished, "Result recorded"),
            WorkBoardColumn::Backlog => (Phase::Waiting, "Queued"),
            _ => (Phase::Unknown, "Status unavailable"),
        };
        let reviewing = phase == Phase::Review
            && snapshot
                .workers
                .iter()
                .find(|link| link.work_id == work_id(row))
                .and_then(|link| link.synthesis_item_id.as_ref())
                .is_some_and(|id| {
                    snapshot
                        .items
                        .iter()
                        .any(|item| &item.id == id && item.streaming == Some(true))
                });
        let status = if reviewing {
            "Medousa reviewing"
        } else {
            status
        };
        branches.push(Branch {
            id: work_id(row).into(),
            group: anchor(snapshot, row).map(str::to_owned),
            title: title(row).into(),
            phase,
            status: status.into(),
            activity: if phase == Phase::Running {
                row.live_status_line.clone()
            } else {
                None
            },
            peer: None,
            worker: true,
        });
    }
    let sessions = &world.resource::<Model>().unwrap().sessions;
    for row in &state.peers.rows {
        let (phase, status) = peer_phase(row);
        let name = row
            .binding
            .as_ref()
            .or_else(|| row.receipt.as_ref().map(|r| &r.binding))
            .and_then(|b| {
                let raw = b.execution_session.session_id.as_str();
                let handle = crate::routing::qualify(&snapshot.authority_id, raw);
                sessions.iter().find(|(id, _)| id == &handle || id == raw)
            })
            .map(|(_, s)| s.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| peers::name(row));
        let live_activity = row
            .progress
            .as_ref()
            .filter(|_| matches!(phase, Phase::Running | Phase::Blocked))
            .and_then(|p| {
                p.current_activity
                    .clone()
                    .or_else(|| p.last_activity.as_ref().map(|s| format!("Last · {s}")))
            });
        let evidence = match phase {
            Phase::Review => row.receipt.as_ref().map(|r| r.result.as_str()),
            Phase::Finished | Phase::Feedback => row
                .handoff
                .as_ref()
                .and_then(|h| h.review.as_ref())
                .map(|r| r.reason.as_str()),
            _ => None,
        };
        let observation = row
            .progress
            .as_ref()
            .filter(|_| phase == Phase::Unknown)
            .map(|p| {
                format!(
                    "Last checked {}",
                    p.observed_at
                        .with_timezone(&chrono::Local)
                        .format("%b %-d · %-I:%M %p")
                )
            });
        let activity = observation.or(live_activity).or_else(|| {
            evidence
                .and_then(|s| s.lines().map(str::trim).find(|s| !s.is_empty()))
                .map(|s| s.chars().take(160).collect())
        });
        let task = row
            .proposal
            .request
            .instructions
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && *line != name)
            .unwrap_or(&name)
            .chars()
            .take(160)
            .collect();
        branches.push(Branch {
            id: peers::key(row),
            group: peers::anchor(snapshot, row).map(str::to_owned),
            title: name,
            phase,
            status: status.into(),
            activity,
            peer: Some(PeerDetail {
                task,
                created: row.proposal.request.context.created_at,
            }),
            worker: false,
        });
    }
    branches
}

#[derive(Clone, Copy)]
struct TopicFace {
    count: Entity,
    arrow: Entity,
}
impl Component for TopicFace {}
#[derive(Clone, Copy)]
struct SectionFace {
    count: Entity,
    arrow: Option<Entity>,
}
impl Component for SectionFace {}
struct RowGroup;
impl Component for RowGroup {}
struct Separator(Entity);
impl Component for Separator {}

fn caption(
    w: &mut World,
    parent: Entity,
    value: &str,
    typography: Typography,
    foreground: Token,
) -> Entity {
    let e = label(w, parent, value);
    w.insert(e, LabelBox::CONTENT);
    w.insert(
        e,
        UiStyle {
            typography: Some(typography),
            foreground: Some(foreground.into()),
            ..Default::default()
        },
    );
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    e
}

fn phase_ink(phase: Phase) -> Token {
    match phase {
        Phase::Review => Token::HuePurple,
        Phase::Running => Token::Accent,
        Phase::Decision | Phase::Blocked | Phase::Feedback => Token::HueOrange,
        _ => Token::Secondary,
    }
}

fn inset_row(w: &mut World, root: Entity, left: f32, right: f32) -> Entity {
    let row = container(
        w,
        Some(root),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 9.,
            ..Layout::row()
        },
    );
    w.insert(
        row,
        Absolute {
            left: Some(left),
            right: Some(right),
            top: Some(0.),
            bottom: Some(0.),
        },
    );
    w.insert(
        row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    w.insert(row, IgnorePointer);
    row
}

fn chevron(w: &mut World, e: Entity, expanded: bool) {
    let icon = if expanded {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    set_label(w, e, icon.scalar().to_string());
}

fn section_heading(
    w: &mut World,
    parent: Entity,
    existing: Option<Entity>,
    phase: Phase,
    title: &str,
    count: usize,
    fold: Option<(u64, bool)>,
) -> Entity {
    let root = if let Some((cmd, _)) = fold {
        let mut props = ButtonProps::new(title, HostIntent::Command(cmd));
        props.variant = controls::ButtonVariant::Quiet;
        props.name = Some(format!("{title}, {count}"));
        let h = controls::Button::mount(w, parent, UiId(cmd), props).unwrap();
        w.insert(h.label, Hidden);
        h.root
    } else {
        existing.unwrap_or_else(|| container(w, Some(parent), Layout::row()))
    };
    let subdued = fold.is_some();
    let face = if let Some(face) = w.get::<SectionFace>(root) {
        *face
    } else {
        *w.get_mut::<Layout>(root).unwrap() = Layout {
            width: Size::Fill,
            height: Size::Px(if subdued { 40. } else { 36. }),
            ..Layout::row()
        };
        // Keep the count column aligned across static and expandable sections.
        let row = inset_row(w, root, 4., if subdued { 5. } else { 28. });
        let icon = match phase {
            Phase::Review => Icon::GitBranch,
            Phase::Running => Icon::Play,
            Phase::Waiting => Icon::Clock,
            Phase::Decision | Phase::Blocked => Icon::CircleAlert,
            Phase::Unknown => Icon::Eye,
            Phase::Feedback => Icon::Undo2,
            Phase::Finished => Icon::Layers,
        };
        let tile = container(
            w,
            Some(row),
            Layout {
                width: Size::Px(26.),
                height: Size::Px(26.),
                ..Layout::row()
            },
        );
        visual::plane(w, tile, visual::raised());
        w.insert(tile, Radius(8.));
        w.insert(tile, Align::center());
        let glyph = caption(
            w,
            tile,
            &icon.scalar().to_string(),
            Typography::Label,
            phase_ink(phase),
        );
        w.get_mut::<Layout>(glyph).unwrap().width = Size::Hug;
        caption(
            w,
            row,
            title,
            if subdued {
                Typography::Label
            } else {
                Typography::Emphasis
            },
            if subdued {
                Token::Secondary
            } else {
                Token::Text
            },
        );
        let badge = container(
            w,
            Some(row),
            Layout {
                width: Size::Hug,
                height: Size::Px(21.),
                ..Layout::row()
            },
        );
        w.insert(
            badge,
            Padding {
                left: 7.,
                right: 7.,
                ..Default::default()
            },
        );
        visual::plane(w, badge, visual::raised());
        w.insert(badge, Radius(10.5));
        w.insert(badge, Align::center());
        let count = caption(w, badge, "", Typography::Caption, Token::Secondary);
        w.get_mut::<Layout>(count).unwrap().width = Size::Hug;
        let arrow = if subdued {
            let e = caption(w, row, "", Typography::Secondary, Token::Secondary);
            w.get_mut::<Layout>(e).unwrap().width = Size::Px(14.);
            Some(e)
        } else {
            None
        };
        let face = SectionFace { count, arrow };
        w.insert(root, face);
        face
    };
    if let (Some(e), Some((_, expanded))) = (face.arrow, fold) {
        chevron(w, e, expanded);
    }
    set_label(w, face.count, count.to_string());
    root
}

fn list_separator(w: &mut World, root: Entity, show: bool) {
    let line = if let Some(sep) = w.get::<Separator>(root) {
        sep.0
    } else {
        let e = visual::rule(w, root);
        w.insert(
            e,
            Absolute {
                left: Some(24.),
                right: Some(8.),
                top: Some(0.),
                ..Default::default()
            },
        );
        w.insert(e, IgnorePointer);
        w.insert(root, Separator(e));
        e
    };
    visible(w, line, show);
}
struct BoardKey(String);
impl Component for BoardKey {}
#[derive(Clone, Copy)]
struct Face {
    title: Entity,
    status: Entity,
    activity: Entity,
    dot: Entity,
    phase: Phase,
}
impl Component for Face {}

fn branch_row(
    w: &mut World,
    host: Entity,
    existing: Option<Entity>,
    b: &Branch,
    selected: bool,
    nested: bool,
    subtitle: &str,
) -> Entity {
    let name = if b.title.trim().is_empty() {
        "Assignment"
    } else {
        &b.title
    };
    let (root, mut face) = if let Some(root) = existing {
        (root, *w.get::<Face>(root).unwrap())
    } else {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        b.id.hash(&mut hash);
        let mut props = ButtonProps::new(name, HostIntent::Command(OPEN));
        props.variant = controls::ButtonVariant::Quiet;
        let h = controls::Button::mount(w, host, UiId(hash.finish()), props).unwrap();
        w.insert(h.label, Hidden);
        let body = container(
            w,
            Some(h.root),
            Layout {
                width: Size::Fill,
                height: Size::Hug,
                gap: 3.,
                ..Layout::column()
            },
        );
        w.insert(
            body,
            Absolute {
                left: Some(if nested { 36. } else { 24. }),
                right: Some(8.),
                top: Some(9.),
                ..Default::default()
            },
        );
        w.insert(body, IgnorePointer);
        let title = label(w, body, "");
        let status = label(w, body, "");
        let activity = label(w, body, "");
        w.insert(
            title,
            UiStyle {
                typography: Some(Typography::Emphasis),
                ..Default::default()
            },
        );
        for text in [title, status, activity] {
            w.insert(text, LabelBox::CONTENT);
            w.get_mut::<Layout>(text).unwrap().height = Size::Px(18.);
            w.get_mut::<Label>(text).unwrap().overflow = TextOverflow::Ellipsis;
        }
        let dot = container(
            w,
            Some(h.root),
            Layout {
                width: Size::Px(6.),
                height: Size::Px(6.),
                ..Layout::row()
            },
        );
        w.insert(
            dot,
            Absolute {
                left: Some(11.),
                top: Some(16.),
                ..Default::default()
            },
        );
        w.insert(dot, IgnorePointer);
        w.insert(dot, Radius(3.));
        w.insert(h.root, Target(b.id.clone()));
        (
            h.root,
            Face {
                title,
                status,
                activity,
                dot,
                phase: b.phase,
            },
        )
    };
    let has_activity = b
        .activity
        .as_ref()
        .is_some_and(|s| !s.is_empty() && s != subtitle);
    *w.get_mut::<Layout>(root).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(if has_activity { 76. } else { 55. }),
        ..Layout::column()
    };
    let display = if nested {
        b.peer.as_ref().map_or(name, |p| p.task.as_str())
    } else {
        name
    };
    // A refresh can move an existing row into or out of a topic disclosure.
    let body = w.get::<Parent>(face.title).unwrap().entity;
    w.get_mut::<Absolute>(body).unwrap().left = Some(if nested { 36. } else { 24. });
    set_label(w, face.title, display.to_owned());
    set_label(w, face.status, subtitle.to_owned());
    set_label(w, face.activity, b.activity.clone().unwrap_or_default());
    visible(w, face.activity, has_activity);
    w.insert(
        root,
        Semantics {
            name: Some(format!("{} · {} · {subtitle}", b.title, display)),
            description: b.activity.clone().unwrap_or_default(),
            ..Default::default()
        },
    );
    visual::plane(
        w,
        root,
        if selected {
            Token::Selected
        } else {
            visual::raised()
        },
    );
    w.insert(root, Radius(8.));
    visual::plane(w, face.dot, phase_ink(b.phase));
    let offset = if b.phase == Phase::Review { -5. } else { 0. };
    if existing.is_some() && face.phase != b.phase {
        visual::ease(w, face.dot, rndr_core::motion::Prop::X, offset);
    } else if existing.is_none() && offset != 0. {
        rndr_core::motion::set(w, face.dot, rndr_core::motion::Prop::X, offset);
    }
    face.phase = b.phase;
    w.insert(root, face);
    root
}

fn group_title(snapshot: &ChatSnapshot, id: &str) -> String {
    let Some(i) = snapshot.items.iter().position(|item| item.id == id) else {
        return "This conversation".into();
    };
    let item = &snapshot.items[i];
    let user = snapshot.items[..=i].iter().rev().find(|x| {
        x.role == ChatItemRole::User && (x.turn_id.is_none() || x.turn_id == item.turn_id)
    });
    user.map(|x| x.content.lines().next().unwrap_or("").trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(100).collect())
        .unwrap_or_else(|| "Medousa assignment".into())
}

fn summarize(rows: &[Branch]) -> String {
    let count = |phase| rows.iter().filter(|b| b.phase == phase).count();
    let history = count(Phase::Finished) + count(Phase::Feedback);
    let summary = [
        (Phase::Decision, "need you"),
        (Phase::Blocked, "blocked"),
        (Phase::Running, "running"),
        (Phase::Review, "with Medousa"),
        (Phase::Waiting, "waiting"),
        (Phase::Unknown, "status unknown"),
    ]
    .into_iter()
    .filter_map(|(p, label)| {
        let n = count(p);
        (n > 0).then(|| {
            format!(
                "{n} {}",
                if p == Phase::Decision && n == 1 {
                    "needs you"
                } else {
                    label
                }
            )
        })
    })
    .collect::<Vec<_>>();
    if summary.is_empty() {
        format!("Collaborations · {history} past")
    } else {
        summary.join(" · ")
    }
}

// Group matching peer titles for display, leaving every recorded exchange independently addressable.
fn group_assignments<'a>(rows: impl Iterator<Item = &'a Branch>) -> Vec<Vec<&'a Branch>> {
    let mut groups = Vec::<Vec<&Branch>>::new();
    let mut by_title = HashMap::new();
    for row in rows {
        if row.peer.is_some() {
            let index = *by_title
                .entry((&row.group, &row.title))
                .or_insert(groups.len());
            if let Some(group) = groups.get_mut(index) {
                group.push(row);
                continue;
            }
        }
        groups.push(vec![row]);
    }
    groups
}

fn topic_control(
    world: &mut World,
    host: Entity,
    topic: Topic,
    expanded: bool,
    count: usize,
) -> Entity {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    topic.hash(&mut hash);
    let mut props = ButtonProps::new(&topic.title, HostIntent::Command(TOGGLE_TOPIC));
    props.name = Some(format!("{} · {} assignments", topic.title, count));
    props.variant = controls::ButtonVariant::Quiet;
    let h = controls::Button::mount(world, host, UiId(hash.finish()), props).unwrap();
    world.insert(h.label, Hidden);
    let face = if let Some(face) = world.get::<TopicFace>(h.root) {
        *face
    } else {
        *world.get_mut::<Layout>(h.root).unwrap() = Layout {
            width: Size::Fill,
            height: Size::Px(55.),
            ..Layout::row()
        };
        let row = inset_row(world, h.root, 5., 10.);
        let stack = caption(
            world,
            row,
            &Icon::Layers.scalar().to_string(),
            Typography::Caption,
            phase_ink(topic.section),
        );
        world.get_mut::<Layout>(stack).unwrap().width = Size::Px(10.);
        let text = container(
            world,
            Some(row),
            Layout {
                width: Size::Fill,
                height: Size::Hug,
                gap: 3.,
                ..Layout::column()
            },
        );
        caption(world, text, &topic.title, Typography::Emphasis, Token::Text);
        let count = caption(world, text, "", Typography::Secondary, Token::Secondary);
        let arrow = caption(world, row, "", Typography::Secondary, Token::Secondary);
        world.get_mut::<Layout>(arrow).unwrap().width = Size::Px(14.);
        visual::plane(world, h.root, visual::raised());
        world.insert(h.root, Radius(8.));
        let face = TopicFace { count, arrow };
        world.insert(h.root, face);
        face
    };
    set_label(world, face.count, format!("{count} assignments"));
    chevron(world, face.arrow, expanded);
    world.insert(
        h.root,
        SelectionAccess {
            role: AccessRole::Button,
            expanded: Some(expanded),
            checked: None,
            multiselect: false,
            controls: None,
            labelled_by: None,
            active_descendant: None,
        },
    );
    world.insert(h.root, topic);
    h.root
}

pub(super) fn sync(
    world: &mut World,
    ui: Ui,
    snapshot: &ChatSnapshot,
    state: &mut State,
    dismissed: &HashSet<String>,
    show: bool,
) -> String {
    let decisions = crate::approvals::pending_threads(world, ui.approvals);
    if state.board.revision != Some(snapshot.revision) || state.board.decisions != decisions {
        let branches = collect(world, snapshot, state, &decisions);
        let titles = branches
            .iter()
            .filter_map(|b| b.group.as_ref())
            .map(|id| (id.clone(), group_title(snapshot, id)))
            .collect();
        if state.board.branches != branches || state.board.group_titles != titles {
            state.board.painted = None;
            state.board.summary = summarize(&branches);
        }
        state.board.branches = branches;
        state.board.group_titles = titles;
        state.board.revision = Some(snapshot.revision);
        state.board.decisions = decisions;
    }
    let rows = &state.board.branches;
    let stale = state.error.is_some() || state.peers.error.is_some();
    visible(world, ui.exchange.summary, !rows.is_empty() || stale);
    let text = match (stale, rows.is_empty()) {
        (true, true) => "Collaborations unavailable".into(),
        (false, true) => "Collaborations".into(),
        (true, false) => format!("Last known · {}", state.board.summary),
        _ => state.board.summary.clone(),
    };
    let settings = Presentation {
        open: state.board_open,
        history_open: state.history_open,
        feedback_open: state.feedback_open,
        show_dismissed: show,
        selected: state.selected.clone(),
        dismissed: dismissed.clone(),
    };
    if state.board.painted.as_ref() == Some(&settings) {
        return text;
    }
    state.board.painted = Some(settings);
    if !state.board_open {
        return text;
    }
    let host = ui.exchange.branches;
    // Rows retain their identity when a handoff moves them between sections.
    let mut mounted = children_of(world, host);
    for group in mounted.clone() {
        if world.has::<RowGroup>(group) {
            mounted.extend(children_of(world, group));
        }
    }
    let mut old: HashMap<_, _> = mounted
        .into_iter()
        .filter_map(|e| world.get::<BoardKey>(e).map(|k| (k.0.clone(), e)))
        .collect();
    let mut order = Vec::new();
    fn keep(w: &mut World, order: &mut Vec<Entity>, key: String, e: Entity) {
        w.insert(e, BoardKey(key));
        visible(w, e, true);
        order.push(e);
    }
    for (phase, heading) in [
        (Phase::Decision, "Needs you"),
        (Phase::Running, "Running"),
        (Phase::Blocked, "Blocked"),
        (Phase::Review, "With Medousa"),
        (Phase::Waiting, "Waiting"),
        (Phase::Unknown, "Status unavailable"),
        (Phase::Feedback, "Changes requested"),
        (Phase::Finished, "Past exchanges"),
    ] {
        let section: Vec<_> = rows.iter().filter(|b| b.phase == phase).collect();
        if section.is_empty() {
            continue;
        }
        let finished = phase == Phase::Finished;
        let folded = match phase {
            Phase::Finished => Some((HISTORY, state.history_open)),
            Phase::Feedback => Some((FEEDBACK, state.feedback_open)),
            _ => None,
        };
        let key = if finished {
            "history".into()
        } else {
            format!("section:{phase:?}")
        };
        let existing = old.remove(&key);
        let header = section_heading(world, host, existing, phase, heading, section.len(), folded);
        keep(world, &mut order, key, header);
        if folded.is_some_and(|(_, expanded)| !expanded) {
            continue;
        }
        let key = format!("rows:{phase:?}");
        let group = old.remove(&key).unwrap_or_else(|| {
            let e = container(
                world,
                Some(host),
                Layout {
                    width: Size::Fill,
                    height: Size::Hug,
                    padding: 4.,
                    ..Layout::column()
                },
            );
            visual::surface_filled(world, e, visual::Surface::Card, visual::raised());
            world.insert(e, RowGroup);
            e
        });
        keep(world, &mut order, key, group);
        let mut members = Vec::new();
        if finished && !dismissed.is_empty() {
            let e = history_control(
                world,
                group,
                HISTORY_VISIBILITY,
                "",
                if show {
                    "Hide dismissed work"
                } else {
                    "Show dismissed work"
                },
                snapshot,
            );
            old.remove("dismissed");
            keep(world, &mut members, "dismissed".into(), e);
        }
        let shown = section
            .into_iter()
            .filter(|b| show || !dismissed.contains(&b.id));
        for mut bucket in group_assignments(shown) {
            let nested = bucket.len() > 1;
            if nested {
                let first = bucket[0];
                let topic = Topic {
                    section: phase,
                    parent: first.group.clone(),
                    title: first.title.clone(),
                };
                let key = format!("topic:{topic:?}");
                let expanded = state.board.expanded.contains(&topic);
                old.remove(&key);
                let control = topic_control(world, group, topic, expanded, bucket.len());
                list_separator(world, control, !members.is_empty());
                keep(world, &mut members, key, control);
                if !expanded {
                    continue;
                }
                bucket.sort_by_key(|b| std::cmp::Reverse(b.peer.as_ref().map(|p| p.created)));
            }
            for b in bucket {
                let parent = b
                    .group
                    .as_ref()
                    .and_then(|id| state.board.group_titles.get(id));
                let subtitle = if nested {
                    let at = b
                        .peer
                        .as_ref()
                        .unwrap()
                        .created
                        .with_timezone(&chrono::Local)
                        .format("%b %-d · %-I:%M %p");
                    format!("{} · {at}", b.status)
                } else if let Some(parent) = parent {
                    format!("{} · {parent}", b.status)
                } else if b.phase != Phase::Finished
                    && let Some(detail) = &b.peer
                {
                    b.activity
                        .clone()
                        .or_else(|| (detail.task != b.title).then(|| detail.task.clone()))
                        .unwrap_or_else(|| b.status.clone())
                } else {
                    b.status.clone()
                };
                let key = format!("work:{}", b.id);
                let e = branch_row(
                    world,
                    group,
                    old.remove(&key),
                    b,
                    state.selected.as_ref() == Some(&b.id),
                    nested,
                    &subtitle,
                );
                set_parent(world, e, group);
                list_separator(world, e, !members.is_empty());
                keep(world, &mut members, key, e);
                if finished && b.worker {
                    let hidden = dismissed.contains(&b.id);
                    let key = format!("history:{}:{hidden}", b.id);
                    let e = history_control(
                        world,
                        group,
                        if hidden {
                            HISTORY_RESTORE
                        } else {
                            HISTORY_DISMISS
                        },
                        &b.id,
                        if hidden {
                            "Restore finished work"
                        } else {
                            "Dismiss finished work"
                        },
                        snapshot,
                    );
                    old.remove(&key);
                    keep(world, &mut members, key, e);
                }
            }
        }
        if let Some(children) = world.get_mut::<Children>(group) {
            children.list = members;
        }
    }
    for e in old.into_values() {
        despawn(world, e);
    }
    world.get_mut::<Children>(host).unwrap().list = order;
    text
}
