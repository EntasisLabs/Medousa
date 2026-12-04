//! Naming, pinning and deleting a project, from its row or its own title.
use super::*;
use crate::menus::{self, Menu};
use crate::native_style as visual;
use rndr_canvas::Operation;
use rndr_ui::{OverlayHandle, Popover, Typography, text};

pub(super) struct Rename {
    project: String,
    popup: OverlayHandle,
    field: Entity,
}

pub(super) fn named(title: &str) -> &str {
    match title.trim() {
        "" => "Untitled canvas",
        title => title,
    }
}
pub(super) fn sort(projects: &mut [CreativeProjectSummary]) {
    projects.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
}

fn editor<'a>(w: &'a World, id: &str) -> Option<&'a CanvasEditor> {
    w.resource::<CanvasView>()
        .map(|v| &v.editor)
        .filter(|e| e.document_id() == id)
}

/// `anchor` is what the name field opens beside.
pub(super) fn menu(w: &World, s: &State, id: &str, anchor: Entity) -> Menu {
    let Some(p) = s.projects.iter().find(|p| p.id == id).cloned() else {
        return Menu::default();
    };
    let mut menu = Menu::default();
    if s.open.as_deref() != Some(id) {
        let id = id.to_owned();
        menu = menu.item("Open", move |w| {
            perform(w, Action::Open(id));
        });
    }
    let project = p.clone();
    menu = menu.item("Rename…", move |w| {
        with_state(w, |w, s| rename(w, s, &project, anchor));
    });
    let pin = match p.pinned {
        true => "Unpin",
        false => "Pin",
    };
    let (project, pinned) = (p.id.clone(), !p.pinned);
    menu = menu.item(pin, move |w| {
        with_state(w, |w, s| {
            change(w, s, &project, pin, Operation::Pin { pinned });
        });
    });
    // Nothing may still be on its way to what is about to go.
    let settled = editor(w, id).is_none_or(|e| !e.is_saving() && !e.is_stalled())
        && (s.open.as_deref() != Some(id)
            || (!s.ask.sending() && s.ask.pending.is_none() && s.importing.is_none()));
    let question = format!("Delete {} for good?", named(&p.title));
    menu.separator()
        .item("Delete…", move |w| {
            menus::confirm(w, question, "Delete", move |w| {
                with_state(w, |w, s| {
                    let revision =
                        editor(w, &p.id).map_or(p.revision, |e| e.mutation().document.revision);
                    s.enqueue(Kind::Delete(p.id.clone(), revision));
                });
            });
        })
        .danger()
        .enabled(settled)
}

/// Through the canvas when it is open, so it keeps its place among edits.
pub(super) fn change(w: &mut World, s: &mut State, id: &str, label: &str, operation: Operation) {
    if editor(w, id).is_some() {
        let v = w.resource_mut::<CanvasView>().unwrap();
        v.editor.commit(label, vec![operation]);
        s.chrome.redraw();
        return;
    }
    let Some(p) = s.projects.iter().find(|p| p.id == id) else {
        return;
    };
    let transaction = Transaction {
        id: uuid(),
        expected_revision: p.revision,
        label: label.into(),
        operations: vec![operation],
    };
    s.enqueue(Kind::Change(id.into(), transaction));
}

pub(super) fn rename(w: &mut World, s: &mut State, p: &CreativeProjectSummary, anchor: Entity) {
    close(w, s);
    // Its row may have been redrawn; the search above the rows has not.
    let anchor = match w.is_alive(anchor) {
        true => anchor,
        false => children_of(w, s.sidebar)[0],
    };
    let Ok(popup) = Popover::new(w, anchor, "Rename canvas") else {
        return;
    };
    let solid = rndr_ui::SurfaceAppearance::Solid(rndr_ui::Token::Overlay.into());
    let _ = popup.set_appearance(w, Some(solid));
    let layout = w.get_mut::<Layout>(popup.root).unwrap();
    (layout.padding, layout.gap) = (10., 8.);
    let title = text(w, popup.root, "Name", Typography::Secondary).unwrap();
    visual::section_heading(w, title);
    let well = Layout {
        width: Size::Fill,
        height: Size::Hug,
        ..Layout::row()
    };
    let well = visual::inset_well(w, popup.root, well, visual::CONTROL_RADIUS + 2.);
    let field = view::field(w, well, "Canvas name", 32.);
    let name = named(&p.title);
    w.insert(field, Label::new(name));
    w.insert(field, Focusable);
    // Typing replaces the name.
    let caret = Caret {
        index: name.len(),
        anchor: 0,
    };
    w.insert(field, caret);
    if popup.open(w, Some(field)).is_ok() {
        s.rename = Some(Rename {
            project: p.id.clone(),
            popup,
            field,
        });
    }
}
fn close(w: &mut World, s: &mut State) {
    if let Some(r) = s.rename.take() {
        let _ = r.popup.destroy(w);
    }
}
/// Enter saves the name; Escape or a press elsewhere leaves it.
pub(super) fn tick(w: &mut World, s: &mut State) {
    let Some(r) = &s.rename else {
        return;
    };
    let name = events::<Submitted>(w)
        .iter()
        .find(|e| e.entity == r.field)
        .map(|e| e.text.trim().to_owned());
    if let Some(title) = name {
        let project = r.project.clone();
        close(w, s);
        if !title.is_empty() {
            change(w, s, &project, "Rename", Operation::Rename { title });
        }
    } else if !r.popup.is_open(w) {
        close(w, s);
    }
}
