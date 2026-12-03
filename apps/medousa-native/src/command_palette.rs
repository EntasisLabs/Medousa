//! ⌘K, the command center: conversations, notes, bots, work, desktops and
//! actions behind one field, as in medousa-home. Tabs choose where to search
//! (Home or one desktop) and, on Home, which view an empty field shows; a
//! preview follows the active row. Some rows open a second page: a prompt for
//! one line of text, the vault's search, or the saved SSH servers. RNDR's palette owns the field, list,
//! keyboard and focus scope; `command_catalog` supplies and ranks the rows,
//! `command_preview` draws the card, and this module routes activations to
//! actions that already exist elsewhere in the shell.
use super::{
    activity_tree::Filter,
    command_catalog::{self as catalog, Entry, Lens, Prompt, Step, Target},
    command_memory as memory, command_preview as preview, workshop_activity as activity, *,
};
use rndr_ui::{
    collections::{ItemId, VirtualViewHandle},
    palette::{
        CommandPalette, PaletteActivated, PaletteHandle, PaletteMode, PalettePlacement,
        PaletteProps,
    },
};

const OPEN: &str = "palette.open";
/// Where to search, from anywhere in the query.
const PREVIOUS_SCOPE: &str = "palette.previous-scope";
const NEXT_SCOPE: &str = "palette.next-scope";
/// Pin or unpin the active row.
const PIN: &str = "palette.pin";
const NOTES: &str = "palette.notes";
/// Open a pinned slot.
const SLOTS: [&str; memory::SLOTS] = [
    "palette.slot-1",
    "palette.slot-2",
    "palette.slot-3",
    "palette.slot-4",
];
const SEARCH: &str = "Search conversations, notes, bots and actions";
const CONTEXT: &str = "Command palette";
const WIDTH: f32 = 860.;
/// Space kept clear beside the palette in a small window.
const MARGIN: f32 = 24.;
const LIST: f32 = 420.;
/// Height beside the list: the palette's top margin, field, tabs and a
/// little window below.
const SURROUND: f32 = 220.;
const ROW: f32 = 52.;
/// Tab ids: one per scope on show, then one per view.
const SCOPE: u64 = 0x504c_0100;
const LENS: u64 = 0x504c_0200;
/// Room the view tabs take in the header, and the most one scope takes.
const LENS_ROOM: f32 = 370.;
const SCOPE_ROOM: f32 = 130.;
const FILTER_ROOM: f32 = 90.;

/// What the tabs at the start of the header choose.
#[derive(Clone, Copy, PartialEq)]
enum Offer {
    Scope(Option<u64>),
    Filter(Filter),
}

/// What the rows on offer answer.
#[derive(Clone, PartialEq)]
struct Question {
    epoch: u64,
    scope: Option<u64>,
    lens: Lens,
    filter: Filter,
    step: Option<Step>,
}

struct Palette {
    handle: PaletteHandle,
    width: f32,
    list: f32,
    hint: &'static str,
    /// The desktop searched, or Home.
    scope: Option<u64>,
    lens: Lens,
    /// The second page on show, and the text to return to.
    step: Option<Step>,
    typed: String,
    /// The rows on offer, in order.
    rows: Vec<Entry>,
    answered: Option<Question>,
    /// The rows may have changed since, or are still arriving.
    stale: bool,
    previewing: Option<ItemId>,
    scopes: Entity,
    lenses: Entity,
    /// The choices on show, in tab order.
    offered: Vec<Offer>,
    /// Whether one of Home's views is on show.
    views: bool,
    /// The activity the rows were made from.
    activity: u64,
}

/// What the field says while it is empty.
fn hint(p: &Palette) -> &'static str {
    match &p.step {
        Some(step) => step.placeholder(),
        None if p.scope.is_none() && p.lens == Lens::Activity => "Search activity",
        None => SEARCH,
    }
}

fn props([width, list]: [f32; 2], hint: &str) -> PaletteProps {
    let mut props = PaletteProps::new("Command center");
    props.placeholder = hint.into();
    props.empty = "Nothing matches".into();
    props.width = width;
    props.list_height = list;
    props.subtitle_row_height = Some(ROW);
    props.detail_width = Some(preview::WIDTH);
    props.placement = PalettePlacement::Centered;
    props
}

fn modes() -> [PaletteMode; 2] {
    [
        PaletteMode::new(catalog::ACTIONS, "Actions", "Run an action"),
        PaletteMode::new(catalog::CREATE, "Create", "Create something"),
    ]
}

/// Mount the closed palette and bind its shortcuts.
pub(super) fn mount(world: &mut World, window: Entity) {
    // An invisible, unfocusable-by-Tab point the popup belongs to. It is not
    // in the band, which shrinks: RNDR closes a popup whose anchor is
    // clipped away.
    let anchor = world.spawn((
        Layout {
            width: Size::Px(1.),
            height: Size::Px(1.),
            ..Layout::column()
        },
        Absolute {
            left: Some(0.),
            top: Some(chrome::HEIGHT - 1.),
            ..Default::default()
        },
        Focusable,
        TabStop(false),
    ));
    set_parent(world, anchor, window);
    let handle = CommandPalette::mount(world, anchor, UiId(0x504c), props([WIDTH, LIST], SEARCH))
        .expect("palette");
    handle.set_async(world, true).expect("palette");
    handle.set_modes(world, &modes()).expect("palette modes");
    handle.set_keys(world, Some(keys)).expect("palette keys");
    world.insert(handle.root, Context::new(CONTEXT));
    let [scopes, lenses] = [Size::Fill, Size::Hug].map(|width| {
        let tabs = world.spawn((
            Layout {
                width,
                gap: 4.,
                ..Layout::row()
            },
            Align {
                items: Items::Center,
                ..Default::default()
            },
        ));
        set_parent(world, tabs, handle.header);
        tabs
    });
    // The field reads as an inset, like the composer.
    world.insert(
        handle.field,
        UiStyle {
            background: Some(visual::raised().into()),
            corner: Some(Corner::Control),
            ..Default::default()
        },
    );
    world.insert_resource(Palette {
        handle,
        width: WIDTH,
        list: LIST,
        hint: SEARCH,
        scope: None,
        lens: Lens::Overview,
        step: None,
        typed: String::new(),
        rows: vec![],
        answered: None,
        stale: false,
        previewing: None,
        scopes,
        lenses,
        offered: vec![],
        views: true,
        activity: 0,
    });
    let keymap = world.resource_mut::<Keymap>().unwrap();
    keymap.bind(KeyBinding::new(OPEN, [Keystroke::character('k').primary()]));
    for (action, key) in [
        (PREVIOUS_SCOPE, NamedKey::ArrowLeft),
        (NEXT_SCOPE, NamedKey::ArrowRight),
    ] {
        keymap.bind(KeyBinding::new(action, [Keystroke::named(key).ctrl()]).context(CONTEXT));
    }
    for (action, letter) in [(PIN, 'p'), (NOTES, 'o')] {
        let key = Keystroke::character(letter).primary();
        keymap.bind(KeyBinding::new(action, [key]).context(CONTEXT));
    }
    for (slot, action) in SLOTS.into_iter().enumerate() {
        keymap.bind(KeyBinding::new(action, [catalog::pin_key(slot)]).context(CONTEXT));
    }
}

