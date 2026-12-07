//! Settings layout: medousa-home's section list on the left, the chosen
//! section in a reading column on the right.
use super::*;
use crate::native_style as visual;
use medousa_types::ExternalProvider;
use rndr_ui::{Token, Typography, UiColor, UiStyle, text};

#[path = "settings_accounts_view.rs"]
mod accounts_view;
#[path = "settings_kit.rs"]
pub(crate) mod kit;
use accounts_view::{chatgpt_account, review_account, review_setup};
pub(super) use kit::SwitchAction;
use kit::*;

const TILE_W: f32 = 153.;
const TILE_H: f32 = 76.;
/// A look card and the miniature window inside it.
const LOOK_W: f32 = 206.;
const LOOK_H: f32 = 152.;
const SCENE_H: f32 = 100.;
/// An image effect tile and its thumbnail.
const EFFECT_W: f32 = 100.;
const EFFECT_H: f32 = 84.;
/// Package progress bar length.
const BAR: f32 = 320.;

pub(super) fn mount(w: &mut World, root: Entity) -> (Entity, Entity) {
    let nav = panel(
        w,
        root,
        Layout {
            width: Size::Px(232.),
            height: Size::Fill,
            gap: 2.,
            ..Layout::column()
        },
    );
    visual::navigation_frame(w, nav);
    w.insert(nav, Scroll::default());
    let scroll = panel(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            ..Layout::column()
        },
    );
    w.insert(scroll, Scroll::default());
    crate::ui::chrome::frame_body(w, scroll);
    w.insert(
        scroll,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    let body = panel(
        w,
        scroll,
        Layout {
            width: Size::Px(720.),
            height: Size::Hug,
            padding: 28.,
            gap: 20.,
            ..Layout::column()
        },
    );
    (nav, body)
}

fn label(w: &mut World, p: Entity, value: &str, kind: Typography) -> Entity {
    let e = text(w, p, value, kind).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    e
}

fn quiet(w: &mut World, p: Entity, value: &str) -> Entity {
    let e = label(w, p, value, Typography::Secondary);
    w.insert(
        e,
        UiStyle {
            foreground: Some(Token::Tertiary.into()),
            ..Default::default()
        },
    );
    e
}

fn button(
    w: &mut World,
    p: Entity,
    s: &mut State,
    name: &str,
    a: Action,
    enabled: bool,
) -> rndr_ui::controls::ControlHandle {
    let id = next();
    let h = visual::document_action(w, p, id, name, enabled);
    s.actions.insert(id, a);
    h
}

/// The chosen row or tile sits on the selected wash, face and border alike.
fn mark(w: &mut World, root: Entity) {
    if let Some(face) = visual::label_face(w, root) {
        visual::plane(w, face, Token::Selected);
        if let Some(border) = w.get::<Parent>(face).map(|p| p.entity)
            && border != root
        {
            visual::plane(w, border, Token::Selected);
        }
    }
    if let Some(sem) = w.get_mut::<Semantics>(root) {
        sem.description = "Selected".into();
    }
}

fn nav(w: &mut World, s: &mut State) {
    let nav = s.nav;
    let mut group = None;
    for section in Section::ALL {
        if group != Some(section.machine()) {
            group = Some(section.machine());
            let name = if section.machine() {
                "This Mac"
            } else {
                "Medousa"
            };
            if section.machine() {
                panel(
                    w,
                    nav,
                    Layout {
                        width: Size::Fill,
                        height: Size::Px(10.),
                        ..Layout::row()
                    },
                );
            }
            let h = label(w, nav, name, Typography::Secondary);
            visual::section_heading(w, h);
        }
        let h = button(w, nav, s, section.label(), Action::Section(section), true);
        w.remove::<visual::FitLabel>(h.root);
        w.get_mut::<Layout>(h.root).unwrap().width = Size::Fill;
        if let Some(b) = w.get_mut::<LabelBox>(h.label) {
            b.inset_x = 32.;
        }
        let glyph = text(
            w,
            h.root,
            &section.icon().scalar().to_string(),
            Typography::Label,
        )
        .unwrap();
        w.insert(
            glyph,
            Absolute {
                left: Some(10.),
                top: Some(8.),
                ..Default::default()
            },
        );
        w.insert(glyph, visual::IconSize(16.));
        w.insert(glyph, rndr_core::IgnorePointer);
        if section == s.section {
            mark(w, h.root);
        }
        if let Some(sem) = w.get_mut::<Semantics>(h.root) {
            sem.description = section.hint().into();
        }
    }
}

/// A theme tile: the theme's canvas, chrome and action colors over its name,
/// drawn on a quiet button that keeps focus, hover and activation.
fn tile(w: &mut World, p: Entity, s: &mut State, swatch: &crate::theme::Swatch, dark: bool) {
    let h = button(
        w,
        p,
        s,
        &swatch.label,
        Action::Theme(swatch.id.clone()),
        true,
    );
    w.remove::<visual::FitLabel>(h.root);
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Px(TILE_W),
        height: Size::Px(TILE_H),
        ..Layout::column()
    };
    // The name is drawn below; the label keeps only the accessible name.
    w.insert(
        h.label,
        UiStyle {
            foreground: Some(UiColor::Explicit(Color::rgba(0., 0., 0., 0.))),
            ..Default::default()
        },
    );
    // Every inner layer fills the tile, so hover and the selected wash cover
    // all of it rather than a strip at the top.
    let mut layers = children_of(w, h.root);
    while let Some(layer) = layers.pop() {
        if let Some(l) = w.get_mut::<Layout>(layer) {
            l.width = Size::Fill;
            l.height = Size::Fill;
        }
        layers.extend(children_of(w, layer));
    }
    if s.theme == swatch.id {
        mark(w, h.root);
    }
    let colors = if dark { swatch.dark } else { swatch.light };
    let strip = w.spawn((
        Layout {
            width: Size::Px(TILE_W - 20.),
            height: Size::Px(26.),
            gap: 0.,
            ..Layout::row()
        },
        Absolute {
            left: Some(10.),
            top: Some(10.),
            ..Default::default()
        },
        Radius(6.),
        Border {
            color: Color::rgba(0., 0., 0., 0.18),
            width: 1.,
        },
    ));
    set_parent(w, strip, h.root);
    for (i, color) in colors.into_iter().enumerate() {
        let block = w.spawn((
            Layout {
                width: if i == 2 { Size::Px(28.) } else { Size::Fill },
                height: Size::Fill,
                ..Layout::row()
            },
            color,
        ));
        set_parent(w, block, strip);
    }
    let name = text(w, h.root, &swatch.label, Typography::Secondary).unwrap();
    w.insert(
        name,
        Absolute {
            left: Some(10.),
            top: Some(44.),
            ..Default::default()
        },
    );
    w.insert(name, LabelBox::CONTENT);
}

/// A quiet hairline card around a disclosure, as medousa-home's.
fn card(w: &mut World, root: Entity) {
    visual::surface(w, root, visual::Surface::Card);
}

/// Fills every inner layer of a control so its hover and selected wash
/// cover the whole of it.
fn fill_layers(w: &mut World, root: Entity) {
    let mut layers = children_of(w, root);
    while let Some(layer) = layers.pop() {
        if let Some(l) = w.get_mut::<Layout>(layer) {
            l.width = Size::Fill;
            l.height = Size::Fill;
        }
        layers.extend(children_of(w, layer));
    }
}

/// Draws `value` at a fixed spot inside a control, as part of its face.
#[allow(clippy::too_many_arguments)]
fn pinned(
    w: &mut World,
    root: Entity,
    value: &str,
    kind: Typography,
    left: Option<f32>,
    right: Option<f32>,
    top: f32,
    width: Option<f32>,
    quiet_ink: bool,
) {
    let e = text(w, root, value, kind).unwrap();
    w.insert(
        e,
        Absolute {
            left,
            right,
            top: Some(top),
            ..Default::default()
        },
    );
    w.insert(e, LabelBox::CONTENT);
    let l = w.get_mut::<Layout>(e).unwrap();
    l.width = width.map_or(Size::Hug, Size::Px);
    if width.is_some() {
        w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    }
    if quiet_ink {
        w.insert(
            e,
            UiStyle {
                foreground: Some(Token::Tertiary.into()),
                ..Default::default()
            },
        );
    }
}

fn look(w: &mut World, s: &mut State, page: Entity) {
    let dark = w
        .resource::<rndr_ui::UiTheme>()
        .is_some_and(|t| t.appearance == rndr_ui::Appearance::Dark);
    let swatches = crate::theme::swatches();
    let current = swatches.iter().find(|t| t.id == s.theme);
    let (title, colors) = current.map_or((s.theme.clone(), None), |t| {
        (t.label.clone(), Some(if dark { t.dark } else { t.light }))
    });
    let body = group(
        w,
        page,
        "Look",
        "A look sets a theme, image effect and panel material together. Light and dark follow your system.",
    );
    looks(w, s, body);
    let open = s.open.contains("theme");
    let meta = if s.saving.is_some() {
        "Saving…"
    } else {
        &title
    };
    disclosure(
        w,
        body,
        s,
        "Theme",
        format!("Theme: {title}"),
        meta,
        colors,
        open,
        Action::Toggle("theme"),
    );
    if open {
        let grid = tiles(w, body);
        for swatch in &swatches {
            tile(w, grid, s, swatch, dark);
        }
    }
    shell_look(w, s, page);

    use crate::code::folders::Autosave;
    let body = group(w, page, "Files", "");
    let current = crate::shell_appearance::folder_autosave(w);
    let modes = [
        (
            Autosave::Off,
            "Off",
            "Files in plain folders save when you ask",
        ),
        (
            Autosave::Delay,
            "After a delay",
            "Files in plain folders save shortly after you stop typing",
        ),
        (
            Autosave::Focus,
            "When focus leaves",
            "Files in plain folders save when you move elsewhere",
        ),
    ];
    let (_, shown, hint) = modes.iter().find(|(m, ..)| *m == current).unwrap();
    let choices = modes
        .iter()
        .map(|(m, name, _)| offer(name, "", Action::Autosave(*m), *m == current))
        .collect();
    pick_row(w, body, s, "Autosave", hint, shown, choices, true);
    quiet(
        w,
        page,
        "Task activity, proofreading and everyday options are still in the original Medousa app.",
    );
}

/// Looks: each card is a live miniature of the app in that look, over the
/// person's own wallpaper when one is set, so choosing is seeing.
fn looks(w: &mut World, s: &mut State, body: Entity) {
    use crate::looks::{self, LOOKS};
    use crate::shell_appearance as shell;
    let Some(prefs) = w.resource::<shell::Appearance>().map(|a| a.prefs.clone()) else {
        return;
    };
    let grid = tiles(w, body);
    let mut chosen = false;
    let mut cards: Vec<(looks::Look, Option<usize>)> = LOOKS
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, l)| (l, Some(i)))
        .collect();
    if shell::has_wallpaper(w) {
        cards.push((looks::from_wallpaper(shell::wallpaper_hue(w)), None));
    }
    for (look, choice) in cards {
        let selected = !chosen && look.is(&s.theme, &prefs);
        chosen |= selected;
        look_card(w, grid, s, &look, &prefs, choice, selected);
    }
}

/// One look as a card: a miniature window (wallpaper under the look's
/// effect, navigation and content panels in its material and theme) over
/// the look's name.
fn look_card(
    w: &mut World,
    p: Entity,
    s: &mut State,
    look: &crate::looks::Look,
    prefs: &crate::shell_appearance::Preferences,
    choice: Option<usize>,
    selected: bool,
) {
    let h = button(w, p, s, look.label, Action::Look(choice), true);
    w.remove::<visual::FitLabel>(h.root);
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Px(LOOK_W),
        height: Size::Px(LOOK_H),
        ..Layout::column()
    };
    hide_label(w, h.label);
    fill_layers(w, h.root);
    if selected {
        mark(w, h.root);
    }
    if let Some(sem) = w.get_mut::<Semantics>(h.root) {
        let state = if selected { "Selected. " } else { "" };
        sem.description = format!("{state}{}", look.blurb);
    }
    let now = w.resource::<rndr_ui::UiTheme>().unwrap();
    let theme = crate::looks::theme(&look.theme, now.appearance, now.contrast);
    let width = LOOK_W - 16.;
    let scene = scene(w, h.root, &theme, (8., 8.), (width, SCENE_H), 7.);
    crate::shell_appearance::preview(
        w,
        scene,
        (width, SCENE_H),
        look.effect,
        &theme,
        look.fade,
        7.,
    );
    miniature(w, scene, &theme, &look.prefs(prefs));
    pinned(
        w,
        h.root,
        look.label,
        Typography::Label,
        Some(10.),
        None,
        SCENE_H + 14.,
        Some(LOOK_W - 20.),
        false,
    );
    pinned(
        w,
        h.root,
        look.blurb,
        Typography::Secondary,
        Some(10.),
        None,
        SCENE_H + 32.,
        Some(LOOK_W - 20.),
        true,
    );
}

