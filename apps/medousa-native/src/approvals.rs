//! Explicit, session-scoped approvals. UI only queues owned commands; transport
//! executes off-thread through the authenticated SDK. Approval never starts work.
use medousa_app_core::ChatSnapshot;
use medousa_sdk::{
    MedousaClient,
    generated::{expand_path, ops},
};
use medousa_types::coordination::*;
use medousa_types::*;
use rndr_core::*;
use rndr_ui::{
    Surface, Typography, UiId,
    controls::{self, ButtonProps, HostIntent},
    text,
};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

static SERIAL: AtomicU64 = AtomicU64::new(100_000);
fn serial() -> u64 {
    SERIAL.fetch_add(1, Ordering::Relaxed)
}
#[derive(Clone, Debug)]
pub struct ApprovalCommand {
    pub session: String,
    serial: u64,
    operation: Operation,
}
#[derive(Clone, Debug)]
enum Operation {
    Refresh,
    Budget {
        id: String,
        rounds: Option<usize>,
        approve: bool,
    },
    Permission {
        id: String,
        option: Option<String>,
        approve: bool,
    },
    Proposal {
        channel: String,
        id: String,
        verb: ProposalVerb,
    },
}
#[derive(Clone, Copy, Debug)]
enum ProposalVerb {
    Approve,
    Deny,
    Start,
}
impl Operation {
    fn key(&self) -> String {
        match self {
            Self::Refresh => "refresh".into(),
            Self::Budget { id, .. } => format!("budget:{id}"),
            Self::Permission { id, .. } => format!("permission:{id}"),
            Self::Proposal { channel, id, .. } => format!("proposal:{channel}:{id}"),
        }
    }
}
pub fn refresh(session: impl Into<String>) -> ApprovalCommand {
    ApprovalCommand {
        session: session.into(),
        serial: serial(),
        operation: Operation::Refresh,
    }
}
#[derive(Debug)]
pub struct ApprovalUpdate {
    command: ApprovalCommand,
    result: Result<Payload, String>,
}
#[derive(Debug)]
enum Payload {
    Inbox {
        budgets: Result<Vec<TurnBudgetRequestRecord>, String>,
        permissions: Result<Vec<AgentPermissionRequestRecord>, String>,
        proposals: Result<Vec<PeerProposalReviewRecord>, String>,
    },
    Budget(TurnBudgetRequestRecord),
    Permission(AgentPermissionRequestRecord),
    Proposal(PeerProposalActionResponse),
}
#[derive(Default)]
struct Session {
    budgets: Vec<TurnBudgetRequestRecord>,
    permissions: Vec<AgentPermissionRequestRecord>,
    proposals: Vec<PeerProposalReviewRecord>,
    pending: HashSet<String>,
    errors: HashMap<String, String>,
    latest: HashMap<String, u64>,
    /// Decided requests on their way out: hidden while their answer is in
    /// flight, and back with the error if it fails.
    leaving: HashSet<String>,
    /// Requests put away on this device after their answer was refused.
    dismissed: HashSet<String>,
    revision: u64,
}
#[derive(Default)]
struct Approvals {
    sessions: HashMap<String, Session>,
    queue: Vec<ApprovalCommand>,
    actions: HashMap<Entity, ApprovalCommand>,
    /// Dismiss buttons and the request each puts away.
    dismiss: HashMap<Entity, String>,
    visible: Option<String>,
    rendered: u64,
    selected: Option<String>,
}
struct Root;
impl Component for Root {}
struct ThreadHost(Entity);
impl Component for ThreadHost {}
struct OpenRequest(String, String);
pub(crate) fn pending_threads(world: &World, root: Entity) -> Vec<(String, String)> {
    children_of(world, root)
        .into_iter()
        .filter_map(|e| {
            let request = world.get::<OpenRequest>(e)?;
            Some((request.0.clone(), request.1.clone()))
        })
        .collect()
}
impl Component for OpenRequest {}
const OPEN_THREAD: u64 = 0x61707001;
pub(crate) fn thread_host(world: &mut World, root: Entity, detail: Entity) {
    world.insert(root, ThreadHost(detail));
}
struct RequestDetails {
    text: String,
    view: Option<Entity>,
}
impl Component for RequestDetails {}
const DETAILS: u64 = 0x617070726f76616c;
/// One request in Chat: a slim card above the composer, in its measure.
struct InlineCard;
impl Component for InlineCard {}
/// A card whose request was just answered, fading before it goes.
struct Leaving;
impl Component for Leaving {}
const CARD_HEIGHT: f32 = 52.;
/// The composer's corners, less the card's smaller height.
const CARD_RADIUS: f32 = 12.;
const INBOX_PAD: f32 = 4.;

