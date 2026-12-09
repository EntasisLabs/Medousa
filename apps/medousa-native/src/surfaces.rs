//! App-level navigation. Each destination retains its own root and state; a
//! conversation tab is never repurposed as a non-chat screen.
use rndr_core::{editing, *};
use rndr_ui::{
    controls::{self, ButtonProps, HostIntent},
    inputs::Tooltip,
    *,
};

pub const RAIL_WIDTH: f32 = 52.;
pub(crate) const NAV_TARGET: f32 = 36.;
pub(crate) const NAV_RADIUS: f32 = 9.;
const RAIL_PADDING: f32 = 6.;
const NAV_ICON: f32 = 18.;
const CHAT: u64 = 0x5355_0001;
const NOTES: u64 = 0x5355_0002;
const CODE: u64 = 0x5355_0003;
const REVIEWS: u64 = 0x5355_0004;
const CALENDAR: u64 = 0x5355_0005;
const PEERS: u64 = 0x5355_0006;
const CREATE: u64 = 0x5355_0007;
const SETTINGS: u64 = 0x5355_0008;
const ARTIFACTS: u64 = 0x5355_0009;
const TERMINAL: u64 = 0x5355_000a;
const WORKSPACE: u64 = 0x5355_000b;
// Bot conversations have a retained view, but no extra rail destination.
const WEB: u64 = 0x5355_000c;
const DATA: u64 = 0x5355_000d;
const SURFACE_COUNT: usize = 13;
const VIEW_COUNT: usize = 15;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceId {
    Chat,
    Notes,
    Code,
    Create,
    Reviews,
    Calendar,
    Peers,
    Settings,
    Artifacts,
    Terminal,
    Workspace,
    Web,
    Data,
    Bots,
    /// The person's own profile; opened from the avatar at the rail's foot.
    Profile,
}
impl SurfaceId {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Chat => 0,
            Self::Notes => 1,
            Self::Code => 2,
            Self::Create => 3,
            Self::Reviews => 4,
            Self::Calendar => 5,
            Self::Peers => 6,
            Self::Settings => 7,
            Self::Artifacts => 8,
            Self::Terminal => 9,
            Self::Workspace => 10,
            Self::Web => 11,
            Self::Data => 12,
            Self::Bots => 13,
            Self::Profile => 14,
        }
    }
}
/// Rebinding clears only this view, after all edits/mutations are safe. In-flight
/// reads are fenced by the captured binding epoch in the auxiliary dispatcher.
pub(crate) fn rebind(world: &mut World, target: SurfaceId) -> bool {
    let initial = crate::workshops::binding(world, target).is_none();
    let safe = initial
        || match target {
            SurfaceId::Notes => crate::notes::can_rebind(world),
            SurfaceId::Create => crate::create::can_rebind(world),
            SurfaceId::Reviews => crate::reviews::can_rebind(world),
            SurfaceId::Code => crate::code::can_rebind(world),
            SurfaceId::Artifacts => crate::artifacts::can_rebind(world),
            SurfaceId::Terminal => crate::terminal::can_rebind(world),
            SurfaceId::Data => crate::data::can_rebind(world),
            _ => false,
        };
    if !safe {
        return false;
    }
    if !matches!(
        target,
        SurfaceId::Notes
            | SurfaceId::Create
            | SurfaceId::Reviews
            | SurfaceId::Code
            | SurfaceId::Artifacts
            | SurfaceId::Terminal
            | SurfaceId::Data
    ) {
        return initial;
    }
    let root = world.resource::<SurfaceHost>().unwrap().roots[target.index()];
    for child in children_of(world, root) {
        despawn(world, child);
    }
    match target {
        SurfaceId::Data => crate::data::mount(world, root),
        SurfaceId::Notes => {
            crate::notes::mount(world, root);
            crate::notes::activate(world);
        }
        SurfaceId::Create => {
            crate::create::reset_source(world);
            crate::create::mount(world, root);
            crate::create::activate(world);
        }
        SurfaceId::Reviews => {
            crate::reviews::mount(world, root);
            crate::reviews::activate(world);
        }
        SurfaceId::Code => {
            crate::code::mount(world, root);
            crate::code::activate(world);
        }
        SurfaceId::Artifacts => {
            crate::artifacts::mount(world, root);
            crate::artifacts::activate(world);
        }
        SurfaceId::Terminal => {
            crate::terminal::mount_view(world, root);
            crate::terminal::activate(world);
        }
        _ => unreachable!(),
    }
    world.resource_mut::<SurfaceHost>().unwrap().focus[target.index()] = None;
    world.resource_mut::<Focus>().unwrap().entity = None;
    true
}
struct SurfaceHost {
    active: SurfaceId,
    roots: [Entity; VIEW_COUNT],
    bot_chat: Entity,
    rail: Entity,
    footer_host: Entity,
    tiles: [Entity; SURFACE_COUNT],
    buttons: [controls::ControlHandle; SURFACE_COUNT],
    icons: [Entity; SURFACE_COUNT],
    icon_keys: [Option<(u32, [u8; 4], bool)>; SURFACE_COUNT],
    focus: [Option<Entity>; VIEW_COUNT],
    /// The selection pill behind the tiles, and the destination and offset
    /// it was last sent to.
    marker: Entity,
    marker_at: Option<(usize, f32)>,
    /// The person has pressed or typed since launch. Until then the pill
    /// snaps: a restored or scripted destination should not animate in.
    interacted: bool,
}
fn panel(world: &mut World, parent: Entity, layout: Layout) -> Entity {
    let entity = world.spawn((layout,));
    set_parent(world, entity, parent);
    entity
}
/// Mount registered destinations once. Only real destinations get rail entries.
/// Further surfaces can supply their own retained root without changing Chat.
pub fn mount(world: &mut World, root: Entity) -> Entity {
    // The rail is a frame holding two layers that fill it, painted in order:
    // the selection pill's lane, then the tiles, above the navigation card.
    let frame = panel(
        world,
        root,
        Layout {
            width: Size::Px(RAIL_WIDTH),
            height: Size::Fill,
            ..Layout::column()
        },
    );
    // Only destinations scroll. The workshop controls, + and Settings retain
    // their space below the viewport even when many bots are pinned.
    let footer_host = panel(
        world,
        frame,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 8.,
            padding: RAIL_PADDING,
            ..Layout::column()
        },
    );
    world.insert(
        footer_host,
        Absolute {
            top: Some(crate::ui::chrome::HEADER_HEIGHT),
            ..Absolute::fill(0.)
        },
    );
    world.insert(
        footer_host,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    world.insert(frame, WindowDrag);
    let viewport = panel(
        world,
        footer_host,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    let lane = panel(
        world,
        viewport,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    world.insert(lane, IgnorePointer);
    let rail = panel(
        world,
        viewport,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 8.,
            ..Layout::column()
        },
    );
    world.insert(rail, Absolute::fill(0.));
    world.insert(rail, Scroll::default());
    world.insert(
        rail,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    world.insert(
        rail,
        Semantics {
            name: Some("App navigation".into()),
            ..Default::default()
        },
    );
    // One selection pill behind the tiles. It slides to the current
    // destination instead of each tile fading its own fill in and out.
    let marker = world.spawn((
        Layout {
            width: Size::Px(NAV_TARGET),
            height: Size::Px(NAV_TARGET),
            ..Layout::column()
        },
        Absolute {
            left: Some((RAIL_WIDTH - 2. * RAIL_PADDING - NAV_TARGET) / 2.),
            top: Some(0.),
            ..Default::default()
        },
        Radius(NAV_RADIUS),
        IgnorePointer,
        Hidden,
    ));
    set_parent(world, marker, lane);
    crate::native_style::plane(world, marker, Token::Selected);
    let mut tiles = Vec::new();
    let mut buttons = Vec::new();
    let mut icons = Vec::new();
    for (command, icon, name) in [
        (CHAT, Icon::MessageCircle, "Chat"),
        (NOTES, Icon::Book, "Notes"),
        (CODE, Icon::Code, "Code"),
        (CREATE, Icon::PenLine, "Create"),
        (REVIEWS, Icon::Check, "Reviews"),
        (CALENDAR, Icon::Clock, "Calendar"),
        (PEERS, Icon::MessageCircle, "Peers"),
        (SETTINGS, Icon::Settings, "Settings"),
        (ARTIFACTS, Icon::Code, "Artifacts"),
        (TERMINAL, Icon::Code, "Terminal"),
        (WORKSPACE, Icon::Code, "Workspace"),
        (WEB, Icon::Globe, "Browser"),
        (DATA, Icon::Code, "Data"),
    ] {
        let tile = panel(
            world,
            rail,
            Layout {
                width: Size::Px(NAV_TARGET),
                height: Size::Px(NAV_TARGET),
                ..Layout::column()
            },
        );
        world.insert(tile, Radius(NAV_RADIUS));
        world.insert(tile, ResolvedColor);
        let mut props = ButtonProps::new(name, HostIntent::Command(command));
        props.variant = controls::ButtonVariant::Quiet;
        props.description = format!("Open {name}. Other workspaces remain open in the background.");
        let handle =
            controls::IconButton::icon(world, tile, UiId(command), icon, name, props).unwrap();
        *world.get_mut::<Layout>(handle.root).unwrap() = Layout {
            width: Size::Fill,
            height: Size::Fill,
            padding: 2.,
            ..Layout::column()
        };
        // Preserve the canonical control's two-color focus ring. Give every
        // inner layer the same vertical extent instead of a Hug-height face.
        let mut nodes = children_of(world, handle.root);
        while let Some(node) = nodes.pop() {
            world.get_mut::<Layout>(node).unwrap().height = Size::Fill;
            nodes.extend(children_of(world, node));
        }
        world.insert(
            handle.label,
            LabelBox {
                inset_x: 5.,
                inset_y: 5.,
                min_height: 0.,
            },
        );
        world.insert(
            handle.label,
            TextStyle {
                size: NAV_ICON,
                align: TextAlign::Center,
                line_height: Some(1.),
                ..Default::default()
            },
        );
        world.insert(handle.root, motion::PressScale(0.96));
        // Keep RNDR's real button and accessible name, but paint vector-source
        // artwork instead of enlarging the toolkit's baked 16px glyph atlas.
        let image = world.spawn((
            Layout {
                width: Size::Px(NAV_ICON),
                height: Size::Px(NAV_ICON),
                ..Layout::column()
            },
            Absolute {
                left: Some((NAV_TARGET - NAV_ICON) / 2.),
                top: Some((NAV_TARGET - NAV_ICON) / 2.),
                ..Default::default()
            },
            ImageView::new(0),
        ));
        set_parent(world, image, handle.root);
        icons.push(image);
        Tooltip::attach(world, handle.root, name).unwrap();
        tiles.push(tile);
        buttons.push(handle);
    }
    // Keep the Terminal next to Code without changing stable surface indices.
    if let Some(children) = world.get_mut::<Children>(rail) {
        let terminal = tiles[SurfaceId::Terminal.index()];
        children.list.retain(|e| *e != terminal);
        let after_code = children
            .list
            .iter()
            .position(|e| *e == tiles[SurfaceId::Code.index()])
            .unwrap()
            + 1;
        children.list.insert(after_code, terminal);
    }
    // Workspace is the home destination visually; stable surface indices stay unchanged.
    if let Some(children) = world.get_mut::<Children>(rail) {
        let workspace = tiles[SurfaceId::Workspace.index()];
        children.list.retain(|e| *e != workspace);
        children.list.insert(0, workspace);
    }
    // Do not imply unavailable destinations or settings with dead controls.
    let content = panel(
        world,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    // Each destination paints its content card over the shared shell.
    let roots = [
        "Chat",
        "Notes",
        "Code",
        "Create",
        "Reviews",
        "Calendar",
        "Peers",
        "Settings",
        "Artifacts",
        "Terminal",
        "Workspace",
        "Browser",
        "Data",
        "Bots",
        "Profile",
    ]
    .map(|name| {
        let entity = panel(
            world,
            content,
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                ..Layout::row()
            },
        );
        world.insert(entity, Context::new(name));
        entity
    });
    let bot_chat = panel(
        world,
        roots[SurfaceId::Bots.index()],
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    crate::ui::chrome::frame_body(world, bot_chat);
    crate::notes::mount(world, roots[1]);
    crate::code::mount(world, roots[2]);
    crate::create::mount(world, roots[3]);
    crate::reviews::mount(world, roots[4]);
    crate::calendar::mount(world, roots[5]);
    crate::peers::mount(world, roots[6]);
    crate::settings::mount(world, roots[7]);
    crate::artifacts::mount(world, roots[8]);
    crate::terminal::mount_view(world, roots[9]);
    crate::multiplexer::mount(world, roots[10]);
    crate::browser::mount(world, roots[11]);
    crate::data::mount(world, roots[12]);
    for root in &roots[1..] {
        world.insert(*root, Hidden);
    }
    world.insert_resource(SurfaceHost {
        active: SurfaceId::Chat,
        roots,
        bot_chat,
        rail,
        footer_host,
        tiles: tiles.try_into().ok().expect("one tile per surface"),
        buttons: buttons.try_into().ok().expect("one button per surface"),
        icons: icons.try_into().ok().expect("one icon per surface"),
        icon_keys: [None; SURFACE_COUNT],
        focus: [None; VIEW_COUNT],
        marker,
        marker_at: None,
        interacted: false,
    });
    roots[0]
}
/// Settings anchors the foot of the rail, below the workshop status
/// controls, so destinations read top-down and app-level items sit apart.
pub fn settings_to_foot(world: &mut World) {
    let Some(host) = world.resource::<SurfaceHost>() else {
        return;
    };
    let (rail, tile) = (host.footer_host, host.tiles[SurfaceId::Settings.index()]);
    set_parent(world, tile, rail);
    if let Some(children) = world.get_mut::<Children>(rail) {
        children.list.retain(|e| *e != tile);
        children.list.push(tile);
    }
}
/// Native-supported destinations; persisted IDs match the shared environment.
pub(crate) const DESTINATIONS: [(SurfaceId, &str, &str); 13] = [
    (SurfaceId::Workspace, "home", "Workspace"),
    (SurfaceId::Chat, "chat", "Chat"),
    (SurfaceId::Notes, "notes", "Notes"),
    (SurfaceId::Code, "code", "Code"),
    (SurfaceId::Terminal, "terminal", "Terminal"),
    (SurfaceId::Create, "create", "Create"),
    (SurfaceId::Reviews, "reviews", "Reviews"),
    (SurfaceId::Calendar, "calendar", "Calendar"),
    (SurfaceId::Peers, "peers", "Peers"),
    (SurfaceId::Artifacts, "artifacts", "Artifacts"),
    (SurfaceId::Settings, "settings", "Settings"),
    (SurfaceId::Web, "web", "Browser"),
    (SurfaceId::Data, "data", "Data"),
];
pub(crate) fn configure_rail(world: &mut World, ordered: &[(String, bool)]) {
    let Some(host) = world.resource::<SurfaceHost>() else {
        return;
    };
    let tiles = host.tiles;
    let rail = host.rail;
    let active = host.active;
    let mut order = Vec::new();
    for (id, visible) in ordered {
        if let Some((surface, _, _)) = DESTINATIONS.iter().find(|(_, key, _)| key == id) {
            let tile = tiles[surface.index()];
            if *visible || *surface == SurfaceId::Settings {
                world.remove::<Hidden>(tile);
                if !order.contains(&tile) {
                    order.push(tile);
                }
            } else {
                world.insert(tile, Hidden);
                if *surface == active {
                    select(
                        world,
                        if *surface == SurfaceId::Chat {
                            SurfaceId::Workspace
                        } else {
                            SurfaceId::Chat
                        },
                    );
                    // Composition/dirty guards can defer a remote visibility change.
                    // Never strand the active view without its navigation affordance.
                    if self::active(world) == *surface {
                        world.remove::<Hidden>(tile);
                    }
                }
            }
        }
    }
    // Unknown/unsupported entries remain in the daemon document, not this rail.
    if let Some(children) = world.get_mut::<Children>(rail) {
        let existing = children.list.clone();
        let mut destinations: Vec<_> = existing
            .iter()
            .copied()
            .filter(|e| tiles.contains(e))
            .collect();
        destinations.sort_by_key(|e| order.iter().position(|v| v == e).unwrap_or(usize::MAX));
        let mut iter = destinations.into_iter();
        children.list = existing
            .into_iter()
            .map(|e| {
                if tiles.contains(&e) {
                    iter.next().unwrap()
                } else {
                    e
                }
            })
            .collect();
    }
    settings_to_foot(world);
}
/// A destination's retained root.
pub fn root(world: &World, surface: SurfaceId) -> Option<Entity> {
    world
        .resource::<SurfaceHost>()
        .map(|h| h.roots[surface.index()])
}
pub(crate) fn bot_chat_host(world: &World) -> Entity {
    world.resource::<SurfaceHost>().unwrap().bot_chat
}
/// Action context is the focused content, never the navigation destination.
pub fn effective(world: &World) -> SurfaceId {
    if active(world) == SurfaceId::Workspace {
        crate::multiplexer::focused_surface(world).unwrap_or(SurfaceId::Workspace)
    } else {
        active(world)
    }
}
/// The destination rail, once mounted.
pub fn rail(world: &World) -> Option<Entity> {
    world.resource::<SurfaceHost>().map(|h| h.footer_host)
}
pub(crate) fn rail_destinations(world: &World) -> Option<Entity> {
    world.resource::<SurfaceHost>().map(|h| h.rail)
}
pub fn active(world: &World) -> SurfaceId {
    world
        .resource::<SurfaceHost>()
        .map(|h| h.active)
        .unwrap_or(SurfaceId::Chat)
}
pub(crate) fn descendant(world: &World, mut entity: Entity, root: Entity) -> bool {
    for _ in 0..128 {
        if entity == root {
            return true;
        }
        let Some(parent) = world.get::<Parent>(entity) else {
            return false;
        };
        entity = parent.entity;
    }
    false
}
pub fn remember_focus(world: &mut World) {
    let Some(host) = world.resource::<SurfaceHost>() else {
        return;
    };
    let index = host.active.index();
    let root = host.roots[index];
    if let Some(entity) = world.resource::<Focus>().and_then(|f| f.entity) {
        if descendant(world, entity, root) {
            world.resource_mut::<SurfaceHost>().unwrap().focus[index] = Some(entity);
        }
    }
}
pub fn select(world: &mut World, target: SurfaceId) {
    let Some(host) = world.resource::<SurfaceHost>() else {
        return;
    };
    if target == host.active {
        return;
    }
    let composing = match host.active {
        SurfaceId::Chat | SurfaceId::Bots => {
            let doc = world.resource::<crate::ui::Model>().unwrap().document_id();
            world
                .resource::<editing::SourceDocuments>()
                .and_then(|d| d.get(doc))
                .is_some_and(|d| d.is_composing())
        }
        SurfaceId::Notes => !crate::notes::can_deactivate(world),
        SurfaceId::Code => !crate::code::can_deactivate(world),
        SurfaceId::Create => !crate::create::can_deactivate(world),
        SurfaceId::Reviews => false,
        SurfaceId::Calendar => !crate::calendar::can_deactivate(world),
        SurfaceId::Peers => !crate::peers::can_deactivate(world),
        SurfaceId::Settings => !crate::settings::can_deactivate(world),
        SurfaceId::Artifacts => crate::artifacts::composing(world),
        SurfaceId::Terminal | SurfaceId::Web | SurfaceId::Profile | SurfaceId::Data => false,
        SurfaceId::Workspace => !crate::multiplexer::can_deactivate(world),
    };
    if composing {
        return;
    }
    crate::multiplexer::leaving(world, target);
    remember_focus(world);
    let host = world.resource::<SurfaceHost>().unwrap();
    let roots = host.roots;
    let restore = host.focus[target.index()];
    for (index, root) in roots.iter().enumerate() {
        if index == target.index() {
            world.remove::<Hidden>(*root);
        } else {
            world.insert(*root, Hidden);
        }
    }
    world.resource_mut::<SurfaceHost>().unwrap().active = target;
    // Clear focus from the now-hidden editor, but preserve its document, undo,
    // selection and scroll. Do not leave chat shortcuts armed on another screen.
    let focus = restore.filter(|e| {
        world.get::<Layout>(*e).is_some() && descendant(world, *e, roots[target.index()])
    });
    world.resource_mut::<Focus>().unwrap().entity = focus;
    match target {
        SurfaceId::Chat => crate::ui::activate_normal_chat(world),
        SurfaceId::Notes => crate::notes::activate(world),
        SurfaceId::Code => crate::code::activate(world),
        SurfaceId::Create => crate::create::activate(world),
        SurfaceId::Reviews => crate::reviews::activate(world),
        SurfaceId::Calendar => crate::calendar::activate(world),
        SurfaceId::Peers => crate::peers::activate(world),
        SurfaceId::Settings => crate::settings::activate(world),
        SurfaceId::Artifacts => crate::artifacts::activate(world),
        SurfaceId::Terminal => crate::terminal::activate(world),
        SurfaceId::Workspace => crate::multiplexer::activate(world),
        SurfaceId::Profile => crate::profile::activate(world),
        SurfaceId::Data => crate::data::activate(world),
        SurfaceId::Bots | SurfaceId::Web => {}
    }
    frame_wake(world).wake();
}
pub fn action(world: &mut World, intent: &HostIntent) -> bool {
    let target = match intent {
        HostIntent::Command(CHAT) => SurfaceId::Chat,
        HostIntent::Command(NOTES) => SurfaceId::Notes,
        HostIntent::Command(CODE) => SurfaceId::Code,
        HostIntent::Command(CREATE) => SurfaceId::Create,
        HostIntent::Command(REVIEWS) => SurfaceId::Reviews,
        HostIntent::Command(CALENDAR) => SurfaceId::Calendar,
        HostIntent::Command(PEERS) => SurfaceId::Peers,
        HostIntent::Command(SETTINGS) => SurfaceId::Settings,
        HostIntent::Command(ARTIFACTS) => SurfaceId::Artifacts,
        HostIntent::Command(TERMINAL) => SurfaceId::Terminal,
        HostIntent::Command(WORKSPACE) => SurfaceId::Workspace,
        HostIntent::Command(WEB) => SurfaceId::Web,
        HostIntent::Command(DATA) => SurfaceId::Data,
        HostIntent::Command(crate::profile::OPEN) => SurfaceId::Profile,
        _ => return false,
    };
    select(world, target);
    true
}
pub fn chat_width(world: &World) -> f32 {
    let width = world
        .resource::<Viewport>()
        .map(|v| v.width)
        .unwrap_or(1200.);
    if world.resource::<SurfaceHost>().is_some() {
        (width - RAIL_WIDTH - 2. * crate::ui::chrome::FRAME_MARGIN).max(0.)
    } else {
        width
    }
}
/// Late app-owned chrome preserves RNDR's keyboard focus and hover treatment.
pub fn chrome(world: &mut World) {
    let Some(host) = world.resource::<SurfaceHost>() else {
        return;
    };
    let active = if host.active == SurfaceId::Chat && crate::bots::has_active_identity(world) {
        SURFACE_COUNT // The bot owns this selection; don't also highlight general Chat.
    } else {
        host.active.index()
    };
    let tiles = host.tiles;
    let buttons = host.buttons;
    let icons = host.icons;
    let icon_keys = host.icon_keys;
    let px = (NAV_ICON
        * world
            .resource::<Viewport>()
            .copied()
            .unwrap_or_default()
            .pixels_per_point())
    .ceil()
    .clamp(NAV_ICON, 320.) as u32;
    let hover = world
        .resource::<Input>()
        .and_then(|input| hit_test(world, input.pointer.position[0], input.pointer.position[1]));
    // The footer stays still. Show the destination scrollbar when the
    // pointer is in the list, or when the keyboard is navigating it.
    let rail = host.rail;
    let marker = host.marker;
    let over_list = hover.is_some_and(|e| descendant(world, e, rail));
    let focused_list = world
        .resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| descendant(world, e, rail));
    if !over_list && !focused_list {
        world.remove::<ScrollIndicator>(rail);
    }
    let theme = world.resource::<UiTheme>().cloned().unwrap_or_default();
    let nav = world
        .resource::<crate::theme::NavigationColors>()
        .copied()
        .unwrap_or_else(|| crate::theme::NavigationColors::from_theme(&theme));
    world.get_mut::<UiStyle>(marker).unwrap().background = Some(UiColor::Explicit(nav.selected));
    let curve = crate::native_style::anim::QUICK;
    let touched = world
        .resource::<Input>()
        .is_some_and(|i| i.pointer.pressed || !i.keys.is_empty() || i.key.is_some());
    if touched {
        world.resource_mut::<SurfaceHost>().unwrap().interacted = true;
    }
    place_marker(world, active);
    for i in 0..SURFACE_COUNT {
        let pressed = interaction_pressed(world, buttons[i].root);
        let hovered = hover.is_some_and(|e| descendant(world, e, buttons[i].root));
        // At rest a tile is clear, so the selection pill behind it shows.
        let background = if pressed && theme.contrast == Contrast::High {
            Token::Text.into()
        } else if pressed {
            Token::ControlPressed.into()
        } else if hovered {
            Token::ControlHover.into()
        } else if i == active && i == SurfaceId::Settings.index() {
            UiColor::Explicit(nav.selected)
        } else {
            UiColor::Explicit(Color::TRANSPARENT)
        };
        // Style only the tile and inner face/border. The canonical root/gap
        // still owns keyboard focus, release activation and cancellation.
        let face = world.get::<Parent>(buttons[i].label).unwrap().entity;
        let border = world.get::<Parent>(face).unwrap().entity;
        let color = background.resolve(&theme);
        for entity in [tiles[i], border, face] {
            world.insert(
                entity,
                UiStyle {
                    background: Some(background),
                    ..Default::default()
                },
            );
            if world.get::<Color>(entity).is_none() {
                world.insert(entity, color);
            }
            motion::animate_color(world, entity, motion::ColorProp::Fill, color, curve);
        }
        let ink = if pressed && theme.contrast == Contrast::High {
            UiColor::Token(Token::Canvas)
        } else if i == active {
            UiColor::Explicit(nav.icon)
        } else if hovered || pressed {
            crate::native_style::text().into()
        } else {
            crate::native_style::secondary().into()
        };
        world.insert(
            buttons[i].label,
            UiStyle {
                foreground: Some(ink),
                ..Default::default()
            },
        );
        // Controls refresh their visible scalar during theme resolution. Clear
        // only its paint text here; the root's name/focus/activation stay native.
        world
            .get_mut::<Label>(buttons[i].label)
            .unwrap()
            .text
            .clear();
        let color = ink.resolve(&theme);
        let rgba =
            [color.r, color.g, color.b, color.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
        let filled = i == active;
        if icon_keys[i] != Some((px, rgba, filled)) {
            let raster = nav_raster(i, px, rgba, filled);
            let id = nav_image_id(i, px, rgba, filled);
            rndr_render::load_rgba(world, id, raster.width, raster.height, raster.rgba)
                .expect("valid bundled nav raster");
            world.get_mut::<ImageView>(icons[i]).unwrap().image = id;
            world.resource_mut::<SurfaceHost>().unwrap().icon_keys[i] = Some((px, rgba, filled));
        }
        debug_assert!(world.has::<ImageView>(icons[i]));
        if let Some(semantics) = world.get_mut::<Semantics>(buttons[i].root) {
            semantics.description = if i == active {
                "Current workspace"
            } else {
                "Open workspace; other work stays open"
            }
            .into();
        }
    }
}

/// Slide the selection pill to the current destination's tile, or hide it
/// when no tile is current (a bot holds the selection) or the tile is not
/// shown. It slides only when the person moves to another destination: its
/// first placement, a destination chosen before they have pressed or typed
/// anything, and the same tile moving as the rail reflows, all snap.
fn place_marker(world: &mut World, active: usize) {
    let host = world.resource::<SurfaceHost>().unwrap();
    let (marker, at, interacted) = (host.marker, host.marker_at, host.interacted);
    let holder = world.get::<Parent>(marker).map(|p| p.entity);
    let target = host.tiles.get(active).copied().and_then(|tile| {
        if active == SurfaceId::Settings.index() || world.has::<Hidden>(tile) {
            return None;
        }
        let (tile, base) = (world.get::<Rect>(tile)?, world.get::<Rect>(holder?)?);
        Some(tile.y - base.y)
    });
    let Some(y) = target else {
        world.insert(marker, Hidden);
        world.resource_mut::<SurfaceHost>().unwrap().marker_at = None;
        return;
    };
    world.remove::<Hidden>(marker);
    if at == Some((active, y)) {
        return;
    }
    match at {
        Some((from, _)) if from != active && interacted => {
            motion::animate(
                world,
                marker,
                motion::Prop::Y,
                y,
                crate::native_style::anim::MOVE,
            );
        }
        _ => motion::set(world, marker, motion::Prop::Y, y),
    }
    world.resource_mut::<SurfaceHost>().unwrap().marker_at = Some((active, y));
}

// The GPU caches textures by identity, so appearance and DPI variants need
// distinct IDs (re-uploading changed pixels under the same ID stays stale).
fn nav_image_id(index: usize, px: u32, rgba: [u8; 4], filled: bool) -> u64 {
    0x5355_0000_0000_0000
        | ((filled as u64) << 46)
        | ((index as u64) << 42)
        | ((px as u64) << 32)
        | u32::from_be_bytes(rgba) as u64
}
fn nav_raster(index: usize, px: u32, rgba: [u8; 4], filled: bool) -> rndr_render::Raster {
    let source = if filled {
        [
            include_str!("nav_icons/message-circle-filled.svg"),
            include_str!("nav_icons/book-filled.svg"),
            include_str!("nav_icons/code-filled.svg"),
            include_str!("nav_icons/pen-tool-filled.svg"),
            include_str!("nav_icons/reviews-filled.svg"),
            include_str!("nav_icons/calendar-filled.svg"),
            include_str!("nav_icons/users-filled.svg"),
            include_str!("nav_icons/settings-filled.svg"),
            include_str!("nav_icons/artifacts-filled.svg"),
            include_str!("nav_icons/terminal-filled.svg"),
            include_str!("nav_icons/workspace-filled.svg"),
            include_str!("nav_icons/globe-filled.svg"),
            include_str!("nav_icons/database-filled.svg"),
        ][index]
    } else {
        [
            include_str!("nav_icons/message-circle.svg"),
            include_str!("nav_icons/book.svg"),
            include_str!("nav_icons/code.svg"),
            include_str!("nav_icons/pen-tool.svg"),
            include_str!("nav_icons/reviews.svg"),
            include_str!("nav_icons/calendar.svg"),
            include_str!("nav_icons/users.svg"),
            include_str!("nav_icons/settings.svg"),
            include_str!("nav_icons/artifacts.svg"),
            include_str!("nav_icons/terminal.svg"),
            include_str!("nav_icons/workspace.svg"),
            include_str!("nav_icons/globe.svg"),
            include_str!("nav_icons/database.svg"),
        ][index]
    };
    let color = format!("#{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2]);
    let mut svg = source.replace("currentColor", &color);
    let root_end = svg
        .find("<svg")
        .and_then(|i| svg[i..].find('>').map(|j| i + j + 1))
        .unwrap();
    svg.insert_str(
        root_end,
        &format!("<g opacity=\"{}\">", rgba[3] as f32 / 255.),
    );
    svg = svg.replace("</svg>", "</g></svg>");
    rndr_render::decode_svg(svg.as_bytes(), px, px).expect("valid bundled nav SVG")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app() -> App {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport {
            width: 1200.,
            height: 850.,
            ..Default::default()
        });
        app.update();
        app
    }
    fn frames(app: &mut App, clock: &ManualClock, n: usize) {
        for _ in 0..n {
            clock.advance(std::time::Duration::from_millis(16));
            app.update();
        }
    }
    fn pointer(app: &mut App, point: [f32; 2], pressed: bool, released: bool) {
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = point;
        input.pointer.press_at = pressed.then_some(point);
        input.pointer.button = PointerButton::Left;
        input.pointer.pressed = pressed;
        input.pointer.down = pressed;
        input.pointer.released = released;
    }
    #[test]
    fn active_nav_alone_is_solid_and_uses_the_theme_accent() {
        let mut app = app();
        for contrast in [Contrast::Standard, Contrast::High] {
            app.world_mut().resource_mut::<UiTheme>().unwrap().contrast = contrast;
            for surface in [
                SurfaceId::Chat,
                SurfaceId::Notes,
                SurfaceId::Code,
                SurfaceId::Create,
                SurfaceId::Reviews,
                SurfaceId::Calendar,
                SurfaceId::Peers,
                SurfaceId::Settings,
                SurfaceId::Artifacts,
                SurfaceId::Terminal,
            ] {
                select(app.world_mut(), surface);
                for _ in 0..3 {
                    app.update();
                }
                let host = app.world().resource::<SurfaceHost>().unwrap();
                for i in 0..SURFACE_COUNT {
                    let (px, rgba, filled) = host.icon_keys[i].unwrap();
                    assert_eq!(filled, i == surface.index());
                    if filled {
                        let color = app
                            .world()
                            .resource::<crate::theme::NavigationColors>()
                            .unwrap()
                            .icon;
                        assert_eq!(
                            rgba,
                            [color.r, color.g, color.b, color.a]
                                .map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
                        );
                    }
                    assert_eq!(
                        app.world().get::<ImageView>(host.icons[i]).unwrap().image,
                        nav_image_id(i, px, rgba, filled)
                    );
                }
            }
        }
    }
    #[test]
    fn solid_nav_geometry_and_texture_identity_are_distinct_even_with_equal_colors() {
        for i in 0..SURFACE_COUNT {
            for px in [20, 30, 40, 60] {
                let color = [80, 160, 240, 255];
                let outline = nav_raster(i, px, color, false);
                let solid = nav_raster(i, px, color, true);
                assert_ne!(outline.rgba, solid.rgba, "surface {i}");
                assert_ne!(
                    nav_image_id(i, px, color, false),
                    nav_image_id(i, px, color, true)
                );
                let ink = |r: &rndr_render::Raster| {
                    r.rgba.chunks_exact(4).map(|p| p[3] as u64).sum::<u64>()
                };
                assert!(
                    ink(&solid) > ink(&outline),
                    "solid surface {i} must have more ink"
                );
                let translucent = nav_raster(i, px, [80, 160, 240, 80], true);
                assert!(translucent.rgba.chunks_exact(4).all(|p| p[3] <= 80));
            }
        }
    }
    #[test]
    #[ignore = "Solid/outline companion atlas visual acceptance"]
    fn solid_nav_atlas_visual_acceptance() {
        let mut atlas = image::RgbaImage::from_pixel(720, 160, image::Rgba([28, 30, 35, 255]));
        for i in 0..SURFACE_COUNT {
            for (row, filled) in [false, true].into_iter().enumerate() {
                let color = if filled {
                    [100, 160, 255, 255]
                } else {
                    [185, 190, 200, 255]
                };
                let r = nav_raster(i, 40, color, filled);
                let icon = image::RgbaImage::from_raw(r.width, r.height, r.rgba).unwrap();
                image::imageops::overlay(
                    &mut atlas,
                    &icon,
                    i as i64 * 72 + 16,
                    row as i64 * 72 + 16,
                );
            }
        }
        std::fs::create_dir_all("verification").unwrap();
        atlas
            .save("verification/native-nav-solid-atlas.png")
            .unwrap();
    }
    #[test]
    fn short_window_scrolls_destinations_above_the_fixed_footer() {
        let mut app = app();
        app.world_mut().insert_resource(Viewport::new(760., 540.));
        for _ in 0..6 {
            app.update();
        }
        let w = app.world();
        let host = w.resource::<SurfaceHost>().unwrap();
        let rail = host.rail;
        let settings = host.tiles[SurfaceId::Settings.index()];
        let plus = w
            .query::<Semantics>()
            .into_iter()
            .find(|(e, s)| s.name.as_deref() == Some("Customize navigation") && w.has::<Button>(*e))
            .unwrap()
            .0;
        let list = *w.get::<Rect>(rail).unwrap();
        let add = *w.get::<Rect>(plus).unwrap();
        let foot = *w.get::<Rect>(settings).unwrap();
        assert!(list.y + list.h <= add.y && add.y + add.h <= foot.y);
        assert!(foot.y + foot.h <= 540. - crate::ui::chrome::FRAME_MARGIN);
        let scroll = w.get::<Scroll>(rail).unwrap();
        assert!(scroll.content[1] > list.h);
        let last = *children_of(w, rail).last().unwrap();
        let distance = scroll.content[1];
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = [list.x + list.w / 2., list.y + 20.];
        input.scroll = [0., -distance];
        app.update();
        let w = app.world();
        let end = w.get::<Rect>(last).unwrap();
        assert!(end.y >= list.y && end.y + end.h <= list.y + list.h + 1.);
        assert_eq!(*w.get::<Rect>(settings).unwrap(), foot);
        assert_eq!(*w.get::<Rect>(plus).unwrap(), add);
    }

    #[test]
    fn nav_icons_are_centered_in_compact_targets() {
        let mut app = app();
        for width in [1200., 760.] {
            app.world_mut().insert_resource(Viewport::new(width, 650.));
            for _ in 0..5 {
                app.update();
            }
            let w = app.world();
            let host = w.resource::<SurfaceHost>().unwrap();
            let rail_order = children_of(w, host.rail);
            assert_eq!(rail_order[0], host.tiles[SurfaceId::Workspace.index()]);
            let home = w.get::<Rect>(rail_order[0]).unwrap();
            let chat = w.get::<Rect>(host.tiles[SurfaceId::Chat.index()]).unwrap();
            assert!(
                home.y < chat.y,
                "Workspace must be the first nav destination"
            );
            for (i, button) in host.buttons.iter().enumerate() {
                let tile = w.get::<Rect>(host.tiles[i]).unwrap();
                let rect = w.get::<Rect>(button.root).unwrap();
                let label = w.get::<Rect>(button.label).unwrap();
                let style = w.get::<TextStyle>(button.label).unwrap();
                assert_eq!(style.size, NAV_ICON);
                assert_eq!(style.align, TextAlign::Center);
                assert_eq!(rect.w, NAV_TARGET);
                assert_eq!(rect.h, NAV_TARGET);
                assert!(
                    (rect.x + rect.w / 2.
                        - w.get::<Rect>(host.footer_host).unwrap().x
                        - RAIL_WIDTH / 2.)
                        .abs()
                        < 1.
                );
                assert!((label.x + label.w / 2. - tile.x - tile.w / 2.).abs() < 1.);
                assert!(
                    (label.y + label.h / 2. - tile.y - tile.h / 2.).abs() < 1.,
                    "{tile:?} {label:?}"
                );
                assert!(w.has::<Focusable>(button.root));
                assert_eq!(
                    w.get::<Semantics>(button.root).unwrap().name.as_deref(),
                    Some(
                        [
                            "Chat",
                            "Notes",
                            "Code",
                            "Create",
                            "Reviews",
                            "Calendar",
                            "Peers",
                            "Settings",
                            "Artifacts",
                            "Terminal",
                            "Workspace",
                            "Browser",
                            "Data"
                        ][i]
                    )
                );
                let icon = w.get::<Rect>(host.icons[i]).unwrap();
                assert_eq!((icon.w, icon.h), (NAV_ICON, NAV_ICON));
                assert!((icon.x + icon.w / 2. - tile.x - tile.w / 2.).abs() < 1.);
                assert!((icon.y + icon.h / 2. - tile.y - tile.h / 2.).abs() < 1.);
                assert!(w.get::<Label>(button.label).unwrap().text.is_empty());
                assert_eq!(
                    children_of(w, host.tiles[i]),
                    vec![button.root],
                    "no extra selection marker"
                );
            }
        }
    }
    #[test]
    fn nav_svg_raster_tracks_dpi_and_appearance_without_glyph_upscaling() {
        let mut app = app();
        let mut previous = None;
        for scale in [1., 1.5, 2., 3.] {
            app.world_mut().resource_mut::<Viewport>().unwrap().scale = scale;
            app.update();
            let host = app.world().resource::<SurfaceHost>().unwrap();
            for i in 0..SURFACE_COUNT {
                let (px, rgba, filled) = host.icon_keys[i].unwrap();
                assert_eq!(px, (NAV_ICON * scale).ceil() as u32);
                let raster = nav_raster(i, px, rgba, filled);
                assert_eq!((raster.width, raster.height), (px, px));
                assert!(
                    raster.rgba.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255),
                    "anti-aliased edges"
                );
                assert_eq!(
                    app.world().get::<ImageView>(host.icons[i]).unwrap().image,
                    nav_image_id(i, px, rgba, filled)
                );
            }
            let id = app.world().get::<ImageView>(host.icons[0]).unwrap().image;
            assert_ne!(previous, Some(id));
            previous = Some(id);
        }
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(true),
                ..Default::default()
            },
        );
        app.update();
        let before = app.world().resource::<SurfaceHost>().unwrap().icon_keys;
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(false),
                ..Default::default()
            },
        );
        app.update();
        assert_ne!(
            before,
            app.world().resource::<SurfaceHost>().unwrap().icon_keys
        );
        let light = app.world().resource::<SurfaceHost>().unwrap().icon_keys;
        app.update();
        assert_eq!(
            light,
            app.world().resource::<SurfaceHost>().unwrap().icon_keys,
            "unchanged frames reuse cached rasters"
        );
    }
    #[test]
    fn nav_release_cancel_hover_transition_and_keyboard_activation() {
        let mut app = app();
        let clock = ManualClock::handle();
        app.set_clock(clock.clone());
        frames(&mut app, &clock, 20);
        let host = app.world().resource::<SurfaceHost>().unwrap();
        let button = host.buttons[1];
        let rect = *app.world().get::<Rect>(button.root).unwrap();
        let point = [rect.x + rect.w / 2., rect.y + rect.h / 2.];
        let face = app.world().get::<Parent>(button.label).unwrap().entity;
        let idle = motion::color_value(app.world(), face, motion::ColorProp::Fill).unwrap();
        pointer(&mut app, point, false, false);
        frames(&mut app, &clock, 1);
        assert!(motion::is_animating(app.world(), face));
        frames(&mut app, &clock, 12);
        let hover = motion::color_value(app.world(), face, motion::ColorProp::Fill).unwrap();
        assert_ne!(idle, hover);
        pointer(&mut app, point, true, false);
        frames(&mut app, &clock, 1);
        assert_eq!(
            active(app.world()),
            SurfaceId::Chat,
            "press must not navigate"
        );
        pointer(&mut app, [500., 400.], false, true);
        frames(&mut app, &clock, 2);
        assert_eq!(
            active(app.world()),
            SurfaceId::Chat,
            "release outside cancels"
        );
        pointer(&mut app, point, true, false);
        frames(&mut app, &clock, 1);
        pointer(&mut app, point, false, true);
        frames(&mut app, &clock, 2);
        assert_eq!(active(app.world()), SurfaceId::Notes);
        pointer(&mut app, [500., 400.], false, false);
        let chat = app.world().resource::<SurfaceHost>().unwrap().buttons[0].root;
        request_focus(app.world_mut(), chat);
        app.world_mut().resource_mut::<Input>().unwrap().key = Some(Key::Enter);
        frames(&mut app, &clock, 1);
        app.world_mut().resource_mut::<Input>().unwrap().key = None;
        frames(&mut app, &clock, 1);
        assert_eq!(active(app.world()), SurfaceId::Chat);
    }
    fn marker_y(app: &App) -> f32 {
        let host = app.world().resource::<SurfaceHost>().unwrap();
        let rail = app.world().get::<Rect>(host.rail).unwrap().y;
        app.world().get::<Rect>(host.marker).unwrap().y - rail
            + app
                .world()
                .get::<Transform>(host.marker)
                .map_or(0., |t| t.translate[1])
    }
    fn tile_y(app: &App, surface: SurfaceId) -> f32 {
        let host = app.world().resource::<SurfaceHost>().unwrap();
        let rail = app.world().get::<Rect>(host.rail).unwrap().y;
        app.world()
            .get::<Rect>(host.tiles[surface.index()])
            .unwrap()
            .y
            - rail
    }
    #[test]
    fn the_selection_pill_slides_to_the_current_destination() {
        let mut app = app();
        let clock = ManualClock::handle();
        app.set_clock(clock.clone());
        frames(&mut app, &clock, 3);
        let marker = app.world().resource::<SurfaceHost>().unwrap().marker;
        assert!(!app.world().has::<Hidden>(marker));
        assert_eq!(
            marker_y(&app),
            tile_y(&app, SurfaceId::Chat),
            "placed, not slid"
        );
        // Chosen in code before anyone has touched the app: it snaps.
        select(app.world_mut(), SurfaceId::Notes);
        frames(&mut app, &clock, 1);
        assert!((marker_y(&app) - tile_y(&app, SurfaceId::Notes)).abs() < 0.5);
        select(app.world_mut(), SurfaceId::Chat);
        frames(&mut app, &clock, 1);
        // A click on Calendar slides it there.
        let button = app.world().resource::<SurfaceHost>().unwrap().buttons
            [SurfaceId::Calendar.index()]
        .root;
        let rect = *app.world().get::<Rect>(button).unwrap();
        let point = [rect.x + rect.w / 2., rect.y + rect.h / 2.];
        pointer(&mut app, point, true, false);
        frames(&mut app, &clock, 1);
        pointer(&mut app, point, false, true);
        frames(&mut app, &clock, 1);
        pointer(&mut app, [500., 400.], false, false);
        assert_eq!(active(app.world()), SurfaceId::Calendar);
        frames(&mut app, &clock, 2);
        let (from, to) = (
            tile_y(&app, SurfaceId::Chat),
            tile_y(&app, SurfaceId::Calendar),
        );
        let mid = marker_y(&app);
        assert!(mid > from && mid < to, "on its way: {from} < {mid} < {to}");
        frames(&mut app, &clock, 60);
        assert!((marker_y(&app) - to).abs() < 0.5, "settled on the tile");
        // Under reduced motion it jumps.
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                reduced_motion: true,
                ..Default::default()
            },
        );
        select(app.world_mut(), SurfaceId::Notes);
        frames(&mut app, &clock, 2);
        assert!((marker_y(&app) - tile_y(&app, SurfaceId::Notes)).abs() < 0.5);
        // A resting tile is clear so the pill shows through it.
        let tile = app.world().resource::<SurfaceHost>().unwrap().tiles[SurfaceId::Notes.index()];
        match app.world().get::<UiStyle>(tile).unwrap().background {
            Some(UiColor::Explicit(c)) => assert_eq!(c.a, 0.),
            other => panic!("resting tile fill {other:?}"),
        }
    }
    #[test]
    fn nav_reduced_motion_disables_press_scaling_but_keeps_feedback() {
        let mut app = app();
        let clock = ManualClock::handle();
        app.set_clock(clock.clone());
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                reduced_motion: true,
                ..Default::default()
            },
        );
        frames(&mut app, &clock, 20);
        let button = app.world().resource::<SurfaceHost>().unwrap().buttons[1];
        let rect = *app.world().get::<Rect>(button.root).unwrap();
        let point = [rect.x + rect.w / 2., rect.y + rect.h / 2.];
        pointer(&mut app, point, true, false);
        frames(&mut app, &clock, 12);
        let transform = app
            .world()
            .get::<Transform>(button.root)
            .copied()
            .unwrap_or_default();
        assert_eq!(transform.scale, [1., 1.]);
        assert_eq!(*app.world().get::<Rect>(button.root).unwrap(), rect);
        let face = app.world().get::<Parent>(button.label).unwrap().entity;
        assert_eq!(
            app.world().get::<UiStyle>(face).unwrap().background,
            Some(Token::ControlPressed.into())
        );
        assert_eq!(active(app.world()), SurfaceId::Chat);
        pointer(&mut app, point, false, true);
        frames(&mut app, &clock, 2);
        assert_eq!(active(app.world()), SurfaceId::Notes);
    }
    #[test]
    #[ignore = "Navigation rail interaction GPU acceptance"]
    fn nav_polish_visual_acceptance() {
        use std::sync::Arc;
        let mut app = app();
        let clock = ManualClock::handle();
        app.set_clock(clock.clone());
        app.world_mut()
            .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
        let mut exporter = rndr_render::Exporter::new().unwrap();
        for (width, height, scale, dark, suffix) in [
            (1200, 850, 1., true, "wide"),
            (760, 650, 1., true, "narrow"),
            (1200, 850, 1., false, "light"),
            (760, 650, 2., true, "retina"),
            (760, 650, 1.5, false, "fractional"),
        ] {
            publish_system_appearance(
                app.world_mut(),
                SystemAppearance {
                    dark: Some(dark),
                    ..Default::default()
                },
            );
            app.world_mut().insert_resource(Viewport {
                width: width as f32,
                height: height as f32,
                scale,
                ..Default::default()
            });
            frames(&mut app, &clock, 20);
            let host = app.world().resource::<SurfaceHost>().unwrap();
            let rect = *app.world().get::<Rect>(host.buttons[1].root).unwrap();
            let point = [rect.x + rect.w / 2., rect.y + rect.h / 2.];
            for state in ["rest", "hover", "press", "selected"] {
                match state {
                    "rest" => pointer(&mut app, [500., 400.], false, false),
                    "hover" => pointer(&mut app, point, false, false),
                    "press" => pointer(&mut app, point, true, false),
                    _ => pointer(&mut app, point, false, true),
                }
                frames(&mut app, &clock, 20);
                let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                    exporter
                        .render_frame(
                            Some(world),
                            frame,
                            (width as f32 * scale) as u32,
                            (height as f32 * scale) as u32,
                            scale,
                        )
                        .unwrap()
                });
                image::save_buffer(
                    format!("verification/native-nav-{suffix}-{state}.png"),
                    &image.rgba,
                    image.width,
                    image.height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            select(app.world_mut(), SurfaceId::Chat);
        }
    }
    #[test]
    fn surface_switch_retains_chat_document_and_clears_hidden_focus() {
        let mut app = app();
        let doc = app
            .world()
            .resource::<crate::ui::Model>()
            .unwrap()
            .document_id();
        let d = app
            .world_mut()
            .resource_mut::<editing::SourceDocuments>()
            .unwrap()
            .get_mut(doc)
            .unwrap();
        d.reload(d.revision(), "unsent chat draft").unwrap();
        let roots = app.world().resource::<SurfaceHost>().unwrap().roots;
        let entity = panel(app.world_mut(), roots[0], Layout::column());
        app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(entity);
        select(app.world_mut(), SurfaceId::Notes);
        assert_eq!(active(app.world()), SurfaceId::Notes);
        assert!(app.world().get::<Hidden>(roots[0]).is_some());
        assert!(app.world().resource::<Focus>().unwrap().entity.is_none());
        for _ in 0..4 {
            app.update();
        }
        select(app.world_mut(), SurfaceId::Chat);
        assert_eq!(
            app.world().resource::<Focus>().unwrap().entity,
            Some(entity)
        );
        assert_eq!(
            app.world()
                .resource::<editing::SourceDocuments>()
                .unwrap()
                .get(doc)
                .unwrap()
                .text()
                .to_string(),
            "unsent chat draft"
        );
        assert_eq!(
            app.world()
                .resource::<crate::ui::Model>()
                .unwrap()
                .document_id(),
            doc
        );
    }
    #[test]
    fn three_way_switch_has_one_visible_root_and_restores_each_surface_focus() {
        let mut app = app();
        let roots = app.world().resource::<SurfaceHost>().unwrap().roots;
        let chat_focus = panel(app.world_mut(), roots[0], Layout::column());
        let notes_focus = panel(app.world_mut(), roots[1], Layout::column());
        let code_focus = panel(app.world_mut(), roots[2], Layout::column());
        app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(chat_focus);
        select(app.world_mut(), SurfaceId::Notes);
        app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(notes_focus);
        select(app.world_mut(), SurfaceId::Code);
        app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(code_focus);
        for (target, expected_focus) in [
            (SurfaceId::Chat, chat_focus),
            (SurfaceId::Notes, notes_focus),
            (SurfaceId::Code, code_focus),
            (SurfaceId::Notes, notes_focus),
            (SurfaceId::Chat, chat_focus),
        ] {
            select(app.world_mut(), target);
            assert_eq!(
                app.world().resource::<Focus>().unwrap().entity,
                Some(expected_focus)
            );
            for (index, root) in roots.iter().enumerate() {
                assert_eq!(app.world().has::<Hidden>(*root), index != target.index());
            }
            app.update();
            assert_eq!(active(app.world()), target);
        }
    }
    #[test]
    fn code_fetch_is_lazy_and_returning_does_not_restart_it() {
        let mut app = app();
        assert!(crate::code::take_commands(app.world_mut()).is_empty());
        select(app.world_mut(), SurfaceId::Code);
        assert!(!crate::code::take_commands(app.world_mut()).is_empty());
        select(app.world_mut(), SurfaceId::Notes);
        select(app.world_mut(), SurfaceId::Code);
        assert!(crate::code::take_commands(app.world_mut()).is_empty());
    }
    #[test]
    fn destination_visibility_is_controlled_only_by_navigation_preferences() {
        let mut app = app();
        let host = app.world().resource::<SurfaceHost>().unwrap();
        for tile in host.tiles {
            let expected = if tile == host.tiles[SurfaceId::Settings.index()] {
                host.footer_host
            } else {
                host.rail
            };
            assert_eq!(app.world().get::<Parent>(tile).unwrap().entity, expected);
            assert!(!app.world().has::<Hidden>(tile));
        }
        select(app.world_mut(), SurfaceId::Notes);
        configure_rail(
            app.world_mut(),
            &[("notes".into(), false), ("code".into(), true)],
        );
        let host = app.world().resource::<SurfaceHost>().unwrap();
        assert!(
            app.world()
                .has::<Hidden>(host.tiles[SurfaceId::Notes.index()])
        );
        assert!(
            !app.world()
                .has::<Hidden>(host.tiles[SurfaceId::Code.index()])
        );
    }
    #[test]
    fn rail_is_fixed_width_and_does_not_fetch_notes_until_selected() {
        let mut app = app();
        assert!(crate::notes::drain_commands(app.world_mut()).is_empty());
        assert_eq!(
            chat_width(app.world()),
            1200. - RAIL_WIDTH - 2. * crate::ui::chrome::FRAME_MARGIN
        );
        select(app.world_mut(), SurfaceId::Notes);
        let commands = crate::notes::drain_commands(app.world_mut());
        assert!(!commands.is_empty());
        select(app.world_mut(), SurfaceId::Chat);
        select(app.world_mut(), SurfaceId::Notes);
        assert!(crate::notes::drain_commands(app.world_mut()).is_empty());
    }
}
