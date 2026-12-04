//! The identity control and inspector in a bot's conversation.
use super::*;
use crate::native_style as visual;
use rndr_ui::{Token, controls::ButtonVariant};

/// Keep native button activation, focus and accessibility around a custom face.
pub(crate) fn face(
    w: &mut World,
    parent: Entity,
    id: u64,
    name: &str,
    enabled: bool,
    height: f32,
) -> (Entity, Entity) {
    let mut props = ButtonProps::new(name, HostIntent::Command(id));
    props.variant = ButtonVariant::Quiet;
    props.enabled = enabled;
    let h = controls::Button::mount(w, parent, UiId(id), props).unwrap();
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(height),
        ..Layout::column()
    };
    for child in descendants(w, h.root) {
        w.get_mut::<Layout>(child).unwrap().height = Size::Fill;
    }
    w.insert(h.label, Hidden);
    let row = panel(
        w,
        h.root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 7.,
            ..Layout::row()
        },
    );
    w.insert(
        row,
        Absolute {
            left: Some(10.),
            right: Some(10.),
            top: Some(0.),
            bottom: Some(0.),
        },
    );
    w.insert(
        row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    w.insert(row, IgnorePointer);
    (h.root, row)
}

fn glyph(w: &mut World, row: Entity, icon: Icon) {
    let e = label(w, row, &icon.scalar().to_string(), Typography::Secondary);
    w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
    w.insert(e, LabelBox::CONTENT);
}

pub(super) fn choice(
    w: &mut World,
    parent: Entity,
    id: u64,
    name: &str,
    enabled: bool,
    selected: bool,
) -> (Entity, Entity) {
    let (tile, row) = face(w, parent, id, name, enabled, 40.);
    w.insert(row, Align::center());
    visual::plane(
        w,
        tile,
        if selected {
            Token::Selected
        } else {
            visual::raised()
        },
    );
    w.insert(tile, Radius(10.));
    if selected {
        w.insert(tile, visual::SemanticBorder(Token::Accent));
        w.insert(
            tile,
            Border {
                width: 1.,
                color: visual::color(w, Token::Accent),
            },
        );
    }
    visual::action_hint(w, tile, name);
    (tile, row)
}

pub(super) fn pill(w: &mut World, s: &State, bot: &BotProfile) -> Entity {
    let (button, row) = face(
        w,
        s.badge,
        PROFILE,
        &format!("{} profile", bot.display_name),
        true,
        32.,
    );
    visual::plane(w, button, visual::raised());
    w.insert(button, Radius(16.));
    avatar(
        w,
        row,
        bot.avatar_ref
            .as_deref()
            .unwrap_or(crate::bot_assets::DEFAULT_KEY),
        24.,
    );
    let name = editor_name(w, row, &bot.display_name);
    w.insert(name, LabelBox::CONTENT);
    w.insert(
        button,
        visual::FitLabel {
            label: name,
            extra: 54.,
            min: 68.,
            max: 252.,
        },
    );
    let open = s.open && s.profile.is_some();
    w.insert(
        button,
        SelectionAccess {
            role: AccessRole::Button,
            checked: None,
            expanded: Some(open),
            multiselect: false,
            controls: open.then_some(s.root),
            labelled_by: None,
            active_descendant: None,
        },
    );
    button
}

pub(super) fn overview(w: &mut World, s: &mut State, bot: &BotProfile) {
    let hero = panel(
        w,
        s.root,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 9.,
            padding: 12.,
            ..Layout::column()
        },
    );
    w.insert(
        hero,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let medallion = panel(
        w,
        hero,
        Layout {
            width: Size::Px(80.),
            height: Size::Px(80.),
            ..Layout::column()
        },
    );
    w.insert(medallion, Align::center());
    let mut tint =
        bot_accent(s, &bot.bot_id.to_string()).unwrap_or_else(|| visual::color(w, Token::Accent));
    tint.a = 0.12;
    w.insert(medallion, tint);
    w.insert(medallion, Radius(40.));
    avatar(
        w,
        medallion,
        bot.avatar_ref
            .as_deref()
            .unwrap_or(crate::bot_assets::DEFAULT_KEY),
        60.,
    );
    for (value, style) in [
        (Some(bot.display_name.as_str()), Typography::Title),
        (bot.role_description.as_deref(), Typography::Secondary),
    ] {
        if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
            let e = label(w, hero, value, style);
            w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
            let mut text = w.resource::<rndr_ui::UiTheme>().unwrap().typography(style);
            text.align = TextAlign::Center;
            w.insert(e, text);
        }
    }

    let list = panel(
        w,
        s.root,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            padding: 4.,
            ..Layout::column()
        },
    );
    visual::surface_filled(w, list, visual::Surface::Card, visual::raised());
    let id = bot.bot_id.to_string();
    let pin = pinned(s, &id);
    let rows = [
        (
            "Edit profile",
            Icon::Pencil,
            Action::Edit(id.clone()),
            !s.pending,
        ),
        (
            if pin {
                "Unpin from sidebar"
            } else {
                "Pin to sidebar"
            },
            Icon::PanelLeft,
            Action::Pin(id, !pin),
            !s.nav_pending && s.snapshot.is_some(),
        ),
    ];
    for (index, (name, icon, action, enabled)) in rows.into_iter().enumerate() {
        if index > 0 {
            visual::rule(w, list);
        }
        s.next += 1;
        s.actions.insert(s.next, action);
        let (_, row) = face(w, list, s.next, name, enabled, 42.);
        glyph(w, row, icon);
        let title = editor_name(w, row, name);
        w.insert(title, LabelBox::CONTENT);
        if index == 0 {
            glyph(w, row, Icon::ChevronRight);
        }
    }
}

pub(super) const PANEL_WIDTH: f32 = 320.;

pub(super) fn layout(w: &mut World, s: &State) {
    let width = w.resource::<Viewport>().map_or(1200., |v| v.width);
    let profile = s.profile.is_some();
    if profile && !w.has::<Hidden>(s.root) {
        w.remove::<Hidden>(s.profile_panel);
    } else {
        w.insert(s.profile_panel, Hidden);
    }
    let margin = crate::ui::chrome::FRAME_MARGIN;
    if width < 960. {
        // Absolute children use the outer bounds of the workspace slot.
        w.insert(
            s.profile_panel,
            Absolute {
                right: Some(margin),
                top: Some(0.),
                bottom: Some(0.),
                ..Default::default()
            },
        );
        w.insert(s.profile_panel, Layer(120));
    } else {
        w.remove::<Absolute>(s.profile_panel);
        w.remove::<Layer>(s.profile_panel);
    }

    if profile {
        set_parent(w, s.root, s.profile_panel);
        w.remove::<Absolute>(s.root);
        w.remove::<Layer>(s.root);
        w.get_mut::<Layout>(s.root).unwrap().width = Size::Fill;
        if width < 960. {
            visual::plane(w, s.root, visual::canvas());
        } else {
            visual::transparent_plane(w, s.root);
        }
    } else {
        set_parent(w, s.root, s.overlay_host);
        w.insert(
            s.root,
            Absolute {
                right: Some(0.),
                top: Some(0.),
                bottom: Some(0.),
                ..Default::default()
            },
        );
        w.insert(s.root, Layer(120));
        w.get_mut::<Layout>(s.root).unwrap().width =
            Size::Px(368_f32.min((width - crate::surfaces::RAIL_WIDTH).max(1.)));
        visual::plane(w, s.root, visual::navigation());
    }
    w.insert(
        s.root,
        Padding {
            top: if profile { 12. } else { 54. },
            ..Padding::all(18.)
        },
    );
}
