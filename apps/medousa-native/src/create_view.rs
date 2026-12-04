//! Create's sidebar (search, a new canvas, pinned and recent projects) and the
//! frame the canvas and the controls over it mount into.
use super::*;
use crate::native_style as visual;
use rndr_ui::controls::{ButtonProps, NavigationMeta, NavigationRow};
use rndr_ui::{SearchField, Token, Typography, UiId, UiStyle, text};

pub(super) struct Parts {
    pub sidebar: Entity,
    pub search: Entity,
    pub new: u64,
    pub list: Entity,
    pub editor: Entity,
    pub empty: Entity,
    pub slot: Entity,
    pub chrome: super::canvas::Chrome,
}

fn panel(w: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = w.spawn((layout,));
    set_parent(w, e, parent);
    e
}

/// A clear text field for a well, `height` tall while it holds one line.
pub(super) fn field(w: &mut World, parent: Entity, name: &str, height: f32) -> Entity {
    let e = panel(
        w,
        parent,
        Layout {
            width: Size::Fill,
            min_height: height,
            ..Layout::column()
        },
    );
    w.insert(e, Label::new(""));
    w.insert(e, TextField);
    snug(w, e, height);
    w.get_mut::<LabelBox>(e).unwrap().inset_y = (height - 20.) / 2.;
    w.insert(
        e,
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    );
    w.insert(
        e,
        UiStyle {
            foreground: Some(Token::Text.into()),
            typography: Some(Typography::Label),
            ..Default::default()
        },
    );
    e
}
fn snug(w: &mut World, field: Entity, height: f32) {
    w.get_mut::<Layout>(field).unwrap().min_height = height;
    w.insert(field, RetainLabelBox);
    w.insert(
        field,
        LabelBox {
            inset_x: 8.,
            inset_y: (height - 24.) / 2.,
            min_height: height,
        },
    );
}

pub(super) fn mount(w: &mut World, root: Entity, slot_id: u64) -> Parts {
    let sidebar = panel(
        w,
        root,
        Layout {
            width: Size::Px(288.),
            height: Size::Fill,
            gap: 8.,
            ..Layout::column()
        },
    );
    visual::navigation_frame(w, sidebar);
    let top = panel(
        w,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 4.,
            ..Layout::row()
        },
    );
    w.insert(
        top,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let radii = w.resource::<rndr_ui::RadiusScale>().copied();
    let radius = radii.unwrap_or_default().of(rndr_ui::RadiusRole::Input);
    let well = Layout {
        width: Size::Fill,
        height: Size::Px(36.),
        ..Layout::row()
    };
    let well = visual::inset_well(w, top, well, radius);
    let search = SearchField::mount(w, well, UiId(1), "Search projects", "Search").unwrap();
    // The well is its surface, and RNDR keeps 4 points around the field.
    visual::transparent_plane(w, search.root);
    snug(w, search.field, 28.);
    let new = next();
    visual::icon_action(w, top, new, Icon::Plus, "New canvas", true);
    let list = panel(
        w,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 2.,
            ..Layout::column()
        },
    );
    w.insert(list, Scroll::default());
    let main = panel(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            ..Layout::column()
        },
    );
    crate::ui::chrome::frame_body(w, main);
    let editor = panel(
        w,
        main,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
    );
    w.insert(editor, Hidden);
    // The canvas fills the editor; tools, style, zoom and details float
    // over it, as in medousa-home's editor.
    let body = panel(
        w,
        editor,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
    );
    let slot = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
        SurfaceSlot { id: slot_id },
        Semantics {
            name: Some("Canvas".into()),
            ..Default::default()
        },
    ));
    set_parent(w, slot, body);
    let chrome = super::canvas::mount(w, body, slot);
    let empty = panel(
        w,
        main,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    w.insert(
        empty,
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    );
    Parts {
        sidebar,
        search: search.field,
        new,
        list,
        editor,
        empty,
        slot,
        chrome,
    }
}

