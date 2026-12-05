//! Right-click menus. A view marks what can be right-clicked with [`attach`]
//! and lists the items; opening, picking and closing happen here.
//!
//! A redraw that despawns marked rows must wait while [`is_open`], or it takes
//! the menu with it. Items run after the view's own tick, so they should name
//! what they act on by id, never by entity.
use rndr_core::*;
use rndr_ui::menu::{MenuAt, MenuEntry, MenuHandle, MenuItem, MenuPicked, open_menu};
use std::sync::Arc;

type Run = Box<dyn FnOnce(&mut World) + Send + Sync>;

#[derive(Default)]
pub struct Menu {
    entries: Vec<MenuEntry>,
    runs: Vec<Run>,
}
impl Menu {
    pub fn item(
        mut self,
        label: impl Into<String>,
        run: impl FnOnce(&mut World) + Send + Sync + 'static,
    ) -> Self {
        let id = self.runs.len() as u64;
        self.entries.push(MenuItem::new(id, label).into());
        self.runs.push(Box::new(run));
        self
    }
    fn last(mut self, change: impl FnOnce(&mut MenuItem)) -> Self {
        if let Some(MenuEntry::Item(item)) = self.entries.last_mut() {
            change(item);
        }
        self
    }
    /// Show a shortcut beside the last item.
    pub fn keys(self, keys: String) -> Self {
        self.last(|item| item.shortcut = Some(keys))
    }
    /// Grey out the last item unless `enabled`.
    pub fn enabled(self, enabled: bool) -> Self {
        self.last(|item| item.enabled = enabled)
    }
    /// Draw the last item as destructive.
    pub fn danger(self) -> Self {
        self.last(|item| item.danger = true)
    }
    /// Reserve a check mark beside the last item, drawn when `checked`.
    pub fn checked(self, checked: bool) -> Self {
        self.last(|item| item.checked = Some(checked))
    }
    /// A quiet heading over the items that follow.
    pub fn heading(mut self, label: impl Into<String>) -> Self {
        self.entries.push(MenuEntry::Group(label.into()));
        self
    }
    /// A row that opens `menu` beside itself. An empty one adds nothing.
    pub fn submenu(mut self, label: impl Into<String>, menu: Menu) -> Self {
        let first = self.runs.len() as u64;
        let mut entries = menu.entries;
        for entry in &mut entries {
            if let MenuEntry::Item(item) = entry {
                item.id += first;
            }
        }
        if !entries.is_empty() {
            self.entries.push(MenuEntry::submenu(label, entries));
            self.runs.extend(menu.runs);
        }
        self
    }
    /// A rule before whatever comes next, if anything does.
    pub fn separator(mut self) -> Self {
        if !matches!(self.entries.last(), None | Some(MenuEntry::Separator)) {
            self.entries.push(MenuEntry::Separator);
        }
        self
    }
}

#[derive(Clone)]
struct ContextMenu(Arc<dyn Fn(&mut World) -> Menu + Send + Sync>);
impl Component for ContextMenu {}

/// Right-clicking `e`, or anything in it, opens what `menu` lists at that
/// moment. An empty menu opens nothing.
pub fn attach(w: &mut World, e: Entity, menu: impl Fn(&mut World) -> Menu + Send + Sync + 'static) {
    w.insert(e, ContextTarget);
    w.insert(e, ContextMenu(Arc::new(menu)));
}

struct Open {
    handle: MenuHandle,
    runs: Vec<Run>,
    /// What it hangs from, then everything that holds that.
    anchors: Vec<Entity>,
    at: [f32; 2],
}
#[derive(Default)]
struct State(Option<Open>);

