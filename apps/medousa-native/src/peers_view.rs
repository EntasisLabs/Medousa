use super::*;
use crate::native_style as visual;
use chrono::{DateTime, Local, NaiveDate};
use rndr_ui::{
    Avatar, AvatarProps, Conversation, ConversationMessage, ConversationProps, SearchField, Token,
    Typography, UiId, UiStyle, text as ui_text,
};

const TALK: UiId = UiId(1);
const SIDE: f32 = 284.;
/// Space beside the column of messages.
const GUTTER: f32 = 12.;

fn panel(w: &mut World, p: Entity, l: Layout) -> Entity {
    let e = w.spawn((l,));
    set_parent(w, e, p);
    e
}
fn fill(layout: Layout) -> Layout {
    Layout {
        width: Size::Fill,
        ..layout
    }
}
fn tall(layout: Layout) -> Layout {
    Layout {
        height: Size::Fill,
        ..fill(layout)
    }
}
fn col(w: &mut World, p: Entity, gap: f32) -> Entity {
    panel(
        w,
        p,
        Layout {
            gap,
            ..fill(Layout::column())
        },
    )
}
/// A row whose parts share a middle line.
fn row(w: &mut World, p: Entity, gap: f32) -> Entity {
    let e = panel(
        w,
        p,
        Layout {
            gap,
            ..fill(Layout::row())
        },
    );
    w.insert(
        e,
        Align {
            items: Items::Center,
            ..Align::default()
        },
    );
    e
}
fn label(w: &mut World, p: Entity, t: &str, k: Typography) -> Entity {
    let e = ui_text(w, p, t, k).unwrap();
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    e
}
/// One line that gives way to what is beside it.
fn line(w: &mut World, p: Entity, t: &str, k: Typography) -> Entity {
    let e = label(w, p, t, k);
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    e
}
fn hug(w: &mut World, p: Entity, t: &str, k: Typography) -> Entity {
    let e = line(w, p, t, k);
    w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Visible;
    e
}
fn button(w: &mut World, p: Entity, s: &mut State, t: &str, a: Action, enabled: bool) -> Entity {
    let id = next();
    let h = visual::document_action(w, p, id, t, enabled);
    s.actions.insert(id, a);
    h.root
}
fn icon(w: &mut World, p: Entity, s: &mut State, i: Icon, name: &str, a: Action) -> u64 {
    let id = next();
    visual::icon_action(w, p, id, i, name, true);
    s.actions.insert(id, a);
    id
}
/// A text field this tall while it holds one line.
fn snug(w: &mut World, field: Entity, height: f32) {
    w.get_mut::<Layout>(field).unwrap().min_height = height;
    w.insert(field, RetainLabelBox);
    w.insert(
        field,
        LabelBox {
            inset_x: 8.,
            inset_y: (height - 24.) / 2.,
            min_height: height,
        },
    );
}
fn show(w: &mut World, e: Entity, shown: bool) {
    if shown {
        w.remove::<Hidden>(e);
    } else {
        w.insert(e, Hidden);
    }
}
fn clear(w: &mut World, p: Entity) {
    if w.resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| crate::surfaces::descendant(w, e, p))
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    for e in children_of(w, p) {
        despawn(w, e);
    }
}

