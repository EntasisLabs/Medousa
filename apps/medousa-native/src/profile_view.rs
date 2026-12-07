//! The profile's retained view: a header with who the person is, a field to
//! tell Medousa something, the shelves of what it knows, recent memories, and
//! a card beside them for whatever is selected.
use super::*;
use crate::{
    menus::Menu,
    native_style::{self as style, ROW_HEIGHT},
    surfaces::{NAV_RADIUS, NAV_TARGET},
};
use rndr_ui::{
    Avatar, AvatarProps, ProgressBar, Typography, UiId, UiStyle,
    controls::{ButtonProps, NavigationMeta, NavigationRow},
};

pub(super) const RAIL_AVATAR: f32 = 28.;
const HEADER_AVATAR: f32 = 44.;
/// Things to tell Medousa, one shown at a time in the empty field.
const EXAMPLES: [&str; 4] = [
    "“Sam is my manager”",
    "“My timezone is Europe/Lisbon”",
    "“I prefer short answers”",
    "“Call me Dee”",
];
const SIDE: f32 = 320.;
const PAGE: f32 = 640.;

fn node(w: &mut World, p: Entity, l: Layout) -> Entity {
    let e = w.spawn((l,));
    set_parent(w, e, p);
    e
}
/// A piece of work's stage: a dot in its colour and its name, on a pill.
fn stage_pill(w: &mut World, card: Entity, phase: &str) {
    let pill = node(
        w,
        card,
        Layout {
            height: Size::Px(22.),
            gap: 6.,
            ..Layout::row()
        },
    );
    w.insert(
        pill,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    w.insert(
        pill,
        Padding {
            left: 8.,
            right: 10.,
            ..Default::default()
        },
    );
    style::plane(w, pill, style::raised());
    w.insert(pill, Radius(11.));
    let dot = node(
        w,
        pill,
        Layout {
            width: Size::Px(8.),
            height: Size::Px(8.),
            ..Layout::column()
        },
    );
    style::plane(w, dot, space::stage(phase));
    w.insert(dot, Radius(4.));
    let mut name = phase.to_string();
    if let Some(first) = name.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    let t = rndr_ui::text(w, pill, &name, Typography::Caption).unwrap();
    w.get_mut::<Layout>(t).unwrap().width = Size::Hug;
}

fn text(w: &mut World, p: Entity, s: &str, k: Typography) -> Entity {
    let e = rndr_ui::text(w, p, s, k).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    e
}
pub(super) fn quiet(w: &mut World, e: Entity) {
    w.insert(
        e,
        UiStyle {
            foreground: Some(style::secondary().into()),
            ..Default::default()
        },
    );
}
fn act(s: &mut State, a: Action) -> u64 {
    let id = next();
    s.actions.insert(id, a);
    id
}

/// The avatar button at the rail's foot, and the face it draws in.
pub(super) fn avatar(w: &mut World, rail: Entity) -> (Entity, Entity, Entity) {
    let h = crate::bots::rail_button(w, rail, OPEN, "Your profile", Icon::User, true);
    w.insert(
        h.root,
        Semantics {
            name: Some("Your profile".into()),
            ..Default::default()
        },
    );
    let wash = node(w, h.root, Layout::column());
    w.insert(wash, Absolute::fill(0.));
    style::plane(w, wash, rndr_ui::Token::Accent);
    w.insert(wash, Opacity(crate::theme::NAV_SELECTION_TINT));
    w.insert(wash, Radius(NAV_RADIUS));
    w.insert(wash, IgnorePointer);
    w.insert(wash, Hidden);
    // The wash sits under everything else in the button.
    if let Some(children) = w.get_mut::<Children>(h.root) {
        children.list.retain(|c| *c != wash);
        children.list.insert(0, wash);
    }
    let face = node(
        w,
        h.root,
        Layout {
            width: Size::Px(RAIL_AVATAR),
            height: Size::Px(RAIL_AVATAR),
            ..Layout::column()
        },
    );
    w.insert(
        face,
        Absolute {
            left: Some((NAV_TARGET - RAIL_AVATAR) / 2.),
            top: Some((NAV_TARGET - RAIL_AVATAR) / 2.),
            ..Default::default()
        },
    );
    w.insert(face, IgnorePointer);
    (h.root, face, h.label)
}

/// Initials once the name is known, the person glyph until then; a wash
/// while the profile is in front.
pub(super) fn avatar_sync(w: &mut World, s: &mut State, active: bool) {
    let name = s.name();
    let key = name.clone().map(|n| (n, active));
    if s.drawn == key && s.drawn.is_some() {
        return;
    }
    let children = children_of(w, s.avatar);
    let (wash, glyph) = (children.first().copied(), Some(s.glyph));
    if let Some(wash) = wash {
        if active {
            w.remove::<Hidden>(wash);
        } else {
            w.insert(wash, Hidden);
        }
    }
    for child in children_of(w, s.face) {
        despawn(w, child);
    }
    match &name {
        Some(n) => {
            // A small version of the person's orb, their initials on it.
            let orb = w.spawn((
                Layout {
                    width: Size::Px(RAIL_AVATAR),
                    height: Size::Px(RAIL_AVATAR),
                    ..Layout::column()
                },
                EffectSlot::new(atmosphere::AVATAR),
                Align {
                    items: Items::Center,
                    justify: Justify::Center,
                },
            ));
            set_parent(w, orb, s.face);
            let t = rndr_ui::text(w, orb, &initials(n), Typography::Caption).unwrap();
            w.get_mut::<Layout>(t).unwrap().width = Size::Hug;
            w.insert(
                t,
                UiStyle {
                    foreground: Some(rndr_ui::Token::OnAccent.into()),
                    ..Default::default()
                },
            );
            if let Some(g) = glyph {
                w.insert(g, Hidden);
            }
        }
        None => {
            if let Some(g) = glyph {
                w.remove::<Hidden>(g);
            }
        }
    }
    if let Some(semantics) = w.get_mut::<Semantics>(s.avatar) {
        semantics.description = match &name {
            Some(n) => format!("{n}, your profile"),
            None => "Your profile".into(),
        };
    }
    s.drawn = key;
}

/// Up to two initials: the first letters of the first and last words.
pub(super) fn initials(name: &str) -> String {
    let first = |w: &str| {
        w.chars()
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
    };
    let words: Vec<&str> = name.split_whitespace().collect();
    match words.as_slice() {
        [] => String::new(),
        [one] => first(one).unwrap_or_default(),
        [a, .., b] => [first(a), first(b)].into_iter().flatten().collect(),
    }
}

pub(super) fn mount(w: &mut World, parent: Entity) -> Entity {
    let root = node(
        w,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            ..Layout::row()
        },
    );
    crate::ui::chrome::frame_body(w, root);
    root
}

