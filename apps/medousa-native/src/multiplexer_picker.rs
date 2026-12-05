//! Workspace "Open or create": one searchable list of what can go in the
//! focused pane, so nothing has to be opened in its own view first. It looks
//! and moves like the command center (⌘K): tabs under the field choose the
//! kind. RNDR's palette owns the field, matching, keyboard and focus scope;
//! this module only supplies the catalog and places the choice.
use super::*;
use rndr_ui::palette::{
    CommandPalette, PaletteActivated, PaletteCommand, PaletteHandle, PalettePlacement, PaletteProps,
};

const WIDTH: f32 = 600.;
const ROW: f32 = 36.;
const PALETTE: UiId = UiId(0x4d57_0100);
pub(super) const FILTER: u64 = 0x4d57_0110;
const COMMAND: u64 = 0x4d57_2000;
/// Per kind, so one large vault never crowds out everything else.
const LIMIT: usize = 200;

#[derive(Clone, Debug)]
pub(super) enum Pick {
    New(SurfaceId),
    Open(Resource, String),
    Browse(SurfaceId),
}

/// Kind, group label, icon, "new" title, and the fallback to its own view.
pub(super) const KINDS: [(SurfaceId, &str, Icon, Option<&str>, &str); 7] = [
    (
        SurfaceId::Chat,
        "Chats",
        Icon::MessageCircle,
        Some("New chat"),
        "Browse all chats…",
    ),
    (
        SurfaceId::Terminal,
        "Shells",
        Icon::Terminal,
        Some("New shell"),
        "Browse shells…",
    ),
    (SurfaceId::Notes, "Notes", Icon::Book, None, "Browse notes…"),
    (
        SurfaceId::Code,
        "Code",
        Icon::FileCode,
        None,
        "Browse code…",
    ),
    (
        SurfaceId::Create,
        "Create",
        Icon::PenTool,
        None,
        "Open Create…",
    ),
    (
        SurfaceId::Reviews,
        "Reviews",
        Icon::CheckCheck,
        None,
        "Open Reviews…",
    ),
    (
        SurfaceId::Web,
        "Browser",
        Icon::Globe,
        None,
        "Open Browser…",
    ),
];

pub(super) struct Picker {
    pub(super) handle: PaletteHandle,
    size: [f32; 2],
    picks: Vec<Pick>,
    pub(super) scope: Option<SurfaceId>,
    recent: Vec<Resource>,
}

fn dimensions(w: &World) -> [f32; 2] {
    let v = w.resource::<Viewport>().copied().unwrap_or_default();
    let width = (v.content_width() - 32.).clamp(1., WIDTH);
    let top = (v.content_height() * 0.09).clamp(56., 112.);
    let available = (v.content_height() - top - 132.).max(ROW);
    [width, (available / ROW).floor().min(11.) * ROW]
}

fn props([width, height]: [f32; 2]) -> PaletteProps {
    let mut p = PaletteProps::new("Add to Workspace pane");
    p.placeholder = "Search for something to open in this pane".into();
    p.empty = "Nothing matches".into();
    p.width = width;
    p.list_height = height;
    p.row_height = ROW;
    p.placement = PalettePlacement::Centered;
    p
}

pub(super) fn mount(w: &mut World, parent: Entity) -> Picker {
    let anchor = w.spawn((
        Layout {
            width: Size::Px(1.),
            height: Size::Px(1.),
            ..Layout::column()
        },
        Absolute {
            left: Some(0.),
            top: Some(40.),
            ..Default::default()
        },
        Focusable,
        TabStop(false),
    ));
    set_parent(w, anchor, parent);
    let size = dimensions(w);
    let handle = CommandPalette::mount(w, anchor, PALETTE, props(size)).expect("workspace picker");
    handle.set_keys(w, Some(keys)).expect("workspace picker");
    // The field reads as an inset, like the composer.
    w.insert(
        handle.field,
        UiStyle {
            background: Some(crate::native_style::raised().into()),
            corner: Some(rndr_ui::Corner::Control),
            ..Default::default()
        },
    );
    w.insert(handle.list, rndr_ui::collections::ActivateOnClick);
    w.get_mut::<Layout>(handle.header).unwrap().gap = 4.;
    w.insert(handle.header, Wrap { line_gap: 4. });
    Picker {
        handle,
        size,
        picks: Vec::new(),
        scope: None,
        recent: Vec::new(),
    }
}

/// Tab moves between kinds, and so do the arrows while there is no text for
/// them to move through.
fn keys(w: &mut World, _palette: Entity, key: &KeyEvent) -> bool {
    if key.released {
        return false;
    }
    let p = picker(w).unwrap();
    let empty = p.handle.query(w).is_some_and(|q| q.text.is_empty());
    let back = match key.logical {
        LogicalKey::Named(NamedKey::Tab) => key.modifiers.shift,
        LogicalKey::Named(NamedKey::ArrowLeft) if empty => true,
        LogicalKey::Named(NamedKey::ArrowRight) if empty => false,
        _ => return false,
    };
    let at = KINDS.iter().position(|k| Some(k.0) == p.scope);
    let (at, len) = (at.map_or(0, |i| i + 1), KINDS.len() + 1);
    let next = (if back { at + len - 1 } else { at + 1 }) % len;
    select_filter(w, FILTER + next as u64)
}

