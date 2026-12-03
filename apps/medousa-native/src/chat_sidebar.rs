//! Chat history presentation mirrors SessionSidebar + sessionHistoryGroups.
//! Wire summaries stay intact; grouping never changes catalog indices/routes.
use super::*;
use chrono::{DateTime, Local, NaiveDate, Utc};
use medousa_types::SessionHistorySummary;
use std::collections::HashSet;

const SECTION: u64 = 80;
const FAMILY: u64 = 1 << 48;
const LABELS: [&str; 5] = ["Today", "Yesterday", "Previous 7 days", "Older", "Pinned"];
type Pins = HashMap<String, HashSet<String>>;
use rndr_ui::menu::{MenuAt, MenuHandle, MenuItem, MenuPicked, open_menu};
const ROW_OPEN: u64 = 0x5347_1001;
const ROW_PIN: u64 = 0x5347_1002;
const ROW_RENAME: u64 = 0x5347_1003;
const ROW_DELETE: u64 = 0x5347_1004;
const ROW_FORK: u64 = 0x5347_1005;
const ROW_CONFIRM: u64 = 0x5347_1006;
const ROW_CANCEL: u64 = 0x5347_1007;
const ROW_RELOAD: u64 = 0x5347_1008;
const ROW_CONTEXT: u64 = 0x5347_1009;
#[derive(Clone)]
struct RowTarget {
    session: String,
    authority: String,
}
impl Component for RowTarget {}
struct RowMenu {
    handle: MenuHandle,
    target: RowTarget,
    anchor: Entity,
}
struct RowDialog {
    root: Entity,
    field: Option<Entity>,
    target: RowTarget,
}
/// A row's session is still listed, or is the open conversation (which may
/// sit beyond the loaded page of history), under the same authority.
fn target_current(world: &World, target: &RowTarget) -> bool {
    let known = world.resource::<Model>().is_some_and(|m| {
        m.sessions.iter().any(|r| r.0 == target.session)
            || m.chat.session() == Some(target.session.as_str())
    });
    if let Some(key) = crate::routing::SessionKey::parse(&target.session) {
        return key.authority == target.authority && known;
    }
    scope(world).as_deref() == Some(target.authority.as_str()) && known
}
/// Read the existing RNDR context gesture/menu events; no competing input system.
/// Invoked by the conversation event pass, including keyboard Menu/Shift+F10.
pub(super) fn input(world: &mut World) {
    ensure(world);
    let retired = world
        .resource::<State>()
        .unwrap()
        .dialog
        .as_ref()
        .filter(|d| !world.is_alive(d.root) || world.has::<Hidden>(d.root))
        .map(|d| d.root);
    if let Some(root) = retired {
        world.resource_mut::<State>().unwrap().dialog = None;
        if world.is_alive(root) {
            despawn(world, root);
        }
    }
    for event in rndr_core::events::<MenuPicked>(world).to_vec() {
        let matches = world
            .resource::<State>()
            .unwrap()
            .menu
            .as_ref()
            .is_some_and(|m| m.handle.root == event.menu);
        if !matches {
            continue;
        }
        let menu = world.resource_mut::<State>().unwrap().menu.take().unwrap();
        if !target_current(world, &menu.target) {
            continue;
        }
        match event.item {
            ROW_OPEN => conversations::open(world, Some(menu.target.session)),
            ROW_PIN => {
                let value = !pinned(world, &menu.target.session);
                set_pin(world, &menu.target.session, value);
            }
            ROW_FORK => dispatch(world, Command::Fork(menu.target.session, None)),
            ROW_RENAME | ROW_DELETE => {
                dialog(world, menu.anchor, menu.target, event.item == ROW_RENAME)
            }
            ROW_RELOAD => super::action(world, RELOAD),
            ROW_CONTEXT => super::action(world, DETAILS),
            _ => {}
        }
    }
    for event in rndr_core::events::<SecondaryPress>(world).to_vec() {
        let Some(target) = world.get::<RowTarget>(event.entity).cloned() else {
            continue;
        };
        if !target_current(world, &target) {
            continue;
        }
        let mut entries = vec![MenuItem::new(ROW_OPEN, "Open conversation").into()];
        entries.extend(session_entries(world, &target));
        if let Ok(handle) = open_menu(world, event.entity, MenuAt::Point(event.at), &entries) {
            world.resource_mut::<State>().unwrap().menu = Some(RowMenu {
                handle,
                target,
                anchor: event.entity,
            });
        }
    }
}
/// Pin, rename, fork and delete, shared by a row's context menu and the
/// open conversation's menu so both read and behave the same.
fn session_entries(world: &World, target: &RowTarget) -> Vec<rndr_ui::menu::MenuEntry> {
    let ready = world.resource::<State>().unwrap().pins_ready;
    vec![
        MenuItem::new(
            ROW_PIN,
            if pinned(world, &target.session) {
                "Unpin conversation"
            } else {
                "Pin conversation"
            },
        )
        .enabled(ready)
        .into(),
        MenuItem::new(ROW_RENAME, "Rename conversation…").into(),
        MenuItem::new(ROW_FORK, "Fork conversation").into(),
        MenuItem::new(ROW_DELETE, "Delete conversation…")
            .danger()
            .into(),
    ]
}
/// The open conversation's menu, from the window band's ⋯ button.
pub(super) fn conversation_menu(world: &mut World, anchor: Entity) {
    ensure(world);
    let Some(session) = world
        .resource::<Model>()
        .and_then(|m| m.chat.session().map(str::to_owned))
    else {
        return;
    };
    let Some(authority) = crate::routing::SessionKey::parse(&session)
        .map(|k| k.authority)
        .or_else(|| scope(world))
    else {
        return;
    };
    let target = RowTarget { session, authority };
    if !target_current(world, &target) {
        return;
    }
    if let Some(old) = world.resource_mut::<State>().unwrap().menu.take() {
        old.handle.close(world);
    }
    let details = world.resource::<Model>().unwrap().details_open;
    let mut entries = session_entries(world, &target);
    let delete = entries.pop().unwrap();
    entries.extend([
        MenuItem::new(ROW_RELOAD, "Reload conversation").into(),
        rndr_ui::menu::MenuEntry::Separator,
        MenuItem::new(ROW_CONTEXT, "Context & sticky notes")
            .checked(details)
            .into(),
        rndr_ui::menu::MenuEntry::Separator,
        delete,
    ]);
    if let Ok(handle) = open_menu(world, anchor, MenuAt::Below, &entries) {
        world.resource_mut::<State>().unwrap().menu = Some(RowMenu {
            handle,
            target,
            anchor,
        });
    }
}
fn dialog(world: &mut World, anchor: Entity, target: RowTarget, rename: bool) {
    if let Some(old) = world.resource_mut::<State>().unwrap().dialog.take() {
        close_popup(world, old.root, false);
        despawn(world, old.root);
    }
    let root = world.spawn((
        Layout {
            width: Size::Px(320.),
            height: Size::Hug,
            padding: 12.,
            gap: 10.,
            ..Layout::column()
        },
        AnchoredPopup {
            anchor,
            max_height: 300.,
            closed: |_, _| {},
        },
        Hidden,
        rndr_ui::UiStyle {
            background: Some(rndr_ui::Token::Overlay.into()),
            ..Default::default()
        },
        Radius(visual::CONTROL_RADIUS),
        Semantics {
            name: Some(
                if rename {
                    "Rename conversation"
                } else {
                    "Delete conversation"
                }
                .into(),
            ),
            ..Default::default()
        },
    ));
    let title = world
        .resource::<Model>()
        .unwrap()
        .sessions
        .iter()
        .find(|r| r.0 == target.session)
        .map(|r| r.1.clone())
        .unwrap_or_default();
    text(
        world,
        root,
        if rename {
            "Rename conversation"
        } else {
            "Permanently delete this conversation?"
        },
        Typography::Label,
    )
    .unwrap();
    text(world, root, &title, Typography::Secondary).unwrap();
    let field = if rename {
        let field = world.spawn((
            Layout {
                width: Size::Fill,
                height: Size::Px(32.),
                ..Layout::row()
            },
            Label::new(&title),
            TextField,
            Focusable,
            Placeholder::new("Conversation title"),
        ));
        set_parent(world, field, root);
        Some(field)
    } else {
        text(
            world,
            root,
            "This removes its saved history. Closing a tab does not delete history.",
            Typography::Secondary,
        )
        .unwrap();
        None
    };
    let actions = container(
        world,
        Some(root),
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 8.,
            ..Layout::row()
        },
    );
    button(world, actions, ROW_CANCEL, "Cancel", true);
    let mut props = ButtonProps::new(
        if rename {
            "Save name"
        } else {
            "Delete conversation"
        },
        HostIntent::Command(ROW_CONFIRM),
    );
    if !rename {
        props.variant = controls::ButtonVariant::Destructive;
    }
    let confirm = controls::Button::mount(world, actions, UiId(ROW_CONFIRM), props).unwrap();
    world.resource_mut::<State>().unwrap().dialog = Some(RowDialog {
        root,
        field,
        target,
    });
    if open_popup(world, root) {
        request_focus(world, field.unwrap_or(confirm.root));
    }
}
fn dialog_action(world: &mut World, id: u64) -> bool {
    if id != ROW_CONFIRM && id != ROW_CANCEL {
        return false;
    }
    let Some(dialog) = world.resource_mut::<State>().unwrap().dialog.take() else {
        return true;
    };
    let valid = target_current(world, &dialog.target);
    let title = dialog
        .field
        .and_then(|e| world.get::<Label>(e))
        .map(|l| l.text.trim().to_owned());
    // Empty rename leaves the confirmation open and focused rather than silently closing it.
    if id == ROW_CONFIRM && valid && title.as_ref().is_some_and(|s| s.is_empty()) {
        if let Some(field) = dialog.field {
            request_focus(world, field);
        }
        world.resource_mut::<State>().unwrap().dialog = Some(dialog);
        return true;
    }
    close_popup(world, dialog.root, true);
    despawn(world, dialog.root);
    if id == ROW_CONFIRM && valid {
        let command = if let Some(title) = title {
            Command::Rename {
                session: dialog.target.session,
                title,
            }
        } else {
            Command::Delete(dialog.target.session)
        };
        dispatch(world, command);
    }
    true
}
/// Device-local preferences, scoped by daemon authority, never session facts.
/// Disk work runs off the render thread and failures remain visible.
struct PinStore {
    save: std::sync::mpsc::Sender<Pins>,
    updates: std::sync::Mutex<std::sync::mpsc::Receiver<Result<Option<Pins>, String>>>,
}
fn pin_store(path: std::path::PathBuf) -> PinStore {
    let (save, requests) = std::sync::mpsc::channel::<Pins>();
    let (out, updates) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let loaded = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Pins>(&bytes).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Pins::new()),
            Err(e) => Err(e.to_string()),
        };
        let _ = out.send(loaded.map(Some));
        while let Ok(mut pins) = requests.recv() {
            // Only the latest complete preference snapshot needs saving.
            while let Ok(newer) = requests.try_recv() {
                pins = newer;
            }
            let result = (|| -> Result<(), String> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let bytes = serde_json::to_vec(&pins).map_err(|e| e.to_string())?;
                let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
                std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
                std::fs::rename(temporary, &path).map_err(|e| e.to_string())
            })();
            let _ = out.send(result.map(|_| None));
        }
    });
    PinStore {
        save,
        updates: std::sync::Mutex::new(updates),
    }
}
#[cfg(test)]
pub(super) fn expand_fixture_groups(world: &mut World) {
    ensure(world);
    world.resource_mut::<State>().unwrap().collapsed.clear();
    world.resource_mut::<Model>().unwrap().sidebar_key.clear();
}
fn ensure(world: &mut World) {
    if world.resource::<State>().is_none() {
        let mut state = State::default();
        // Tests never read or write a principal's real preferences.
        if !cfg!(test) {
            state.store = Some(pin_store(
                medousa_desktop_host::paths::medousa_config_dir().join("native-chat-pins.json"),
            ));
        } else {
            state.pins_ready = true;
        }
        world.insert_resource(state);
    }
    let updates: Vec<_> = world
        .resource::<State>()
        .unwrap()
        .store
        .as_ref()
        .map(|s| s.updates.lock().unwrap().try_iter().collect())
        .unwrap_or_default();
    for update in updates {
        match update {
            Ok(Some(pins)) => {
                let s = world.resource_mut::<State>().unwrap();
                s.pins = pins;
                s.pins_ready = true;
                s.revision += 1;
            }
            Ok(None) => {}
            Err(error) => {
                // A corrupt/unreadable file is not silently overwritten.
                world.resource_mut::<Model>().unwrap().chat.status =
                    format!("Could not load/save Chat pins: {error}");
            }
        }
    }
}
fn scope(world: &World) -> Option<String> {
    world
        .resource::<Model>()?
        .chat
        .snapshot()
        .map(|s| s.authority_id.clone())
        .filter(|s| !s.is_empty())
}
fn pinned(world: &World, session: &str) -> bool {
    crate::routing::SessionKey::parse(session)
        .map(|k| k.authority)
        .or_else(|| scope(world))
        .and_then(|scope| {
            world
                .resource::<State>()?
                .pins
                .get(&scope)
                .map(|p| p.contains(session))
        })
        .unwrap_or(false)
}
fn set_pin(world: &mut World, session: &str, value: bool) {
    ensure(world);
    let Some(scope) = crate::routing::SessionKey::parse(session)
        .map(|k| k.authority)
        .or_else(|| scope(world))
    else {
        return;
    };
    let s = world.resource_mut::<State>().unwrap();
    if !s.pins_ready {
        world.resource_mut::<Model>().unwrap().chat.status =
            "Chat pins unavailable until local preferences load successfully.".into();
        return;
    }
    let pins = s.pins.entry(scope).or_default();
    if value {
        pins.insert(session.into());
    } else {
        pins.remove(session);
    }
    s.revision += 1;
    if let Some(store) = &s.store {
        if store.save.send(s.pins.clone()).is_err() {
            world.resource_mut::<Model>().unwrap().chat.status =
                "Could not save Chat pins; local preference writer unavailable.".into();
        }
    }
}
#[derive(Default)]
pub(super) struct State {
    summaries: HashMap<String, SessionHistorySummary>,
    parent_titles: HashMap<String, String>,
    families: HashMap<String, crate::backend::SessionFamily>,
    expanded: HashSet<String>,
    revealed: Option<(String, String)>,
    header_chip: Option<(Entity, Entity)>,
    collapsed: HashSet<usize>,
    initialized: bool,
    sections: [Option<Entity>; 5],
    revision: u64,
    pins: Pins,
    pins_ready: bool,
    store: Option<PinStore>,
    menu: Option<RowMenu>,
    dialog: Option<RowDialog>,
}
pub(super) fn receive(world: &mut World, summaries: Vec<SessionHistorySummary>, append: bool) {
    ensure(world);
    let s = world.resource_mut::<State>().unwrap();
    if !append {
        s.summaries.clear();
    }
    for row in summaries {
        if let Some(title) = &row.display_name {
            s.parent_titles
                .insert(row.session_id.clone(), title.clone());
        }
        s.summaries.insert(row.session_id.clone(), row);
    }
    s.revision += 1;
}
pub(super) fn action(world: &mut World, id: u64) -> bool {
    ensure(world);
    if dialog_action(world, id) {
        return true;
    }
    if id == PIN || id == UNPIN {
        if let Some(session) = world
            .resource::<Model>()
            .unwrap()
            .chat
            .session()
            .map(str::to_owned)
        {
            set_pin(world, &session, id == PIN);
        }
        return true;
    }
    if let Some(index) = id.checked_sub(FAMILY)
        && let Some((session, _)) = world
            .resource::<Model>()
            .unwrap()
            .sessions
            .get(index as usize)
    {
        let session = session.clone();
        let state = world.resource_mut::<State>().unwrap();
        if !state.expanded.remove(&session) {
            state.expanded.insert(session);
        }
        state.revision += 1;
        return true;
    }
    if !(SECTION..SECTION + 5).contains(&id) {
        return false;
    }
    if !world.resource::<Model>().unwrap().search_query.is_empty() {
        return true;
    }
    let s = world.resource_mut::<State>().unwrap();
    let group = (id - SECTION) as usize;
    if !s.collapsed.remove(&group) {
        s.collapsed.insert(group);
    }
    s.revision += 1;
    true
}
fn bucket(timestamp: Option<DateTime<Utc>>, today: NaiveDate) -> usize {
    let Some(timestamp) = timestamp else {
        return 3;
    };
    let days = (today - timestamp.with_timezone(&Local).date_naive()).num_days();
    match days {
        ..=0 => 0,
        1 => 1,
        2..=7 => 2,
        _ => 3,
    }
}
pub(crate) fn receive_family(world: &mut World, family: crate::backend::SessionFamily) {
    ensure(world);
    let state = world.resource_mut::<State>().unwrap();
    if state.families.get(&family.parent) == Some(&family) {
        return;
    }
    if family.children.is_empty() {
        if state.families.remove(&family.parent).is_none() {
            return;
        }
    } else {
        state.families.insert(family.parent.clone(), family);
    }
    state.revision += 1;
}