pub(super) fn mount(w: &mut World, parent: Entity) {
    let root = panel(
        w,
        parent,
        Layout {
            gap: 1.,
            ..tall(Layout::row())
        },
    );
    crate::peer_management::mount(w, root);
    let mut s = empty(root);
    s.sidebar = panel(
        w,
        root,
        Layout {
            width: Size::Px(SIDE),
            padding: 12.,
            gap: 10.,
            ..tall(Layout::column())
        },
    );
    w.insert(s.sidebar, visual::SidebarPane);
    let top = row(w, s.sidebar, 4.);
    let radii = w.resource::<rndr_ui::RadiusScale>().copied();
    let radius = radii.unwrap_or_default().of(rndr_ui::RadiusRole::Input);
    let field = Layout {
        height: Size::Px(36.),
        ..fill(Layout::row())
    };
    let well = visual::inset_well(w, top, field, radius);
    let search = SearchField::mount(w, well, UiId(1), "Search peers", "Search").unwrap();
    // The well is its surface.
    w.insert(
        search.root,
        UiStyle {
            background: Some(rndr_ui::UiColor::Explicit(Color::TRANSPARENT)),
            ..Default::default()
        },
    );
    // RNDR keeps 4 points around it.
    snug(w, search.field, 28.);
    s.search = search.field;
    let manage = icon(w, top, &mut s, Icon::Link, "Connections…", Action::Manage);
    s.persistent = vec![manage];
    s.list = panel(
        w,
        s.sidebar,
        Layout {
            gap: 2.,
            ..tall(Layout::column())
        },
    );
    w.insert(s.list, Scroll::default());
    s.page = panel(w, root, tall(Layout::column()));
    crate::ui::chrome::frame_body(w, s.page);
    s.detail = panel(w, s.page, tall(Layout::column()));
    s.header = row(w, s.detail, 10.);
    w.insert(
        s.header,
        Padding {
            top: 8.,
            right: 16.,
            bottom: 8.,
            left: 16.,
        },
    );
    let talk = Conversation::mount(w, s.detail, TALK, talk_props("Messages"), &[]).unwrap();
    (s.talk, s.thread) = (Some(talk), talk.thread);
    s.preview = panel(
        w,
        s.detail,
        Layout {
            padding: 20.,
            gap: 12.,
            ..tall(Layout::column())
        },
    );
    w.insert(s.preview, Scroll::default());
    s.landing = panel(w, s.detail, tall(Layout::column()));
    let foot = panel(
        w,
        s.detail,
        Layout {
            gap: 8.,
            ..fill(Layout::column())
        },
    );
    w.insert(
        foot,
        Align {
            items: Items::Center,
            ..Align::default()
        },
    );
    w.insert(
        foot,
        Padding {
            top: 4.,
            right: GUTTER,
            bottom: 16.,
            left: GUTTER,
        },
    );
    s.notice = col(w, foot, 6.);
    s.compose = col(w, foot, 0.);
    for e in [s.notice, s.compose] {
        w.insert(e, MaxSize::width(visual::COLUMN));
    }
    w.insert_resource(s);
}

fn talk_props(name: &str) -> ConversationProps {
    ConversationProps {
        max_width: visual::COLUMN + 2. * GUTTER,
        ..ConversationProps::new(name)
    }
}
fn sent(m: &Value) -> Option<DateTime<Local>> {
    let at = DateTime::parse_from_rfc3339(m["sentAt"].as_str()?).ok()?;
    Some(at.with_timezone(&Local))
}
/// "Today", "Yesterday", a weekday this past week, then a date.
fn day(day: NaiveDate, today: NaiveDate) -> String {
    use chrono::Datelike;
    let format = match (today - day).num_days() {
        0 => return "Today".into(),
        1 => return "Yesterday".into(),
        2..=6 => "%A",
        _ if day.year() == today.year() => "%A, %B %-d",
        _ => "%B %-d, %Y",
    };
    day.format(format).to_string()
}
/// The same, short enough for the end of a row.
fn brief(at: DateTime<Local>, today: NaiveDate) -> String {
    let format = match (today - at.date_naive()).num_days() {
        ..=0 => "%H:%M",
        1 => return "Yesterday".into(),
        2..=6 => "%a",
        _ => "%b %-d",
    };
    at.format(format).to_string()
}
fn standing(p: &Peer) -> &'static str {
    if p.inbound {
        "Connected to you"
    } else if p.ready {
        "Paired workshop"
    } else {
        "Needs reconnecting"
    }
}
/// Enough of a device ID to tell two peers of one name apart.
fn tail(p: &Peer) -> String {
    let n = p.device.chars().count().saturating_sub(6);
    let end: String = p.device.chars().skip(n).collect();
    end.trim_start_matches('-').into()
}
fn named(p: &Peer) -> &str {
    if p.name.trim().is_empty() {
        &p.device
    } else {
        &p.name
    }
}