/// An unsent chat reads as a draft, never as a second "New chat".
pub(super) fn display_title(item: &Item) -> String {
    match &item.resource {
        Resource::Chat { session_id, .. } if session_id.starts_with("pending:") => {
            "Unsent draft".into()
        }
        _ => item.title.clone(),
    }
}
fn base(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn catalog(w: &World, only: Option<SurfaceId>) -> (Vec<PaletteCommand>, Vec<Pick>) {
    let Some(s) = w.resource::<State>() else {
        return (vec![], vec![]);
    };
    let mut commands = vec![];
    let mut picks = vec![];
    let mut push = |title: &str, group: &str, icon: Icon, pick: Pick| {
        let title = if title.trim().is_empty() {
            "Untitled"
        } else {
            title
        };
        let mut c = PaletteCommand::new(COMMAND + picks.len() as u64, title);
        c.group = Some(group.into());
        c.icon = Some(icon);
        c.verb = match pick {
            Pick::New(_) => "Create",
            Pick::Open(..) => "Open",
            Pick::Browse(_) => "Browse",
        }
        .into();
        commands.push(c);
        picks.push(pick);
    };
    let kinds = KINDS
        .into_iter()
        .filter(|(kind, ..)| only.is_none_or(|o| o == *kind));
    for (kind, _, icon, new, _) in kinds.clone() {
        if let Some(title) = new {
            push(
                title,
                if only.is_some() { "" } else { "Start new" },
                icon,
                Pick::New(kind),
            );
        }
    }
    for (kind, group, icon, _, _) in kinds.clone() {
        let mut seen: Vec<Resource> = vec![];
        for item in s.items.iter().filter(|i| surface(&i.resource) == kind) {
            seen.push(item.resource.clone());
            push(
                &display_title(item),
                if only.is_some() {
                    "In this window"
                } else {
                    group
                },
                icon,
                Pick::Open(item.resource.clone(), item.title.clone()),
            );
        }
        let mut known: Vec<(String, Resource)> = vec![];
        match kind {
            SurfaceId::Chat => {
                for (session, title) in crate::ui::conversations::workspace_catalog(w) {
                    let Some(owner) = crate::workshops::owner(w, Some(&session)) else {
                        continue;
                    };
                    let title = if title.trim().is_empty() {
                        "Untitled chat".to_owned()
                    } else {
                        title
                    };
                    known.push((
                        title,
                        Resource::Chat {
                            session_id: session,
                            workshop_id: owner,
                        },
                    ));
                }
            }
            SurfaceId::Notes => {
                if let Some(owner) = owner(w, SurfaceId::Notes) {
                    for (path, title) in crate::notes::workspace_catalog(w) {
                        let title = if title.trim().is_empty() {
                            base(&path)
                        } else {
                            title
                        };
                        known.push((
                            title,
                            Resource::Note {
                                path,
                                workshop_id: owner.clone(),
                            },
                        ));
                    }
                }
            }
            SurfaceId::Code => {
                if let Some(owner) = owner(w, SurfaceId::Code) {
                    for (work, _project, path) in crate::code::workspace_catalog(w) {
                        known.push((
                            path.clone(),
                            Resource::Code {
                                path,
                                work_id: work,
                                workshop_id: owner.clone(),
                            },
                        ));
                    }
                }
            }
            _ => {}
        }
        for (title, resource) in known.into_iter().take(LIMIT) {
            if seen.contains(&resource) {
                continue;
            }
            let tab = match &resource {
                Resource::Code { path, .. } => base(path),
                _ => title.clone(),
            };
            push(
                &title,
                if only.is_some() {
                    "From workshop"
                } else {
                    group
                },
                icon,
                Pick::Open(resource, tab),
            );
        }
    }
    for (kind, _, _, _, browse) in kinds {
        push(
            browse,
            if only.is_some() {
                ""
            } else {
                "Browse by destination"
            },
            Icon::ArrowUpRight,
            Pick::Browse(kind),
        );
    }
    if let Some(p) = s.picker.as_ref().filter(|p| !p.recent.is_empty()) {
        let ranks: HashMap<_, _> = p.recent.iter().enumerate().map(|(i, r)| (r, i)).collect();
        for c in &mut commands {
            if let Pick::Open(resource, _) = &picks[(c.id.0 - COMMAND) as usize]
                && ranks.contains_key(resource)
            {
                c.group = Some("Recently opened".into());
            }
        }
        commands.sort_by_key(|c| match &picks[(c.id.0 - COMMAND) as usize] {
            Pick::New(_) => (0, 0),
            Pick::Open(resource, _) => (1, ranks.get(resource).copied().unwrap_or(usize::MAX)),
            Pick::Browse(_) => (2, 0),
        });
    }
    (commands, picks)
}

fn picker(w: &World) -> Option<&Picker> {
    w.resource::<State>()?.picker.as_ref()
}

fn set_scope(w: &mut World, scope: Option<SurfaceId>) {
    let (commands, picks) = catalog(w, scope);
    let p = w.resource_mut::<State>().unwrap().picker.as_mut().unwrap();
    p.picks = picks;
    p.scope = scope;
    let handle = p.handle;
    handle
        .set_commands(w, &commands)
        .expect("workspace catalog");
    handle.activate_first(w);
    let mut tabs = vec![("All", scope.is_none())];
    tabs.extend(KINDS.iter().map(|k| (k.1, Some(k.0) == scope)));
    crate::native_style::palette_tabs(w, handle.header, FILTER, &tabs, 120.);
    w.remove::<Hidden>(handle.header);
}

pub(super) fn select_filter(w: &mut World, id: u64) -> bool {
    if !(FILTER..=FILTER + KINDS.len() as u64).contains(&id) {
        return false;
    }
    let Some(handle) = picker(w).map(|p| p.handle).filter(|h| h.is_open(w)) else {
        return false;
    };
    let scope = (id - FILTER).checked_sub(1).map(|i| KINDS[i as usize].0);
    set_scope(w, scope);
    request_focus(w, handle.field);
    true
}

pub(super) fn open(w: &mut World, only: Option<SurfaceId>) {
    let Some(handle) = picker(w).map(|p| p.handle) else {
        return;
    };
    handle.set_query(w, "").expect("workspace query");
    set_scope(w, only);
    handle.open(w);
}

fn resize(w: &mut World) {
    let size = dimensions(w);
    let p = w.resource_mut::<State>().unwrap().picker.as_mut().unwrap();
    if p.size != size {
        p.size = size;
        let anchor = p.handle.anchor;
        CommandPalette::mount(w, anchor, PALETTE, props(size)).expect("workspace picker");
    }
}

pub(super) fn update(w: &mut World) {
    let Some(handle) = picker(w).map(|p| p.handle) else {
        return;
    };
    if handle.is_open(w) {
        resize(w);
    }
    for event in rndr_core::events::<PaletteActivated>(w).to_vec() {
        if event.palette != handle.root || !handle.is_open(w) {
            continue;
        }
        let pick = event
            .id
            .0
            .checked_sub(COMMAND)
            .and_then(|i| picker(w)?.picks.get(i as usize))
            .cloned();
        if let Some(pick) = pick {
            let chosen = match &pick {
                Pick::Open(resource, _) => Some(resource.clone()),
                _ => None,
            };
            handle.close(w);
            place(w, pick);
            if let Some(r) = chosen
                && let Some(s) = w.resource_mut::<State>()
            {
                let desktop = s.model.active();
                if desktop
                    .group(desktop.focused_group)
                    .and_then(|g| g.active())
                    .is_some_and(|t| t.resource == r)
                    && let Some(p) = &mut s.picker
                {
                    p.recent.retain(|item| item != &r);
                    p.recent.insert(0, r);
                    p.recent.truncate(LIMIT);
                }
            }
        }
    }
}

pub(super) fn place(w: &mut World, pick: Pick) {
    match pick {
        Pick::New(SurfaceId::Terminal) => run(w, Action::NewShell),
        Pick::New(_) => run(w, Action::NewChat),
        Pick::Browse(kind) => run(w, Action::Browse(kind)),
        Pick::Open(resource, title) => {
            let known = w.resource::<State>().is_some_and(|s| {
                s.items.iter().any(|i| i.resource == resource)
                    || s.model
                        .active()
                        .groups
                        .iter()
                        .flat_map(|g| &g.tabs)
                        .any(|t| t.resource == resource)
            });
            if known {
                run(w, Action::Open(resource));
                return;
            }
            if !can_deactivate(w) {
                return;
            }
            let s = w.resource_mut::<State>().unwrap();
            if let Err(error) = s.model.open(resource.clone(), title) {
                s.notice = error;
                return;
            }
            s.rendered.clear();
            s.catalog_key.clear();
            // Load the backing view in place; its own surface is never shown.
            reopen(w, &resource);
            sync(w);
        }
    }
}

#[cfg(test)]
pub(super) fn ids(w: &World, only: Option<SurfaceId>) -> Vec<(String, Pick)> {
    let (commands, picks) = catalog(w, only);
    commands
        .into_iter()
        .map(|c| (c.title, picks[(c.id.0 - COMMAND) as usize].clone()))
        .collect()
}