fn show(w: &mut World, entity: Entity, visible: bool) {
    if visible {
        w.remove::<Hidden>(entity);
    } else {
        w.insert(entity, Hidden);
    }
}

pub(super) fn header(w: &mut World, parent: Entity) {
    ensure(w);
    let identity = container(
        w,
        Some(parent),
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 7.,
            ..Layout::row()
        },
    );
    w.insert(
        identity,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let chip = container(
        w,
        Some(identity),
        Layout {
            width: Size::Hug,
            height: Size::Px(22.),
            gap: 5.,
            ..Layout::row()
        },
    );
    w.insert(chip, Align::center());
    w.insert(chip, Padding::symmetric(0., 7.));
    plane(w, chip, visual::raised());
    w.insert(chip, Radius(6.));
    let icon = text(
        w,
        chip,
        &Icon::Cpu.scalar().to_string(),
        Typography::Caption,
    )
    .unwrap();
    w.insert(icon, visual::IconSize(12.));
    let label = text(w, chip, "", Typography::Caption).unwrap();
    w.insert(
        label,
        visual::FitLabel {
            label,
            extra: 0.,
            min: 0.,
            max: 120.,
        },
    );
    w.get_mut::<Label>(label).unwrap().overflow = TextOverflow::Ellipsis;
    show(w, chip, false);
    w.resource_mut::<State>().unwrap().header_chip = Some((chip, label));
}

