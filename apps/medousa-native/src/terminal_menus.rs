//! What right-clicking a pane, a tab or a sidebar row offers.
use super::panes::{Command, run, select, stroke};
use super::*;
use crate::menus::{self, Menu};
use crate::multiplexer_model::Edge;

fn with(w: &mut World, change: impl FnOnce(&mut World, &mut View)) {
    if let Some(mut d) = w.resource_mut::<ViewState>().and_then(|s| s.0.take()) {
        change(w, &mut d);
        w.resource_mut::<ViewState>().unwrap().0 = Some(d);
    }
}
fn view(w: &World) -> Option<&View> {
    w.resource::<ViewState>()?.0.as_ref()
}
fn command(menu: Menu, label: &str, pane: u64, command: Command) -> Menu {
    menu.item(label, move |w| {
        with(w, |w, d| run(w, d, pane, command));
    })
}
fn splits(w: &World, menu: Menu, pane: u64) -> Menu {
    let room = view(w).is_some_and(|d| d.panes.len() < 32);
    let menu = command(menu, "Split right", pane, Command::Split(Edge::Right))
        .keys(hint(w, "terminal.split-right"))
        .enabled(room);
    command(menu, "Split down", pane, Command::Split(Edge::Bottom))
        .keys(hint(w, "terminal.split-down"))
        .enabled(room)
}
fn hint(w: &World, name: &str) -> String {
    stroke(panes::mac(w), name).display(platform_of(w))
}
fn clipboard_chord(w: &World, letter: char) -> Keystroke {
    let stroke = Keystroke::character(letter).primary();
    if panes::mac(w) {
        stroke
    } else {
        stroke.shift()
    }
}
/// Copy and paste are the emulator's own: hand it the keys for them.
fn press(w: &mut World, pane: u64, letter: char) {
    let Some(entity) = view(w).and_then(|d| d.panes.get(&pane)).map(|p| p.entity) else {
        return;
    };
    let shift = !panes::mac(w);
    crate::text_menu::press(w, entity, letter, shift);
}
fn copy_folder(menu: Menu, folder: Option<String>) -> Menu {
    match folder.filter(|f| !f.is_empty()) {
        Some(folder) => menu.item("Copy folder path", move |w| menus::copy(w, folder)),
        None => menu,
    }
}
fn folder(p: &Pane) -> Option<String> {
    Some(p.here.clone().unwrap_or_else(|| p.cwd.clone()))
}
/// Ending stops whatever the shell runs, so it asks unless that is nothing.
fn end(menu: Menu, session: Option<String>, program: Option<String>) -> Menu {
    let Some(session) = session else { return menu };
    let menu = menu.separator();
    if program.as_deref().is_some_and(panes::shell) {
        return menu
            .item("End shell", move |w| send_end(w, session))
            .danger();
    }
    let question = match program {
        Some(program) => format!("{program} is still running"),
        None => "Anything running here will stop".into(),
    };
    menu.item("End shell…", move |w| {
        menus::confirm(w, question, "End shell", move |w| send_end(w, session));
    })
    .danger()
}
fn send_end(w: &mut World, session: String) {
    let sent = w
        .resource::<Service>()
        .and_then(|s| s.end.as_ref())
        .is_some_and(|tx| tx.try_send(session).is_ok());
    if !sent {
        with(w, |_, d| {
            d.status = "Could not reach the workshop to end that shell.".into();
            d.redraw = true;
        });
    }
}

fn clipboard(w: &World, menu: Menu, id: u64, p: &Pane) -> Menu {
    // A plain click leaves one cell selected.
    let selection = w
        .get::<MonoGrid>(p.entity)
        .is_some_and(|g| g.selection.len() > 1 || g.selection.iter().any(|b| b.end > b.start + 1));
    menu.item("Copy", move |w| press(w, id, 'c'))
        .keys(clipboard_chord(w, 'c').display(platform_of(w)))
        .enabled(selection)
        .item("Paste", move |w| press(w, id, 'v'))
        .keys(clipboard_chord(w, 'v').display(platform_of(w)))
        .enabled(p.connected)
}
/// For a shell shown in a Workspace pane: what comes before that pane's own
/// items, and what after. Nothing if the shell's program took the click.
pub fn workspace_menu(w: &World, id: u64, items: impl FnOnce(Menu) -> Menu) -> Menu {
    let Some(p) = view(w).and_then(|d| d.panes.get(&id)) else {
        return items(Menu::default());
    };
    if p.clicked {
        return Menu::default();
    }
    let menu = copy_folder(clipboard(w, Menu::default(), id, p), folder(p));
    end(
        items(menu.separator()),
        p.session.clone(),
        p.program.clone(),
    )
}