/// A rounded window-shaped frame in `theme`'s canvas colour.
fn scene(
    w: &mut World,
    root: Entity,
    theme: &rndr_ui::UiTheme,
    (left, top): (f32, f32),
    (width, height): (f32, f32),
    radius: f32,
) -> Entity {
    let e = w.spawn((
        Layout {
            width: Size::Px(width),
            height: Size::Px(height),
            ..Layout::column()
        },
        Absolute {
            left: Some(left),
            top: Some(top),
            ..Default::default()
        },
        theme.color(Token::Canvas).with_alpha(1.),
        Radius(radius),
        ClipRounded {
            corners: [radius; 4],
            feather: 0.,
        },
        Border {
            color: Color::rgba(0., 0., 0., 0.18),
            width: 1.,
        },
    ));
    w.insert(e, rndr_core::IgnorePointer);
    set_parent(w, e, root);
    e
}

/// Navigation and content panels in `prefs`' material, drawn as the shell
/// would over the loaded wallpaper, with lines of text in the theme's inks.
fn miniature(
    w: &mut World,
    scene: Entity,
    theme: &rndr_ui::UiTheme,
    prefs: &crate::shell_appearance::Preferences,
) {
    use crate::shell_appearance as shell;
    let tint = theme.color(Token::Navigation);
    let recipes = shell::recipes_for(w, theme, prefs, tint);
    let pane = |w: &mut World, absolute: Absolute, width: Size| {
        let e = w.spawn((
            Layout {
                width,
                height: Size::Fill,
                padding: 7.,
                gap: 5.,
                ..Layout::column()
            },
            absolute,
            Radius(5.),
            UiStyle::default(),
        ));
        set_parent(w, e, scene);
        e
    };
    let nav = pane(
        w,
        Absolute {
            left: Some(6.),
            top: Some(6.),
            bottom: Some(6.),
            ..Default::default()
        },
        Size::Px(40.),
    );
    shell::apply_finish(
        w,
        nav,
        (recipes.shell, recipes.shell_alpha),
        recipes.strength,
        tint,
    );
    let content = pane(
        w,
        Absolute {
            left: Some(52.),
            top: Some(6.),
            right: Some(6.),
            bottom: Some(6.),
        },
        Size::Fill,
    );
    shell::apply_finish(
        w,
        content,
        (recipes.content, recipes.content_alpha),
        recipes.strength,
        theme.color(Token::Content),
    );
    let bar = |w: &mut World, parent: Entity, width: Size, color: Color| {
        let e = w.spawn((
            Layout {
                width,
                height: Size::Px(4.),
                ..Layout::row()
            },
            color,
            Radius(2.),
        ));
        set_parent(w, e, parent);
    };
    bar(w, nav, Size::Fill, theme.color(Token::Accent));
    for _ in 0..3 {
        bar(w, nav, Size::Fill, theme.color(Token::Quiet));
    }
    bar(w, content, Size::Px(64.), theme.color(Token::Text));
    bar(w, content, Size::Fill, theme.color(Token::Secondary));
    bar(w, content, Size::Px(90.), theme.color(Token::Secondary));
    // The composer: an inset resting on content, with the send action.
    let inset = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(16.),
            padding: 4.,
            ..Layout::row()
        },
        Absolute {
            left: Some(7.),
            right: Some(7.),
            bottom: Some(7.),
            ..Default::default()
        },
        theme.color(Token::Raised).with_alpha(recipes.inset),
        Radius(5.),
    ));
    set_parent(w, inset, content);
    w.insert(
        inset,
        Align {
            items: Items::Center,
            justify: Justify::End,
        },
    );
    let send = w.spawn((
        Layout {
            width: Size::Px(14.),
            height: Size::Px(8.),
            ..Layout::row()
        },
        theme.color(Token::Accent),
        Radius(4.),
    ));
    set_parent(w, send, inset);
}

/// An image effect as a thumbnail of the wallpaper under it, in the
/// current theme.
fn effect_tile(
    w: &mut World,
    p: Entity,
    s: &mut State,
    effect: crate::shell_appearance::Effect,
    selected: bool,
) {
    use crate::shell_appearance::Edit;
    let h = button(
        w,
        p,
        s,
        effect.label(),
        Action::Appearance(Edit::Effect(effect)),
        true,
    );
    w.remove::<visual::FitLabel>(h.root);
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Px(EFFECT_W),
        height: Size::Px(EFFECT_H),
        ..Layout::column()
    };
    hide_label(w, h.label);
    fill_layers(w, h.root);
    if selected {
        mark(w, h.root);
    }
    let theme = w.resource::<rndr_ui::UiTheme>().unwrap().clone();
    let size = (EFFECT_W - 12., 50.);
    let frame = scene(w, h.root, &theme, (6., 6.), size, 6.);
    crate::shell_appearance::preview(w, frame, size, effect, &theme, 0, 6.);
    pinned(
        w,
        h.root,
        effect.label(),
        Typography::Secondary,
        Some(8.),
        None,
        62.,
        Some(EFFECT_W - 16.),
        false,
    );
}

/// The control keeps its accessible name; the face draws its own text.
fn hide_label(w: &mut World, label: Entity) {
    w.insert(
        label,
        UiStyle {
            foreground: Some(UiColor::Explicit(Color::rgba(0., 0., 0., 0.))),
            ..Default::default()
        },
    );
}

fn shell_look(w: &mut World, s: &mut State, page: Entity) {
    use crate::shell_appearance::{self as shell, Adjustment, Edit, Effect, Finish};
    let Some(state) = w.resource::<shell::Appearance>() else {
        return;
    };
    let prefs = state.prefs.clone();
    let busy = state.loading();
    let notice = state.notice.clone();
    let file = prefs
        .wallpaper
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str());
    let body = group(
        w,
        page,
        "Wallpaper & material",
        "What sits behind the app, and how its panels are made. Saved on this device.",
    );
    if w.resource::<rndr_ui::UiTheme>()
        .is_some_and(|t| t.contrast == rndr_ui::Contrast::High)
    {
        quiet(
            w,
            body,
            "High contrast is using the theme background and solid panels.",
        );
    }
    let framed = file.is_some() && shell::has_wallpaper(w);
    if framed {
        let middle = panel(
            w,
            body,
            Layout {
                width: Size::Fill,
                ..Layout::column()
            },
        );
        w.insert(middle, Align::center());
        shell::framer(w, middle, (636., 290.));
        quiet(
            w,
            body,
            "Drag the image to choose what shows, or focus it and use the arrow keys.",
        );
        shell::slider(w, body, Adjustment::Zoom);
    }
    let side = row(w, body, "Wallpaper", file.unwrap_or("Theme background"));
    if framed {
        // Always offered: a drag moves the framing without redrawing here.
        act(
            w,
            side,
            s,
            "Reset framing",
            Action::Appearance(Edit::ResetFraming),
            true,
        );
    }
    if prefs.wallpaper.is_some() {
        named_button(
            w,
            side,
            s,
            "Remove",
            "Remove wallpaper".into(),
            Action::Appearance(Edit::Remove),
            true,
        );
    }
    let (shown, spoken) = if busy {
        ("Loading…", "Loading image…")
    } else {
        ("Choose…", "Choose image…")
    };
    named_button(
        w,
        side,
        s,
        shown,
        spoken.into(),
        Action::Appearance(Edit::Choose),
        !busy,
    );
    if !notice.is_empty() {
        quiet(w, body, &notice);
    }
    if prefs.wallpaper.is_some() {
        part(w, body);
        label(w, body, "Image effect", Typography::Label);
        let grid = tiles(w, body);
        for effect in Effect::ALL {
            effect_tile(w, grid, s, effect, effect == prefs.effect);
        }
        shell::slider(w, body, Adjustment::Fade);
    }
    let side = row(
        w,
        body,
        "Panel material",
        if shell::legibility_boosted(w) {
            "A little denser over this image so text stays readable"
        } else {
            "Sidebars, toolbars and cards"
        },
    );
    let finishes = [Finish::Solid, Finish::Frosted, Finish::Glass]
        .map(|f| {
            (
                f.label().to_string(),
                Action::Appearance(Edit::Finish(f)),
                f == prefs.finish,
            )
        })
        .into();
    segments(w, side, s, finishes, true);
    if prefs.finish != Finish::Solid {
        shell::slider(w, body, Adjustment::Strength);
    }
}
fn connection(w: &mut World, s: &mut State, page: Entity) {
    let reading = !s.reading.is_empty();
    let body = group(w, page, "Workshop", "");
    match s.workshop.clone() {
        Some(ws) => {
            fact(w, body, "Name", &ws.label);
            let kind = if ws.kind == "local" {
                "On this Mac".to_string()
            } else {
                format!("Remote ({})", ws.kind)
            };
            fact(w, body, "Where", &kind);
            fact(w, body, "Address", &ws.url);
            if let Some(dir) = ws.data_dir.filter(|d| !d.trim().is_empty()) {
                fact(w, body, "Files", &dir);
            }
        }
        None if reading => {
            quiet(w, body, "Reading…");
        }
        None => {
            quiet(w, body, "No active workshop is set up.");
        }
    }
    let body = group(w, page, "Engine", "");
    match s.health.clone() {
        Some(h) => {
            fact(w, body, "Status", &h.status);
            let build = if h.runtime.build_revision.trim().is_empty() {
                h.runtime.product_version.clone()
            } else {
                format!(
                    "{} ({})",
                    h.runtime.product_version, h.runtime.build_revision
                )
            };
            fact(w, body, "Version", &build);
            let detail = format!("{} tools · {}", h.tool_registry_count, h.backend);
            if let Some(body) = more(w, body, s, "engine-more", "Engine details", &detail) {
                if !h.active_profile_display_name.is_empty() {
                    fact(w, body, "Profile", &h.active_profile_display_name);
                }
                fact(w, body, "Tools", &h.tool_registry_count.to_string());
                if let Some(ms) = h.last_agent_turn_latency_ms {
                    fact(w, body, "Last reply", &format!("{ms} ms"));
                }
                fact(w, body, "Backend", &h.backend);
            }
        }
        None if reading => {
            quiet(w, body, "Checking the engine…");
        }
        None => {
            quiet(
                w,
                body,
                "The engine didn’t answer. Check that the workshop is running, then refresh.",
            );
        }
    }
    fact(w, body, "This app", env!("CARGO_PKG_VERSION"));
    if w.resource::<crate::workshops::Workshops>().is_some() {
        crate::workshops::mount(w, page);
    }
}

fn agent_section(w: &mut World, s: &mut State, page: Entity) {
    use super::agent::{self as a, Patch};
    let Some(defaults) = s.defaults.clone() else {
        quiet(
            w,
            page,
            if s.defaults_reading.is_some() {
                "Reading…"
            } else {
                "The engine didn’t answer. Check the workshop, then come back."
            },
        );
        return;
    };
    let stance = a::stance(&defaults);
    let depth = a::depth(&defaults);
    let stances = a::stances(&defaults);
    let main = a::role(&defaults, "main");
    let idle = s.patching.is_none();

    let body = group(
        w,
        page,
        "Answers",
        "Stance and how deep she goes. Saved for this workshop.",
    );
    let (name, hint) = stances
        .iter()
        .find(|(id, ..)| *id == stance)
        .map_or((stance.clone(), String::new()), |(_, n, h)| {
            (n.clone(), h.clone())
        });
    let choices = stances
        .iter()
        .map(|(id, name, hint)| {
            offer(
                name,
                hint,
                Action::Agent(Patch::Stance(id.clone())),
                *id == stance,
            )
        })
        .collect();
    pick_row(w, body, s, "Stance", &hint, &name, choices, idle);
    let (name, hint) = a::DEPTHS
        .iter()
        .find(|(id, ..)| *id == depth)
        .map_or((depth.as_str(), ""), |(_, n, h)| (n, h));
    let choices = a::DEPTHS
        .iter()
        .map(|(id, name, hint)| {
            offer(
                name,
                hint,
                Action::Agent(Patch::Depth((*id).into())),
                *id == depth,
            )
        })
        .collect();
    pick_row(w, body, s, "Depth", hint, name, choices, idle);

    let body = group(
        w,
        page,
        "Models & providers",
        "Who answers. The other roles follow it unless set apart.",
    );
    let shown = main
        .as_ref()
        .map_or("No model chosen".into(), |(_, m)| m.clone());
    let hint = match &main {
        _ if crate::workshops::settings_models(w).is_empty() => {
            "No models are available yet. Add a key under Provider keys."
        }
        Some((provider, _)) => provider,
        None => "",
    };
    let side = row(w, body, "Conversation model", hint);
    let list = models(w, s, vec![], main.as_ref(), |p, m| {
        Action::Agent(Patch::Model(p, m))
    });
    popup(
        w,
        side,
        s,
        &shown,
        format!("Conversation model: {shown}"),
        list,
        idle,
    );
    let roles: Vec<(&str, String)> = [
        ("vision", "Sees images"),
        ("imageGeneration", "Makes images"),
        ("stt", "Listens"),
    ]
    .into_iter()
    .map(|(key, name)| {
        (
            name,
            a::role(&defaults, key)
                .map_or("Same as conversation".into(), |(p, m)| format!("{m} · {p}")),
        )
    })
    .collect();
    let set_apart = roles
        .iter()
        .filter(|(_, v)| v != "Same as conversation")
        .count();
    let meta = match set_apart {
        0 => "All follow the conversation model".to_string(),
        1 => "1 set apart".into(),
        k => format!("{k} set apart"),
    };
    if let Some(body) = more(w, body, s, "roles", "Other roles", &meta) {
        for (name, value) in &roles {
            fact(w, body, name, value);
        }
    }
    fallback_models(w, s, body, &defaults, idle);
    let keys = match s.providers.as_ref().map(|r| r.keyed()) {
        Some(0) => "No keys yet".to_string(),
        Some(1) => "1 provider with a key".into(),
        Some(n) => format!("{n} providers with keys"),
        None if s.providers_reading.is_some() => "Reading…".into(),
        None => String::new(),
    };
    if let Some(body) = more(w, body, s, "providers", "Provider keys", &keys) {
        provider_keys(w, s, body);
    }
    agent_extras(w, s, page, &defaults, idle);
}