pub(super) fn render(w: &mut World, s: &mut State) {
    // Keep search/editor entities and their selection/undo/IME across responses.
    // Only ephemeral actions are removed; persistent ones remain registered.
    let persistent = &s.persistent;
    s.actions
        .retain(|id, a| persistent.contains(id) || matches!(a, Action::Send));
    for e in [s.list, s.header, s.preview, s.landing, s.notice] {
        clear(w, e);
    }
    if s.managing {
        for e in [s.page, s.sidebar, s.detail] {
            show(w, e, false);
        }
        return;
    }
    show(w, s.page, true);
    let list_only = s.narrow && s.selected.is_none();
    // On compact windows the retained list is itself the workspace body.
    let host = if list_only { s.page } else { s.root };
    if w.get::<Parent>(s.sidebar).map(|p| p.entity) != Some(host) {
        set_parent(w, s.sidebar, host);
        if !list_only {
            let siblings = &mut w.get_mut::<Children>(host).unwrap().list;
            siblings.retain(|e| *e != s.sidebar);
            siblings.insert(0, s.sidebar);
        }
    }
    // The band's toggle collapses the list beside a conversation; a narrow
    // window showing only the list keeps it, since it is the whole page.
    let collapsed = !crate::sidebars::open(w, crate::surfaces::SurfaceId::Peers);
    show(w, s.sidebar, list_only || !(s.narrow || collapsed));
    show(w, s.detail, !list_only);
    w.get_mut::<Layout>(s.sidebar).unwrap().width = if list_only {
        Size::Fill
    } else {
        Size::Px(SIDE)
    };
    let today = Local::now().date_naive();
    s.today = today;
    render_list(w, s, today);
    let peer = s.peer().cloned();
    let attachment = s.attachment.clone().filter(|_| peer.is_some());
    let talking = peer.is_some() && attachment.is_none();
    show(w, s.header, peer.is_some());
    show(w, s.talk.unwrap().root, talking);
    show(w, s.preview, attachment.is_some());
    show(w, s.landing, peer.is_none());
    show(w, s.compose, talking);
    match (&peer, &attachment) {
        (Some(_), Some(bundle)) => render_attachment(w, s, bundle),
        (Some(p), None) => {
            render_header(w, s, p);
            render_thread(w, s, p, today);
        }
        _ => {
            visual::landing(
                w,
                s.landing,
                Icon::Users,
                "Your people, one conversation away",
                "Choose someone to read and send messages.",
            );
        }
    }
    render_notice(w, s, peer.as_ref());
    if s.composer_peer != s.selected {
        clear(w, s.compose);
        s.actions.retain(|_, a| !matches!(a, Action::Send));
        (s.editor, s.send) = (None, None);
        s.composer_peer = s.selected.clone();
        if let Some(p) = &peer {
            compose(w, s, p);
        }
    }
}