// An inbox is a bounded accessory to the transcript, never a second transcript.
fn size_inbox(world: &mut World, root: Entity) {
    let parent = world
        .get::<Parent>(root)
        .and_then(|p| world.get::<Rect>(p.entity));
    let (available, width) = parent.map_or((800., 800.), |r| (r.h, r.w));
    let children = children_of(world, root);
    let compact = world.has::<ThreadHost>(root);
    let height = if children.is_empty() {
        0.
    } else if compact {
        // Up to two cards show; the rest scroll.
        let column = crate::native_style::column_width(width);
        let mut content = 2. * INBOX_PAD - 6.;
        for &child in &children {
            if world.has::<InlineCard>(child) {
                world.get_mut::<Layout>(child).unwrap().width = Size::Px(column);
                content += CARD_HEIGHT + 6.;
            } else {
                content += 30.;
            }
        }
        let most = (available * 0.24).clamp(CARD_HEIGHT, 2. * CARD_HEIGHT + 6.);
        content.min(most + 2. * INBOX_PAD)
    } else {
        (available * 0.22).clamp(64., 176.)
    };
    world.get_mut::<Layout>(root).unwrap().height = Size::Px(height);
}

/// A pending request: its key, its whole text, its card summary and answers.
type Card = (String, String, Inline, Vec<(String, Operation)>);
/// Card summary for a request: what it asks, and a short line of context.
struct Inline {
    summary: String,
    meta: String,
    icon: Icon,
    tone: Tone,
}
/// How a card's badge reads: waiting on you, ready to go, or in trouble.
#[derive(Clone, Copy)]
enum Tone {
    Ask,
    Ready,
    Problem,
}
impl Tone {
    fn tokens(self) -> (rndr_ui::Token, rndr_ui::Token) {
        use rndr_ui::Token;
        match self {
            Tone::Ask => (Token::Selected, Token::Accent),
            Tone::Ready => (Token::SuccessFill, Token::SuccessText),
            Tone::Problem => (Token::DangerFill, Token::DangerText),
        }
    }
}
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A request as one row, dressed like the composer it sits on: a badge for
/// its kind, what it asks (which opens its thread), and its answers.
fn inline_card(world: &mut World, root: Entity, inline: &Inline, open: OpenRequest) -> Entity {
    use crate::native_style as visual;
    use rndr_ui::controls::{NavigationMeta, NavigationRow};
    let card = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(CARD_HEIGHT),
            padding: 6.,
            gap: 6.,
            ..Layout::row()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
        InlineCard,
        open,
        Semantics {
            name: Some(format!("Approval request: {}", inline.summary)),
            ..Default::default()
        },
    ));
    set_parent(world, card, root);
    // The composer's own material: raised fill and a hairline, no lift.
    visual::plane(world, card, visual::raised());
    world.insert(card, Radius(CARD_RADIUS));
    let line = visual::color(world, visual::stroke());
    world.insert(
        card,
        Border {
            color: line,
            width: 1.,
        },
    );
    world.insert(card, visual::SemanticBorder(visual::stroke()));
    let (fill, ink) = inline.tone.tokens();
    let badge = world.spawn((
        Layout {
            width: Size::Px(32.),
            height: Size::Px(32.),
            ..Layout::row()
        },
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    ));
    set_parent(world, badge, card);
    visual::plane(world, badge, fill);
    world.insert(badge, Radius(CARD_RADIUS - 6.));
    // The icon recipe centres a glyph in its parent, so it gets a face.
    let face = world.spawn((Layout {
        width: Size::Px(visual::ACTION_ICON),
        height: Size::Px(visual::ACTION_ICON),
        ..Layout::row()
    },));
    set_parent(world, face, badge);
    let glyph = text(
        world,
        face,
        &inline.icon.scalar().to_string(),
        Typography::Label,
    )
    .unwrap();
    world.insert(
        glyph,
        rndr_ui::UiStyle {
            typography: Some(Typography::Label),
            foreground: Some(ink.into()),
            ..Default::default()
        },
    );
    let mut props = ButtonProps::new(inline.summary.clone(), HostIntent::Command(OPEN_THREAD));
    props.variant = controls::ButtonVariant::Quiet;
    let meta = NavigationMeta {
        secondary: Some(inline.meta.clone()),
        ..Default::default()
    };
    let row = NavigationRow::mount(world, card, UiId(OPEN_THREAD), props, meta).unwrap();
    world.insert(
        row.root,
        Layout {
            width: Size::Fill,
            height: Size::Px(CARD_HEIGHT - 12.),
            min_width: 0.,
            padding: 0.,
            ..Layout::column()
        },
    );
    world.insert(row.root, Radius(CARD_RADIUS - 6.));
    world.get_mut::<Label>(row.label).unwrap().overflow = TextOverflow::Ellipsis;
    visual::action_hint(world, row.root, "Open the whole request");
    card
}
fn inline_button(
    world: &mut World,
    card: Entity,
    id: u64,
    label: &str,
    variant: controls::ButtonVariant,
    enabled: bool,
) -> Entity {
    let mut props = ButtonProps::new(label, HostIntent::Command(id));
    props.variant = variant;
    props.enabled = enabled;
    let h = controls::Button::mount(world, card, UiId(id), props).unwrap();
    *world.get_mut::<Layout>(h.root).unwrap() = Layout {
        height: Size::Px(28.),
        ..Layout::row()
    };
    world.insert(
        h.root,
        crate::native_style::FitLabel {
            label: h.label,
            extra: 6.,
            min: 56.,
            max: 180.,
        },
    );
    world.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    h.root
}