/// On a second page Escape, or Backspace with nothing typed, goes back.
/// Otherwise Tab moves between Home's views. While there is no text for them to
/// move through, the arrows move between scopes, or open and close activity.
fn keys(world: &mut World, _palette: Entity, key: &KeyEvent) -> bool {
    if key.released {
        return false;
    }
    let empty = world
        .resource::<Palette>()
        .and_then(|p| p.handle.query(world))
        .is_some_and(|q| q.text.is_empty());
    if world
        .resource::<Palette>()
        .is_some_and(|p| p.step.is_some())
    {
        return match key.logical {
            LogicalKey::Named(NamedKey::Escape) => {
                leave(world);
                true
            }
            LogicalKey::Named(NamedKey::Backspace) if empty && !key.repeat => {
                leave(world);
                true
            }
            LogicalKey::Named(NamedKey::Tab) => true,
            _ => false,
        };
    }
    let activity = on_activity(world);
    match key.logical {
        LogicalKey::Named(NamedKey::ArrowLeft) if empty && activity => {
            fold(world, false);
            true
        }
        LogicalKey::Named(NamedKey::ArrowRight) if empty && activity => {
            fold(world, true);
            true
        }
        LogicalKey::Named(NamedKey::Tab) => {
            if empty || activity {
                step_lens(world, key.modifiers.shift);
            }
            true
        }
        LogicalKey::Named(NamedKey::ArrowLeft) if empty => {
            step_scope(world, true);
            true
        }
        LogicalKey::Named(NamedKey::ArrowRight) if empty => {
            step_scope(world, false);
            true
        }
        _ => false,
    }
}

fn step(at: usize, len: usize, back: bool) -> usize {
    (if back { at + len - 1 } else { at + 1 }) % len
}

fn step_lens(world: &mut World, back: bool) {
    let p = world.resource_mut::<Palette>().unwrap();
    if p.scope.is_none() {
        let at = Lens::ALL.iter().position(|l| l.0 == p.lens).unwrap_or(0);
        p.lens = Lens::ALL[step(at, Lens::ALL.len(), back)].0;
    }
}

/// Home, then every desktop.
fn scopes(world: &World) -> Vec<(Option<u64>, String)> {
    let mut out = vec![(None, "Home".to_owned())];
    if let Some(m) = crate::multiplexer::desktops(world) {
        out.extend(m.desktops.iter().map(|d| (Some(d.id), d.name.clone())));
    }
    out
}

/// Whether the activity page is on show.
fn on_activity(world: &World) -> bool {
    world.resource::<Palette>().is_some_and(|p| {
        p.step.is_none()
            && p.scope.is_none()
            && p.lens == Lens::Activity
            && p.handle.query(world).is_some_and(|q| q.mode.is_none())
    })
}

/// Open the active row; or close it, or go to the row it sits under.
fn fold(world: &mut World, open: bool) {
    let handle = world.resource::<Palette>().unwrap().handle;
    let Some(row) = active(world, handle) else {
        return;
    };
    let Target::Event(id) = &row.target else {
        return;
    };
    let state = activity::get(world);
    let parent = state.find(id).is_some_and(|n| !n.children.is_empty());
    if parent && state.is_expanded(id) != open {
        activity::expand(world, id, Some(open));
    } else if !open {
        let rows = &world.resource::<Palette>().unwrap().rows;
        let at = rows
            .iter()
            .position(|e| e.target == row.target)
            .unwrap_or(0);
        let above = rows[..at].iter().rposition(|e| e.indent < row.indent);
        let up = KeyEvent::named(NamedKey::ArrowUp, Modifiers::default());
        for _ in above.unwrap_or(at)..at {
            VirtualViewHandle { root: handle.list }.forward_key(world, &up);
        }
    }
}

fn step_scope(world: &mut World, back: bool) {
    if on_activity(world) {
        let at = activity::get(world).filter;
        let at = Filter::ALL.iter().position(|f| f.0 == at).unwrap_or(0);
        return activity::filter(world, Filter::ALL[step(at, Filter::ALL.len(), back)].0);
    }
    let all = scopes(world);
    let p = world.resource_mut::<Palette>().unwrap();
    let at = all.iter().position(|s| s.0 == p.scope).unwrap_or(0);
    p.scope = all[step(at, all.len(), back)].0;
}

/// Turn to a second page with an empty field.
pub(super) fn enter(world: &mut World, step: Step) {
    let p = world.resource_mut::<Palette>().unwrap();
    let handle = p.handle;
    let typed = handle.query(world).map(|q| q.text).unwrap_or_default();
    match step {
        Step::Notes => {
            crate::notes::forget_found(world);
            // The list is only fetched once Notes has been wanted.
            crate::notes::activate(world);
        }
        Step::Servers => crate::terminal::load_servers(world),
        Step::Prompt(_) | Step::Tidy => {}
    }
    let p = world.resource_mut::<Palette>().unwrap();
    if p.step.is_none() {
        p.typed = typed;
    }
    p.step = Some(step);
    place(world);
    let _ = handle.set_modes(world, &[]);
    let _ = handle.set_query(world, "");
}

/// Back to the results, as they were.
fn leave(world: &mut World) {
    let p = world.resource_mut::<Palette>().unwrap();
    let handle = p.handle;
    if p.step.take().is_none() {
        return;
    }
    let typed = std::mem::take(&mut p.typed);
    place(world);
    let _ = handle.set_modes(world, &modes());
    let _ = handle.set_query(world, &typed);
}

