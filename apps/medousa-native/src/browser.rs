//! Device-local browsing. No daemon credentials, artifact bridge or agent tools.
use crate::menus::Menu;
use rndr_core::*;
use rndr_ui::{
    Typography, UiId,
    controls::{Button, ButtonProps, ButtonVariant, HostIntent, IconButton},
    tabs::{
        TabId, TabSpec, TabStrip, TabStripEvent, TabStripEventKind, TabStripHandle, TabStripProps,
    },
};
use std::time::Duration;
#[path = "browser_memory.rs"]
mod memory;
use memory::Remembered;

const MAX_TABS: usize = 16;
/// Closed pages ⇧⌘T can bring back.
const CLOSED: usize = 20;
#[derive(Clone)]
struct Tab {
    id: u64,
    url: String,
    title: String,
    status: String,
    back: bool,
    forward: bool,
    loading: bool,
    /// Restored but not yet loaded: it loads when you first show it.
    asleep: bool,
    /// The last page of this tab kept in history.
    seen: String,
    /// Page zoom, 1 at actual size.
    zoom: f64,
}
impl Tab {
    fn new(id: u64) -> Self {
        Self {
            id,
            url: String::new(),
            title: "New tab".into(),
            status: "Enter an address or search the web".into(),
            back: false,
            forward: false,
            loading: false,
            asleep: false,
            seen: String::new(),
            zoom: 1.,
        }
    }
}
/// A suggestion under the address.
#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Go(String),
    Switch(u64),
}
#[derive(Clone)]
enum Command {
    Navigate(String),
    Back,
    Forward,
    Reload,
    Stop,
    /// Search the page for this text, backwards if asked.
    Find(String, bool),
    Zoom(f64),
}
#[derive(Clone)]
enum Action {
    New,
    Select(u64),
    Close(u64),
    Reload(u64),
    Duplicate(u64),
    /// The last closed tab, back where it was.
    Reopen,
    /// That closed tab, counting from the newest.
    ReopenAt(usize),
    /// Open a suggestion.
    Pick(usize),
    /// Open this page in the tab in front.
    Visit(String),
    /// Forget history and closed tabs.
    Forget,
    /// Start a chat about the page in front.
    Ask,
    /// The tab `n` places along, wrapping.
    Step(i32),
    /// The tab at this place; past the end, the last.
    Nth(usize),
    /// Show the find bar, with what it holds chosen.
    Find,
    /// The next match, or the one before.
    FindNext(bool),
    FindClose,
    /// Zoom the page in, out, or back to actual size.
    Zoom(i32),
    Go,
    Command(Command),
}
impl Component for Action {}
#[derive(Clone)]
struct State {
    /// The whole browser, which the Workspace can borrow for a pane.
    root: Entity,
    tabs: Vec<Tab>,
    active: u64,
    next: u64,
    tabs_root: Entity,
    address: Entity,
    viewport: Entity,
    status: Entity,
    /// The tab row, shown once there is more than one tab. In the Browser
    /// destination the tabs sit up in the titlebar instead.
    tabs_bar: Entity,
    strip: Option<TabStripHandle>,
    /// Padlock, warning or search mark at the start of the address.
    site: Entity,
    /// A thin track under the toolbar while the page loads, and its sweep.
    progress: Entity,
    sweep: Entity,
    /// Shown instead of the page on an empty tab, or while you edit the
    /// address: suggestions, or the pages you go back to.
    start: Entity,
    /// What the start view was last built from; it is rebuilt when this changes.
    start_key: String,
    /// The start view covers the page.
    shown: bool,
    /// The address's box, and the suggestions that drop down from it over
    /// the page while you type.
    field: Entity,
    drop: Entity,
    dropped: bool,
    /// What was typed in the address, kept while a suggestion has the keys.
    typed: String,
    /// The suggestions offered, and the one Enter takes.
    picks: Vec<Pick>,
    pick: usize,
    commands: Vec<(u64, Command)>,
    /// Pages closed, newest last, with the place each tab had.
    closed: Vec<(String, usize)>,
    dirty: bool,
    /// The address field had the keys last frame.
    editing: bool,
    /// The sweep is running.
    sweeping: bool,
    /// The find bar, its field and what it says about the search.
    find_bar: Entity,
    find: Entity,
    find_note: Entity,
    finding: bool,
    /// What the page was last searched for; a search that finds nothing
    /// says so.
    sought: String,
    missed: bool,
    /// Shows the page zoom when it is not actual size; choosing it resets.
    zoom: Entity,
}
fn row(w: &mut World, p: Entity, height: f32) -> Entity {
    let e = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(height),
        padding: 6.,
        gap: 6.,
        ..Layout::row()
    },));
    set_parent(w, e, p);
    e
}
fn button(w: &mut World, p: Entity, text: &str, action: Action, key: u64, width: f32) -> Entity {
    let mut props = ButtonProps::new(text, HostIntent::Command(key));
    props.variant = ButtonVariant::Quiet;
    props.name = Some(match &action {
        Action::New => "New browser tab".into(),
        Action::Ask => "Ask Medousa about this page".into(),
        Action::Close(_) => "Close browser tab".into(),
        Action::Go => "Navigate to address or search".into(),
        Action::Command(Command::Back) => "Back".into(),
        Action::Command(Command::Forward) => "Forward".into(),
        Action::Command(Command::Reload) => "Reload page".into(),
        Action::Command(Command::Stop) => "Stop loading".into(),
        Action::FindNext(false) => "Next match".into(),
        Action::FindNext(true) => "Previous match".into(),
        Action::FindClose => "Done finding".into(),
        Action::Zoom(_) => "Actual size".into(),
        _ => text.into(),
    });
    let icon = match &action {
        Action::New => Some(Icon::Plus),
        Action::Ask => Some(Icon::Sparkles),
        Action::Close(_) => Some(Icon::X),
        Action::Command(Command::Back) => Some(Icon::ChevronLeft),
        Action::Command(Command::Forward) => Some(Icon::ChevronRight),
        Action::Command(Command::Reload) => Some(Icon::RefreshCw),
        Action::Command(Command::Stop) => Some(Icon::X),
        Action::FindNext(false) => Some(Icon::ChevronDown),
        Action::FindNext(true) => Some(Icon::ChevronUp),
        Action::FindClose => Some(Icon::X),
        _ => None,
    };
    let handle = if let Some(icon) = icon {
        let name = props.name.clone().unwrap();
        let h = IconButton::icon(w, p, UiId(key), icon, &name, props).unwrap();
        // The hint names the key that does the same.
        let stroke = match &action {
            Action::New => Some(Keystroke::character('t')),
            Action::Ask => Some(Keystroke::character('a').shift()),
            Action::Command(Command::Back) => Some(Keystroke::character('[')),
            Action::Command(Command::Forward) => Some(Keystroke::character(']')),
            Action::Command(Command::Reload) => Some(Keystroke::character('r')),
            Action::Command(Command::Stop) => Some(Keystroke::character('.')),
            Action::FindNext(false) => Some(Keystroke::character('g')),
            Action::FindNext(true) => Some(Keystroke::character('g').shift()),
            _ => None,
        };
        let platform = w
            .resource::<Platform>()
            .copied()
            .unwrap_or_else(Platform::host);
        let hint = match stroke {
            Some(s) => format!("{name}  {}", s.primary().display(platform)),
            None => name,
        };
        let tip = crate::native_style::action_hint(w, h.root, &hint);
        // Beside the button, inside the bar, so the page stays up.
        w.insert(tip, PopupPlacement::Beside);
        h
    } else {
        Button::mount(w, p, UiId(key), props).unwrap()
    };
    let e = handle.root;
    let layout = w.get_mut::<Layout>(e).unwrap();
    layout.width = Size::Px(width);
    layout.height = Size::Fill;
    layout.padding = 0.;
    if let Some(label_box) = w.get_mut::<LabelBox>(handle.label) {
        label_box.inset_x = 2.;
        label_box.inset_y = 1.;
    }
    w.get_mut::<Label>(handle.label).unwrap().overflow = TextOverflow::Ellipsis;
    w.insert(e, action);
    w.insert(e, ActivationHandler(activate));
    e
}
pub fn mount(w: &mut World, parent: Entity) {
    let root = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::column()
    },));
    set_parent(w, root, parent);
    crate::ui::chrome::frame_body(w, root);
    // Tabs first, as in every browser; with one tab the row steps away.
    let tabs_bar = row(w, root, 44.);
    w.get_mut::<Layout>(tabs_bar).unwrap().padding = 4.;
    crate::native_style::plane(w, tabs_bar, crate::native_style::navigation());
    let tabs_root = row(w, tabs_bar, 36.);
    w.get_mut::<Layout>(tabs_root).unwrap().padding = 0.;
    w.get_mut::<Layout>(tabs_root).unwrap().gap = 4.;
    w.insert(tabs_root, Scroll::default());
    w.insert(tabs_root, Clip::default());
    let bar = row(w, root, 44.);
    w.get_mut::<Layout>(bar).unwrap().gap = 2.;
    w.insert(
        bar,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    crate::native_style::plane(w, bar, crate::native_style::navigation());
    button(w, bar, "←", Action::Command(Command::Back), 0x42520001, 32.);
    button(
        w,
        bar,
        "→",
        Action::Command(Command::Forward),
        0x42520002,
        32.,
    );
    // Reload and stop share one place: only one shows at a time.
    button(
        w,
        bar,
        "",
        Action::Command(Command::Reload),
        0x42520003,
        32.,
    );
    button(w, bar, "", Action::Command(Command::Stop), 0x42520004, 32.);
    let spacer = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(1.),
        ..Layout::row()
    },));
    set_parent(w, spacer, bar);
    let address_frame = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(FIELD_HEIGHT),
        gap: 2.,
        ..Layout::row()
    },));
    set_parent(w, address_frame, bar);
    w.insert(
        address_frame,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    crate::native_style::plane(w, address_frame, crate::native_style::raised());
    w.insert(address_frame, Radius(10.));
    w.insert(
        address_frame,
        crate::native_style::SemanticBorder(crate::native_style::stroke()),
    );
    let color = crate::native_style::color(w, crate::native_style::stroke());
    w.insert(address_frame, Border { color, width: 1. });
    // The mark sits centred in its own slot inside the box.
    let slot = w.spawn((Layout {
        width: Size::Px(32.),
        height: Size::Fill,
        ..Layout::column()
    },));
    set_parent(w, slot, address_frame);
    w.insert(
        slot,
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    );
    let site = w.spawn((
        Layout {
            width: Size::Px(SITE_MARK),
            height: Size::Px(SITE_MARK),
            ..Layout::column()
        },
        Label::new(Icon::Search.scalar().to_string()),
        LabelBox::CONTENT,
        crate::native_style::IconSize(SITE_MARK),
        rndr_ui::UiStyle {
            foreground: Some(crate::native_style::secondary().into()),
            ..Default::default()
        },
    ));
    set_parent(w, site, slot);
    let address = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            padding: 6.,
            ..Layout::row()
        },
        Label::new(""),
        TextField,
        Focusable,
        Placeholder::new("Search or enter address"),
        Semantics {
            name: Some("Browser address or search".into()),
            ..Default::default()
        },
    ));
    set_parent(w, address, address_frame);
    let theme = w
        .resource::<rndr_ui::UiTheme>()
        .cloned()
        .unwrap_or_default();
    w.insert(address, theme.typography(Typography::Label));
    let drop = suggestions_popup(w, address_frame);
    let zoom = button(w, address_frame, "100%", Action::Zoom(0), 0x42520009, 52.);
    w.insert(zoom, Hidden);
    w.insert(
        zoom,
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    );
    let spacer = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(1.),
        ..Layout::row()
    },));
    set_parent(w, spacer, bar);
    button(w, bar, "", Action::Ask, 0x42520005, 32.);
    button(w, bar, "", Action::New, 0x4252ffff, 32.);
    let (find_bar, find, find_note) = find_bar(w, root);
    // Loading: a short bar sweeps along a hairline track.
    let progress = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(2.),
        ..Layout::row()
    },));
    set_parent(w, progress, root);
    w.insert(progress, Clip::default());
    w.insert(progress, Hidden);
    let sweep = w.spawn((Layout {
        width: Size::Px(SWEEP),
        height: Size::Fill,
        ..Layout::row()
    },));
    set_parent(w, sweep, progress);
    crate::native_style::plane(w, sweep, rndr_ui::Token::Accent);
    w.insert(sweep, Radius(1.));
    crate::native_style::rule(w, root);
    let status = rndr_ui::text(w, root, "", Typography::Secondary).unwrap();
    w.insert(status, Hidden);
    let viewport = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::column()
    },));
    set_parent(w, viewport, root);
    let start = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::column()
    },));
    set_parent(w, start, viewport);
    let mut remembered = Remembered::default();
    remembered.start();
    w.insert_resource(remembered);
    w.insert_resource(State {
        root,
        tabs: vec![Tab::new(1)],
        active: 1,
        next: 2,
        tabs_root,
        address,
        viewport,
        status,
        tabs_bar,
        strip: None,
        site,
        progress,
        sweep,
        start,
        start_key: String::new(),
        shown: true,
        field: address_frame,
        drop,
        dropped: false,
        typed: String::new(),
        picks: Vec::new(),
        pick: 0,
        commands: Vec::new(),
        closed: Vec::new(),
        dirty: true,
        editing: false,
        sweeping: false,
        find_bar,
        find,
        find_note,
        finding: false,
        sought: String::new(),
        missed: false,
        zoom,
    });
    sync(w);
}
/// Text fields keep RNDR's own insets and need this height to show a
/// line whole, descenders included.
const FIELD_HEIGHT: f32 = 36.;
/// The padlock, warning or search mark in the address.
const SITE_MARK: f32 = 14.;
/// Find in page: a field, what the search found, and the way through it.
/// Hidden until ⌘F.
fn find_bar(w: &mut World, root: Entity) -> (Entity, Entity, Entity) {
    let bar = row(w, root, 44.);
    w.get_mut::<Layout>(bar).unwrap().gap = 2.;
    w.insert(
        bar,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    crate::native_style::plane(w, bar, crate::native_style::navigation());
    w.insert(bar, Hidden);
    let frame = w.spawn((Layout {
        width: Size::Px(260.),
        height: Size::Px(FIELD_HEIGHT),
        ..Layout::row()
    },));
    set_parent(w, frame, bar);
    crate::native_style::plane(w, frame, crate::native_style::raised());
    w.insert(frame, Radius(10.));
    w.insert(
        frame,
        crate::native_style::SemanticBorder(crate::native_style::stroke()),
    );
    let color = crate::native_style::color(w, crate::native_style::stroke());
    w.insert(frame, Border { color, width: 1. });
    let field = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            padding: 6.,
            ..Layout::row()
        },
        Label::new(""),
        TextField,
        Focusable,
        Placeholder::new("Find in page"),
        Semantics {
            name: Some("Find in page".into()),
            ..Default::default()
        },
    ));
    set_parent(w, field, frame);
    let theme = w
        .resource::<rndr_ui::UiTheme>()
        .cloned()
        .unwrap_or_default();
    w.insert(field, theme.typography(Typography::Label));
    button(w, bar, "", Action::FindNext(true), 0x42520006, 28.);
    button(w, bar, "", Action::FindNext(false), 0x42520007, 28.);
    let note = rndr_ui::text(w, bar, "", Typography::Secondary).unwrap();
    let spacer = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(1.),
        ..Layout::row()
    },));
    set_parent(w, spacer, bar);
    button(w, bar, "", Action::FindClose, 0x42520008, 28.);
    (bar, field, note)
}
/// Page zoom steps, as other browsers take them.
const ZOOMS: [f64; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3.,
];
/// The zoom one step in or out from `now`; `0` is actual size.
fn zoom_step(now: f64, step: i32) -> f64 {
    match step {
        0 => 1.,
        s if s > 0 => ZOOMS
            .into_iter()
            .find(|z| *z > now + 0.001)
            .unwrap_or(ZOOMS[ZOOMS.len() - 1]),
        _ => ZOOMS
            .into_iter()
            .rev()
            .find(|z| *z < now - 0.001)
            .unwrap_or(ZOOMS[0]),
    }
}
/// The browser is on screen: its own destination, or a Workspace pane
/// showing it.
pub(crate) fn in_front(w: &World) -> bool {
    use crate::surfaces::{SurfaceId, active};
    match active(w) {
        SurfaceId::Web => true,
        SurfaceId::Workspace => in_pane(w),
        _ => false,
    }
}
/// The Workspace has the browser in a pane it is showing.
fn in_pane(w: &World) -> bool {
    let Some(mut e) = w.resource::<State>().map(|s| s.root) else {
        return false;
    };
    for _ in 0..128 {
        if w.has::<Hidden>(e) {
            return false;
        }
        match w.get::<Parent>(e) {
            Some(p) => e = p.entity,
            None => return true,
        }
    }
    false
}
/// The browser for a Workspace pane: the page in front's title, and the
/// whole browser, tabs and all.
pub(crate) fn workspace_item(w: &World) -> Option<(String, Entity)> {
    let s = w.resource::<State>()?;
    let t = s.tabs.iter().find(|t| t.id == s.active)?;
    let title = if t.url.is_empty() {
        "Browser".to_owned()
    } else if t.title.trim().is_empty() || t.title == "New tab" {
        site_name(&t.url)
    } else {
        t.title.clone()
    };
    Some((title, s.root))
}
/// A page is in front, so zoom keys zoom it rather than Medousa's reading
/// text.
pub fn owns_zoom(w: &World) -> bool {
    crate::surfaces::effective(w) == crate::surfaces::SurfaceId::Web
        && w.resource::<State>().is_some_and(|s| {
            !s.shown && s.tabs.iter().any(|t| t.id == s.active && !t.url.is_empty())
        })
}
/// Width of the loading sweep, in points.
const SWEEP: f32 = 120.;
/// The address as it reads at rest: the site, without its scheme or `www.`.
fn site_name(url: &str) -> String {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return url.to_owned();
    };
    let host = parsed.host_str().unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host);
    match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}
