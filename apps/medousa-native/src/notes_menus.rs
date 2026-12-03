//! What right-clicking a note, a folder or an open note's tab offers.
use super::management::{Action as Manage, clean, idle};
use super::*;
use crate::menus::{self, Menu};

/// Through the same gates as the buttons that do this.
fn act(w: &mut World, a: Action) {
    let Some(n) = w.resource_mut::<Notes>() else {
        return;
    };
    let id = next();
    n.actions.insert(id, a);
    action(w, &HostIntent::Command(id));
}
fn manage(menu: Menu, label: &str, a: Manage) -> Menu {
    menu.item(label, move |w| act(w, Action::Manage(a)))
}
fn copy_path(menu: Menu, path: &str) -> Menu {
    let path = path.to_owned();
    menu.item("Copy path", move |w| menus::copy(w, path))
}
fn new_beside(n: &Notes, menu: Menu, folder: &str) -> Menu {
    let folder = match folder {
        "" => String::new(),
        folder => format!("{folder}/"),
    };
    manage(menu, "New note here…", Manage::New(folder)).enabled(idle(n))
}

pub(super) fn note(n: &Notes, path: &str) -> Menu {
    let mut menu = Menu::default();
    if n.selected.as_deref() != Some(path) {
        let path = path.to_owned();
        menu = menu.item("Open", move |w| act(w, Action::Open(path)));
    }
    // A draft stays where it is until it is saved.
    let free = idle(n) && clean(n, path);
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    menu = copy_path(menu, path).separator();
    menu = new_beside(n, menu, folder);
    menu = manage(menu, "Rename or move…", Manage::Move(path.into())).enabled(free);
    if n.views.contains_key(path) {
        menu = manage(menu, "Close note", Manage::CloseNote(path.into())).enabled(free);
    }
    let path = path.to_owned();
    let name = path.rsplit('/').next().unwrap_or(&path);
    let question = format!("Move {name} to trash?");
    menu.separator()
        .item("Move to trash…", move |w| {
            menus::confirm(w, question, "Move to trash", move |w| {
                act(w, Action::Manage(Manage::ConfirmDelete(path)));
            });
        })
        .danger()
        .enabled(free)
}
/// A note's landing row or tab.
pub(super) fn attach(w: &mut World, e: Entity, path: String) {
    menus::attach(w, e, move |w| match w.resource::<Notes>() {
        Some(n) => note(n, &path),
        None => Menu::default(),
    });
}
/// The library tree reports its own right-clicks, by row.
pub(super) fn row(w: &mut World, n: &Notes, tree: Entity, id: NodeId, at: [f32; 2]) {
    if !can_deactivate_views(w, n) {
        return;
    }
    let menu = match n.tree_paths.get(&id) {
        Some(path) => note(n, path),
        None => {
            let folder = n.tree_ids.iter().find_map(|(key, v)| {
                (*v == id)
                    .then(|| key.strip_prefix("folder:").map(str::to_owned))
                    .flatten()
            });
            let Some(folder) = folder else { return };
            copy_path(new_beside(n, Menu::default(), &folder), &folder)
        }
    };
    menus::open_at(w, tree, at, menu);
}
