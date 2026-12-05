//! Right-click menu for a chat message and what is under the pointer in it.
use super::*;
use crate::menus::{self, Menu};

pub(super) fn attach(w: &mut World, root: Entity, row: Entity) {
    menus::attach(w, row, move |w| menu(w, root, row));
}

/// The drawn text block at the pointer: its view, its index, the byte.
fn block_at(w: &World, [x, y]: [f32; 2]) -> Option<(Entity, usize, usize)> {
    let hit = hit_test(w, x, y)?;
    let mut block = hit;
    let mut view = w.get::<Parent>(hit)?.entity;
    while !w.has::<MarkdownView>(view) {
        (block, view) = (view, w.get::<Parent>(view)?.entity);
    }
    // One child per block, unless RNDR has left some undrawn.
    let drawn = children_of(w, view);
    let blocks = w.get::<MarkdownView>(view)?.blocks();
    if drawn.len() != blocks.len() {
        return None;
    }
    let index = drawn.iter().position(|e| *e == block)?;
    let byte = w
        .get::<TextLayout>(hit)
        .zip(w.get::<Rect>(hit))
        .map_or(0, |(text, r)| {
            text.index_at(x - r.x - TEXT_ORIGIN_X, y - r.y - TEXT_ORIGIN_Y)
        });
    // A table row is one block; each cell draws its own part of it.
    let cell = w.get::<Parent>(hit).map_or(0, |p| {
        let cells = children_of(w, p.entity);
        let mut cells = cells.into_iter().filter(|e| w.has::<Label>(*e));
        cells.position(|e| e == hit).unwrap_or(0)
    });
    let start = blocks[index].cells.get(cell).map_or(0, |(r, _)| r.start);
    Some((view, index, start + byte))
}
fn link(w: &World, view: Entity, index: usize, byte: usize) -> Option<String> {
    let links = &w.get::<MarkdownView>(view)?.blocks()[index].links;
    let link = links.iter().find(|l| (l.start..l.end).contains(&byte))?;
    Some(link.href.clone())
}
fn selection(w: &World, e: Entity, found: &mut Vec<String>) {
    let text = match (w.get::<MarkdownView>(e), w.get::<Selectable>(e)) {
        (Some(view), _) => view.selected_text(),
        (_, Some(s)) => w
            .get::<Label>(e)
            .map_or(String::new(), |l| s.selected(&l.text).into()),
        _ => String::new(),
    };
    if !text.is_empty() {
        found.push(text);
    }
    for child in children_of(w, e) {
        selection(w, child, found);
    }
}