// Keep both toolbar actions reachable at the minimum sidebar width.
fn fit_header(w: &mut World, chip: Entity, label: Entity) {
    let identity = w.get::<Parent>(chip).unwrap().entity;
    let header = w.get::<Parent>(identity).unwrap().entity;
    let width = w.get::<Rect>(identity).map_or(200., |r| r.w);
    let stacked = width < 136. && !w.has::<Hidden>(chip);
    let layout = w.get_mut::<Layout>(identity).unwrap();
    layout.axis = if stacked { Axis::Column } else { Axis::Row };
    layout.gap = if stacked { 2. } else { 7. };
    w.insert(
        identity,
        Align {
            items: if stacked { Items::Start } else { Items::Center },
            ..Default::default()
        },
    );
    w.get_mut::<Layout>(header).unwrap().height = Size::Px(if stacked { 46. } else { 32. });
    w.get_mut::<visual::FitLabel>(label).unwrap().max =
        (width - if stacked { 32. } else { 79. }).clamp(12., 120.);
}

fn age(timestamp: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let elapsed = now - timestamp;
    match elapsed.num_minutes() {
        ..=0 => "Now".into(),
        minutes @ 1..60 => format!("{minutes}m"),
        60..2880 => format!("{}h", elapsed.num_hours()),
        _ => timestamp.with_timezone(&Local).format("%b %-d").to_string(),
    }
}

#[derive(Default)]
struct FamilyLayout {
    children: HashMap<usize, Vec<usize>>,
    roots: HashMap<usize, usize>,
    titles: HashMap<usize, String>,
    from: HashMap<usize, String>,
}

fn family_layout(
    rows: &[(String, String)],
    state: &State,
    bots: &HashSet<&str>,
    pinned: &HashSet<usize>,
) -> FamilyLayout {
    let mut layout = FamilyLayout::default();
    let loaded: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .filter(|(_, (id, _))| !bots.contains(id.as_str()))
        .map(|(i, (id, _))| (id.as_str(), i))
        .collect();
    // A child with conflicting ownership stays independently reachable.
    let mut links = HashMap::new();
    for family in state.families.values() {
        for (child, title) in &family.children {
            links
                .entry(child.as_str())
                .and_modify(|link: &mut Option<(&str, &str)>| {
                    if link.is_some_and(|(parent, _)| parent != family.parent) {
                        *link = None;
                    }
                })
                .or_insert(Some((&family.parent, title)));
        }
    }
    for (child, summary) in &state.summaries {
        if let Some(facts) = &summary.sidebar {
            links.insert(
                child,
                facts
                    .parent_session_id
                    .as_deref()
                    .map(|parent| (parent, facts.assignment_title.as_deref().unwrap_or(""))),
            );
        }
    }
    for (&id, &index) in &loaded {
        let Some(&(parent, task)) = links.get(id).and_then(Option::as_ref) else {
            continue;
        };
        let mut seen = HashSet::from([id]);
        let mut current = parent;
        let mut root = None;
        let cyclic = loop {
            if !seen.insert(current) {
                break true;
            }
            if let Some(&i) = loaded.get(current) {
                root = Some(i);
            } else {
                break false;
            }
            let Some(&(next, _)) = links.get(current).and_then(Option::as_ref) else {
                break false;
            };
            current = next;
        };
        if cyclic {
            continue;
        }
        let from = loaded
            .get(parent)
            .map(|&i| &rows[i].1)
            .or_else(|| state.parent_titles.get(parent))
            .or_else(|| state.families.get(parent).map(|f| &f.title));
        if let Some(title) = from {
            layout.from.insert(index, title.clone());
        }
        if rows[index].1.eq_ignore_ascii_case("Medousa Coder")
            || rows[index].1.trim().is_empty()
            || state.summaries.get(id).is_some_and(|s| {
                s.display_name
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .is_empty()
            })
        {
            if !task.is_empty() {
                layout.titles.insert(index, task.to_owned());
            }
        }
        if let Some(root) = root
            && !pinned.contains(&index)
        {
            layout.roots.insert(index, root);
        }
    }
    for i in 0..rows.len() {
        if let Some(&root) = layout.roots.get(&i) {
            layout.children.entry(root).or_default().push(i);
        }
    }
    layout
}

#[derive(Clone, Copy)]
struct RowFace {
    meta: Entity,
    age: Entity,
    turns: Entity,
    branch: Entity,
    arm: Entity,
    toggle: Option<Entity>,
}
impl Component for RowFace {}