/// Apply the palette's size and the page's placeholder, which the field shows
/// from its next text.
fn place(world: &mut World) {
    let p = world.resource_mut::<Palette>().unwrap();
    p.answered = None;
    p.hint = hint(p);
    let (anchor, props) = (p.handle.anchor, props([p.width, p.list], p.hint));
    let _ = CommandPalette::mount(world, anchor, UiId(0x504c), props);
}

/// Each frame: open on ⌘K, follow the query, tabs and active row, and run
/// whatever was activated.
pub(super) fn update(world: &mut World) {
    let Some(handle) = world.resource::<Palette>().map(|p| p.handle) else {
        return;
    };
    let fired = world
        .resource::<KeymapFired>()
        .map(|k| k.actions.clone())
        .unwrap_or_default();
    if fired.iter().any(|a| a == OPEN) {
        if handle.is_open(world) {
            handle.close(world);
        } else {
            open(world);
        }
    }
    if handle.is_open(world) {
        for action in &fired {
            match action.as_str() {
                PREVIOUS_SCOPE => step_scope(world, true),
                NEXT_SCOPE => step_scope(world, false),
                NOTES => enter(world, Step::Notes),
                PIN => {
                    let row = active(world, handle);
                    if let Some(e) = row.filter(|e| e.enabled) {
                        memory::toggle(world, &e.target, &e.title);
                        world.resource_mut::<Palette>().unwrap().stale = true;
                    }
                }
                slot => {
                    let slot = SLOTS.iter().position(|s| *s == slot);
                    let pin = slot.and_then(|s| memory::pins(world)[s].clone());
                    if let Some(target) = pin.and_then(|p| p.target()) {
                        choose(world, handle, target);
                        return;
                    }
                }
            }
        }
        fit(world);
        refresh(world);
        answer(world, handle);
        follow(world, handle);
    }
    for event in rndr_core::events::<PaletteActivated>(world).to_vec() {
        if event.palette == handle.root {
            let target = world
                .resource::<Palette>()
                .and_then(|p| p.rows.iter().find(|e| e.id() == event.id.0))
                .map(|e| e.target.clone());
            if let Some(target) = target {
                choose(world, handle, target);
            }
        }
    }
}

/// Keep the activity page current while it is on show.
fn refresh(world: &mut World) {
    let online = world
        .resource::<Model>()
        .is_some_and(|m| m.commands.is_some());
    let asking = world.resource::<Palette>().unwrap().step == Some(Step::Tidy);
    if !on_activity(world) && !asking {
        return;
    }
    if online {
        activity::tick(world);
    }
    let version = activity::get(world).version;
    let p = world.resource_mut::<Palette>().unwrap();
    if p.activity != version {
        p.activity = version;
        p.stale = true;
        p.previewing = None;
    }
}

fn active(world: &World, handle: PaletteHandle) -> Option<Entry> {
    let id = handle.active(world)?;
    let rows = &world.resource::<Palette>()?.rows;
    rows.iter().find(|e| e.id() == id.0).cloned()
}

/// Turn to the page a row leads to, or close and do what it says.
fn choose(world: &mut World, handle: PaletteHandle, target: Target) {
    match target {
        Target::Ask(prompt) => return enter(world, Step::Prompt(prompt)),
        Target::SearchNotes => return enter(world, Step::Notes),
        Target::Servers => return enter(world, Step::Servers),
        Target::LoadServers => {
            crate::terminal::load_servers(world);
            world.resource_mut::<Palette>().unwrap().stale = true;
            return;
        }
        Target::PinCurrent => {
            if let Some((target, title)) = catalog::showing(world) {
                memory::toggle(world, &target, &title);
            }
            world.resource_mut::<Palette>().unwrap().stale = true;
            return;
        }
        Target::ClearPins => {
            memory::clear(world);
            world.resource_mut::<Palette>().unwrap().stale = true;
            return;
        }
        Target::Activity => {
            let p = world.resource_mut::<Palette>().unwrap();
            (p.scope, p.lens) = (None, Lens::Activity);
            let _ = handle.set_query(world, "");
            return;
        }
        Target::Event(id) => {
            let Some(node) = activity::get(world).find(&id).cloned() else {
                return;
            };
            if let Some(open) = node.open.clone().filter(|_| catalog::leads(world, &node)) {
                handle.close(world);
                activity::open(world, open);
            } else if !node.children.is_empty() {
                activity::expand(world, &id, None);
            }
            return;
        }
        Target::LoadActivity => return activity::refresh(world),
        Target::Tidy(tidy) => {
            let query = handle.query(world).map(|q| q.text).unwrap_or_default();
            let tasks = activity::get(world).tasks(&query, tidy);
            activity::ask(world, tidy, tasks);
            return enter(world, Step::Tidy);
        }
        Target::Submit => {
            let step = world.resource::<Palette>().and_then(|p| p.step.clone());
            if step == Some(Step::Tidy) {
                activity::confirm(world);
                return leave(world);
            }
            let typed = handle.query(world).map(|q| q.text).unwrap_or_default();
            if let Some(Step::Prompt(prompt)) = step
                && let Some(value) = prompt.value(world, &typed)
            {
                handle.close(world);
                submit(world, prompt, value);
            }
            return;
        }
        _ => {}
    }
    memory::used(world, &target);
    handle.close(world);
    run(world, target);
}

fn submit(world: &mut World, prompt: Prompt, value: String) {
    use crate::multiplexer::Ask;
    match prompt {
        Prompt::Note => crate::notes::create_titled(world, &value),
        Prompt::Desktop => crate::multiplexer::ask(world, Ask::NewDesktop(value)),
        Prompt::RenameDesktop(id) => crate::multiplexer::ask(world, Ask::Rename(id, value)),
        Prompt::RenameChat(session) => {
            let title = value;
            dispatch(world, Command::Rename { session, title });
        }
        Prompt::Web => crate::browser::open(world, &value),
    }
}

pub(super) fn is_open(world: &World) -> bool {
    world
        .resource::<Palette>()
        .is_some_and(|p| p.handle.is_open(world))
}