/// Fade out answered cards, then let them go.
fn retire(world: &mut World, root: Entity) {
    for child in children_of(world, root) {
        if world.has::<Leaving>(child) && world.get::<Opacity>(child).is_some_and(|o| o.0 <= 0.01) {
            despawn(world, child);
        }
    }
}

fn details(world: &mut World, parent: Entity, body: String) {
    let node = world.spawn((
        Layout {
            width: Size::Fill,
            ..Layout::column()
        },
        RequestDetails {
            text: body,
            view: None,
        },
    ));
    set_parent(world, node, parent);
    controls::Button::mount(
        world,
        node,
        UiId(DETAILS),
        ButtonProps::new("Show request details", HostIntent::Command(DETAILS)),
    )
    .unwrap();
}

pub fn setup(world: &mut World, parent: Entity) -> Entity {
    if world.resource::<Approvals>().is_none() {
        world.insert_resource(Approvals::default());
    }
    let root = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 6.,
            padding: INBOX_PAD,
            ..Layout::column()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
        Root,
        Scroll::default(),
        Focusable,
        Semantics {
            name: Some("Pending decisions — scroll to review requests".into()),
            ..Default::default()
        },
    ));
    set_parent(world, root, parent);
    root
}

pub fn sync(
    world: &mut World,
    root: Entity,
    session: Option<&str>,
    _snapshot: Option<&ChatSnapshot>,
) {
    retire(world, root);
    size_inbox(world, root);
    let host = world.get::<ThreadHost>(root).map(|h| h.0);
    let selected = host
        .and_then(|_| crate::ui::collaboration::selected(world))
        .and_then(|id| id.strip_prefix("approval:"))
        .map(str::to_owned);
    let mut state = std::mem::take(world.resource_mut::<Approvals>().expect("approvals setup"));
    let revision = session
        .and_then(|s| state.sessions.get(s))
        .map_or(0, |s| s.revision);
    if state.visible.as_deref() == session
        && state.rendered == revision
        && state.selected == selected
    {
        *world.resource_mut::<Approvals>().unwrap() = state;
        return;
    }
    // Answered cards finish fading where they stood.
    let mut leaving = vec![];
    for (index, child) in children_of(world, root).into_iter().enumerate() {
        if world.has::<Leaving>(child) {
            leaving.push((index, child));
        } else {
            despawn(world, child);
        }
    }
    if let Some(detail) = host {
        for child in children_of(world, detail) {
            despawn(world, child);
        }
    }
    state.selected = selected.clone();
    state.actions.clear();
    state.dismiss.clear();
    state.visible = session.map(str::to_owned);
    state.rendered = revision;
    if let Some(session) = session {
        let s = state.sessions.entry(session.into()).or_default();
        let mut cards: Vec<Card> = vec![];
        for row in &s.budgets {
            if row.status != "pending" {
                continue;
            }
            let key = format!("budget:{}", row.request_id);
            let rounds = (row.requested_rounds > 0).then_some(row.requested_rounds);
            cards.push((
                key,
                format!(
                    "Needs approval: {}\nRequesting +{} tool rounds",
                    row.reason, row.requested_rounds
                ),
                Inline {
                    summary: one_line(&row.reason),
                    meta: format!("More tool rounds · +{}", row.requested_rounds),
                    icon: Icon::RefreshCw,
                    tone: Tone::Ask,
                },
                vec![
                    (
                        "Approve".into(),
                        Operation::Budget {
                            id: row.request_id.clone(),
                            rounds,
                            approve: true,
                        },
                    ),
                    (
                        "Deny".into(),
                        Operation::Budget {
                            id: row.request_id.clone(),
                            rounds: None,
                            approve: false,
                        },
                    ),
                ],
            ));
        }
        for row in &s.permissions {
            if row.status != AgentPermissionRequestStatus::Pending {
                continue;
            }
            let mut choices = row
                .options
                .iter()
                .map(|o| {
                    (
                        o.name.clone(),
                        Operation::Permission {
                            id: row.request_id.clone(),
                            option: Some(o.option_id.clone()),
                            approve: true,
                        },
                    )
                })
                .collect::<Vec<_>>();
            if choices.is_empty() {
                choices.push((
                    "Allow".into(),
                    Operation::Permission {
                        id: row.request_id.clone(),
                        option: None,
                        approve: true,
                    },
                ));
            }
            choices.push((
                if row.options.is_empty() {
                    "Deny"
                } else {
                    "Cancel"
                }
                .into(),
                Operation::Permission {
                    id: row.request_id.clone(),
                    option: None,
                    approve: false,
                },
            ));
            cards.push((
                format!("permission:{}", row.request_id),
                format!("Agent permission · {}\n{}", row.runtime, row.summary),
                Inline {
                    summary: one_line(&row.summary),
                    meta: format!("Permission · {}", row.runtime),
                    icon: Icon::Shield,
                    tone: Tone::Ask,
                },
                choices,
            ));
        }
        for row in &s.proposals {
            let p = &row.proposal;
            let approved = row.decision.as_ref().is_some_and(|d| d.approved);
            let denied = row.decision.as_ref().is_some_and(|d| !d.approved);
            // This sibling of the timeline is an action inbox, not delegation
            // history. Full historical prompts can consume the entire chat pane
            // when an older session's asynchronous inbox arrives. Accepted work
            // belongs in the compact collaboration markers / exchange reader.
            if denied || row.binding.is_some() || row.receipt.is_some() {
                continue;
            }
            let choices = vec![
                (
                    if approved { "Start" } else { "Approve" }.into(),
                    Operation::Proposal {
                        channel: p.request.channel.channel_id.clone(),
                        id: p.proposal_id.clone(),
                        verb: if approved {
                            ProposalVerb::Start
                        } else {
                            ProposalVerb::Approve
                        },
                    },
                ),
                (
                    // Once approved, refusing takes the approval back.
                    if approved { "Withdraw" } else { "Deny" }.into(),
                    Operation::Proposal {
                        channel: p.request.channel.channel_id.clone(),
                        id: p.proposal_id.clone(),
                        verb: ProposalVerb::Deny,
                    },
                ),
            ];
            let status = if approved {
                "Approved — explicit Start required"
            } else {
                "Review requested"
            };
            let summary = one_line(&p.request.instructions);
            cards.push((
                format!(
                    "proposal:{}:{}",
                    p.request.channel.channel_id, p.proposal_id
                ),
                format!(
                    "{status} · {}\n{}",
                    summary.chars().take(48).collect::<String>(),
                    p.request.instructions
                ),
                Inline {
                    summary,
                    meta: if approved {
                        "Approved · Start when you're ready".into()
                    } else {
                        "Work request".into()
                    },
                    icon: if approved {
                        Icon::CircleCheck
                    } else {
                        Icon::Users
                    },
                    tone: if approved { Tone::Ready } else { Tone::Ask },
                },
                choices,
            ));
        }
        if host.is_none() && !cards.is_empty() {
            text(
                world,
                root,
                &format!("{} pending decisions · Scroll to review", cards.len()),
                Typography::Secondary,
            )
            .unwrap();
        }
        let mut selected_found = false;
        for (key, title, mut inline, choices) in cards {
            let pending = s.pending.contains(&key);
            if (pending && s.leaving.contains(&key)) || s.dismissed.contains(&key) {
                continue;
            }
            let destination = if let Some(detail) = host {
                let heading = title.lines().next().unwrap_or("Work request");
                if let Some(error) = s.errors.get(&key) {
                    inline.meta = one_line(error);
                    inline.icon = Icon::CircleAlert;
                    inline.tone = Tone::Problem;
                } else if pending {
                    inline.meta = "Sending…".into();
                }
                let open = OpenRequest(format!("approval:{key}"), heading.to_owned());
                let card = inline_card(world, root, &inline, open);
                // A refused answer can leave a request nobody can settle;
                // it can at least be put away here.
                if s.errors.contains_key(&key) && !pending {
                    let id = serial();
                    let quiet = controls::ButtonVariant::Quiet;
                    let button = inline_button(world, card, id, "Dismiss", quiet, true);
                    state.dismiss.insert(button, key.clone());
                }
                // The decision reads right to left: the answer that moves the
                // request along sits at the edge.
                for (index, (label, operation)) in choices.iter().enumerate().rev() {
                    let id = serial();
                    let variant = if index == 0 {
                        controls::ButtonVariant::Primary
                    } else {
                        controls::ButtonVariant::Quiet
                    };
                    let button = inline_button(world, card, id, label, variant, !pending);
                    state.actions.insert(
                        button,
                        ApprovalCommand {
                            session: session.into(),
                            serial: id,
                            operation: operation.clone(),
                        },
                    );
                }
                if selected.as_deref() != Some(key.as_str()) {
                    continue;
                }
                selected_found = true;
                detail
            } else {
                root
            };
            let card = Surface::Content
                .mount(world, destination, UiId(serial()))
                .expect("approval card");
            // Keep even genuinely pending requests compact. Never discard or
            // truncate instructions used to decide whether to approve/start.
            let (heading, body) = title.split_once('\n').unwrap_or((&title, ""));
            let heading: String = heading.chars().take(120).collect();
            text(world, card.content, &heading, Typography::Secondary).unwrap();
            if !body.is_empty() || title.chars().count() > 120 {
                details(world, card.content, title);
            }
            if let Some(error) = s.errors.get(&key) {
                text(world, card.content, error, Typography::Secondary).unwrap();
            }
            let buttons = world.spawn((Layout {
                width: Size::Fill,
                gap: 8.,
                ..Layout::row()
            },));
            set_parent(world, buttons, card.content);
            for (label, operation) in choices {
                let id = serial();
                let mut props = ButtonProps::new(label, HostIntent::Command(id));
                props.enabled = !pending;
                let h = controls::Button::mount(world, buttons, UiId(id), props).unwrap();
                state.actions.insert(
                    h.root,
                    ApprovalCommand {
                        session: session.into(),
                        serial: id,
                        operation,
                    },
                );
            }
        }
        if let Some(detail) = host {
            if selected.is_some() && !selected_found {
                text(world, detail, "This request is no longer pending. Started work is available from its Working with… entry in the conversation.", Typography::Reading).unwrap();
            }
        }
        for (key, error) in &s.errors {
            if key.starts_with("refresh") {
                text(world, root, error, Typography::Secondary).unwrap();
            }
        }
        if !s.errors.is_empty() {
            let id = serial();
            let mut props = ButtonProps::new("Retry approvals", HostIntent::Command(id));
            props.variant = controls::ButtonVariant::Quiet;
            let h = controls::Button::mount(world, root, UiId(id), props).unwrap();
            state.actions.insert(h.root, refresh(session));
        }
    }
    if !leaving.is_empty() {
        let mut list = children_of(world, root);
        for (index, card) in leaving {
            list.insert(index.min(list.len()), card);
        }
        world.insert(root, Children { list });
    }
    size_inbox(world, root);
    *world.resource_mut::<Approvals>().unwrap() = state;
}

