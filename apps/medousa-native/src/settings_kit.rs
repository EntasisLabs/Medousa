//! The parts every settings page is built from: titled cards of rows, each
//! row a name and what it does with its control at the trailing edge.
use super::*;
use rndr_ui::controls::{Button, ButtonProps, ButtonVariant};
use rndr_ui::menu::{MenuEntry, MenuItem};
use rndr_ui::{Switch, UiId};

/// A column whose rows are parted by hairlines: a card, or an open row's well.
pub(super) struct Rows;
impl Component for Rows {}

/// A switch, and the action its change asks for.
pub(crate) struct SwitchAction(pub(crate) u64);
impl Component for SwitchAction {}

/// The width of a field or slider at a row's trailing edge.
const CONTROL: f32 = 300.;

pub(crate) fn panel(w: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = w.spawn((layout,));
    set_parent(w, e, parent);
    e
}

fn faint(w: &mut World, e: Entity) {
    w.insert(
        e,
        UiStyle {
            foreground: Some(Token::Tertiary.into()),
            ..Default::default()
        },
    );
}

fn rows(w: &mut World, e: Entity, pad: Padding) -> Entity {
    let l = w.get_mut::<Layout>(e).unwrap();
    l.width = Size::Fill;
    l.gap = 10.;
    w.insert(e, pad);
    w.insert(e, Rows);
    e
}

/// A titled card. Its hint says what the settings in it are for.
pub(crate) fn group(w: &mut World, page: Entity, title: &str, hint: &str) -> Entity {
    let part = panel(
        w,
        page,
        Layout {
            width: Size::Fill,
            gap: 8.,
            ..Layout::column()
        },
    );
    if !title.is_empty() {
        let head = panel(
            w,
            part,
            Layout {
                width: Size::Fill,
                gap: 1.,
                ..Layout::column()
            },
        );
        w.insert(head, Padding::symmetric(0., 4.));
        label(w, head, title, Typography::Emphasis);
        if !hint.is_empty() {
            quiet(w, head, hint);
        }
    }
    let card = panel(w, part, Layout::column());
    visual::surface(w, card, visual::Surface::Card);
    rows(w, card, Padding::symmetric(11., 14.))
}

/// What an open row holds, set into the card under it.
pub(crate) fn well(w: &mut World, p: Entity) -> Entity {
    let e = visual::inset_well(w, p, Layout::column(), 8.);
    rows(w, e, Padding::symmetric(11., 12.))
}

/// A line of explanation in a card.
pub(crate) fn note(w: &mut World, p: Entity, value: &str) {
    quiet(w, p, value);
}

/// The hairline above a row that follows another.
pub(crate) fn part(w: &mut World, p: Entity) {
    if w.has::<Rows>(p) && !children_of(w, p).is_empty() {
        visual::rule(w, p);
    }
}

/// Buttons that act on what's above them, at the trailing edge.
pub(crate) fn actions(w: &mut World, p: Entity) -> Entity {
    let row = panel(
        w,
        p,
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
            justify: Justify::End,
        },
    );
    row
}

/// Choices laid side by side, wrapping onto more lines.
pub(crate) fn tiles(w: &mut World, p: Entity) -> Entity {
    let row = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            gap: 8.,
            ..Layout::row()
        },
    );
    w.insert(row, Wrap { line_gap: 8. });
    row
}

/// A row with its content column on the left and controls on the right.
pub(crate) fn split_row(w: &mut World, p: Entity) -> (Entity, Entity) {
    part(w, p);
    let line = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            min_height: 28.,
            gap: 16.,
            ..Layout::row()
        },
    );
    w.insert(
        line,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    let col = panel(
        w,
        line,
        Layout {
            width: Size::Fill,
            gap: 1.,
            ..Layout::column()
        },
    );
    (line, col)
}

/// A setting's name and what it does, with room for its control.
pub(crate) fn row(w: &mut World, p: Entity, name: &str, hint: &str) -> Entity {
    let (line, col) = split_row(w, p);
    label(w, col, name, Typography::Label);
    if !hint.is_empty() {
        quiet(w, col, hint);
    }
    let side = panel(
        w,
        line,
        Layout {
            gap: 8.,
            ..Layout::row()
        },
    );
    w.insert(
        side,
        Align {
            items: Items::Center,
            justify: Justify::End,
        },
    );
    side
}