fn clear(w: &mut World, e: Entity) {
    if w.resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|f| crate::surfaces::descendant(w, f, e))
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    for child in children_of(w, e) {
        despawn(w, child);
    }
}

pub(super) fn render(w: &mut World, s: &mut State) {
    let focused = w.resource::<Focus>().and_then(|x| x.entity);
    let refocus = s.teach.is_some_and(|f| focused == Some(f));
    let asking = s.ask.is_some_and(|f| focused == Some(f));
    let space = focused.is_some() && focused == rndr_paint::pan_zoom::slot_entity(w, space::SLOT);
    clear(w, s.root);
    s.actions.clear();
    s.teach = None;
    s.ask = None;
    s.switch = None;
    if s.mode == Mode::Space && s.binding.is_some() {
        // The header, then the space on its own sky, filling the rest with
        // a narrow margin round it.
        let main = node(
            w,
            s.root,
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                min_width: 0.,
                min_height: 0.,
                ..Layout::column()
            },
        );
        let head = node(
            w,
            main,
            Layout {
                width: Size::Fill,
                min_width: 0.,
                gap: 12.,
                ..Layout::column()
            },
        );
        w.insert(
            head,
            Padding {
                top: 20.,
                right: 24.,
                bottom: 16.,
                left: 24.,
            },
        );
        top(w, s, head, false);
        let room = node(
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
        w.insert(
            room,
            Padding {
                top: 0.,
                right: 12.,
                bottom: 12.,
                left: 12.,
            },
        );
        let well = space::view(w, s, room, SIDE);
        if space && let Some(slot) = rndr_paint::pan_zoom::slot_entity(w, space::SLOT) {
            request_focus(w, slot);
        }
        let field = if s.asking { s.ask } else { s.teach };
        if (refocus || asking || std::mem::take(&mut s.focus_bar))
            && let Some(field) = field
        {
            request_focus(w, field);
        }
        // The card floats over the space as glass.
        side(w, s, well, true);
        return;
    }
    s.focus_bar = false;
    let scroller = node(
        w,
        s.root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            padding: 24.,
            ..Layout::column()
        },
    );
    w.insert(scroller, Scroll::default());
    w.insert(
        scroller,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let page = node(
        w,
        scroller,
        Layout {
            width: Size::Px(page_width(w, s)),
            height: Size::Hug,
            gap: 16.,
            ..Layout::column()
        },
    );
    if s.binding.is_none() {
        empty(w, page, "Connect to a workshop to see your profile.");
        return;
    }
    top(w, s, page, true);
    if refocus && let Some(field) = s.teach {
        request_focus(w, field);
    }
    let loaded = s.context.is_some();
    if !loaded && s.loading() {
        empty(w, page, "Loading your profile…");
    } else if loaded {
        shelves(w, s, page);
    }
    memories(w, s, page);
    notes(w, s, page);
    let root = s.root;
    side(w, s, root, false);
}

