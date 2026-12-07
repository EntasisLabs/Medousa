//! App-owned window band. RNDR owns native traffic lights, dragging, caption
//! actions, resizing, tab semantics and drag/drop; no simulated macOS buttons.
//!
//! Each destination frames its header and body together. The transparent
//! window band supplies controls over that frame. Home draws its own pane
//! headers there when the platform provides native caption controls.
use super::*;
use rndr_ui::tabs::TabStripHandle;

pub const HEIGHT: f32 = 48.;
// Fallback reservation through the rightmost macOS traffic light.
const MAC_CONTROL_INSET: f32 = 86.;
const NAV_TITLE_CONTROL_GAP: f32 = 16.;
/// Titlebar tabs: slim chips, as medousa-home draws them.
const TAB_HEIGHT: f32 = 28.;
const TAB_TEXT: f32 = 13.;
const TAB_ICON: f32 = 14.;
const TAB_CLOSE: f32 = 12.;
const TAB_CLOSE_BOX: f32 = 16.;
/// RNDR's narrowest tab, below which the strip scrolls.
const TAB_MIN: f32 = 96.;
pub(crate) struct BandStrip(pub(crate) TabStripHandle);
impl Component for BandStrip {}
/// A tab whose icon carries a colour of its own.
pub(crate) struct TabTone(pub(crate) Color);
impl Component for TabTone {}
/// A pane tree that runs to the window's top edge and seats its own headers
/// in the titlebar row, as the navigation sidebars do. Where it is shown, the
/// band shrinks to the traffic lights and sidebar toggle so it never covers
/// those headers.
pub(crate) struct RisesIntoTitlebar;
impl Component for RisesIntoTitlebar {}
struct Chrome {
    main: Entity,
    navigation: Entity,
    nav_header: Entity,
    nav_title: Entity,
    band: Entity,
    side: Entity,
    more: Entity,
    leading: Entity,
    chat: Entity,
    tabs: Entity,
    fallback: Entity,
    destination: Entity,
    /// Tab rows in the titlebar: Notes, Code, Artifacts, Terminal, Browser.
    documents: [Entity; 5],
    caption: Entity,
}