/// Something to read rather than change: its name, and its value trailing.
pub(crate) fn fact(w: &mut World, p: Entity, name: &str, value: &str) {
    part(w, p);
    let line = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            min_height: 22.,
            gap: 16.,
            ..Layout::row()
        },
    );
    w.insert(
        line,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    let n = text(w, line, name, Typography::Label).unwrap();
    w.get_mut::<Layout>(n).unwrap().width = Size::Px(160.);
    let v = label(w, line, value, Typography::Secondary);
    w.insert(
        v,
        TextStyle {
            align: TextAlign::End,
            ..w.resource::<rndr_ui::UiTheme>()
                .cloned()
                .unwrap_or_default()
                .typography(Typography::Secondary)
        },
    );
}

/// A push button. `spoken` says what it acts on.
#[allow(clippy::too_many_arguments)]
pub(super) fn push(
    w: &mut World,
    p: Entity,
    s: &mut State,
    variant: ButtonVariant,
    shown: &str,
    spoken: String,
    a: Action,
    enabled: bool,
) -> Entity {
    let id = next();
    s.actions.insert(id, a);
    command(w, p, id, variant, shown, spoken, enabled)
}

/// A push button that sends `id`.
pub(crate) fn command(
    w: &mut World,
    p: Entity,
    id: u64,
    variant: ButtonVariant,
    shown: &str,
    spoken: String,
    enabled: bool,
) -> Entity {
    let mut props = ButtonProps::new(shown, HostIntent::Command(id));
    props.name = Some(spoken);
    props.variant = variant;
    props.enabled = enabled;
    // An ordinary button is a raised tile with a hairline, so the one action
    // a form is for stands out.
    let p = if variant == ButtonVariant::Secondary {
        props.variant = ButtonVariant::Quiet;
        hugging_well(w, p, 0.)
    } else {
        p
    };
    let h = Button::mount(w, p, UiId(id), props).unwrap();
    centre(w, h);
    // A filled face is drawn inside its focus ring; a well is the face.
    w.get_mut::<Layout>(h.root).unwrap().height =
        Size::Px(if variant == ButtonVariant::Secondary {
            28.
        } else {
            34.
        });
    h.root
}

fn hugging_well(w: &mut World, p: Entity, padding: f32) -> Entity {
    visual::inset_well(
        w,
        p,
        Layout {
            gap: 2.,
            padding,
            ..Layout::row()
        },
        8.,
    )
}

/// Sizes a button to its label, with the same room on either side.
fn centre(w: &mut World, h: rndr_ui::controls::ControlHandle) {
    w.insert(
        h.root,
        visual::FitLabel {
            label: h.label,
            extra: 8.,
            min: 0.,
            max: 360.,
        },
    );
    fill_layers(w, h.root);
    w.get_mut::<Layout>(h.label).unwrap().width = Size::Hug;
    w.get_mut::<Layout>(h.label).unwrap().height = Size::Hug;
    if let Some(b) = w.get_mut::<LabelBox>(h.label) {
        b.inset_y = 0.;
    }
    if let Some(face) = w.get::<Parent>(h.label).map(|p| p.entity) {
        w.insert(face, Align::center());
    }
}

/// A button whose spoken name says what it acts on.
pub(super) fn named_button(
    w: &mut World,
    p: Entity,
    s: &mut State,
    shown: &str,
    spoken: String,
    a: Action,
    enabled: bool,
) {
    push(w, p, s, ButtonVariant::Secondary, shown, spoken, a, enabled);
}

/// A button that says all it does.
pub(super) fn act(w: &mut World, p: Entity, s: &mut State, name: &str, a: Action, enabled: bool) {
    named_button(w, p, s, name, name.into(), a, enabled);
}

/// A small icon action. `name` is spoken, and shown as its hint.
pub(super) fn icon(
    w: &mut World,
    p: Entity,
    s: &mut State,
    icon: Icon,
    name: &str,
    a: Action,
    enabled: bool,
) -> Entity {
    let id = next();
    let h = visual::icon_action(w, p, id, icon, name, enabled);
    s.actions.insert(id, a);
    h.root
}

/// The less common actions, behind an ellipsis.
pub(super) fn overflow(
    w: &mut World,
    p: Entity,
    s: &mut State,
    name: &str,
    choices: Vec<Choice>,
    enabled: bool,
) {
    let entries = entries(s, vec![(String::new(), choices)]);
    let id = next();
    let h = visual::icon_action(w, p, id, Icon::Ellipsis, name, enabled);
    s.actions.insert(id, Action::Menu(Some(h.root), entries));
}

