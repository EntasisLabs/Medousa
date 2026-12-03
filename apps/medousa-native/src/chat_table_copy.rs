//! Copy an individual rendered table from a reply's action row.
use super::*;
use rndr_ui::menu::{MenuAt, MenuDismissed, MenuHandle, MenuItem, MenuPicked, open_menu};
use std::time::Duration;

const COPY_TABLE: u64 = 0x7461626c65;
struct Pending(Entity);
impl Component for Pending {}

#[derive(Clone, PartialEq)]
struct Table {
    view: Entity,
    header: usize,
    caption: String,
}
struct Choices(Vec<Table>);
impl Component for Choices {}
struct Picker(MenuHandle);
impl Component for Picker {}
struct Copied(Duration);
impl Component for Copied {}

pub(super) fn queue(
    w: &mut World,
    row: Entity,
    body: Entity,
    has_action_row: bool,
    ordered: &mut Vec<Entity>,
) {
    if let Some(button) = children_of(w, row)
        .into_iter()
        .find(|&e| w.has::<Choices>(e))
    {
        if has_action_row {
            ordered.push(button);
        } else {
            despawn(w, button);
        }
    }
    if has_action_row {
        w.insert(row, Pending(body));
    }
}

fn tables(w: &World, body: Entity) -> Vec<Table> {
    let mut found = Vec::new();
    for view in children_of(w, body) {
        let Some(doc) = w.get::<MarkdownView>(view) else {
            continue;
        };
        for (header, block) in doc
            .blocks()
            .iter()
            .enumerate()
            .filter(|(_, b)| b.table_header)
        {
            let caption = block
                .cells
                .iter()
                .take(3)
                .map(|(r, _)| block.text[r.clone()].trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            found.push(Table {
                view,
                header,
                caption,
            });
        }
    }
    found
}

// Use the same decoded cell ranges that RNDR draws, including empty cells.
// Plain-text destinations get TSV, rich clipboard destinations get a table.
fn clipboard_data(w: &World, table: &Table) -> Option<(String, String)> {
    let blocks = w
        .get::<MarkdownView>(table.view)?
        .blocks()
        .get(table.header..)?;
    if !blocks.first()?.table_header {
        return None;
    }
    let mut text = String::new();
    let mut html = String::from("<table>");
    for (i, row) in blocks.iter().enumerate() {
        if row.cells.is_empty() || (i > 0 && row.table_header) {
            break;
        }
        if i > 0 {
            text.push('\n');
        }
        html.push_str("<tr>");
        let (open, close) = if row.table_header {
            ("<th>", "</th>")
        } else {
            ("<td>", "</td>")
        };
        for (j, (range, _)) in row.cells.iter().enumerate() {
            let cell = &row.text[range.clone()];
            if j > 0 {
                text.push('\t');
            }
            if cell.contains(['\n', '\r', '\t', '"']) {
                text.push('"');
                text.push_str(&cell.replace('"', "\"\""));
                text.push('"');
            } else {
                text.push_str(cell);
            }
            html.push_str(open);
            html.push_str(
                &cell
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;"),
            );
            html.push_str(close);
        }
        html.push_str("</tr>");
    }
    html.push_str("</table>");
    Some((text, html))
}

fn button(w: &mut World, row: Entity, icon: Icon, label: &str) -> Entity {
    let h = visual::icon_action(w, row, COPY_TABLE, icon, label, true);
    let layout = w.get_mut::<Layout>(h.root).unwrap();
    layout.width = Size::Px(28.);
    layout.height = Size::Px(28.);
    w.insert(
        h.root,
        Absolute {
            left: Some(32.),
            bottom: Some(0.),
            ..Default::default()
        },
    );
    w.insert(
        h.label,
        rndr_ui::UiStyle {
            foreground: Some(rndr_ui::Token::Secondary.into()),
            ..Default::default()
        },
    );
    h.root
}
fn label(count: usize) -> &'static str {
    if count > 1 {
        "Copy table…"
    } else {
        "Copy table"
    }
}

pub(crate) fn sync(w: &mut World) {
    for row in w.entities_with::<Pending>() {
        let body = w.remove::<Pending>(row).unwrap().0;
        let choices = tables(w, body);
        let old = children_of(w, row)
            .into_iter()
            .find(|&e| w.has::<Choices>(e));
        if let Some(e) = old {
            if w.get::<Choices>(e).unwrap().0 == choices {
                continue;
            }
            if let Some(Picker(menu)) = w.remove::<Picker>(e) {
                menu.close(w);
            }
            if choices.is_empty() {
                despawn(w, e);
                continue;
            }
            w.remove::<Copied>(e);
        } else if choices.is_empty() {
            continue;
        }
        let e = button(w, row, Icon::Table, label(choices.len()));
        if old.is_none() {
            w.insert(e, RevealOnMessageHover);
            w.insert(e, Opacity(0.));
        }
        w.insert(e, Choices(choices));
    }
    for e in w.entities_with::<Picker>() {
        let menu = w.get::<Picker>(e).unwrap().0.root;
        if let Some(pick) = rndr_core::events::<MenuPicked>(w)
            .iter()
            .find(|p| p.menu == menu)
        {
            let index = pick.item as usize;
            w.remove::<Picker>(e);
            copy(w, e, index);
        } else if rndr_core::events::<MenuDismissed>(w)
            .iter()
            .any(|p| p.menu == menu)
        {
            w.remove::<Picker>(e);
        }
    }
    let now = w.resource::<Time>().map(|t| t.now).unwrap_or_default();
    for e in w.entities_with::<Copied>() {
        if now >= w.get::<Copied>(e).unwrap().0 {
            w.remove::<Copied>(e);
            button(
                w,
                w.get::<Parent>(e).unwrap().entity,
                Icon::Table,
                label(w.get::<Choices>(e).unwrap().0.len()),
            );
        }
    }
}