fn style_row(
    w: &mut World,
    h: controls::ControlHandle,
    index: usize,
    title: &str,
    metadata: Option<(String, usize)>,
    status: Option<&medousa_app_core::session_sidebar::Status>,
    nested: bool,
    compact: bool,
    expanded: Option<bool>,
) {
    let face = w.get::<Parent>(h.label).unwrap().entity;
    w.insert(
        face,
        Padding {
            left: if nested { 33. } else { 18. },
            right: if metadata.is_some() && !compact {
                status.map_or(86., |status| {
                    (status.label.len() as f32 * 7. + 18.).max(60.)
                })
            } else {
                4.
            },
            bottom: if metadata.is_some() && compact {
                16.
            } else {
                0.
            },
            ..Default::default()
        },
    );
    w.insert(
        face,
        Align {
            justify: Justify::Center,
            items: Items::Start,
        },
    );
    let mut parts = if let Some(parts) = w.get::<RowFace>(h.root) {
        *parts
    } else {
        let meta = container(
            w,
            Some(h.root),
            Layout {
                width: Size::Hug,
                height: Size::Fill,
                gap: 5.,
                ..Layout::row()
            },
        );
        w.insert(
            meta,
            Align {
                justify: Justify::End,
                items: Items::Center,
            },
        );
        w.insert(meta, IgnorePointer);
        let age = text(w, meta, "", Typography::Caption).unwrap();
        w.get_mut::<Layout>(age).unwrap().width = Size::Hug;
        let count = container(
            w,
            Some(meta),
            Layout {
                width: Size::Px(35.),
                height: Size::Hug,
                gap: 3.,
                ..Layout::row()
            },
        );
        w.insert(
            count,
            Align {
                justify: Justify::End,
                items: Items::Center,
            },
        );
        let glyph = text(
            w,
            count,
            &Icon::MessageCircle.scalar().to_string(),
            Typography::Caption,
        )
        .unwrap();
        w.insert(glyph, visual::IconSize(11.));
        let turns = text(w, count, "", Typography::Caption).unwrap();
        w.get_mut::<Layout>(turns).unwrap().width = Size::Hug;
        let branch = container(
            w,
            Some(h.root),
            Layout {
                width: Size::Px(1.),
                height: Size::Px(18.),
                ..Layout::column()
            },
        );
        w.insert(
            branch,
            Absolute {
                left: Some(16.),
                top: Some(0.),
                ..Default::default()
            },
        );
        plane(w, branch, visual::stroke());
        let arm = container(
            w,
            Some(h.root),
            Layout {
                width: Size::Px(9.),
                height: Size::Px(1.),
                ..Layout::row()
            },
        );
        w.insert(
            arm,
            Absolute {
                top: Some(17.),
                left: Some(16.),
                ..Default::default()
            },
        );
        plane(w, arm, visual::stroke());
        w.insert(arm, IgnorePointer);
        w.insert(branch, IgnorePointer);
        RowFace {
            meta,
            age,
            turns,
            branch,
            arm,
            toggle: None,
        }
    };
    let position = if compact {
        Absolute {
            left: Some(if nested { 42. } else { 27. }),
            bottom: Some(5.),
            ..Default::default()
        }
    } else {
        Absolute {
            right: Some(9.),
            top: Some(0.),
            bottom: Some(0.),
            ..Default::default()
        }
    };
    w.get_mut::<Layout>(parts.meta).unwrap().height =
        if compact { Size::Px(15.) } else { Size::Fill };
    w.insert(parts.meta, position);
    show(w, parts.meta, metadata.is_some());
    if let Some((age, count)) = metadata {
        w.get_mut::<Label>(parts.age).unwrap().text =
            status.map(|s| s.label.clone()).unwrap_or(age);
        use medousa_app_core::session_sidebar::StatusTone;
        let ink = match status.map(|s| s.tone) {
            Some(StatusTone::Attention) => Token::WarningText,
            Some(StatusTone::Review) => Token::InfoText,
            Some(StatusTone::Running) => Token::Accent,
            _ => Token::Secondary,
        };
        w.insert(
            parts.age,
            UiStyle {
                typography: Some(Typography::Caption),
                foreground: Some(ink.into()),
                ..Default::default()
            },
        );
        let count_group = w.get::<Parent>(parts.turns).unwrap().entity;
        show(w, count_group, status.is_none());
        w.get_mut::<Label>(parts.turns).unwrap().text = count.to_string();
    }
    show(w, parts.branch, nested);
    show(w, parts.arm, nested);
    if let Some(open) = expanded {
        let icon = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let verb = if open { "Collapse" } else { "Expand" };
        let name = format!("{verb} related chats for {title}");
        let mut props = ButtonProps::new(&name, HostIntent::Command(FAMILY + index as u64));
        props.variant = controls::ButtonVariant::Quiet;
        let toggle =
            controls::IconButton::icon(w, h.root, UiId(FAMILY + index as u64), icon, &name, props)
                .unwrap();
        // Let the row's selection show through the icon button. Its outer
        // keyboard focus ring and independent hit target still belong to RNDR.
        let icon_face = w.get::<Parent>(toggle.label).unwrap().entity;
        let icon_border = w.get::<Parent>(icon_face).unwrap().entity;
        for layer in [icon_face, icon_border] {
            w.insert(
                layer,
                UiStyle {
                    background: Some(rndr_ui::UiColor::Explicit(Color::TRANSPARENT)),
                    ..Default::default()
                },
            );
        }
        *w.get_mut::<Layout>(toggle.root).unwrap() = Layout {
            width: Size::Px(21.),
            height: Size::Px(26.),
            ..Layout::column()
        };
        w.insert(
            toggle.root,
            Absolute {
                left: Some(1.),
                top: Some(4.),
                ..Default::default()
            },
        );
        w.insert(toggle.label, visual::IconSize(12.));
        parts.toggle = Some(toggle.root);
    }
    if let Some(toggle) = parts.toggle {
        show(w, toggle, expanded.is_some());
    }
    w.insert(h.root, parts);
}