/// The one action a form is for.
pub(super) fn primary(
    w: &mut World,
    p: Entity,
    s: &mut State,
    shown: &str,
    spoken: String,
    a: Action,
    enabled: bool,
) {
    push(w, p, s, ButtonVariant::Primary, shown, spoken, a, enabled);
}

/// A removal: quiet until pressed once, then asking in red.
#[allow(clippy::too_many_arguments)]
pub(super) fn removal(
    w: &mut World,
    p: Entity,
    s: &mut State,
    asking: bool,
    shown: &str,
    spoken: String,
    a: Action,
    enabled: bool,
) -> Entity {
    let variant = if asking {
        ButtonVariant::Destructive
    } else {
        ButtonVariant::Secondary
    };
    push(w, p, s, variant, shown, spoken, a, enabled)
}

/// A switch for `name`, at the trailing edge of its row.
pub(super) fn switch(
    w: &mut World,
    p: Entity,
    s: &mut State,
    name: &str,
    on: bool,
    a: Action,
    enabled: bool,
) {
    let id = next();
    let h = Switch::mount(w, p, UiId(id), name, on, enabled).unwrap();
    w.insert(h.root, SwitchAction(id));
    w.insert(h.root, Focusable);
    if let Some(sem) = w.get_mut::<Semantics>(h.root) {
        sem.description = if on { "On".into() } else { "Off".into() };
    }
    s.actions.insert(id, a);
}

/// An on/off setting: its name and hint, with a switch.
#[allow(clippy::too_many_arguments)]
pub(super) fn switch_row(
    w: &mut World,
    p: Entity,
    s: &mut State,
    name: &str,
    hint: &str,
    on: bool,
    a: Action,
    enabled: bool,
) {
    let side = row(w, p, name, hint);
    switch(w, side, s, name, on, a, enabled);
}

/// One thing a pop-up offers. A hint says what choosing it means.
pub(super) struct Choice {
    pub name: String,
    pub hint: String,
    pub action: Action,
    pub on: bool,
}

pub(super) fn offer(name: &str, hint: &str, action: Action, on: bool) -> Choice {
    Choice {
        name: name.into(),
        hint: hint.into(),
        action,
        on,
    }
}

/// Registers a pop-up's choices, under their headings.
pub(super) fn entries(s: &mut State, choices: Vec<(String, Vec<Choice>)>) -> Vec<MenuEntry> {
    let mut out = vec![];
    for (heading, choices) in choices {
        if !heading.is_empty() {
            out.push(MenuEntry::Group(heading));
        }
        for c in choices {
            let id = next();
            s.actions.insert(id, c.action);
            let mut item = MenuItem::new(id, c.name).checked(c.on);
            if !c.hint.is_empty() {
                item = item.shortcut(c.hint);
            }
            out.push(item.into());
        }
    }
    out
}

/// A pop-up button showing what is chosen now; pressing it opens the rest.
pub(super) fn popup(
    w: &mut World,
    p: Entity,
    s: &mut State,
    shown: &str,
    spoken: String,
    entries: Vec<MenuEntry>,
    enabled: bool,
) {
    let id = next();
    let root = popup_button(w, p, id, shown, spoken, enabled && !entries.is_empty());
    s.actions.insert(id, Action::Menu(Some(root), entries));
}

/// A button showing what is chosen, that sends `id` to open the rest.
pub(crate) fn popup_button(
    w: &mut World,
    p: Entity,
    id: u64,
    shown: &str,
    spoken: String,
    enabled: bool,
) -> Entity {
    let face = format!("{shown}  {}", Icon::ChevronDown.scalar());
    command(w, p, id, ButtonVariant::Secondary, &face, spoken, enabled)
}