fn render_list(w: &mut World, s: &mut State, today: NaiveDate) {
    let mut peers: Vec<(Peer, Option<Value>)> = s
        .peers
        .iter()
        .filter(|p| {
            format!("{} {}", p.name, p.device)
                .to_lowercase()
                .contains(&s.query)
        })
        .map(|p| {
            let last = s.messages.iter().rev().find(|m| involves(m, p));
            (p.clone(), last.cloned())
        })
        .collect();
    // Whoever spoke last comes first.
    let at = |m: &Option<Value>| m.as_ref().map(|m| text(m, "sentAt"));
    peers.sort_by_key(|(_, m)| std::cmp::Reverse(at(m)));
    if peers.is_empty() {
        let e = label(
            w,
            s.list,
            if s.peers.is_empty() {
                "No one here yet. Open Connections to pair a workshop."
            } else {
                "No matches."
            },
            Typography::Secondary,
        );
        w.insert(e, Padding::all(10.));
    }
    for (p, last) in peers {
        let unread = s.unread(&p).count();
        let name = named(&p).to_string();
        let shared = s.peers.iter().filter(|o| o.name == p.name).count() > 1;
        let id = next();
        s.actions.insert(id, Action::Select(p.id.clone()));
        let spoken = match unread {
            0 => name.clone(),
            n => format!("{name}, {n} unread"),
        };
        let (tile, face) = crate::bots::profile_view::face(w, s.list, id, &spoken, true, 56.);
        w.insert(tile, Radius(10.));
        if s.selected.as_ref() == Some(&p.id) {
            visual::plane(w, tile, Token::Selected);
        }
        let peer = p.clone();
        menus::attach(w, tile, move |w| peer_menu(w, &peer));
        w.get_mut::<Layout>(face).unwrap().gap = 10.;
        Avatar::mount(w, face, UiId(1), AvatarProps::new(&name).size(34.)).unwrap();
        let words = col(w, face, 2.);
        let top = row(w, words, 6.);
        let title = line(
            w,
            top,
            &name,
            if unread > 0 {
                Typography::Emphasis
            } else {
                Typography::Label
            },
        );
        w.insert(title, LabelBox::CONTENT);
        if let Some(at) = last.as_ref().and_then(sent) {
            hug(w, top, &brief(at, today), Typography::Caption);
        }
        let under = row(w, words, 6.);
        let drafting = s.drafts.get(&p.id).is_some_and(|d| !d.trim().is_empty())
            && s.selected.as_ref() != Some(&p.id);
        let mut preview = match &last {
            _ if drafting => format!("Draft: {}", s.drafts[&p.id]),
            Some(m) if text(m, "body").is_empty() => "Shared attachment".into(),
            Some(m) if m["direction"] == "out" => format!("You: {}", text(m, "body")),
            Some(m) => text(m, "body"),
            None => standing(&p).into(),
        }
        .replace('\n', " ");
        if shared {
            preview = format!("{} · {preview}", tail(&p));
        }
        line(w, under, &preview, Typography::Secondary);
        if unread > 0 {
            count(w, under, unread);
        }
    }
}

fn count(w: &mut World, p: Entity, n: usize) {
    let pill = panel(
        w,
        p,
        Layout {
            height: Size::Px(18.),
            min_width: 18.,
            ..Layout::row()
        },
    );
    w.insert(pill, Align::center());
    w.insert(pill, Radius(9.));
    visual::plane(w, pill, Token::Accent);
    let e = hug(w, pill, &n.to_string(), Typography::Caption);
    let tight = LabelBox {
        inset_x: 5.,
        inset_y: 0.,
        min_height: 0.,
    };
    w.insert(e, tight);
    w.insert(
        e,
        UiStyle {
            foreground: Some(Token::OnAccent.into()),
            typography: Some(Typography::Caption),
            ..Default::default()
        },
    );
}

fn render_header(w: &mut World, s: &mut State, p: &Peer) {
    let h = s.header;
    if s.narrow {
        icon(w, h, s, Icon::ArrowLeft, "All peers", Action::Back);
    }
    Avatar::mount(w, h, UiId(1), AvatarProps::new(named(p)).size(32.)).unwrap();
    let words = col(w, h, 0.);
    line(w, words, named(p), Typography::Emphasis);
    let shared = s.peers.iter().filter(|o| o.name == p.name).count() > 1;
    let mut status = standing(p).to_string();
    if shared {
        status = format!("{status} · {}", tail(p));
    }
    line(w, words, &status, Typography::Caption);
    icon(
        w,
        h,
        s,
        Icon::RefreshCw,
        "Check for new messages",
        Action::Refresh,
    );
}