/// Show the palette on Home with an empty field.
pub(super) fn open(world: &mut World) {
    show(world, Lens::Overview);
}
/// Show what the workshop is doing.
pub(super) fn open_activity(world: &mut World) {
    show(world, Lens::Activity);
}

fn show(world: &mut World, lens: Lens) {
    leave(world);
    crate::terminal::load_servers(world);
    let state = world.resource_mut::<Palette>().unwrap();
    state.scope = None;
    state.lens = lens;
    state.answered = None;
    let handle = state.handle;
    let _ = handle.set_query(world, "");
    if handle.open(world) {
        fit(world);
        refresh(world);
        answer(world, handle);
        follow(world, handle);
    }
}

/// Keep inside a small window, and the field's hint to the page on show.
fn fit(world: &mut World) {
    let Some([w, h]) = world
        .resource::<Viewport>()
        .map(|v| [v.content_width(), v.content_height()])
    else {
        return;
    };
    let size = [
        (w - MARGIN * 2.).clamp(preview::WIDTH * 2., WIDTH),
        (h - SURROUND).clamp(ROW * 4., LIST),
    ];
    let state = world.resource_mut::<Palette>().unwrap();
    if [state.width, state.list] != size || state.hint != hint(state) {
        [state.width, state.list] = size;
        place(world);
        let p = world.resource::<Palette>().unwrap();
        let (field, hint) = (p.handle.field, p.hint);
        if let Some(placeholder) = world.get_mut::<Placeholder>(field) {
            placeholder.text = hint.into();
        }
    }
}

/// Host routes native button intents here before surface actions.
pub(super) fn action(world: &mut World, intent: &HostIntent) -> bool {
    let HostIntent::Command(id) = *intent else {
        return false;
    };
    let Some(p) = world.resource_mut::<Palette>() else {
        return false;
    };
    let offered = id.checked_sub(SCOPE).map(|i| i as usize);
    if let Some((lens, _)) = id.checked_sub(LENS).and_then(|i| Lens::ALL.get(i as usize)) {
        p.lens = *lens;
    } else if p.step.is_some() && (SCOPE..LENS).contains(&id) {
        // The page's own name, beside the way back.
        if id == SCOPE {
            leave(world);
        }
    } else {
        match offered.and_then(|i| p.offered.get(i).copied()) {
            Some(Offer::Scope(scope)) => p.scope = scope,
            Some(Offer::Filter(filter)) => activity::filter(world, filter),
            None => return false,
        }
    }
    // A click focused the tab; typing belongs to the field.
    let field = world.resource::<Palette>().unwrap().handle.field;
    request_focus(world, field);
    true
}

/// Offer the rows for the current query, scope and view.
fn answer(world: &mut World, handle: PaletteHandle) {
    let Some(query) = handle.query(world) else {
        return;
    };
    let known = scopes(world);
    let filter = activity::get(world).filter;
    let p = world.resource_mut::<Palette>().unwrap();
    if !known.iter().any(|s| s.0 == p.scope) {
        p.scope = None;
    }
    let question = Question {
        epoch: query.epoch,
        scope: p.scope,
        lens: p.lens,
        filter,
        step: p.step.clone(),
    };
    let new = p.answered.as_ref() != Some(&question);
    if !new && !p.stale {
        return;
    }
    let (scope, lens, step) = (p.scope, p.lens, p.step.clone());
    let (rows, waiting) = match &step {
        Some(step) => catalog::step_rows(world, step, &query.text),
        None => {
            let rows = catalog::rows(world, scope, lens, query.mode, &query.filter);
            (rows, false)
        }
    };
    let entries: Vec<_> = rows.iter().map(|(_, e)| e.clone()).collect();
    let p = world.resource_mut::<Palette>().unwrap();
    let was = std::mem::replace(&mut p.rows, entries);
    p.stale = waiting;
    if !new && was == p.rows {
        return;
    }
    p.answered = Some(question);
    p.previewing = None;
    let empty = query.text.is_empty() || (lens == Lens::Activity && query.mode.is_none());
    p.views = step.is_none() && scope.is_none() && empty;
    let platform = world
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let commands: Vec<_> = rows.iter().map(|(g, e)| e.command(g, platform)).collect();
    let _ = handle.resolve(world, query.epoch, &commands);
    if new || handle.active(world).is_none() {
        handle.activate_first(world);
    }
    header(world, &known);
}

/// Where to search, then Home's views while nothing is typed.
fn header(world: &mut World, known: &[(Option<u64>, String)]) {
    let p = world.resource::<Palette>().unwrap();
    let (scope, lens, views, width) = (p.scope, p.lens, p.views, p.width);
    let (scopes, lenses) = (p.scopes, p.lenses);
    if let Some(title) = p.step.as_ref().map(Step::title) {
        tabs(world, scopes, SCOPE, &[("Back", false), (title, true)]);
        world.insert(lenses, Hidden);
        return;
    }
    let (all, at, room) = if on_activity(world) {
        let filter = activity::get(world).filter;
        let all = Filter::ALL
            .map(|(f, name)| (Offer::Filter(f), name))
            .to_vec();
        (all, Offer::Filter(filter), FILTER_ROOM)
    } else {
        let all = known.iter().map(|s| (Offer::Scope(s.0), s.1.as_str()));
        (all.collect(), Offer::Scope(scope), SCOPE_ROOM)
    };
    // As many as fit, always including the current one; the arrows reach the
    // rest.
    let room = (((width - LENS_ROOM) / room) as usize).clamp(2, 12);
    let index = all.iter().position(|o| o.0 == at).unwrap_or(0);
    let first = (index + 1).saturating_sub(room);
    let shown: Vec<_> = all.into_iter().skip(first).take(room).collect();
    let names: Vec<_> = shown.iter().map(|o| (o.1, o.0 == at)).collect();
    tabs(world, scopes, SCOPE, &names);
    let names = Lens::ALL.map(|(l, name)| (name, l == lens));
    tabs(world, lenses, LENS, &names);
    if views {
        world.remove::<Hidden>(lenses);
    } else {
        world.insert(lenses, Hidden);
    }
    world.resource_mut::<Palette>().unwrap().offered = shown.iter().map(|o| o.0).collect();
}