/// Models by provider. A long catalog opens one provider at a time, since a
/// menu holds [`rndr_ui::menu::MAX_ENTRIES`].
pub(super) fn models(
    w: &World,
    s: &mut State,
    first: Vec<Choice>,
    current: Option<&(String, String)>,
    action: impl Fn(String, String) -> Action,
) -> Vec<MenuEntry> {
    const FIT: usize = 200;
    let mut by: Vec<(String, Vec<Choice>)> = vec![];
    let all = crate::workshops::settings_models(w);
    let long = all.len() > FIT;
    for (provider, model) in all {
        let on = current.is_some_and(|(p, m)| *p == provider && *m == model);
        let choice = offer(&model, "", action(provider.clone(), model.clone()), on);
        match by
            .iter_mut()
            .rev()
            .find(|(p, list)| *p == provider && list.len() < FIT)
        {
            Some((_, list)) => list.push(choice),
            None => by.push((provider, vec![choice])),
        }
    }
    let mut out = entries(s, vec![(String::new(), first)]);
    if !long {
        out.extend(entries(s, by));
        return out;
    }
    let providers = by
        .into_iter()
        .map(|(provider, list)| {
            let on = list.iter().any(|c| c.on);
            let count = format!("{} models", list.len());
            let inner = entries(s, vec![(provider.clone(), list)]);
            offer(&provider, &count, Action::Menu(None, inner), on)
        })
        .collect();
    out.extend(entries(s, vec![(String::new(), providers)]));
    out
}

/// A setting with a pop-up of choices.
#[allow(clippy::too_many_arguments)]
pub(super) fn pick_row(
    w: &mut World,
    p: Entity,
    s: &mut State,
    name: &str,
    hint: &str,
    shown: &str,
    choices: Vec<Choice>,
    enabled: bool,
) {
    let side = row(w, p, name, hint);
    let entries = entries(s, vec![(String::new(), choices)]);
    popup(
        w,
        side,
        s,
        shown,
        format!("{name}: {shown}"),
        entries,
        enabled,
    );
}

/// Two to four short choices side by side, the chosen one raised.
pub(super) fn segments(
    w: &mut World,
    p: Entity,
    s: &mut State,
    choices: Vec<(String, Action, bool)>,
    enabled: bool,
) {
    let track = hugging_well(w, p, 1.);
    for (name, a, on) in choices {
        let h = button(w, track, s, &name, a, enabled);
        centre(w, h);
        w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(26.);
        if on {
            mark(w, h.root);
        }
    }
}

/// A value between − and +.
#[allow(clippy::too_many_arguments)]
pub(super) fn steps(
    w: &mut World,
    p: Entity,
    s: &mut State,
    shown: &str,
    (less, less_name): (Option<Action>, String),
    (more, more_name): (Option<Action>, String),
    enabled: bool,
) {
    let track = hugging_well(w, p, 0.);
    w.insert(
        track,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    let step = |w: &mut World, s: &mut State, icon, a: Option<Action>, name: &str| {
        let id = next();
        visual::icon_action(w, track, id, icon, name, enabled && a.is_some());
        if let Some(a) = a {
            s.actions.insert(id, a);
        }
    };
    step(w, s, Icon::Minus, less, &less_name);
    let slot = panel(
        w,
        track,
        Layout {
            min_width: 64.,
            ..Layout::row()
        },
    );
    w.insert(slot, Align::center());
    let v = text(w, slot, shown, Typography::Label).unwrap();
    w.get_mut::<Layout>(v).unwrap().width = Size::Hug;
    step(w, s, Icon::Plus, more, &more_name);
}

/// A setting whose value steps up and down.
#[allow(clippy::too_many_arguments)]
pub(super) fn stepper(
    w: &mut World,
    p: Entity,
    s: &mut State,
    title: &str,
    hint: &str,
    shown: &str,
    less: Option<Action>,
    more: Option<Action>,
    enabled: bool,
) {
    let side = row(w, p, title, hint);
    let name = title.to_lowercase();
    steps(
        w,
        side,
        s,
        shown,
        (less, format!("Less {name}")),
        (more, format!("More {name}")),
        enabled,
    );
}

/// A row that opens what it holds beneath itself: its name, how that stands
/// now, and a chevron. Gives the column to fill when it is open.
pub(super) fn more(
    w: &mut World,
    p: Entity,
    s: &mut State,
    key: &'static str,
    title: &str,
    meta: &str,
) -> Option<Entity> {
    let open = s.open.contains(key);
    disclosure(
        w,
        p,
        s,
        title,
        title.into(),
        meta,
        None,
        open,
        Action::Toggle(key),
    );
    open.then(|| well(w, p))
}

/// The face of an opening row. `swatch` is a theme's colours.
#[allow(clippy::too_many_arguments)]
pub(super) fn disclosure(
    w: &mut World,
    p: Entity,
    s: &mut State,
    title: &str,
    spoken: String,
    meta: &str,
    swatch: Option<[Color; 3]>,
    open: bool,
    a: Action,
) {
    part(w, p);
    let h = button(w, p, s, title, a, true);
    w.remove::<visual::FitLabel>(h.root);
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(28.),
        ..Layout::column()
    };
    fill_layers(w, h.root);
    hide_label(w, h.label);
    if let Some(sem) = w.get_mut::<Semantics>(h.root) {
        sem.name = Some(spoken);
        sem.description = format!("{}. {meta}", if open { "Expanded" } else { "Collapsed" });
    }
    let line = panel(
        w,
        h.root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 8.,
            ..Layout::row()
        },
    );
    w.insert(
        line,
        Absolute {
            left: Some(0.),
            right: Some(0.),
            top: Some(0.),
            bottom: Some(0.),
        },
    );
    w.insert(
        line,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    w.insert(line, rndr_core::IgnorePointer);
    let name = label(w, line, title, Typography::Label);
    w.get_mut::<Label>(name).unwrap().overflow = TextOverflow::Ellipsis;
    if let Some(colors) = swatch {
        let strip = w.spawn((
            Layout {
                width: Size::Px(44.),
                height: Size::Px(18.),
                ..Layout::row()
            },
            Radius(5.),
            ClipRounded {
                corners: [5.; 4],
                feather: 0.,
            },
        ));
        set_parent(w, strip, line);
        for (i, color) in colors.into_iter().enumerate() {
            let block = w.spawn((
                Layout {
                    width: if i == 2 { Size::Px(12.) } else { Size::Fill },
                    height: Size::Fill,
                    ..Layout::row()
                },
                color,
            ));
            set_parent(w, block, strip);
        }
    }
    let chevron = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    for value in [meta.to_string(), chevron.scalar().to_string()] {
        if !value.is_empty() {
            let e = text(w, line, &value, Typography::Secondary).unwrap();
            w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
            faint(w, e);
        }
    }
}