fn key(m: &Value) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    match text(m, "id") {
        id if id.is_empty() => m.to_string().hash(&mut h),
        id => id.hash(&mut h),
    }
    h.finish()
}

fn render_thread(w: &mut World, s: &mut State, p: &Peer, today: NaiveDate) {
    let mut keys = HashSet::new();
    let messages: Vec<(u64, Value)> = s
        .messages
        .iter()
        .filter(|m| involves(m, p))
        .map(|m| (key(m), m.clone()))
        .filter(|(k, _)| keys.insert(*k))
        .collect();
    let items: Vec<_> = messages
        .iter()
        .map(|(id, m)| {
            let (own, at) = (m["direction"].as_str() == Some("out"), sent(m));
            ConversationMessage {
                id: *id,
                own,
                sender: if own { "You" } else { named(p) }.into(),
                text: text(m, "body"),
                at: at.map_or(0, |t| t.timestamp()),
                day: at.map_or(String::new(), |t| day(t.date_naive(), today)),
                time: at.map_or(String::new(), |t| t.format("%H:%M").to_string()),
            }
        })
        .collect();
    let talk = Conversation::mount(w, s.detail, TALK, talk_props(named(p)), &items).unwrap();
    for (id, m) in &messages {
        let bubble = talk.bubble(w, *id).unwrap().unwrap();
        let body = text(m, "body");
        if !body.is_empty() {
            menus::attach(w, bubble, move |_| {
                let body = body.clone();
                Menu::default().item("Copy message", move |w| menus::copy(w, body))
            });
        }
        let extras = talk.extras(w, *id).unwrap().unwrap();
        clear(w, extras);
        render_extras(w, s, extras, m);
    }
    if messages.is_empty() {
        show(w, talk.root, false);
        show(w, s.landing, true);
        visual::landing(
            w,
            s.landing,
            Icon::MessageCircle,
            &format!("Say hello to {}", named(p)),
            "Messages stay between your two workshops.",
        );
    }
}

/// What a message carries besides its words.
fn render_extras(w: &mut World, s: &mut State, p: Entity, m: &Value) {
    match m["kind"].as_str() {
        None => {}
        Some("review_request") => drop(label(w, p, "Asked for a review", Typography::Caption)),
        Some(kind) => drop(label(w, p, &kind.replace('_', " "), Typography::Caption)),
    }
    if m["attachment"].is_null() {
        return;
    }
    let result = &m["attachmentResult"];
    label(
        w,
        p,
        result["summary"].as_str().unwrap_or("Shared attachment"),
        Typography::Caption,
    );
    if result["imported"] != true {
        return;
    }
    let mut count = 0;
    for (key, artifact) in [("vaultPaths", false), ("artifactIds", true)] {
        let items = result[key].as_array().into_iter().flatten();
        for item in items.filter_map(Value::as_str) {
            let kind = if artifact { "artifact" } else { "note" };
            button(
                w,
                p,
                s,
                &format!("Open {kind}: {item}"),
                Action::OpenAttachment(m.clone(), item.into(), artifact),
                true,
            );
            count += 1;
        }
    }
    if count == 0 {
        label(
            w,
            p,
            "This older message doesn't say what was imported. Look for it in the source workshop.",
            Typography::Caption,
        );
    }
}