/// Quiet tabs, reused in place; spare ones from a longer row hide.
fn tabs(world: &mut World, parent: Entity, first: u64, names: &[(&str, bool)]) {
    for (i, (name, selected)) in names.iter().enumerate() {
        let id = first + i as u64;
        let h = controls::NavigationRow::mount(
            world,
            parent,
            UiId(id),
            ButtonProps::new(*name, HostIntent::Command(id)),
            NavigationMeta {
                selected: *selected,
                ..Default::default()
            },
        )
        .expect("command center tab");
        let layout = world.get_mut::<Layout>(h.root).unwrap();
        layout.height = Size::Px(28.);
        layout.padding = 0.;
        world.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
        world.insert(
            h.root,
            visual::FitLabel {
                label: h.label,
                extra: 0.,
                min: 40.,
                max: SCOPE_ROOM - 4.,
            },
        );
        world.remove::<Hidden>(h.root);
    }
    for spare in children_of(world, parent).into_iter().skip(names.len()) {
        world.insert(spare, Hidden);
    }
}

/// The preview card follows the active row.
fn follow(world: &mut World, handle: PaletteHandle) {
    let active = handle.active(world);
    let p = world.resource_mut::<Palette>().unwrap();
    if active.is_some() && p.previewing == active {
        return;
    }
    p.previewing = active;
    let entry = active.and_then(|id| p.rows.iter().find(|e| e.id() == id.0).cloned());
    // With text in the field, the arrows and Tab mean something else.
    let empty = handle.query(world).is_some_and(|q| q.text.is_empty());
    let p = world.resource::<Palette>().unwrap();
    let (views, step) = (p.views && empty, p.step.is_some());
    let event = match entry.as_ref().map(|e| &e.target) {
        Some(Target::Event(id)) => activity::get(world).find(id),
        _ => None,
    };
    let source = event.and_then(|n| n.output.clone());
    activity::want(world, source);
    preview::show(world, handle.detail, entry.as_ref(), views, step);
}

fn run(world: &mut World, target: Target) {
    use crate::{multiplexer::Ask, surfaces::SurfaceId};
    let chat = |world: &mut World| crate::surfaces::select(world, SurfaceId::Chat);
    match target {
        Target::Go(surface) => crate::surfaces::select(world, surface),
        Target::NewChat => {
            chat(world);
            super::action(world, NEW);
        }
        Target::SearchChats => {
            chat(world);
            super::action(world, TOGGLE_SEARCH);
        }
        Target::ToggleSidebar => {
            chat(world);
            super::action(world, SIDEBAR);
        }
        Target::ReloadChat => {
            chat(world);
            super::action(world, RELOAD);
        }
        Target::Connection => crate::settings::show_connection(world),
        Target::Chat(session) | Target::Work(_, Some(session)) => {
            chat(world);
            conversations::open(world, Some(session));
        }
        Target::Work(_, None) => {}
        Target::Note(path) => crate::notes::open_path(world, path, None),
        Target::Bot(id) => crate::bots::open_chat(world, id),
        Target::NewShell => crate::multiplexer::ask(world, Ask::NewShell),
        Target::Server(server) => crate::multiplexer::ask(world, Ask::Server(server)),
        Target::Desktop(id) => crate::multiplexer::ask(world, Ask::Desktop(id)),
        Target::Tab { desktop, tab } => {
            crate::multiplexer::ask(world, Ask::Tab { desktop, tab });
        }
        // `choose` handles the rows that keep the palette open.
        Target::Ask(_)
        | Target::Submit
        | Target::SearchNotes
        | Target::Servers
        | Target::LoadServers
        | Target::PinCurrent
        | Target::ClearPins
        | Target::Activity
        | Target::Event(_)
        | Target::LoadActivity
        | Target::Tidy(_) => {}
    }
}

#[cfg(test)]
pub(super) fn handle(world: &World) -> PaletteHandle {
    world.resource::<Palette>().unwrap().handle
}