/// How something stands, as a coloured dot and a word.
pub(crate) fn status(w: &mut World, p: Entity, value: &str, good: bool) {
    let dot = panel(
        w,
        p,
        Layout {
            width: Size::Px(7.),
            height: Size::Px(7.),
            ..Layout::row()
        },
    );
    w.insert(dot, Radius(4.));
    visual::plane(w, dot, if good { Token::HueGreen } else { Token::Quiet });
    let v = text(w, p, value, Typography::Secondary).unwrap();
    w.get_mut::<Layout>(v).unwrap().width = Size::Hug;
    if !good {
        faint(w, v);
    }
}

/// A one-line text field whose text is kept in `s.drafts` under `key`, so a
/// rebuild keeps what was typed. A secure one shows bullets.
#[allow(clippy::too_many_arguments)]
pub(super) fn field(
    w: &mut World,
    p: Entity,
    s: &mut State,
    key: &'static str,
    title: &str,
    hint: &str,
    placeholder: &str,
    secure: bool,
) {
    let side = row(w, p, title, hint);
    let value = s.drafts.get(key).cloned().unwrap_or_default();
    let e = input(w, side, title, &value, placeholder, secure);
    s.fields.push((key, e));
}

/// A one-line text field, spoken as `title`.
pub(crate) fn input(
    w: &mut World,
    side: Entity,
    title: &str,
    value: &str,
    placeholder: &str,
    secure: bool,
) -> Entity {
    let e = w.spawn((
        Layout {
            width: Size::Px(CONTROL),
            height: Size::Px(30.),
            ..Layout::column()
        },
        Label::new(value),
        TextField,
        Focusable,
        Placeholder::new(placeholder),
        Semantics {
            name: Some(title.into()),
            ..Default::default()
        },
    ));
    w.insert(
        e,
        LabelBox {
            inset_x: 10.,
            inset_y: 5.,
            min_height: 0.,
        },
    );
    let ink = w
        .resource::<rndr_ui::UiTheme>()
        .cloned()
        .unwrap_or_default()
        .typography(Typography::Label);
    w.insert(e, ink);
    set_parent(w, e, side);
    visual::plane(w, e, visual::raised());
    w.insert(e, Radius(7.));
    w.insert(
        e,
        Border {
            color: visual::color(w, visual::stroke()),
            width: 1.,
        },
    );
    if secure {
        w.insert(e, Secure);
    }
    e
}