/// What answers when the conversation model can’t.
fn fallback_models(
    w: &mut World,
    s: &mut State,
    body: Entity,
    defaults: &serde_json::Value,
    idle: bool,
) {
    use super::agent as a;
    let fallbacks = a::fallbacks(defaults);
    let meta = match fallbacks.len() {
        0 => "None".to_string(),
        n => format!("{n} set"),
    };
    let Some(body) = more(w, body, s, "fallbacks", "Fallback models", &meta) else {
        return;
    };
    quiet(
        w,
        body,
        "Tried in order when the conversation model can’t answer.",
    );
    // A second fallback follows a first.
    for (i, title) in ["First fallback", "Second fallback"]
        .into_iter()
        .enumerate()
        .take(fallbacks.len() + 1)
    {
        let current = fallbacks.get(i);
        let (shown, hint) = current.map_or(("None", ""), |(p, m)| (m, p));
        let none = offer(
            "None",
            "",
            Action::Agent(a::Patch::Fallback(i, None)),
            current.is_none(),
        );
        let list = models(w, s, vec![none], current, |p, m| {
            Action::Agent(a::Patch::Fallback(i, Some((p, m))))
        });
        let side = row(w, body, title, hint);
        popup(w, side, s, shown, format!("{title}: {shown}"), list, idle);
    }
}

/// Coding runtime, stage routing, mode suggestions and
/// artifact cleanup, each behind its own disclosure.
fn agent_extras(
    w: &mut World,
    s: &mut State,
    page: Entity,
    defaults: &serde_json::Value,
    idle: bool,
) {
    use super::agent as a;
    let body = group(w, page, "How she works", "");
    // Coding runtime.
    let (preferred, coding_fallbacks) = a::coding(defaults);
    let all = a::coding_runtimes();
    let name = |id: &str| {
        all.iter()
            .find(|(i, _)| *i == id)
            .map_or(id.to_string(), |(_, l)| l.to_string())
    };
    if let Some(body) = more(w, body, s, "coding", "Coding runtime", &name(&preferred)) {
        quiet(
            w,
            body,
            "Chosen once for future coding assignments. A runtime you ask for in chat takes priority.",
        );
        let set = |p: &str, f: &[String]| {
            Action::Agent(a::Patch::Field("coding_runtime", a::coding_value(p, f)))
        };
        let choices = all
            .iter()
            .map(|(id, label_)| {
                let rest: Vec<String> = coding_fallbacks
                    .iter()
                    .filter(|f| f != id)
                    .cloned()
                    .collect();
                offer(label_, "", set(id, &rest), *id == preferred)
            })
            .collect();
        pick_row(
            w,
            body,
            s,
            "Preferred runtime",
            "",
            &name(&preferred),
            choices,
            idle,
        );
        let side = row(
            w,
            body,
            "Fallbacks",
            if coding_fallbacks.is_empty() {
                "None — Medousa reports the blocker if the preferred runtime is unavailable."
            } else {
                "Tried in order before work starts."
            },
        );
        let remaining = all
            .iter()
            .filter(|(id, _)| *id != preferred && !coding_fallbacks.iter().any(|f| f == id))
            .map(|(id, label_)| {
                let mut next = coding_fallbacks.clone();
                next.push(id.to_string());
                offer(label_, "", set(&preferred, &next), false)
            })
            .collect::<Vec<_>>();
        if !remaining.is_empty() {
            let list = entries(s, vec![(String::new(), remaining)]);
            popup(w, side, s, "Add", "Add fallback".into(), list, idle);
        }
        for (i, f) in coding_fallbacks.iter().enumerate() {
            let (line, col) = split_row(w, body);
            label(
                w,
                col,
                &format!("{}. {}", i + 1, name(f)),
                Typography::Label,
            );
            let mut up = coding_fallbacks.clone();
            let mut down = coding_fallbacks.clone();
            if i > 0 {
                up.swap(i, i - 1);
            }
            if i + 1 < coding_fallbacks.len() {
                down.swap(i, i + 1);
            }
            let without: Vec<String> = coding_fallbacks
                .iter()
                .filter(|x| *x != f)
                .cloned()
                .collect();
            for (glyph, spoken, next, can) in [
                (
                    Icon::ArrowUp,
                    format!("Move {} earlier", name(f)),
                    &up,
                    i > 0,
                ),
                (
                    Icon::ArrowDown,
                    format!("Move {} later", name(f)),
                    &down,
                    i + 1 < coding_fallbacks.len(),
                ),
                (
                    Icon::X,
                    format!("Remove {} fallback", name(f)),
                    &without,
                    true,
                ),
            ] {
                icon(
                    w,
                    line,
                    s,
                    glyph,
                    &spoken,
                    set(&preferred, next),
                    idle && can,
                );
            }
        }
    }

    // Stage routing.
    let stage_name = a::STAGES
        .iter()
        .find(|(k, _)| *k == s.stage)
        .map_or("Lead", |(_, n)| n);
    if let Some(body) = more(w, body, s, "stages", "Stage routing", stage_name) {
        quiet(
            w,
            body,
            "A stage is one step in how a turn is built. Pick one to set its model.",
        );
        match a::stage(defaults, s.stage) {
            None => {
                quiet(
                    w,
                    body,
                    "This workshop hasn’t set up stage routes yet; they appear once it has.",
                );
            }
            Some((provider, model, chain)) => {
                let choices = a::STAGES
                    .iter()
                    .map(|(key, n)| offer(n, "", Action::Stage(key), *key == s.stage))
                    .collect();
                pick_row(w, body, s, "Stage", "", stage_name, choices, true);
                s.drafts.entry("stage.provider").or_insert(provider);
                s.drafts.entry("stage.model").or_insert(model);
                s.drafts.entry("stage.chain").or_insert(chain.join(", "));
                field(
                    w,
                    body,
                    s,
                    "stage.provider",
                    "Provider",
                    "",
                    "openai",
                    false,
                );
                field(w, body, s, "stage.model", "Model", "", "", false);
                field(
                    w,
                    body,
                    s,
                    "stage.chain",
                    "Fallback chain",
                    "provider:model, separated by commas.",
                    "provider:model, …",
                    false,
                );
                save_row_stage(w, body, s, &format!("Save {stage_name} stage"), idle);
            }
        }
    }

    // Mode suggestions.
    let mode_meta = match &s.mode_policy {
        Some(Ok(p)) => match p.auto_accept {
            medousa_types::AgentModeAutoAccept::Never => "Ask me",
            medousa_types::AgentModeAutoAccept::Task => "Task-scoped only",
            medousa_types::AgentModeAutoAccept::All => "Accept all",
        }
        .to_string(),
        Some(Err(_)) => "Unavailable".into(),
        None => String::new(),
    };
    if let Some(body) = more(w, body, s, "modes", "Mode suggestions", &mode_meta) {
        match s.mode_policy.clone() {
            Some(Ok(policy)) => {
                use medousa_types::AgentModeAutoAccept as Auto;
                let free = s.mode_busy.is_none();
                let modes = [
                    (Auto::Never, "Never — ask me", "Every switch waits for you"),
                    (
                        Auto::Task,
                        "Task-scoped only",
                        "Accepts switches inside a task",
                    ),
                    (Auto::All, "All suggestions", "Accepts every switch"),
                ];
                let (_, shown, hint) = modes
                    .iter()
                    .find(|(auto, ..)| *auto == policy.auto_accept)
                    .unwrap();
                let choices = modes
                    .iter()
                    .map(|(auto, name, hint)| {
                        let mut next = policy.clone();
                        next.auto_accept = *auto;
                        let on = policy.auto_accept == *auto;
                        offer(name, hint, Action::ModePolicy(next), on)
                    })
                    .collect();
                pick_row(w, body, s, "Accept suggestions", hint, shown, choices, free);
                let secs = policy.proposal_ttl_seconds;
                let step = |dir: i64| {
                    super::runtime::preset(&MODE_TTLS, secs as i64, dir).map(|v| {
                        let mut next = policy.clone();
                        next.proposal_ttl_seconds = v as u64;
                        Action::ModePolicy(next)
                    })
                };
                stepper(
                    w,
                    body,
                    s,
                    "Suggestion expiry",
                    "5 seconds to 24 hours",
                    &duration(secs),
                    step(-1),
                    step(1),
                    free,
                );
            }
            Some(Err(_)) => {
                quiet(w, body, "Mode policy is unavailable on this workshop.");
            }
            None => {
                quiet(w, body, "Reading…");
            }
        }
    }

    // Artifacts.
    let art_meta = match &s.artifacts {
        Some(Ok(a)) if a.settings.enabled => format!("Kept {} days", a.settings.max_age_days),
        Some(Ok(_)) => "Kept until removed".into(),
        Some(Err(_)) => "Unavailable".into(),
        None => String::new(),
    };
    if let Some(body) = more(w, body, s, "artifacts", "Artifacts", &art_meta) {
        match s.artifacts.clone() {
            Some(Ok(status)) => {
                let st = status.settings;
                let free = s.artifacts_busy.is_none();
                switch_row(
                    w,
                    body,
                    s,
                    "Automatic cleanup",
                    "Removes old artifacts on a schedule",
                    st.enabled,
                    Action::Artifacts(!st.enabled, st.max_age_days, st.max_per_session),
                    free,
                );
                let days = |dir: i64| {
                    super::runtime::preset(&ARTIFACT_DAYS, st.max_age_days, dir)
                        .map(|v| Action::Artifacts(st.enabled, v, st.max_per_session))
                };
                stepper(
                    w,
                    body,
                    s,
                    "Keep for",
                    "Older artifacts are removed",
                    &format!("{} days", st.max_age_days),
                    days(-1),
                    days(1),
                    free,
                );
                let per = |dir: i64| {
                    super::runtime::preset(&ARTIFACT_PER_CHAT, st.max_per_session as i64, dir)
                        .map(|v| Action::Artifacts(st.enabled, st.max_age_days, v as usize))
                };
                stepper(
                    w,
                    body,
                    s,
                    "Per chat",
                    "Newest are kept",
                    &st.max_per_session.to_string(),
                    per(-1),
                    per(1),
                    free,
                );
                if let Some(summary) = status.last_run_summary {
                    quiet(w, body, &format!("Last cleanup: {summary}"));
                }
            }
            Some(Err(_)) => {
                quiet(w, body, "Artifact cleanup is unavailable on this workshop.");
            }
            None => {
                quiet(w, body, "Reading…");
            }
        }
    }
    if !s.extras_note.is_empty() {
        let note = s.extras_note.clone();
        label(w, body, &note, Typography::Label);
    }
}

/// Suggestion expiry steps, in seconds.
const MODE_TTLS: [i64; 9] = [5, 15, 30, 60, 300, 900, 3600, 21600, 86400];
const ARTIFACT_DAYS: [i64; 8] = [7, 14, 30, 60, 90, 180, 365, 730];
const ARTIFACT_PER_CHAT: [i64; 7] = [25, 50, 100, 200, 500, 1000, 2000];