pub(super) fn render(w: &mut World, s: &mut State) {
    let open = s.open.is_some()
        && w.resource::<CanvasView>()
            .is_some_and(|v| s.open.as_deref() == Some(v.editor.document_id()));
    let shown = format!(
        "{:?}|{:?}|{open}|{}|{}|{}|{}",
        s.projects,
        s.open,
        s.query,
        s.creating.is_some(),
        s.list.is_some() && s.projects.is_empty(),
        s.message,
    );
    if s.shown == shown {
        return;
    }
    s.shown = shown;
    // The canvas controls share this table and are drawn on their own.
    let new = s.new;
    s.actions
        .retain(|id, a| *id == new || matches!(a, Action::Canvas(_)));
    for root in [s.list_body, s.empty] {
        if let Some(f) = w.resource::<Focus>().and_then(|f| f.entity)
            && crate::surfaces::descendant(w, f, root)
        {
            w.resource_mut::<Focus>().unwrap().entity = None;
        }
        for e in children_of(w, root) {
            despawn(w, e);
        }
    }
    list(w, s);
    let (shown, hidden) = match open {
        true => (s.editor, s.empty),
        false => (s.empty, s.editor),
    };
    w.remove::<Hidden>(shown);
    w.insert(hidden, Hidden);
    if !open {
        landing(w, s);
    }
}

fn list(w: &mut World, s: &mut State) {
    let body = s.list_body;
    let query = s.query.to_lowercase();
    let projects: Vec<_> = s
        .projects
        .iter()
        .filter(|p| projects::named(&p.title).to_lowercase().contains(&query))
        .cloned()
        .collect();
    let (pinned, recent): (Vec<_>, Vec<_>) = projects.iter().partition(|p| p.pinned);
    for (title, group) in [("Pinned", pinned), ("Recent", recent)] {
        if group.is_empty() {
            continue;
        }
        let e = line(w, body, title);
        visual::section_heading(w, e);
        for p in group {
            row(w, s, p);
        }
    }
    // An open canvas says it itself.
    if !s.message.is_empty() && s.open.is_none() {
        line(w, body, &s.message);
        let retry = match s.creating {
            Some(_) => Action::Retry,
            None => Action::Refresh,
        };
        let id = next();
        visual::document_action(w, body, id, "Try again", true);
        s.actions.insert(id, retry);
    } else if projects.is_empty() && s.list.is_none() {
        let none = match s.projects.is_empty() {
            true => "No projects yet.",
            false => "No matches.",
        };
        line(w, body, none);
    }
}
fn line(w: &mut World, parent: Entity, value: &str) -> Entity {
    let e = text(w, parent, value, Typography::Secondary).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    w.insert(
        e,
        LabelBox {
            inset_x: 8.,
            inset_y: 5.,
            min_height: 0.,
        },
    );
    e
}
fn row(w: &mut World, s: &mut State, p: &CreativeProjectSummary) {
    let id = next();
    let when = Some(visual::relative_day_str(&p.updated_at)).filter(|m| !m.is_empty());
    let props = ButtonProps::new(projects::named(&p.title), HostIntent::Command(id));
    let meta = NavigationMeta {
        selected: s.open.as_deref() == Some(p.id.as_str()),
        secondary: when,
        ..Default::default()
    };
    let h = NavigationRow::mount(w, s.list_body, UiId(id), props, meta).unwrap();
    w.insert(
        h.root,
        Layout {
            width: Size::Fill,
            height: Size::Px(visual::ROW_HEIGHT),
            padding: 0.,
            ..Layout::column()
        },
    );
    w.insert(h.root, Radius(visual::CONTROL_RADIUS));
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    visual::trailing_meta(w, h);
    offers(w, h.root, &p.id);
    s.actions.insert(id, Action::Open(p.id.clone()));
}
fn offers(w: &mut World, e: Entity, id: &str) {
    let id = id.to_owned();
    crate::menus::attach(w, e, move |w| {
        with_state(w, |w, s| projects::menu(w, s, &id, e)).unwrap_or_default()
    });
}

fn landing(w: &mut World, s: &mut State) {
    let opening = s.open.is_some();
    let purpose = match opening {
        true => "Opening…",
        false => "Sketch, mark up and compose on a canvas you and Medousa share.",
    };
    let landing = visual::landing(w, s.empty, Icon::PenTool, "Create", purpose);
    if opening {
        return;
    }
    for starter in Starter::ALL {
        let id = next();
        let (icon, name) = (starter.icon(), starter.label());
        visual::landing_tile(w, landing.actions, id, icon, name, s.creating.is_none());
        s.actions.insert(id, Action::New(starter));
    }
    let mut recent = s.projects.clone();
    recent.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    if !recent.is_empty() {
        visual::landing_section(w, landing.list, "Recent");
    }
    for p in recent.into_iter().take(5) {
        let id = next();
        let when = Some(visual::relative_day_str(&p.updated_at)).filter(|m| !m.is_empty());
        let h = visual::landing_row(w, landing.list, id, projects::named(&p.title), when);
        offers(w, h.root, &p.id);
        s.actions.insert(id, Action::Open(p.id.clone()));
    }
}
