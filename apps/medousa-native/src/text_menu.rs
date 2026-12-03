//! Cut, copy and paste on right-click, wherever text is edited. Fields need no
//! setup: one is recognised as the click reaches it.
use crate::menus::{self, Menu};
use rndr_core::editing::{SourceDocuments, attached_source};
use rndr_core::*;
use std::sync::Arc;

/// The keys for what was picked, for the next frame.
struct Typed(Option<(Entity, KeyEvent)>);
/// A field loses its caret when the menu takes the keyboard, so it is kept.
#[derive(Default)]
struct Kept {
    /// Before the click, which may move it.
    before: Option<Caret>,
    open: Option<(Entity, Caret)>,
}
type More = dyn Fn(&mut World, Menu) -> Menu + Send + Sync;
#[derive(Clone)]
struct Extra(Arc<More>);
impl Component for Extra {}

pub fn install(app: &mut App) {
    app.world_mut().insert_resource(Typed(None));
    app.world_mut().insert_resource(Kept::default());
    app.add_system_front(Schedule::Input, input);
}
/// Add a view's own items below the usual ones.
pub fn extend(
    w: &mut World,
    e: Entity,
    menu: impl Fn(&mut World, Menu) -> Menu + Send + Sync + 'static,
) {
    w.insert(e, Extra(Arc::new(menu)));
}
/// Press `letter` with the platform's shortcut key, as if typed into `e`.
pub fn press(w: &mut World, e: Entity, letter: char, shift: bool) {
    if let Some(focus) = w.resource_mut::<Focus>() {
        focus.entity = Some(e);
    }
    let mac = platform_of(w).primary_is_super();
    let modifiers = Modifiers {
        super_key: mac,
        ctrl: !mac,
        shift,
        ..Default::default()
    };
    w.insert_resource(Typed(Some((e, KeyEvent::character(letter, modifiers)))));
    frame_wake(w).wake();
}

fn field(w: &World, e: Entity) -> bool {
    w.has::<TextField>(e) || w.has::<Prompt>(e)
}
fn editable(w: &World, mut e: Entity) -> Option<Entity> {
    loop {
        if field(w, e) || w.has::<Editor>(e) || rndr_markdown_ui::document_of(w, e).is_some() {
            return Some(e);
        }
        e = w.get::<Parent>(e)?.entity;
    }
}
fn input(w: &mut World) {
    let platform = platform_of(w);
    let focus = w.resource::<Focus>().and_then(|f| f.entity);
    let typed = w.resource_mut::<Typed>().and_then(|t| t.0.take());
    let Some(input) = w.resource_mut::<Input>() else {
        return;
    };
    if let Some((e, key)) = typed
        && focus == Some(e)
    {
        input.push_key(key, platform);
    }
    let p = input.pointer;
    let secondary = p.button == PointerButton::Right
        || (platform == Platform::Mac && input.ctrl && p.button == PointerButton::Left);
    let by_key = input.keys.iter().any(|k| match k.logical {
        LogicalKey::Named(NamedKey::ContextMenu) => true,
        LogicalKey::Named(NamedKey::F(10)) => k.modifiers.shift,
        _ => false,
    });
    let hit = if p.pressed && secondary {
        let [x, y] = p.press_at.unwrap_or(p.position);
        hit_test(w, x, y)
    } else if by_key {
        focus
    } else {
        return;
    };
    let Some(e) = hit.and_then(|e| editable(w, e)) else {
        return;
    };
    let before = w.get::<Caret>(e).copied().filter(|_| field(w, e));
    w.resource_mut::<Kept>().unwrap().before = before;
    menus::attach(w, e, move |w| menu(w, e));
}