pub(super) fn pane(w: &mut World, id: u64) -> Menu {
    let menu = Menu::default();
    // A program that uses the mouse has already had this click.
    if view(w)
        .and_then(|d| d.panes.get(&id))
        .is_none_or(|p| p.clicked)
    {
        return menu;
    }
    with(w, |_, d| {
        let zoomed = panes::active_tab(d).is_some_and(|i| d.tabs_open[i].zoomed);
        select(d, id);
        if let Some(i) = panes::active_tab(d) {
            d.tabs_open[i].zoomed = zoomed;
        }
    });
    let d = view(w).unwrap();
    let p = &d.panes[&id];
    let tab = panes::active_tab(d).map(|i| &d.tabs_open[i]);
    let menu = clipboard(w, menu, id, p);
    let mut menu = splits(w, copy_folder(menu, folder(p)).separator(), id);
    if let Some(tab) = tab.filter(|t| t.panes().len() > 1) {
        let label = if tab.zoomed {
            "Restore pane"
        } else {
            "Expand pane"
        };
        menu = command(menu, label, id, Command::Zoom).keys(hint(w, "terminal.zoom"));
    }
    menu = menu.separator();
    if !p.connected && p.frames.is_none() && p.session.is_some() {
        menu = command(menu, "Reconnect", id, Command::Reconnect);
    }
    let menu = command(menu, "Close pane", id, Command::Close).keys(hint(w, "terminal.close"));
    end(menu, p.session.clone(), p.program.clone())
}

pub(super) fn tab(w: &mut World, id: u64) -> Menu {
    let menu = Menu::default();
    let Some(d) = view(w) else { return menu };
    let Some(tab) = d.tabs_open.iter().find(|t| t.id == id) else {
        return menu;
    };
    let Some(p) = d.panes.get(&tab.focused) else {
        return menu;
    };
    let close_tabs = move |keep: bool| {
        move |w: &mut World| {
            with(w, |w, d| {
                let panes: Vec<u64> = d
                    .tabs_open
                    .iter()
                    .filter(|t| (t.id == id) != keep)
                    .flat_map(panes::Tab::panes)
                    .collect();
                for pane in panes {
                    close(w, d, pane);
                }
            });
        }
    };
    let menu = copy_folder(splits(w, menu, tab.focused).separator(), folder(p))
        .separator()
        .item("Close tab", close_tabs(false))
        .item("Close other tabs", close_tabs(true))
        .enabled(d.tabs_open.len() > 1);
    if tab.panes().len() > 1 {
        return menu;
    }
    end(menu, p.session.clone(), p.program.clone())
}

/// A running shell in the sidebar, attached here or not.
pub(super) fn running(w: &mut World, work: &str, session: &str) -> Menu {
    let menu = Menu::default();
    let Some(d) = view(w) else { return menu };
    let attached = d
        .panes
        .iter()
        .find(|(_, p)| p.session.as_deref() == Some(session));
    let (place, program) = match attached {
        Some((_, p)) => (folder(p), p.program.clone()),
        None => {
            let listed = d
                .sessions
                .iter()
                .find(|s| s["session_id"].as_str() == Some(session));
            let now = listed.map(|s| &s["foreground"]);
            let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_owned);
            (
                text(now.map(|n| &n["cwd"])).or_else(|| text(listed.map(|s| &s["cwd"]))),
                text(now.map(|n| &n["program"])),
            )
        }
    };
    let open = |beside: bool| {
        let (work, session) = (work.to_owned(), session.to_owned());
        move |w: &mut World| {
            with(w, |w, d| {
                d.place = beside.then(|| panes::beside(d)).flatten();
                show_shell(w, d, work, session);
                d.place = None;
            });
        }
    };
    let mut menu = menu.item("Open", open(false));
    if attached.is_none() && d.selected.is_some() {
        menu = menu.item("Open in split", open(true));
    }
    menu = copy_folder(menu, place);
    if let Some((id, _)) = attached {
        menu = command(menu.separator(), "Close pane", *id, Command::Close);
    }
    end(menu, Some(session.to_owned()), program)
}

pub(super) fn undertaking(w: &mut World, work: &str) -> Menu {
    let open = |beside: bool| {
        let work = work.to_owned();
        move |w: &mut World| {
            with(w, |w, d| {
                d.place = beside.then(|| panes::beside(d)).flatten();
                new_shell(w, d, work);
                d.place = None;
            });
        }
    };
    let menu = Menu::default().item("New terminal", open(false));
    if view(w).is_some_and(|d| d.selected.is_some()) {
        menu.item("New terminal in split", open(true))
    } else {
        menu
    }
}