/// A page asked for a new window: open `raw` in a tab right after `from`,
/// in front. Only web addresses open; with no room for a tab, it opens where
/// it was asked. Returns the tab it loads in, if any.
fn open_beside(s: &mut State, from: u64, raw: &str) -> Option<u64> {
    let url = match reqwest::Url::parse(raw) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => destination(raw).ok()?,
        _ => return None,
    };
    let at = s.tabs.iter().position(|t| t.id == from)?;
    let id = if s.tabs.len() < MAX_TABS {
        let id = s.next;
        s.next += 1;
        s.tabs.insert(at + 1, Tab::new(id));
        id
    } else {
        from
    };
    let t = s.tabs.iter_mut().find(|t| t.id == id).unwrap();
    t.url = url.clone();
    t.title = site_name(&url);
    t.loading = true;
    t.status = "Loading…".into();
    s.commands.push((id, Command::Navigate(url)));
    s.active = id;
    s.dirty = true;
    Some(id)
}
/// Writes the address for the tab in front: the whole of it while you edit,
/// the site's name otherwise.
fn show_address(w: &mut World, address: Entity, url: &str) {
    let editing = w.resource::<Focus>().and_then(|f| f.entity) == Some(address);
    replace_field_text(
        w,
        address,
        &if editing {
            url.to_owned()
        } else {
            site_name(url)
        },
    );
}
/// Only HTTP(S) is admitted from chrome; never dispatch custom schemes locally.
fn destination(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Enter an address or search");
    }
    if raw.chars().any(char::is_control) {
        return Err("Address contains control characters");
    }
    let lower = raw.to_ascii_lowercase();
    let local = lower.starts_with("localhost:")
        || lower.starts_with("127.0.0.1:")
        || lower.starts_with("[::1]");
    let candidate = if lower.starts_with("http://") || lower.starts_with("https://") {
        raw.to_owned()
    } else if local {
        format!("http://{raw}")
    } else if raw.contains("://")
        || raw
            .split_once(':')
            .is_some_and(|(s, _)| !s.contains('.') && s.chars().all(|c| c.is_ascii_alphabetic()))
    {
        return Err("Only HTTP and HTTPS addresses are supported");
    } else if !raw.chars().any(char::is_whitespace) && (raw.contains('.') || lower == "localhost") {
        format!("https://{raw}")
    } else {
        format!(
            "https://www.google.com/search?q={}",
            urlencoding::encode(raw)
        )
    };
    let url = reqwest::Url::parse(&candidate).map_err(|_| "Invalid web address")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Use an HTTP(S) address without embedded credentials");
    }
    Ok(url.into())
}
/// Show the browser and open an address, or search for anything else.
/// Returns false when the browser couldn't come forward, such as while a
/// note has unsaved changes.
pub(crate) fn open(w: &mut World, raw: &str) -> bool {
    // Beside a chat in the Workspace, links open in that pane.
    if !(crate::surfaces::active(w) == crate::surfaces::SurfaceId::Workspace && in_pane(w)) {
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        if crate::surfaces::active(w) != crate::surfaces::SurfaceId::Web {
            return false;
        }
    }
    // A page already open comes forward instead of opening twice.
    let open = destination(raw).ok().and_then(|url| {
        let s = w.resource::<State>()?;
        s.tabs.iter().find(|t| t.url == url).map(|t| t.id)
    });
    if let Some(id) = open {
        perform(w, Action::Select(id));
        return true;
    }
    let used = |s: &State| s.tabs.iter().any(|t| t.id == s.active && !t.url.is_empty());
    if w.resource::<State>().is_some_and(used) {
        perform(w, Action::New);
    }
    if let Some(address) = w.resource::<State>().map(|s| s.address) {
        replace_field_text(w, address, raw);
        perform(w, Action::Go);
    }
    true
}
/// Web links from Chat and Notes open in the browser here when this build
/// has one; anything else goes to the system.
pub(crate) fn follow(w: &mut World, url: &str) {
    let web = reqwest::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if !(web && cfg!(all(target_os = "macos", feature = "native-browser")) && open(w, url)) {
        let _ = request_open_url(w, url);
    }
}
fn activate(w: &mut World, e: Entity) {
    if !in_front(w) {
        return;
    }
    let Some(action) = w.get::<Action>(e).cloned() else {
        return;
    };
    perform(w, action);
}
fn perform(w: &mut World, action: Action) {
    let Some(mut s) = w.resource::<State>().cloned() else {
        return;
    };
    match action {
        Action::New if s.tabs.len() < MAX_TABS => {
            let id = s.next;
            s.next += 1;
            s.tabs.push(Tab::new(id));
            s.active = id;
            replace_field_text(w, s.address, "");
            s.dirty = true;
            let _ = request_focus(w, s.address);
        }
        Action::Select(id) => {
            if let Some(t) = s.tabs.iter_mut().find(|t| t.id == id) {
                // A tab kept from last time loads when it is first shown.
                if std::mem::take(&mut t.asleep) {
                    t.loading = true;
                    t.status = "Loading…".into();
                    s.commands.push((id, Command::Navigate(t.url.clone())));
                }
                let url = t.url.clone();
                s.active = id;
                // An open find bar searches the page now in front.
                s.sought.clear();
                s.missed = false;
                show_address(w, s.address, &url);
                s.dirty = true;
            }
        }
        Action::Close(id) => {
            let Some(at) = s.tabs.iter().position(|t| t.id == id) else {
                return;
            };
            let gone = s.tabs.remove(at);
            if !gone.url.is_empty() {
                s.closed.push((gone.url, at));
                if s.closed.len() > CLOSED {
                    s.closed.remove(0);
                }
            }
            s.commands.retain(|(tab, _)| *tab != id);
            if s.tabs.is_empty() {
                let id = s.next;
                s.next += 1;
                s.tabs.push(Tab::new(id));
            }
            // The tab that took its place comes forward, else the one before.
            if !s.tabs.iter().any(|t| t.id == s.active) {
                s.active = s.tabs[at.min(s.tabs.len() - 1)].id;
                s.sought.clear();
                s.missed = false;
            }
            let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
            show_address(w, s.address, &t.url);
            s.dirty = true;
        }
        Action::Reload(id) => s.commands.push((id, Command::Reload)),
        Action::Reopen | Action::ReopenAt(_) => {
            let newest = match action {
                Action::ReopenAt(n) => s.closed.len().checked_sub(n + 1),
                _ => s.closed.len().checked_sub(1),
            };
            let Some((url, at)) = newest.map(|i| s.closed.remove(i)) else {
                return;
            };
            rest(w, s.address);
            // An empty tab in front is used rather than kept.
            let blank = s
                .tabs
                .iter()
                .position(|t| t.id == s.active && t.url.is_empty());
            let id = match blank {
                Some(_) => s.active,
                None if s.tabs.len() < MAX_TABS => {
                    let id = s.next;
                    s.next += 1;
                    s.tabs.insert(at.min(s.tabs.len()), Tab::new(id));
                    id
                }
                None => {
                    s.closed.push((url, at));
                    return;
                }
            };
            let t = s.tabs.iter_mut().find(|t| t.id == id).unwrap();
            t.url = url.clone();
            t.title = site_name(&url);
            t.loading = true;
            t.status = "Loading…".into();
            s.commands.push((id, Command::Navigate(url.clone())));
            s.active = id;
            show_address(w, s.address, &url);
            s.dirty = true;
        }
        Action::Pick(n) => {
            let Some(pick) = s.picks.get(n).cloned() else {
                return;
            };
            // Chosen: what is opened now is the pick, not what was typed.
            s.pick = 0;
            s.picks.clear();
            w.insert_resource(s);
            match pick {
                Pick::Go(url) => perform(w, Action::Visit(url)),
                Pick::Switch(id) => {
                    let address = w.resource::<State>().unwrap().address;
                    rest(w, address);
                    perform(w, Action::Select(id));
                }
            }
            return;
        }
        Action::Visit(url) => {
            s.pick = 0;
            s.picks.clear();
            w.insert_resource(s.clone());
            replace_field_text(w, s.address, &url);
            perform(w, Action::Go);
            return;
        }
        Action::Forget => {
            s.closed.clear();
            if let Some(r) = w.resource_mut::<Remembered>() {
                r.memory.history.clear();
                r.memory.closed.clear();
            }
            s.start_key.clear();
        }
        Action::Ask => {
            let Some(text) = question(&s) else {
                return;
            };
            w.insert_resource(s);
            if !crate::ui::ask_about(w, crate::surfaces::SurfaceId::Web, &text, None) {
                // Chat couldn't take it now; say so where you asked.
                let s = w.resource_mut::<State>().unwrap();
                let active = s.active;
                if let Some(t) = s.tabs.iter_mut().find(|t| t.id == active) {
                    t.status = "Chat is busy · ask again when its reply finishes".into();
                }
                s.dirty = true;
                sync(w);
            }
            return;
        }
        Action::Step(n) => {
            let len = s.tabs.len() as i32;
            let at = s.tabs.iter().position(|t| t.id == s.active).unwrap() as i32;
            let id = s.tabs[(at + n).rem_euclid(len) as usize].id;
            w.insert_resource(s);
            perform(w, Action::Select(id));
            return;
        }
        Action::Nth(n) => {
            let id = s.tabs[n.min(s.tabs.len() - 1)].id;
            w.insert_resource(s);
            perform(w, Action::Select(id));
            return;
        }
        Action::Duplicate(id) if s.tabs.len() < MAX_TABS => {
            let Some(i) = s.tabs.iter().position(|t| t.id == id) else {
                return;
            };
            let Ok(url) = destination(&s.tabs[i].url) else {
                return;
            };
            let mut tab = Tab::new(s.next);
            s.next += 1;
            tab.title = s.tabs[i].title.clone();
            tab.url = url.clone();
            tab.loading = true;
            tab.status = "Loading…".into();
            s.active = tab.id;
            show_address(w, s.address, &url);
            s.commands.push((tab.id, Command::Navigate(url)));
            s.tabs.insert(i + 1, tab);
            s.dirty = true;
        }
        // Enter on a suggestion other than what was typed opens that.
        Action::Go if s.pick > 0 && s.pick < s.picks.len() => {
            let n = s.pick;
            w.insert_resource(s);
            perform(w, Action::Pick(n));
            return;
        }
        Action::Go => {
            let raw = w
                .get::<Label>(s.address)
                .map(|l| l.text.as_str())
                .unwrap_or_default();
            match destination(raw) {
                Ok(url) => {
                    s.commands.push((s.active, Command::Navigate(url.clone())));
                    let t = s.tabs.iter_mut().find(|t| t.id == s.active).unwrap();
                    t.url = url.clone();
                    t.loading = true;
                    t.status = "Loading…".into();
                    // Sent: the address steps back to the site's name.
                    if let Some(focus) = w.resource_mut::<Focus>()
                        && focus.entity == Some(s.address)
                    {
                        focus.entity = None;
                    }
                    s.editing = false;
                    replace_field_text(w, s.address, &site_name(&url));
                }
                Err(error) => {
                    s.tabs.iter_mut().find(|t| t.id == s.active).unwrap().status = error.into();
                }
            }
            s.dirty = true;
        }
        Action::Find => {
            if !s.tabs.iter().any(|t| t.id == s.active && !t.url.is_empty()) {
                return;
            }
            s.finding = true;
            // Shown first: a hidden field can't take the keys.
            w.remove::<Hidden>(s.find_bar);
            let text = w
                .get::<Label>(s.find)
                .map(|l| l.text.clone())
                .unwrap_or_default();
            let _ = request_focus(w, s.find);
            w.insert(
                s.find,
                Caret {
                    index: text.len(),
                    anchor: 0,
                },
            );
            s.dirty = true;
        }
        Action::FindNext(back) => {
            let text = w
                .get::<Label>(s.find)
                .map(|l| l.text.clone())
                .unwrap_or_default();
            if !s.finding || text.is_empty() {
                w.insert_resource(s);
                perform(w, Action::Find);
                return;
            }
            s.sought = text.clone();
            s.commands.push((s.active, Command::Find(text, back)));
        }
        Action::FindClose => {
            s.finding = false;
            s.missed = false;
            if let Some(focus) = w.resource_mut::<Focus>()
                && focus.entity == Some(s.find)
            {
                focus.entity = None;
            }
            s.dirty = true;
        }
        Action::Zoom(step) => {
            let Some(t) = s
                .tabs
                .iter_mut()
                .find(|t| t.id == s.active && !t.url.is_empty())
            else {
                return;
            };
            t.zoom = zoom_step(t.zoom, step);
            s.commands.push((s.active, Command::Zoom(t.zoom)));
            s.dirty = true;
        }
        Action::Command(c) => {
            let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
            let available = match c {
                Command::Back => t.back,
                Command::Forward => t.forward,
                Command::Stop => t.loading,
                Command::Reload => !t.url.is_empty(),
                Command::Navigate(_) | Command::Find(..) | Command::Zoom(_) => true,
            };
            if available {
                s.commands.push((s.active, c));
            }
        }
        _ => {}
    }
    w.insert_resource(s);
    sync(w);
    frame_wake(w).wake();
}
/// The start of a chat about the page in front: its title and address. The
/// page itself isn't read here; Medousa gets only what you see in the bar.
fn question(s: &State) -> Option<String> {
    let t = s.tabs.iter().find(|t| t.id == s.active)?;
    let url = reqwest::Url::parse(&t.url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let title = t.title.trim();
    Some(if title.is_empty() || title == "Browser" {
        format!("About this page ({}):\n\n", t.url)
    } else {
        format!("About the page “{title}” ({}):\n\n", t.url)
    })
}
/// Lets go of the address, if it has the keys.
fn rest(w: &mut World, address: Entity) {
    if let Some(f) = w.resource_mut::<Focus>()
        && f.entity == Some(address)
    {
        f.entity = None;
    }
}
fn clear(w: &mut World, e: Entity) {
    for child in children_of(w, e) {
        despawn(w, child);
    }
}
fn hook(w: &mut World, e: Entity, action: Action) {
    w.insert(e, action);
    w.insert(e, ActivationHandler(activate));
}
/// The suggestions for what was typed: going there or searching it first,
/// then tabs already open, then pages from history.
fn suggestions(
    s: &State,
    history: &memory::Memory,
    typed: &str,
) -> Vec<(Pick, Icon, String, String)> {
    let mut out = Vec::new();
    let Ok(url) = destination(typed) else {
        return out;
    };
    if url.starts_with("https://www.google.com/search?") {
        out.push((
            Pick::Go(url),
            Icon::Search,
            format!("Search for “{}”", typed.trim()),
            "Google".into(),
        ));
    } else {
        let site = site_name(&url);
        out.push((
            Pick::Go(url.clone()),
            Icon::Globe,
            format!("Go to {site}"),
            url,
        ));
    }
    let lower = typed.trim().to_lowercase();
    for t in s
        .tabs
        .iter()
        .filter(|t| t.id != s.active && !t.url.is_empty())
    {
        if out.len() >= 4 {
            break;
        }
        if format!("{} {}", t.url, t.title)
            .to_lowercase()
            .contains(&lower)
        {
            out.push((
                Pick::Switch(t.id),
                Icon::Layers,
                t.title.clone(),
                "Switch to tab".into(),
            ));
        }
    }
    for v in history.matching(typed, 8) {
        if out.len() >= 8 {
            break;
        }
        if s.tabs.iter().any(|t| t.url == v.url)
            || out.iter().any(|(p, ..)| *p == Pick::Go(v.url.clone()))
        {
            continue;
        }
        let title = if v.title.is_empty() {
            site_name(&v.url)
        } else {
            v.title.clone()
        };
        out.push((
            Pick::Go(v.url.clone()),
            Icon::Clock,
            title,
            site_name(&v.url),
        ));
    }
    out
}
/// The suggestions under the address: a popup that leaves the keys with
/// the field, as a combo box's list does, and paints over the page.
fn suggestions_popup(w: &mut World, field: Entity) -> Entity {
    let drop = w.spawn((
        Layout {
            width: Size::Px(480.),
            padding: 4.,
            gap: 2.,
            ..Layout::column()
        },
        Hidden,
        PassivePopup,
        Layer(10),
        rndr_ui::UiStyle {
            background: Some(rndr_ui::Token::Overlay.into()),
            corner: Some(rndr_ui::Corner::Overlay),
            ..Default::default()
        },
        Semantics {
            name: Some("Address suggestions".into()),
            ..Default::default()
        },
    ));
    w.insert(
        drop,
        AnchoredPopup {
            anchor: field,
            max_height: 420.,
            closed: |_, _| {},
        },
    );
    drop
}
/// Shows or hides the start view and the suggestions, and rebuilds them
/// when what they show changed.
fn start_view(w: &mut World, s: &mut State) {
    let focus = w.resource::<Focus>().and_then(|f| f.entity);
    let in_address = focus == Some(s.address);
    let within = in_address
        || focus.is_some_and(|f| {
            crate::surfaces::descendant(w, f, s.start) || crate::surfaces::descendant(w, f, s.drop)
        });
    let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
    let empty = t.url.is_empty();
    if in_address {
        let typed = w
            .get::<Label>(s.address)
            .map(|l| l.text.clone())
            .unwrap_or_default();
        // Typing again starts from what was typed.
        if typed != s.typed {
            s.typed = typed;
            s.pick = 0;
        }
    } else if !within {
        s.typed.clear();
        s.pick = 0;
    }
    // What was typed only counts while it is the address's own: a page's
    // own address in the field is not a search.
    let typed = if within && s.typed != t.url {
        s.typed.trim().to_owned()
    } else {
        String::new()
    };
    // The start view stands in for an empty tab. Suggestions drop down from
    // the address over whatever is in front, so the page stays up.
    s.shown = empty;
    s.dropped = !typed.is_empty();
    if s.shown {
        w.remove::<Hidden>(s.start);
    } else {
        w.insert(s.start, Hidden);
    }
    if s.dropped {
        let width = w.get::<Rect>(s.field).map_or(480., |r| r.w.max(240.));
        let layout = w.get_mut::<Layout>(s.drop).unwrap();
        if layout.width != Size::Px(width) {
            layout.width = Size::Px(width);
        }
        w.remove::<Hidden>(s.drop);
        // Menus' own look: the theme's overlay fill and frost, its edge and
        // shadow. Kept up every frame so a change of look reaches it.
        rndr_ui::paint_overlay(w, s.drop, rndr_ui::OverlayChrome::default());
    } else if !w.has::<Hidden>(s.drop) {
        w.insert(s.drop, Hidden);
    }
    let remembered = w.resource::<Remembered>();
    let (history_len, last) = remembered.map_or((0, 0), |r| {
        (
            r.memory.history.len(),
            r.memory.history.last().map_or(0, |v| v.last),
        )
    });
    let titles: String = s.tabs.iter().map(|t| t.title.as_str()).collect();
    let key = format!(
        "{typed}|{}|{history_len}|{last}|{}|{titles}|{}",
        s.pick,
        s.closed.len(),
        s.shown
    );
    if key == s.start_key {
        return;
    }
    s.start_key = key;
    clear(w, s.start);
    clear(w, s.drop);
    s.picks.clear();
    let history = w
        .resource::<Remembered>()
        .map(|r| r.memory.clone())
        .unwrap_or_default();
    if s.dropped {
        let found = suggestions(s, &history, &typed);
        if found.is_empty() {
            let note = rndr_ui::text(
                w,
                s.drop,
                "Only web addresses open here.",
                Typography::Secondary,
            )
            .unwrap();
            w.get_mut::<Layout>(note).unwrap().width = Size::Fill;
        }
        for (i, (pick, icon, title, meta)) in found.into_iter().enumerate() {
            let id = 0x4254_0000 + i as u64;
            let h = rndr_ui::controls::NavigationRow::mount(
                w,
                s.drop,
                UiId(id),
                ButtonProps::new(
                    format!("{}  {title}", icon.scalar()),
                    HostIntent::Command(id),
                ),
                rndr_ui::controls::NavigationMeta {
                    selected: i == s.pick,
                    secondary: Some(meta),
                    ..Default::default()
                },
            )
            .unwrap();
            *w.get_mut::<Layout>(h.root).unwrap() = Layout {
                width: Size::Fill,
                height: Size::Px(crate::native_style::ROW_HEIGHT),
                padding: 0.,
                ..Layout::column()
            };
            w.insert(h.root, Radius(crate::native_style::CONTROL_RADIUS));
            w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
            crate::native_style::trailing_meta(w, h);
            hook(w, h.root, Action::Pick(i));
            s.picks.push(pick);
        }
    }
    if !s.shown {
        return;
    }
    let l = crate::native_style::landing(
        w,
        s.start,
        Icon::Globe,
        "Where to?",
        "Type an address, or anything to search the web.",
    );
    for (i, v) in history.most_visited(8).into_iter().enumerate() {
        let id = 0x4255_0000 + i as u64;
        let h = crate::native_style::landing_tile(
            w,
            l.actions,
            id,
            Icon::Globe,
            &site_name(&v.url),
            true,
        );
        hook(w, h.root, Action::Visit(v.url.clone()));
    }
    if !s.closed.is_empty() {
        crate::native_style::landing_section(w, l.list, "Recently closed");
        for (n, (url, _)) in s.closed.iter().rev().take(5).enumerate() {
            let id = 0x4256_0000 + n as u64;
            let title = history
                .history
                .iter()
                .rev()
                .find(|v| v.url == *url && !v.title.is_empty())
                .map_or_else(|| site_name(url), |v| v.title.clone());
            let h = crate::native_style::landing_row(w, l.list, id, &title, Some(site_name(url)));
            hook(w, h.root, Action::ReopenAt(n));
        }
    }
    if !history.history.is_empty() || !s.closed.is_empty() {
        let id = 0x4257_0000;
        let mut props = ButtonProps::new("Clear history", HostIntent::Command(id));
        props.variant = ButtonVariant::Quiet;
        let h = Button::mount(w, l.list, UiId(id), props).unwrap();
        hook(w, h.root, Action::Forget);
    }
}
/// Takes in what was kept last time, then keeps what is open now.
fn remember(w: &mut World) {
    let loaded = w.resource_mut::<Remembered>().and_then(|r| r.poll());
    if let Some(memory) = loaded {
        restore(w, memory);
    }
    let Some(s) = w.resource::<State>() else {
        return;
    };
    let tabs: Vec<memory::Kept> = s
        .tabs
        .iter()
        .filter(|t| !t.url.is_empty())
        .map(|t| memory::Kept {
            url: t.url.clone(),
            title: t.title.clone(),
        })
        .collect();
    let active = s
        .tabs
        .iter()
        .filter(|t| !t.url.is_empty())
        .position(|t| t.id == s.active)
        .unwrap_or(0);
    let closed = s.closed.clone();
    let Some(r) = w.resource_mut::<Remembered>() else {
        return;
    };
    // Nothing open is kept until last time's tabs have been offered back.
    if r.ready {
        r.memory.tabs = tabs;
        r.memory.active = active;
        r.memory.closed = closed;
    }
    r.save();
}
/// Last time's tabs come back, asleep, if nothing has been opened since.
/// The one in front loads when the browser is first shown.
fn restore(w: &mut World, memory: memory::Memory) {
    let Some(mut s) = w.resource::<State>().cloned() else {
        return;
    };
    s.closed = memory.closed;
    let untouched = s.tabs.len() == 1 && s.tabs[0].url.is_empty() && s.commands.is_empty();
    let kept: Vec<_> = memory
        .tabs
        .into_iter()
        .filter(|k| destination(&k.url).is_ok_and(|u| u == k.url))
        .take(MAX_TABS)
        .collect();
    if untouched && !kept.is_empty() {
        s.tabs = kept
            .into_iter()
            .enumerate()
            .map(|(i, k)| {
                let mut t = Tab::new(i as u64 + 1);
                t.title = if k.title.is_empty() {
                    site_name(&k.url)
                } else {
                    k.title
                };
                t.seen = k.url.clone();
                t.url = k.url;
                t.asleep = true;
                t.status = "Ready".into();
                t
            })
            .collect();
        s.next = s.tabs.len() as u64 + 1;
        s.active = s.tabs[memory.active.min(s.tabs.len() - 1)].id;
        let front = s
            .tabs
            .iter()
            .find(|t| t.id == s.active)
            .unwrap()
            .url
            .clone();
        let address = s.address;
        s.dirty = true;
        w.insert_resource(s);
        show_address(w, address, &front);
        sync(w);
        return;
    }
    w.insert_resource(s);
}
/// The browser's chords, and Escape. Read while the browser is in front,
/// before anything else takes the keys; ⌘ chords work while you type in
/// the address.
pub fn keyboard(w: &mut World) {
    if crate::menus::is_open(w)
        || w.resource::<State>().is_none()
        || w.resource::<Input>()
            .is_some_and(|i| !i.ime_preedit.is_empty() || !i.ime_commit.is_empty())
    {
        return;
    }
    // The keymap has already read ⌘+ and ⌘−; with a page in front they
    // zoom the page, and reading zoom leaves them alone.
    if owns_zoom(w) {
        let fired = w
            .resource::<KeymapFired>()
            .map(|k| k.actions.clone())
            .unwrap_or_default();
        for action in fired {
            match action.as_str() {
                "reading.zoom-in" => perform(w, Action::Zoom(1)),
                "reading.zoom-out" => perform(w, Action::Zoom(-1)),
                "reading.zoom-reset" => perform(w, Action::Zoom(0)),
                _ => {}
            }
        }
    }
    let platform = w
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let keys = w
        .resource_mut::<Input>()
        .map(|i| std::mem::take(&mut i.keys))
        .unwrap_or_default();
    let mut kept = Vec::with_capacity(keys.len());
    let mut consumed = false;
    for event in keys {
        let found = (!event.released && !event.synthetic)
            .then(|| chord(&event, platform))
            .flatten();
        match found {
            // Arrows move through suggestions, and are left alone otherwise.
            Some(Key::Move(n)) if !choosing(w) => {
                let _ = n;
                kept.push(event);
            }
            // Return goes through matches only from the find field.
            Some(Key::Enter(_)) if !in_find(w) => kept.push(event),
            // Holding a key steps once; only moving keeps going.
            Some(key) if !event.repeat || matches!(key, Key::Step(_) | Key::Move(_)) => {
                press(w, key);
                consumed = true;
            }
            Some(_) => consumed = true,
            None => kept.push(event),
        }
    }
    if let Some(input) = w.resource_mut::<Input>() {
        if consumed {
            input.key = kept
                .iter()
                .find(|e| !e.released)
                .and_then(|e| rndr_core::legacy_key(e, platform));
        }
        input.keys = kept;
    }
}
#[derive(Clone, Copy)]
enum Key {
    Address,
    Escape,
    Act(fn(u64) -> Action),
    Plain(fn() -> Action),
    Step(i32),
    Nth(usize),
    Move(i32),
    /// Return in the find field, with ⇧ to go back.
    Enter(bool),
}
/// The find field has the keys.
fn in_find(w: &World) -> bool {
    w.resource::<State>()
        .is_some_and(|s| w.resource::<Focus>().and_then(|f| f.entity) == Some(s.find))
}
/// Suggestions are up and the address has the keys.
fn choosing(w: &World) -> bool {
    w.resource::<State>().is_some_and(|s| {
        s.dropped
            && !s.picks.is_empty()
            && w.resource::<Focus>().and_then(|f| f.entity) == Some(s.address)
    })
}
fn chord(event: &KeyEvent, platform: Platform) -> Option<Key> {
    let primary = |ch| Keystroke::character(ch).primary().matches(event, platform);
    if Keystroke::character('t')
        .primary()
        .shift()
        .matches(event, platform)
    {
        return Some(Key::Plain(|| Action::Reopen));
    }
    if Keystroke::character('a')
        .primary()
        .shift()
        .matches(event, platform)
    {
        return Some(Key::Plain(|| Action::Ask));
    }
    if Keystroke::named(NamedKey::Tab)
        .ctrl()
        .shift()
        .matches(event, platform)
    {
        return Some(Key::Step(-1));
    }
    if Keystroke::named(NamedKey::Tab)
        .ctrl()
        .matches(event, platform)
    {
        return Some(Key::Step(1));
    }
    if Keystroke::named(NamedKey::ArrowDown).matches(event, platform) {
        return Some(Key::Move(1));
    }
    if Keystroke::named(NamedKey::ArrowUp).matches(event, platform) {
        return Some(Key::Move(-1));
    }
    if Keystroke::named(NamedKey::Escape).matches(event, platform) {
        return Some(Key::Escape);
    }
    if Keystroke::named(NamedKey::Enter)
        .shift()
        .matches(event, platform)
    {
        return Some(Key::Enter(true));
    }
    if Keystroke::named(NamedKey::Enter).matches(event, platform) {
        return Some(Key::Enter(false));
    }
    if Keystroke::character('g')
        .primary()
        .shift()
        .matches(event, platform)
    {
        return Some(Key::Plain(|| Action::FindNext(true)));
    }
    if primary('l') {
        return Some(Key::Address);
    }
    if let Some(n) = ('1'..='9').position(primary) {
        // ⌘9 is the last tab, however many there are.
        return Some(Key::Nth(if n == 8 { usize::MAX } else { n }));
    }
    [
        ('t', Key::Plain(|| Action::New)),
        ('f', Key::Plain(|| Action::Find)),
        ('g', Key::Plain(|| Action::FindNext(false))),
        ('w', Key::Act(Action::Close)),
        ('r', Key::Act(|_| Action::Command(Command::Reload))),
        ('[', Key::Act(|_| Action::Command(Command::Back))),
        (']', Key::Act(|_| Action::Command(Command::Forward))),
        ('.', Key::Act(|_| Action::Command(Command::Stop))),
    ]
    .into_iter()
    .find(|(ch, _)| primary(*ch))
    .map(|(_, key)| key)
}
fn press(w: &mut World, key: Key) {
    let Some(s) = w.resource::<State>() else {
        return;
    };
    let (active, address, finding) = (s.active, s.address, s.finding);
    let editing = w.resource::<Focus>().and_then(|f| f.entity) == Some(address);
    match key {
        Key::Address => {
            request_focus(w, address);
            sync(w);
        }
        // Escape lets go of an edit, putting the site back; otherwise it
        // stops a page loading.
        Key::Escape if editing => {
            if let Some(f) = w.resource_mut::<Focus>() {
                f.entity = None;
            }
            sync(w);
        }
        // Then it puts the find bar away.
        Key::Escape if finding => perform(w, Action::FindClose),
        Key::Escape => perform(w, Action::Command(Command::Stop)),
        Key::Enter(back) => perform(w, Action::FindNext(back)),
        Key::Act(make) => perform(w, make(active)),
        Key::Plain(make) => perform(w, make()),
        Key::Step(n) => perform(w, Action::Step(n)),
        Key::Nth(n) => perform(w, Action::Nth(n)),
        Key::Move(n) => {
            let s = w.resource_mut::<State>().unwrap();
            let last = s.picks.len().saturating_sub(1) as i32;
            s.pick = (s.pick as i32 + n).clamp(0, last) as usize;
            sync(w);
        }
    }
}
fn tab_menu(w: &mut World, id: u64) -> Menu {
    let menu = Menu::default();
    let Some(s) = w.resource::<State>() else {
        return menu;
    };
    let Some(t) = s.tabs.iter().find(|t| t.id == id) else {
        return menu;
    };
    let others: Vec<_> = s.tabs.iter().map(|t| t.id).filter(|t| *t != id).collect();
    let url = destination(&t.url).ok();
    let page = url.is_some();
    let (copied, opened) = (url.clone().unwrap_or_default(), url.unwrap_or_default());
    menu.item("Reload", move |w| perform(w, Action::Reload(id)))
        .enabled(page)
        .item("Duplicate tab", move |w| perform(w, Action::Duplicate(id)))
        .enabled(page && s.tabs.len() < MAX_TABS)
        .separator()
        .item("Copy address", move |w| crate::menus::copy(w, copied))
        .enabled(page)
        .item("Open in default browser", move |w| {
            let _ = request_open_url(w, &opened);
        })
        .enabled(page)
        .separator()
        .item("Ask Medousa about this page", move |w| {
            perform(w, Action::Select(id));
            perform(w, Action::Ask);
        })
        .enabled(page)
        .separator()
        .item("Close tab", move |w| perform(w, Action::Close(id)))
        .item("Close other tabs", move |w| {
            perform(w, Action::Select(id));
            for other in others {
                perform(w, Action::Close(other));
            }
        })
        .enabled(s.tabs.len() > 1)
}
pub fn update(w: &mut World) {
    remember(w);
    if !in_front(w) {
        return;
    }
    if let Some(front) = w
        .resource::<State>()
        .and_then(|s| s.tabs.iter().find(|t| t.id == s.active && t.asleep))
        .map(|t| t.id)
    {
        perform(w, Action::Select(front));
    }
    let Some(s) = w.resource::<State>().cloned() else {
        return;
    };
    let requests: Vec<_> = events::<TabStripEvent>(w)
        .iter()
        .filter(|e| {
            w.get::<Parent>(e.strip)
                .is_some_and(|p| p.entity == s.tabs_root)
        })
        .map(|e| e.kind)
        .collect();
    for request in requests {
        match request {
            TabStripEventKind::Activated(id) => perform(w, Action::Select(id.0)),
            TabStripEventKind::CloseRequested(id) => perform(w, Action::Close(id.0)),
            TabStripEventKind::Reordered(m) => {
                let Some(mut state) = w.resource::<State>().cloned() else {
                    continue;
                };
                let specs: Vec<_> = state
                    .tabs
                    .iter()
                    .map(|t| TabSpec::new(t.id, &t.title))
                    .collect();
                if let Some(order) = rndr_ui::tabs::reorder_tabs(&specs, m.id, m.target, m.place) {
                    state
                        .tabs
                        .sort_by_key(|t| order.iter().position(|spec| spec.id.0 == t.id).unwrap());
                    state.dirty = true;
                    w.insert_resource(state);
                }
            }
            _ => {} // No cross-pane moves or splits in the device browser.
        }
    }
    if events::<Submitted>(w).iter().any(|e| e.entity == s.address) {
        perform(w, Action::Go);
    }
    find_as_you_type(w);
    sync(w);
}
/// The page is searched as you type; clearing the field clears what it said.
fn find_as_you_type(w: &mut World) {
    let Some(s) = w.resource::<State>() else {
        return;
    };
    if !s.finding {
        return;
    }
    let text = w
        .get::<Label>(s.find)
        .map(|l| l.text.clone())
        .unwrap_or_default();
    if text == s.sought {
        return;
    }
    if text.is_empty() {
        let s = w.resource_mut::<State>().unwrap();
        s.sought.clear();
        s.missed = false;
        s.dirty = true;
        return;
    }
    perform(w, Action::FindNext(false));
}
/// The tabs are up in the titlebar rather than in the browser's own row.
fn titled(w: &World, s: &State) -> bool {
    s.strip.is_some_and(|strip| {
        w.get::<Parent>(strip.scroll)
            .and_then(|bar| w.get::<Parent>(bar.entity))
            .is_some_and(|p| p.entity != strip.root)
    })
}
/// In the Browser destination the tabs go up into the titlebar, where its
/// name would be; in a Workspace pane, which has no titlebar of its own,
/// they come back to the browser's own row.
fn place_tabs(w: &mut World) {
    use crate::surfaces::{SurfaceId, active};
    let Some(s) = w.resource::<State>().cloned() else {
        return;
    };
    let Some(strip) = s.strip else {
        return;
    };
    match active(w) {
        SurfaceId::Web => {
            crate::ui::chrome::browser_tabs(w, strip);
        }
        SurfaceId::Workspace => crate::ui::chrome::return_browser_tabs(w, strip, 36.),
        _ => return,
    }
    let shown = s.tabs.len() > 1 && !titled(w, &s);
    if shown == w.has::<Hidden>(s.tabs_bar) {
        if shown {
            w.remove::<Hidden>(s.tabs_bar);
        } else {
            w.insert(s.tabs_bar, Hidden);
        }
    }
}
/// Browser-only styling on RNDR's semantic strip; interaction stays RNDR-owned.
pub fn layout(w: &mut World) {
    place_tabs(w);
    let Some(s) = w.resource::<State>().cloned() else {
        return;
    };
    let frame = w.get::<Parent>(s.address).unwrap().entity;
    let toolbar = w.get::<Parent>(frame).unwrap().entity;
    // The address is centred, at most 680 wide, leaving room for the
    // buttons either side.
    if let Some(available) = w.get::<Rect>(toolbar).map(|r| r.w) {
        w.get_mut::<Layout>(frame).unwrap().width = Size::Px((available - 200.).clamp(120., 680.));
    }
    let Some(width) = w.get::<Rect>(s.tabs_root).map(|r| r.w) else {
        return;
    };
    // Tabs share the row, gaps included, so it only scrolls when they
    // can't fit at their narrowest; none grows past a readable title.
    let n = s.tabs.len() as f32;
    let tab_width = ((width - 4. * (n - 1.)) / n).clamp(120., 240.);
    let theme = w
        .resource::<rndr_ui::UiTheme>()
        .cloned()
        .unwrap_or_default();
    for e in w.entities_with::<rndr_core::Tab>() {
        // Do not restyle the application's chat/workspace strips.
        let mut ancestor = Some(e);
        let mut ours = false;
        for _ in 0..8 {
            let Some(node) = ancestor else { break };
            if node == s.tabs_root {
                ours = true;
                break;
            }
            ancestor = w.get::<Parent>(node).map(|p| p.entity);
        }
        if !ours {
            continue;
        }
        if let Some(l) = w.get_mut::<Layout>(e) {
            l.min_width = tab_width;
            l.width = Size::Px(tab_width);
        }
        w.insert(e, Radius(8.));
        for child in children_of(w, e) {
            let Some(label) = w.get::<Label>(child) else {
                continue;
            };
            let icon = label
                .text
                .chars()
                .next()
                .is_some_and(rndr_core::is_icon_scalar);
            let mut style = theme.typography(Typography::Label);
            style.align = TextAlign::Center;
            if !icon {
                // Titles sit on the tab's centre line, as its icons do,
                // however the tab was first measured.
                w.insert(child, LabelBox::CONTENT);
                if let Some(l) = w.get_mut::<Layout>(child) {
                    l.height = Size::Hug;
                }
            }
            if icon {
                style.size = 16.;
                style.line_height = Some(1.);
                w.insert(
                    child,
                    LabelBox {
                        inset_x: 0.,
                        inset_y: 0.,
                        min_height: 0.,
                    },
                );
            }
            w.insert(child, style);
        }
    }
}
fn sync(w: &mut World) {
    let Some(mut s) = w.resource::<State>().cloned() else {
        return;
    };
    if s.dirty {
        let tabs: Vec<_> = s
            .tabs
            .iter()
            .map(|t| {
                TabSpec::new(
                    t.id,
                    if t.title.trim().is_empty() {
                        "New tab"
                    } else {
                        &t.title
                    },
                )
                .icon(Icon::Globe)
            })
            .collect();
        let strip = TabStrip::mount(
            w,
            s.tabs_root,
            UiId(0x42530000),
            TabStripProps::new("Browser tabs").translucent(true),
            &tabs,
            TabId(s.active),
        )
        .unwrap();
        // WebKit's retained viewport is below the strip, not inside a tab panel.
        w.insert(strip.body, Hidden);
        s.strip = Some(strip);
        for id in s.tabs.iter().map(|t| t.id) {
            if let Some(e) = strip.tab(w, TabId(id)) {
                crate::menus::attach(w, e, move |w| tab_menu(w, id));
            }
        }
        if s.tabs.len() > 1 && !titled(w, &s) {
            w.remove::<Hidden>(s.tabs_bar);
        } else {
            w.insert(s.tabs_bar, Hidden);
        }
        let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
        let (icon, tone, name) = match reqwest::Url::parse(&t.url).ok() {
            None => (Icon::Search, crate::native_style::secondary(), "Search"),
            Some(u) if u.scheme() == "https" => (
                Icon::Lock,
                crate::native_style::secondary(),
                "Secure connection",
            ),
            Some(_) => (Icon::CircleAlert, rndr_ui::Token::WarningText, "Not secure"),
        };
        w.get_mut::<Label>(s.site).unwrap().text = icon.scalar().to_string();
        w.insert(
            s.site,
            rndr_ui::UiStyle {
                foreground: Some(tone.into()),
                ..Default::default()
            },
        );
        w.insert(
            s.site,
            Semantics {
                name: Some(name.into()),
                ..Default::default()
            },
        );
        w.get_mut::<Label>(s.status).unwrap().text = t.status.clone();
        if s.finding {
            w.remove::<Hidden>(s.find_bar);
        } else {
            w.insert(s.find_bar, Hidden);
        }
        w.get_mut::<Label>(s.find_note).unwrap().text =
            if s.missed { "No matches" } else { "" }.into();
        if (t.zoom - 1.).abs() < 0.001 || t.url.is_empty() {
            w.insert(s.zoom, Hidden);
        } else {
            w.remove::<Hidden>(s.zoom);
            let percent = format!("{}%", (t.zoom * 100.).round());
            let parent = w.get::<Parent>(s.zoom).unwrap().entity;
            let mut props = ButtonProps::new(&percent, HostIntent::Command(0x42520009));
            props.variant = ButtonVariant::Quiet;
            props.name = Some(format!("Zoomed to {percent} · actual size"));
            Button::mount(w, parent, UiId(0x42520009), props).unwrap();
        }
        // Routine loading/ready text is not an extra toolbar row.
        if t.status.starts_with("Enter ") || t.status == "Loading…" || t.status == "Ready" {
            w.insert(s.status, Hidden);
        } else {
            w.remove::<Hidden>(s.status);
        }
        s.dirty = false;
    }
    let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
    // Taking the keys shows the whole address, chosen, ready to replace;
    // letting go shows the site's name again.
    let editing = w.resource::<Focus>().and_then(|f| f.entity) == Some(s.address);
    if editing != s.editing {
        s.editing = editing;
        let text = if editing {
            t.url.clone()
        } else {
            site_name(&t.url)
        };
        replace_field_text(w, s.address, &text);
        if editing {
            w.insert(
                s.address,
                Caret {
                    index: text.len(),
                    anchor: 0,
                },
            );
        }
    }
    start_view(w, &mut s);
    let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
    if t.loading != s.sweeping {
        s.sweeping = t.loading;
        sweep(w, &s);
    }
    // One reload/stop slot; unavailable navigation is visibly disabled.
    for e in w.entities_with::<Action>() {
        let Some(a) = w.get::<Action>(e) else {
            continue;
        };
        let (enabled, hidden) = match a {
            Action::Command(Command::Back) => (t.back, false),
            Action::Command(Command::Forward) => (t.forward, false),
            Action::Command(Command::Reload) => (!t.url.is_empty(), t.loading),
            Action::Command(Command::Stop) => (t.loading, !t.loading),
            Action::New => (s.tabs.len() < MAX_TABS, false),
            Action::Ask => (question(&s).is_some(), false),
            _ => continue,
        };
        let (key, icon, name) = match a {
            Action::Command(Command::Back) => (0x42520001, Icon::ChevronLeft, "Back"),
            Action::Command(Command::Forward) => (0x42520002, Icon::ChevronRight, "Forward"),
            Action::Command(Command::Reload) => (0x42520003, Icon::RefreshCw, "Reload page"),
            Action::Command(Command::Stop) => (0x42520004, Icon::X, "Stop loading"),
            Action::New => (0x4252ffff, Icon::Plus, "New browser tab"),
            Action::Ask => (0x42520005, Icon::Sparkles, "Ask Medousa about this page"),
            _ => continue,
        };
        let parent = w.get::<Parent>(e).unwrap().entity;
        let mut props = ButtonProps::new("", HostIntent::Command(key));
        props.variant = ButtonVariant::Quiet;
        props.enabled = enabled;
        IconButton::icon(w, parent, UiId(key), icon, name, props).unwrap();
        if hidden {
            w.insert(e, Hidden);
        } else {
            w.remove::<Hidden>(e);
        }
    }
    w.insert_resource(s);
}
/// Starts or stops the loading sweep. Without motion the track glows still.
fn sweep(w: &mut World, s: &State) {
    use rndr_core::motion::{self, Keyframes, Prop};
    if !s.sweeping {
        w.insert(s.progress, Hidden);
        motion::set(w, s.sweep, Prop::X, 0.);
        return;
    }
    w.remove::<Hidden>(s.progress);
    if motion::reduced_motion(w) {
        w.get_mut::<Layout>(s.sweep).unwrap().width = Size::Fill;
        motion::set(w, s.sweep, Prop::Opacity, 0.5);
        return;
    }
    let width = w.get::<Rect>(s.progress).map_or(1200., |r| r.w).max(SWEEP);
    let pass = Keyframes::new()
        .jump(-SWEEP)
        .eased(width, 1.1, motion::Easing::EaseInOut)
        .forever();
    motion::play(w, s.sweep, Prop::X, &pass);
}
#[cfg(any(test, all(target_os = "macos", feature = "native-browser")))]
/// A dialog is up. Menus, tooltips and other popups are painted over the
/// page instead (see `Host::browse`); a dialog takes the keys, so the page
/// steps away for it.
fn occluded(w: &World) -> bool {
    // An open menu is marked modal too, but only to catch clicks outside it;
    // it is painted over the page instead.
    w.entities_with::<Modal>().iter().any(|e| {
        if w.has::<AnchoredPopup>(*e) {
            return false;
        }
        let mut current = Some(*e);
        for _ in 0..128 {
            let Some(entity) = current else {
                return true;
            };
            if w.has::<Hidden>(entity) {
                return false;
            }
            current = w.get::<Parent>(entity).map(|p| p.entity);
        }
        true
    })
}

/// Compose both native guests without sharing their security or cookie state.
#[derive(Default)]
pub struct Host {
    artifacts: crate::artifact_preview::Host,
    #[cfg(all(target_os = "macos", feature = "native-browser"))]
    browsers: std::collections::HashMap<u64, rndr_browser::Browser>,
    /// Popups over the page, painted as images in front of it.
    #[cfg(all(target_os = "macos", feature = "native-browser"))]
    overlays: crate::artifact_preview::overlays::Cache,
}
impl rndr_render::NativeHost for Host {
    fn frame(&mut self, w: &mut World, c: rndr_render::NativeHostContext<'_>) -> Option<Duration> {
        let a = self.artifacts.frame(w, c);
        let b = self.browse(w, c);
        match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
    fn detach(&mut self, w: &mut World) {
        #[cfg(all(target_os = "macos", feature = "native-browser"))]
        {
            self.browsers.clear();
            self.overlays.clear();
        }
        self.artifacts.detach(w);
    }
}
#[cfg(all(target_os = "macos", feature = "native-browser"))]
impl Host {
    fn browse(&mut self, w: &mut World, c: rndr_render::NativeHostContext<'_>) -> Option<Duration> {
        use rndr_browser::{Browser, BrowserEvent, ClientRect, LoadOutcome};
        let active = in_front(w);
        let visible = active && c.visible && !occluded(w);
        // The start view covers the page while you edit the address.
        let covered = w.resource::<State>().is_some_and(|s| s.shown);
        let Some(mut s) = w.resource::<State>().cloned() else {
            return None;
        };
        self.browsers
            .retain(|id, _| s.tabs.iter().any(|t| t.id == *id));
        for (id, cmd) in std::mem::take(&mut s.commands) {
            if let std::collections::hash_map::Entry::Vacant(e) = self.browsers.entry(id) {
                match Browser::attach(&c.window) {
                    Ok(mut browser) => {
                        browser.hide();
                        e.insert(browser);
                    }
                    Err(error) => {
                        if let Some(t) = s.tabs.iter_mut().find(|t| t.id == id) {
                            t.status = format!("Browser unavailable: {error}");
                            t.loading = false;
                            s.dirty = true;
                        }
                        continue;
                    }
                }
            }
            let b = self.browsers.get_mut(&id).unwrap();
            let result = match cmd {
                Command::Navigate(url) => b.navigate(&url),
                Command::Back => b.back(),
                Command::Forward => b.forward(),
                Command::Reload => b.reload(),
                Command::Stop => {
                    b.stop();
                    Ok(())
                }
                Command::Find(text, back) => b.find(&text, back),
                Command::Zoom(zoom) => b.set_zoom(zoom),
            };
            if let Err(error) = result {
                if let Some(t) = s.tabs.iter_mut().find(|t| t.id == id) {
                    t.status = error.to_string();
                    t.loading = false;
                    s.dirty = true;
                }
            }
        }
        let rect = w.get::<Rect>(s.viewport).copied().unwrap_or_default();
        let mut prompted = false;
        let mut opened = Vec::new();
        let mut page_took_keys = false;
        // Popups that reach over the page are painted above it, so it stays
        // up while you use a menu or read a hint. If they can't be painted,
        // the page steps away for them as before.
        let mut in_front = visible && !covered && rect.w > 0. && rect.h > 0.;
        let overlays: &[rndr_browser::OverlayBitmap] = if in_front {
            match self
                .overlays
                .sync(w, rect, c.scale_factor as f32, c.physical_size)
            {
                Ok(overlays) => overlays,
                Err(_) => {
                    in_front = false;
                    &[]
                }
            }
        } else {
            self.overlays.clear();
            &[]
        };
        for (id, b) in &mut self.browsers {
            // Refused images leave the page hidden rather than covering them.
            let refused = b
                .set_overlays(if in_front && *id == s.active {
                    overlays
                } else {
                    &[]
                })
                .is_err();
            if in_front && *id == s.active && !refused {
                if let Ok(bounds) = ClientRect::try_new(rect.x, rect.y, rect.w, rect.h) {
                    if b.set_bounds(bounds).is_ok() {
                        b.show();
                    } else {
                        b.hide();
                    }
                } else {
                    b.hide();
                }
            } else {
                b.hide();
            }
            for event in b.frame() {
                match event {
                    BrowserEvent::Navigation(nav) => {
                        if let Some(t) = s.tabs.iter_mut().find(|t| t.id == *id) {
                            let nav_title = nav.title.clone();
                            t.url = nav.url;
                            t.title = if nav.title.is_empty() {
                                "Browser".into()
                            } else {
                                nav.title
                            };
                            t.back = nav.can_go_back;
                            t.forward = nav.can_go_forward;
                            t.loading = nav.load == LoadOutcome::Loading;
                            // A page that finished loading is kept in history
                            // once; a title that comes later is kept too.
                            let web = t.url.starts_with("https://") || t.url.starts_with("http://");
                            if let Some(r) = w.resource_mut::<Remembered>()
                                && web
                            {
                                if nav.load == LoadOutcome::Finished && t.seen != t.url {
                                    t.seen = t.url.clone();
                                    r.memory.visit(
                                        &t.url,
                                        &nav_title,
                                        chrono::Utc::now().timestamp(),
                                    );
                                } else if t.seen == t.url {
                                    r.memory.retitle(&t.url, &nav_title);
                                }
                            }
                            t.status = match nav.load {
                                LoadOutcome::Loading => "Loading…",
                                LoadOutcome::Failed => {
                                    "Page failed to load · check the address and retry"
                                }
                                LoadOutcome::Stopped => "Stopped",
                                _ => "Ready",
                            }
                            .into();
                            if *id == s.active
                                && w.resource::<Focus>().and_then(|f| f.entity) != Some(s.address)
                            {
                                replace_field_text(w, s.address, &site_name(&t.url));
                            }
                            s.dirty = true;
                        }
                    }
                    BrowserEvent::Found { text, found } => {
                        // Only the latest search of the page in front speaks.
                        if *id == s.active && text == s.sought && s.missed == found {
                            s.missed = !found;
                            s.dirty = true;
                        }
                    }
                    BrowserEvent::Focused(true) if visible && *id == s.active => {
                        page_took_keys = true;
                    }
                    BrowserEvent::NewWindow { url } => {
                        // Only the page you're looking at opens tabs.
                        if visible && *id == s.active {
                            opened.push((*id, url));
                        }
                    }
                    BrowserEvent::Download(intent) => {
                        // An inactive/covered page must never open a device file panel.
                        if !visible || *id != s.active || prompted {
                            let _ = b.cancel_download(intent.token);
                            continue;
                        }
                        prompted = true;
                        let name = std::path::Path::new(&intent.suggested_name)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .filter(|n| !n.is_empty())
                            .unwrap_or("download");
                        let chosen = rfd::FileDialog::new()
                            .set_parent(&c.window)
                            .set_title("Save browser download")
                            .set_file_name(name)
                            .save_file();
                        let result = if let Some(path) = chosen {
                            b.accept_download(intent.token, &path)
                        } else {
                            b.cancel_download(intent.token)
                        };
                        if let Err(error) = result {
                            let _ = b.cancel_download(intent.token);
                            if let Some(t) = s.tabs.iter_mut().find(|t| t.id == *id) {
                                t.status = format!("Download not saved: {error}");
                                s.dirty = true;
                            }
                        }
                    }
                    BrowserEvent::FileInput(intent) => {
                        if !visible || *id != s.active || prompted {
                            let _ = b.cancel_file_input(intent.token);
                            continue;
                        }
                        prompted = true;
                        let dialog = rfd::FileDialog::new()
                            .set_parent(&c.window)
                            .set_title("Choose files to share with this website");
                        let paths = if intent.multiple {
                            dialog.pick_files().unwrap_or_default()
                        } else {
                            dialog.pick_file().into_iter().collect()
                        };
                        if let Err(error) = b.provide_file_input(intent.token, &paths) {
                            let _ = b.cancel_file_input(intent.token);
                            if let Some(t) = s.tabs.iter_mut().find(|t| t.id == *id) {
                                t.status = format!("Files not shared: {error}");
                                s.dirty = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if page_took_keys {
            page_clicked(w, &mut s);
        }
        for (from, url) in opened {
            if open_beside(&mut s, from, &url).is_some() {
                let address = s.address;
                replace_field_text(w, address, &site_name(&url));
            }
        }
        let changed = s.dirty;
        w.insert_resource(s);
        if changed {
            sync(w);
            c.request_redraw();
        }
        (!self.browsers.is_empty()).then_some(Duration::from_millis(if visible {
            100
        } else {
            500
        }))
    }
}
#[cfg(all(target_os = "macos", feature = "native-browser"))]
/// You clicked into the page: the address or find field lets go of the
/// keys, which closes the suggestions, and an open menu closes as a click
/// anywhere else outside it would.
fn page_clicked(w: &mut World, s: &mut State) {
    let focus = w.resource::<Focus>().and_then(|f| f.entity);
    if focus.is_some_and(|f| {
        crate::surfaces::descendant(w, f, s.root) || crate::surfaces::descendant(w, f, s.drop)
    }) {
        w.resource_mut::<Focus>().unwrap().entity = None;
        s.dirty = true;
    }
    for e in w.entities_with::<AnchoredPopup>() {
        if !w.has::<Hidden>(e) && !w.has::<PassivePopup>(e) {
            close_popup(w, e, false);
        }
    }
}
#[cfg(not(all(target_os = "macos", feature = "native-browser")))]
impl Host {
    fn browse(&mut self, w: &mut World, _: rndr_render::NativeHostContext<'_>) -> Option<Duration> {
        if let Some(s) = w.resource_mut::<State>() {
            if !s.commands.is_empty() {
                s.commands.clear();
                for t in &mut s.tabs {
                    t.loading = false;
                    t.status = "Native browser unavailable on this build".into();
                }
                s.dirty = true;
            }
        }
        sync(w);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_admission() {
        assert_eq!(
            destination(" example.com/path ").unwrap(),
            "https://example.com/path"
        );
        assert_eq!(
            destination("localhost:3000").unwrap(),
            "http://localhost:3000/"
        );
        assert!(
            destination("cats and dogs")
                .unwrap()
                .contains("q=cats%20and%20dogs")
        );
        for raw in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "medousa://command",
            "data:text/html,hi",
            "https://user:pass@example.com",
            "",
            "https://x\n.com",
        ] {
            assert!(destination(raw).is_err(), "{raw}");
        }
    }
    #[test]
    fn commands_are_tab_scoped_and_inactive_chrome_cannot_navigate() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        let address = w.resource::<State>().unwrap().address;
        replace_field_text(w, address, "example.org");
        perform(w, Action::Go);
        perform(w, Action::New);
        let s = w.resource::<State>().unwrap();
        assert_eq!(s.commands.len(), 1);
        assert_eq!(s.commands[0].0, 1);
        assert_ne!(s.active, 1);
        let e = w.spawn((Action::Go,));
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Chat);
        activate(w, e);
        assert_eq!(w.resource::<State>().unwrap().commands.len(), 1);
        perform(w, Action::Close(1));
        assert!(w.resource::<State>().unwrap().commands.is_empty());
        assert!(crate::workshops::binding(w, crate::surfaces::SurfaceId::Web).is_none());
    }
    #[test]
    fn semantic_tab_requests_preserve_identity_and_browser_state() {
        let mut app = crate::ui::app();
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Web);
        perform(app.world_mut(), Action::New);
        let root = app.world().resource::<State>().unwrap().tabs_root;
        let strip = children_of(app.world(), root)[0];
        send(
            app.world_mut(),
            TabStripEvent {
                strip,
                kind: TabStripEventKind::Activated(TabId(1)),
            },
        );
        app.update();
        assert_eq!(app.world().resource::<State>().unwrap().active, 1);
        assert_eq!(children_of(app.world(), root)[0], strip);
        send(
            app.world_mut(),
            TabStripEvent {
                strip,
                kind: TabStripEventKind::CloseRequested(TabId(1)),
            },
        );
        app.update();
        let s = app.world().resource::<State>().unwrap();
        assert_eq!(s.active, 2);
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(children_of(app.world(), root)[0], strip);
    }
    #[test]
    fn compact_navigation_has_one_reload_stop_slot_and_disabled_history() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        let find = |w: &World, key| {
            w.entities_with::<Action>()
                .into_iter()
                .find(|e| match (w.get::<Action>(*e), key) {
                    (Some(Action::Command(Command::Back)), 1)
                    | (Some(Action::Command(Command::Reload)), 2)
                    | (Some(Action::Command(Command::Stop)), 3) => true,
                    _ => false,
                })
                .unwrap()
        };
        let back = find(w, 1);
        let reload = find(w, 2);
        let stop = find(w, 3);
        assert!(!w.get::<rndr_core::Button>(back).unwrap().enabled);
        assert!(!w.has::<Hidden>(reload));
        assert!(w.has::<Hidden>(stop));
        let s = w.resource_mut::<State>().unwrap();
        s.tabs[0].back = true;
        s.tabs[0].loading = true;
        sync(w);
        assert!(w.get::<rndr_core::Button>(back).unwrap().enabled);
        assert!(w.has::<Hidden>(reload));
        assert!(!w.has::<Hidden>(stop));
    }
    #[test]
    fn the_address_rests_as_the_site_and_opens_whole_to_edit() {
        assert_eq!(
            site_name("https://www.rust-lang.org/learn?x=1"),
            "rust-lang.org"
        );
        assert_eq!(site_name("http://localhost:3000/"), "localhost:3000");
        assert_eq!(site_name(""), "");
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        let address = w.resource::<State>().unwrap().address;
        assert!(request_focus(w, address));
        sync(w);
        replace_field_text(w, address, "www.rust-lang.org/learn");
        perform(w, Action::Go);
        // Sent: the keys are let go and the site's name shows.
        assert_ne!(w.resource::<Focus>().unwrap().entity, Some(address));
        assert_eq!(w.get::<Label>(address).unwrap().text, "rust-lang.org");
        // Back to edit: the whole address, chosen, ready to replace.
        assert!(request_focus(w, address));
        sync(w);
        let url = "https://www.rust-lang.org/learn";
        assert_eq!(w.get::<Label>(address).unwrap().text, url);
        let caret = w.get::<Caret>(address).copied().unwrap_or_default();
        assert_eq!((caret.anchor, caret.index), (0, url.len()));
        w.resource_mut::<Focus>().unwrap().entity = None;
        sync(w);
        assert_eq!(w.get::<Label>(address).unwrap().text, "rust-lang.org");
    }
    #[test]
    fn one_tab_needs_no_tab_row_and_an_empty_tab_says_where_to() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        let s = w.resource::<State>().unwrap().clone();
        assert!(w.has::<Hidden>(s.tabs_bar));
        assert!(!w.has::<Hidden>(s.start));
        assert!(w.has::<Hidden>(s.progress));
        replace_field_text(w, s.address, "example.org");
        perform(w, Action::Go);
        assert!(w.has::<Hidden>(s.start));
        // Loading: the sweep runs until the page answers.
        assert!(!w.has::<Hidden>(s.progress));
        assert!(rndr_core::motion::is_playing(
            w,
            s.sweep,
            rndr_core::motion::Prop::X
        ));
        perform(w, Action::New);
        assert!(!w.has::<Hidden>(s.tabs_bar));
        assert!(!w.has::<Hidden>(s.start));
        assert!(w.has::<Hidden>(s.progress));
        perform(w, Action::Close(1));
        assert!(w.has::<Hidden>(s.tabs_bar));
    }
    #[test]
    fn a_page_asking_for_a_new_window_opens_a_tab_beside_it() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        let mut s = w.resource::<State>().unwrap().clone();
        s.tabs.push(Tab::new(s.next));
        s.next += 1;
        assert_eq!(open_beside(&mut s, 1, "https://docs.rs/serde"), Some(3));
        let ids: Vec<_> = s.tabs.iter().map(|t| t.id).collect();
        assert_eq!((ids, s.active), (vec![1, 3, 2], 3));
        assert_eq!(s.tabs[1].title, "docs.rs");
        assert!(
            matches!(&s.commands[..], [(3, Command::Navigate(u))] if u == "https://docs.rs/serde")
        );
        // Only web addresses; a script's blank window opens nothing.
        for raw in [
            "",
            "about:blank",
            "javascript:alert(1)",
            "file:///etc/hosts",
        ] {
            assert_eq!(open_beside(&mut s, 1, raw), None, "{raw}");
        }
        // With no room for a tab, it opens where it was asked.
        while s.tabs.len() < MAX_TABS {
            s.tabs.push(Tab::new(s.next));
            s.next += 1;
        }
        assert_eq!(open_beside(&mut s, 1, "https://example.org/"), Some(1));
        assert_eq!(s.tabs.len(), MAX_TABS);
    }
    #[test]
    fn web_links_open_here_and_come_back_to_their_tab() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        follow(w, "https://example.org/guide");
        assert_eq!(crate::surfaces::active(w), crate::surfaces::SurfaceId::Web);
        let s = w.resource::<State>().unwrap();
        let first = s.active;
        assert_eq!(s.tabs[0].url, "https://example.org/guide");
        follow(w, "https://example.org/other");
        assert_eq!(w.resource::<State>().unwrap().tabs.len(), 2);
        follow(w, "https://example.org/guide");
        let s = w.resource::<State>().unwrap();
        assert_eq!((s.tabs.len(), s.active), (2, first));
        // Mail is the system's.
        follow(w, "mailto:someone@example.org");
        assert_eq!(take_url_requests(w), ["mailto:someone@example.org"]);
        assert_eq!(w.resource::<State>().unwrap().tabs.len(), 2);
    }
    fn key(w: &mut World, event: KeyEvent) -> usize {
        w.resource_mut::<Input>().unwrap().keys = vec![event];
        keyboard(w);
        w.resource::<Input>().unwrap().keys.len()
    }
    fn cmd(shift: bool) -> Modifiers {
        Modifiers {
            super_key: true,
            shift,
            ..Default::default()
        }
    }
    #[test]
    fn browser_keys_open_close_reopen_and_move_between_tabs() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        w.insert_resource(Platform::Mac);
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        let s = w.resource::<State>().unwrap().clone();
        // ⌘L takes the address, ⌘ chords still work while it has the keys.
        assert_eq!(key(w, KeyEvent::character('l', cmd(false))), 0);
        assert_eq!(w.resource::<Focus>().unwrap().entity, Some(s.address));
        replace_field_text(w, s.address, "one.test");
        perform(w, Action::Go);
        assert_eq!(key(w, KeyEvent::character('t', cmd(false))), 0);
        replace_field_text(w, s.address, "two.test");
        perform(w, Action::Go);
        assert_eq!(key(w, KeyEvent::character('t', cmd(false))), 0);
        replace_field_text(w, s.address, "three.test");
        perform(w, Action::Go);
        let urls = |w: &World| -> Vec<String> {
            let s = w.resource::<State>().unwrap();
            s.tabs.iter().map(|t| site_name(&t.url)).collect()
        };
        assert_eq!(urls(w), ["one.test", "two.test", "three.test"]);
        let front = |w: &World| {
            let s = w.resource::<State>().unwrap();
            site_name(&s.tabs.iter().find(|t| t.id == s.active).unwrap().url)
        };
        // ⌘1 and ⌘9: first and last. ⌃Tab and ⌃⇧Tab wrap around.
        key(w, KeyEvent::character('1', cmd(false)));
        assert_eq!(front(w), "one.test");
        let ctrl = |shift| Modifiers {
            ctrl: true,
            shift,
            ..Default::default()
        };
        key(w, KeyEvent::named(NamedKey::Tab, ctrl(true)));
        assert_eq!(front(w), "three.test");
        key(w, KeyEvent::named(NamedKey::Tab, ctrl(false)));
        assert_eq!(front(w), "one.test");
        key(w, KeyEvent::character('9', cmd(false)));
        assert_eq!(front(w), "three.test");
        // ⌘W on the middle tab brings its neighbour forward; ⇧⌘T puts it back.
        key(w, KeyEvent::character('2', cmd(false)));
        key(w, KeyEvent::character('w', cmd(false)));
        assert_eq!(urls(w), ["one.test", "three.test"]);
        assert_eq!(front(w), "three.test");
        key(w, KeyEvent::character('t', cmd(true)));
        assert_eq!(urls(w), ["one.test", "two.test", "three.test"]);
        assert_eq!(front(w), "two.test");
        // Nothing left to reopen: nothing happens.
        key(w, KeyEvent::character('t', cmd(true)));
        assert_eq!(urls(w).len(), 3);
        // ⌘R reloads the tab in front; a plain letter is left for the page.
        w.resource_mut::<State>().unwrap().commands.clear();
        assert_eq!(key(w, KeyEvent::character('r', cmd(false))), 0);
        let s = w.resource::<State>().unwrap();
        assert!(matches!(&s.commands[..], [(id, Command::Reload)] if *id == s.active));
        assert_eq!(key(w, KeyEvent::character('r', Modifiers::default())), 1);
    }
    #[test]
    fn escape_lets_go_of_an_edit_or_stops_a_load() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        w.insert_resource(Platform::Mac);
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        let address = w.resource::<State>().unwrap().address;
        replace_field_text(w, address, "www.rust-lang.org");
        perform(w, Action::Go);
        w.resource_mut::<State>().unwrap().commands.clear();
        key(w, KeyEvent::character('l', cmd(false)));
        replace_field_text(w, address, "half typ");
        key(w, KeyEvent::named(NamedKey::Escape, Modifiers::default()));
        assert_ne!(w.resource::<Focus>().unwrap().entity, Some(address));
        assert_eq!(w.get::<Label>(address).unwrap().text, "rust-lang.org");
        assert!(w.resource::<State>().unwrap().commands.is_empty());
        // Not editing, and the page is still loading: Escape stops it.
        key(w, KeyEvent::named(NamedKey::Escape, Modifiers::default()));
        assert!(matches!(
            w.resource::<State>().unwrap().commands[..],
            [(_, Command::Stop)]
        ));
    }
    fn labels(w: &World) -> Vec<String> {
        w.query::<Label>()
            .iter()
            .map(|(_, l)| l.text.clone())
            .collect()
    }
    #[test]
    fn history_ranks_pages_you_go_back_to() {
        let mut m = memory::Memory::default();
        m.visit("https://www.rust-lang.org/", "Rust", 1);
        m.visit("https://docs.rs/serde", "serde - Rust", 2);
        m.visit("https://www.rust-lang.org/learn", "Learn Rust", 3);
        m.visit("https://docs.rs/serde", "", 4);
        m.visit("https://docs.rs/serde", "", 5);
        // One tile per site, the most visited first; a later empty title
        // keeps the one it had.
        let most: Vec<_> = m.most_visited(8).iter().map(|v| v.url.clone()).collect();
        assert_eq!(
            most,
            ["https://docs.rs/serde", "https://www.rust-lang.org/learn"]
        );
        assert_eq!(m.history.last().unwrap().title, "serde - Rust");
        // A site starting with what you typed comes first, then by visits.
        let found: Vec<_> = m
            .matching("rust", 8)
            .iter()
            .map(|v| v.url.clone())
            .collect();
        assert_eq!(found[0], "https://www.rust-lang.org/learn");
        assert_eq!(found.len(), 3);
        assert!(m.matching("rust learn", 8).len() == 1);
        assert!(m.matching("  ", 8).is_empty());
    }
    #[test]
    fn last_time_s_tabs_come_back_asleep_and_load_when_shown() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        let memory = memory::Memory {
            tabs: vec![
                memory::Kept {
                    url: "https://one.test/".into(),
                    title: "One".into(),
                },
                memory::Kept {
                    url: "javascript:alert(1)".into(),
                    title: "Never".into(),
                },
                memory::Kept {
                    url: "https://two.test/".into(),
                    title: String::new(),
                },
            ],
            active: 1,
            closed: vec![("https://gone.test/".into(), 0)],
            ..Default::default()
        };
        restore(w, memory);
        let s = w.resource::<State>().unwrap();
        let kept: Vec<_> = s.tabs.iter().map(|t| (t.title.clone(), t.asleep)).collect();
        assert_eq!(kept, [("One".into(), true), ("two.test".into(), true)]);
        assert!(
            s.commands.is_empty(),
            "nothing loads before the browser is shown"
        );
        assert_eq!(s.closed.len(), 1);
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        update(w);
        let s = w.resource::<State>().unwrap();
        let front = s.tabs.iter().find(|t| t.id == s.active).unwrap();
        assert_eq!(front.url, "https://two.test/");
        assert!(matches!(&s.commands[..], [(_, Command::Navigate(u))] if u == "https://two.test/"));
        assert!(s.tabs[0].asleep);
        let first = s.tabs[0].id;
        perform(w, Action::Select(first));
        assert!(!w.resource::<State>().unwrap().tabs[0].asleep);
        // What is open is kept for next time.
        remember(w);
        let r = w.resource::<Remembered>().unwrap();
        assert_eq!(r.memory.tabs.len(), 2);
        assert_eq!(r.memory.active, 0);
    }
    #[test]
    fn typing_suggests_open_tabs_and_history_and_arrows_choose() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        w.insert_resource(Platform::Mac);
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        {
            let r = w.resource_mut::<Remembered>().unwrap();
            r.memory
                .visit("https://www.rust-lang.org/learn", "Learn Rust", 1);
            r.memory.visit("https://example.org/", "Example", 2);
        }
        let s = w.resource::<State>().unwrap().clone();
        replace_field_text(w, s.address, "docs.rs/rustc");
        perform(w, Action::Go);
        key(w, KeyEvent::character('t', cmd(false)));
        // An empty tab shows the pages you go back to.
        assert!(labels(w).iter().any(|l| l == "Where to?"));
        assert!(labels(w).iter().any(|l| l == "rust-lang.org"));
        replace_field_text(w, s.address, "rust");
        sync(w);
        let rows = w.resource::<State>().unwrap().picks.clone();
        assert_eq!(
            rows,
            [
                Pick::Go(destination("rust").unwrap()),
                Pick::Switch(1),
                Pick::Go("https://www.rust-lang.org/learn".into()),
            ]
        );
        // ↓↓ then Enter opens the page from history in this tab.
        assert_eq!(
            key(
                w,
                KeyEvent::named(NamedKey::ArrowDown, Modifiers::default())
            ),
            0
        );
        key(
            w,
            KeyEvent::named(NamedKey::ArrowDown, Modifiers::default()),
        );
        key(
            w,
            KeyEvent::named(NamedKey::ArrowDown, Modifiers::default()),
        );
        assert_eq!(w.resource::<State>().unwrap().pick, 2);
        perform(w, Action::Go);
        let s = w.resource::<State>().unwrap();
        let front = s.tabs.iter().find(|t| t.id == s.active).unwrap();
        assert_eq!(front.url, "https://www.rust-lang.org/learn");
        assert!(!s.shown);
        let address = s.address;
        // With nothing suggested, arrows are left alone.
        assert_eq!(
            key(
                w,
                KeyEvent::named(NamedKey::ArrowDown, Modifiers::default())
            ),
            1
        );
        // Picking an open tab goes to it instead of opening it twice.
        request_focus(w, address);
        sync(w);
        replace_field_text(w, address, "rustc");
        sync(w);
        let n = w
            .resource::<State>()
            .unwrap()
            .picks
            .iter()
            .position(|p| *p == Pick::Switch(1))
            .unwrap();
        perform(w, Action::Pick(n));
        let s = w.resource::<State>().unwrap();
        assert_eq!((s.active, s.tabs.len()), (1, 2));
    }
    #[test]
    fn closed_tabs_wait_on_the_new_tab_page_until_history_is_cleared() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        let s = w.resource::<State>().unwrap().clone();
        replace_field_text(w, s.address, "one.test");
        perform(w, Action::Go);
        perform(w, Action::New);
        replace_field_text(w, s.address, "two.test");
        perform(w, Action::Go);
        perform(w, Action::Close(1));
        perform(w, Action::New);
        assert!(labels(w).iter().any(|l| l == "Recently closed"));
        perform(w, Action::ReopenAt(0));
        let s = w.resource::<State>().unwrap();
        let front = s.tabs.iter().find(|t| t.id == s.active).unwrap();
        assert_eq!(front.url, "https://one.test/");
        assert_eq!(s.tabs.len(), 2, "the empty tab was used");
        perform(w, Action::Close(s.active));
        perform(w, Action::New);
        assert!(labels(w).iter().any(|l| l == "Clear history"));
        perform(w, Action::Forget);
        assert!(w.resource::<State>().unwrap().closed.is_empty());
        assert!(
            !labels(w)
                .iter()
                .any(|l| l == "Recently closed" || l == "Clear history")
        );
    }
    #[test]
    fn asking_medousa_starts_a_chat_about_the_page_in_front() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        w.insert_resource(Platform::Mac);
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        // Nothing to ask about on an empty tab.
        assert!(question(w.resource::<State>().unwrap()).is_none());
        let address = w.resource::<State>().unwrap().address;
        replace_field_text(w, address, "www.rust-lang.org/learn");
        perform(w, Action::Go);
        w.resource_mut::<State>().unwrap().tabs[0].title = "Learn Rust".into();
        assert_eq!(key(w, KeyEvent::character('a', cmd(true))), 0);
        assert_eq!(crate::surfaces::active(w), crate::surfaces::SurfaceId::Chat);
        assert_eq!(
            crate::ui::composer_draft(w).0,
            "About the page “Learn Rust” (https://www.rust-lang.org/learn):\n\n"
        );
    }
    #[test]
    fn modals_and_popups_suspend_guest() {
        let mut w = World::new();
        assert!(!occluded(&w));
        let modal = w.spawn((Modal,));
        assert!(occluded(&w));
        w.insert(modal, Hidden);
        assert!(!occluded(&w));
        // Menus and tooltips are painted over the page instead.
        w.spawn((
            AnchoredPopup {
                anchor: modal,
                max_height: 160.,
                closed: |_, _| {},
            },
            Rect {
                x: 40.,
                y: 200.,
                w: 90.,
                h: 30.,
            },
        ));
        assert!(!occluded(&w));
        // An open menu is marked modal to catch clicks outside it, and still
        // leaves the page up.
        let anchor = w.spawn((Layout::row(),));
        let menu = w.spawn((
            AnchoredPopup {
                anchor,
                max_height: 160.,
                closed: |_, _| {},
            },
            Rect::default(),
            Modal,
        ));
        assert!(!occluded(&w));
        w.remove::<AnchoredPopup>(menu);
        assert!(occluded(&w));
    }
    #[test]
    fn viewport_and_tab_strip_are_bounded_at_small_sizes() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(760., 540.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Web);
        for _ in 0..MAX_TABS + 3 {
            perform(app.world_mut(), Action::New);
        }
        for _ in 0..5 {
            app.update();
        }
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert_eq!(s.tabs.len(), MAX_TABS);
        let viewport = w.get::<Rect>(s.viewport).unwrap();
        // The tabs are up in the titlebar, scrolling within the window.
        assert!(titled(w, s));
        let strip = w.get::<Rect>(s.strip.unwrap().scroll).unwrap();
        assert!(viewport.w > 300. && viewport.h > 200., "{viewport:?}");
        assert!(viewport.x >= crate::surfaces::RAIL_WIDTH);
        assert!(viewport.x + viewport.w <= 761.);
        assert!(strip.x + strip.w <= 761., "{strip:?}");
        assert!(strip.y < viewport.y);
        assert!(w.has::<Hidden>(s.tabs_bar));
    }
    #[test]
    #[ignore = "GPU browser chrome visual acceptance"]
    fn chrome_visual_acceptance() {
        use std::sync::Arc;
        let mut app = crate::ui::app();
        app.world_mut()
            .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
        let mut exporter = rndr_render::Exporter::new().unwrap();
        std::fs::create_dir_all("verification").unwrap();
        // Time moves, so fades and slides finish before each picture.
        let clock = ManualClock::handle();
        app.set_clock(clock.clone());
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Web);
        for (width, height, dark, name) in [
            (1200, 850, true, "wide"),
            (760, 540, true, "narrow"),
            (1200, 850, false, "light"),
            (1200, 850, true, "page"),
            (1200, 850, true, "tabs"),
            (760, 540, false, "tabs-narrow"),
            (1200, 850, true, "find"),
            (760, 540, false, "find-narrow"),
            (1200, 850, true, "start"),
            (1200, 850, true, "suggest"),
            (1200, 850, false, "start-light"),
        ] {
            if name == "find" {
                // Searching a zoomed page for something it doesn't hold.
                let w = app.world_mut();
                perform(w, Action::Find);
                let find = w.resource::<State>().unwrap().find;
                replace_field_text(w, find, "borrow checker");
                perform(w, Action::Zoom(1));
                perform(w, Action::Zoom(1));
                let s = w.resource_mut::<State>().unwrap();
                s.sought = "borrow checker".into();
                s.missed = true;
                s.dirty = true;
                sync(w);
            }
            if name == "start" {
                perform(app.world_mut(), Action::FindClose);
                // History and a closed tab to come back to, on a new tab.
                let w = app.world_mut();
                let r = w.resource_mut::<Remembered>().unwrap();
                for (i, (url, title)) in [
                    ("https://www.rust-lang.org/learn", "Learn Rust"),
                    ("https://docs.rs/serde", "serde - Rust"),
                    ("https://github.com/EntasisLabs", "EntasisLabs"),
                    ("https://news.ycombinator.com/", "Hacker News"),
                    ("http://localhost:3000/", "Dev server"),
                ]
                .into_iter()
                .enumerate()
                {
                    for _ in 0..(5 - i) {
                        r.memory.visit(url, title, i as i64);
                    }
                }
                let s = w.resource_mut::<State>().unwrap();
                s.closed.push(("https://news.ycombinator.com/".into(), 1));
                perform(w, Action::New);
            }
            if name == "suggest" {
                let w = app.world_mut();
                let address = w.resource::<State>().unwrap().address;
                request_focus(w, address);
                sync(w);
                replace_field_text(w, address, "rust");
                sync(w);
                perform_key_down(w);
            }
            if name == "page" || name == "tabs" {
                // A page loading, read at rest: its site's name and padlock.
                let w = app.world_mut();
                let s = w.resource_mut::<State>().unwrap();
                let t = s.tabs.iter_mut().find(|t| t.id == s.active).unwrap();
                t.url = "https://www.rust-lang.org/learn".into();
                t.title = "Learn Rust".into();
                t.loading = true;
                s.dirty = true;
                let address = s.address;
                replace_field_text(w, address, &site_name("https://www.rust-lang.org/learn"));
                sync(w);
            }
            if name == "tabs" {
                perform(app.world_mut(), Action::New);
                let w = app.world_mut();
                let s = w.resource_mut::<State>().unwrap();
                let t = s.tabs.last_mut().unwrap();
                t.url = "http://localhost:3000/".into();
                t.title = "Dev server".into();
                s.dirty = true;
                let address = s.address;
                w.resource_mut::<Focus>().unwrap().entity = None;
                replace_field_text(w, address, &site_name("http://localhost:3000/"));
                sync(w);
            }
            publish_system_appearance(
                app.world_mut(),
                SystemAppearance {
                    dark: Some(dark),
                    ..Default::default()
                },
            );
            app.world_mut()
                .insert_resource(Viewport::new(width as f32, height as f32));
            for _ in 0..60 {
                clock.advance(Duration::from_millis(16));
                app.update();
            }
            let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                exporter
                    .render_frame(Some(world), frame, width, height, 1.)
                    .unwrap()
            });
            image::save_buffer(
                format!("verification/native-browser-{name}.png"),
                &image.rgba,
                image.width,
                image.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        }
    }
    fn perform_key_down(w: &mut World) {
        press(w, Key::Move(1));
    }
    fn paged(urls: &[&str]) -> App {
        let mut app = crate::ui::app();
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Web);
        for (i, url) in urls.iter().enumerate() {
            if i > 0 {
                perform(app.world_mut(), Action::New);
            }
            let s = app.world_mut().resource_mut::<State>().unwrap();
            let t = s.tabs.last_mut().unwrap();
            (t.url, t.title) = ((*url).into(), format!("Page {i}"));
            s.dirty = true;
        }
        // A new tab slides into place.
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(50));
            app.update();
        }
        app
    }
    fn tab(w: &World, i: usize) -> Entity {
        let s = w.resource::<State>().unwrap();
        let root = s.strip.unwrap().list;
        let mut tabs = w.entities_with::<rndr_core::Tab>();
        tabs.retain(|e| crate::surfaces::descendant(w, *e, root));
        tabs.sort_by(|a, b| {
            let x = |e: &Entity| w.get::<Rect>(*e).unwrap().x;
            x(a).total_cmp(&x(b))
        });
        tabs[i]
    }
    #[test]
    fn tab_menu_acts_on_its_own_tab() {
        use crate::menus::tests::{labels, middle, pick, right_click};
        let mut app = paged(&["https://one.test/", "https://two.test/"]);
        let open = |app: &mut App, i: usize| {
            let at = middle(app.world(), tab(app.world(), i));
            right_click(app, at);
        };
        open(&mut app, 0);
        let items = [
            "Reload",
            "Duplicate tab",
            "Copy address",
            "Open in default browser",
            "Ask Medousa about this page",
            "Close tab",
            "Close other tabs",
        ];
        assert_eq!(labels(app.world()), items);
        pick(&mut app, "Copy address");
        let copied = &app.world().resource::<Clipboard>().unwrap().text;
        assert_eq!(copied, "https://one.test/");

        open(&mut app, 0);
        pick(&mut app, "Reload");
        open(&mut app, 0);
        pick(&mut app, "Duplicate tab");
        // The copy slides in beside its tab, moving the one after it along.
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(50));
            app.update();
        }
        let s = app.world().resource::<State>().unwrap();
        assert!(matches!(s.commands[..], [(1, Command::Reload), (3, _)]));
        let ids: Vec<_> = s.tabs.iter().map(|t| t.id).collect();
        assert_eq!((ids, s.active), (vec![1, 3, 2], 3));
        assert_eq!(s.tabs[1].url, "https://one.test/");

        open(&mut app, 2);
        pick(&mut app, "Close other tabs");
        let s = app.world().resource::<State>().unwrap();
        assert_eq!((s.tabs.len(), s.active), (1, 2));
    }
    #[test]
    #[ignore = "GPU capture of the suggestions"]
    fn suggestions_visual_acceptance() {
        let mut app = paged(&["https://www.rust-lang.org/", "https://docs.rs/"]);
        if let Some(r) = app.world_mut().resource_mut::<Remembered>() {
            r.memory
                .visit("https://www.rust-lang.org/learn", "Learn Rust", 1);
            r.memory.visit("https://rustup.rs/", "rustup", 2);
        }
        let address = app.world().resource::<State>().unwrap().address;
        let _ = request_focus(app.world_mut(), address);
        app.update();
        replace_field_text(app.world_mut(), address, "rust");
        app.update();
        crate::ui::visual_tests::render_dark(&mut app, "browser-suggestions");
    }
    #[test]
    #[ignore = "GPU capture of the address"]
    fn address_visual_acceptance() {
        let mut app = paged(&["https://www.google.com/search?q=google"]);
        crate::ui::visual_tests::render_dark(&mut app, "browser-address-rest");
        let address = app.world().resource::<State>().unwrap().address;
        let _ = request_focus(app.world_mut(), address);
        app.update();
        crate::ui::visual_tests::render_dark(&mut app, "browser-address");
        for name in ["browser-address-rest", "browser-address"] {
            let path = format!("verification/{name}.png");
            let image = image::open(&path).unwrap();
            let bar = image.crop_imm(60, 40, 1140, 60);
            bar.resize(1140 * 3, 60 * 3, image::imageops::FilterType::Nearest)
                .save(&path)
                .unwrap();
        }
    }
    #[test]
    #[ignore = "GPU capture of the tab menu"]
    fn tab_menu_visual_acceptance() {
        let mut app = paged(&["https://one.test/", "https://two.test/"]);
        crate::menus::tests::render(&mut app, "browser-menu", |w| tab(w, 0));
    }
    #[test]
    fn retained_tabs_and_close_last() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        perform(w, Action::New);
        let second = w.resource::<State>().unwrap().active;
        assert_eq!(w.resource::<State>().unwrap().tabs.len(), 2);
        perform(w, Action::Select(1));
        perform(w, Action::Close(1));
        assert_eq!(w.resource::<State>().unwrap().active, second);
        perform(w, Action::Close(second));
        assert_eq!(w.resource::<State>().unwrap().tabs.len(), 1);
        let id = w.resource::<State>().unwrap().active;
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Chat);
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        assert_eq!(w.resource::<State>().unwrap().active, id);
    }
    fn sent(w: &World) -> Vec<String> {
        let s = w.resource::<State>().unwrap();
        s.commands
            .iter()
            .filter_map(|(_, c)| match c {
                Command::Find(text, back) => Some(format!("find {text} {back}")),
                Command::Zoom(z) => Some(format!("zoom {z}")),
                _ => None,
            })
            .collect()
    }
    #[test]
    fn find_searches_as_you_type_and_steps_through_matches() {
        let mut app = paged(&["https://one.test/"]);
        let w = app.world_mut();
        w.insert_resource(Platform::Mac);
        w.resource_mut::<State>().unwrap().commands.clear();
        assert_eq!(key(w, KeyEvent::character('f', cmd(false))), 0);
        let s = w.resource::<State>().unwrap().clone();
        assert!(s.finding && !w.has::<Hidden>(s.find_bar));
        assert_eq!(w.resource::<Focus>().unwrap().entity, Some(s.find));
        replace_field_text(w, s.find, "rust");
        app.update();
        let w = app.world_mut();
        assert_eq!(sent(w), ["find rust false"]);
        // Return goes on, ⇧Return back, ⌘G and ⇧⌘G the same.
        let enter = |shift| {
            KeyEvent::named(
                NamedKey::Enter,
                Modifiers {
                    shift,
                    ..Default::default()
                },
            )
        };
        assert_eq!(key(w, enter(false)), 0);
        assert_eq!(key(w, enter(true)), 0);
        assert_eq!(key(w, KeyEvent::character('g', cmd(true))), 0);
        assert_eq!(
            sent(w),
            [
                "find rust false",
                "find rust false",
                "find rust true",
                "find rust true"
            ]
        );
        // Nothing found says so, once the page answers.
        w.resource_mut::<State>().unwrap().missed = true;
        w.resource_mut::<State>().unwrap().dirty = true;
        sync(w);
        let note = w.resource::<State>().unwrap().find_note;
        assert_eq!(w.get::<Label>(note).unwrap().text, "No matches");
        // Escape puts the bar away; Return in the address is the address's.
        assert_eq!(
            key(w, KeyEvent::named(NamedKey::Escape, Modifiers::default())),
            0
        );
        let s = w.resource::<State>().unwrap().clone();
        assert!(!s.finding && w.has::<Hidden>(s.find_bar));
        request_focus(w, s.address);
        assert_eq!(key(w, enter(false)), 1);
    }
    #[test]
    fn find_needs_a_page() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        w.insert_resource(Platform::Mac);
        crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
        assert_eq!(key(w, KeyEvent::character('f', cmd(false))), 0);
        assert!(!w.resource::<State>().unwrap().finding);
        assert!(!owns_zoom(w));
    }
    #[test]
    fn zoom_keys_zoom_the_page_in_front_and_leave_reading_text_alone() {
        let mut app = paged(&["https://one.test/", "https://two.test/"]);
        let w = app.world_mut();
        w.resource_mut::<State>().unwrap().commands.clear();
        // The address lets go, so the page is in front.
        w.resource_mut::<Focus>().unwrap().entity = None;
        sync(w);
        assert!(owns_zoom(w));
        let scale = w.resource::<rndr_ui::UiTheme>().unwrap().reading_scale;
        let fire = |w: &mut World, action: &str| {
            w.resource_mut::<KeymapFired>().unwrap().actions = vec![action.into()];
            crate::native_style::reading_zoom(w);
            keyboard(w);
        };
        fire(w, "reading.zoom-in");
        fire(w, "reading.zoom-in");
        let s = w.resource::<State>().unwrap().clone();
        assert_eq!(s.tabs[1].zoom, 1.25);
        assert_eq!(s.tabs[0].zoom, 1.);
        assert!(!w.has::<Hidden>(s.zoom));
        // The button's text is drawn next frame.
        app.update();
        let w = app.world_mut();
        let mut labels = Vec::new();
        let mut stack = vec![s.zoom];
        while let Some(e) = stack.pop() {
            labels.extend(w.get::<Label>(e).map(|l| l.text.clone()));
            stack.extend(children_of(w, e));
        }
        assert_eq!(labels, ["125%"]);
        assert_eq!(
            w.resource::<rndr_ui::UiTheme>().unwrap().reading_scale,
            scale
        );
        // Each tab keeps its own zoom.
        perform(w, Action::Select(1));
        assert!(w.has::<Hidden>(s.zoom));
        perform(w, Action::Select(2));
        fire(w, "reading.zoom-reset");
        assert_eq!(sent(w), ["zoom 1.1", "zoom 1.25", "zoom 1"]);
        assert!(w.has::<Hidden>(s.zoom));
    }
    #[test]
    fn zoom_steps_stop_at_either_end() {
        assert_eq!(zoom_step(1., 1), 1.1);
        assert_eq!(zoom_step(1., -1), 0.9);
        assert_eq!(zoom_step(3., 1), 3.);
        assert_eq!(zoom_step(0.5, -1), 0.5);
        assert_eq!(zoom_step(1.3, -1), 1.25);
        assert_eq!(zoom_step(2., 0), 1.);
    }
    #[test]
    fn tabs_sit_in_the_titlebar_and_come_back_for_a_workspace_pane() {
        let mut app = paged(&["https://one.test/", "https://two.test/"]);
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert!(titled(w, s));
        assert!(w.has::<Hidden>(s.tabs_bar));
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Workspace);
        app.update();
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert!(!titled(w, s));
        assert!(!w.has::<Hidden>(s.tabs_bar));
        assert_eq!(w.get::<Layout>(s.tabs_root).unwrap().height, Size::Px(36.));
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Web);
        app.update();
        let w = app.world();
        assert!(titled(w, w.resource::<State>().unwrap()));
    }
    #[test]
    fn typing_drops_suggestions_over_the_page() {
        let mut app = paged(&["https://one.test/"]);
        let w = app.world_mut();
        w.resource_mut::<Focus>().unwrap().entity = None;
        sync(w);
        let s = w.resource::<State>().unwrap().clone();
        assert!(!s.shown && !s.dropped);
        assert!(w.has::<Hidden>(s.drop));
        request_focus(w, s.address);
        sync(w);
        let now = w.resource::<State>().unwrap();
        assert!(!now.shown && !now.dropped, "clicking the address alone");
        replace_field_text(w, s.address, "rust");
        sync(w);
        let now = w.resource::<State>().unwrap();
        // The page stays; the suggestions hang from the address over it,
        // keeping the keys with the field.
        assert!(!now.shown && now.dropped);
        assert!(!now.picks.is_empty());
        assert!(!w.has::<Hidden>(s.drop));
        assert!(w.has::<PassivePopup>(s.drop));
        assert_eq!(w.get::<AnchoredPopup>(s.drop).unwrap().anchor, s.field);
        assert!(choosing(w));
        assert!(!occluded(w));
        // An empty tab keeps its start view behind them.
        perform(w, Action::New);
        sync(w);
        assert!(w.resource::<State>().unwrap().shown);
    }
    #[cfg(all(target_os = "macos", feature = "native-browser"))]
    #[test]
    fn clicking_into_the_page_closes_the_suggestions() {
        let mut app = paged(&["https://one.test/"]);
        let w = app.world_mut();
        let address = w.resource::<State>().unwrap().address;
        // Focusing the address shows the whole of it first.
        request_focus(w, address);
        sync(w);
        replace_field_text(w, address, "rust");
        sync(w);
        assert!(w.resource::<State>().unwrap().dropped);
        let mut s = w.resource::<State>().unwrap().clone();
        page_clicked(w, &mut s);
        w.insert_resource(s);
        sync(w);
        let s = w.resource::<State>().unwrap();
        assert!(!s.dropped && s.picks.is_empty());
        assert!(w.has::<Hidden>(s.drop));
    }
}