pub fn action(world: &mut World, intent: &ActionIntent) -> bool {
    if controls::host_intent(world, intent) == Some(HostIntent::Command(OPEN_THREAD)) {
        // The request lives on the card the button sits in.
        let card = world.get::<Parent>(intent.entity).map(|p| p.entity);
        if let Some(id) = [Some(intent.entity), card]
            .into_iter()
            .flatten()
            .find_map(|e| world.get::<OpenRequest>(e).map(|r| r.0.clone()))
        {
            crate::ui::collaboration::open(world, id, intent.entity);
        }
        return true;
    }
    if controls::host_intent(world, intent) == Some(HostIntent::Command(DETAILS)) {
        let Some(node) = world.get::<Parent>(intent.entity).map(|p| p.entity) else {
            return false;
        };
        let Some(mut body) = world.remove::<RequestDetails>(node) else {
            return false;
        };
        let open = if let Some(view) = body.view {
            if world.has::<Hidden>(view) {
                world.remove::<Hidden>(view);
                true
            } else {
                world.insert(view, Hidden);
                false
            }
        } else {
            body.view = Some(text(world, node, &body.text, Typography::Reading).unwrap());
            true
        };
        controls::Button::mount(
            world,
            node,
            UiId(DETAILS),
            ButtonProps::new(
                if open {
                    "Hide request details"
                } else {
                    "Show request details"
                },
                HostIntent::Command(DETAILS),
            ),
        )
        .unwrap();
        world.insert(node, body);
        return true;
    }
    if controls::host_intent(world, intent).is_none() {
        return false;
    }
    let Some(state) = world.resource_mut::<Approvals>() else {
        return false;
    };
    if let Some(key) = state.dismiss.get(&intent.entity).cloned() {
        if let Some(s) = state
            .visible
            .clone()
            .and_then(|v| state.sessions.get_mut(&v))
        {
            s.dismissed.insert(key);
            s.revision += 1;
        }
        let card = world
            .get::<Parent>(intent.entity)
            .map(|p| p.entity)
            .filter(|card| world.has::<InlineCard>(*card));
        if let Some(card) = card {
            world.insert(card, Leaving);
            crate::native_style::ease(world, card, motion::Prop::Opacity, 0.);
        }
        return true;
    }
    let Some(mut command) = state.actions.get(&intent.entity).cloned() else {
        return false;
    };
    if state.visible.as_deref() != Some(command.session.as_str()) {
        return true;
    }
    let s = state.sessions.entry(command.session.clone()).or_default();
    let key = command.operation.key();
    if !s.pending.insert(key.clone()) {
        return true;
    }
    // Approving a proposal still leaves its explicit Start; every other
    // answer settles the request, so its card goes.
    let settles = !matches!(
        command.operation,
        Operation::Proposal {
            verb: ProposalVerb::Approve,
            ..
        }
    );
    if settles {
        s.leaving.insert(key.clone());
    }
    command.serial = serial();
    s.latest.insert(key, command.serial);
    s.revision += 1;
    state.queue.push(command);
    let card = world
        .get::<Parent>(intent.entity)
        .map(|p| p.entity)
        .filter(|card| world.has::<InlineCard>(*card));
    if let (true, Some(card)) = (settles, card) {
        world.insert(card, Leaving);
        crate::native_style::ease(world, card, motion::Prop::Opacity, 0.);
    }
    true
}
pub fn drain_commands(world: &mut World) -> Vec<ApprovalCommand> {
    world
        .resource_mut::<Approvals>()
        .map(|s| std::mem::take(&mut s.queue))
        .unwrap_or_default()
}