pub fn is_open(w: &World) -> bool {
    w.resource::<State>()
        .and_then(|s| s.0.as_ref())
        .is_some_and(|open| open.handle.is_open(w))
}
fn open(w: &mut World, anchors: Vec<Entity>, at: [f32; 2], menu: Menu) {
    open_placed(w, anchors, MenuAt::Point(at), at, menu);
}
fn open_placed(w: &mut World, anchors: Vec<Entity>, place: MenuAt, at: [f32; 2], mut menu: Menu) {
    if matches!(menu.entries.last(), Some(MenuEntry::Separator)) {
        menu.entries.pop();
    }
    // The row itself may have been redrawn since; what holds it has not. RNDR
    // closes whatever hangs from something read-only.
    let holds = |e: &Entity| w.is_alive(*e) && !access_details(w, *e).readonly;
    let Some(anchor) = anchors.iter().copied().find(holds) else {
        return;
    };
    if let Ok(handle) = open_menu(w, anchor, place, &menu.entries) {
        w.insert_resource(State(Some(Open {
            handle,
            runs: menu.runs,
            anchors,
            at,
        })));
    }
}
/// For a widget that reports right-clicks itself; others use [`attach`].
pub fn open_at(w: &mut World, anchor: Entity, at: [f32; 2], menu: Menu) {
    if menu.runs.is_empty() {
        return;
    }
    let mut anchors = vec![anchor];
    while let Some(parent) = w.get::<Parent>(*anchors.last().unwrap()) {
        anchors.push(parent.entity);
    }
    open(w, anchors, at, menu);
}
/// From a menu button: open under `anchor`, at least as wide as it.
pub fn open_below(w: &mut World, anchor: Entity, menu: Menu) {
    if menu.runs.is_empty() {
        return;
    }
    let at = w.get::<Rect>(anchor).map_or([0.; 2], |r| [r.x, r.y + r.h]);
    open_placed(w, vec![anchor], MenuAt::Below, at, menu);
}
/// From a picked item: ask once more, where the menu was.
pub fn confirm(
    w: &mut World,
    question: impl Into<String>,
    label: impl Into<String>,
    run: impl FnOnce(&mut World) + Send + Sync + 'static,
) {
    let Some((anchors, at)) = w
        .resource::<State>()
        .and_then(|s| s.0.as_ref())
        .map(|open| (open.anchors.clone(), open.at))
    else {
        return;
    };
    let mut menu = Menu::default();
    menu.entries.push(MenuEntry::Group(question.into()));
    let menu = menu.item("Cancel", |_| {}).item(label, run).danger();
    open(w, anchors, at, menu);
}
pub fn copy(w: &mut World, text: String) {
    if !w.has_resource::<Clipboard>() {
        w.insert_resource(Clipboard::default());
    }
    let clipboard = w.resource_mut::<Clipboard>().unwrap();
    clipboard.text = text;
    clipboard.dirty = true;
}

/// RNDR keeps every menu at its least width, cutting off longer rows.
fn fit(w: &mut World) {
    fn reach(w: &World, e: Entity) -> f32 {
        let own = match (w.has::<Label>(e), w.get::<Rect>(e)) {
            (true, Some(r)) => r.x + r.w,
            _ => 0.,
        };
        let inner = children_of(w, e).into_iter().map(|c| reach(w, c));
        inner.fold(own, f32::max)
    }
    const END: f32 = 14.;
    let Some(root) = w.resource::<State>().and_then(|s| s.0.as_ref()) else {
        return;
    };
    let root = root.handle.root;
    let Some(r) = w.get::<Rect>(root).copied() else {
        return;
    };
    let needed = (reach(w, root) + END - r.x).ceil();
    if needed > r.w
        && let Some(layout) = w.get_mut::<Layout>(root)
        && layout.min_width < needed
    {
        layout.min_width = needed;
        frame_wake(w).wake();
    }
}