fn duration(secs: u64) -> String {
    match secs {
        s if s >= 3600 && s % 3600 == 0 => format!("{} h", s / 3600),
        s if s >= 60 && s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// Each provider with its key and base URL; one opens at a time.
fn provider_keys(w: &mut World, s: &mut State, body: Entity) {
    let Some(read) = s.providers.clone() else {
        if !s.provider_note.is_empty() {
            let note = s.provider_note.clone();
            label(w, body, &note, Typography::Label);
        } else {
            quiet(w, body, "Reading provider keys…");
        }
        return;
    };
    quiet(
        w,
        body,
        "Keys are kept by the workshop’s engine and never shown again.",
    );
    let local = s.local();
    for e in super::providers::entries() {
        if e.id == super::providers::CUSTOM && !local {
            continue;
        }
        let name = super::providers::label(&e);
        let open = s.provider_open.as_deref() == Some(e.id.as_str());
        disclosure(
            w,
            body,
            s,
            &name,
            format!("{} {name}", if open { "Close" } else { "Edit" }),
            &read.summary(&e),
            None,
            open,
            Action::Provider(e.id.clone()),
        );
        if open {
            provider_form(w, s, body, &e, &read, &name);
        }
    }
    if !local {
        quiet(
            w,
            body,
            "A custom provider is set up on the workshop’s own machine.",
        );
    }
}

fn provider_form(
    w: &mut World,
    s: &mut State,
    body: Entity,
    e: &medousa_desktop_host::provider_catalog::ProviderCatalogEntry,
    read: &super::providers::Read,
    name: &str,
) {
    use super::providers as p;
    let form = well(w, body);
    quiet(w, form, &e.blurb);
    let custom = e.id == p::CUSTOM;
    if custom {
        field(
            w,
            form,
            s,
            "provider.id",
            "Provider id",
            "Genai adapter name sent at inference time.",
            "openai",
            false,
        );
    }
    if p::allows_base_url(e) {
        let hint = match e.id.as_str() {
            "ollama" => "Local Ollama, Ollama Cloud, or any OpenAI-compatible Ollama endpoint.",
            "medousa-local" => "Medousa Engine OpenAI-compatible endpoint on this device.",
            _ if custom => "Required — usually ends in /v1.",
            _ => "Override the default endpoint if needed.",
        };
        let placeholder = e.default_base_url.clone().unwrap_or("https://…".into());
        field(
            w,
            form,
            s,
            "provider.url",
            "API base URL",
            hint,
            &placeholder,
            false,
        );
    }
    let has_key = read.has_key(&read.key_kind(e));
    if p::allows_key(e) {
        let hint = match &e.key_hint {
            _ if custom => "Optional for local endpoints — required for most hosted APIs.".into(),
            Some(h) => format!("Example: {h}"),
            None => "Stored by this workshop.".into(),
        };
        let placeholder = if has_key {
            "Leave blank to keep the saved key".to_string()
        } else {
            e.key_hint.clone().unwrap_or("Paste key".into())
        };
        field(
            w,
            form,
            s,
            "provider.key",
            "API key",
            &hint,
            &placeholder,
            true,
        );
    }
    let idle = s.provider_busy.is_none();
    let side = actions(w, form);
    if p::allows_key(e) && has_key {
        let asking = s.provider_clear;
        if asking {
            named_button(
                w,
                side,
                s,
                "Cancel",
                format!("Keep {name} key"),
                Action::KeepProviderKey,
                true,
            );
        }
        let (shown, spoken) = if asking {
            ("Clear key?", format!("Confirm clearing {name} key"))
        } else {
            ("Clear key", format!("Clear {name} key"))
        };
        removal(
            w,
            side,
            s,
            asking,
            shown,
            spoken,
            Action::ClearProviderKey,
            idle,
        );
    }
    primary(
        w,
        side,
        s,
        if idle { "Save" } else { "Saving…" },
        format!("Save {name}"),
        Action::SaveProvider,
        idle,
    );
    if !s.provider_note.is_empty() {
        let note = s.provider_note.clone();
        label(w, form, &note, Typography::Label);
    }
}

fn accounts(w: &mut World, s: &mut State, body: Entity) {
    chatgpt_account(w, s, body);
    let Some(accounts) = s.accounts.clone() else {
        quiet(
            w,
            body,
            if s.accounts_reading.is_some() {
                "Loading accounts…"
            } else {
                ""
            },
        );
        return;
    };
    // GitHub keeps its card whether or not its package is here yet.
    if !accounts.providers.iter().any(|p| p.id == "github") {
        review_setup(w, s, body);
    }
    for provider in &accounts.providers {
        review_account(w, s, body, provider, &accounts.connections);
    }
    if !s.notice.is_empty() {
        let n = s.notice.clone();
        quiet(w, body, &n);
    }
}

fn agent_row(
    w: &mut World,
    s: &mut State,
    p: Entity,
    agents: &external::Agents,
    agent: &'static external::Agent,
) {
    use external::Status;
    let local = s.local();
    let status = agents.status(agent);
    let waiting = s
        .waiting
        .as_ref()
        .is_some_and(|x| x.account == agent.account);
    let busy = s
        .agent_busy
        .as_ref()
        .is_some_and(|(_, who)| who == agent.account);
    let idle = s.agent_busy.is_none();
    let note = if status == Status::Missing {
        if local && agent.managed {
            format!(
                "{} isn’t on this workshop. Install it with the vendor’s official installer.",
                agent.cli
            )
        } else {
            format!(
                "{} isn’t on this workshop. Install and set it up on the workshop host, then refresh.",
                agent.cli
            )
        }
    } else if waiting {
        "Finish signing in in the browser or terminal. This updates when the CLI reports you’re signed in.".into()
    } else if status == Status::SignedOut {
        agents.detail(agent)
    } else if agents.ready(agent) {
        external::use_hint(agent)
    } else {
        agent.hint.into()
    };
    let controls = row(w, p, agent.label, &note);
    let state = if waiting {
        "Waiting…"
    } else {
        match status {
            Status::Missing => "Not installed",
            Status::SignedIn => "Signed in",
            Status::SignedOut => "Signed out",
            Status::Unknown => "Installed",
        }
    };
    kit::status(w, controls, state, status == Status::SignedIn);
    let name = agent.label;
    if status == Status::Missing {
        if local && agent.managed {
            named_button(
                w,
                controls,
                s,
                if busy { "Installing…" } else { "Install" },
                format!("Install {name}"),
                Action::AgentInstall(agent.account),
                idle,
            );
        }
    } else if agents.ready(agent) {
        named_button(
            w,
            controls,
            s,
            "Open Chat",
            format!("Open Chat with {name}"),
            Action::OpenChat,
            true,
        );
        if local && let Some(out) = agent.sign_out {
            named_button(
                w,
                controls,
                s,
                out,
                format!("{out} {name}"),
                Action::AgentSignOut(agent.account),
                idle,
            );
        }
    } else if local && agent.managed {
        let verb = if waiting {
            "Waiting…"
        } else if busy {
            "Signing in…"
        } else {
            "Sign in"
        };
        named_button(
            w,
            controls,
            s,
            verb,
            format!("Sign in to {name}"),
            Action::AgentSignIn(agent.account),
            idle && !waiting,
        );
    }
}

fn external_agents(w: &mut World, s: &mut State, page: Entity) {
    quiet(
        w,
        page,
        "Connect independent agent runtimes and provider-hosted conversations. Their accounts stay separate from the Medousa Agent and its model providers.",
    );
    let Some(agents) = s.agents.clone() else {
        quiet(w, page, "Loading external agents…");
        return;
    };
    if !s.local() && s.started && s.reading.is_empty() {
        quiet(
            w,
            page,
            "This workshop runs on another machine. Set agents up on its host, then refresh here.",
        );
    }
    let body = group(w, page, "Coding agents", "");
    // Agents Medousa can set up, and any the workshop has, lead; the rest
    // wait behind a disclosure.
    let (lead, rest): (Vec<_>, Vec<_>) = external::AGENTS
        .iter()
        .partition(|a| a.managed || agents.status(a) != external::Status::Missing);
    for agent in lead {
        agent_row(w, s, body, &agents, agent);
    }
    if !rest.is_empty() {
        let meta = format!("{} not on this workshop", rest.len());
        if let Some(body) = more(w, body, s, "agents.more", "More agents", &meta) {
            for agent in rest {
                agent_row(w, s, body, &agents, agent);
            }
        }
    }
    if !s.agent_note.is_empty() {
        let n = s.agent_note.clone();
        label(w, body, &n, Typography::Secondary);
    }

    let body = group(w, page, "Connected conversations", "");
    if let Some((id, key)) = s.callback_key.clone() {
        label(
            w,
            body,
            "Save this callback key now. It is shown once.",
            Typography::Emphasis,
        );
        quiet(
            w,
            body,
            &format!(
                "The agent VM sends authenticated events to /v1/external-conversations/{id}/events with x-medousa-bridge-key and a paired workshop credential."
            ),
        );
        let k = label(w, body, &key, Typography::Label);
        w.insert(
            k,
            TextStyle {
                family: "monospace".into(),
                ..Default::default()
            },
        );
        let side = actions(w, body);
        act(w, side, s, "Copy key", Action::CopyCallbackKey, true);
        act(w, side, s, "Done", Action::DismissCallbackKey, true);
    }
    if let Some(e) = &agents.conversations_error {
        quiet(w, body, &format!("Couldn’t load conversations: {e}"));
    }
    let meta = match agents.conversations.len() {
        0 => "None yet".to_string(),
        1 => "1 connected".to_string(),
        n => format!("{n} connected"),
    };
    let Some(body) = more(
        w,
        body,
        s,
        "conversations",
        "Muse, Instinct, Dots & Grok",
        &meta,
    ) else {
        return;
    };
    let idle = s.agent_busy.is_none();
    for (provider, title, what) in external::PROVIDERS {
        let list = agents.of(provider);
        let what = if list.is_empty() {
            format!("{what} · none connected")
        } else {
            what.to_string()
        };
        let side = row(w, body, title, &what);
        let form = s.conv_form.clone().filter(|f| f.provider == provider);
        if form.is_none() {
            named_button(
                w,
                side,
                s,
                if provider == ExternalProvider::GrokBot {
                    "Add bot"
                } else {
                    "Add session"
                },
                format!("Add {title}"),
                Action::ConversationAdd(provider),
                true,
            );
        }
        for c in list {
            let side = row(w, body, &c.label, &external::place(c));
            if provider == ExternalProvider::GrokBot {
                named_button(
                    w,
                    side,
                    s,
                    "Rotate key",
                    format!("Rotate callback key for {}", c.label),
                    Action::ConversationRotate(c.id.clone()),
                    idle,
                );
            }
            let asking = s.conversation_confirm.as_deref() == Some(c.id.as_str());
            let (shown, verb) = if asking {
                act(w, side, s, "Cancel", Action::CancelRemove, true);
                ("Remove?", "Confirm removal of")
            } else {
                ("Remove", "Remove")
            };
            removal(
                w,
                side,
                s,
                asking,
                shown,
                format!("{verb} {}", c.label),
                Action::ConversationRemove(c.id.clone()),
                idle,
            );
        }
        if let Some(form) = form {
            conversation_form(w, s, body, &form, title);
        }
    }
}

/// Adds one conversation, after medousa-home's: Grok and Dots take their
/// details; Muse and Instinct go through the linked WhatsApp.
fn conversation_form(
    w: &mut World,
    s: &mut State,
    body: Entity,
    form: &super::external::ConvForm,
    title: &str,
) {
    let p = well(w, body);
    let grok = form.provider == ExternalProvider::GrokBot;
    field(
        w,
        p,
        s,
        "conv.label",
        if grok { "Bot label" } else { "Session name" },
        "",
        "",
        false,
    );
    match form.provider {
        ExternalProvider::Dots => {
            quiet(
                w,
                p,
                "Add your dot and the Medousa Slack app to a dedicated channel. The outgoing user token must belong to the dot’s owner and have chat:write access. The Slack adapter is set up under Sharing → Channels.",
            );
            field(
                w,
                p,
                s,
                "conv.target",
                "Slack channel ID",
                "",
                "C0123456789",
                false,
            );
            field(
                w,
                p,
                s,
                "conv.dot_user",
                "Dot Slack member or bot ID",
                "",
                "U0123456789",
                false,
            );
            field(
                w,
                p,
                s,
                "conv.slack_token",
                "Your Slack user token",
                "",
                "xoxp-…",
                true,
            );
        }
        ExternalProvider::GrokBot => {
            field(w, p, s, "conv.target", "Bot name", "", "", false);
            field(
                w,
                p,
                s,
                "conv.webhook_url",
                "Webhook POST URL",
                "",
                "https://…",
                false,
            );
            field(w, p, s, "conv.webhook_key", "Webhook key", "", "", true);
        }
        _ => whatsapp_part(w, s, p, form),
    }
    let row = actions(w, p);
    let saving = form.saving.is_some();
    let ready = form.provider != ExternalProvider::Muse
        || form
            .discovery
            .as_ref()
            .is_some_and(|d| d.observed_chat_jid.is_some());
    named_button(
        w,
        row,
        s,
        "Cancel",
        format!("Cancel adding {title}"),
        Action::ConversationCancel,
        !saving,
    );
    primary(
        w,
        row,
        s,
        if saving { "Connecting…" } else { "Connect" },
        format!("Connect {title}"),
        Action::ConversationSave,
        !saving && ready,
    );
    if !form.note.is_empty() {
        let note = form.note.clone();
        label(w, p, &note, Typography::Label);
    }
}

/// The linked WhatsApp for Muse and Instinct: its pairing QR or state, then
/// Instinct's number or Muse's chat discovery.
fn whatsapp_part(w: &mut World, s: &mut State, p: Entity, form: &super::external::ConvForm) {
    use medousa_types::ExternalWhatsAppPairingState as Wa;
    let local = s.local();
    quiet(
        w,
        p,
        &format!(
            "Uses the WhatsApp adapter from Packages, set up under Sharing → Channels with deliver bind 127.0.0.1:7423. {}",
            if local {
                "Medousa starts it when you add a session."
            } else {
                "Start the adapter on the workshop machine."
            }
        ),
    );
    match form
        .pairing
        .as_ref()
        .map(|r| (&r.pairing, &r.adapter_error))
    {
        Some((Ok(pairing), adapter_error)) => {
            match (pairing.state, &pairing.qr) {
                (Wa::QrReady, Some((qw, qh, rgba))) => {
                    if s.wa_loaded != s.wa_image {
                        let _ = rndr_render::load_rgba(w, s.wa_image, *qw, *qh, rgba.clone());
                        s.wa_loaded = s.wa_image;
                    }
                    let mat = w.spawn((
                        Layout {
                            width: Size::Px(244.),
                            height: Size::Px(244.),
                            padding: 12.,
                            ..Layout::column()
                        },
                        Color::rgba(1., 1., 1., 1.),
                        Radius(14.),
                    ));
                    set_parent(w, mat, p);
                    let image = w.spawn((
                        Layout {
                            width: Size::Px(220.),
                            height: Size::Px(220.),
                            ..Layout::column()
                        },
                        ImageView::new(s.wa_image),
                        Semantics {
                            name: Some("WhatsApp Linked Devices pairing QR".into()),
                            ..Default::default()
                        },
                    ));
                    set_parent(w, image, mat);
                    quiet(
                        w,
                        p,
                        "On your phone: WhatsApp → Settings → Linked Devices → Link a Device, then scan this. It refreshes when it expires.",
                    );
                }
                (Wa::Connected, _) => {
                    label(
                        w,
                        p,
                        if form.provider == ExternalProvider::Muse {
                            "WhatsApp linked. Find the Muse chat below."
                        } else {
                            "WhatsApp linked. Enter Instinct’s international number below."
                        },
                        Typography::Label,
                    );
                }
                (Wa::LoggedOut, _) => {
                    label(
                        w,
                        p,
                        "WhatsApp signed out. Save WhatsApp again under Sharing → Channels to restart the adapter and get a new QR.",
                        Typography::Label,
                    );
                }
                _ => {
                    quiet(
                        w,
                        p,
                        "Waiting for the workshop’s WhatsApp pairing QR. If WhatsApp is already linked and this stays blank, update the WhatsApp adapter in Packages and restart it.",
                    );
                }
            }
            if let Some(e) = adapter_error {
                label(
                    w,
                    p,
                    &format!("The WhatsApp adapter couldn’t start: {e}"),
                    Typography::Label,
                );
            }
        }
        Some((Err(e), _)) => {
            quiet(w, p, &format!("Pairing status unavailable: {e}"));
        }
        None => {
            quiet(w, p, "Checking WhatsApp…");
        }
    }
    if form.provider == ExternalProvider::Instinct {
        field(
            w,
            p,
            s,
            "conv.target",
            "Instinct WhatsApp phone number",
            "Include the country code.",
            "+1 555 123 4567",
            false,
        );
        return;
    }
    let row = actions(w, p);
    let looking = form.discovery_reading.is_none();
    act(
        w,
        row,
        s,
        if form.discovery.is_some() {
            "Restart discovery"
        } else {
            "Find Muse chat"
        },
        Action::MuseFind,
        looking,
    );
    if let Some(d) = form.discovery.clone() {
        if d.observed_chat_jid.is_none() {
            act(w, row, s, "Check for code", Action::MuseCheck, looking);
        }
        let code = label(w, p, &d.challenge, Typography::Emphasis);
        w.insert(
            code,
            TextStyle {
                family: "monospace".into(),
                ..Default::default()
            },
        );
        quiet(
            w,
            p,
            &format!(
                "Send this code in your Muse chat on WhatsApp: {}",
                d.challenge
            ),
        );
        quiet(
            w,
            p,
            if d.observed_chat_jid.is_some() {
                "Chat ID observed. This does not verify delivery to Muse."
            } else {
                "Waiting for the linked adapter to see your code. Discovery expires after five minutes."
            },
        );
    }
}

fn mcp(w: &mut World, s: &mut State, page: Entity) {
    let Some(status) = s.mcp.clone() else {
        if s.mcp_reading.is_some() {
            quiet(w, page, "Checking the gateway…");
        }
        return;
    };
    let idle = s.mcp_busy.is_none();
    let body = group(
        w,
        page,
        "Gateway",
        "Medousa reaches tools through the gateway, which this Mac runs for a local workshop.",
    );
    let mut parts = vec![];
    if let Some(n) = status.connected_servers {
        parts.push(format!("{n} connected"));
    }
    if let Some(n) = status.catalog_entries {
        parts.push(format!("{n} tools"));
    }
    let hint = if s.mcp_busy.is_some_and(|(_, restart)| restart) {
        "Restarting… this can take a few seconds.".to_string()
    } else if !status.reachable {
        status.message.clone()
    } else if s.mcp_restart_needed {
        "Restart the gateway to apply your changes.".into()
    } else if !status.local {
        "This workshop manages its own MCP servers.".into()
    } else {
        parts.join(" · ")
    };
    let side = row(w, body, "MCP gateway", &hint);
    let state = if status.reachable {
        "Running"
    } else {
        "Not running"
    };
    kit::status(w, side, state, status.reachable);
    if status.local {
        let (shown, spoken) = if status.reachable {
            ("Restart", "Restart gateway")
        } else {
            ("Start", "Start gateway")
        };
        named_button(w, side, s, shown, spoken.into(), Action::McpRestart, idle);
    }
    if let Some(body) = more(
        w,
        body,
        s,
        "mcp-advanced",
        "Advanced",
        "Address, config and log",
    ) {
        fact(w, body, "Gateway", &status.gateway_url);
        if !status.config_path.is_empty() {
            fact(w, body, "Config", &status.config_path);
        }
        if status.local {
            fact(
                w,
                body,
                "Log",
                &medousa_desktop_host::mcp::log_path().display().to_string(),
            );
        }
    }

    let body = group(
        w,
        page,
        "Your servers",
        if status.local {
            "Turn a server or one of its tools on or off. Discovery hints teach Medousa the words you’d use to ask for a tool."
        } else {
            ""
        },
    );
    if status.servers.is_empty() {
        quiet(w, body, "No servers yet.");
    }
    for server in &status.servers {
        mcp_server(w, s, body, server, status.local, idle);
    }
    if status.local {
        match s.mcp_form.clone() {
            Some(form) => mcp_form(w, s, body, &form),
            None => {
                let side = actions(w, body);
                named_button(
                    w,
                    side,
                    s,
                    "Add server…",
                    "Add a server".into(),
                    Action::McpAdd,
                    idle,
                );
            }
        }
    }
}

/// One server: how it stands, a switch, its tools, and the rest in a menu.
fn mcp_server(
    w: &mut World,
    s: &mut State,
    body: Entity,
    server: &medousa_desktop_host::mcp::Server,
    local: bool,
    idle: bool,
) {
    let title = &server.title;
    let state = match (server.enabled, server.connected) {
        (false, _) => "Off".to_string(),
        (true, true) => format!("Connected · {} tools", server.tool_count),
        (true, false) => "Not connected".to_string(),
    };
    let oauth = s.mcp_oauth.get(&server.id).cloned();
    let state = match &oauth {
        Some(o) if o.connected => format!("{state} · Signed in"),
        _ => state,
    };
    let side = row(w, body, title, &format!("{} · {state}", server.id));
    // Sign-in runs through the engine, wherever the workshop is.
    let signing = s.mcp_signin.is_some();
    let mut choices = vec![];
    if let Some(o) = oauth {
        if o.connected {
            choices.push(offer(
                "Sign out",
                "",
                Action::McpSignOut(server.id.clone()),
                false,
            ));
        } else {
            named_button(
                w,
                side,
                s,
                "Sign in",
                format!("Sign in to {title}"),
                Action::McpSignIn(server.id.clone()),
                !signing,
            );
        }
    }
    let tools_open = s.mcp_tools_open.as_deref() == Some(server.id.as_str());
    if local {
        named_button(
            w,
            side,
            s,
            if tools_open { "Hide tools" } else { "Tools" },
            format!("Tools for {title}"),
            Action::McpTools(server.id.clone()),
            true,
        );
        choices.push(offer("Edit", "", Action::McpEdit(server.id.clone()), false));
        choices.push(offer(
            "Remove…",
            "",
            Action::McpRemove(server.id.clone()),
            false,
        ));
    }
    if !choices.is_empty() {
        overflow(
            w,
            side,
            s,
            &format!("Options for {title}"),
            choices,
            idle && !signing,
        );
    }
    if !local {
        return;
    }
    switch(
        w,
        side,
        s,
        title,
        server.enabled,
        Action::McpEnable(server.id.clone(), !server.enabled),
        idle,
    );
    if s.mcp_confirm.as_deref() == Some(server.id.as_str()) {
        let side = actions(w, body);
        quiet(w, side, &format!("Remove {title} and its settings?"));
        named_button(
            w,
            side,
            s,
            "Cancel",
            format!("Keep {title}"),
            Action::CancelRemove,
            true,
        );
        removal(
            w,
            side,
            s,
            true,
            "Remove",
            format!("Remove {title}"),
            Action::McpRemove(server.id.clone()),
            idle,
        );
    }
    if tools_open {
        mcp_tools(w, s, body, &server.id, idle);
    }
}

/// One server's tools: each on or off, with its discovery hints.
fn mcp_tools(w: &mut World, s: &mut State, body: Entity, server: &str, idle: bool) {
    let p = well(w, body);
    let Some((tools, note)) = s.mcp_tools.clone() else {
        quiet(w, p, "Loading tools…");
        return;
    };
    if !note.is_empty() {
        quiet(w, p, &note);
    }
    if tools.is_empty() {
        quiet(
            w,
            p,
            "No tools are visible yet. Connect this server, then look again.",
        );
        return;
    }
    for tool in tools {
        let mut meta = tool.name.clone();
        if tool.enabled && !tool.available {
            meta.push_str(" · Unavailable");
        }
        if !tool.hints.is_empty() {
            meta.push_str(&format!(" · {}", tool.hints.join(", ")));
        }
        let side = row(w, p, &tool.title, &meta);
        let editing = s.mcp_hint_tool.as_deref() == Some(tool.name.as_str());
        named_button(
            w,
            side,
            s,
            if editing { "Close" } else { "Hints" },
            format!("Hints for {}", tool.title),
            Action::McpHints(tool.name.clone()),
            idle,
        );
        switch(
            w,
            side,
            s,
            &tool.title,
            tool.enabled,
            Action::McpTool(server.to_string(), tool.name.clone(), !tool.enabled),
            idle,
        );
        if editing {
            field(
                w,
                p,
                s,
                "mcp.hints",
                "Discovery hints",
                "Words you’d use to ask for this tool, separated by commas.",
                "open a file, read notes",
                false,
            );
            let side = actions(w, p);
            primary(
                w,
                side,
                s,
                "Save & restart",
                format!("Save hints for {}", tool.title),
                Action::McpSaveHints,
                idle,
            );
        }
    }
}

/// Adds or edits one server: how it is reached, then saves and restarts.
fn mcp_form(w: &mut World, s: &mut State, body: Entity, form: &super::McpForm) {
    use medousa_desktop_host::mcp::Transport;
    let p = well(w, body);
    match &form.editing {
        Some(id) => {
            label(w, p, &format!("Edit {id}"), Typography::Emphasis);
        }
        None => {
            label(w, p, "Add a server", Typography::Emphasis);
            field(
                w,
                p,
                s,
                "mcp.id",
                "Server id",
                "Letters, numbers, hyphens and underscores.",
                "files",
                false,
            );
        }
    }
    if form.loading.is_some() {
        quiet(w, p, "Reading…");
        return;
    }
    field(w, p, s, "mcp.title", "Title", "", "Files", false);
    let ways = [
        (Transport::Stdio, "Local command", "Runs on this Mac"),
        (Transport::Http, "HTTP", "Streamable HTTP endpoint"),
        (Transport::Sse, "SSE", "Server-sent events endpoint"),
    ];
    let hint = ways
        .iter()
        .find(|(t, ..)| *t == form.transport)
        .map_or("", |x| x.2);
    let side = row(w, p, "Connection", hint);
    let ways = ways
        .map(|(t, name, _)| (name.into(), Action::McpTransport(t), form.transport == t))
        .into();
    segments(w, side, s, ways, true);
    match form.transport {
        Transport::Stdio => {
            field(
                w,
                p,
                s,
                "mcp.command",
                "Command",
                "The program to start.",
                "npx",
                false,
            );
            field(
                w,
                p,
                s,
                "mcp.args",
                "Arguments",
                "Separated by spaces.",
                "-y @modelcontextprotocol/server-filesystem /Users/you",
                false,
            );
        }
        Transport::Http | Transport::Sse => {
            field(
                w,
                p,
                s,
                "mcp.url",
                "URL",
                "",
                "https://mcp.example.com/mcp",
                false,
            );
            let hint = match (form.forget_token, form.has_token) {
                (true, _) => "Forgotten when you save",
                (false, true) => "Kept on this Mac — paste again only to replace",
                (false, false) => "Optional",
            };
            field(w, p, s, "mcp.token", "Bearer token", hint, "", true);
            if form.has_token {
                switch_row(
                    w,
                    p,
                    s,
                    "Forget saved token",
                    "Clears it when you save, unless a new one is pasted",
                    form.forget_token,
                    Action::McpForgetToken,
                    true,
                );
            }
        }
    }
    let row = actions(w, p);
    let saving = form.saving.is_some();
    named_button(
        w,
        row,
        s,
        "Cancel",
        "Cancel server".into(),
        Action::McpCancel,
        !saving,
    );
    primary(
        w,
        row,
        s,
        if saving {
            "Saving…"
        } else {
            "Save & restart"
        },
        "Save server".into(),
        Action::McpSave,
        s.mcp_busy.is_none(),
    );
    if !form.note.is_empty() {
        let note = form.note.clone();
        label(w, p, &note, Typography::Label);
    }
}

/// A picker over one runtime field.
#[allow(clippy::too_many_arguments)]
fn runtime_pick(
    w: &mut World,
    p: Entity,
    s: &mut State,
    d: &serde_json::Value,
    pick: &super::runtime::Pick,
    title: &str,
    meta: Option<&str>,
    idle: bool,
) {
    use super::agent::Patch;
    let (chosen, name, hint) = *pick.chosen(d);
    let choices = pick
        .choices
        .iter()
        .map(|(id, name, hint)| {
            let a = Action::Agent(Patch::Field(pick.key, (*id).into()));
            offer(name, hint, a, *id == chosen)
        })
        .collect();
    pick_row(w, p, s, title, meta.unwrap_or(hint), name, choices, idle);
}

/// A Save button for the stage routing form.
fn save_row_stage(w: &mut World, p: Entity, s: &mut State, spoken: &str, enabled: bool) {
    let row = actions(w, p);
    primary(w, row, s, "Save", spoken.into(), Action::SaveStage, enabled);
}

/// A Save button for a runtime list field, under its text field.
#[allow(clippy::too_many_arguments)]
fn save_row(
    w: &mut World,
    p: Entity,
    s: &mut State,
    spoken: &str,
    key: &'static str,
    draft: &'static str,
    enabled: bool,
) {
    let row = actions(w, p);
    primary(
        w,
        row,
        s,
        "Save",
        spoken.into(),
        Action::SaveList(key, draft),
        enabled,
    );
}

fn runtime_flag(
    w: &mut World,
    p: Entity,
    s: &mut State,
    d: &serde_json::Value,
    flag: &super::runtime::Flag,
    idle: bool,
) {
    let on = flag.on(d);
    switch_row(
        w,
        p,
        s,
        flag.label,
        flag.hint,
        on,
        Action::Agent(super::agent::Patch::Field(flag.key, (!on).into())),
        idle,
    );
}

fn runtime_num(
    w: &mut World,
    p: Entity,
    s: &mut State,
    d: &serde_json::Value,
    num: &super::runtime::Num,
    idle: bool,
) {
    let step = |dir| {
        num.stepped(d, dir)
            .map(|v| Action::Agent(super::agent::Patch::Field(num.key, v)))
    };
    let side = row(w, p, num.label, num.hint);
    steps(
        w,
        side,
        s,
        &num.shown(d),
        (step(-1), format!("Lower {}", num.label)),
        (step(1), format!("Raise {}", num.label)),
        idle,
    );
}

fn runtime_section(w: &mut World, s: &mut State, page: Entity) {
    use super::runtime as r;
    let Some(d) = s.defaults.clone() else {
        quiet(
            w,
            page,
            if s.defaults_reading.is_some() {
                "Reading…"
            } else {
                "The engine didn’t answer. Check the workshop, then come back."
            },
        );
        return;
    };
    let idle = s.patching.is_none();

    let body = group(w, page, "Reach", "How she uses tools on a turn.");
    runtime_pick(w, body, s, &d, &r::POSTURE, "Tool posture", None, idle);
    runtime_pick(w, body, s, &d, &r::SPECIALIST, "Specialists", None, idle);
    runtime_pick(
        w,
        body,
        s,
        &d,
        &r::WEB_SEARCH,
        "Web search",
        Some("Preferred provider when she looks things up"),
        idle,
    );
    runtime_flag(w, body, s, &d, &r::SEARCH_FALLBACKS, idle);
    runtime_num(w, body, s, &d, &r::TOOL_ROUNDS, idle);
    let modules = r::list(&d, "allowed_modules");
    if let Some(body) = more(
        w,
        body,
        s,
        "runtime.tools",
        "Allowed tools",
        if modules.is_empty() {
            "Full catalog"
        } else {
            "Custom list"
        },
    ) {
        s.drafts.entry("rt.modules").or_insert(modules.join(", "));
        field(
            w,
            body,
            s,
            "rt.modules",
            "Module names",
            "Tools she can call, separated by commas.",
            "websearch.search, fetch.url",
            false,
        );
        if modules.is_empty() {
            quiet(
                w,
                body,
                "Empty list means the full tool catalog is allowed.",
            );
        }
        save_row(
            w,
            body,
            s,
            "Save allowed tools",
            "allowed_modules",
            "rt.modules",
            idle,
        );
    }

    let body = group(
        w,
        page,
        "Shell",
        "Process sandbox — locked down until you open it.",
    );
    runtime_flag(w, body, s, &d, &r::SHELL_TOOLS, idle);
    if s.shell_confirm {
        label(
            w,
            body,
            "No binaries are allowed-listed, so any command basename inside the jail can run. Turn agent shell tools on anyway?",
            Typography::Label,
        );
        let side = actions(w, body);
        act(w, side, s, "Keep off", Action::KeepShellOff, true);
        removal(
            w,
            side,
            s,
            true,
            "Turn on anyway",
            "Turn on anyway".into(),
            Action::Agent(super::agent::Patch::Field(r::SHELL_TOOLS.key, true.into())),
            idle,
        );
    } else if r::shell_unguarded(&d) {
        quiet(
            w,
            body,
            "Agents are unlocked with an empty binary allowlist — list trusted tools under Allowlists.",
        );
    }
    runtime_flag(w, body, s, &d, &r::SHELL_NETWORK, idle);
    runtime_num(w, body, s, &d, &r::SHELL_TIMEOUT, idle);
    runtime_num(w, body, s, &d, &r::SHELL_OUTPUT, idle);
    let binaries = r::list(&d, "shell_allowed_binaries");
    let roots = r::list(&d, "shell_writable_roots");
    if let Some(body) = more(
        w,
        body,
        s,
        "runtime.allowlists",
        "Allowlists",
        if binaries.is_empty() {
            "Any basename"
        } else {
            "Custom binaries"
        },
    ) {
        s.drafts.entry("rt.binaries").or_insert(binaries.join(", "));
        s.drafts.entry("rt.roots").or_insert(roots.join(", "));
        field(
            w,
            body,
            s,
            "rt.binaries",
            "Allowed binaries",
            "Command basenames, separated by commas.",
            "git, ls, rg",
            false,
        );
        save_row(
            w,
            body,
            s,
            "Save allowed binaries",
            "shell_allowed_binaries",
            "rt.binaries",
            idle,
        );
        field(
            w,
            body,
            s,
            "rt.roots",
            "Writable roots",
            "Absolute paths, separated by commas.",
            "/Users/you/projects",
            false,
        );
        save_row(
            w,
            body,
            s,
            "Save writable roots",
            "shell_writable_roots",
            "rt.roots",
            idle,
        );
    }

    let body = group(
        w,
        page,
        "Engine",
        "Diagnostics and where working memory lives.",
    );
    runtime_flag(w, body, s, &d, &r::THINKING, idle);
    runtime_flag(w, body, s, &d, &r::TELEMETRY, idle);
    runtime_num(w, body, s, &d, &r::THINKING_LINES, idle);
    runtime_pick(w, body, s, &d, &r::BACKEND, "Host store", None, idle);
    if let Some(body) = more(
        w,
        body,
        s,
        "runtime.budgets",
        "Tool budgets",
        "Helpers, follow-ups, restricted mode",
    ) {
        quiet(
            w,
            body,
            "Refine helper turns, follow-ups, and restricted mode. Per-turn cap is above.",
        );
        for num in &r::BUDGETS {
            runtime_num(w, body, s, &d, num, idle);
        }
    }
    if let Some(body) = more(
        w,
        body,
        s,
        "runtime.quality",
        "Quality",
        "Retries and verifier floors",
    ) {
        for num in &r::QUALITY {
            runtime_num(w, body, s, &d, num, idle);
        }
    }
    let env = d["env_overrides"].as_str().unwrap_or_default();
    let env_lines = env.lines().filter(|l| !l.trim().is_empty()).count();
    if let Some(body) = more(
        w,
        body,
        s,
        "runtime.env",
        "Host env overrides",
        &match env_lines {
            0 => "None".to_string(),
            1 => "1 variable".into(),
            k => format!("{k} variables"),
        },
    ) {
        quiet(
            w,
            body,
            "Applied when a turn starts. Values may be secrets, so only names are shown; adding a name again replaces its value.",
        );
        for name in r::env_names(env) {
            let (line, col) = split_row(w, body);
            label(w, col, &name, Typography::Label);
            let asking = s.env_confirm.as_deref() == Some(name.as_str());
            let (shown, verb) = if asking {
                named_button(
                    w,
                    line,
                    s,
                    "Cancel",
                    format!("Keep {name}"),
                    Action::KeepEnv,
                    true,
                );
                ("Remove?", "Confirm removal of")
            } else {
                ("Remove", "Remove")
            };
            removal(
                w,
                line,
                s,
                asking,
                shown,
                format!("{verb} {name}"),
                Action::EnvRemove(name.clone()),
                idle,
            );
        }
        field(
            w,
            body,
            s,
            "rt.env.name",
            "Variable name",
            "",
            "API_TIMEOUT",
            false,
        );
        field(w, body, s, "rt.env.value", "Value", "", "value", true);
        let row = actions(w, body);
        named_button(
            w,
            row,
            s,
            "Add variable",
            "Add variable".into(),
            Action::EnvAdd,
            idle,
        );
        if !s.env_note.is_empty() {
            let note = s.env_note.clone();
            label(w, body, &note, Typography::Label);
        }
    }
    let body = group(w, page, "Workshop", "");
    runtime_more(w, s, body);
    computer_and_activity(w, s, body);
}

/// Computer readiness and world activity: both only read.
fn computer_and_activity(w: &mut World, s: &mut State, body: Entity) {
    use super::world as wd;
    let meta = match &s.computer {
        Some(Ok(d)) if d.is_empty() => "No drivers".to_string(),
        Some(Ok(d)) if d.len() == 1 => wd::control(&d[0]).to_string(),
        Some(Ok(d)) => format!("{} drivers", d.len()),
        Some(Err(_)) => "Unavailable".into(),
        None => String::new(),
    };
    if let Some(body) = more(w, body, s, "runtime.computer", "Computer control", &meta) {
        quiet(
            w,
            body,
            "What each computer driver may do on this workshop’s machine. Checking never asks the system for a permission.",
        );
        match s.computer.clone() {
            Some(Ok(drivers)) if drivers.is_empty() => {
                quiet(
                    w,
                    body,
                    "No computer drivers are registered on this workshop.",
                );
            }
            Some(Ok(drivers)) => {
                for d in drivers {
                    label(w, body, &wd::driver_name(&d), Typography::Emphasis);
                    if let Err(e) = &d.preflight {
                        quiet(w, body, &format!("Couldn’t check this driver: {e}"));
                        continue;
                    }
                    quiet(w, body, wd::control(&d));
                    for (id, name, ready) in wd::PERMISSIONS {
                        let (state, hint) = wd::permission(&d, id, ready);
                        let side = row(w, body, name, &hint);
                        let v = label(w, side, state, Typography::Label);
                        w.get_mut::<Layout>(v).unwrap().width = Size::Hug;
                    }
                }
                quiet(
                    w,
                    body,
                    "Watching the computer live, and picking a paired workshop to run it, are still in the original Medousa app.",
                );
            }
            Some(Err(e)) => {
                let e = e.clone();
                quiet(w, body, &super::sharing::missing_or(&e, "Computer control"));
            }
            None => {
                quiet(w, body, "Checking…");
            }
        }
    }

    let meta = match &s.world {
        Some(Ok(items)) if items.is_empty() => "Nothing yet".to_string(),
        Some(Ok(items)) => format!("{} recent", items.len()),
        Some(Err(_)) => "Unavailable".into(),
        None => String::new(),
    };
    if let Some(body) = more(w, body, s, "runtime.activity", "World activity", &meta) {
        quiet(
            w,
            body,
            "Authority, outcomes, recovery and promoted evidence from browser and computer worlds, newest first.",
        );
        match s.world.clone() {
            Some(Ok(items)) => {
                let evidence = items.iter().filter(|i| i.evidence).count();
                let filters = [
                    (false, format!("All {}", items.len())),
                    (true, format!("Evidence {evidence}")),
                ]
                .map(|(only, name)| (name, Action::WorldFilter(only), s.world_evidence == only))
                .into();
                segments(w, body, s, filters, true);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                let shown: Vec<_> = items
                    .iter()
                    .filter(|i| !s.world_evidence || i.evidence)
                    .collect();
                if shown.is_empty() {
                    quiet(
                        w,
                        body,
                        if s.world_evidence {
                            "No sensitive or failed activity was promoted in this page."
                        } else {
                            "No governed browser or computer activity yet."
                        },
                    );
                }
                for item in shown {
                    let (summary, meta) = wd::lines(&item.event);
                    let mut title = wd::title(&item.event);
                    if item.evidence {
                        title.push_str(" · Evidence");
                    }
                    let side = row(w, body, &title, &format!("{summary}\n{meta}"));
                    let v = quiet(w, side, &wd::when(item.event.recorded_at_ms, now));
                    w.get_mut::<Layout>(v).unwrap().width = Size::Hug;
                }
            }
            Some(Err(e)) => {
                let e = e.clone();
                quiet(w, body, &super::sharing::missing_or(&e, "World activity"));
            }
            None => {
                quiet(w, body, "Reading the workshop ledger…");
            }
        }
    }
}

/// Worker capacity and Versions.
fn runtime_more(w: &mut World, s: &mut State, body: Entity) {
    use super::runtime::LANES;
    let meta = match (&s.workers_draft, &s.workers) {
        (Some(d), _) => format!("{}/{} reserved", d.reserved(), d.max_in_flight),
        (None, Some(Err(_))) => "Unavailable".into(),
        _ => String::new(),
    };
    if let Some(body) = more(w, body, s, "runtime.workers", "Worker capacity", &meta) {
        match (s.workers_draft, &s.workers) {
            (Some(d), _) => {
                quiet(
                    w,
                    body,
                    "Queue concurrency and preferred lane shares. Idle lanes lend capacity automatically.",
                );
                let free = s.workers_busy.is_none();
                let step = |field: &'static str, delta: i64| {
                    let next = d.stepped(field, delta);
                    (next != d).then_some(Action::WorkerStep(field, delta))
                };
                stepper(
                    w,
                    body,
                    s,
                    "Global capacity",
                    &format!(
                        "{} flexible after lane shares",
                        d.max_in_flight.saturating_sub(d.reserved())
                    ),
                    &d.max_in_flight.to_string(),
                    step("max_in_flight", -1),
                    step("max_in_flight", 1),
                    free,
                );
                for (field, name, hint) in LANES {
                    stepper(
                        w,
                        body,
                        s,
                        name,
                        hint,
                        &d.get(field).to_string(),
                        step(field, -1),
                        step(field, 1),
                        free,
                    );
                }
                let changed = s
                    .workers
                    .as_ref()
                    .is_some_and(|w| w.as_ref().ok() != Some(&d));
                let row = actions(w, body);
                primary(
                    w,
                    row,
                    s,
                    if free { "Save" } else { "Saving…" },
                    "Save worker capacity".into(),
                    Action::SaveWorkers,
                    free && changed,
                );
                if !s.workers_note.is_empty() {
                    let note = s.workers_note.clone();
                    label(w, body, &note, Typography::Label);
                }
            }
            (None, Some(Err(e))) => {
                let e = e.clone();
                quiet(w, body, &super::sharing::missing_or(&e, "Worker capacity"));
            }
            _ => {
                quiet(w, body, "Reading…");
            }
        }
    }

    let (on, meta) = match &s.versions {
        Some(Ok((detect, status))) => {
            let on = status["enabled"].as_bool().unwrap_or(false);
            let meta = if !on {
                "Off — normal note conflict checks only".to_string()
            } else if !detect["available"].as_bool().unwrap_or(false) {
                "On — Git not available yet".into()
            } else if !status["isRepo"].as_bool().unwrap_or(false) {
                "On — ready to start versioning".into()
            } else {
                let branch = status["branch"].as_str().unwrap_or("detached");
                let dirty = match status["dirtyCount"].as_u64().unwrap_or(0) {
                    0 => "clean".to_string(),
                    n => format!("{n} changed"),
                };
                format!("On · {branch} · {dirty}")
            };
            (Some(on), meta)
        }
        Some(Err(e)) => (None, super::sharing::missing_or(e, "Versions")),
        None => (None, String::new()),
    };
    if let Some(body) = more(w, body, s, "runtime.versions", "Versions", &meta) {
        quiet(
            w,
            body,
            "Optional vault history — named snapshots on the workshop’s machine.",
        );
        match on {
            Some(on) => {
                switch_row(
                    w,
                    body,
                    s,
                    "Vault versioning",
                    &meta,
                    on,
                    Action::Versions(!on),
                    s.versions_busy.is_none(),
                );
                if let Some(Ok((detect, _))) = &s.versions
                    && on
                {
                    let line = if detect["available"].as_bool().unwrap_or(false) {
                        format!(
                            "Found {}{}",
                            detect["version"].as_str().unwrap_or("Git"),
                            detect["path"]
                                .as_str()
                                .map(|p| format!(" at {p}"))
                                .unwrap_or_default()
                        )
                    } else {
                        format!(
                            "Git is not available yet. {}",
                            detect["platformHint"].as_str().unwrap_or_default()
                        )
                    };
                    quiet(w, body, &line);
                }
            }
            None if s.versions_busy.is_some() => {
                quiet(w, body, "Reading…");
            }
            None => {
                quiet(w, body, &meta);
            }
        }
    }
}

/// The pairing QR, its short code and countdown, and what to do with it.
fn pairing_qr(w: &mut World, s: &mut State, body: Entity) {
    use super::sharing as sh;
    let Some(qr) = s.qr.clone() else {
        quiet(
            w,
            body,
            if s.qr_reading.is_some() {
                "Generating QR…"
            } else {
                "The pairing QR isn’t ready yet. Press Refresh to try again."
            },
        );
        return;
    };
    let column = panel(
        w,
        body,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 6.,
            ..Layout::column()
        },
    );
    w.insert(
        column,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    if s.qr_loaded != s.qr_image {
        let _ = rndr_render::load_rgba(w, s.qr_image, qr.width, qr.height, qr.rgba.clone());
        s.qr_loaded = s.qr_image;
    }
    // A white mat keeps the code scannable in a dark theme.
    let mat = w.spawn((
        Layout {
            width: Size::Px(200.),
            height: Size::Px(200.),
            padding: 12.,
            ..Layout::column()
        },
        Color::rgba(1., 1., 1., 1.),
        Radius(14.),
    ));
    set_parent(w, mat, column);
    let image = w.spawn((
        Layout {
            width: Size::Px(176.),
            height: Size::Px(176.),
            ..Layout::column()
        },
        ImageView::new(s.qr_image),
        Semantics {
            name: Some("QR code for phone pairing".into()),
            ..Default::default()
        },
    ));
    set_parent(w, image, mat);
    // Short lines hug their text so they sit centred under the code.
    let centred = |w: &mut World, value: &str, kind: Typography, faint: bool| {
        let e = text(w, column, value, kind).unwrap();
        w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
        if faint {
            w.insert(
                e,
                UiStyle {
                    foreground: Some(Token::Tertiary.into()),
                    ..Default::default()
                },
            );
        }
    };
    centred(w, &sh::short_code(&qr.short_code), Typography::Title, false);
    centred(
        w,
        "Short code fallback if the camera can’t scan",
        Typography::Secondary,
        true,
    );
    let secs = sh::seconds_left(qr.expires_at);
    if secs > 0 {
        centred(
            w,
            &format!("Refreshes in {}", sh::countdown(secs)),
            Typography::Secondary,
            true,
        );
    }
    quiet(
        w,
        column,
        "Open Medousa on your phone on the same Wi‑Fi and scan this code — or enter the short code manually. Off-LAN? Copy the link and paste it in the app.",
    );
    let row = actions(w, column);
    let idle = s.sharing_busy.is_none();
    act(w, row, s, "Copy link", Action::CopyInvite, true);
    act(w, row, s, "Rotate invite", Action::RotateInvite, idle);
}

fn sharing_section(w: &mut World, s: &mut State, page: Entity) {
    let shared_on = s.shared.as_ref().is_some_and(|m| m.shared());
    let idle = s.sharing_busy.is_none();
    if s.sharing_reading.is_some() && s.shared.is_none() && s.devices.is_none() {
        quiet(w, page, "Reading…");
    }

    let body = group(
        w,
        page,
        "Shared",
        "Team seats on this brain — vault stays shared.",
    );
    let meta = match &s.shared {
        _ if !s.shared_note.is_empty() => s.shared_note.clone(),
        Some(m) if m.shared() => format!("Seats via Phone invites · admin {}", m.root_profile_id),
        _ => "Personal hats stay as today".into(),
    };
    switch_row(
        w,
        body,
        s,
        "Shared mode",
        &meta,
        shared_on,
        Action::SharedMode(!shared_on),
        idle && s.shared.is_some(),
    );

    let body = group(
        w,
        page,
        "Phone",
        "Pair as a second portal on the same Wi‑Fi.",
    );
    let open = s.open.contains("pair.qr");
    let side = row(w, body, "Pairing QR", "Same Wi‑Fi — generated when you ask");
    named_button(
        w,
        side,
        s,
        if open { "Hide" } else { "Show" },
        if open {
            "Hide pairing QR".into()
        } else {
            "Show pairing QR".into()
        },
        Action::PairingQr,
        true,
    );
    if open {
        pairing_qr(w, s, body);
    }
    match &s.devices {
        Some(devices) if devices.is_empty() => {
            quiet(w, body, "No phones paired yet.");
        }
        Some(devices) => {
            for d in devices.clone() {
                let side = row(w, body, &d.phone_name, &super::sharing::device_meta(&d));
                let asking = s.device_confirm.as_deref() == Some(d.pairing_id.as_str());
                let (shown, verb) = if asking {
                    named_button(
                        w,
                        side,
                        s,
                        "Cancel",
                        format!("Keep {}", d.phone_name),
                        Action::CancelDeviceRemove,
                        true,
                    );
                    ("Remove?", "Confirm removal of")
                } else {
                    ("Remove", "Remove")
                };
                removal(
                    w,
                    side,
                    s,
                    asking,
                    shown,
                    format!("{verb} {}", d.phone_name),
                    Action::DeviceRemove(d.pairing_id.clone()),
                    idle,
                );
            }
        }
        None => {}
    }

    let body = group(
        w,
        page,
        "Nearby",
        "Wi‑Fi reachability, peers, and canvas backups.",
    );
    match &s.lan {
        Some(Ok(lan)) => {
            let (on, message) = (lan.enabled, lan.message.clone());
            switch_row(
                w,
                body,
                s,
                "LAN pairing",
                &format!("{message} Changing this restarts the engine."),
                on,
                Action::LanPairing(!on),
                idle,
            );
        }
        Some(Err(e)) => {
            let e = e.clone();
            fact(w, body, "LAN pairing", &format!("Not available here: {e}"));
        }
        None if !s.local() && s.reading.is_empty() => {
            quiet(
                w,
                body,
                "This workshop runs on another machine; its LAN pairing is set there.",
            );
        }
        None => {}
    }
    let side = row(
        w,
        body,
        "Peers & trusted workshops",
        "Connect workshops, invite devices and set trust on the Peers screen",
    );
    named_button(
        w,
        side,
        s,
        "Open",
        "Open Peers".into(),
        Action::OpenPeers,
        true,
    );
    quiet(
        w,
        body,
        "Canvas backups are still managed in the original Medousa app.",
    );

    channels_part(w, s, page);
    if !s.sharing_note.is_empty() {
        let note = s.sharing_note.clone();
        label(w, page, &note, Typography::Label);
    }
}

/// Channels: how many are ready, then each with its form when opened.
fn channels_part(w: &mut World, s: &mut State, page: Entity) {
    let body = group(
        w,
        page,
        "Channels",
        "Messaging doors — reach Medousa from Telegram, Discord, Slack and WhatsApp.",
    );
    if !s.local() {
        if s.reading.is_empty() {
            quiet(
                w,
                body,
                "This workshop runs on another machine; its channels are set up there.",
            );
        }
        return;
    }
    match s.channels.clone() {
        Some(summary) => {
            quiet(
                w,
                body,
                &format!(
                    "{} of {} ready",
                    channels::ready(&summary),
                    channels::CHANNELS.len()
                ),
            );
            for c in &channels::CHANNELS {
                channel(w, s, body, c, &summary);
            }
        }
        None if s.channels_reading.is_some() => {
            quiet(w, body, "Reading channels…");
        }
        None => {}
    }
    if let Some(("", note)) = &s.channel_note {
        let note = note.clone();
        label(w, body, &note, Typography::Label);
    }
}

fn channel(
    w: &mut World,
    s: &mut State,
    body: Entity,
    c: &'static channels::Meta,
    summary: &medousa_desktop_host::channels::Summary,
) {
    use medousa_desktop_host::channels::Status;
    let status = summary.status(c.id);
    let open = s.open.contains(channels::open_key(c.id));
    let verb = match (open, status) {
        (true, _) => "Close",
        (false, Status::NeedsSetup) => "Set up",
        (false, _) => "Edit",
    };
    disclosure(
        w,
        body,
        s,
        c.name,
        format!("{verb} {}", c.name),
        &format!("{} · {}", c.description, channels::status_label(status)),
        None,
        open,
        Action::Channel(c.id),
    );
    if !open {
        return;
    }
    let form = well(w, body);
    quiet(w, form, c.tagline);
    label(
        w,
        form,
        if c.id == "whatsapp" {
            "Bridge setup"
        } else {
            "Connect"
        },
        Typography::Emphasis,
    );
    quiet(w, form, c.blurb);
    if let Some((url, name)) = c.guide {
        let row = actions(w, form);
        act(w, row, s, name, Action::OpenGuide(url), true);
    }
    for t in c.tokens {
        let kept = channels::token_set(summary, t.key);
        let forgetting = s.forget.contains(t.key);
        let hint = match (forgetting, kept) {
            (true, _) => "Forgotten when you save",
            (false, true) => "Kept on this Mac — paste again only to replace",
            (false, false) => "Waiting for a token",
        };
        field(w, form, s, t.key, t.title, hint, t.placeholder, true);
        if kept {
            switch_row(
                w,
                form,
                s,
                &format!("Forget saved {}", t.title.to_lowercase()),
                "Clears it when you save, unless a new one is pasted",
                forgetting,
                Action::ForgetToken(t.key),
                true,
            );
        }
    }
    let (who, copy) = match c.id {
        "telegram" => (
            "Who may reach her",
            "After the token is live, message the bot /whoami and paste your numeric ID — only you get in.",
        ),
        "discord" => (
            "How she’s called",
            "The character before commands in your servers.",
        ),
        "slack" => (
            "Who may reach her",
            "Socket Mode only listens to the Slack users you list here.",
        ),
        _ => ("", ""),
    };
    match c.id {
        "telegram" | "discord" | "slack" => {
            part(w, form);
            label(w, form, who, Typography::Emphasis);
            quiet(w, form, copy);
        }
        _ => {}
    }
    match c.id {
        "telegram" => field(
            w,
            form,
            s,
            "telegram.users",
            "Your Telegram user ID",
            "From /whoami — separate more with commas",
            "123456789",
            false,
        ),
        "discord" => field(
            w,
            form,
            s,
            "discord.prefix",
            "Command prefix",
            "",
            "!",
            false,
        ),
        "slack" => field(
            w,
            form,
            s,
            "slack.users",
            "Allowed Slack user IDs",
            "Comma-separated",
            "U0123ABCD",
            false,
        ),
        _ => {
            field(
                w,
                form,
                s,
                "whatsapp.bind",
                "Deliver bind",
                "Where the bridge listens",
                "127.0.0.1:7423",
                false,
            );
            field(
                w,
                form,
                s,
                "whatsapp.users",
                "Allowed JIDs",
                "Who may message her — comma-separated",
                "user@s.whatsapp.net",
                false,
            );
            part(w, form);
            label(w, form, "Bridge extras", Typography::Emphasis);
            quiet(
                w,
                form,
                "Optional overrides — most bridges never need these.",
            );
            field(
                w,
                form,
                s,
                "whatsapp.url",
                "Deliver URL",
                "Optional",
                "",
                false,
            );
            field(
                w,
                form,
                s,
                "whatsapp.db",
                "Session DB path",
                "Optional",
                "",
                false,
            );
        }
    }
    if let Some(form) = more(
        w,
        form,
        s,
        channels::advanced_key(c.id),
        "Advanced",
        "Heartbeat nudges and delivery targets",
    ) {
        let on = s.heartbeat.get(c.id).copied().unwrap_or(false);
        let (where_, key, title, placeholder) = match c.id {
            "telegram" => (
                "On configured chats",
                "telegram.chats",
                "Heartbeat chat IDs",
                "-1001234567890",
            ),
            "discord" => (
                "On configured channels",
                "discord.channels",
                "Heartbeat channel IDs",
                "",
            ),
            "slack" => (
                "On configured channels",
                "slack.channels",
                "Heartbeat channel IDs",
                "",
            ),
            _ => (
                "On configured chats",
                "whatsapp.jids",
                "Heartbeat chat JIDs",
                "",
            ),
        };
        switch_row(
            w,
            form,
            s,
            "Heartbeat nudges",
            where_,
            on,
            Action::ChannelHeartbeat(c.id, !on),
            true,
        );
        field(
            w,
            form,
            s,
            key,
            title,
            "Comma-separated",
            placeholder,
            false,
        );
    }
    let busy = s.channel_busy.is_some();
    let saving = s.channel_busy.is_some_and(|(_, id)| id == c.id);
    let row = actions(w, form);
    primary(
        w,
        row,
        s,
        if saving {
            "Saving…"
        } else {
            "Save & connect"
        },
        format!("Save {}", c.name),
        Action::SaveChannel(c.id),
        !busy,
    );
    if let Some((id, note)) = &s.channel_note
        && *id == c.id
    {
        let note = note.clone();
        label(w, form, &note, Typography::Label);
    }
}

fn bar(w: &mut World, p: Entity, percent: f32) {
    let track = panel(
        w,
        p,
        Layout {
            width: Size::Px(BAR),
            height: Size::Px(4.),
            ..Layout::row()
        },
    );
    visual::plane(w, track, Token::ControlHover);
    w.insert(track, Radius(2.));
    let fill = panel(
        w,
        track,
        Layout {
            width: Size::Px((percent.clamp(2., 100.) / 100. * BAR).round()),
            height: Size::Fill,
            ..Layout::row()
        },
    );
    visual::plane(w, fill, Token::Accent);
    w.insert(fill, Radius(2.));
}

fn packages(w: &mut World, s: &mut State, page: Entity) {
    let Some(catalog) = s.packages.clone() else {
        if s.listing.is_some() {
            quiet(w, page, "Loading catalog…");
        }
        return;
    };
    let busy = s.busy.clone();
    let progress = s.progress.lock().unwrap().clone();
    let body = group(
        w,
        page,
        "Optional capabilities",
        "Medousa already has the engine. Add computer control, coding, an offline brain and channels here.",
    );
    for item in &catalog.packages {
        let mut meta = item.hint.clone();
        if let Some(size) = medousa_desktop_host::packages::format_bytes(item.size_bytes) {
            meta.push_str(&format!(" · ~{size}"));
        }
        if let (true, Some(v)) = (item.installed, &item.installed_version) {
            meta.push_str(&format!(" · v{v}"));
        } else if let Some(v) = &item.available_version {
            meta.push_str(&format!(" · v{v}"));
        }
        let name = &item.display_name;
        let side = row(w, body, name, &meta);
        let idle = busy.is_none();
        if item.installed && !item.update_available {
            kit::status(w, side, "Installed", true);
            if item.optional {
                named_button(
                    w,
                    side,
                    s,
                    "Remove",
                    format!("Remove {name}"),
                    Action::Remove(item.id.clone()),
                    idle,
                );
            }
        } else {
            let mine = busy.as_ref().is_some_and(|(_, id)| *id == item.id);
            let verb = if item.update_available {
                "Update"
            } else {
                "Install"
            };
            named_button(
                w,
                side,
                s,
                if mine { "Installing…" } else { verb },
                format!("{verb} {name}"),
                Action::Install(item.id.clone()),
                idle,
            );
        }
        if busy.as_ref().is_some_and(|(_, id)| *id == item.id) {
            if let Some(p) = progress.as_ref() {
                bar(w, body, p.percent);
                quiet(
                    w,
                    body,
                    &format!("{} · {} · {}", p.display_name, p.phase_label, p.message),
                );
            } else {
                quiet(w, body, "Starting…");
            }
        }
    }
    let body = group(w, page, "", "");
    if let Some(body) = more(
        w,
        body,
        s,
        "installer",
        "Advanced",
        "Repair the app and engine",
    ) {
        if catalog.installer_available {
            let side = row(
                w,
                body,
                "Medousa Installer",
                "Repair or change the app and engine themselves.",
            );
            named_button(
                w,
                side,
                s,
                "Open",
                "Open Medousa Installer".into(),
                Action::OpenInstaller,
                busy.is_none(),
            );
        } else {
            quiet(
                w,
                body,
                "Medousa Installer isn’t on this Mac. It’s only needed to repair or change the app and engine.",
            );
        }
    }
}

/// The page's name and what it's for, with its Refresh at the trailing edge.
fn header(w: &mut World, s: &mut State, page: Entity) {
    let (line, col) = split_row(w, page);
    label(w, col, s.section.label(), Typography::Title);
    quiet(w, col, s.section.hint());
    let (name, idle) = match s.section {
        Section::Connection => ("Refresh", s.reading.is_empty()),
        Section::ExternalAgents => ("Refresh", s.agents_reading.is_none()),
        Section::Sharing => ("Refresh", s.sharing_reading.is_none()),
        Section::Packages => ("Check for updates", s.listing.is_none() && s.busy.is_none()),
        _ => return,
    };
    icon(w, line, s, Icon::RefreshCw, name, Action::Refresh, idle);
}

pub(super) fn render(w: &mut World, s: &mut State) {
    capture(w, s);
    s.fields.clear();
    if w.resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| crate::surfaces::descendant(w, e, s.root))
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    for root in [s.nav, s.body] {
        for e in children_of(w, root) {
            despawn(w, e);
        }
    }
    s.actions.clear();
    nav(w, s);
    let body = s.body;
    header(w, s, body);
    if !s.message.is_empty() {
        let m = s.message.clone();
        label(w, body, &m, Typography::Secondary);
    }
    match s.section {
        Section::Preferences => look(w, s, body),
        Section::Connection => connection(w, s, body),
        Section::Packages => packages(w, s, body),
        Section::Agent => agent_section(w, s, body),
        Section::Mcp => mcp(w, s, body),
        Section::Accounts => accounts(w, s, body),
        Section::ExternalAgents => external_agents(w, s, body),
        Section::Runtime => runtime_section(w, s, body),
        Section::Sharing => sharing_section(w, s, body),
    }
    // The field that had focus gets it back, caret and all.
    if let Some((key, caret)) = s.focused.take()
        && let Some(&(_, e)) = s.fields.iter().find(|(k, _)| *k == key)
    {
        w.resource_mut::<Focus>().unwrap().entity = Some(e);
        w.insert(e, caret);
    }
}