pub async fn execute(
    client: &MedousaClient,
    command: ApprovalCommand,
) -> Result<ApprovalUpdate, String> {
    let mut wire = command.clone();
    wire.session = crate::routing::wire_owned(&wire.session);
    let result = execute_inner(client, &wire).await;
    // Transport errors are scoped updates too, so UI busy states always settle.
    Ok(ApprovalUpdate { command, result })
}
async fn execute_inner(
    client: &MedousaClient,
    command: &ApprovalCommand,
) -> Result<Payload, String> {
    let err = |e: medousa_sdk::SdkError| e.to_string();
    match &command.operation {
        Operation::Refresh => {
            let budgets = client
                .budget()
                .list(true)
                .await
                .map(|r| {
                    r.requests
                        .into_iter()
                        .filter(|r| r.session_id == command.session)
                        .collect()
                })
                .map_err(err);
            let permissions = client
                .agents()
                .list_permission_requests(Some("pending"), Some(100))
                .await
                .map(|r| {
                    r.requests
                        .into_iter()
                        .filter(|r| r.session_id == command.session)
                        .collect()
                })
                .map_err(err);
            let proposals = async {
                let mut rows = vec![];
                let mut cursor = None;
                let mut seen = HashSet::new();
                loop {
                    let mut query = vec![("session_id", command.session.clone())];
                    if let Some(after) = cursor {
                        query.push(("after", after));
                    }
                    let path = medousa_sdk::path_with_query(
                        &expand_path(ops::COORDINATION_PROPOSALS_GET.path, &[])
                            .map_err(|e| e.to_string())?,
                        &query,
                    );
                    let value = client
                        .transport()
                        .get_json(client.base_url(), &path)
                        .await
                        .map_err(err)?;
                    let page: PeerProposalInboxResponse =
                        serde_json::from_value(value).map_err(|e| e.to_string())?;
                    rows.extend(page.proposals);
                    if let Some(next) = page.next_cursor.filter(|c| seen.insert(c.clone())) {
                        cursor = Some(next);
                    } else {
                        break;
                    }
                }
                Ok(rows)
            }
            .await;
            Ok(Payload::Inbox {
                budgets,
                permissions,
                proposals,
            })
        }
        Operation::Budget {
            id,
            rounds,
            approve,
        } => {
            let r = if *approve {
                client
                    .budget()
                    .approve(
                        id,
                        &TurnBudgetApproveRequest {
                            extra_rounds: *rounds,
                            resolved_by: Some("home-desktop".into()),
                        },
                    )
                    .await
            } else {
                client
                    .budget()
                    .deny(
                        id,
                        &TurnBudgetDenyRequest {
                            resolved_by: Some("home-desktop".into()),
                        },
                    )
                    .await
            }
            .map_err(err)?;
            Ok(Payload::Budget(r.request))
        }
        Operation::Permission {
            id,
            option,
            approve,
        } => {
            let body = AgentPermissionResolveRequest {
                option_id: option.clone(),
                resolved_by: Some("home-desktop".into()),
            };
            let r = if *approve {
                client.agents().approve_permission(id, &body).await
            } else {
                client.agents().deny_permission(id, &body).await
            }
            .map_err(err)?;
            Ok(Payload::Permission(r.request))
        }
        Operation::Proposal { channel, id, verb } => {
            let op = match verb {
                ProposalVerb::Approve => {
                    &ops::COORDINATION_CHANNELS_BY_CHANNEL_ID_PROPOSALS_BY_PROPOSAL_ID_APPROVE_POST
                }
                ProposalVerb::Deny => {
                    &ops::COORDINATION_CHANNELS_BY_CHANNEL_ID_PROPOSALS_BY_PROPOSAL_ID_DENY_POST
                }
                ProposalVerb::Start => {
                    &ops::COORDINATION_CHANNELS_BY_CHANNEL_ID_PROPOSALS_BY_PROPOSAL_ID_DISPATCH_POST
                }
            };
            let path = expand_path(op.path, &[("channel_id", channel), ("proposal_id", id)])?;
            let value = client
                .transport()
                .post_json(client.base_url(), &path, serde_json::json!({}))
                .await
                .map_err(err)?;
            Ok(Payload::Proposal(
                serde_json::from_value(value).map_err(|e| e.to_string())?,
            ))
        }
    }
}

