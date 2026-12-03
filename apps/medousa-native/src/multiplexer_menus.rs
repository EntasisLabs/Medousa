//! What right-clicking a tab, a pane or a Workspace sidebar row offers.
use super::*;
use crate::menus::{self, Menu};

fn edit(w: &mut World, change: impl FnOnce(&mut Multiplexer) -> Result<(), String>) {
    if !can_deactivate(w) {
        return;
    }
    let mut s = std::mem::take(w.resource_mut::<State>().unwrap());
    s.rendered.clear();
    s.catalog_key.clear();
    let result = change(&mut s.model);
    settle(w, s, result);
    sync(w);
}
fn model(w: &World) -> &Multiplexer {
    &w.resource::<State>().unwrap().model
}
fn room(w: &World) -> bool {
    model(w).active().groups.len() < model::MAX_GROUPS
}
const SPLITS: [(&str, Edge); 2] = [("Split right", Edge::Right), ("Split down", Edge::Bottom)];

/// Nothing to zoom while the pane has the desktop to itself.
fn zoom(menu: Menu, d: &model::Desktop, group: u64) -> Menu {
    if d.groups.len() < 2 {
        return menu;
    }
    let label = if d.zoomed_group == Some(group) {
        "Restore pane"
    } else {
        "Zoom pane"
    };
    menu.item(label, move |w| edit(w, |m| m.toggle_zoom(group)))
}

/// Where a pane's content has no menu of its own. RNDR keeps its header, which
/// drags the window, for the system's window menu.
pub(super) fn pane(w: &mut World, group: u64) -> Menu {
    let s = w.resource::<State>().unwrap();
    let d = s.model.active();
    let Some(g) = d.group(group) else {
        return Menu::default();
    };
    let items = |mut menu: Menu| {
        menu = menu
            .item("Open or create…", move |w| {
                edit(w, |m| m.focus_group(group));
                run(w, Action::Pick(None));
            })
            .separator();
        for (label, edge) in SPLITS {
            menu = menu
                .item(label, move |w| {
                    edit(w, |m| m.split_group(group, edge).map(|_| ()))
                })
                .enabled(room(w));
        }
        menu = zoom(menu, d, group);
        if d.groups.len() < 2 {
            return menu;
        }
        menu.separator().item("Close pane", move |w| {
            edit(w, |m| {
                let tabs = m.active().group(group).map(|g| g.tabs.clone());
                let tabs = tabs.unwrap_or_default();
                if tabs.is_empty() {
                    return m.remove_empty_group(group);
                }
                tabs.iter().try_for_each(|t| m.close_tab(t.id))
            });
        })
    };
    let shown = g
        .active()
        .and_then(|t| s.items.iter().find(|i| i.resource == t.resource));
    match shown.map(|i| &i.local) {
        // The shell adds its own items around the rest.
        Some(Local::Terminal(id)) => crate::terminal::workspace_menu(w, *id, items),
        _ => items(Menu::default()),
    }
}

pub(super) fn tab(w: &mut World, tab: u64) -> Menu {
    let mut menu = Menu::default();
    let m = model(w);
    let Some(group) = m.active().tab_group(tab) else {
        return menu;
    };
    let several = m.active().group(group).unwrap().tabs.len() > 1;
    for (label, edge) in SPLITS {
        menu = menu
            .item(label, move |w| {
                edit(w, |m| {
                    let beside = m.split_group(group, edge)?;
                    // The only tab stays, with an empty pane beside it.
                    if several {
                        m.move_tab(tab, beside, 0)?;
                    }
                    Ok(())
                })
            })
            .enabled(room(w));
    }
    let mut desktops = Menu::default();
    for d in m.desktops.iter().filter(|d| d.id != m.active_desktop) {
        let id = d.id;
        desktops = desktops.item(&d.name, move |w| edit(w, |m| m.send_tab(tab, id)));
    }
    desktops = desktops
        .separator()
        .item("New desktop", move |w| {
            edit(w, |m| {
                let here = m.active_desktop;
                let there = m.create_desktop(m.free_name())?;
                m.select_desktop(here)?;
                m.send_tab(tab, there)
            })
        })
        .enabled(m.desktops.len() < model::MAX_DESKTOPS);
    zoom(menu, m.active(), group)
        .separator()
        .submenu("Move to desktop", desktops)
        .separator()
        .item("Close tab", move |w| edit(w, |m| m.close_tab(tab)))
        .item("Close other tabs", move |w| {
            edit(w, |m| {
                let tabs = m.active().group(group).map(|g| g.tabs.clone());
                let mut others = tabs.into_iter().flatten().filter(|t| t.id != tab);
                others.try_for_each(|t| m.close_tab(t.id))
            })
        })
        .enabled(several)
}

pub(super) fn desktop(w: &mut World, id: u64) -> Menu {
    let m = model(w);
    let Some(d) = m.desktops.iter().find(|d| d.id == id) else {
        return Menu::default();
    };
    let question = format!("Delete {}?", d.name);
    let mut menu = Menu::default();
    if id != m.active_desktop {
        menu = menu.item("Open", move |w| run(w, Action::Desktop(id)));
    }
    menu.item("Rename", move |w| {
        run(w, Action::Desktop(id));
        run(w, Action::StartRename);
    })
    .item("Duplicate", move |w| {
        run(w, Action::Desktop(id));
        run(w, Action::Duplicate);
    })
    .enabled(m.desktops.len() < model::MAX_DESKTOPS)
    .separator()
    .item("Delete desktop…", move |w| {
        menus::confirm(w, question, "Delete desktop", move |w| {
            run(w, Action::Delete(id));
        });
    })
    .danger()
    .enabled(m.desktops.len() > 1)
}

/// Something open in this window, in a tab here or not.
pub(super) fn item(w: &mut World, resource: &Resource) -> Menu {
    let d = model(w).active();
    let mut tabs = d.groups.iter().flat_map(|g| &g.tabs);
    let tab = tabs.find(|t| &t.resource == resource).map(|t| t.id);
    let focused = d.group(d.focused_group).unwrap();
    let alone = focused.tabs.iter().all(|t| Some(t.id) == tab);
    let (open, beside) = (resource.clone(), resource.clone());
    let menu = Menu::default()
        .item("Open here", move |w| run(w, Action::Open(open)))
        .item("Open in split", move |w| {
            run(w, Action::Split(Edge::Right));
            run(w, Action::Open(beside));
        })
        .enabled(!alone && room(w));
    match tab {
        Some(tab) => menu
            .separator()
            .item("Close tab", move |w| edit(w, |m| m.close_tab(tab))),
        None => menu,
    }
}

pub(super) fn layout(id: u64) -> Menu {
    Menu::default()
        .item("Apply to this desktop", move |w| {
            run(w, Action::ApplyTemplate(id))
        })
        .separator()
        .item("Delete layout", move |w| run(w, Action::DeleteTemplate(id)))
        .danger()
}