/// Search the `index`th desktop, as clicking its tab does.
#[cfg(test)]
pub(super) fn search_desktop(world: &mut World, index: usize) {
    let id = crate::multiplexer::desktops(world).unwrap().desktops[index].id;
    world.resource_mut::<Palette>().unwrap().scope = Some(id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{surfaces::SurfaceId, ui::activity_tree::Tidy};

    fn app() -> App {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1200., 850.));
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        std::mem::forget(rx);
        let m = app.world_mut().resource_mut::<Model>().unwrap();
        m.commands = Some(tx);
        m.sessions = vec![
            ("alpha".into(), "Ship the palette".into()),
            ("beta".into(), "  ".into()),
        ];
        for _ in 0..3 {
            app.update();
        }
        app
    }
    fn press(app: &mut App) {
        app.world_mut().insert_resource(KeymapFired {
            actions: vec![OPEN.into()],
        });
        update(app.world_mut());
        app.world_mut().insert_resource(KeymapFired::default());
    }
    fn send(app: &mut App, key: KeyEvent) {
        app.world_mut().resource_mut::<Input>().unwrap().keys = vec![key];
        app.update();
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .keys
            .clear();
    }
    fn key(app: &mut App, key: NamedKey) {
        send(app, KeyEvent::named(key, Modifiers::default()));
    }
    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            send(app, KeyEvent::character(c, Modifiers::default()));
        }
    }
    fn titles(app: &App) -> Vec<&str> {
        let rows = &app.world().resource::<Palette>().unwrap().rows;
        rows.iter().map(|e| e.title.as_str()).collect()
    }
    fn active(app: &App) -> String {
        let id = handle(app.world()).active(app.world()).unwrap();
        let rows = &app.world().resource::<Palette>().unwrap().rows;
        rows.iter().find(|e| e.id() == id.0).unwrap().title.clone()
    }

    #[test]
    fn command_k_toggles_an_overview_of_where_to_go_next() {
        let mut app = app();
        let palette = handle(app.world());
        assert!(!palette.is_open(app.world()));
        press(&mut app);
        assert!(palette.is_open(app.world()));
        let titles = titles(&app);
        for expected in ["New chat", "Ship the palette", "Untitled chat", "Notes"] {
            assert!(titles.contains(&expected), "{expected} in {titles:?}");
        }
        // The surface you're on isn't offered, nor activity without work.
        assert!(!titles.contains(&"Chat"));
        assert!(!titles.contains(&"Workshop activity"));
        press(&mut app);
        assert!(!palette.is_open(app.world()));
    }

    #[test]
    fn tab_changes_the_view_and_typing_searches_everything() {
        let mut app = app();
        press(&mut app);
        app.update();
        key(&mut app, NamedKey::Tab);
        key(&mut app, NamedKey::Tab);
        assert_eq!(
            titles(&app),
            ["New chat", "New shell", "New note", "New desktop"]
        );
        // From Create, a conversation is still one search away.
        type_text(&mut app, "palette");
        assert!(!handle(app.world()).is_loading(app.world()));
        assert_eq!(titles(&app)[0], "Ship the palette");
        assert_eq!(active(&app), "Ship the palette");
        // Reopening starts over.
        press(&mut app);
        press(&mut app);
        assert!(titles(&app).contains(&"Settings"));
    }

    #[test]
    fn prefixes_narrow_to_actions_and_creation() {
        let mut app = app();
        press(&mut app);
        app.update();
        type_text(&mut app, ">reload");
        assert_eq!(titles(&app), ["Reload conversation"]);
        let field = handle(app.world());
        field.set_query(app.world_mut(), "+").unwrap();
        app.update();
        assert_eq!(
            titles(&app),
            ["New chat", "New shell", "New note", "New desktop"]
        );
    }

    #[test]
    fn arrows_choose_a_desktop_to_search() {
        let mut app = app();
        press(&mut app);
        app.update();
        key(&mut app, NamedKey::ArrowRight);
        let first = crate::multiplexer::desktops(app.world()).unwrap().desktops[0].clone();
        assert_eq!(titles(&app), [first.name.as_str()]);
        let mut back = Modifiers::default();
        back.ctrl = true;
        send(&mut app, KeyEvent::named(NamedKey::ArrowLeft, back));
        assert!(titles(&app).contains(&"New chat"));
    }

    #[test]
    fn clicking_a_tab_keeps_typing_in_the_field() {
        let mut app = app();
        press(&mut app);
        app.update();
        assert!(action(app.world_mut(), &HostIntent::Command(LENS + 2)));
        app.update();
        assert_eq!(
            titles(&app),
            ["New chat", "New shell", "New note", "New desktop"]
        );
        let focus = app.world().resource::<Focus>().unwrap().entity;
        assert_eq!(focus, Some(handle(app.world()).field));
        assert!(action(app.world_mut(), &HostIntent::Command(SCOPE + 1)));
        app.update();
        assert_eq!(active(&app), "Desktop 1");
        assert!(!action(app.world_mut(), &HostIntent::Command(SCOPE + 90)));
    }

    #[test]
    fn a_loaded_conversation_previews_its_latest_messages() {
        let mut app = app();
        let w = app.world_mut();
        let entry = |id: &str, seq: u64, role: &str, content: &str| serde_json::json!({"entry_id":id,"entry_seq":seq,"role":role,"content":content});
        let entries = vec![
            entry("u", 1, "user", "Is it ready?"),
            entry("a", 2, "assistant", "**Almost** there"),
        ];
        let m = w.resource_mut::<Model>().unwrap();
        m.chat
            .hydrate("alpha".into(), "a".into(), entries, None)
            .unwrap();
        // On screen it isn't offered; from Notes it is.
        crate::surfaces::select(w, SurfaceId::Notes);
        press(&mut app);
        let palette = handle(app.world());
        palette.set_query(app.world_mut(), "ship").unwrap();
        app.update();
        let mut pending = vec![palette.detail];
        let mut shown = vec![];
        while let Some(e) = pending.pop() {
            shown.extend(app.world().get::<Label>(e).map(|l| l.text.clone()));
            pending.extend(children_of(app.world(), e));
        }
        for expected in ["You", "Is it ready?", "Medousa", "Almost there"] {
            assert!(
                shown.iter().any(|t| t == expected),
                "{expected} in {shown:?}"
            );
        }
    }

    #[test]
    fn activations_route_to_the_shell_actions_they_name() {
        let mut app = app();
        press(&mut app);
        app.update();
        type_text(&mut app, "notes");
        assert_eq!(active(&app), "Notes");
        key(&mut app, NamedKey::Enter);
        assert!(!handle(app.world()).is_open(app.world()));
        assert_eq!(crate::surfaces::active(app.world()), SurfaceId::Notes);
        // Opening a conversation returns to Chat first.
        run(app.world_mut(), Target::Chat("alpha".into()));
        assert_eq!(crate::surfaces::active(app.world()), SurfaceId::Chat);
        assert_eq!(
            app.world()
                .resource::<Model>()
                .unwrap()
                .requested_session
                .as_deref(),
            Some("alpha")
        );
    }

    fn fire(app: &mut App, action: &str) {
        app.world_mut().insert_resource(KeymapFired {
            actions: vec![action.into()],
        });
        update(app.world_mut());
        app.world_mut().insert_resource(KeymapFired::default());
        app.update();
    }
    fn search(app: &mut App, text: &str) {
        let palette = handle(app.world());
        palette.set_query(app.world_mut(), text).unwrap();
        app.update();
    }
    fn desktop_names(app: &App) -> Vec<String> {
        let m = crate::multiplexer::desktops(app.world()).unwrap();
        m.desktops.iter().map(|d| d.name.clone()).collect()
    }

    #[test]
    fn a_prompt_asks_for_a_name_then_runs() {
        let mut app = app();
        press(&mut app);
        app.update();
        type_text(&mut app, "new desk");
        assert_eq!(active(&app), "New desktop");
        key(&mut app, NamedKey::Enter);
        app.update();
        let palette = handle(app.world());
        assert!(palette.is_open(app.world()));
        assert_eq!(palette.query(app.world()).unwrap().text, "");
        let hint = app.world().get::<Placeholder>(palette.field).unwrap();
        assert_eq!(hint.text, "Desktop name");
        assert_eq!(titles(&app), ["Create “Desktop 2”"]);
        // Escape returns to the search it came from.
        key(&mut app, NamedKey::Escape);
        app.update();
        assert!(palette.is_open(app.world()));
        assert_eq!(palette.query(app.world()).unwrap().text, "new desk");
        assert_eq!(active(&app), "New desktop");
        key(&mut app, NamedKey::Enter);
        app.update();
        // A name may start with a character that is a prefix elsewhere.
        type_text(&mut app, "+Review");
        assert_eq!(titles(&app), ["Create “+Review”"]);
        key(&mut app, NamedKey::Enter);
        assert!(!palette.is_open(app.world()));
        assert_eq!(desktop_names(&app), ["Desktop 1", "+Review"]);
        // Reopening is back on Home.
        press(&mut app);
        assert!(titles(&app).contains(&"New chat"));
    }

    #[test]
    fn prompts_refuse_text_they_cannot_use() {
        let mut app = app();
        press(&mut app);
        app.update();
        let palette = handle(app.world());
        choose(app.world_mut(), palette, Target::Ask(Prompt::Note));
        app.update();
        let enabled = |app: &App| app.world().resource::<Palette>().unwrap().rows[0].enabled;
        assert!(!enabled(&app));
        key(&mut app, NamedKey::Enter);
        assert!(handle(app.world()).is_open(app.world()));
        search(&mut app, "../secrets");
        assert!(!enabled(&app));
        search(&mut app, "Plans");
        assert!(enabled(&app));
        // Backspace on an empty field also goes back.
        search(&mut app, "");
        key(&mut app, NamedKey::Backspace);
        app.update();
        assert!(titles(&app).contains(&"New chat"));
    }

    #[test]
    fn renaming_the_current_desktop_and_conversation() {
        let mut app = app();
        let desktop = crate::multiplexer::desktops(app.world()).unwrap().active();
        let id = desktop.id;
        submit(
            app.world_mut(),
            Prompt::RenameDesktop(id),
            "Research".into(),
        );
        assert_eq!(desktop_names(&app), ["Research"]);
    }

    #[test]
    fn pinned_rows_keep_a_slot_and_open_by_number() {
        let mut app = app();
        press(&mut app);
        app.update();
        search(&mut app, "ship");
        fire(&mut app, PIN);
        assert!(handle(app.world()).is_open(app.world()));
        assert_eq!(active(&app), "Ship the palette");
        search(&mut app, "");
        let rows = &app.world().resource::<Palette>().unwrap().rows;
        let pinned = rows.iter().find(|e| e.pin == Some(0)).unwrap();
        assert_eq!(pinned.title, "Ship the palette");
        // An empty slot does nothing.
        fire(&mut app, SLOTS[2]);
        assert!(handle(app.world()).is_open(app.world()));
        fire(&mut app, SLOTS[0]);
        assert!(!handle(app.world()).is_open(app.world()));
        let model = app.world().resource::<Model>().unwrap();
        assert_eq!(model.requested_session.as_deref(), Some("alpha"));
    }

    #[test]
    fn what_you_choose_often_ranks_higher() {
        let mut app = app();
        let m = app.world_mut().resource_mut::<Model>().unwrap();
        m.sessions = vec![
            ("a".into(), "Report one".into()),
            ("b".into(), "Report two".into()),
        ];
        press(&mut app);
        search(&mut app, "report");
        assert_eq!(active(&app), "Report one");
        memory::used(app.world_mut(), &Target::Chat("b".into()));
        search(&mut app, "repor");
        assert_eq!(active(&app), "Report two");
    }

    #[test]
    fn notes_search_adds_what_the_vault_finds() {
        let mut app = app();
        press(&mut app);
        app.update();
        fire(&mut app, NOTES);
        crate::notes::drain_commands(app.world_mut());
        search(&mut app, "harvest");
        assert!(titles(&app).is_empty());
        let asked = crate::notes::drain_commands(app.world_mut());
        assert_eq!(asked.len(), 1);
        let hit = ("farm/log.md", "Farm log", "the harvest\nwas late");
        for command in asked {
            crate::notes::answer_find(app.world_mut(), command, &[hit]);
        }
        app.update();
        assert_eq!(titles(&app), ["Farm log"]);
        let rows = &app.world().resource::<Palette>().unwrap().rows;
        assert_eq!(rows[0].subtitle, "the harvest was late");
        assert_eq!(active(&app), "Farm log");
    }

    #[test]
    fn saved_servers_load_fail_and_filter() {
        use crate::terminal::{Server, Servers, set_servers};
        let mut app = app();
        press(&mut app);
        app.update();
        let palette = handle(app.world());
        choose(app.world_mut(), palette, Target::Servers);
        set_servers(app.world_mut(), Servers::Loading);
        app.update();
        assert_eq!(titles(&app), ["Loading saved servers…"]);
        set_servers(app.world_mut(), Servers::Failed("No answer".into()));
        app.update();
        assert_eq!(titles(&app), ["Try again"]);
        let server = |name: &str| Server {
            id: name.into(),
            name: name.into(),
            address: format!("me@{name}.local"),
        };
        let servers = vec![server("build"), server("media")];
        set_servers(app.world_mut(), Servers::Ready(servers));
        search(&mut app, "med");
        assert_eq!(titles(&app), ["SSH · media"]);
        // They are in a plain search too.
        key(&mut app, NamedKey::Escape);
        search(&mut app, "build.local");
        assert_eq!(titles(&app), ["SSH · build"]);
    }

    fn activity_page() -> App {
        let mut app = app();
        activity::set(app.world_mut(), crate::ui::activity_tree::tests::busy());
        open_activity(app.world_mut());
        app.update();
        app
    }
    fn asked(app: &mut App) -> Vec<activity::Command> {
        activity::take_commands(app.world_mut())
    }

    #[test]
    fn activity_opens_row_by_row_and_filters_as_you_type() {
        let mut app = activity_page();
        assert_eq!(active(&app), "Launch plan");
        let field = handle(app.world()).field;
        let hint = |app: &App| app.world().get::<Placeholder>(field).unwrap().text.clone();
        assert_eq!(hint(&app), "Search activity");
        assert!(!titles(&app).contains(&"Task research"));
        key(&mut app, NamedKey::ArrowRight);
        app.update();
        assert_eq!(
            titles(&app)[1..4],
            ["Task research", "Task digest", "Read note"]
        );
        key(&mut app, NamedKey::ArrowDown);
        key(&mut app, NamedKey::ArrowRight);
        app.update();
        assert_eq!(titles(&app)[2], "Task sources");
        assert_eq!(active(&app), "Task research");
        // Left closes the row, then goes to the one above it.
        key(&mut app, NamedKey::ArrowLeft);
        app.update();
        assert!(!titles(&app).contains(&"Task sources"));
        key(&mut app, NamedKey::ArrowDown);
        key(&mut app, NamedKey::ArrowLeft);
        assert_eq!(active(&app), "Launch plan");
        // Typing shows matches and the rows above them, whatever was closed.
        type_text(&mut app, "papers");
        assert_eq!(
            titles(&app),
            ["Launch plan", "Task research", "Task sources"]
        );
        search(&mut app, "zebra");
        assert_eq!(titles(&app), ["No matching activity"]);
        // Tab still moves on.
        key(&mut app, NamedKey::Tab);
        search(&mut app, "");
        assert!(titles(&app).contains(&"New chat"));
        assert_eq!(hint(&app), SEARCH);
    }

    #[test]
    fn activity_filters_replace_the_desktops() {
        let mut app = activity_page();
        assert!(action(app.world_mut(), &HostIntent::Command(SCOPE + 3)));
        app.update();
        assert!(titles(&app).contains(&"Morning brief"));
        assert!(!titles(&app).contains(&"Background conversation"));
        let mut back = Modifiers::default();
        back.ctrl = true;
        send(&mut app, KeyEvent::named(NamedKey::ArrowLeft, back));
        assert!(titles(&app).contains(&"Task sync"));
        assert!(!titles(&app).contains(&"Morning brief"));
    }

    #[test]
    fn activity_opens_what_it_names() {
        let mut app = activity_page();
        key(&mut app, NamedKey::Enter);
        assert!(!handle(app.world()).is_open(app.world()));
        let model = app.world().resource::<Model>().unwrap();
        assert_eq!(model.requested_session.as_deref(), Some("plan"));
        open_activity(app.world_mut());
        search(&mut app, "faster");
        key(&mut app, NamedKey::Enter);
        assert_eq!(crate::surfaces::active(app.world()), SurfaceId::Reviews);
    }

    #[test]
    fn activity_reads_the_active_rows_output() {
        use crate::ui::activity_tree::Source;
        let mut app = activity_page();
        asked(&mut app);
        search(&mut app, "sync");
        app.update();
        let reads = asked(&mut app);
        let wanted = Source::Card("sync".into());
        let [activity::Command::Read(source)] = &reads[..] else {
            panic!("{} requests", reads.len());
        };
        assert_eq!(*source, wanted);
        let update = activity::Update::Read(wanted, "Connection refused".into());
        activity::apply(app.world_mut(), update, "");
        app.update();
        let mut pending = vec![handle(app.world()).detail];
        let mut shown = vec![];
        while let Some(e) = pending.pop() {
            shown.extend(app.world().get::<Label>(e).map(|l| l.text.clone()));
            pending.extend(children_of(app.world(), e));
        }
        assert!(shown.iter().any(|t| t == "Connection refused"), "{shown:?}");
        // Once is enough until the tree is refreshed.
        app.update();
        assert!(asked(&mut app).is_empty());
    }

    #[test]
    fn tidying_asks_first_and_acts_only_on_what_it_asked_about() {
        let mut app = activity_page();
        let palette = handle(app.world());
        activity::filter(app.world_mut(), Filter::Attention);
        app.update();
        assert!(titles(&app).contains(&"Clear failed tasks"));
        choose(app.world_mut(), palette, Target::Tidy(Tidy::Failed));
        app.update();
        assert_eq!(titles(&app), ["Clear 1 task", "Task sync"]);
        // Escape keeps them.
        asked(&mut app);
        key(&mut app, NamedKey::Escape);
        app.update();
        assert!(asked(&mut app).is_empty());
        choose(app.world_mut(), palette, Target::Tidy(Tidy::Failed));
        app.update();
        // More fail while the question is up.
        let mut more = crate::ui::activity_tree::tests::busy();
        more.cards[4].status_label = "failed".into();
        activity::set(app.world_mut(), more);
        app.update();
        assert_eq!(active(&app), "Clear 1 task");
        choose(app.world_mut(), palette, Target::Submit);
        let tidied: Vec<_> = asked(&mut app)
            .into_iter()
            .filter_map(|c| match c {
                activity::Command::Tidy(tidy, ids) => Some((tidy, ids)),
                _ => None,
            })
            .collect();
        assert_eq!(tidied, [(Tidy::Failed, vec!["sync".to_owned()])]);
        app.update();
        assert_eq!(titles(&app)[0], "Working on it…");
        let done = activity::Update::Tidied("Cleared 1 task".into());
        activity::apply(app.world_mut(), done, "");
        app.update();
        assert_eq!(titles(&app)[0], "Cleared 1 task");
    }

    #[test]
    fn a_question_about_tasks_ends_with_their_workshop() {
        let mut app = activity_page();
        let palette = handle(app.world());
        activity::filter(app.world_mut(), Filter::Attention);
        choose(app.world_mut(), palette, Target::Tidy(Tidy::Failed));
        activity::reset(app.world_mut());
        app.update();
        assert_eq!(titles(&app), ["Nothing to tidy"]);
        choose(app.world_mut(), palette, Target::Submit);
        let tidy = |c: &activity::Command| matches!(c, activity::Command::Tidy(..));
        assert!(!asked(&mut app).iter().any(tidy));
    }

    #[test]
    fn the_palette_stays_open_while_its_query_is_pasted() {
        use crate::menus::tests::{middle, pick, right_click};
        let mut app = app();
        press(&mut app);
        for _ in 0..3 {
            app.update();
        }
        assert!(handle(app.world()).is_open(app.world()));
        let field = handle(app.world()).field;
        crate::menus::copy(app.world_mut(), "notes".into());
        let at = middle(app.world(), field);
        right_click(&mut app, at);
        pick(&mut app, "Paste");
        app.update();
        assert!(handle(app.world()).is_open(app.world()));
        assert_eq!(app.world().get::<Label>(field).unwrap().text, "notes");
    }

    #[test]
    fn the_palette_fits_a_small_window() {
        let mut app = app();
        press(&mut app);
        app.world_mut().insert_resource(Viewport::new(760., 540.));
        for _ in 0..3 {
            app.update();
        }
        let face = *app.world().get::<Rect>(handle(app.world()).root).unwrap();
        assert!(face.x >= 0. && face.x + face.w <= 760., "{face:?}");
        assert!(face.y + face.h <= 540., "{face:?}");
    }
}