fn selected(w: &World, e: Entity) -> bool {
    if let Some(id) = attached_source(w, e) {
        let doc = w.resource::<SourceDocuments>().and_then(|d| d.get(id));
        return doc.is_some_and(|d| !d.copy_selections().is_empty());
    }
    if let Some(id) = rndr_markdown_ui::document_of(w, e) {
        let docs = w.resource::<rndr_markdown_ui::MarkdownDocuments>();
        let doc = docs.and_then(|d| d.get(id));
        return doc.is_some_and(|d| d.caret() != d.anchor());
    }
    w.get::<Caret>(e).is_some_and(|c| c.index != c.anchor)
}
fn menu(w: &mut World, e: Entity) -> Menu {
    if field(w, e) {
        // A click beside the selection would have dropped it.
        let before = w.resource_mut::<Kept>().unwrap().before.take();
        if let Some(caret) = before.filter(|c| c.index != c.anchor) {
            w.insert(e, caret);
        }
        if let Some(caret) = w.get::<Caret>(e).copied() {
            w.resource_mut::<Kept>().unwrap().open = Some((e, caret));
        }
    }
    let selected = selected(w, e);
    let writable = !access_details(w, e).readonly;
    let platform = platform_of(w);
    let mut menu = Menu::default();
    for (label, letter, enabled) in [
        ("Cut", 'x', selected && writable),
        ("Copy", 'c', selected),
        ("Paste", 'v', writable),
        ("Select all", 'a', true),
    ] {
        menu = menu
            .item(label, move |w| press(w, e, letter, false))
            .keys(Keystroke::character(letter).primary().display(platform))
            .enabled(enabled);
    }
    match w.get::<Extra>(e).cloned() {
        Some(Extra(more)) => more(w, menu.separator()),
        None => menu,
    }
}
/// Show a field's selection while its menu is up, and give it back after.
pub fn keep(w: &mut World) {
    let Some((e, caret)) = w.resource::<Kept>().and_then(|k| k.open) else {
        return;
    };
    if menus::is_open(w) {
        if caret.index != caret.anchor && !w.has::<TextSelection>(e) && w.is_alive(e) {
            let range = TextSelection {
                head: caret.index,
                anchor: caret.anchor,
            };
            w.insert(e, range);
        }
        return;
    }
    w.resource_mut::<Kept>().unwrap().open = None;
    if w.is_alive(e) {
        w.remove::<TextSelection>(e);
        request_focus(w, e);
        w.insert(e, caret);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menus::tests::{labels, middle, pick, right_click};
    use rndr_ui::UiId;
    use rndr_ui::editing::{EditorSurface, EditorSurfaceProps};

    fn app() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugin(rndr_ui::UiPlugin);
        app.add_plugin(rndr_markdown_ui::MarkdownPlugin);
        app.world_mut().insert_resource(Viewport::new(600., 500.));
        app.world_mut().insert_resource(SourceDocuments::default());
        install(&mut app);
        app.add_system(Schedule::Update, menus::tick);
        let root = app.world_mut().spawn((Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },));
        (app, root)
    }
    fn clip(app: &mut App, text: &str) {
        menus::copy(app.world_mut(), text.into());
    }
    fn copied(app: &App) -> String {
        app.world().resource::<Clipboard>().unwrap().text.clone()
    }
    fn choose(app: &mut App, e: Entity, label: &str) {
        let at = middle(app.world(), e);
        right_click(app, at);
        assert_eq!(
            labels(app.world())[..4],
            ["Cut", "Copy", "Paste", "Select all"]
        );
        pick(app, label);
        app.update();
    }

    #[test]
    fn fields_and_prompts_keep_their_selection_through_the_menu() {
        for prompt in [false, true] {
            let (mut app, root) = app();
            let w = app.world_mut();
            let e = w.spawn((
                Layout {
                    width: Size::Fill,
                    height: Size::Px(34.),
                    ..Layout::row()
                },
                Label::new("one two three"),
                Focusable,
            ));
            if prompt {
                w.insert(e, Prompt::new());
            } else {
                w.insert(e, TextField);
            }
            set_parent(w, e, root);
            request_focus(w, e);
            app.update();
            app.update();
            let two = Caret {
                index: 7,
                anchor: 4,
            };
            app.world_mut().insert(e, two);
            choose(&mut app, e, "Copy");
            assert_eq!(copied(&app), "two");
            choose(&mut app, e, "Cut");
            let text = |app: &App| app.world().get::<Label>(e).unwrap().text.clone();
            assert_eq!(text(&app), "one  three");
            clip(&mut app, "2");
            choose(&mut app, e, "Select all");
            choose(&mut app, e, "Paste");
            assert_eq!(text(&app), "2");
            assert!(!app.world().has::<TextSelection>(e));
        }
    }

    #[test]
    fn source_editors_use_it_and_read_only_ones_only_copy() {
        for readonly in [false, true] {
            let (mut app, root) = app();
            let w = app.world_mut();
            let doc = w
                .resource_mut::<SourceDocuments>()
                .unwrap()
                .open("alpha beta");
            let mut props = EditorSurfaceProps::new(doc, "Editor");
            props.readonly = readonly;
            let h = EditorSurface::mount(w, root, UiId(1), props).unwrap();
            for _ in 0..3 {
                app.update();
            }
            choose(&mut app, h.editor, "Select all");
            choose(&mut app, h.editor, "Copy");
            assert_eq!(copied(&app), "alpha beta");
            clip(&mut app, "new");
            choose(&mut app, h.editor, "Paste");
            let docs = app.world().resource::<SourceDocuments>().unwrap();
            let expected = if readonly { "alpha beta" } else { "new" };
            assert_eq!(docs.get(doc).unwrap().text(), expected);
        }
    }

    #[test]
    fn chat_composer_pastes_from_its_menu() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1200., 800.));
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Chat);
        for _ in 0..4 {
            app.update();
        }
        let w = app.world();
        let shown = |e: &Entity| w.get::<Rect>(*e).is_some_and(|r| r.w > 200. && r.h > 10.);
        let composer = w.entities_with::<Editor>().into_iter().find(shown).unwrap();
        clip(&mut app, "pasted");
        choose(&mut app, composer, "Paste");
        let w = app.world();
        let docs = w.resource::<SourceDocuments>().unwrap();
        let doc = docs.get(attached_source(w, composer).unwrap()).unwrap();
        assert_eq!(doc.text(), "pasted");
        assert_eq!(w.resource::<Focus>().unwrap().entity, Some(composer));
    }
}