pub fn mount(world: &mut World, root: Entity) -> Entity {
    let nav_header = container(
        world,
        Some(root),
        Layout {
            width: Size::Px(0.),
            height: Size::Px(HEADER_HEIGHT),
            ..Layout::row()
        },
    );
    world.insert(
        nav_header,
        Absolute {
            top: Some(FRAME_MARGIN),
            left: Some(0.),
            ..Default::default()
        },
    );
    world.insert(
        nav_header,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    world.insert(nav_header, WindowDrag);
    world.insert(nav_header, Hidden);
    let nav_title = text(world, nav_header, "", Typography::Emphasis).unwrap();
    world.get_mut::<Label>(nav_title).unwrap().overflow = TextOverflow::Ellipsis;
    world.get_mut::<Layout>(nav_title).unwrap().width = Size::Fill;
    let band = container(
        world,
        Some(root),
        Layout {
            width: Size::Fill,
            height: Size::Px(HEADER_HEIGHT),
            gap: 8.,
            padding: 6.,
            ..Layout::row()
        },
    );
    world.insert(band, WindowDrag);
    world.insert(
        band,
        Absolute {
            left: Some(0.),
            top: Some(FRAME_MARGIN),
            right: Some(0.),
            bottom: None,
        },
    );
    world.insert(
        band,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    // The leading segment runs edge to edge so navigation reaches the top.
    world.insert(
        band,
        Padding {
            right: 6.,
            ..Padding::default()
        },
    );
    // Reserves the traffic lights and whatever navigation runs beneath them,
    // so the band's controls start where the content pane does.
    let leading = container(
        world,
        Some(band),
        Layout {
            width: Size::Px(crate::surfaces::RAIL_WIDTH),
            height: Size::Fill,
            ..Layout::row()
        },
    );
    // Non-chat destinations' sidebar toggle, where chat keeps its own.
    let side = button(world, band, SURFACE_SIDEBAR, "Sidebar", true).root;
    let chat = container(
        world,
        Some(band),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 6.,
            ..Layout::row()
        },
    );
    world.insert(
        chat,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    button(world, chat, SIDEBAR, "Chats", true);
    let tabs = container(
        world,
        Some(chat),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 8.,
            ..Layout::row()
        },
    );
    world.insert(
        tabs,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let fallback = text(world, tabs, "New conversation", Typography::Emphasis).unwrap();
    world.get_mut::<Layout>(fallback).unwrap().width = Size::Fill;
    button(world, chat, NEW, "New chat", true);
    let more = button(world, chat, CONVERSATION_MENU, "Conversation", true).root;
    let destination = text(world, band, "Notes", Typography::Emphasis).unwrap();
    world.get_mut::<Layout>(destination).unwrap().width = Size::Fill;
    let documents = std::array::from_fn(|_| {
        container(
            world,
            Some(band),
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                ..Layout::row()
            },
        )
    });
    let caption = container(
        world,
        Some(band),
        Layout {
            width: Size::Hug,
            height: Size::Fill,
            gap: 2.,
            ..Layout::row()
        },
    );
    world.insert(
        caption,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    for (index, kind, icon, name) in [
        (0, WindowButton::Minimize, Icon::Minus, "Minimize window"),
        (
            1,
            WindowButton::Maximize,
            Icon::Square,
            "Maximize or restore window",
        ),
        (2, WindowButton::Close, Icon::X, "Close window"),
    ] {
        let props = ButtonProps::new(name, HostIntent::Command(0x5749_0000 + index));
        let h = controls::IconButton::icon(
            world,
            caption,
            UiId(0x5749_0000 + index),
            icon,
            name,
            props,
        )
        .unwrap();
        world.get_mut::<Layout>(h.root).unwrap().width = Size::Px(36.);
        world.get_mut::<LabelBox>(h.label).unwrap().inset_x = 0.;
        world.insert(h.root, kind);
        world.insert(h.root, ActivationHandler(caption_action));
    }
    // The shell paints one navigation card below the operating row. Both the
    // rail and the resizable sidebar draw over it, with no seam between them.
    let shell = container(
        world,
        Some(root),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    // Keep the window fill on the painted layer so quiet controls in the
    // foreground can rest transparently on the card below them.
    let backdrop = container(
        world,
        Some(shell),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    visual::plane(world, backdrop, visual::navigation());
    world.insert(backdrop, IgnorePointer);
    crate::shell_appearance::art(world, backdrop, false);
    let main = container(
        world,
        Some(backdrop),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    style_frame(world, main);
    world.insert(main, Absolute::fill(FRAME_MARGIN));
    let navigation = container(
        world,
        Some(main),
        Layout {
            width: Size::Px(crate::surfaces::RAIL_WIDTH),
            height: Size::Fill,
            ..Layout::column()
        },
    );
    world.insert(
        navigation,
        Absolute {
            left: Some(FRAME_MARGIN),
            top: Some(HEADER_HEIGHT),
            bottom: Some(FRAME_MARGIN),
            ..Default::default()
        },
    );
    visual::surface_filled(world, navigation, visual::Surface::Card, Token::Raised);
    world.insert(navigation, IgnorePointer);
    let body = container(
        world,
        Some(shell),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    world.insert(
        body,
        Absolute {
            left: Some(2. * FRAME_MARGIN),
            right: Some(0.),
            top: Some(FRAME_MARGIN),
            bottom: Some(2. * FRAME_MARGIN),
        },
    );
    world.insert_resource(Chrome {
        main,
        navigation,
        nav_header,
        nav_title,
        band,
        side,
        more,
        leading,
        chat,
        tabs,
        fallback,
        destination,
        documents,
        caption,
    });
    body
}
/// The open conversation's ⋯ button, which its menu hangs from.
pub(crate) fn conversation_button(world: &World) -> Option<Entity> {
    world.resource::<Chrome>().map(|c| c.more)
}
/// The window band, for overlays that hang from it.
pub(crate) fn band(world: &World) -> Option<Entity> {
    world.resource::<Chrome>().map(|c| c.band)
}
fn caption_action(world: &mut World, entity: Entity) {
    let action = match world.get::<WindowButton>(entity) {
        Some(WindowButton::Minimize) => WindowAction::Minimize,
        Some(WindowButton::Maximize) => WindowAction::ToggleMaximize,
        Some(WindowButton::Close) => WindowAction::Close,
        None => return,
    };
    request_window_action(world, action);
}
fn show(world: &mut World, entity: Entity, visible: bool) {
    if visible != world.has::<Hidden>(entity) {
        return;
    }
    if visible {
        world.remove::<Hidden>(entity);
    } else {
        world.insert(entity, Hidden);
    }
}
/// Bars live in a stable window-owned host, never in a disposable route view.
/// Their RNDR strip/body identity and drop-target relationships are unchanged.
pub(super) fn begin_tabs(world: &mut World) {
    let host = world.resource::<Chrome>().unwrap().tabs;
    for child in children_of(world, host) {
        world.insert(child, Hidden);
    }
    let fallback = world.resource::<Chrome>().unwrap().fallback;
    world.remove::<Hidden>(fallback);
}
pub(super) fn place_tabs(world: &mut World, strip: TabStripHandle) {
    let bar = world.get::<Parent>(strip.scroll).unwrap().entity;
    let state = world.resource::<Chrome>().unwrap();
    let host = state.tabs;
    let fallback = state.fallback;
    set_parent(world, bar, host);
    world.insert(bar, BandStrip(strip));
    world.remove::<Hidden>(bar);
    world.insert(fallback, Hidden);
    *world.get_mut::<Layout>(bar).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Fill,
        gap: 4.,
        ..Layout::row()
    };
    world.insert(bar, WindowDrag);
    // Scroll/overflow stay RNDR-owned. Only the surrounding geometry changes.
    world.get_mut::<Layout>(strip.scroll).unwrap().height = Size::Px(32.);
    world.insert(strip.scroll, Color::rgba(0., 0., 0., 0.));
    world.insert(strip.scroll, ResolvedColor);
    world.insert(bar, Color::rgba(0., 0., 0., 0.));
    world.insert(bar, ResolvedColor);
}
/// Artifacts use the titlebar for their single document toolbar, not a tab row.
pub(crate) fn artifact_toolbar_host(world: &World) -> Option<Entity> {
    world.resource::<Chrome>().map(|state| state.documents[2])
}

/// Keep the strip root in its surface for event identity; only its bar moves.
/// Standalone editor fixtures without a window host retain the local tab row.
pub(crate) fn clear_document_tabs(world: &mut World, notes: bool) {
    let Some(state) = world.resource::<Chrome>() else {
        return;
    };
    let host = state.documents[if notes { 0 } else { 1 }];
    for bar in children_of(world, host) {
        world.insert(bar, Hidden);
    }
}

pub(crate) fn document_tabs(world: &mut World, strip: TabStripHandle, notes: bool) {
    place_document_tabs(world, strip, if notes { 0 } else { 1 });
}
pub(crate) fn terminal_tabs(world: &mut World, strip: TabStripHandle) {
    place_document_tabs(world, strip, 3);
}
/// The browser's tabs, up in the titlebar. False without a window host.
pub(crate) fn browser_tabs(world: &mut World, strip: TabStripHandle) -> bool {
    if world.resource::<Chrome>().is_none() {
        return false;
    }
    place_document_tabs(world, strip, 4);
    true
}
/// Gives the browser's tab row back to its own view, as a Workspace pane
/// has no titlebar of its own. `row` is the height its strip had there.
pub(crate) fn return_browser_tabs(world: &mut World, strip: TabStripHandle, row: f32) {
    let bar = world.get::<Parent>(strip.scroll).unwrap().entity;
    if world.get::<Parent>(bar).map(|p| p.entity) == Some(strip.root) {
        return;
    }
    set_parent(world, bar, strip.root);
    world.remove::<BandStrip>(bar);
    world.remove::<WindowDrag>(bar);
    world.remove::<Hidden>(strip.root);
    if let Some(parent) = world.get::<Parent>(strip.root).map(|p| p.entity) {
        world.get_mut::<Layout>(parent).unwrap().height = Size::Px(row);
    }
}
/// The shrunken band's last layout while a rising pane tree is shown: what
/// that tree's top-left header must leave clear.
pub(crate) fn titlebar_overlay(world: &World) -> Option<Rect> {
    let chrome = world.resource::<Chrome>()?;
    // Only the traffic-light reservation remains over a rising tree.
    world
        .get::<Layout>(chrome.band)
        .filter(|l| l.width == Size::Hug)
        .and(world.get::<Rect>(chrome.leading).copied())
        .filter(|r| r.w > 0.)
}
pub(crate) fn clear_terminal_tabs(world: &mut World) {
    if let Some(host) = world.resource::<Chrome>().map(|s| s.documents[3]) {
        for bar in children_of(world, host) {
            world.insert(bar, Hidden);
        }
    }
}
pub(crate) fn reset_terminal_tabs(world: &mut World) {
    if let Some(host) = world.resource::<Chrome>().map(|s| s.documents[3]) {
        for bar in children_of(world, host) {
            despawn(world, bar);
        }
    }
}
fn place_document_tabs(world: &mut World, strip: TabStripHandle, index: usize) {
    let Some(state) = world.resource::<Chrome>() else {
        return;
    };
    let host = state.documents[index];
    let bar = world.get::<Parent>(strip.scroll).unwrap().entity;
    set_parent(world, bar, host);
    // RNDR resets a strip to its own height when the theme changes; it stays
    // on the titlebar's centre line either way.
    world.insert(host, Align::center());
    world.remove::<Hidden>(bar);
    world.insert(bar, BandStrip(strip));
    *world.get_mut::<Layout>(bar).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Fill,
        gap: 4.,
        ..Layout::row()
    };
    world.insert(bar, WindowDrag);
    visual::transparent_plane(world, bar);
    world.get_mut::<Layout>(strip.scroll).unwrap().height = Size::Px(32.);
    world.insert(strip.scroll, Color::rgba(0., 0., 0., 0.));
    world.insert(strip.scroll, ResolvedColor);
    world.insert(strip.root, Hidden);
    if let Some(parent) = world.get::<Parent>(strip.root).map(|p| p.entity) {
        world.get_mut::<Layout>(parent).unwrap().height = Size::Px(0.);
    }
}

pub(super) fn pane_commands(world: &mut World, multiple: bool, split: bool) {
    let host = world.resource::<Chrome>().unwrap().tabs;
    for bar in children_of(world, host) {
        if world.has::<Hidden>(bar) || world.has::<Label>(bar) {
            continue;
        }
        let a = button(world, bar, 40, "Split", multiple && !split);
        let b = button(world, bar, 41, "Join", split);
        show(world, a.root, !split);
        show(world, b.root, split);
    }
}

/// One continuous surface for the titlebar and the destination below it.
pub(crate) const FRAME_MARGIN: f32 = 8.;
pub(crate) const HEADER_HEIGHT: f32 = HEIGHT - FRAME_MARGIN;

struct FrameSlot {
    surface: Entity,
    body: Entity,
}
impl Component for FrameSlot {}

/// Wrap the destination at mount time. Its body can be a scroller, split,
/// or retained route. The outer slot stays in the same position in its row.
pub(crate) fn frame_body(world: &mut World, body: Entity) {
    if world.resource::<Chrome>().is_none() {
        visual::surface(world, body, visual::Surface::Content);
        return;
    }
    visual::transparent_plane(world, body);
    let parent = world.get::<Parent>(body).unwrap().entity;
    let index = children_of(world, parent)
        .iter()
        .position(|e| *e == body)
        .unwrap();
    let fill = Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::column()
    };
    let slot = container(world, Some(parent), fill);
    world.insert(
        slot,
        Padding {
            left: FRAME_MARGIN,
            right: FRAME_MARGIN,
            ..Default::default()
        },
    );
    let surface = container(world, Some(slot), fill);
    // The shell draws the full-window card. This slot just keeps the
    // destination and its header aligned beside navigation.
    let radius = world
        .get::<Radius>(world.resource::<Chrome>().unwrap().main)
        .unwrap()
        .0;
    world.insert(
        surface,
        ClipRounded {
            corners: [0., radius, radius, 0.],
            feather: 0.,
        },
    );
    set_parent(world, body, surface);
    let siblings = &mut world.get_mut::<Children>(parent).unwrap().list;
    siblings.retain(|e| *e != slot);
    siblings.insert(index, slot);
    world.insert(slot, FrameSlot { surface, body });
}

fn style_frame(world: &mut World, surface: Entity) {
    visual::surface(world, surface, visual::Surface::Card);
    let radius = world.get::<Radius>(surface).unwrap().0;
    world.insert(surface, ClipRounded::radius(radius));
}

/// Mount a sibling inside the workspace's outer margins. Both surfaces
/// start at the titlebar and share the same bottom edge.
pub(crate) fn mount_frame_panel(world: &mut World, body: Entity, width: f32) -> Entity {
    let slot = world
        .query::<FrameSlot>()
        .into_iter()
        .find(|(_, s)| s.body == body)
        .map(|(e, _)| e)
        .expect("framed workspace body");
    let layout = world.get_mut::<Layout>(slot).unwrap();
    layout.axis = Axis::Row;
    layout.gap = FRAME_MARGIN;
    let panel = container(
        world,
        Some(slot),
        Layout {
            width: Size::Px(width),
            height: Size::Fill,
            ..Layout::column()
        },
    );
    style_frame(world, panel);
    world.insert(panel, crate::shell_appearance::ContentPanel);
    world.insert(panel, Hidden);
    panel
}

fn layout_frames(world: &mut World, rising: bool) -> Option<f32> {
    let mut left = None;
    for slot in world.entities_with::<FrameSlot>() {
        let FrameSlot { surface, body } = *world.get::<FrameSlot>(slot).unwrap();
        show(world, slot, !world.has::<Hidden>(body));
        if world.get::<Rect>(surface).is_some_and(|r| r.w > 0.) {
            let mut ancestor = slot;
            while !world.has::<Hidden>(ancestor) {
                let Some(parent) = world.get::<Parent>(ancestor) else {
                    left = world.get::<Rect>(surface).map(|r| r.x);
                    break;
                };
                ancestor = parent.entity;
            }
        }
        let header = if rising && world.has::<RisesIntoTitlebar>(body) {
            0.
        } else {
            HEADER_HEIGHT
        };
        let padding = Padding {
            top: header,
            ..Padding::default()
        };
        if world.get::<Padding>(surface) != Some(&padding) {
            world.insert(surface, padding);
        }
    }
    for sidebar in world
        .entities_with::<visual::DocumentSidebar>()
        .into_iter()
        .chain(world.entities_with::<visual::SidebarPane>())
    {
        // Chat's sash owns the width, so inset its leading pane. Document
        // sidebars own their width directly. Compact Peers uses its list as content.
        let chat = world.resource::<Ui>().map(|ui| ui.sidebar) == Some(sidebar);
        let pane = if chat {
            world.get::<Parent>(sidebar).unwrap().entity
        } else {
            sidebar
        };
        let parent = world.get::<Parent>(pane).unwrap().entity;
        let inline = !chat && world.get::<Layout>(pane).unwrap().width == Size::Fill;
        if inline {
            world.get_mut::<Layout>(pane).unwrap().height = Size::Fill;
            world.remove::<AlignSelf>(pane);
        } else if let Some(h) = world.get::<Rect>(parent).map(|r| r.h) {
            world.get_mut::<Layout>(pane).unwrap().height = Size::Px((h - HEADER_HEIGHT).max(0.));
            world.insert(pane, AlignSelf(Items::End));
        }
    }
    left
}

pub fn polish(world: &mut World) {
    let Some(state) = world.resource::<Chrome>() else {
        return;
    };
    let (leading, chat, destination, caption, tabs) = (
        state.leading,
        state.chat,
        state.destination,
        state.caption,
        state.tabs,
    );
    let frame = world
        .resource::<WindowChrome>()
        .copied()
        .unwrap_or_default();
    // Headless captures reserve the expected macOS controls but never draw fakes.
    let native = if cfg!(target_os = "macos") && !frame.draws_controls {
        frame.leading.max(MAC_CONTROL_INSET)
    } else {
        frame.leading
    };
    // Native window controls stay in the main titlebar above navigation.
    let band = world.resource::<Chrome>().unwrap().band;
    // Drawn caption buttons sit at the band's far end, so only a band without
    // them can shrink away from a rising pane tree.
    let rising = crate::surfaces::active(world) == crate::surfaces::SurfaceId::Workspace
        && !frame.draws_controls;
    let content_left =
        layout_frames(world, rising).unwrap_or(crate::surfaces::RAIL_WIDTH + 3. * FRAME_MARGIN);
    let chrome = world.resource::<Chrome>().unwrap();
    let (main, navigation) = (chrome.main, chrome.navigation);
    let width = Size::Px((content_left - 3. * FRAME_MARGIN).max(crate::surfaces::RAIL_WIDTH));
    if let Some(colors) = world.resource::<crate::theme::NavigationColors>().copied() {
        crate::shell_appearance::paint(world, main, navigation, colors.panel);
    }
    let layout = world.get_mut::<Layout>(navigation).unwrap();
    if layout.width != width {
        layout.width = width;
        frame_wake(world).wake();
    }
    let active = crate::surfaces::active(world);
    let destination_name = match active {
        crate::surfaces::SurfaceId::Profile => "You",
        _ => crate::surfaces::DESTINATIONS
            .iter()
            .find(|(id, _, _)| *id == active)
            .map_or("Bot chat", |(_, _, name)| *name),
    };
    let nav_name = match active {
        crate::surfaces::SurfaceId::Chat => "Chats",
        crate::surfaces::SurfaceId::Code => "Explorer",
        _ => destination_name,
    };
    let bot_pill = crate::bots::pill_visible(world);
    // The sidebar and its header share the measured content edge, including
    // during a resize. Leave the operating system its traffic-light space.
    let title_left =
        (native + NAV_TITLE_CONTROL_GAP).max(crate::surfaces::RAIL_WIDTH + 3. * FRAME_MARGIN);
    let title_width = (content_left - FRAME_MARGIN - title_left).max(0.);
    let toggle = active != crate::surfaces::SurfaceId::Chat && crate::sidebars::available(world);
    let expanded = title_width > 0. && (active == crate::surfaces::SurfaceId::Chat || toggle);
    let chrome = world.resource::<Chrome>().unwrap();
    let (nav_header, nav_title) = (chrome.nav_header, chrome.nav_title);
    show(world, nav_header, expanded);
    world.get_mut::<Absolute>(nav_header).unwrap().left = Some(title_left);
    world.get_mut::<Layout>(nav_header).unwrap().width = Size::Px(title_width);
    nav_name.clone_into(&mut world.get_mut::<Label>(nav_title).unwrap().text);
    let leading_inset = (native - content_left).max(0.);
    // Balance the traffic-light inset so the bot pill stays centered over chat.
    let right = (!rising).then_some(
        FRAME_MARGIN
            + crate::bots::profile_header_inset(world)
            + if bot_pill { leading_inset } else { 0. },
    );
    if let Some(pin) = world.get_mut::<Absolute>(band) {
        if pin.left != Some(content_left) {
            pin.left = Some(content_left);
        }
        if pin.right != right {
            pin.right = right;
        }
    }
    let width = if rising { Size::Hug } else { Size::Fill };
    if world.get::<Layout>(band).is_some_and(|l| l.width != width) {
        world.get_mut::<Layout>(band).unwrap().width = width;
    }
    world.get_mut::<Layout>(leading).unwrap().width = Size::Px(leading_inset);
    show(world, caption, frame.draws_controls);
    show(world, chat, active == crate::surfaces::SurfaceId::Chat);
    let side = world.resource::<Chrome>().unwrap().side;
    // A rising pane tree carries its own toggle in its top-left header.
    show(world, side, toggle && !rising);
    let documents = world.resource::<Chrome>().unwrap().documents;
    let mut has_document = false;
    for (i, host) in documents.into_iter().enumerate() {
        let selected = active
            == match i {
                0 => crate::surfaces::SurfaceId::Notes,
                1 => crate::surfaces::SurfaceId::Code,
                2 => crate::surfaces::SurfaceId::Artifacts,
                3 => crate::surfaces::SurfaceId::Terminal,
                _ => crate::surfaces::SurfaceId::Web,
            };
        let populated = children_of(world, host)
            .iter()
            .any(|e| !world.has::<Hidden>(*e));
        show(world, host, selected && populated);
        has_document |= selected && populated;
    }
    show(
        world,
        destination,
        // Workspace supplies its own pane title in the content column.
        active != crate::surfaces::SurfaceId::Chat
            && active != crate::surfaces::SurfaceId::Workspace
            && !bot_pill
            && !has_document,
    );
    world.get_mut::<Label>(destination).unwrap().text =
        if expanded { "" } else { destination_name }.into();
    let mut bars: Vec<_> = [tabs, documents[0], documents[1], documents[3], documents[4]]
        .into_iter()
        .flat_map(|host| children_of(world, host))
        .collect();
    if active == crate::surfaces::SurfaceId::Workspace {
        bars.extend(crate::multiplexer::tab_bars(world));
    }
    for bar in bars.clone() {
        let Some(strip) = world.get::<BandStrip>(bar).map(|s| s.0) else {
            continue;
        };
        let count = children_of(world, strip.list)
            .iter()
            .filter(|e| world.has::<Tab>(**e))
            .count();
        // Decide against the space WITHOUT overflow chrome, avoiding a visibility
        // feedback loop when a lone tab fits but the three extra buttons do not.
        let required = count as f32 * TAB_MIN + count.saturating_sub(1) as f32 * 4.;
        let overflow = world.get::<Rect>(bar).is_some_and(|r| required > r.w - 48.);
        for control in [
            strip.scroll_back(world),
            strip.scroll_forward(world),
            strip.overflow_button(world),
        ]
        .into_iter()
        .flatten()
        {
            show(world, control, overflow);
        }
    }
    let mut stack = bars;
    let focus = world.resource::<Focus>().and_then(|f| f.entity);
    let pointer = world
        .resource::<Input>()
        .map(|i| i.pointer.position)
        .unwrap_or([-1., -1.]);
    while let Some(entity) = stack.pop() {
        stack.extend(children_of(world, entity));
        if let Some(tab) = world.get::<Tab>(entity).copied() {
            let selected = world
                .get::<Parent>(entity)
                .and_then(|p| world.get::<Tabs>(p.entity))
                .is_some_and(|t| t.selected == tab.id);
            let hovered = world.get::<Rect>(entity).is_some_and(|r| {
                pointer[0] >= r.x
                    && pointer[0] < r.x + r.w
                    && pointer[1] >= r.y
                    && pointer[1] < r.y + r.h
            });
            let pressed = hovered && world.resource::<Input>().is_some_and(|i| i.pointer.down);
            // Quiet chips, as medousa-home's titlebar tabs: the open tab is a
            // soft neutral plane, the others are bare text until hovered.
            let token = if pressed {
                Token::ControlPressed
            } else if selected {
                Token::Raised
            } else if hovered {
                Token::ControlHover
            } else {
                visual::canvas()
            };
            let fill = visual::color(world, token);
            world.insert(
                entity,
                if selected || hovered || pressed {
                    fill
                } else {
                    Color::rgba(0., 0., 0., 0.)
                },
            );
            world.insert(entity, Radius(visual::CONTROL_RADIUS));
            // Width stays RNDR's: sized to the title within its 96-200pt range.
            let layout = world.get_mut::<Layout>(entity).unwrap();
            layout.height = Size::Px(TAB_HEIGHT);
            layout.padding = 0.;
            layout.gap = 6.;
            world.insert(
                entity,
                Padding {
                    left: 10.,
                    right: 4.,
                    top: 0.,
                    bottom: 0.,
                },
            );
            world.insert(
                entity,
                Align {
                    items: Items::Center,
                    ..Default::default()
                },
            );
            let theme = world.resource::<UiTheme>().cloned().unwrap_or_default();
            let ink = visual::color(
                world,
                if selected || hovered {
                    visual::text()
                } else {
                    visual::secondary()
                },
            );
            let quiet = visual::color(world, visual::secondary());
            for child in children_of(world, entity) {
                if !world.has::<Label>(child) {
                    continue;
                }
                let glyph = world.get::<Label>(child).is_some_and(|l| {
                    let mut chars = l.text.chars();
                    matches!((chars.next(), chars.next()), (Some(ch), None) if rndr_core::is_icon_scalar(ch))
                });
                let mut style = theme.typography(Typography::Label);
                if world.has::<Button>(child) {
                    // Close: small, and only there when the tab is in play.
                    let shown = selected || hovered || focus == Some(child);
                    style.size = TAB_CLOSE;
                    style.line_height = Some(1.);
                    style.align = TextAlign::Center;
                    world.insert(child, Opacity(if shown { 1. } else { 0. }));
                    let label = world.get_mut::<Label>(child).unwrap();
                    label.color = Some(quiet);
                    label.overflow = TextOverflow::Visible;
                    // An even inset centres the glyph in its hover square.
                    let inset = (TAB_CLOSE_BOX - TAB_CLOSE) / 2.;
                    world.insert(
                        child,
                        LabelBox {
                            inset_x: inset,
                            inset_y: inset,
                            min_height: 0.,
                        },
                    );
                    let layout = world.get_mut::<Layout>(child).unwrap();
                    layout.width = Size::Px(TAB_CLOSE_BOX);
                    layout.height = Size::Px(TAB_CLOSE_BOX);
                    world.insert(child, Radius(4.));
                } else if glyph {
                    style.size = TAB_ICON;
                    style.line_height = Some(1.);
                    let tone = world.get::<TabTone>(entity).map_or(quiet, |t| t.0);
                    let label = world.get_mut::<Label>(child).unwrap();
                    label.color = Some(tone);
                    label.overflow = TextOverflow::Visible;
                    world.insert(
                        child,
                        LabelBox {
                            inset_x: 0.,
                            inset_y: 0.,
                            min_height: 0.,
                        },
                    );
                    let layout = world.get_mut::<Layout>(child).unwrap();
                    layout.width = Size::Px(TAB_ICON);
                    layout.height = Size::Px(TAB_ICON);
                } else {
                    style.size = TAB_TEXT;
                    world.insert(child, LabelBox::CONTENT);
                    world.get_mut::<Layout>(child).unwrap().height = Size::Hug;
                    world.get_mut::<Label>(child).unwrap().color = Some(ink);
                }
                world.insert(child, style);
            }
            // The selected plane is the cue; no underline beneath it.
            for child in children_of(world, entity) {
                if world.has::<Absolute>(child) && !world.has::<Label>(child) {
                    world.insert(child, Hidden);
                }
            }
            // RNDR's tab focus border stays authoritative.
            if focus != Some(entity) {
                world.remove::<Border>(entity);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destinations_share_one_frame_from_header_to_body() {
        use crate::surfaces::{DESTINATIONS, SurfaceId, select};
        let mut app = fixture();
        for (width, id) in [1200., 760.]
            .into_iter()
            .flat_map(|width| DESTINATIONS.into_iter().map(move |(id, _, _)| (width, id)))
        {
            app.world_mut().insert_resource(Viewport::new(width, 850.));
            select(app.world_mut(), id);
            for _ in 0..5 {
                app.update();
            }
            let w = app.world();
            let slots: Vec<_> = w
                .query::<FrameSlot>()
                .into_iter()
                .filter(|(slot, _)| visible(w, *slot))
                .collect();
            assert_eq!(slots.len(), 1, "{id:?}");
            let slot = slots[0].1;
            let surface = *w.get::<Rect>(slot.surface).unwrap();
            let body = *w.get::<Rect>(slot.body).unwrap();
            let band = *w.get::<Rect>(w.resource::<Chrome>().unwrap().band).unwrap();
            assert_eq!(surface.y, FRAME_MARGIN, "{id:?}");
            assert_eq!(surface.y + surface.h, 850. - 2. * FRAME_MARGIN, "{id:?}");
            assert_eq!(surface.x + surface.w, width - FRAME_MARGIN, "{id:?}");
            let nav = *w
                .get::<Rect>(w.resource::<Chrome>().unwrap().navigation)
                .unwrap();
            let main = *w.get::<Rect>(w.resource::<Chrome>().unwrap().main).unwrap();
            assert_eq!(
                (main.x, main.y, main.w, main.h),
                (
                    FRAME_MARGIN,
                    FRAME_MARGIN,
                    width - 2. * FRAME_MARGIN,
                    850. - 2. * FRAME_MARGIN
                )
            );
            assert_eq!((nav.x, nav.y), (main.x + FRAME_MARGIN, HEIGHT));
            assert_eq!(nav.y + nav.h, main.y + main.h - FRAME_MARGIN);
            assert_eq!(nav.x + nav.w + FRAME_MARGIN, surface.x, "{id:?}");
            assert_eq!(surface.x, body.x, "{id:?}");
            assert_eq!(surface.w, body.w, "{id:?}");
            assert!(w.has::<ClipRounded>(slot.surface));
            if id != SurfaceId::Workspace {
                assert_eq!(band.x, surface.x, "{id:?}");
                assert_eq!(body.y, band.y + band.h, "{id:?}");
            }
        }
    }
    fn fixture() -> App {
        let mut app = super::super::app();
        app.world_mut().insert_resource(Viewport::new(1200., 850.));
        for _ in 0..8 {
            app.update();
        }
        app
    }
    fn visible(world: &World, mut entity: Entity) -> bool {
        loop {
            if world.has::<Hidden>(entity) {
                return false;
            }
            let Some(p) = world.get::<Parent>(entity) else {
                return true;
            };
            entity = p.entity;
        }
    }
    #[test]
    fn titlebar_keeps_native_mac_controls_and_provides_frameless_captions() {
        let mut app = fixture();
        let config = app.world().resource::<WindowConfig>().unwrap().clone();
        assert_eq!(config.titlebar.unwrap().height, HEIGHT);
        assert!(config.decorations && !config.transparent);
        for controls in [false, true] {
            app.world_mut().insert_resource(WindowChrome {
                draws_controls: controls,
                ..Default::default()
            });
            for _ in 0..3 {
                app.update();
            }
            let w = app.world();
            let c = w.resource::<Chrome>().unwrap();
            assert_eq!(visible(w, c.caption), controls);
            assert_eq!(w.get::<Rect>(c.band).unwrap().h, HEADER_HEIGHT);
            let ui = w.resource::<Ui>().unwrap();
            let sidebar = *w.get::<Rect>(ui.sidebar).unwrap();
            assert!(w.get::<Rect>(c.band).unwrap().x >= sidebar.x + sidebar.w);
            if controls {
                for (button, _) in w.query::<WindowButton>() {
                    assert!(visible(w, button));
                    assert!(w.has::<Focusable>(button));
                    let rect = w.get::<Rect>(button).unwrap();
                    assert!(rect.x + rect.w <= 1200. && rect.y + rect.h <= HEIGHT);
                }
            }
        }
        for surface in [
            crate::surfaces::SurfaceId::Notes,
            crate::surfaces::SurfaceId::Code,
            crate::surfaces::SurfaceId::Chat,
        ] {
            crate::surfaces::select(app.world_mut(), surface);
            for _ in 0..3 {
                app.update();
            }
            let w = app.world();
            let c = w.resource::<Chrome>().unwrap();
            assert_eq!(
                visible(w, c.chat),
                surface == crate::surfaces::SurfaceId::Chat
            );
        }
    }
    #[test]
    fn open_sidebar_is_named_once_above_the_panel() {
        let mut app = fixture();
        let controls_end = 102.;
        app.world_mut().insert_resource(WindowChrome {
            leading: controls_end,
            ..Default::default()
        });
        for surface in [
            crate::surfaces::SurfaceId::Chat,
            crate::surfaces::SurfaceId::Notes,
            crate::surfaces::SurfaceId::Settings,
        ] {
            crate::surfaces::select(app.world_mut(), surface);
            for _ in 0..3 {
                app.update();
            }
            let w = app.world();
            let c = w.resource::<Chrome>().unwrap();
            // The band floats with no fill, so panes below show through it.
            assert!(
                w.get::<UiStyle>(c.band)
                    .and_then(|s| s.background)
                    .is_none()
            );
            let rail = crate::surfaces::rail(w).unwrap();
            assert_eq!(w.get::<Rect>(rail).unwrap().y, HEIGHT);
            // The rail and sidebar start at the same inset as the content frame.
            let sidebar = w
                .entities_with::<visual::SidebarPane>()
                .into_iter()
                .chain(w.entities_with::<visual::DocumentSidebar>())
                .filter(|&e| visible(w, e) && e != rail)
                .filter_map(|e| w.get::<Rect>(e).map(|r| (e, *r)))
                .find(|(_, r)| (r.x - crate::surfaces::RAIL_WIDTH - 2. * FRAME_MARGIN).abs() < 0.5)
                .expect("a pane beside the rail");
            assert_eq!(sidebar.1.y, HEIGHT, "{surface:?}");
            assert!(visible(w, c.nav_header));
            let header = *w.get::<Rect>(c.nav_header).unwrap();
            assert_eq!(header.y + header.h, sidebar.1.y);
            assert!(header.x >= sidebar.1.x);
            let title = w.get::<Rect>(c.nav_title).unwrap();
            assert_eq!(title.x - controls_end, NAV_TITLE_CONTROL_GAP);
            assert!(w.has::<WindowDrag>(c.nav_header));
            let name = w.get::<Label>(c.nav_title).unwrap().text.as_str();
            assert_eq!(
                name,
                match surface {
                    crate::surfaces::SurfaceId::Chat => "Chats",
                    crate::surfaces::SurfaceId::Notes => "Notes",
                    _ => "Settings",
                }
            );
            assert!(
                !w.query::<Label>()
                    .into_iter()
                    .any(|(entity, label)| label.text == name
                        && visible(w, entity)
                        && crate::surfaces::descendant(w, entity, sidebar.0))
            );
            let band = *w.get::<Rect>(c.band).unwrap();
            assert!(band.y + band.h <= sidebar.1.y, "{surface:?}");
        }
    }
    #[test]
    fn empty_band_drags_but_operating_controls_do_not() {
        let mut app = fixture();
        app.world_mut().insert_resource(WindowChrome::default());
        let band = app.world().resource::<Chrome>().unwrap().band;
        let r = *app.world().get::<Rect>(band).unwrap();
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = [r.x + r.w / 2., r.y + 2.];
        input.pointer.press_at = Some(input.pointer.position);
        input.pointer.pressed = true;
        input.pointer.button = PointerButton::Left;
        apply_window_chrome(app.world_mut());
        assert_eq!(
            take_window_actions(app.world_mut()),
            vec![WindowAction::Drag]
        );
        let chat = app.world().resource::<Chrome>().unwrap().chat;
        let control = children_of(app.world(), chat)[0];
        let r = *app.world().get::<Rect>(control).unwrap();
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = [r.x + r.w / 2., r.y + r.h / 2.];
        input.pointer.press_at = Some(input.pointer.position);
        input.pointer.pressed = true;
        apply_window_chrome(app.world_mut());
        assert!(take_window_actions(app.world_mut()).is_empty());
        // Keyboard activation reaches the exact same native caption action.
        let close = app
            .world()
            .query::<WindowButton>()
            .iter()
            .find(|(_, b)| **b == WindowButton::Close)
            .unwrap()
            .0;
        caption_action(app.world_mut(), close);
        assert_eq!(
            take_window_actions(app.world_mut()),
            vec![WindowAction::Close]
        );
    }
}