pub fn tick(w: &mut World) {
    fit(w);
    crate::text_menu::keep(w);
    for event in events::<MenuPicked>(w).to_vec() {
        let run = w
            .resource_mut::<State>()
            .and_then(|s| s.0.as_mut())
            .filter(|open| open.handle.root == event.menu)
            .map(|open| std::mem::take(&mut open.runs))
            .and_then(|runs| runs.into_iter().nth(event.item as usize));
        if let Some(run) = run {
            run(w);
        }
    }
    for event in events::<SecondaryPress>(w).to_vec() {
        let Some(ContextMenu(list)) = w.get::<ContextMenu>(event.entity).cloned() else {
            continue;
        };
        let menu = list(w);
        open_at(w, event.entity, event.at, menu);
        crate::text_menu::keep(w);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Right-click `at`, through the app's own input.
    pub(crate) fn right_click(app: &mut App, at: [f32; 2]) {
        let contact = |app: &mut App, down: bool| {
            let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
            p.position = at;
            p.button = PointerButton::Right;
            (p.pressed, p.down, p.released) = (down, down, !down);
            p.press_at = down.then_some(at);
            app.update();
            let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
            (p.pressed, p.released, p.press_at) = (false, false, None);
        };
        contact(app, true);
        contact(app, false);
        app.update();
    }
    pub(crate) fn middle(w: &World, e: Entity) -> [f32; 2] {
        let r = w.get::<Rect>(e).unwrap();
        [r.x + r.w / 2., r.y + r.h / 2.]
    }
    /// Save a picture of the menu on what `find` picks.
    pub(crate) fn render(app: &mut App, name: &str, find: impl Fn(&World) -> Entity) {
        crate::ui::visual_tests::render_dark(app, name);
        let at = middle(app.world(), find(app.world()));
        right_click(app, at);
        std::thread::sleep(std::time::Duration::from_millis(400));
        crate::ui::visual_tests::render_dark(app, name);
    }
    /// What the open menu reads, or nothing.
    pub(crate) fn labels(w: &World) -> Vec<String> {
        if !is_open(w) {
            return Vec::new();
        }
        let open = w.resource::<State>().unwrap().0.as_ref().unwrap();
        (0..open.runs.len())
            .map(|id| {
                let row = open.handle.item(w, id as u64).unwrap();
                w.get::<Semantics>(row).unwrap().name.clone().unwrap()
            })
            .collect()
    }
    /// Every row's text ends inside the menu.
    pub(crate) fn fits(w: &World) -> bool {
        let root = w.resource::<State>().unwrap().0.as_ref().unwrap().handle;
        let edge = |e| w.get::<Rect>(e).map(|r| r.x + r.w).unwrap();
        (0..labels(w).len() as u64).all(|id| {
            let row = root.item(w, id).unwrap();
            let texts = children_of(w, row).into_iter();
            texts.map(edge).fold(0., f32::max) <= edge(row)
        })
    }
    pub(crate) fn pick(app: &mut App, label: &str) {
        let at = labels(app.world()).iter().position(|l| l == label);
        let item = at.unwrap_or_else(|| panic!("{label} in {:?}", labels(app.world()))) as u64;
        let handle = app
            .world()
            .resource::<State>()
            .unwrap()
            .0
            .as_ref()
            .unwrap()
            .handle;
        let row = handle.item(app.world(), item).unwrap();
        click(app, row);
    }
    /// Open the submenu `label` in the open menu.
    pub(crate) fn expand(app: &mut App, label: &str) {
        let open = app.world().resource::<State>().unwrap().0.as_ref().unwrap();
        let row = open.handle.submenu_row(app.world(), label).unwrap();
        click(app, row);
    }
    fn click(app: &mut App, row: Entity) {
        let at = middle(app.world(), row);
        for down in [true, false] {
            let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
            p.position = at;
            p.button = PointerButton::Left;
            (p.pressed, p.down, p.released) = (down, down, !down);
            p.press_at = down.then_some(at);
            app.update();
            let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
            (p.pressed, p.released, p.press_at) = (false, false, None);
        }
        app.update();
    }
}