/// Who the person is, the field to tell Medousa something (the space has
/// its own bar for that), and what went wrong loading.
fn top(w: &mut World, s: &mut State, page: Entity, teach: bool) {
    header(w, s, page);
    if teach {
        teach_field(w, s, page);
    }
    importing(w, s, page);
    let Some(e) = s.error.clone() else {
        return;
    };
    let row = node(
        w,
        page,
        Layout {
            width: Size::Fill,
            gap: 8.,
            ..Layout::row()
        },
    );
    w.insert(
        row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let t = text(
        w,
        row,
        &format!("Couldn't load your profile: {e}"),
        Typography::Secondary,
    );
    w.insert(
        t,
        UiStyle {
            foreground: Some(rndr_ui::Token::DangerText.into()),
            ..Default::default()
        },
    );
}

/// The page keeps a reading width, narrower when the window is.
fn page_width(w: &World, s: &State) -> f32 {
    let side = if s.selected.is_some() { SIDE } else { 0. };
    let room = w.get::<Rect>(s.root).map_or(PAGE, |r| r.w - side - 48.);
    room.clamp(240., PAGE)
}

fn empty(w: &mut World, page: Entity, message: &str) {
    let t = text(w, page, message, Typography::Secondary);
    quiet(w, t);
    w.insert(
        t,
        Padding {
            top: 24.,
            ..Padding::default()
        },
    );
}

/// One row: the person's orb and name, the profile they're in, what
/// Medousa knows in a line, the Space/List switch and a menu.
fn header(w: &mut World, s: &mut State, page: Entity) {
    let row = node(
        w,
        page,
        Layout {
            width: Size::Fill,
            gap: 12.,
            ..Layout::row()
        },
    );
    w.insert(
        row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    face(w, s, row);
    let words = node(
        w,
        row,
        Layout {
            width: Size::Fill,
            min_width: 0.,
            gap: 2.,
            ..Layout::column()
        },
    );
    let line = node(
        w,
        words,
        Layout {
            width: Size::Fill,
            min_width: 0.,
            gap: 8.,
            ..Layout::row()
        },
    );
    w.insert(
        line,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let who = s.person().unwrap_or_else(|| "You".into());
    let t = rndr_ui::text(w, line, &who, Typography::Title).unwrap();
    w.get_mut::<Layout>(t).unwrap().width = Size::Hug;
    w.get_mut::<Label>(t).unwrap().overflow = TextOverflow::Ellipsis;
    profile_chip(w, s, line);
    let t = text(w, words, &summary(s), Typography::Secondary);
    quiet(w, t);

    let tabs = node(
        w,
        row,
        Layout {
            gap: 2.,
            ..Layout::row()
        },
    );
    let first = next();
    next();
    style::palette_tabs(
        w,
        tabs,
        first,
        &[("Space", s.mode == Mode::Space), ("List", s.mode == Mode::List)],
        90.,
    );
    s.actions.insert(first, Action::Mode(Mode::Space));
    s.actions.insert(first + 1, Action::Mode(Mode::List));
    let id = act(s, Action::Menu);
    let h = style::icon_action(w, row, id, Icon::Ellipsis, "More", true);
    s.more = Some(h.root);
}

/// The person's orb, lit like the rail's, with their initials; a plain
/// avatar until Medousa knows what to call them.
fn face(w: &mut World, s: &State, row: Entity) {
    let Some(name) = s.name() else {
        let face = node(
            w,
            row,
            Layout {
                width: Size::Px(HEADER_AVATAR),
                height: Size::Px(HEADER_AVATAR),
                ..Layout::column()
            },
        );
        Avatar::mount(
            w,
            face,
            UiId(1),
            AvatarProps::new("You").size(HEADER_AVATAR),
        )
        .ok();
        return;
    };
    let orb = w.spawn((
        Layout {
            width: Size::Px(HEADER_AVATAR),
            height: Size::Px(HEADER_AVATAR),
            ..Layout::column()
        },
        EffectSlot::new(atmosphere::AVATAR),
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    ));
    set_parent(w, orb, row);
    let t = rndr_ui::text(w, orb, &initials(&name), Typography::Heading).unwrap();
    w.get_mut::<Layout>(t).unwrap().width = Size::Hug;
    w.insert(
        t,
        UiStyle {
            foreground: Some(rndr_ui::Token::OnAccent.into()),
            ..Default::default()
        },
    );
}

/// The profile the person is in, as a quiet chip beside their name; with
/// more than one, it switches between them.
fn profile_chip(w: &mut World, s: &mut State, line: Entity) {
    let Some(profile) = s.profile_name() else {
        return;
    };
    let profiles = s
        .profiles
        .as_ref()
        .map(|p| p.profiles.iter().filter(|r| !r.archived).count())
        .unwrap_or(0);
    let chip = node(
        w,
        line,
        Layout {
            height: Size::Px(24.),
            ..Layout::row()
        },
    );
    w.insert(
        chip,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    style::plane(w, chip, style::raised());
    w.insert(chip, Radius(12.));
    if profiles > 1 {
        let id = act(s, Action::Switch);
        let h = style::document_action(w, chip, id, &profile, s.mutation.is_none());
        w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(24.);
        w.insert(h.root, Radius(12.));
        style::action_hint(w, h.root, "Switch profile");
        s.switch = Some(h.root);
    } else {
        let t = rndr_ui::text(w, chip, &profile, Typography::Caption).unwrap();
        w.get_mut::<Layout>(t).unwrap().width = Size::Hug;
        quiet(w, t);
        w.insert(
            t,
            Padding {
                left: 10.,
                right: 10.,
                ..Padding::default()
            },
        );
    }
}

/// What Medousa knows, in a line: only what there is.
fn summary(s: &State) -> String {
    if s.context.is_none() {
        return "What Medousa knows about you".into();
    }
    let count = |shelf: &[Shelf]| {
        s.entries
            .iter()
            .filter(|e| shelf.contains(&e.shelf))
            .count()
    };
    let parts: Vec<String> = [
        (count(&[Shelf::Person, Shelf::Connection]), "person", "people"),
        (count(&[Shelf::Preference]), "preference", "preferences"),
        (count(&[Shelf::Fact]), "fact", "facts"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
    .collect();
    if parts.is_empty() {
        "Just getting to know you".into()
    } else {
        parts.join(" · ")
    }
}

/// The empty field's suggestion: a different example as more is known.
fn suggestion(s: &State) -> String {
    let example = EXAMPLES[s.entries.len() % EXAMPLES.len()];
    format!("Tell Medousa something, like {example}")
}

/// The space's bar along its foot: tell Medousa something, or ask what it
/// knows, with what came of the last one above.
pub(super) fn command_bar(w: &mut World, s: &mut State, dock: Entity, width: f32) {
    let glass = node(
        w,
        dock,
        Layout {
            width: Size::Px(width),
            padding: 6.,
            gap: 2.,
            ..Layout::column()
        },
    );
    space::glass_sheet(w, glass);
    let said = if s.asking {
        s.space.said.clone()
    } else {
        s.notice.clone()
    };
    if let Some(said) = said {
        let t = text(w, glass, &said, Typography::Caption);
        quiet(w, t);
        w.insert(
            t,
            Padding {
                top: 4.,
                left: 10.,
                right: 10.,
                bottom: 2.,
            },
        );
    }
    let row = node(
        w,
        glass,
        Layout {
            width: Size::Fill,
            height: Size::Px(space::DOCK - 12.),
            gap: 6.,
            ..Layout::row()
        },
    );
    w.insert(
        row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let modes = node(
        w,
        row,
        Layout {
            gap: 2.,
            ..Layout::row()
        },
    );
    let first = next();
    next();
    style::palette_tabs(
        w,
        modes,
        first,
        &[("Tell", !s.asking), ("Ask", s.asking)],
        60.,
    );
    s.actions.insert(first, Action::Asking(false));
    s.actions.insert(first + 1, Action::Asking(true));
    let (text, placeholder, name) = if s.asking {
        (
            s.ask_text.clone(),
            "Ask what Medousa knows: a name, a project, an area…".to_string(),
            "Ask what Medousa knows",
        )
    } else {
        (
            s.teach_text.clone(),
            suggestion(s),
            "Tell Medousa something about you",
        )
    };
    let field = w.spawn((
        Layout {
            width: Size::Fill,
            min_width: 0.,
            height: Size::Px(36.),
            padding: 8.,
            ..Layout::column()
        },
        Label::new(text),
        Focusable,
        Prompt {
            submit_on_enter: true,
            max_lines: 1,
            ..Default::default()
        },
        Placeholder::new(placeholder),
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    ));
    set_parent(w, field, row);
    let busy = s.mutation.is_some();
    if s.asking {
        s.ask = Some(field);
        let id = act(s, Action::Ask);
        style::document_action(w, row, id, "Ask", true);
    } else {
        s.teach = Some(field);
        let id = act(s, Action::Remember);
        style::document_action(w, row, id, "Remember", !busy);
    }
}

fn teach_field(w: &mut World, s: &mut State, page: Entity) {
    let well = style::inset_well(
        w,
        page,
        Layout {
            width: Size::Fill,
            gap: 8.,
            padding: 4.,
            ..Layout::row()
        },
        12.,
    );
    w.insert(
        well,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let field = w.spawn((
        Layout {
            width: Size::Fill,
            min_width: 0.,
            height: Size::Px(36.),
            padding: 8.,
            ..Layout::column()
        },
        Label::new(s.teach_text.clone()),
        Focusable,
        Prompt {
            submit_on_enter: true,
            max_lines: 1,
            ..Default::default()
        },
        Placeholder::new(suggestion(s)),
        Semantics {
            name: Some("Tell Medousa something about you".into()),
            ..Default::default()
        },
    ));
    set_parent(w, field, well);
    s.teach = Some(field);
    let id = act(s, Action::Remember);
    let busy = s.mutation.is_some();
    style::document_action(w, well, id, "Remember", !busy);
    if let Some(notice) = s.notice.clone() {
        let t = text(w, page, &notice, Typography::Caption);
        quiet(w, t);
        w.insert(
            t,
            Padding {
                left: 8.,
                ..Padding::default()
            },
        );
    }
}

fn list(w: &mut World, page: Entity, title: &str) -> Entity {
    let list = node(
        w,
        page,
        Layout {
            width: Size::Fill,
            ..Layout::column()
        },
    );
    style::landing_section(w, list, title);
    list
}

fn row(w: &mut World, list: Entity, id: u64, title: &str, meta: Option<String>, selected: bool) {
    let h = NavigationRow::mount(
        w,
        list,
        UiId(id),
        ButtonProps::new(title, HostIntent::Command(id)),
        NavigationMeta {
            selected,
            secondary: meta.filter(|m| !m.trim().is_empty()),
            ..Default::default()
        },
    )
    .unwrap();
    w.insert(
        h.root,
        Layout {
            width: Size::Fill,
            height: Size::Px(ROW_HEIGHT),
            padding: 0.,
            ..Layout::column()
        },
    );
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    style::trailing_meta(w, h);
    // A person's role is what the row is for; give it more than a count.
    let mut stack = children_of(w, h.root);
    while let Some(e) = stack.pop() {
        if let Some(fit) = w.get_mut::<style::FitLabel>(e) {
            fit.max = 280.;
        }
        stack.extend(children_of(w, e));
    }
}

fn shelves(w: &mut World, s: &mut State, page: Entity) {
    if s.entries.is_empty() {
        empty(
            w,
            page,
            "Medousa doesn't know much about you yet. Tell it something above.",
        );
        return;
    }
    for (title, shelf) in [
        ("People", &[Shelf::Person, Shelf::Connection][..]),
        ("Preferences", &[Shelf::Preference][..]),
        ("Facts", &[Shelf::Fact][..]),
    ] {
        let entries: Vec<Entry> = s
            .entries
            .iter()
            .filter(|e| shelf.contains(&e.shelf))
            .cloned()
            .collect();
        if entries.is_empty() {
            continue;
        }
        let l = list(w, page, title);
        for e in entries {
            let sel = Selected::Entry(e.id.clone());
            let selected = s.selected.as_ref() == Some(&sel);
            let id = act(s, Action::Select(sel));
            let meta = match e.shelf {
                Shelf::Fact => None,
                _ => Some(e.detail.clone()),
            };
            row(w, l, id, &e.title, meta, selected);
        }
    }
}

/// A memory's one-line title.
pub(super) fn headline(node: &LocusNodeSummary) -> String {
    let line = node.context_summary.lines().find(|l| !l.trim().is_empty());
    line.map(|l| l.trim().to_string())
        .unwrap_or_else(|| "Memory".into())
}

fn memories(w: &mut World, s: &mut State, page: Entity) {
    let Some(nodes) = s.nodes.clone() else {
        return;
    };
    if nodes.is_empty() {
        return;
    }
    let l = list(w, page, "Recent memories");
    for n in nodes.iter().take(s.shown) {
        let sel = Selected::Memory(n.sync_key.clone());
        let selected = s.selected.as_ref() == Some(&sel);
        let id = act(s, Action::Select(sel));
        row(
            w,
            l,
            id,
            &headline(n),
            Some(style::relative_day(n.timestamp)),
            selected,
        );
    }
    if nodes.len() > s.shown {
        let id = act(s, Action::More);
        let h = style::document_action(w, l, id, "Show more", true);
        w.insert(
            h.root,
            Padding {
                left: 4.,
                ..Padding::default()
            },
        );
    }
}

/// A labelled value on a card, with a bar when it's a share, in `hue`
/// when its colour means something.
fn bar(w: &mut World, card: Entity, name: &str, value: f64, scaled: bool, hue: Option<rndr_ui::Token>) {
    let block = node(
        w,
        card,
        Layout {
            width: Size::Fill,
            gap: 4.,
            ..Layout::column()
        },
    );
    let line = node(
        w,
        block,
        Layout {
            width: Size::Fill,
            ..Layout::row()
        },
    );
    text(w, line, name, Typography::Caption);
    let v = rndr_ui::text(w, line, &format!("{value:.2}"), Typography::Caption).unwrap();
    w.get_mut::<Layout>(v).unwrap().width = Size::Hug;
    quiet(w, v);
    if !scaled {
        return;
    }
    let Ok(bar) = ProgressBar::mount(
        w,
        block,
        UiId(next()),
        name,
        Some(value.clamp(0., 1.) as f32),
    ) else {
        return;
    };
    if let (Some(hue), Some(ui)) = (hue, w.resource::<rndr_ui::UiTheme>()) {
        let color = ui.color(hue);
        bar.set_tint(w, Some(color)).ok();
    }
}

/// The card for what's selected: beside the list, or `floating` as glass
/// over the right of the space.
fn side(w: &mut World, s: &mut State, parent: Entity, floating: bool) {
    let Some(sel) = s.selected.clone() else {
        return;
    };
    let entry = match &sel {
        Selected::Entry(id) => s
            .entries
            .iter()
            .find(|e| &e.id == id)
            .cloned()
            .map(Card::Entry),
        Selected::Memory(key) => s
            .nodes
            .iter()
            .flatten()
            .find(|n| &n.sync_key == key)
            .cloned()
            .map(Card::Memory),
        Selected::Note(path) => s
            .notes
            .iter()
            .flatten()
            .find(|n| &n.path == path)
            .cloned()
            .map(Card::Note),
        Selected::Work(id) => s
            .work
            .iter()
            .flatten()
            .find(|v| v["id"].as_str() == Some(id))
            .cloned()
            .map(Card::Work),
    };
    let Some(entry) = entry else {
        s.selected = None;
        return;
    };
    let card = node(
        w,
        parent,
        Layout {
            width: Size::Px(SIDE),
            height: match (floating, s.card_fit) {
                (true, Some(h)) => Size::Px(h),
                (true, None) => Size::Hug,
                (false, _) => Size::Fill,
            },
            gap: 12.,
            padding: 18.,
            ..Layout::column()
        },
    );
    if floating {
        w.insert(
            card,
            Absolute {
                top: Some(space::BAR + 2. * space::GLASS),
                right: Some(space::GLASS),
                ..Default::default()
            },
        );
        space::glass_sheet(w, card);
    } else {
        style::navigation_frame(w, card);
    }
    let head = node(
        w,
        card,
        Layout {
            width: Size::Fill,
            ..Layout::row()
        },
    );
    w.insert(
        head,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let kind = match &entry {
        Card::Entry(e) => e.shelf.label(),
        Card::Memory(_) => "Memory",
        Card::Note(_) => "Note",
        Card::Work(_) => "Work",
    };
    let k = text(w, head, kind, Typography::Secondary);
    style::section_heading(w, k);
    let id = act(s, Action::Close);
    style::icon_action(w, head, id, Icon::X, "Close", true);
    // Below its heading, a floating card scrolls once it would run past
    // the foot of the space.
    let card = if floating {
        let clamped = s.card_fit.is_some();
        let body = node(
            w,
            card,
            Layout {
                width: Size::Fill,
                height: if clamped { Size::Fill } else { Size::Hug },
                min_height: 0.,
                gap: 12.,
                ..Layout::column()
            },
        );
        if clamped {
            // Clear of the scroll bar.
            w.insert(body, Scroll::default());
            w.insert(
                body,
                Padding {
                    right: 10.,
                    ..Padding::default()
                },
            );
        }
        s.card = Some(body);
        body
    } else {
        card
    };
    match entry {
        Card::Work(v) => {
            text(
                w,
                card,
                v["title"].as_str().unwrap_or("Untitled work"),
                Typography::Heading,
            );
            let phase = v["human_phase"]
                .as_str()
                .unwrap_or_default()
                .replace('_', " ");
            let repo = v["target"]["repo_path"].as_str().unwrap_or_default();
            let place = std::path::Path::new(repo)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(repo);
            let when = v["updated_at"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| style::relative_day(t.with_timezone(&chrono::Utc)).to_lowercase());
            // Its stage, in the colour the stage means: the space keeps
            // colour for how things felt.
            if !phase.is_empty() {
                stage_pill(w, card, &phase);
            }
            let line = [
                (!place.is_empty()).then(|| format!("in {place}")),
                when.map(|d| format!("changed {d}")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            let t = text(w, card, &line, Typography::Caption);
            quiet(w, t);
            let brief = v["brief"].as_str().unwrap_or_default().trim();
            if !brief.is_empty() {
                text(w, card, brief, Typography::Reading);
            }
        }
        Card::Note(n) => {
            let title = if n.title.trim().is_empty() {
                &n.path
            } else {
                &n.title
            };
            text(w, card, title, Typography::Heading);
            let t = text(
                w,
                card,
                &format!(
                    "Changed {}",
                    style::relative_day(n.modified_at_utc).to_lowercase()
                ),
                Typography::Caption,
            );
            quiet(w, t);
            let tags: Vec<&str> = n
                .tags
                .iter()
                .map(String::as_str)
                .filter(|t| !t.starts_with("chat:"))
                .collect();
            if !tags.is_empty() {
                let t = text(w, card, &tags.join(" · "), Typography::Caption);
                quiet(w, t);
            }
            let p = text(w, card, &n.path, Typography::Caption);
            quiet(w, p);
            // Notes opens the workshop it is about; only offer it when that
            // is this one.
            let same = crate::workshops::binding(w, crate::surfaces::SurfaceId::Notes) == s.binding;
            if same {
                let id = act(s, Action::OpenNote(n.path.clone()));
                style::document_action(w, card, id, "Open in Notes", true);
            }
        }
        Card::Entry(e) => {
            text(w, card, &e.title, Typography::Heading);
            if !e.detail.is_empty() && e.detail != e.title {
                let d = text(w, card, &e.detail, Typography::Secondary);
                quiet(w, d);
            }
            if let Some(t) = e.trust {
                bar(w, card, "Trust", t, true, None);
            }
            if let Some(c) = e.confidence {
                bar(w, card, "Confidence", c, true, None);
            }
            let id = act(s, Action::Correct(e.correction.clone()));
            style::document_action(w, card, id, "Correct…", true);
        }
        Card::Memory(n) => {
            let when = format!(
                "{} · {}",
                style::relative_day(n.timestamp),
                n.timestamp
                    .with_timezone(&chrono::Local)
                    .format("%-I:%M %p")
            );
            let t = text(w, card, &when, Typography::Caption);
            quiet(w, t);
            text(w, card, n.context_summary.trim(), Typography::Reading);
            // Tags like `kind:decision` are the store's own index.
            let tags: Vec<&str> = n
                .semantic_tags
                .iter()
                .flatten()
                .map(String::as_str)
                .filter(|t| !t.contains(':'))
                .collect();
            if !tags.is_empty() {
                let t = text(w, card, &tags.join(" · "), Typography::Caption);
                quiet(w, t);
            }
            // What it holds, read from how it's stored.
            let stored = s.stored.get(&n.sync_key).cloned().flatten();
            if s.stored_read
                .as_ref()
                .is_some_and(|(_, k)| *k == n.sync_key)
            {
                let t = text(w, card, "Reading what it holds…", Typography::Caption);
                quiet(w, t);
            }
            if let Some(m) = &stored {
                if !m.holds.is_empty() {
                    let k = text(w, card, "What it holds", Typography::Secondary);
                    style::section_heading(w, k);
                    holds(w, card, &m.holds, 0);
                }
                if !m.links.is_empty() {
                    let k = text(w, card, "Connected to", Typography::Secondary);
                    style::section_heading(w, k);
                    connected(w, s, card, &m.links);
                }
            }
            if let Some(posture) = posture(&n) {
                let k = text(w, card, "How it felt", Typography::Secondary);
                style::section_heading(w, k);
                for (name, value) in posture {
                    // ψ isn't a share of anything; it reads as a number.
                    // Each feeling's bar is in its own colour.
                    let hue = space::PARTS
                        .iter()
                        .position(|p| *p == name)
                        .map(|k| space::HUES[k]);
                    bar(w, card, name, value, name != "ψ", hue);
                }
            }
            if let Some(m) = &stored {
                stored_form(w, s, card, &n.sync_key, &m.raw);
            }
        }
    }
    // In the space, where else this shows up, to glide across to.
    if s.mode == Mode::Space {
        let also = space::also(s, &sel);
        if !also.is_empty() {
            let k = text(w, card, "Also shows up in", Typography::Secondary);
            style::section_heading(w, k);
            for (label, thing) in also {
                let id = act(s, Action::Visit(space::Level::Item(thing)));
                style::document_action(w, card, id, &label, true);
            }
        }
    }
}

/// Items of a list shown before "and more".
const LISTED: usize = 6;
/// Characters of a value shown before it's cut short.
const VALUE_CHARS: usize = 400;

/// A memory's fields, each named, nested ones set in beneath their name.
/// What the memory isn't sure of says so and reads quieter.
fn holds(w: &mut World, parent: Entity, fields: &[memory::Field], depth: usize) {
    let block = node(
        w,
        parent,
        Layout {
            width: Size::Fill,
            gap: 8.,
            ..Layout::column()
        },
    );
    if depth > 0 {
        w.insert(
            block,
            Padding {
                left: 12.,
                ..Padding::default()
            },
        );
    }
    for f in fields {
        let unsure = f.sure.is_some_and(|c| c < memory::UNSURE);
        let field = node(
            w,
            block,
            Layout {
                width: Size::Fill,
                gap: 2.,
                ..Layout::column()
            },
        );
        let mut name = memory::label(&f.key);
        if unsure {
            name.push_str(" · not sure");
        }
        let k = text(w, field, &name, Typography::Caption);
        quiet(w, k);
        let line = |w: &mut World, words: &str| {
            let t = text(w, field, words, Typography::Label);
            if unsure {
                quiet(w, t);
            }
        };
        match &f.val {
            memory::Val::Fields(inner) if depth < 2 => holds(w, field, inner, depth + 1),
            memory::Val::List(items) => {
                for item in items.iter().take(LISTED) {
                    line(w, &space::clip(&flat(item), VALUE_CHARS));
                }
                if items.len() > LISTED {
                    let t = text(
                        w,
                        field,
                        &format!("and {} more", items.len() - LISTED),
                        Typography::Caption,
                    );
                    quiet(w, t);
                }
            }
            v => line(w, &space::clip(&flat(v), VALUE_CHARS)),
        }
    }
}

/// A value on one line.
fn flat(v: &memory::Val) -> String {
    match v {
        memory::Val::List(items) => items.iter().map(flat).collect::<Vec<_>>().join(", "),
        memory::Val::Fields(fs) => fs
            .iter()
            .map(|f| format!("{}: {}", memory::label(&f.key), flat(&f.val)))
            .collect::<Vec<_>>()
            .join("; "),
        v => memory::words(v).unwrap_or_default(),
    }
}

/// What a memory links to: another memory Medousa has read opens it, here
/// or in the space; anything else is named.
fn connected(w: &mut World, s: &mut State, card: Entity, links: &[memory::Link]) {
    for link in links {
        let target = link.target.as_str();
        let bare = target.split_once(':').map(|(_, k)| k);
        let found = s
            .nodes
            .iter()
            .flatten()
            .find(|n| n.sync_key == target || Some(n.sync_key.as_str()) == bare)
            .map(|n| (n.sync_key.clone(), n.context_summary.clone()));
        match found {
            Some((key, summary)) => {
                let action = if s.mode == Mode::Space {
                    Action::Visit(space::Level::Item(space::Thing::Memory(key)))
                } else {
                    Action::Select(Selected::Memory(key))
                };
                let id = act(s, action);
                let label = format!("{}: {}", link.rel, space::clip(&summary, 48));
                style::document_action(w, card, id, &label, true);
            }
            None => {
                // In line with the words of the links that lead somewhere.
                let cell = node(
                    w,
                    card,
                    Layout {
                        width: Size::Fill,
                        ..Layout::row()
                    },
                );
                w.insert(
                    cell,
                    Padding {
                        left: 8.,
                        right: 8.,
                        ..Padding::default()
                    },
                );
                text(
                    w,
                    cell,
                    &format!("{}: {target}", link.rel),
                    Typography::Label,
                );
            }
        }
    }
}

/// The memory as it's stored, behind a choice to show it.
fn stored_form(w: &mut World, s: &mut State, card: Entity, key: &str, raw: &str) {
    let shown = s.stored_shown.as_deref() == Some(key);
    let id = act(s, Action::Stored((!shown).then(|| key.to_string())));
    let label = if shown {
        "Hide how it's stored"
    } else {
        "Show how it's stored"
    };
    style::document_action(w, card, id, label, true);
    if !shown {
        return;
    }
    let well = style::inset_well(
        w,
        card,
        Layout {
            width: Size::Fill,
            height: Size::Px(220.),
            padding: 10.,
            ..Layout::column()
        },
        8.,
    );
    w.insert(well, Scroll::default());
    let t = text(w, well, raw.trim(), Typography::Code);
    quiet(w, t);
}

/// What the chosen profile file would add, and the choice to go ahead.
fn importing(w: &mut World, s: &mut State, page: Entity) {
    let Some((bundle, preview)) = s.pending.as_ref() else {
        return;
    };
    let well = style::inset_well(
        w,
        page,
        Layout {
            width: Size::Fill,
            gap: 10.,
            padding: 12.,
            ..Layout::row()
        },
        10.,
    );
    w.insert(
        well,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let into = if preview.created_profile {
        "as a new profile"
    } else {
        "to the profile it came from"
    };
    let line = format!(
        "Importing “{}” adds {}, {} and {} {into}.",
        bundle.display_name.trim(),
        count(preview.contacts_imported, "person", "people"),
        count(preview.relationships_imported, "connection", "connections"),
        count(preview.locus_nodes_imported, "memory", "memories"),
    );
    text(w, well, &line, Typography::Secondary);
    let busy = s.mutation.is_some();
    let id = act(s, Action::CancelImport);
    style::document_action(w, well, id, "Cancel", !busy);
    let id = act(s, Action::ConfirmImport);
    style::document_action(w, well, id, "Import", !busy);
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The workshop's notes, newest first.
fn notes(w: &mut World, s: &mut State, page: Entity) {
    let Some(mut notes) = s.notes.clone() else {
        return;
    };
    if notes.is_empty() {
        return;
    }
    notes.sort_by_key(|n| std::cmp::Reverse(n.modified_at_utc));
    let l = list(w, page, "Notes");
    for n in notes.iter().take(SHOWN) {
        let sel = Selected::Note(n.path.clone());
        let selected = s.selected.as_ref() == Some(&sel);
        let id = act(s, Action::Select(sel));
        let title = if n.title.trim().is_empty() {
            &n.path
        } else {
            &n.title
        };
        row(
            w,
            l,
            id,
            title,
            Some(style::relative_day(n.modified_at_utc)),
            selected,
        );
    }
}

/// What a card is about.
enum Card {
    Work(Value),
    Entry(Entry),
    Memory(LocusNodeSummary),
    Note(VaultNoteSummary),
}

/// The person's profiles, the active one checked.
pub(super) fn switch_menu(s: &State) -> Menu {
    let mut menu = Menu::default();
    let Some(p) = s.profiles.as_ref() else {
        return menu;
    };
    for r in p.profiles.iter().filter(|r| !r.archived) {
        let id = r.profile_id.clone();
        let current = r.profile_id == p.active_profile_id;
        menu = menu
            .item(r.display_name.clone(), move |w| {
                if !current {
                    run(w, Action::Activate(id));
                }
            })
            .checked(current);
    }
    menu
}