pub(super) fn render(
    world: &mut World,
    parent: Entity,
    rows: &[(String, String)],
    selected: Option<&str>,
    authority: Option<String>,
) {
    ensure(world);
    let s = world.resource_mut::<State>().unwrap();
    if !s.initialized {
        s.collapsed.insert(3);
        s.initialized = true;
    }
    let revision = s.revision;
    let now = Utc::now();
    let today = now.with_timezone(&Local).date_naive();
    let bots: HashSet<_> = rows
        .iter()
        .filter(|(id, _)| crate::bots::is_bot_session(world, id))
        .map(|(id, _)| id.as_str())
        .collect();
    let owners: Vec<_> = rows
        .iter()
        .map(|(id, _)| {
            crate::routing::SessionKey::parse(id)
                .map(|k| k.authority)
                .or_else(|| authority.clone())
        })
        .collect();
    let unique: HashSet<_> = owners.iter().flatten().collect();
    let mixed = unique.len() > 1;
    let workshop = if mixed {
        None
    } else {
        unique
            .iter()
            .next()
            .map(|owner| crate::workshops::source_label(world, owner))
    };
    let compact = world
        .get::<Rect>(parent)
        .is_some_and(|rect| rect.w > 0. && rect.w < 245.);
    let query = world.resource::<Model>().unwrap().search_query.clone();
    let bot_indices: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, (id, _))| bots.contains(id.as_str()))
        .map(|(i, _)| i)
        .collect();
    let key = format!(
        "{rows:?}{selected:?}{}{revision}{compact}{workshop:?}{authority:?}{bot_indices:?}{query}",
        now.timestamp() / 60
    );
    if let Some((chip, label)) = world.resource::<State>().unwrap().header_chip {
        fit_header(world, chip, label);
    }
    if world.resource::<Model>().unwrap().sidebar_key == key {
        return;
    }
    world.resource_mut::<Model>().unwrap().sidebar_key = key;
    let searching = !query.trim().is_empty();
    if let Some((chip, label)) = world.resource::<State>().unwrap().header_chip {
        show(world, chip, workshop.is_some());
        world.get_mut::<Label>(label).unwrap().text = workshop.unwrap_or_default();
    }
    let s = world.resource::<State>().unwrap();
    let pins: HashSet<usize> = rows
        .iter()
        .enumerate()
        .filter(|(i, (id, _))| {
            owners[*i]
                .as_ref()
                .and_then(|owner| s.pins.get(owner))
                .is_some_and(|pins| pins.contains(id))
        })
        .map(|(i, _)| i)
        .collect();
    let families = family_layout(rows, s, &bots, &pins);
    let group_for = |i: usize| {
        if pins.contains(&i) {
            4
        } else {
            bucket(
                s.summaries.get(&rows[i].0).and_then(|s| s.last_timestamp),
                today,
            )
        }
    };
    let mut groups: [Vec<usize>; 5] = Default::default();
    for (i, (id, _)) in rows.iter().enumerate() {
        if !bots.contains(id.as_str()) && (searching || !families.roots.contains_key(&i)) {
            groups[group_for(i)].push(i);
        }
    }
    let reveal = rows
        .iter()
        .position(|(id, _)| Some(id.as_str()) == selected)
        .and_then(|i| {
            families
                .roots
                .get(&i)
                .map(|&root| (rows[i].0.clone(), rows[root].0.clone(), group_for(root)))
        });
    let s = world.resource_mut::<State>().unwrap();
    if let Some((child, root, group)) = reveal {
        if !searching
            && s.revealed
                .as_ref()
                .is_none_or(|(c, r)| c != &child || r != &root)
        {
            s.expanded.insert(root.clone());
            s.collapsed.remove(&group);
            s.revealed = Some((child, root));
        }
    } else {
        s.revealed = None;
    }
    let collapsed = s.collapsed.clone();
    let expanded = s.expanded.clone();
    // Mount sections in canonical order even when the first catalog omits a bucket.
    for g in 0..5 {
        if world.resource::<State>().unwrap().sections[g].is_none() {
            let section = container(
                world,
                Some(parent),
                Layout {
                    width: Size::Fill,
                    height: Size::Hug,
                    gap: 2.,
                    ..Layout::column()
                },
            );
            world.resource_mut::<State>().unwrap().sections[g] = Some(section);
        }
    }
    // Pins are a destination above recency, not duplicated in chronological groups.
    if !groups[4].is_empty() {
        let sections = world.resource::<State>().unwrap().sections;
        if let Some(children) = world.get_mut::<Children>(parent) {
            let pin = sections[4].unwrap();
            children.list.retain(|e| *e != pin);
            children.list.insert(0, pin);
        }
    }
    for group in children_of(world, parent) {
        world.insert(group, Hidden);
    }
    for group in world
        .resource::<State>()
        .unwrap()
        .sections
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
    {
        for child in children_of(world, group) {
            world.insert(child, Hidden);
        }
    }
    for (g, indices) in groups.iter().enumerate().filter(|(_, v)| !v.is_empty()) {
        // A retained section survives selection/search/collapse without rebuilding controls.
        let section = world.resource::<State>().unwrap().sections[g].unwrap();
        world.remove::<Hidden>(section);
        let hidden = !searching && collapsed.contains(&g);

        let mut props = ButtonProps::new(LABELS[g], HostIntent::Command(SECTION + g as u64));
        props.enabled = !searching;
        props.variant = controls::ButtonVariant::Quiet;
        let h = controls::NavigationRow::mount(
            world,
            section,
            UiId(SECTION + g as u64),
            props,
            NavigationMeta {
                secondary: Some(indices.len().to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        *world.get_mut::<Layout>(h.root).unwrap() = Layout {
            width: Size::Fill,
            height: Size::Px(visual::SECTION_HEIGHT),
            padding: 4.,
            ..Layout::row()
        };
        visual::section_heading(world, h.label);
        if let Some(face) = world.get::<Parent>(h.label).map(|p| p.entity) {
            visual::disclosure(world, h.root, face, !hidden);
        }
        world.insert(
            h.root,
            Semantics {
                name: Some(LABELS[g].into()),
                description: if searching {
                    "Search results stay expanded"
                } else if hidden {
                    "Collapsed"
                } else {
                    "Expanded"
                }
                .into(),
                ..Default::default()
            },
        );
        visual::trailing_meta(world, h);
        show(world, h.root, !searching);
        if hidden {
            continue;
        }
        let mut ordered = vec![h.root];
        for &root in indices {
            let children = families.children.get(&root);
            let open = expanded.contains(&rows[root].0);
            let nested = children
                .into_iter()
                .flatten()
                .copied()
                .filter(|_| !searching && open);
            for i in std::iter::once(root).chain(nested) {
                let (id, title) = &rows[i];
                let title = families.titles.get(&i).unwrap_or(title);
                let title = if title.trim().is_empty() {
                    "Untitled chat"
                } else {
                    title.as_str()
                };
                let source = if mixed && (i == root || searching) {
                    owners[i]
                        .as_ref()
                        .map(|o| crate::workshops::source_label(world, o))
                } else {
                    None
                };
                let secondary = match (source, families.from.get(&i).filter(|_| searching)) {
                    (Some(source), Some(parent)) => Some(format!("{source} · From {parent}")),
                    (None, Some(parent)) => Some(format!("From {parent}")),
                    (source, None) => source,
                };
                let summary = world.resource::<State>().unwrap().summaries.get(id);
                let facts = summary.and_then(|s| s.sidebar.as_ref());
                let context = facts.and_then(medousa_app_core::session_sidebar::context);
                let secondary = match (context, secondary) {
                    (Some(context), Some(source)) => Some(format!("{context} · {source}")),
                    (context, source) => context.or(source),
                };
                let status = facts.and_then(|f| {
                    medousa_app_core::session_sidebar::status(f, !open && i == root && !searching)
                });
                let metadata = summary.map(|s| {
                    (
                        s.last_timestamp.map(|ts| age(ts, now)).unwrap_or_default(),
                        s.turns,
                    )
                });
                let mut props = ButtonProps::new(title, HostIntent::Command(SESSION + i as u64));
                props.description = metadata
                    .as_ref()
                    .map(|(age, n)| format!("{age} · {n} turns"))
                    .unwrap_or_default();
                if let Some(status) = &status {
                    props.description = format!("{} · {}", status.label, props.description);
                }
                if let Some(tree) = facts.and_then(|f| f.worktree.as_ref()) {
                    props.description.push_str(&format!(" · Worktree {tree}"));
                }
                let has_subtitle = secondary.is_some();
                let stacked_meta = compact && metadata.is_some();
                let h = controls::NavigationRow::mount(
                    world,
                    section,
                    UiId(SESSION + i as u64),
                    props,
                    NavigationMeta {
                        selected: selected == Some(id),
                        secondary,
                        ..Default::default()
                    },
                )
                .unwrap();
                world.get_mut::<Layout>(h.root).unwrap().height = Size::Px(
                    (if has_subtitle { 46. } else { 34. }) + if stacked_meta { 16. } else { 0. },
                );
                world.insert(h.root, Radius(visual::CONTROL_RADIUS));
                world.insert(h.root, controls::QuietSelection);
                style_row(
                    world,
                    h,
                    i,
                    title,
                    metadata,
                    status.as_ref(),
                    i != root,
                    compact,
                    (i == root && children.is_some() && !searching).then_some(open),
                );
                if let Some(authority) = &owners[i] {
                    world.insert(h.root, ContextTarget);
                    world.insert(
                        h.root,
                        RowTarget {
                            session: id.clone(),
                            authority: authority.clone(),
                        },
                    );
                } else {
                    world.remove::<ContextTarget>(h.root);
                    world.remove::<RowTarget>(h.root);
                }
                show(world, h.root, true);
                ordered.push(h.root);
            }
        }
        // Retained controls can change position when links arrive or a catalog page changes.
        let visible: HashSet<_> = ordered.iter().copied().collect();
        let list = &mut world.get_mut::<Children>(section).unwrap().list;
        ordered.extend(list.iter().copied().filter(|e| !visible.contains(e)));
        *list = ordered;
    }
    if groups.iter().all(Vec::is_empty) {
        // The empty state uses the same keyed controls as every other row.
        let h = controls::NavigationRow::mount(
            world,
            parent,
            UiId(0x5347_0100),
            ButtonProps {
                enabled: false,
                ..ButtonProps::new(
                    if searching {
                        "No matching conversations"
                    } else {
                        "No conversations yet"
                    },
                    HostIntent::Command(0),
                )
            },
            NavigationMeta::default(),
        )
        .unwrap();
        world.remove::<Hidden>(h.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> App {
        let mut app = crate::ui::app();
        app.update();
        let now = Utc::now();
        let rows: Vec<SessionHistorySummary> = [("today", 0), ("yesterday", 1), ("week", 4), ("old", 12)].into_iter().map(|(id, days)| serde_json::from_value(serde_json::json!({
            "session_id": id, "display_name": format!("{id} conversation"), "preview":"", "turns":12,
            "verification_runs":0, "last_timestamp": now - chrono::Duration::days(days)
        })).unwrap()).collect();
        app.world_mut().resource_mut::<Model>().unwrap().sessions = rows
            .iter()
            .map(|s| (s.session_id.clone(), s.display_name.clone().unwrap()))
            .collect();
        receive(app.world_mut(), rows, false);
        app.update();
        app
    }
    fn visible(w: &World, e: Entity) -> bool {
        !w.has::<Hidden>(e) && w.get::<Parent>(e).is_none_or(|p| visible(w, p.entity))
    }
    fn row(w: &World, group: usize, index: usize) -> Entity {
        let section = w.resource::<State>().unwrap().sections[group].unwrap();
        children_of(w, section)
            .into_iter()
            .find(|e| rndr_ui::identity(w, *e) == Some(UiId(SESSION + index as u64)))
            .unwrap()
    }
    fn hydrate(app: &mut App, session: &str, authority: &str) {
        app.world_mut()
            .resource_mut::<Model>()
            .unwrap()
            .chat
            .hydrate(session.into(), authority.into(), vec![], None)
            .unwrap();
        app.update();
    }
    #[test]
    fn open_conversation_menu_holds_its_actions_and_rows_select_by_fill() {
        let mut app = fixture();
        hydrate(&mut app, "today", "authority-a");
        for _ in 0..3 {
            app.update();
        }
        assert!(
            app.world()
                .has::<controls::QuietSelection>(row(app.world(), 0, 0))
        );
        let anchor = crate::ui::chrome::conversation_button(app.world()).unwrap();
        conversation_menu(app.world_mut(), anchor);
        app.update();
        let w = app.world();
        let menu = w.resource::<State>().unwrap().menu.as_ref().unwrap().handle;
        for id in [
            ROW_PIN,
            ROW_RENAME,
            ROW_FORK,
            ROW_RELOAD,
            ROW_CONTEXT,
            ROW_DELETE,
        ] {
            assert!(menu.item(w, id).is_some(), "{id:x}");
        }
        assert!(menu.item(w, ROW_OPEN).is_none(), "already open");
    }
    #[test]
    fn bot_sessions_are_excluded_from_history_search_and_pins_without_reindexing() {
        let mut app = fixture();
        hydrate(&mut app, "today", "authority-a");
        crate::ui::remember_bot_session(app.world_mut(), "today".into());
        app.update();
        assert!(!visible(app.world(), row(app.world(), 0, 0)));
        set_pin(app.world_mut(), "today", true);
        app.update();
        let w = app.world();
        assert!(
            w.resource::<State>()
                .unwrap()
                .sections
                .iter()
                .flatten()
                .all(|section| {
                    children_of(w, *section).into_iter().all(|entity| {
                        rndr_ui::identity(w, entity) != Some(UiId(SESSION)) || !visible(w, entity)
                    })
                })
        );
        app.world_mut()
            .resource_mut::<Model>()
            .unwrap()
            .search_query = "bot".into();
        app.update();
        let w = app.world();
        assert!(
            w.resource::<State>()
                .unwrap()
                .sections
                .iter()
                .flatten()
                .all(|section| {
                    children_of(w, *section).into_iter().all(|entity| {
                        rndr_ui::identity(w, entity) != Some(UiId(SESSION)) || !visible(w, entity)
                    })
                })
        );
        assert_eq!(w.resource::<Model>().unwrap().sessions[0].0, "today");
    }
    #[test]
    fn pins_are_a_separate_scoped_destination_and_do_not_navigate_or_send() {
        let mut app = fixture();
        hydrate(&mut app, "today", "authority-a");
        let document = app.world().resource::<Model>().unwrap().document;
        set_pin(app.world_mut(), "old", true);
        app.update();
        assert!(visible(app.world(), row(app.world(), 4, 3)));
        let older = app.world().resource::<State>().unwrap().sections[3].unwrap();
        assert!(
            children_of(app.world(), older)
                .into_iter()
                .all(
                    |e| rndr_ui::identity(app.world(), e) != Some(UiId(SESSION + 3))
                        || !visible(app.world(), e)
                )
        );
        let parent = app.world().resource::<Ui>().unwrap().sessions;
        assert_eq!(
            children_of(app.world(), parent)[0],
            app.world().resource::<State>().unwrap().sections[4].unwrap()
        );
        assert_eq!(app.world().resource::<Model>().unwrap().document, document);
        assert_eq!(
            app.world().resource::<Model>().unwrap().chat.session(),
            Some("today")
        );
        assert!(action(app.world_mut(), PIN));
        assert!(pinned(app.world(), "today"));
        hydrate(&mut app, "today", "authority-b");
        assert!(!pinned(app.world(), "old"));
        hydrate(&mut app, "today", "authority-a");
        assert!(pinned(app.world(), "old"));
        assert!(action(app.world_mut(), UNPIN));
        assert!(!pinned(app.world(), "today"));
    }
    #[test]
    fn pin_store_round_trips_atomically_and_reports_corrupt_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pins.json");
        let store = pin_store(path.clone());
        assert!(
            store
                .updates
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
                .unwrap()
                .unwrap()
                .is_empty()
        );
        let pins = HashMap::from([("authority".into(), HashSet::from(["s".into()]))]);
        store.save.send(pins.clone()).unwrap();
        assert!(
            store
                .updates
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
                .unwrap()
                .is_none()
        );
        let reopened = pin_store(path.clone());
        assert_eq!(
            reopened
                .updates
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
                .unwrap(),
            Some(pins)
        );
        std::fs::write(&path, "not JSON").unwrap();
        let corrupt = pin_store(path);
        assert!(
            corrupt
                .updates
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
                .is_err()
        );
    }
    #[test]
    fn rename_dialog_survives_its_fields_text_menu() {
        use crate::menus::tests::{middle, pick, right_click};
        let mut app = fixture();
        app.world_mut().insert_resource(Viewport::new(1200., 800.));
        hydrate(&mut app, "week", "authority-a");
        let anchor = row(app.world(), 0, 0);
        let target = app.world().get::<RowTarget>(anchor).cloned().unwrap();
        dialog(app.world_mut(), anchor, target, true);
        for _ in 0..3 {
            app.update();
        }
        let open = |app: &App| app.world().resource::<State>().unwrap().dialog.is_some();
        let field = app.world().resource::<State>().unwrap().dialog.as_ref();
        let field = field.unwrap().field.unwrap();
        crate::menus::copy(app.world_mut(), "Pasted title".into());
        for label in ["Select all", "Paste"] {
            let at = middle(app.world(), field);
            right_click(&mut app, at);
            assert!(open(&app));
            pick(&mut app, label);
            app.update();
            assert!(open(&app));
        }
        let text = &app.world().get::<Label>(field).unwrap().text;
        assert_eq!(text, "Pasted title");
    }
    #[test]
    fn row_menu_mutates_its_captured_identity_without_switching_the_composer() {
        let mut app = fixture();
        hydrate(&mut app, "week", "authority-a");
        let document = app.world().resource::<Model>().unwrap().document;
        let target = row(app.world(), 0, 0);
        send(
            app.world_mut(),
            SecondaryPress {
                entity: target,
                at: [40., 100.],
                keyboard: true,
            },
        );
        app.update();
        let menu = app
            .world()
            .resource::<State>()
            .unwrap()
            .menu
            .as_ref()
            .unwrap()
            .handle;
        assert!(menu.is_open(app.world()));
        send(
            app.world_mut(),
            MenuPicked {
                menu: menu.root,
                item: ROW_RENAME,
            },
        );
        app.update();
        let dlg = app
            .world()
            .resource::<State>()
            .unwrap()
            .dialog
            .as_ref()
            .unwrap();
        assert_eq!(dlg.target.session, "today");
        let field = dlg.field.unwrap();
        app.world_mut().get_mut::<Label>(field).unwrap().text = "Renamed row".into();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        app.world_mut().resource_mut::<Model>().unwrap().commands = Some(tx);
        assert!(action(app.world_mut(), ROW_CONFIRM));
        let request = rx.try_recv().unwrap();
        assert!(
            matches!(request.command, Command::Rename { session, title } if session == "today" && title == "Renamed row")
        );
        assert_eq!(app.world().resource::<Model>().unwrap().document, document);
        assert_eq!(
            app.world().resource::<Model>().unwrap().chat.session(),
            Some("week")
        );
        let target = RowTarget {
            session: "today".into(),
            authority: "authority-a".into(),
        };
        let anchor = row(app.world(), 0, 0);
        dialog(app.world_mut(), anchor, target.clone(), false);
        assert!(action(app.world_mut(), ROW_CANCEL));
        assert!(rx.try_recv().is_err());
        dialog(app.world_mut(), anchor, target, false);
        app.world_mut()
            .resource_mut::<Model>()
            .unwrap()
            .chat
            .hydrate("week".into(), "other-authority".into(), vec![], None)
            .unwrap();
        assert!(action(app.world_mut(), ROW_CONFIRM));
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn collapse_search_and_section_order_preserve_routes_and_document() {
        let mut app = fixture();
        let document = app.world().resource::<Model>().unwrap().document;
        assert!(visible(app.world(), row(app.world(), 0, 0)));
        assert!(
            !app.world()
                .resource::<State>()
                .unwrap()
                .collapsed
                .contains(&0)
        );
        assert!(
            app.world()
                .resource::<State>()
                .unwrap()
                .collapsed
                .contains(&3)
        );
        action(app.world_mut(), SECTION);
        app.update();
        assert!(!visible(app.world(), row(app.world(), 0, 0)));
        app.world_mut()
            .resource_mut::<Model>()
            .unwrap()
            .search_query = "conversation".into();
        app.update();
        assert!(visible(app.world(), row(app.world(), 0, 0)));
        assert!(visible(app.world(), row(app.world(), 3, 3)));
        assert!(action(app.world_mut(), SECTION)); // disclosure is inert during search
        assert!(
            app.world()
                .resource::<State>()
                .unwrap()
                .collapsed
                .contains(&0)
        );
        app.world_mut()
            .resource_mut::<Model>()
            .unwrap()
            .search_query
            .clear();
        app.update();
        assert!(!visible(app.world(), row(app.world(), 3, 3)));
        assert_eq!(app.world().resource::<Model>().unwrap().document, document);
        let sections = app.world().resource::<State>().unwrap().sections;
        let parent = app.world().resource::<Ui>().unwrap().sessions;
        assert_eq!(
            &children_of(app.world(), parent)[..4],
            &sections[..4].iter().map(|s| s.unwrap()).collect::<Vec<_>>()
        );
    }
    #[test]
    fn metadata_append_replaces_identity_and_rejects_stale_queries() {
        let mut app = fixture();
        let rows = app.world().resource::<Model>().unwrap().sessions.clone();
        let mut summary = app.world().resource::<State>().unwrap().summaries["today"].clone();
        summary.turns = 99;
        receive(app.world_mut(), vec![summary.clone()], true);
        assert_eq!(app.world().resource::<State>().unwrap().summaries.len(), 4);
        assert_eq!(
            app.world().resource::<State>().unwrap().summaries["today"].turns,
            99
        );
        let generation = app.world().resource::<Model>().unwrap().generation;
        apply_current_reply(
            app.world_mut(),
            Reply {
                generation,
                update: Update::SessionsPage {
                    query: "stale".into(),
                    rows: vec![],
                    summaries: vec![],
                    cursor: None,
                    append: false,
                },
            },
        );
        assert_eq!(app.world().resource::<Model>().unwrap().sessions, rows);
        assert_eq!(app.world().resource::<State>().unwrap().summaries.len(), 4);
    }
    #[test]
    #[ignore = "Chat parity pinned/menu/dialog GPU visual acceptance"]
    fn chat_interaction_visual_acceptance() {
        let mut app = fixture();
        let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
        app.world_mut().insert_resource(engine);
        let mut exporter = rndr_render::Exporter::new().unwrap();
        hydrate(&mut app, "today", "authority-a");
        set_pin(app.world_mut(), "old", true);
        for (width, height, dark, name) in [
            (1200, 850, true, "dark"),
            (760, 650, true, "dark-narrow"),
            (1200, 850, false, "light"),
            (760, 650, false, "light-narrow"),
        ] {
            publish_system_appearance(
                app.world_mut(),
                SystemAppearance {
                    dark: Some(dark),
                    ..Default::default()
                },
            );
            app.world_mut()
                .insert_resource(Viewport::new(width as f32, height as f32));
            for phase in ["pinned", "menu", "rename"] {
                if phase == "menu" {
                    let target = row(app.world(), 0, 0);
                    send(
                        app.world_mut(),
                        SecondaryPress {
                            entity: target,
                            at: [110., 180.],
                            keyboard: true,
                        },
                    );
                } else if phase == "rename" {
                    let menu = app
                        .world()
                        .resource::<State>()
                        .unwrap()
                        .menu
                        .as_ref()
                        .unwrap()
                        .handle;
                    send(
                        app.world_mut(),
                        MenuPicked {
                            menu: menu.root,
                            item: ROW_RENAME,
                        },
                    );
                }
                for _ in 0..10 {
                    rndr_paint::frame(&mut app);
                }
                let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                    exporter
                        .render_frame(Some(world), frame, width, height, 1.)
                        .unwrap()
                });
                std::fs::create_dir_all("verification").unwrap();
                image::save_buffer(
                    format!("verification/native-chat-parity-{phase}-{name}.png"),
                    &image.rgba,
                    image.width,
                    image.height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            assert!(action(app.world_mut(), ROW_CANCEL));
            app.update();
        }
    }
    fn family(
        parent: &str,
        title: &str,
        children: &[(&str, &str)],
    ) -> crate::backend::SessionFamily {
        crate::backend::SessionFamily {
            parent: parent.into(),
            title: title.into(),
            children: children
                .iter()
                .map(|(id, s)| (id.to_string(), s.to_string()))
                .collect(),
        }
    }

    #[test]
    fn disclosure_is_independent_and_search_keeps_a_child_without_its_parent() {
        let mut app = fixture();
        hydrate(&mut app, "today", "authority-a");
        receive_family(
            app.world_mut(),
            family("today", "today conversation", &[("week", "A task")]),
        );
        app.update();
        let root = row(app.world(), 0, 0);
        let toggle = app.world().get::<RowFace>(root).unwrap().toggle.unwrap();
        assert_eq!(
            try_activate(app.world_mut(), toggle),
            ActivationResult::Accepted
        );
        app.update();
        assert_eq!(
            app.world().resource::<Model>().unwrap().chat.session(),
            Some("today")
        );
        assert!(visible(app.world(), row(app.world(), 0, 2)));
        let rows = app.world().resource::<Model>().unwrap().sessions.clone();
        let m = app.world_mut().resource_mut::<Model>().unwrap();
        m.sessions = vec![rows[2].clone()];
        m.search_query = "week".into();
        app.update();
        let result = row(app.world(), 2, 0);
        assert!(visible(app.world(), result));
        assert!(
            app.world()
                .get::<Semantics>(result)
                .unwrap()
                .name
                .as_deref()
                .unwrap()
                .contains("From today conversation")
        );
        let m = app.world_mut().resource_mut::<Model>().unwrap();
        m.sessions = rows;
        m.search_query.clear();
        action(app.world_mut(), FAMILY);
        hydrate(&mut app, "week", "authority-a");
        assert!(visible(app.world(), row(app.world(), 0, 2)));
        set_pin(app.world_mut(), "week", true);
        app.update();
        assert!(visible(app.world(), row(app.world(), 4, 2)));
        assert!(!visible(app.world(), row(app.world(), 0, 2)));
    }

    #[test]
    fn ambiguous_cyclic_and_missing_parents_keep_sessions_reachable() {
        let rows: Vec<_> = ["a", "b", "c", "d", "e"]
            .map(|s| (s.to_owned(), "Medousa Coder".to_owned()))
            .to_vec();
        let mut state = State::default();
        for (parent, children) in [
            ("a", vec![("b", "one"), ("d", "two")]),
            ("b", vec![("a", "cycle")]),
            ("missing", vec![("c", "offline"), ("d", "conflict")]),
        ] {
            state
                .families
                .insert(parent.to_owned(), family(parent, parent, &children));
        }
        let layout = family_layout(&rows, &state, &HashSet::new(), &HashSet::new());
        assert!(layout.roots.is_empty());
        assert_eq!(layout.from.get(&2).map(String::as_str), Some("missing"));
        assert!(!layout.from.contains_key(&3));
    }

    fn visual_family_fixture() -> (App, tempfile::TempDir) {
        let mut app = crate::ui::app();
        let dir = tempfile::tempdir().unwrap();
        crate::workshops::install_fixture(
            app.world_mut(),
            dir.path().join("sources.json"),
            &[("studio", "Mac mini")],
        );
        app.world_mut().insert_resource(Viewport::new(1200., 850.));
        app.update();
        let now = Utc::now();
        let sample = [
            ("rndr", "Rndr-glass", 96, 93),
            ("eos", "EOS", 14, 14),
            ("linux", "linux-mini", 16, 170),
            ("grpc", "Dispositor P10 — gRPC", 16, 24),
            ("rabbit", "Dispositor P10 — RabbitMQ", 17, 18),
            ("tcp", "Dispositor P10 — TCP/MLLP", 18, 12),
            ("native", "Native shell redesign", 60, 42),
            ("graph", "Grapheme adapters", 80, 26),
        ];
        let key = |id| crate::routing::qualify("studio", id);
        let mut summaries: Vec<SessionHistorySummary> = sample.iter().map(|(id,title,h,n)| serde_json::from_value(serde_json::json!({
            "session_id":key(id),"display_name":title,"turns":n,"verification_runs":0,"last_timestamp":now-chrono::Duration::hours(*h),"preview":""
        })).unwrap()).collect();
        use medousa_types::{AgentModeId, SessionSidebar, SessionSidebarActivity};
        for (summary, (id, ..)) in summaries.iter_mut().zip(sample) {
            let mut f = SessionSidebar::default();
            match id {
                "linux" => {
                    f.runtime = Some("medousa".into());
                    f.mode = Some(AgentModeId::Assistant);
                    f.project = Some("Dispositor".into());
                    f.running_children = 1;
                    f.review_children = 1;
                }
                "grpc" | "rabbit" | "tcp" => {
                    f.parent_session_id = Some(key("linux"));
                    f.project = Some("Dispositor".into());
                    f.runtime = Some(
                        if id == "grpc" {
                            "codex"
                        } else if id == "rabbit" {
                            "claude"
                        } else {
                            "medousa"
                        }
                        .into(),
                    );
                    f.mode = (id == "tcp").then_some(AgentModeId::Coder);
                    f.activity = match id {
                        "grpc" => Some(SessionSidebarActivity::Running),
                        "rabbit" => Some(SessionSidebarActivity::AwaitingReview),
                        _ => None,
                    };
                }
                _ => continue,
            }
            summary.sidebar = Some(f);
        }
        let rows = summaries
            .iter()
            .map(|s| (s.session_id.clone(), s.display_name.clone().unwrap()))
            .collect();
        apply_reply(
            app.world_mut(),
            Reply {
                generation: u64::MAX,
                update: Update::SessionsPage {
                    query: String::new(),
                    rows,
                    summaries,
                    cursor: None,
                    append: false,
                },
            },
        );
        receive_family(
            app.world_mut(),
            family(
                &key("linux"),
                "linux-mini",
                &[
                    (&key("grpc"), "gRPC"),
                    (&key("rabbit"), "RabbitMQ"),
                    (&key("tcp"), "TCP"),
                ],
            ),
        );
        set_pin(app.world_mut(), &key("rndr"), true);
        hydrate(&mut app, &key("linux"), "studio");
        action(app.world_mut(), FAMILY + 2);
        app.update();
        (app, dir)
    }
    #[test]
    #[ignore = "Synthetic history grouping GPU visual acceptance"]
    fn chat_sidebar_visual_acceptance() {
        let (mut app, _dir) = visual_family_fixture();
        // Capture settled fills rather than RNDR's appearance ease mid-way.
        app.world_mut()
            .insert_resource(rndr_ui::InteractionMotion::snap());
        let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
        app.world_mut().insert_resource(engine);
        let mut exporter = rndr_render::Exporter::new().unwrap();
        for (width, height, dark, name) in
            [(1200, 850, true, "dark"), (760, 650, false, "light-narrow")]
        {
            publish_system_appearance(
                app.world_mut(),
                SystemAppearance {
                    dark: Some(dark),
                    ..Default::default()
                },
            );
            app.world_mut()
                .insert_resource(Viewport::new(width as f32, height as f32));
            for _ in 0..10 {
                rndr_paint::frame(&mut app);
            }
            let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                exporter
                    .render_frame(Some(world), frame, width, height, 1.)
                    .unwrap()
            });
            std::fs::create_dir_all("verification").unwrap();
            image::save_buffer(
                format!("verification/native-history-sidebar-{name}.png"),
                &image.rgba,
                image.width,
                image.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        }
    }
    #[test]
    fn history_uses_local_calendar_days_including_future_and_unknown_dates() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        for (days, expected) in [(-1, 0), (0, 0), (1, 1), (2, 2), (7, 2), (8, 3)] {
            let day = today - chrono::Duration::days(days);
            let timestamp = day
                .and_hms_opt(12, 0, 0)
                .unwrap()
                .and_local_timezone(Local)
                .earliest()
                .unwrap()
                .with_timezone(&Utc);
            assert_eq!(bucket(Some(timestamp), today), expected);
        }
        assert_eq!(bucket(None, today), 3);
    }
}
