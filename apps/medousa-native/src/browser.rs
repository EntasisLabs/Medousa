//! Device-local browsing. No daemon credentials, artifact bridge or agent tools.
use crate::menus::Menu;
use rndr_core::*;
use rndr_ui::{
    Typography, UiId,
    controls::{Button, ButtonProps, ButtonVariant, HostIntent, IconButton},
    tabs::{TabId, TabSpec, TabStrip, TabStripEvent, TabStripEventKind, TabStripProps},
};
use std::time::Duration;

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
        }
    }
}
#[derive(Clone)]
enum Command {
    Navigate(String),
    Back,
    Forward,
    Reload,
    Stop,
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
    /// The tab `n` places along, wrapping.
    Step(i32),
    /// The tab at this place; past the end, the last.
    Nth(usize),
    Go,
    Command(Command),
}
impl Component for Action {}
#[derive(Clone)]
struct State {
    tabs: Vec<Tab>,
    active: u64,
    next: u64,
    tabs_root: Entity,
    address: Entity,
    viewport: Entity,
    status: Entity,
    /// The tab row, shown once there is more than one tab.
    tabs_bar: Entity,
    /// Padlock, warning or search mark at the start of the address.
    site: Entity,
    /// A thin track under the toolbar while the page loads, and its sweep.
    progress: Entity,
    sweep: Entity,
    /// What an empty tab shows instead of a blank page.
    blank: Entity,
    commands: Vec<(u64, Command)>,
    /// Pages closed, newest last, with the place each tab had.
    closed: Vec<(String, usize)>,
    dirty: bool,
    /// The address field had the keys last frame.
    editing: bool,
    /// The sweep is running.
    sweeping: bool,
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
fn button(w: &mut World, p: Entity, text: &str, action: Action, key: u64, width: f32) {
    let mut props = ButtonProps::new(text, HostIntent::Command(key));
    props.variant = ButtonVariant::Quiet;
    props.name = Some(match &action {
        Action::New => "New browser tab".into(),
        Action::Close(_) => "Close browser tab".into(),
        Action::Go => "Navigate to address or search".into(),
        Action::Command(Command::Back) => "Back".into(),
        Action::Command(Command::Forward) => "Forward".into(),
        Action::Command(Command::Reload) => "Reload page".into(),
        Action::Command(Command::Stop) => "Stop loading".into(),
        _ => text.into(),
    });
    let icon = match &action {
        Action::New => Some(Icon::Plus),
        Action::Close(_) => Some(Icon::X),
        Action::Command(Command::Back) => Some(Icon::ChevronLeft),
        Action::Command(Command::Forward) => Some(Icon::ChevronRight),
        Action::Command(Command::Reload) => Some(Icon::RefreshCw),
        Action::Command(Command::Stop) => Some(Icon::X),
        _ => None,
    };
    let handle = if let Some(icon) = icon {
        let name = props.name.clone().unwrap();
        let h = IconButton::icon(w, p, UiId(key), icon, &name, props).unwrap();
        // The hint names the key that does the same.
        let stroke = match &action {
            Action::New => Some(Keystroke::character('t')),
            Action::Command(Command::Back) => Some(Keystroke::character('[')),
            Action::Command(Command::Forward) => Some(Keystroke::character(']')),
            Action::Command(Command::Reload) => Some(Keystroke::character('r')),
            Action::Command(Command::Stop) => Some(Keystroke::character('.')),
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
        crate::native_style::action_hint(w, h.root, &hint);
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
        height: Size::Px(32.),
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
    let site = w.spawn((
        Layout {
            width: Size::Px(28.),
            height: Size::Fill,
            ..Layout::column()
        },
        Label::new(Icon::Search.scalar().to_string()),
        LabelBox::CONTENT,
        rndr_ui::UiStyle {
            foreground: Some(crate::native_style::secondary().into()),
            typography: Some(Typography::Caption),
            ..Default::default()
        },
    ));
    set_parent(w, site, address_frame);
    w.insert(
        site,
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    );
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
    let spacer = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(1.),
        ..Layout::row()
    },));
    set_parent(w, spacer, bar);
    button(w, bar, "", Action::New, 0x4252ffff, 32.);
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
    let blank = crate::native_style::landing(
        w,
        viewport,
        Icon::Globe,
        "Where to?",
        "Type an address, or anything to search the web.",
    )
    .root;
    w.insert_resource(State {
        tabs: vec![Tab::new(1)],
        active: 1,
        next: 2,
        tabs_root,
        address,
        viewport,
        status,
        tabs_bar,
        site,
        progress,
        sweep,
        blank,
        commands: Vec::new(),
        closed: Vec::new(),
        dirty: true,
        editing: false,
        sweeping: false,
    });
    sync(w);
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
    crate::surfaces::select(w, crate::surfaces::SurfaceId::Web);
    if crate::surfaces::active(w) != crate::surfaces::SurfaceId::Web {
        return false;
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
    if crate::surfaces::active(w) != crate::surfaces::SurfaceId::Web {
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
            if let Some(t) = s.tabs.iter().find(|t| t.id == id) {
                s.active = id;
                show_address(w, s.address, &t.url);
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
            }
            let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
            show_address(w, s.address, &t.url);
            s.dirty = true;
        }
        Action::Reload(id) => s.commands.push((id, Command::Reload)),
        Action::Reopen => {
            let Some((url, at)) = s.closed.pop() else {
                return;
            };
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
        Action::Command(c) => {
            let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
            let available = match c {
                Command::Back => t.back,
                Command::Forward => t.forward,
                Command::Stop => t.loading,
                Command::Reload => !t.url.is_empty(),
                Command::Navigate(_) => true,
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
            // Holding a key steps once; only tab-to-tab keeps going.
            Some(key) if !event.repeat || matches!(key, Key::Step(_)) => {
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
    if Keystroke::named(NamedKey::Escape).matches(event, platform) {
        return Some(Key::Escape);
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
    let (active, address) = (s.active, s.address);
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
        Key::Escape => perform(w, Action::Command(Command::Stop)),
        Key::Act(make) => perform(w, make(active)),
        Key::Plain(make) => perform(w, make()),
        Key::Step(n) => perform(w, Action::Step(n)),
        Key::Nth(n) => perform(w, Action::Nth(n)),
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
    if crate::surfaces::active(w) != crate::surfaces::SurfaceId::Web {
        return;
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
    sync(w);
}
/// Browser-only styling on RNDR's semantic strip; interaction stays RNDR-owned.
pub fn layout(w: &mut World) {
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
        for id in s.tabs.iter().map(|t| t.id) {
            if let Some(e) = strip.tab(w, TabId(id)) {
                crate::menus::attach(w, e, move |w| tab_menu(w, id));
            }
        }
        if s.tabs.len() > 1 {
            w.remove::<Hidden>(s.tabs_bar);
        } else {
            w.insert(s.tabs_bar, Hidden);
        }
        let t = s.tabs.iter().find(|t| t.id == s.active).unwrap();
        if t.url.is_empty() {
            w.remove::<Hidden>(s.blank);
        } else {
            w.insert(s.blank, Hidden);
        }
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
                typography: Some(Typography::Caption),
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
            _ => continue,
        };
        let (key, icon, name) = match a {
            Action::Command(Command::Back) => (0x42520001, Icon::ChevronLeft, "Back"),
            Action::Command(Command::Forward) => (0x42520002, Icon::ChevronRight, "Forward"),
            Action::Command(Command::Reload) => (0x42520003, Icon::RefreshCw, "Reload page"),
            Action::Command(Command::Stop) => (0x42520004, Icon::X, "Stop loading"),
            Action::New => (0x4252ffff, Icon::Plus, "New browser tab"),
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
fn occluded(w: &World) -> bool {
    w.entities_with::<Modal>()
        .iter()
        .chain(w.entities_with::<AnchoredPopup>().iter())
        .any(|e| {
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
        }
        self.artifacts.detach(w);
    }
}
#[cfg(all(target_os = "macos", feature = "native-browser"))]
impl Host {
    fn browse(&mut self, w: &mut World, c: rndr_render::NativeHostContext<'_>) -> Option<Duration> {
        use rndr_browser::{Browser, BrowserEvent, ClientRect, LoadOutcome};
        let active = crate::surfaces::active(w) == crate::surfaces::SurfaceId::Web;
        let visible = active && c.visible && !occluded(w);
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
        for (id, b) in &mut self.browsers {
            if visible && *id == s.active && rect.w > 0. && rect.h > 0. {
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
                            t.url = nav.url;
                            t.title = if nav.title.is_empty() {
                                "Browser".into()
                            } else {
                                nav.title
                            };
                            t.back = nav.can_go_back;
                            t.forward = nav.can_go_forward;
                            t.loading = nav.load == LoadOutcome::Loading;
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
        assert!(!w.has::<Hidden>(s.blank));
        assert!(w.has::<Hidden>(s.progress));
        replace_field_text(w, s.address, "example.org");
        perform(w, Action::Go);
        assert!(w.has::<Hidden>(s.blank));
        // Loading: the sweep runs until the page answers.
        assert!(!w.has::<Hidden>(s.progress));
        assert!(rndr_core::motion::is_playing(
            w,
            s.sweep,
            rndr_core::motion::Prop::X
        ));
        perform(w, Action::New);
        assert!(!w.has::<Hidden>(s.tabs_bar));
        assert!(!w.has::<Hidden>(s.blank));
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
    #[test]
    fn modals_and_popups_suspend_guest() {
        let mut w = World::new();
        assert!(!occluded(&w));
        let modal = w.spawn((Modal,));
        assert!(occluded(&w));
        w.insert(modal, Hidden);
        assert!(!occluded(&w));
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
        let strip = w.get::<Rect>(s.tabs_root).unwrap();
        assert!(viewport.w > 300. && viewport.h > 200., "{viewport:?}");
        assert!(viewport.x >= crate::surfaces::RAIL_WIDTH);
        assert!(viewport.x + viewport.w <= 761.);
        assert!(strip.x + strip.w <= 761.);
        assert!(w.has::<Clip>(s.tabs_root));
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
        ] {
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
        let root = children_of(w, s.tabs_root)[0];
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
}