fn render_attachment(w: &mut World, s: &mut State, bundle: &Value) {
    let h = s.header;
    icon(
        w,
        h,
        s,
        Icon::ArrowLeft,
        "Back to conversation",
        Action::CloseAttachment,
    );
    let words = col(w, h, 0.);
    line(w, words, "Shared attachment", Typography::Emphasis);
    line(
        w,
        words,
        "Read-only · scripts never run",
        Typography::Caption,
    );
    // Enough to read; a whole artifact can be megabytes.
    let shown = |text: &str| text.chars().take(32_000).collect::<String>();
    for note in bundle["vaultNotes"].as_array().into_iter().flatten() {
        label(w, s.preview, &text(note, "path"), Typography::Emphasis);
        let body = shown(&text(note, "content"));
        label(w, s.preview, &body, Typography::Reading);
    }
    for item in bundle["artifacts"].as_array().into_iter().flatten() {
        use base64::Engine;
        let title = format!("{} · {}", text(item, "title"), text(item, "mime"));
        label(w, s.preview, &title, Typography::Emphasis);
        let encoded = text(item, "contentBase64");
        let preview = if encoded.len() > 2 * 1024 * 1024 {
            "Too large to preview here.".into()
        } else {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()
                .and_then(|v| String::from_utf8(v).ok())
                .unwrap_or_else(|| "This isn't text, so it can't be previewed here.".into())
        };
        label(w, s.preview, &shown(&preview), Typography::Reading);
    }
}

/// What needs attention, beside the message box it is about.
fn render_notice(w: &mut World, s: &mut State, peer: Option<&Peer>) {
    let n = s.notice;
    for text in s.warnings.iter().chain([&s.status]) {
        if !text.is_empty() {
            label(w, n, text, Typography::Secondary);
        }
    }
    let Some(p) = peer.filter(|_| s.attachment.is_none()) else {
        return;
    };
    if let Some(error) = s.uncertain.get(&p.id) {
        let said = format!(
            "This may already have been sent, so it won't be sent again by itself. Check the conversation first. ({error})"
        );
        label(w, n, &said, Typography::Secondary);
        let bar = row(w, n, 6.);
        button(
            w,
            bar,
            s,
            "I checked, let me send",
            Action::AllowResend,
            true,
        );
    } else if !p.ready && !p.inbound {
        let bar = row(w, n, 6.);
        let said = format!("Pair with {} again to send messages.", named(p));
        label(w, bar, &said, Typography::Secondary);
        button(w, bar, s, "Connections…", Action::Manage, true);
    }
}

fn compose(w: &mut World, s: &mut State, p: &Peer) {
    let layout = Layout {
        padding: 6.,
        gap: 6.,
        ..fill(Layout::row())
    };
    let well = visual::inset_well(w, s.compose, layout, visual::COMPOSER_RADIUS);
    // Send stays on the last line as the draft grows.
    w.insert(
        well,
        Align {
            items: Items::End,
            ..Align::default()
        },
    );
    let name = format!("Message {}", named(p));
    let editor = w.spawn((
        Layout {
            min_height: visual::ACTION_SIZE,
            ..fill(Layout::column())
        },
        Label::new(s.draft()),
        TextField,
        Focusable,
        Prompt {
            submit_on_enter: true,
            max_lines: 6,
            ..Default::default()
        },
        Placeholder::new(&name),
    ));
    set_parent(w, editor, well);
    snug(w, editor, visual::ACTION_SIZE);
    w.insert(
        editor,
        Semantics {
            name: Some(name),
            ..Default::default()
        },
    );
    w.insert(
        editor,
        UiStyle {
            foreground: Some(Token::Text.into()),
            typography: Some(Typography::Reading),
            ..Default::default()
        },
    );
    let id = next();
    let mut props = rndr_ui::controls::ButtonProps::new("Send message", HostIntent::Command(id));
    props.variant = rndr_ui::controls::ButtonVariant::Primary;
    let h = rndr_ui::controls::IconButton::icon(
        w,
        well,
        UiId(id),
        Icon::ArrowUp,
        "Send message",
        props,
    )
    .unwrap();
    w.insert(h.label, LabelBox::CONTENT);
    visual::action_hint(w, h.root, "Send message");
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Px(visual::ACTION_SIZE),
        height: Size::Px(visual::ACTION_SIZE),
        ..Layout::row()
    };
    s.actions.insert(id, Action::Send);
    (s.editor, s.send) = (Some(editor), Some(h.root));
    request_focus(w, editor);
}
