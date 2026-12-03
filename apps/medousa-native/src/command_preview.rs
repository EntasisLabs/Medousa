//! The card beside ⌘K's results: what the active row holds, from state the
//! shell already has. Only activity fetches its output; a conversation or
//! note that isn't open shows just what its row knows.
use super::{
    command_catalog::{Entry, Target, resource_icon},
    *,
};
use crate::multiplexer_model::{Axis, Desktop, SplitNode};

pub(super) const WIDTH: f32 = 300.;
const PADDING: f32 = 16.;
/// Room for text and diagrams inside the card.
const INNER: f32 = WIDTH - PADDING * 2.;
const DIAGRAM: f32 = 190.;

fn stack(world: &mut World, parent: Entity, row: bool, gap: f32) -> Entity {
    let base = if row { Layout::row() } else { Layout::column() };
    let e = world.spawn((Layout {
        width: Size::Fill,
        gap,
        ..base
    },));
    if row {
        world.insert(
            e,
            Align {
                items: Items::Center,
                ..Default::default()
            },
        );
    }
    set_parent(world, e, parent);
    e
}

/// Text that takes only its own width in a row.
fn hug(world: &mut World, parent: Entity, value: &str) {
    let e = text(world, parent, value, Typography::Secondary).unwrap();
    world.get_mut::<Layout>(e).unwrap().width = Size::Hug;
}

/// The start of some Markdown as plain reading text.
fn plain(value: &str, most: usize) -> String {
    let clean = value
        .lines()
        .map(|l| {
            l.trim_start_matches(['#', '>', ' '])
                .replace("**", "")
                .replace('`', "")
        })
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    match clean.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", clean[..end].trim_end()),
        None => clean,
    }
}

pub(super) fn show(
    world: &mut World,
    detail: Entity,
    entry: Option<&Entry>,
    views: bool,
    step: bool,
) {
    for child in children_of(world, detail) {
        despawn(world, child);
    }
    let Some(entry) = entry else {
        return;
    };
    let radius = world
        .resource::<RadiusScale>()
        .copied()
        .unwrap_or_default()
        .of(RadiusRole::Card);
    let card = visual::inset_well(
        world,
        detail,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            padding: PADDING,
            gap: 12.,
            ..Layout::column()
        },
        radius,
    );
    let kind = stack(world, card, true, 8.);
    let _ = Badge::mount(world, kind, UiId(1), entry.kind.label(), BadgeTone::Accent);
    if let Some((label, tone)) = &entry.badge {
        let _ = Badge::mount(world, kind, UiId(2), label, *tone);
    }
    if let Target::Bot(id) = &entry.target
        && let Some(bot) = crate::bots::roster(world)
            .into_iter()
            .find(|b| b.bot_id.to_string() == *id)
    {
        let key = bot.avatar_ref.unwrap_or_default();
        let avatar = crate::bot_assets::mount(world, card, &key, 64.);
        world.insert(avatar, AlignSelf(Items::Start));
    }
    let _ = text(world, card, &plain(&entry.title, 80), Typography::Heading);
    if entry.subtitle != entry.kind.label() {
        let _ = text(
            world,
            card,
            &plain(&entry.subtitle, 160),
            Typography::Secondary,
        );
    }
    let _ = separator(world, card);
    match &entry.target {
        Target::Chat(session) => messages(world, card, session),
        Target::Work(_, Some(session)) => messages(world, card, session),
        Target::Note(path) => {
            if let Some(note) = crate::notes::open_text(world, path) {
                let _ = text(world, card, &plain(&note, 420), Typography::Label);
            }
        }
        Target::Event(id) => event(world, card, id),
        Target::Desktop(id) => diagram(world, card, *id, None),
        Target::Tab { desktop, tab } => diagram(world, card, *desktop, Some(*tab)),
        _ => {}
    }
    let spring = stack(world, card, false, 0.);
    world.get_mut::<Layout>(spring).unwrap().height = Size::Fill;
    let keys = stack(world, card, true, 8.);
    if entry.enabled && !entry.verb.is_empty() {
        let _ = Keybind::mount(world, keys, UiId(20), &["↵"]);
        hug(world, keys, entry.verb);
    }
    if command_memory::pinnable(&entry.target) {
        let platform = world
            .resource::<Platform>()
            .copied()
            .unwrap_or_else(Platform::host);
        let key = Keystroke::character('p').primary().display(platform);
        let _ = Keybind::mount(world, keys, UiId(22), &[&key]);
        let verb = if entry.pin.is_some() { "Unpin" } else { "Pin" };
        hug(world, keys, verb);
    }
    let holds = match &entry.target {
        Target::Event(id) => {
            let state = workshop_activity::get(world);
            let node = state.find(id).filter(|n| !n.children.is_empty());
            node.map(|_| state.is_expanded(id))
        }
        _ => None,
    };
    if let Some(open) = holds.filter(|_| views) {
        let (key, verb) = if open {
            ("←", "Collapse")
        } else {
            ("→", "Expand")
        };
        let _ = Keybind::mount(world, keys, UiId(24), &[key]);
        hug(world, keys, verb);
    }
    if step {
        let _ = Keybind::mount(world, keys, UiId(23), &["Esc"]);
        hug(world, keys, "Back");
    } else if views && holds.is_none() {
        let _ = Keybind::mount(world, keys, UiId(21), &["Tab"]);
        hug(world, keys, "Next view");
    }
}