pub fn apply(world: &mut World, update: ApprovalUpdate) {
    let Some(state) = world.resource_mut::<Approvals>() else {
        return;
    };
    let command = update.command;
    let key = command.operation.key();
    let s = state.sessions.entry(command.session.clone()).or_default();
    if s.latest.get(&key).is_some_and(|v| *v > command.serial) {
        return;
    }
    s.latest.insert(key.clone(), command.serial);
    s.pending.remove(&key);
    s.leaving.remove(&key);
    s.revision += 1;
    match update.result {
        Err(error) => {
            s.errors.insert(key, error);
        }
        Ok(payload) => {
            s.errors.remove(&key);
            match payload {
                Payload::Inbox {
                    budgets,
                    permissions,
                    proposals,
                } => {
                    // A refresh begun before any explicit action cannot resurrect
                    // the old pending state when it arrives after that action.
                    let stale = s
                        .latest
                        .iter()
                        .any(|(k, v)| k != "refresh" && *v > command.serial);
                    if !stale {
                        match budgets {
                            Ok(rows) => {
                                s.budgets = rows;
                                s.errors.remove("refresh:budget");
                            }
                            Err(e) => {
                                s.errors.insert("refresh:budget".into(), e);
                            }
                        }
                        match permissions {
                            Ok(rows) => {
                                s.permissions = rows;
                                s.errors.remove("refresh:permission");
                            }
                            Err(e) => {
                                s.errors.insert("refresh:permission".into(), e);
                            }
                        }
                        match proposals {
                            Ok(rows) => {
                                s.proposals = rows;
                                s.errors.remove("refresh:proposal");
                            }
                            Err(e) => {
                                s.errors.insert("refresh:proposal".into(), e);
                            }
                        }
                    }
                }
                Payload::Budget(row) => {
                    if row.session_id == command.session {
                        s.budgets.retain(|r| r.request_id != row.request_id);
                        if row.status == "pending" {
                            s.budgets.push(row);
                        }
                    }
                }
                Payload::Permission(row) => {
                    if row.session_id == command.session {
                        s.permissions.retain(|r| r.request_id != row.request_id);
                        if row.status == AgentPermissionRequestStatus::Pending {
                            s.permissions.push(row);
                        }
                    }
                }
                Payload::Proposal(response) => {
                    if let Operation::Proposal { channel, id, verb } = command.operation {
                        if response.proposal_id == id {
                            if let Some(row) = s.proposals.iter_mut().find(|r| {
                                r.proposal.proposal_id == id
                                    && r.proposal.request.channel.channel_id == channel
                            }) {
                                match verb {
                                    ProposalVerb::Approve | ProposalVerb::Deny => {
                                        row.decision = Some(PeerProposalDecision {
                                            proposal_id: id,
                                            owner_principal_id: row
                                                .proposal
                                                .request
                                                .owner_principal_id
                                                .clone(),
                                            approved: matches!(verb, ProposalVerb::Approve),
                                        })
                                    }
                                    ProposalVerb::Start => row.binding = response.binding,
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
#[cfg(test)]
#[path = "approvals_tests.rs"]
mod tests;