fn menu(w: &mut World, root: Entity, row: Entity) -> Menu {
    let mut menu = Menu::default();
    let Some(state) = w.get::<Timeline>(root) else {
        return menu;
    };
    let Some(message) = state.rows.iter().find(|r| r.entity == row) else {
        return menu;
    };
    let (session, text, entry) = (state.session.clone(), message.copy.clone(), message.entry);

    let mut selected = Vec::new();
    selection(w, row, &mut selected);
    if !selected.is_empty() {
        let text = selected.join("\n\n");
        menu = menu
            .item("Copy", move |w| menus::copy(w, text))
            .keys(Keystroke::character('c').primary().display(platform_of(w)));
    }
    // From the keyboard the menu is for the message alone.
    let pointer = w.resource::<Input>().map(|i| i.pointer);
    if let Some(at) = pointer
        .filter(|p| p.pressed)
        .map(|p| p.press_at.unwrap_or(p.position))
    {
        if let Some((view, index, byte)) = block_at(w, at) {
            if let Some(href) = link(w, view, index, byte) {
                let open = href.clone();
                let web = href.starts_with("https://") || href.starts_with("http://");
                let outside = href.clone();
                menu = menu.item("Open link", move |w| {
                    crate::navigation::follow(w, root, &open)
                });
                if web {
                    menu = menu.item("Open in default browser", move |w| {
                        let _ = request_open_url(w, &outside);
                    });
                }
                menu = menu.item("Copy link", move |w| menus::copy(w, href));
            }
            if let Some(table) = table_copy::around(w, view, index) {
                menu = menu.item("Copy table", move |w| table_copy::put(w, table));
            }
        }
        let mut over = hit_test(w, at[0], at[1]);
        while let Some(e) = over {
            if let Some(code) = code_blocks::source_of(w, e) {
                menu = menu.item("Copy code", move |w| menus::copy(w, code));
                break;
            }
            over = w.get::<Parent>(e).map(|p| p.entity);
        }
    }
    menu = menu
        .item("Copy message", move |w| menus::copy(w, text))
        .separator();
    // Other people's exchanges are only read here.
    if w.has::<ReadingIdentity>(root) {
        return menu;
    }
    menu.item("Fork from here", move |w| {
        crate::ui::fork(w, session, entry);
    })
    .enabled(entry.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menus::tests::{labels, middle, pick, right_click};

    const REPLY: &str = "See [the guide](https://example.org/guide) first.\n\n\
        | Name | Where |\n| --- | --- |\n| [x](https://one.test) | [x](https://two.test) |\n\n\
        ```rust\nfn main() {}\n```\n\nDone.";

    fn app(reading: bool) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugin(rndr_ui::UiPlugin);
        app.add_plugin(MarkdownPlugin);
        app.world_mut().insert_resource(Viewport::new(900., 900.));
        app.add_system(Schedule::Update, crate::menus::tick);
        app.add_system(Schedule::PostUpdate, code_blocks::sync);
        app.add_system(Schedule::PostUpdate, table_copy::sync);
        let w = app.world_mut();
        let parent = w.spawn((Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },));
        let root = setup(w, parent);
        if reading {
            let (sender, recipient) = ("A".into(), "B".into());
            w.insert(root, ReadingIdentity { sender, recipient });
        }
        let saved = serde_json::json!({
            "authorityId": "a", "sessionId": "s", "entryId": "e", "entrySeq": 7
        });
        let snapshot: ChatSnapshot = serde_json::from_value(serde_json::json!({
            "sessionId": "s", "authorityId": "a", "revision": 1, "items": [
                {"id": "a", "role": "assistant", "content": REPLY, "transcript": saved},
                {"id": "u", "role": "user", "content": "Not *saved* yet"},
            ]
        }))
        .unwrap();
        for _ in 0..8 {
            sync(app.world_mut(), root, Some(&snapshot));
            app.update();
        }
        (app, root)
    }
    fn row(app: &App, root: Entity, i: usize) -> Entity {
        app.world().get::<Timeline>(root).unwrap().rows[i].entity
    }
    /// Every label reading `text`, in the order drawn.
    fn find(w: &World, e: Entity, text: &str, found: &mut Vec<Entity>) {
        if w.get::<Label>(e).is_some_and(|l| l.text.contains(text)) {
            found.push(e);
        }
        for child in children_of(w, e) {
            find(w, child, text, found);
        }
    }
    /// Right-click the start of the `i`th label reading `text`.
    fn click(app: &mut App, root: Entity, text: &str, i: usize, x: f32) -> Vec<String> {
        let mut found = Vec::new();
        find(app.world(), root, text, &mut found);
        let r = *app.world().get::<Rect>(found[i]).unwrap();
        right_click(app, [r.x + TEXT_ORIGIN_X + x, r.y + r.h / 2.]);
        labels(app.world())
    }
    fn copied(app: &App) -> &str {
        &app.world().resource::<Clipboard>().unwrap().text
    }

    #[test]
    fn links_tables_and_code_are_found_under_the_pointer() {
        let (mut app, root) = app(false);
        let message = ["Copy message", "Fork from here"];
        assert_eq!(click(&mut app, root, "See the", 0, 2.), message);
        pick(&mut app, "Copy message");
        assert_eq!(copied(&app), REPLY);

        let link = [
            "Open link",
            "Open in default browser",
            "Copy link",
            "Copy message",
            "Fork from here",
        ];
        assert_eq!(click(&mut app, root, "See the", 0, 60.), link);
        pick(&mut app, "Copy link");
        assert_eq!(copied(&app), "https://example.org/guide");
        // Cells reading the same still lead to their own links.
        for (i, href) in ["https://one.test", "https://two.test"]
            .into_iter()
            .enumerate()
        {
            let mut cells = Vec::new();
            find(app.world(), root, "x", &mut cells);
            cells.retain(|e| app.world().get::<Label>(*e).unwrap().text == "x");
            let r = *app.world().get::<Rect>(cells[i]).unwrap();
            right_click(&mut app, [r.x + TEXT_ORIGIN_X + 2., r.y + r.h / 2.]);
            pick(&mut app, "Copy link");
            assert_eq!(copied(&app), href);
        }
        click(&mut app, root, "Where", 0, 2.);
        pick(&mut app, "Copy table");
        assert_eq!(copied(&app), "Name\tWhere\nx\tx");
        click(&mut app, root, "fn main", 0, 2.);
        pick(&mut app, "Copy code");
        assert_eq!(copied(&app), "fn main() {}\n");
    }
    #[test]
    fn selected_text_comes_first_and_survives_the_click() {
        let (mut app, root) = app(false);
        let e = row(&app, root, 1);
        let mut found = Vec::new();
        find(app.world(), e, "Not *saved*", &mut found);
        let mut view = found[0];
        while !app.world().has::<MarkdownView>(view) {
            view = app.world().get::<Parent>(view).unwrap().entity;
        }
        let w = app.world_mut();
        w.get_mut::<MarkdownView>(view).unwrap().select_all();
        let selected = w.get::<MarkdownView>(view).unwrap().selected_text();
        let at = middle(app.world(), found[0]);
        right_click(&mut app, at);
        assert_eq!(
            labels(app.world()),
            ["Copy", "Copy message", "Fork from here"]
        );
        pick(&mut app, "Copy");
        assert_eq!(copied(&app), selected);
        // Nothing to fork from until the message is saved.
        assert_eq!(
            app.world().get::<Timeline>(root).unwrap().rows[1].entry,
            None
        );
        let saved = &app.world().get::<Timeline>(root).unwrap().rows[0];
        assert_eq!(saved.entry, Some(7));
    }
    #[test]
    fn exchanges_being_read_cannot_be_forked() {
        let (mut app, root) = app(true);
        assert_eq!(click(&mut app, root, "Done.", 0, 2.), ["Copy message"]);
    }
}