/// What a piece of the workshop's activity did, and its output.
fn event(world: &mut World, card: Entity, id: &str) {
    let state = workshop_activity::get(world);
    let Some(node) = state.find(id) else {
        return;
    };
    let source = node.output.as_ref();
    let output = source.map(|s| state.output(s).unwrap_or("Loading output…").trim());
    let output = output.filter(|o| !o.is_empty() && *o != node.summary);
    let parts = match output {
        Some(output) => [plain(&node.summary, 120), plain(output, 400)],
        None => [plain(&node.summary, 400), String::new()],
    };
    let more = node.children.len();
    for (part, role) in parts.iter().zip([Typography::Label, Typography::Secondary]) {
        if !part.is_empty() {
            let _ = text(world, card, part, role);
        }
    }
    if more > 0 {
        let held = command_catalog::count(more, "item");
        let _ = text(
            world,
            card,
            &format!("{held} inside"),
            Typography::Secondary,
        );
    }
}

fn messages(world: &mut World, card: Entity, session: &str) {
    for (user, content) in conversations::latest_messages(world, session, 3) {
        let block = stack(world, card, false, 2.);
        let who = if user { "You" } else { "Medousa" };
        let _ = text(world, block, who, Typography::Secondary);
        let _ = text(world, block, &plain(&content, 130), Typography::Label);
    }
}

/// A desktop's panes to scale, with `tab` (or each pane's front tab) marked.
fn diagram(world: &mut World, card: Entity, id: u64, tab: Option<u64>) {
    let Some(desktop) = crate::multiplexer::desktops(world)
        .and_then(|m| m.desktops.iter().find(|d| d.id == id))
        .cloned()
    else {
        return;
    };
    panes(world, card, &desktop, &desktop.root, tab, [INNER, DIAGRAM]);
}

fn panes(
    world: &mut World,
    parent: Entity,
    desktop: &Desktop,
    node: &SplitNode,
    tab: Option<u64>,
    [w, h]: [f32; 2],
) {
    const GAP: f32 = 4.;
    match node {
        SplitNode::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let across = *axis == Axis::Horizontal;
            let host = stack(world, parent, across, GAP);
            let layout = world.get_mut::<Layout>(host).unwrap();
            layout.width = Size::Px(w);
            layout.height = Size::Px(h);
            let room = (if across { w } else { h } - GAP).max(0.);
            let one = (room * *ratio as f32).round();
            for (child, size) in [(first, one), (second, room - one)] {
                let size = if across { [size, h] } else { [w, size] };
                panes(world, host, desktop, child, tab, size);
            }
        }
        SplitNode::Group(id) => {
            let Some(group) = desktop.groups.iter().find(|g| g.id == *id) else {
                return;
            };
            let marked = tab
                .map(|t| group.tabs.iter().any(|x| x.id == t))
                .unwrap_or(desktop.focused_group == *id);
            let pane = world.spawn((
                Layout {
                    width: Size::Px(w),
                    height: Size::Px(h),
                    padding: 6.,
                    gap: 2.,
                    ..Layout::column()
                },
                UiStyle {
                    background: Some(
                        if marked {
                            Token::Selected
                        } else {
                            visual::canvas()
                        }
                        .into(),
                    ),
                    corner: Some(Corner::Control),
                    ..Default::default()
                },
            ));
            set_parent(world, pane, parent);
            // Whole lines only: a short pane lists fewer tabs.
            let lines = ((h - 12.) / 20.).max(1.) as usize;
            let most = lines.min(3);
            let front = tab
                .filter(|t| group.tabs.iter().any(|x| x.id == *t))
                .or(group.active_tab);
            let mut tabs: Vec<_> = group.tabs.iter().collect();
            tabs.sort_by_key(|t| Some(t.id) != front);
            for t in tabs.iter().take(most) {
                line(
                    world,
                    pane,
                    &format!("{} {}", resource_icon(&t.resource).scalar(), t.title),
                    Some(t.id) == front,
                );
            }
            if tabs.is_empty() {
                line(world, pane, "Empty", false);
            } else if tabs.len() > most && lines > most {
                line(world, pane, &format!("+{}", tabs.len() - most), false);
            }
        }
    }
}

fn line(world: &mut World, pane: Entity, value: &str, front: bool) {
    let role = if front {
        Typography::Label
    } else {
        Typography::Secondary
    };
    let e = text(world, pane, value, role).unwrap();
    world.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
}
