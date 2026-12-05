use super::*;
use crate::native_style as visual;
use rndr_ui::{
    Token, Typography, UiId,
    controls::{self, ButtonProps, NavigationMeta},
    text,
};
use std::sync::atomic::{AtomicU64, Ordering};
#[path = "reviews_hosted_view.rs"]
mod hosted;
use super::hosted as data;
#[derive(Clone)]
struct FileDiff(String, Revision, bool);
impl Component for FileDiff {}
static NEXT: AtomicU64 = AtomicU64::new(0x5256_0000);
pub(super) fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
fn panel(w: &mut World, p: Entity, layout: Layout) -> Entity {
    let e = w.spawn((layout,));
    set_parent(w, e, p);
    e
}
fn column(w: &mut World, p: Entity) -> Entity {
    panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 12.,
            ..Layout::column()
        },
    )
}
fn caption(w: &mut World, p: Entity, s: &str) {
    let e = text(w, p, s, Typography::Secondary).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
}
fn heading(w: &mut World, p: Entity, s: &str) {
    let e = text(w, p, s, Typography::Emphasis).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
}
/// Label in an explicit type role and tone (an app UiStyle outranks recipes).
fn styled(w: &mut World, p: Entity, s: &str, typography: Typography, tone: Token) -> Entity {
    let e = text(w, p, s, typography).unwrap();
    w.insert(
        e,
        rndr_ui::UiStyle {
            typography: Some(typography),
            foreground: Some(tone.into()),
            ..Default::default()
        },
    );
    e
}
/// Measured width, so short metadata never ellipsizes beside a filling label.
fn fitted(w: &mut World, e: Entity, max: f32) {
    w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
    w.insert(
        e,
        visual::FitLabel {
            label: e,
            extra: 0.,
            min: 0.,
            max,
        },
    );
}
/// One non-wrapping line, children centered on the cross axis.
fn line(w: &mut World, p: Entity, gap: f32) -> Entity {
    let e = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap,
            ..Layout::row()
        },
    );
    w.insert(
        e,
        Align {
            justify: Justify::Start,
            items: Items::Center,
        },
    );
    e
}
/// Keeps trailing metadata clear of the overlay scrollbar.
fn gutter(w: &mut World, p: Entity) {
    panel(
        w,
        p,
        Layout {
            width: Size::Px(12.),
            height: Size::Px(1.),
            ..Layout::row()
        },
    );
}
/// Icon glyph in its own face: the shared icon recipe centres a glyph's
/// parent, which must not be the surrounding line.
fn glyph(w: &mut World, p: Entity, icon: Icon, tone: Token) -> Entity {
    let face = panel(
        w,
        p,
        Layout {
            width: Size::Px(visual::ACTION_ICON),
            height: Size::Px(visual::ACTION_ICON),
            ..Layout::row()
        },
    );
    styled(w, face, &icon.scalar().to_string(), Typography::Label, tone);
    face
}
/// medousa-home's path-based change kinds, in display order.
const KINDS: [(&str, Icon); 5] = [
    ("Code", Icon::Code),
    ("Tests", Icon::CheckCheck),
    ("CI", Icon::Settings),
    ("Docs", Icon::Book),
    ("Other", Icon::File),
];
/// Index into [`KINDS`]; precedence matches `reviewChangeKind` in medousa-home.
pub(super) fn change_kind(path: &str) -> usize {
    let p = path.replace('\\', "/").to_lowercase();
    let (dirs, name) = p.rsplit_once('/').unwrap_or(("", &p));
    let dirs: Vec<&str> = dirs.split('/').filter(|d| !d.is_empty()).collect();
    let in_dir = |names: &[&str]| dirs.iter().any(|d| names.contains(d));
    let (base, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let stem = name.split('.').next().unwrap_or(name);
    if in_dir(&[".circleci", ".buildkite", "ci"])
        || p.starts_with(".github/workflows/")
        || p.starts_with(".github/actions/")
        || p.contains("/.github/workflows/")
        || p.contains("/.github/actions/")
        || name.starts_with(".gitlab-ci")
        || name.starts_with("azure-pipelines")
        || name == "jenkinsfile"
        || name == ".travis.yml"
    {
        return 2;
    }
    if in_dir(&[
        "test",
        "tests",
        "__tests__",
        "spec",
        "specs",
        "fixtures",
        "__snapshots__",
    ]) || ["test", "tests", "spec", "specs"].contains(&base)
        || name.starts_with("test_")
        || ["test", "tests", "spec", "specs"]
            .iter()
            .any(|t| base.ends_with(&format!(".{t}")) || base.ends_with(&format!("_{t}")))
    {
        return 1;
    }
    if in_dir(&["doc", "docs", "documentation"])
        || ["md", "mdx", "rst", "adoc"].contains(&ext)
        || ["readme", "changelog", "license", "contributing"].contains(&stem)
    {
        return 3;
    }
    const CODE: &[&str] = &[
        "rs", "js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "svelte", "vue", "py", "go",
        "java", "kt", "swift", "c", "h", "cpp", "hpp", "cxx", "hxx", "cs", "rb", "php", "sh",
        "bash", "zsh", "sql", "graphql", "gr", "css", "scss", "sass", "less", "html", "ex", "exs",
        "erl", "clj", "dart", "lua", "r", "m", "mm", "zig", "wasm",
    ];
    if CODE.contains(&ext) { 0 } else { 4 }
}
fn clear(w: &mut World, p: Entity) {
    if w.resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|f| crate::surfaces::descendant(w, f, p))
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    for e in children_of(w, p) {
        despawn(w, e);
    }
}
fn attach_review(w: &mut World, row: Entity, item: &Value) {
    let (id, title) = (string(item, "id"), string(item, "title"));
    menus::attach(w, row, move |_| review_menu(id.clone(), title.clone()));
}
/// The open reviews, once there is more than one: each a name to bring it to
/// the front and a cross to close it.
fn strip(w: &mut World, s: &mut State) {
    let Some(row) = s.strip else {
        return;
    };
    clear(w, row);
    if s.tabs.len() < 2 {
        w.insert(row, Hidden);
        return;
    }
    w.remove::<Hidden>(row);
    let movable = super::tabs::can_switch(s);
    let names: Vec<_> = s
        .tabs
        .iter()
        .map(|t| {
            if t.title.is_empty() {
                "New tab".to_owned()
            } else {
                t.title.clone()
            }
        })
        .collect();
    // Tabs keep their names across redraws, so closing one slides the rest.
    let keys: Vec<_> = s
        .tabs
        .iter()
        .enumerate()
        .map(|(i, t)| match &t.id {
            Some(id) => format!("chip:{id:?}"),
            None => format!("chip:new:{i}"),
        })
        .collect();
    let beside = s.beside.filter(|_| s.split);
    for (i, name) in names.into_iter().enumerate() {
        let front = i == s.active;
        let shown = front || beside == Some(i);
        let chip = panel(
            w,
            row,
            Layout {
                width: Size::Hug,
                height: Size::Hug,
                gap: 0.,
                ..Layout::row()
            },
        );
        w.insert(
            chip,
            Align {
                justify: Justify::Start,
                items: Items::Center,
            },
        );
        w.insert(chip, Radius(visual::CONTROL_RADIUS));
        // Both reviews on screen stand out; the one keys act on is brighter.
        if shown {
            visual::plane(w, chip, visual::raised());
        }
        super::flip::key(w, chip, keys[i].clone());
        let alone = beside.is_none();
        let split = s.tabs.len() > 1 && !front;
        menus::attach(w, chip, move |_| {
            let mut m = Menu::default();
            if split && beside != Some(i) {
                m = m.item("Show beside", move |w| run(w, Action::ShowBeside(i)));
            }
            if !alone && (front || beside == Some(i)) {
                m = m.item("Show alone", |w| run(w, Action::Alone));
            }
            m.item("Close", move |w| run(w, Action::CloseTab(i)))
        });
        let id = next();
        let mut props = ButtonProps::new(&name, HostIntent::Command(id));
        props.variant = controls::ButtonVariant::Quiet;
        props.enabled = movable || front;
        props.name = Some(format!("{name}, review tab {} of {}", i + 1, s.tabs.len()));
        let h = controls::Button::mount(w, chip, UiId(id), props).unwrap();
        w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(28.);
        w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
        w.insert(
            h.root,
            visual::FitLabel {
                label: h.label,
                extra: 0.,
                min: 40.,
                max: 220.,
            },
        );
        w.insert(
            h.label,
            rndr_ui::UiStyle {
                typography: Some(Typography::Secondary),
                foreground: Some(if front { Token::Text } else { Token::Secondary }.into()),
                ..Default::default()
            },
        );
        s.actions.insert(id, Action::ShowTab(i));
        let id = next();
        visual::icon_action(w, chip, id, Icon::X, &format!("Close {name}"), movable);
        s.actions.insert(id, Action::CloseTab(i));
    }
}
/// The queue: what waits on you first, everything else folded beneath it.
fn queue(w: &mut World, q: Entity, s: &mut State, items: &[Value]) {
    let query = s.query.to_lowercase();
    let searching = !query.is_empty();
    let matching = |phases: &[&str]| -> Vec<Value> {
        items
            .iter()
            .filter(|i| {
                phases.contains(&i["human_phase"].as_str().unwrap_or("prepare"))
                    && format!("{} {}", string(i, "title"), string(i, "id"))
                        .to_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect()
    };
    if s.filter != 2 {
        let next = up_next(s);
        let e = styled(
            w,
            q,
            &format!("Up next  {}", next.len()),
            Typography::Caption,
            Token::Tertiary,
        );
        visual::section_heading(w, e);
        // The heading's text starts where the rows' titles do.
        w.insert(
            e,
            LabelBox {
                inset_x: 8.,
                inset_y: 6.,
                min_height: visual::SECTION_HEIGHT,
            },
        );
        s.shelf = "next:";
        for (entry, ..) in &next {
            match entry {
                Next::Forge(id) => {
                    if let Some(item) = items.iter().find(|i| string(i, "id") == *id) {
                        forge_row(w, q, s, item);
                    }
                }
                Next::Hosted(key) => {
                    if let Some(review) = s
                        .hosted
                        .rows
                        .iter()
                        .find(|r| data::key(&r.reference) == *key)
                        .cloned()
                    {
                        hosted::row(w, q, s, &review);
                    }
                }
            }
        }
        s.shelf = "";
        if next.is_empty() {
            let e = styled(
                w,
                q,
                if searching {
                    "Nothing waiting matches."
                } else {
                    "Nothing is waiting on you."
                },
                Typography::Secondary,
                Token::Secondary,
            );
            w.insert(
                e,
                LabelBox {
                    inset_x: 8.,
                    inset_y: 6.,
                    min_height: 0.,
                },
            );
        }
        let working = matching(&["prepare", "work"]);
        if !working.is_empty() {
            let (open, _) = group(w, q, s, "In progress", working.len(), false);
            if open || searching {
                for item in &working {
                    forge_row(w, q, s, item);
                }
            }
        }
    }
    hosted::queue(w, q, s);
    if s.filter != 1 {
        let done = matching(&["complete"]);
        if !done.is_empty() {
            let (open, _) = group(w, q, s, "Reviewed", done.len(), s.filter == 2);
            if open || searching {
                for item in &done {
                    forge_row(w, q, s, item);
                }
            }
        }
    }
    if items.is_empty() && s.hosted.provider.is_none() && s.hosted.checked {
        caption(w, q, "No Forge undertakings yet.");
    }
}
/// A foldable group heading: chevron, name and count. `open_by_default`
/// is flipped by the reader's own toggle. Returns whether it is open.
pub(super) fn group(
    w: &mut World,
    q: Entity,
    s: &mut State,
    name: &str,
    count: usize,
    open_by_default: bool,
) -> (bool, Entity) {
    let open = open_by_default ^ s.toggled.contains(name);
    let head = line(w, q, 4.);
    w.get_mut::<Layout>(head).unwrap().min_height = visual::SECTION_HEIGHT;
    // The button's own chrome indents its text; pull it back so the
    // chevron sits where the rows' titles start.
    w.insert(
        head,
        Padding {
            top: 0.,
            right: 0.,
            bottom: 0.,
            left: -5.,
        },
    );
    let id = next();
    let chevron = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let mut props = ButtonProps::new(
        format!("{}  {name}  {count}", chevron.scalar()),
        HostIntent::Command(id),
    );
    props.variant = controls::ButtonVariant::Quiet;
    props.name = Some(format!("{name}, {count}"));
    let h = controls::Button::mount(w, head, UiId(id), props).unwrap();
    w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(24.);

    w.insert(
        h.root,
        visual::FitLabel {
            label: h.label,
            extra: 0.,
            min: 24.,
            max: 200.,
        },
    );
    w.insert(
        h.label,
        rndr_ui::UiStyle {
            typography: Some(Typography::Caption),
            foreground: Some(Token::Tertiary.into()),
            ..Default::default()
        },
    );
    if let Some(sem) = w.get_mut::<Semantics>(h.root) {
        sem.description = if open { "Expanded" } else { "Collapsed" }.into();
    }
    s.actions.insert(id, Action::Fold(name.to_owned()));
    (open, head)
}
fn forge_row(w: &mut World, q: Entity, s: &mut State, item: &Value) {
    let id = string(item, "id");
    // The group already says where it stands; a row adds what differs:
    // something to look at, or when it last moved.
    let open = s.work.as_ref() == Some(&id);
    let meta = match string(item, "human_phase").as_str() {
        "needs_attention" => "Needs attention".to_owned(),
        _ if !open
            && s.seen
                .updated(&super::seen::forge(&id), &string(item, "updated_at")) =>
        {
            "Updated".to_owned()
        }
        _ => visual::relative_day_str(&string(item, "updated_at")),
    };
    let row = nav(
        w,
        q,
        s,
        &string(item, "title"),
        Action::Open(id.clone()),
        s.work.as_ref() == Some(&id),
        Some(meta).filter(|m| !m.is_empty()),
    );
    attach_review(w, row, item);
    super::flip::key(w, row, format!("row:{}forge:{id}", s.shelf));
}
/// Nothing open: what's waiting for you, one click from reading it.
fn landing(w: &mut World, p: Entity, s: &mut State, items: &[Value], busy: bool) {
    let l = visual::landing(
        w,
        p,
        Icon::CheckCheck,
        "Reviews",
        "Read what an undertaking changed and its checks, then approve and apply it.",
    );
    let id = next();
    visual::landing_tile(
        w,
        l.actions,
        id,
        Icon::RefreshCw,
        if s.queue_pending.is_some() {
            "Refreshing…"
        } else {
            "Refresh"
        },
        !busy && s.queue_pending.is_none(),
    );
    s.actions.insert(id, Action::Refresh);
    let mut any = false;
    for (name, phases) in [
        ("Ready for review", ["review", "needs_attention"]),
        ("In progress", ["prepare", "work"]),
    ] {
        let rows: Vec<_> = items
            .iter()
            .filter(|i| phases.contains(&i["human_phase"].as_str().unwrap_or("prepare")))
            .take(5)
            .collect();
        if rows.is_empty() {
            continue;
        }
        any = true;
        visual::landing_section(w, l.list, name);
        for item in rows {
            let id = next();
            let h = visual::landing_row(
                w,
                l.list,
                id,
                &string(item, "title"),
                Some(phase_label(&string(item, "human_phase")).to_string()),
            );
            attach_review(w, h.root, item);
            s.actions.insert(id, Action::Open(string(item, "id")));
        }
    }
    if !any {
        visual::landing_section(w, l.list, "Nothing waiting");
        let note = text(
            w,
            l.list,
            "When Medousa finishes an undertaking, it appears here to review.",
            Typography::Secondary,
        )
        .unwrap();
        w.insert(
            note,
            Padding {
                left: 8.,
                ..Padding::default()
            },
        );
        w.get_mut::<Label>(note).unwrap().overflow = TextOverflow::Wrap;
    }
}
fn button(w: &mut World, p: Entity, s: &mut State, label: &str, a: Action, enabled: bool) {
    let id = next();
    if matches!(label, "Approve" | "Confirm" | "Apply approved decision") {
        let mut props = ButtonProps::new(label, HostIntent::Command(id));
        props.enabled = enabled;
        props.variant = controls::ButtonVariant::Primary;
        let h = controls::Button::mount(w, p, UiId(id), props).unwrap();
        w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(32.);
        w.insert(
            h.root,
            visual::FitLabel {
                label: h.label,
                extra: 8.,
                min: 80.,
                max: 240.,
            },
        );
    } else {
        visual::document_action(w, p, id, label, enabled);
    }
    s.actions.insert(id, a);
}
fn nav(
    w: &mut World,
    p: Entity,
    s: &mut State,
    label: &str,
    a: Action,
    selected: bool,
    secondary: Option<String>,
) -> Entity {
    let id = next();
    let mut props = ButtonProps::new(label, HostIntent::Command(id));
    props.enabled = s.mutation_pending.is_none();
    let h = controls::NavigationRow::mount(
        w,
        p,
        UiId(id),
        props,
        NavigationMeta {
            selected,
            secondary,
            ..Default::default()
        },
    )
    .unwrap();
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(visual::ROW_HEIGHT),
        padding: 0.,
        ..Layout::column()
    };
    w.insert(h.root, Radius(visual::CONTROL_RADIUS));
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    visual::trailing_meta(w, h);
    s.actions.insert(id, a);
    h.root
}
/// medousa-home's file row: chevron, file glyph, bold name, quiet folder,
/// then coloured line counts. One navigation control toggles the diff.
fn file_header(w: &mut World, p: Entity, s: &mut State, file: &Value, open: bool, toggle: Action) {
    let path = string(file, "path");
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let id = next();
    let mut props = ButtonProps::new(name, HostIntent::Command(id));
    props.enabled = s.mutation_pending.is_none();
    let meta = NavigationMeta {
        selected: file["cursor"] == true,
        ..Default::default()
    };
    let h = controls::NavigationRow::mount(w, p, UiId(id), props, meta).unwrap();
    s.actions.insert(id, toggle);
    if file["cursor"] == true && std::mem::take(&mut s.follow) {
        s.reveal = Some(h.root);
    }
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(36.),
        ..Layout::column()
    };
    w.insert(
        h.root,
        Semantics {
            name: Some(format!(
                "{} {path}",
                if open { "Collapse" } else { "Expand" }
            )),
            ..Default::default()
        },
    );
    let Some(face) = w.get::<Parent>(h.label).map(|p| p.entity) else {
        return;
    };
    if let Some(l) = w.get_mut::<Layout>(face) {
        l.axis = Axis::Row;
        l.gap = 6.;
    }
    w.insert(
        face,
        Align {
            justify: Justify::Start,
            items: Items::Center,
        },
    );
    // A viewed file steps back.
    let viewed = file["viewed"] == true;
    w.insert(
        h.label,
        rndr_ui::UiStyle {
            typography: Some(Typography::Emphasis),
            foreground: Some(
                if viewed {
                    Token::Secondary
                } else {
                    Token::Text
                }
                .into(),
            ),
            ..Default::default()
        },
    );
    fitted(w, h.label, 360.);
    let chevron = glyph(
        w,
        face,
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        Token::Tertiary,
    );
    let icon = glyph(w, face, Icon::FileCode, Token::Tertiary);
    // Leading glyphs go before the label; RNDR appends children.
    if let Some(children) = w.get_mut::<Children>(face) {
        children.list.retain(|e| *e != chevron && *e != icon);
        children.list.splice(0..0, [chevron, icon]);
    }
    let folder = styled(w, face, dir, Typography::Caption, Token::Secondary);
    w.get_mut::<Layout>(folder).unwrap().width = Size::Fill;
    w.get_mut::<Label>(folder).unwrap().overflow = TextOverflow::Ellipsis;
    // What differs from your last read of this review.
    if let Some(mark) = file["since"].as_str() {
        let text = if mark == "new" { "New" } else { "Changed" };
        let e = styled(w, face, text, Typography::Caption, Token::InfoText);
        fitted(w, e, 80.);
        if let Some(sem) = w.get_mut::<Semantics>(h.root) {
            sem.description = format!("{text} since you looked");
        }
    }
    let added = file["lines_added"].as_u64().unwrap_or(0);
    let removed = file["lines_removed"].as_u64().unwrap_or(0);
    if added > 0 || removed > 0 {
        for (value, tone) in [
            (format!("+{added}"), Token::SuccessText),
            (format!("−{removed}"), Token::DangerText),
        ] {
            let e = styled(w, face, &value, Typography::Caption, tone);
            fitted(w, e, 80.);
        }
    }
}
/// The open review's per-file state for its header: the keyboard's cursor,
/// whether you've viewed it, and what changed since you looked.
pub(super) fn decorate(s: &State, key: &str, revision: &str, file: &mut Value, shape: &str) {
    let path = string(file, "path");
    if let Some(mark) = s.seen.mark(key, revision, &path, shape) {
        file["since"] = json!(mark);
    }
    file["viewed"] = json!(s.seen.is_viewed(key, &path, shape));
    file["cursor"] = json!(s.cursor.as_deref() == Some(path.as_str()));
}
/// Sparkles beside a review's tabs: start a chat about it.
pub(super) fn ask_button(w: &mut World, p: Entity, s: &mut State, label: &str) {
    let id = next();
    visual::icon_action(w, p, id, Icon::Sparkles, label, true);
    s.actions.insert(id, Action::Ask(None));
}
/// The check at a file header's end: viewed, or not yet.
pub(super) fn viewed_toggle(w: &mut World, p: Entity, s: &mut State, path: &str, viewed: bool) {
    let id = next();
    let (icon, label) = if viewed {
        (Icon::CircleCheck, "Viewed · V")
    } else {
        (Icon::Circle, "Mark as viewed · V")
    };
    let h = visual::icon_action(w, p, id, icon, label, true);
    if viewed {
        w.insert(
            h.label,
            rndr_ui::UiStyle {
                foreground: Some(Token::SuccessText.into()),
                ..Default::default()
            },
        );
    }
    if let Some(sem) = w.get_mut::<Semantics>(h.root) {
        sem.name = Some(format!(
            "{} {path}",
            if viewed { "Viewed:" } else { "Mark as viewed:" }
        ));
    }
    s.actions.insert(id, Action::Viewed(path.to_owned()));
}
/// "18 changed files · 3 viewed".
pub(super) fn file_count(s: &State, files: usize) -> String {
    let mut text = format!("{files} changed file{}", if files == 1 { "" } else { "s" });
    let (viewed, _) = super::viewed_count(s);
    if viewed > 0 {
        text.push_str(&format!(" · {viewed} viewed"));
    }
    text
}
/// What moved since you last read this review, in one line.
pub(super) fn since_line(
    w: &mut World,
    p: Entity,
    s: &State,
    key: &str,
    revision: &str,
    files: &[(String, String)],
) {
    if let Some(text) = s.seen.summary(key, revision, files) {
        let e = styled(w, p, &text, Typography::Caption, Token::InfoText);
        fitted(w, e, 520.);
        w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    }
}
/// "No checks ran" is already the Checks panel's state, not an issue.
fn routine_issue(issue: &str) -> bool {
    let issue = issue.to_lowercase();
    issue.contains("no project check") || issue.contains("project checks haven")
}
/// medousa-home's short symbol kinds.
fn short_kind(kind: &str) -> &'static str {
    let raw = kind.to_lowercase();
    if ["fn", "function", "method"].iter().any(|k| raw.contains(k)) {
        "fn"
    } else if ["struct", "class", "type"].iter().any(|k| raw.contains(k)) {
        "type"
    } else if ["trait", "interface"].iter().any(|k| raw.contains(k)) {
        "trait"
    } else if raw.contains("mod") {
        "mod"
    } else if raw.contains("enum") {
        "enum"
    } else if raw.contains("const") || raw.contains("static") {
        "const"
    } else {
        "sym"
    }
}
/// Collapsible "Changed symbols · N" list from the daemon's per-file scopes.
fn symbols(w: &mut World, p: Entity, s: &mut State, file: &Value, path: &str) {
    let scopes = file["scopes"].as_array().cloned().unwrap_or_default();
    if scopes.is_empty() {
        return;
    }
    let open = s.symbols.contains(path);
    let id = next();
    let label = format!(
        "{}  Changed symbols · {}",
        if open {
            Icon::ChevronDown.scalar()
        } else {
            Icon::ChevronRight.scalar()
        },
        scopes.len()
    );
    let h = visual::document_action(w, p, id, &label, true);
    w.insert(
        h.label,
        rndr_ui::UiStyle {
            typography: Some(Typography::Caption),
            foreground: Some(Token::Secondary.into()),
            ..Default::default()
        },
    );
    s.actions.insert(id, Action::Symbols(path.to_owned()));
    if !open {
        return;
    }
    let list = column(w, p);
    w.get_mut::<Layout>(list).unwrap().gap = 2.;
    for scope in &scopes {
        let row = line(w, list, 8.);
        w.get_mut::<Layout>(row).unwrap().height = Size::Px(24.);
        gutter(w, row);
        let kind = styled(
            w,
            row,
            short_kind(&string(scope, "kind")),
            Typography::Code,
            Token::Tertiary,
        );
        w.get_mut::<Layout>(kind).unwrap().width = Size::Px(40.);
        let full = string(scope, "label");
        let name = full.rsplit("::").next().unwrap_or(&full).trim().to_owned();
        let e = styled(
            w,
            row,
            if name.is_empty() { &full } else { &name },
            Typography::Secondary,
            Token::Text,
        );
        w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
        w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
        for (value, tone) in [
            (
                format!("+{}", scope["lines_added"].as_u64().unwrap_or(0)),
                Token::SuccessText,
            ),
            (
                format!("−{}", scope["lines_removed"].as_u64().unwrap_or(0)),
                Token::DangerText,
            ),
        ] {
            let e = styled(w, row, &value, Typography::Caption, tone);
            fitted(w, e, 80.);
        }
        gutter(w, row);
    }
}
fn phase_label(phase: &str) -> &str {
    match phase {
        "review" | "needs_attention" => "Ready for review",
        "complete" => "Reviewed",
        "work" => "In progress",
        "prepare" => "Preparing",
        _ => phase,
    }
}
fn reading(w: &mut World, p: Entity, value: &str) {
    if value.is_empty() {
        return;
    }
    let e = text(w, p, value, Typography::Secondary).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
}
fn tab(w: &mut World, p: Entity, s: &mut State, label: &str, action: Action, selected: bool) {
    let holder = panel(
        w,
        p,
        Layout {
            width: Size::Hug,
            height: Size::Hug,
            gap: 4.,
            ..Layout::column()
        },
    );
    let id = next();
    let h = visual::document_action(w, holder, id, label, s.mutation_pending.is_none());
    if selected {
        w.insert(
            h.label,
            rndr_ui::UiStyle {
                typography: Some(Typography::Emphasis),
                ..Default::default()
            },
        );
        let rule = visual::rule(w, holder);
        visual::plane(w, rule, visual::text());
        // One underline per review, so it glides to the tab chosen.
        super::flip::key(w, rule, format!("underline:{}", here(s)));
    }
    s.actions.insert(id, action);
}
/// Where something is still on its way: quiet bars the shape of text,
/// breathing slowly, named for screen readers by what is coming.
pub(super) fn placeholder(w: &mut World, p: Entity, name: &str, lines: usize) {
    let col = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 8.,
            padding: 4.,
            ..Layout::column()
        },
    );
    w.insert(
        col,
        Semantics {
            name: Some(name.to_owned()),
            ..Default::default()
        },
    );
    for i in 0..lines.max(1) {
        // Ragged widths read as words; the last line is shortest.
        let width = match (i + 1 == lines.max(1), i % 3) {
            (true, _) => Size::Px(140.),
            (_, 0) => Size::Fill,
            (_, 1) => Size::Px(320.),
            _ => Size::Px(240.),
        };
        let bar = panel(
            w,
            col,
            Layout {
                width,
                height: Size::Px(10.),
                ..Layout::row()
            },
        );
        visual::plane(w, bar, visual::stroke());
        w.insert(bar, Radius(5.));
    }
    if !rndr_core::motion::reduced_motion(w) {
        use rndr_core::motion::{Easing, Keyframes, Prop};
        let breathe = Keyframes::new()
            .eased(0.45, 0.9, Easing::EaseInOut)
            .eased(1., 0.9, Easing::EaseInOut)
            .forever();
        rndr_core::motion::play(w, col, Prop::Opacity, &breathe);
    }
}
/// The answer card. Asking to confirm is a new card, so it fades in.
fn decision_card(w: &mut World, p: Entity, s: &State, confirming: bool) -> Entity {
    let card = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            padding: 8.,
            gap: 4.,
            ..Layout::column()
        },
    );
    visual::plane(w, card, visual::raised());
    w.insert(card, Radius(visual::COMPOSER_RADIUS));
    w.insert(card, visual::SemanticBorder(visual::stroke()));
    let color = visual::color(w, visual::stroke());
    w.insert(card, Border { color, width: 1. });
    super::flip::key(w, card, format!("card:{}:{confirming}", here(s)));
    card
}
fn controls_line(w: &mut World, p: Entity) -> Entity {
    let bar = line(w, p, 6.);
    w.get_mut::<Layout>(bar).unwrap().min_height = 32.;
    bar
}
fn spacer(w: &mut World, p: Entity) {
    panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Px(1.),
            ..Layout::row()
        },
    );
}
fn prompt(w: &mut World, p: Entity, name: &str, value: &str, height: f32) -> Entity {
    let e = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(height),
            padding: 6.,
            ..Layout::column()
        },
        Label::new(value),
        Focusable,
        Prompt {
            submit_on_enter: false,
            ..Prompt::new()
        },
        Placeholder::new(name),
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    ));
    set_parent(w, e, p);
    visual::plane(w, e, visual::rail());
    e
}
pub(super) fn mount(w: &mut World, parent: Entity) {
    let root = panel(
        w,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    let sidebar = panel(
        w,
        root,
        Layout {
            width: Size::Px(256.),
            height: Size::Fill,
            padding: 12.,
            gap: 8.,
            ..Layout::column()
        },
    );
    visual::navigation_frame(w, sidebar);
    let top = line(w, sidebar, 4.);
    let search = prompt(w, top, "Search reviews", "", 36.);
    w.insert(search, Radius(visual::CONTROL_RADIUS));
    let queue_tools = panel(
        w,
        top,
        Layout {
            width: Size::Hug,
            height: Size::Hug,
            gap: 2.,
            ..Layout::row()
        },
    );
    let queue_panel = panel(
        w,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 5.,
            ..Layout::column()
        },
    );
    w.insert(queue_panel, Scroll::default());
    let main = panel(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            padding: 24.,
            gap: 16.,
            ..Layout::column()
        },
    );
    crate::ui::chrome::frame_body(w, main);
    let strip = panel(
        w,
        main,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 4.,
            ..Layout::row()
        },
    );
    // Many tabs wrap onto another line rather than run off the edge.
    w.insert(strip, Wrap { line_gap: 4. });
    w.insert(strip, Hidden);
    // One pane, or two side by side; each a review above its answer card.
    let panes = panel(
        w,
        main,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 24.,
            ..Layout::row()
        },
    );
    let pane = |w: &mut World| {
        let col = panel(
            w,
            panes,
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                gap: 16.,
                ..Layout::column()
            },
        );
        let detail = panel(
            w,
            col,
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                gap: 18.,
                ..Layout::column()
            },
        );
        w.insert(detail, Scroll::default());
        let form = column(w, col);
        (col, detail, form)
    };
    let (_, detail, form) = pane(w);
    let (right, beside_detail, beside_form) = pane(w);
    w.insert(right, Hidden);
    w.insert_resource(State {
        queue_panel: Some(queue_panel),
        queue_tools: Some(queue_tools),
        strip: Some(strip),
        detail: Some(detail),
        form: Some(form),
        right: Some(right),
        beside_detail: Some(beside_detail),
        beside_form: Some(beside_form),
        search: Some(search),
        redraw: true,
        ..Default::default()
    });
}
pub(super) fn render(w: &mut World, s: &mut State) {
    let (Some(q), Some(p), Some(form)) = (s.queue_panel, s.detail, s.form) else {
        return;
    };
    // Where things were, so what moves can glide there from it.
    let before = super::flip::places(w);
    for (root, file) in w.query::<FileDiff>() {
        if revision(&s.review).as_ref() != Some(&file.1) || s.context.contains(&file.0) != file.2 {
            continue;
        }
        let handle = rndr_ui::collections::VirtualViewHandle { root };
        if let (Some(anchor), Some(scroll)) = (handle.anchor(w), w.get::<Scroll>(root)) {
            s.diff_positions
                .insert(file.0.clone(), (anchor, scroll.offset[0]));
        }
    }
    let tools = s.queue_tools.unwrap_or(q);
    if tools != q {
        clear(w, tools);
    }
    clear(w, q);
    s.filter_button = None;
    s.hosted.folder_button = None;
    s.hosted.more_button = None;
    clear(w, p);
    clear(w, form);
    s.actions.clear();
    super::tabs::settle(s);
    s.body = None;
    s.line = None;
    let busy = s.mutation_pending.is_some();
    // Beside the search: which reviews to list, and a refresh.
    let id = next();
    let label = match s.filter {
        1 => "Showing active reviews",
        2 => "Showing reviewed",
        _ => "Show all, active or reviewed",
    };
    let h = visual::icon_action(w, tools, id, Icon::Filter, label, !busy);
    s.filter_button = Some(h.root);
    s.actions.insert(id, Action::FilterMenu);
    let id = next();
    let refreshing = s.queue_pending.is_some();
    let label = if refreshing {
        "Refreshing…"
    } else {
        "Refresh"
    };
    visual::icon_action(w, tools, id, Icon::RefreshCw, label, !busy && !refreshing);
    s.actions.insert(id, Action::Refresh);
    let items = s.items.clone();
    queue(w, q, s, &items);
    panes(w, s, p, form, &items, busy);
    // After the panes: the row marks both reviews on screen.
    strip(w, s);
    super::flip::settle(w, &before);
}
/// The review a pane is drawing, as a name that holds across redraws.
pub(super) fn here(s: &State) -> String {
    match super::tabs::current(s) {
        Some(Next::Forge(work)) => format!("forge:{work}"),
        Some(Next::Hosted(key)) => format!("hosted:{key}"),
        None => String::new(),
    }
}
/// The review in front, and on a wide window the one beside it, each in
/// the pane that matches its tab's place.
fn panes(
    w: &mut World,
    s: &mut State,
    left: Entity,
    left_form: Entity,
    items: &[Value],
    busy: bool,
) {
    let (Some(right), Some(right_detail), Some(right_form)) =
        (s.right, s.beside_detail, s.beside_form)
    else {
        pane_review(w, left, left_form, s, items, busy);
        return;
    };
    clear(w, right_detail);
    clear(w, right_form);
    s.beside_body = None;
    s.beside_line = None;
    let wide = w.resource::<Viewport>().map_or(1200., |v| v.width) >= 1100.;
    let beside = s
        .beside
        .filter(|b| wide && *b < s.tabs.len() && *b != s.active);
    s.split = beside.is_some();
    let Some(b) = beside else {
        w.insert(right, Hidden);
        pane_review(w, left, left_form, s, items, busy);
        return;
    };
    w.remove::<Hidden>(right);
    let ((front, front_form), (side, side_form)) = if s.active < b {
        ((left, left_form), (right_detail, right_form))
    } else {
        ((right_detail, right_form), (left, left_form))
    };
    pane_review(w, front, front_form, s, items, busy);
    // The review beside is drawn from its tab, as if it were in front, with
    // nothing of the front's in flight. Its controls bring it forward first.
    let held = (
        s.read_pending.take(),
        s.file_pending.take(),
        s.loading_path.take(),
        s.confirmation.take(),
        s.hosted.confirm.take(),
        std::mem::take(&mut s.advanced),
        std::mem::take(&mut s.follow),
        s.reveal.take(),
        s.body.take(),
        s.line.take(),
    );
    let actions = std::mem::take(&mut s.actions);
    let mut t = std::mem::take(&mut s.tabs[b]);
    super::tabs::exchange(s, &mut t);
    if s.work.is_some() && s.review.is_null() {
        caption(w, side, "This review comes back when you click here.");
        button(w, side, s, "Show it", Action::Summary, true);
    } else {
        pane_review(w, side, side_form, s, items, busy);
    }
    super::tabs::exchange(s, &mut t);
    s.tabs[b] = t;
    let drawn = std::mem::replace(&mut s.actions, actions);
    for (id, a) in drawn {
        s.actions.insert(id, Action::Beside(Box::new(a)));
    }
    s.beside_body = s.body.take();
    s.beside_line = s.line.take();
    (
        s.read_pending,
        s.file_pending,
        s.loading_path,
        s.confirmation,
        s.hosted.confirm,
        s.advanced,
        s.follow,
        s.reveal,
        s.body,
        s.line,
    ) = held;
}
/// One review and its answer card, drawn into `p` and `form`.
fn pane_review(w: &mut World, p: Entity, form: Entity, s: &mut State, items: &[Value], busy: bool) {
    if s.advanced && (s.work.is_some() || s.hosted.open.is_some()) {
        let e = styled(
            w,
            p,
            "Sent. This is the next review waiting on you.",
            Typography::Caption,
            Token::SuccessText,
        );
        w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    }
    if s.hosted.open.is_some() {
        hosted::detail(w, p, form, s);
        return;
    }
    if !s.message.is_empty() {
        caption(w, p, &s.message);
    }
    if s.read_pending.is_some() {
        placeholder(w, p, "Loading sealed review…", 4);
    }
    if s.review.is_null() {
        landing(w, p, s, items, busy);
        return;
    }
    let review = s.review.clone();
    let usable = ready(s);
    caption(
        w,
        p,
        &format!("Forge  /  {}", phase_label(&string(&review, "human_phase"))),
    );
    let tabs = line(w, p, 6.);
    w.get_mut::<Align>(tabs).unwrap().items = Items::End;
    tab(w, tabs, s, "Summary", Action::Summary, !s.changes);
    let files = review["changed_files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    tab(
        w,
        tabs,
        s,
        &format!("Changes  {}", files.len()),
        Action::Changes,
        s.changes,
    );
    panel(
        w,
        tabs,
        Layout {
            width: Size::Fill,
            height: Size::Px(1.),
            ..Layout::row()
        },
    );
    let executor = review["candidates"]
        .as_array()
        .and_then(|a| a.iter().find(|c| c["attempt_id"] == review["attempt_id"]))
        .map(|c| string(c, "executor"))
        .unwrap_or_default();
    // The summary's byline already names the revision and who made it.
    if s.changes {
        let e = styled(
            w,
            tabs,
            &format!(
                "Revision {}{}{}",
                review["attempt_seq"],
                if executor.is_empty() { "" } else { " · " },
                executor
            ),
            Typography::Caption,
            Token::Secondary,
        );
        fitted(w, e, 320.);
    }
    ask_button(w, tabs, s, "Ask Medousa about this review · A");
    gutter(w, tabs);
    visual::rule(w, p);
    if s.changes {
        let tools = line(w, p, 4.);
        let count = styled(
            w,
            tools,
            &file_count(s, files.len()),
            Typography::Caption,
            Token::Tertiary,
        );
        w.get_mut::<Layout>(count).unwrap().width = Size::Fill;
        since_line(
            w,
            tools,
            s,
            &super::seen::forge(&string(&review, "work_id")),
            &string(&review, "evidence_id"),
            &super::forge_shapes(&review),
        );
        button(
            w,
            tools,
            s,
            "Expand all",
            Action::ExpandAll,
            !busy && s.read_pending.is_none(),
        );
        button(w, tools, s, "Collapse all", Action::CollapseAll, !busy);
        gutter(w, tools);
        // One full-width stream. File headers remain ordinary navigation controls
        // (keyboard/semantics included); each bounded diff owns its two-axis port.
        let list = column(w, p);
        w.get_mut::<Layout>(list).unwrap().gap = 0.;
        for file in &files {
            let path = string(file, "path");
            let open = s.expanded.contains(&path);
            let section = column(w, list);
            w.get_mut::<Layout>(section).unwrap().gap = if open { 8. } else { 0. };
            visual::rule(w, section);
            let header = line(w, section, 2.);
            let named = path.clone();
            menus::attach(w, header, move |w| file_menu(w, &named));
            let mut file = file.clone();
            let shape = super::seen::shape(
                &string(&file, "status"),
                file["lines_added"].as_u64().unwrap_or(0),
                file["lines_removed"].as_u64().unwrap_or(0),
            );
            decorate(
                s,
                &super::seen::forge(&string(&review, "work_id")),
                &string(&review, "evidence_id"),
                &mut file,
                &shape,
            );
            let viewed = file["viewed"] == true;
            file_header(w, header, s, &file, open, Action::ToggleFile(path.clone()));
            for (icon, label, action, enabled) in [
                (
                    Icon::FileCode,
                    "Open in Code",
                    Action::OpenInCode(path.clone()),
                    !busy,
                ),
                (
                    Icon::Undo2,
                    "Restore before this change…",
                    Action::Restore(path.clone()),
                    usable && s.file_cache.contains_key(&path),
                ),
            ] {
                let id = next();
                visual::icon_action(w, header, id, icon, label, enabled);
                s.actions.insert(id, action);
            }
            viewed_toggle(w, header, s, &path, viewed);
            gutter(w, header);
            if !open {
                continue;
            }
            let selected = s.file.as_ref().is_some_and(|f| f.0 == path);
            let value = s.file_cache.get(&path).cloned().or_else(|| {
                s.file
                    .as_ref()
                    .filter(|f| f.0 == path && !f.1.is_null())
                    .map(|f| f.1.clone())
            });
            if s.file_errors.contains(&path) {
                caption(
                    w,
                    section,
                    "Sealed diff unavailable. Retry to read this exact revision.",
                );
                button(
                    w,
                    section,
                    s,
                    "Retry sealed diff",
                    Action::File(path.clone()),
                    !busy,
                );
            } else if let Some(value) = value {
                if value["binary"] == true {
                    caption(w, section, "Binary change · text diff unavailable.");
                } else {
                    if value["truncated"] == true {
                        caption(
                            w,
                            section,
                            "Truncated diff · only part of this file is shown.",
                        );
                    }
                    symbols(w, section, s, &file, &path);
                    // Build the bounded sealed context once per revision/file,
                    // not on every form edit or accordion redraw.
                    let available = s
                        .context_cache
                        .entry(path.clone())
                        .or_insert_with(|| crate::diff_presentation::expanded_context(&value))
                        .is_some();
                    if available {
                        button(
                            w,
                            section,
                            s,
                            if s.context.contains(&path) {
                                "Collapse unchanged context"
                            } else {
                                "Show unchanged context"
                            },
                            Action::Context(path.clone()),
                            !busy,
                        );
                    }
                    let expanded = if s.context.contains(&path) {
                        s.context_cache.get(&path).and_then(|v| v.clone())
                    } else {
                        None
                    };
                    let value = expanded.as_ref().unwrap_or(&value);
                    if value["hunks"].as_array().is_none_or(|h| h.is_empty()) {
                        caption(w, section, "No text changes in the sealed diff.");
                    } else {
                        let count: usize = value["hunks"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|h| 1 + h["lines"].as_array().map_or(0, Vec::len))
                            .sum();
                        let maximum = (w.resource::<Viewport>().map_or(850., |v| v.height) - 480.)
                            .clamp(180., 360.);
                        let height = (count as f32 * crate::diff_presentation::row_height(w) + 12.)
                            .min(maximum);
                        let holder = panel(
                            w,
                            section,
                            Layout {
                                width: Size::Fill,
                                height: Size::Px(height),
                                ..Layout::column()
                            },
                        );
                        let handle = crate::diff_presentation::mount(
                            w,
                            holder,
                            UiId(next()),
                            format!("Sealed changes to {path}"),
                            value,
                        )
                        .unwrap();
                        w.insert(
                            handle.root,
                            FileDiff(
                                path.clone(),
                                revision(&review).unwrap(),
                                s.context.contains(&path),
                            ),
                        );
                        if let Some((anchor, x)) = s.diff_positions.get(&path) {
                            let _ = rndr_ui::collections::VirtualViewHandle { root: handle.root }
                                .jump(w, anchor.id, anchor.remainder_mp);
                            w.get_mut::<Scroll>(handle.root).unwrap().offset[0] = *x;
                        }
                    }
                }
                button(
                    w,
                    section,
                    s,
                    if selected {
                        "Commenting on this file"
                    } else {
                        "Comment on this file"
                    },
                    Action::File(path.clone()),
                    !busy && !selected,
                );
            } else {
                placeholder(
                    w,
                    section,
                    if s.loading_path.as_deref() == Some(&path) {
                        "Loading exact sealed diff…"
                    } else {
                        "Waiting to load exact sealed diff…"
                    },
                    3,
                );
            }
        }
    } else {
        let synthesis = &review["synthesis"];
        let wide = w.resource::<Viewport>().map_or(1200., |v| v.width) >= 1100. && !s.split;
        let content = panel(
            w,
            p,
            Layout {
                width: Size::Fill,
                height: Size::Hug,
                gap: 32.,
                ..if wide {
                    Layout::row()
                } else {
                    Layout::column()
                }
            },
        );
        let article = column(w, content);
        w.get_mut::<Layout>(article).unwrap().gap = 14.;
        let title = text(w, article, &string(&review, "title"), Typography::Title).unwrap();
        w.get_mut::<Layout>(title).unwrap().width = Size::Fill;
        w.get_mut::<Label>(title).unwrap().overflow = TextOverflow::Wrap;
        let candidate = review["candidates"]
            .as_array()
            .and_then(|a| a.iter().find(|c| c["attempt_id"] == review["attempt_id"]));
        let author = candidate.map(|c| string(c, "executor")).unwrap_or_default();
        let byline = line(w, article, 10.);
        w.insert(byline, Wrap { line_gap: 6. });
        if !author.is_empty() {
            glyph(w, byline, Icon::User, Token::Tertiary);
            let e = styled(w, byline, &author, Typography::Caption, Token::Secondary);
            fitted(w, e, 240.);
        }
        let e = styled(
            w,
            byline,
            &format!("Revision {}", review["attempt_seq"]),
            Typography::Caption,
            Token::Secondary,
        );
        fitted(w, e, 120.);
        if let Some(branch) = candidate
            .map(|c| string(c, "branch"))
            .filter(|b| !b.is_empty())
        {
            let chip = panel(
                w,
                byline,
                Layout {
                    width: Size::Hug,
                    height: Size::Hug,
                    padding: 4.,
                    ..Layout::row()
                },
            );
            visual::plane(w, chip, visual::raised());
            let e = styled(w, chip, &branch, Typography::Code, Token::Secondary);
            fitted(w, e, 320.);
            w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
        }
        since_line(
            w,
            article,
            s,
            &super::seen::forge(&string(&review, "work_id")),
            &string(&review, "evidence_id"),
            &super::forge_shapes(&review),
        );
        let outcome = string(synthesis, "outcome");
        if !outcome.trim().is_empty() && outcome.trim() != string(&review, "title").trim() {
            let section = column(w, article);
            w.get_mut::<Layout>(section).unwrap().gap = 6.;
            heading(w, section, "Summary");
            reading(w, section, outcome.trim());
        }
        let attention: Vec<String> = synthesis["unresolved_issues"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|i| !routine_issue(i))
            .map(str::to_owned)
            .chain(
                synthesis["issues"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|issue| !routine_issue(&string(issue, "message")))
                    .map(|issue| {
                        format!(
                            "{}{}",
                            if issue["blocks_approval"] == true {
                                "Blocks approval · "
                            } else {
                                ""
                            },
                            string(issue, "message")
                        )
                    }),
            )
            .collect();
        if !attention.is_empty() {
            let section = column(w, article);
            w.get_mut::<Layout>(section).unwrap().gap = 6.;
            let head = line(w, section, 6.);
            glyph(w, head, Icon::CircleAlert, Token::WarningText);
            let e = styled(
                w,
                head,
                "Needs attention",
                Typography::Emphasis,
                Token::WarningText,
            );
            w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
            for issue in &attention {
                reading(w, section, &format!("•  {issue}"));
            }
        }
        let areas_section = column(w, article);
        w.get_mut::<Layout>(areas_section).unwrap().gap = 0.;
        heading(w, areas_section, "Changed areas");
        let mut areas = std::collections::BTreeMap::<String, usize>::new();
        for file in &files {
            let path = string(file, "path");
            let area = path
                .split_once('/')
                .map_or(String::new(), |(a, _)| a.into());
            *areas.entry(area).or_default() += 1;
        }
        let mut areas: Vec<_> = areas.into_iter().collect();
        areas.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        if areas.is_empty() {
            caption(w, areas_section, "No file changes in this revision.");
        }
        for (directory, count) in areas {
            let label = if directory.is_empty() {
                "Repository root".to_owned()
            } else {
                format!("{directory}/")
            };
            let area_row = line(w, areas_section, 12.);
            w.get_mut::<Layout>(area_row).unwrap().padding = 10.;
            let copy = panel(
                w,
                area_row,
                Layout {
                    width: Size::Fill,
                    height: Size::Hug,
                    gap: 3.,
                    ..Layout::column()
                },
            );
            let name = styled(w, copy, &label, Typography::Label, Token::Text);
            w.get_mut::<Layout>(name).unwrap().width = Size::Fill;
            let names: Vec<_> = files
                .iter()
                .filter_map(|f| f["path"].as_str())
                .filter_map(|path| {
                    if directory.is_empty() {
                        (!path.contains('/')).then_some(path)
                    } else {
                        path.strip_prefix(&format!("{directory}/"))
                    }
                })
                .take(3)
                .collect();
            let mut preview = names.join(", ");
            if count > names.len() {
                preview.push_str(&format!("  +{} more", count - names.len()));
            }
            let e = styled(w, copy, &preview, Typography::Caption, Token::Secondary);
            w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
            w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
            let e = styled(
                w,
                area_row,
                &format!("{count} {}", if count == 1 { "file" } else { "files" }),
                Typography::Caption,
                Token::Secondary,
            );
            fitted(w, e, 80.);
            let id = next();
            visual::icon_action(
                w,
                area_row,
                id,
                Icon::ArrowUpRight,
                &format!("Browse {label} changes"),
                !busy,
            );
            s.actions.insert(id, Action::Changes);
            visual::rule(w, areas_section);
        }
        let status = string(synthesis, "status_summary");
        let next_action = string(synthesis, "recommended_next_action");
        if !status.is_empty() || !next_action.is_empty() {
            let section = column(w, article);
            w.get_mut::<Layout>(section).unwrap().gap = 6.;
            heading(w, section, "Review status");
            reading(w, section, &status);
            caption(w, section, &next_action);
        }
        if let Some(rationale) = review["decision"]["rationale"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            let section = column(w, article);
            w.get_mut::<Layout>(section).unwrap().gap = 6.;
            heading(w, section, "Review decision");
            reading(w, section, rationale);
        }
        let meta = column(w, content);
        w.get_mut::<Layout>(meta).unwrap().gap = 14.;
        if wide {
            w.get_mut::<Layout>(meta).unwrap().width = Size::Px(240.);
        }
        // Changes by kind, as medousa-home's typed breakdown.
        let changes = column(w, meta);
        w.get_mut::<Layout>(changes).unwrap().gap = 4.;
        let head = line(w, changes, 8.);
        let e = styled(w, head, "Changes", Typography::Caption, Token::Tertiary);
        w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
        let e = styled(
            w,
            head,
            &format!(
                "{} {}",
                files.len(),
                if files.len() == 1 { "file" } else { "files" }
            ),
            Typography::Caption,
            Token::Tertiary,
        );
        fitted(w, e, 90.);
        let mut kinds = [(0usize, 0u64, 0u64); 5];
        for file in &files {
            let kind = &mut kinds[change_kind(&string(file, "path"))];
            kind.0 += 1;
            kind.1 += file["lines_added"].as_u64().unwrap_or(0);
            kind.2 += file["lines_removed"].as_u64().unwrap_or(0);
        }
        for ((label, icon), (count, added, removed)) in KINDS.iter().zip(kinds) {
            if count == 0 {
                continue;
            }
            let kind_row = line(w, changes, 8.);
            w.get_mut::<Layout>(kind_row).unwrap().height = Size::Px(26.);
            glyph(w, kind_row, *icon, Token::Tertiary);
            let e = styled(w, kind_row, label, Typography::Secondary, Token::Text);
            w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
            for (value, tone) in [
                (count.to_string(), Token::Tertiary),
                (format!("+{added}"), Token::SuccessText),
                (format!("−{removed}"), Token::DangerText),
            ] {
                let e = styled(w, kind_row, &value, Typography::Caption, tone);
                fitted(w, e, 80.);
            }
        }
        visual::rule(w, meta);
        let checks = column(w, meta);
        w.get_mut::<Layout>(checks).unwrap().gap = 6.;
        styled(w, checks, "Checks", Typography::Caption, Token::Tertiary);
        let v = &synthesis["verification"];
        let (icon, tone, state) = if !v.is_object() {
            (Icon::Circle, Token::Secondary, "No checks recorded")
        } else if v["success"] == true {
            (Icon::CircleCheck, Token::SuccessText, "Check passed")
        } else {
            (Icon::CircleAlert, Token::DangerText, "Check failed")
        };
        let status_row = line(w, checks, 6.);
        glyph(w, status_row, icon, tone);
        let e = styled(w, status_row, state, Typography::Secondary, tone);
        w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
        if v.is_object() {
            caption(
                w,
                checks,
                &format!(
                    "{}{}",
                    string(v, "label"),
                    v["exit_code"]
                        .as_i64()
                        .map(|c| format!(" · exit {c}"))
                        .unwrap_or_default()
                ),
            );
            let command = v["command"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            if !command.is_empty() {
                let e = styled(w, checks, &command, Typography::Code, Token::Secondary);
                w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
                w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
            }
        }
        let risk = string(synthesis, "risk");
        if !risk.is_empty() {
            visual::rule(w, meta);
            let section = column(w, meta);
            w.get_mut::<Layout>(section).unwrap().gap = 6.;
            styled(w, section, "Risk", Typography::Caption, Token::Tertiary);
            let (label, tone) = match risk.as_str() {
                "high" => ("High".to_owned(), Token::DangerText),
                "attention" => ("Needs attention".to_owned(), Token::WarningText),
                "medium" => ("Medium".to_owned(), Token::WarningText),
                other => {
                    let mut chars = other.chars();
                    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
                    (first.unwrap_or_default() + chars.as_str(), Token::Text)
                }
            };
            let e = styled(w, section, &label, Typography::Secondary, tone);
            w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
            let summary = string(synthesis, "risk_summary");
            if !summary.is_empty() {
                caption(w, section, &summary);
            }
        }
        gutter(w, content);
        let candidates = review["candidates"].as_array().cloned().unwrap_or_default();
        if candidates.len() > 1 {
            visual::rule(w, meta);
            let section = column(w, meta);
            w.get_mut::<Layout>(section).unwrap().gap = 2.;
            styled(
                w,
                section,
                "Revisions",
                Typography::Caption,
                Token::Tertiary,
            );
            for c in candidates {
                button(
                    w,
                    section,
                    s,
                    &format!(
                        "Revision {}{}",
                        c["attempt_seq"],
                        if c["attempt_id"] == review["attempt_id"] {
                            " · reading"
                        } else {
                            ""
                        }
                    ),
                    Action::Candidate(string(&c, "attempt_id")),
                    !busy && s.read_pending.is_none(),
                );
            }
        }
        if review["base_advanced"] == true {
            caption(
                w,
                p,
                "Starting branch advanced. Refresh/reseal before approval.",
            );
        }
        if review["truncated"] == true {
            caption(w, p, "Review is truncated. Approval is disabled.");
        }
        if review["policy"]["violations"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            caption(
                w,
                p,
                "Policy violations block approval here. Resolve them before approving.",
            );
        }
        visual::rule(w, p);
        button(
            w,
            p,
            s,
            if s.about {
                "About · hide evidence details"
            } else {
                "About · base, evidence and activity"
            },
            Action::About,
            !busy,
        );
        if s.about {
            if let Some(r) = revision(&review) {
                caption(
                    w,
                    p,
                    &format!("Base {} → {}", short(&r.baseline), short(&r.head)),
                );
                caption(w, p, &format!("Evidence {} · {}", r.evidence, r.digest));
            } else {
                caption(
                    w,
                    p,
                    "No complete sealed evidence. Decisions are unavailable.",
                );
            }
            for event in review["timeline"].as_array().into_iter().flatten().take(24) {
                caption(
                    w,
                    p,
                    &format!("{} · {}", string(event, "at"), string(event, "label")),
                );
            }
        }
    }
    let comments = review["comments"].as_array().cloned().unwrap_or_default();
    if !comments.is_empty() {
        heading(w, p, "Review comments");
    }
    for c in comments {
        if s.file
            .as_ref()
            .is_some_and(|f| c["path"].as_str() != Some(&f.0))
        {
            continue;
        }
        let gap = w.get::<Layout>(p).unwrap().gap;
        let p = column(w, p);
        w.get_mut::<Layout>(p).unwrap().gap = gap;
        let (id, body) = (string(&c, "id"), string(&c, "body"));
        let open = c["resolved_at"].is_null();
        menus::attach(w, p, move |w| comment_menu(w, &id, &body, open));
        caption(
            w,
            p,
            &format!(
                "{} · {}:{} ({}){}",
                string(&c, "actor_id"),
                string(&c, "path"),
                c["start_line"],
                string(&c, "side"),
                if c["resolved_at"].is_null() {
                    ""
                } else {
                    " · resolved"
                }
            ),
        );
        caption(w, p, &string(&c, "body"));
        if c["resolved_at"].is_null() {
            button(
                w,
                p,
                s,
                "Resolve thread",
                Action::Resolve(string(&c, "id")),
                usable,
            );
        }
    }
    if s.confirmation.is_none()
        && !allowed(&review, "review")
        && !allowed(&review, "apply")
        && s.file.is_none()
    {
        return;
    }
    // The decision is written in a card shaped like the chat composer: the
    // words on top, then one line of controls with the answer at its edge.
    let card = decision_card(w, form, s, s.confirmation.is_some());
    if let Some(m) = s.confirmation.clone() {
        heading(
            w,
            card,
            match m {
                Mutation::Approve { .. } => "Confirm approval of this evidence?",
                Mutation::Apply(_) => "Apply this approved decision?",
                Mutation::Request(_) => "Request changes to this evidence?",
                Mutation::Comment { .. } => "Post this anchored comment?",
                Mutation::Resolve(_) => "Resolve this comment?",
                Mutation::Restore { .. } => "Restore this file to before this change?",
            },
        );
        match &m {
            Mutation::Approve {
                strategy,
                rationale,
            } => caption(
                w,
                card,
                &format!(
                    "{}{}",
                    if strategy == "fast_forward_only" {
                        "Applies to the starting branch."
                    } else {
                        "Keeps the reviewed branch."
                    },
                    if rationale.is_empty() {
                        String::new()
                    } else {
                        format!(" {rationale}")
                    }
                ),
            ),
            Mutation::Comment {
                path,
                side,
                line,
                body,
                ..
            } => caption(w, card, &format!("{path} · {side}:{line} · {body}")),
            Mutation::Request(body) => caption(w, card, body),
            Mutation::Restore { path, .. } => caption(
                w,
                card,
                &format!(
                    "{path} goes back to its starting version in the reviewed branch, then opens in Code."
                ),
            ),
            _ => {}
        }
        let bar = controls_line(w, card);
        spacer(w, bar);
        button(w, bar, s, "Cancel", Action::Cancel, !busy);
        button(w, bar, s, "Confirm", Action::Confirm, usable);
    } else {
        if let Some((path, _)) = &s.file {
            let e = styled(
                w,
                card,
                &format!("Comment on {path}"),
                Typography::Caption,
                Token::Secondary,
            );
            w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
            w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
            // In line with the text written under it.
            w.insert(
                e,
                LabelBox {
                    inset_x: 6.,
                    inset_y: 2.,
                    min_height: 0.,
                },
            );
        }
        let body = prompt(
            w,
            card,
            if s.file.is_some() {
                "Write a comment"
            } else {
                "Add a rationale or what to change"
            },
            &s.draft.body,
            48.,
        );
        visual::transparent_plane(w, body);
        s.body = Some(body);
        let bar = controls_line(w, card);
        if s.file.is_some() {
            let line = prompt(w, bar, "Line", &s.draft.line, 32.);
            w.get_mut::<Layout>(line).unwrap().width = Size::Px(72.);
            w.insert(line, Radius(visual::CONTROL_RADIUS));
            // One line, centred in its field.
            w.get_mut::<Layout>(line).unwrap().padding = 0.;
            w.insert(line, RetainLabelBox);
            w.insert(
                line,
                LabelBox {
                    inset_x: 8.,
                    inset_y: 6.,
                    min_height: 32.,
                },
            );
            s.line = Some(line);
            button(
                w,
                bar,
                s,
                if s.draft.old { "Old side" } else { "New side" },
                Action::Side,
                !busy,
            );
            button(
                w,
                bar,
                s,
                "Add comment",
                Action::Comment,
                usable && s.file.as_ref().is_some_and(|(_, v)| !v.is_null()),
            );
        } else if allowed(&review, "review") {
            // Where an approval lands is a setting of the answer, not a
            // third answer: a quiet menu, like the chat's pickers.
            let id = next();
            let label = format!(
                "{}  ⌄",
                if s.strategy {
                    "Apply to starting branch"
                } else {
                    "Keep reviewed branch"
                }
            );
            let mut props = ButtonProps::new(&label, HostIntent::Command(id));
            props.variant = controls::ButtonVariant::Quiet;
            props.enabled = !busy;
            props.name = Some("When approved".into());
            let h = controls::Button::mount(w, bar, UiId(id), props).unwrap();
            w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(28.);
            w.insert(
                h.root,
                visual::FitLabel {
                    label: h.label,
                    extra: 2.,
                    min: 24.,
                    max: 240.,
                },
            );
            w.insert(
                h.label,
                rndr_ui::UiStyle {
                    typography: Some(Typography::Secondary),
                    foreground: Some(Token::Secondary.into()),
                    ..Default::default()
                },
            );
            s.strategy_button = Some(h.root);
            s.actions.insert(id, Action::StrategyMenu);
        }
        spacer(w, bar);
        button(
            w,
            bar,
            s,
            "Request changes",
            Action::Request,
            usable && allowed(&review, "review"),
        );
        button(
            w,
            bar,
            s,
            "Approve",
            Action::Approve,
            usable && approvable(&review),
        );
        if allowed(&review, "apply") {
            button(
                w,
                bar,
                s,
                "Apply approved decision",
                Action::Apply,
                usable && !string(&review["decision"], "id").is_empty(),
            );
        }
        if !allowed(&review, "review") {
            caption(
                w,
                form,
                &string(&review["allowed_actions"]["review"], "reason"),
            );
        }
        if busy {
            caption(w, form, "Submitting once · no automatic retries");
        }
        if s.uncertain {
            caption(w, form, "Refresh required before any further decision.");
        }
    }
}
fn short(s: &str) -> &str {
    s.get(..s.len().min(12)).unwrap_or(s)
}