/// The table holding `row` of `view`, ready for [`put`].
pub(super) fn around(w: &World, view: Entity, row: usize) -> Option<(String, String)> {
    let blocks = w.get::<MarkdownView>(view)?.blocks();
    if blocks.get(row)?.cells.is_empty() {
        return None;
    }
    let header = (0..=row).rev().find(|&i| blocks[i].table_header)?;
    let caption = String::new();
    let table = Table {
        view,
        header,
        caption,
    };
    clipboard_data(w, &table)
}
pub(super) fn put(w: &mut World, (text, html): (String, String)) {
    if w.resource::<Clipboard>().is_none() {
        w.insert_resource(Clipboard::default());
    }
    let clip = w.resource_mut::<Clipboard>().unwrap();
    clip.html_text = text.clone();
    clip.text = text;
    clip.html = html;
    clip.dirty = true;
}
fn copy(w: &mut World, e: Entity, index: usize) {
    let Some(data) = w
        .get::<Choices>(e)
        .and_then(|c| c.0.get(index))
        .and_then(|t| clipboard_data(w, t))
    else {
        return;
    };
    put(w, data);
    button(w, w.get::<Parent>(e).unwrap().entity, Icon::Check, "Copied");
    let now = w.resource::<Time>().map(|t| t.now).unwrap_or_default();
    w.insert(e, Copied(now + Duration::from_millis(1500)));
}

pub(super) fn action(w: &mut World, intent: &ActionIntent) -> bool {
    let Some(choices) = w.get::<Choices>(intent.entity) else {
        return false;
    };
    if rndr_ui::controls::host_intent(w, intent)
        != Some(rndr_ui::controls::HostIntent::Command(COPY_TABLE))
    {
        return false;
    }
    if choices.0.len() == 1 {
        copy(w, intent.entity, 0);
    } else {
        let entries = choices
            .0
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut name = format!("Table {}", i + 1);
                if !t.caption.is_empty() {
                    name.push_str(" · ");
                    name.push_str(&t.caption);
                }
                MenuItem::new(i as u64, name).into()
            })
            .collect::<Vec<_>>();
        if let Some(Picker(menu)) = w.remove::<Picker>(intent.entity) {
            menu.close(w);
        }
        if let Ok(menu) = open_menu(w, intent.entity, MenuAt::Below, &entries) {
            w.insert(intent.entity, Picker(menu));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_table_copies_immediately_and_multiple_tables_pick_independently() {
        let mut app = App::new();
        app.add_plugin(rndr_ui::UiPlugin);
        app.add_plugin(MarkdownPlugin);
        app.add_system(Schedule::PostUpdate, sync);
        app.world_mut().insert_resource(Viewport::new(600., 500.));
        let w = app.world_mut();
        let row = w.spawn((Layout::column(),));
        let body = w.spawn((Layout::column(),));
        set_parent(w, body, row);
        let first =
            "Intro\n\n| Name | Result |\n| --- | --- |\n| **A** | one\\|two |\n| B | |\n\nAfter.";
        let view = markdown_view(w, first);
        set_parent(w, view, body);
        w.insert(row, Pending(body));
        for _ in 0..6 {
            app.update();
        }
        let w = app.world_mut();
        let e = w.entities_with::<Choices>()[0];
        let intent = ActionIntent {
            entity: e,
            name: w.get::<Button>(e).unwrap().action.clone(),
        };
        assert!(action(w, &intent));
        let clip = w.resource::<Clipboard>().unwrap();
        assert_eq!(clip.text, "Name\tResult\nA\tone|two\nB\t");
        assert_eq!(clip.html_text, clip.text);
        assert!(clip.html.contains("<th>Name</th><th>Result</th>"));
        let second = "\n\n| Key | Value |\n| --- | --- |\n| Q | `<a>&` |\n\n```text\n| fake | table |\n| --- | --- |\n```";
        w.get_mut::<MarkdownView>(view).unwrap().push_str(second);
        w.insert(row, Pending(body));
        for _ in 0..4 {
            app.update();
        }
        let w = app.world_mut();
        assert_eq!(w.get::<Choices>(e).unwrap().0.len(), 2);
        assert!(action(w, &intent));
        let menu = w.get::<Picker>(e).unwrap().0;
        rndr_core::send(
            w,
            MenuPicked {
                menu: menu.root,
                item: 1,
            },
        );
        menu.close(w);
        app.update();
        let clip = app.world().resource::<Clipboard>().unwrap();
        assert_eq!(clip.text, "Key\tValue\nQ\t<a>&");
        assert!(clip.html.contains("<td>&lt;a&gt;&amp;</td>"));
        let w = app.world_mut();
        w.get_mut::<MarkdownView>(view)
            .unwrap()
            .set_markdown("Only prose now");
        w.insert(row, Pending(body));
        app.update();
        assert!(!app.world().is_alive(e));
    }
}
