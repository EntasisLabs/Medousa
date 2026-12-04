//! The controls that float over the canvas, after medousa-home's editor: the
//! project's name and layers at the top left, history and style at the top
//! right, zoom at the bottom left, and the tools along the bottom with the
//! selection's actions above them. RNDR's canvas view leaves presses on these
//! controls to them.
//!
//! Every control is drawn again in place ([`Draw`]), so one under the pointer
//! or the keyboard stays there while the canvas changes around it.
use super::ask::Source;
use super::*;
use crate::menus::{self, Menu};
use crate::native_style as visual;
use rndr_canvas::{Alignment, Axis, Camera, SceneIndex, ShapeKind, Vec2};
use rndr_canvas_ui::editor::{StyleChange, Tool};
use rndr_canvas_ui::view::ClipboardEdit;
use rndr_ui::controls::{ButtonProps, ButtonVariant, IconButton, NavigationMeta, NavigationRow};
use rndr_ui::{Token, Typography, UiColor, UiId, UiStyle, text};

/// medousa-home's `canvasColors`.
pub(crate) const COLORS: [(&str, &str); 9] = [
    ("Ink", "#393e33"),
    ("Gray", "#83918a"),
    ("Purple", "#9474dc"),
    ("Blue", "#4e75d9"),
    ("Teal", "#4f9eaf"),
    ("Amber", "#d79737"),
    ("Green", "#3b9a70"),
    ("Pink", "#d16d8e"),
    ("Red", "#d76956"),
];
/// medousa-home's `canvasSizes`: name, stroke width, text size.
const SIZES: [(&str, f64, f64); 4] = [
    ("S", 2., 20.),
    ("M", 4., 32.),
    ("L", 7., 48.),
    ("XL", 12., 72.),
];
const SHAPES: [(Tool, Icon, &str); 5] = [
    (Tool::Rectangle, Icon::Square, "Rectangle"),
    (Tool::Ellipse, Icon::Circle, "Ellipse"),
    (Tool::Line, Icon::Minus, "Line"),
    (Tool::Arrow, Icon::MoveUpRight, "Arrow"),
    (Tool::Frame, Icon::Frame, "Frame"),
];
const TOOLS: [(Tool, Icon, &str); 5] = [
    (Tool::Select, Icon::MousePointer2, "Select (V)"),
    (Tool::Hand, Icon::Hand, "Move (H)"),
    (Tool::Pen, Icon::PenTool, "Draw (P)"),
    (Tool::Highlighter, Icon::PenLine, "Highlight (Y)"),
    (Tool::Eraser, Icon::Eraser, "Erase (E)"),
];
/// RNDR's canvas has tools whose shapes the workshop cannot save, each with
/// its own key.
pub(super) fn offered(tool: Tool) -> bool {
    tool == Tool::Text || is_shape(tool) || TOOLS.iter().any(|(t, ..)| *t == tool)
}
const INSET: f32 = 12.;
/// The bars at the top and bottom, which a fitted board stays clear of.
const TOP: f32 = 56.;
const BOTTOM: f32 = 72.;
const DETAILS: f32 = 264.;
const ASK: f32 = 440.;
/// RNDR's overview and its margins.
const OVERVIEW: f32 = 232.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fill {
    None,
    Soft,
    Solid,
}
impl Fill {
    fn of(fill: &str) -> Self {
        let fill = fill.trim();
        if fill.is_empty() || fill.eq_ignore_ascii_case("transparent") {
            Fill::None
        } else if fill.len() == 9 && fill.ends_with("24") {
            Fill::Soft
        } else {
            Fill::Solid
        }
    }
    /// medousa-home's `fillValue`: a 14% wash of the color, or the color.
    fn value(self, color: &str) -> String {
        match self {
            Fill::None => "transparent".into(),
            Fill::Soft => format!("{}24", &color[..7.min(color.len())]),
            Fill::Solid => color.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Do {
    Tool(Tool),
    Shapes,
    Palette,
    Details,
    Project,
    Color(&'static str),
    Size(usize),
    Fill(Fill),
    ZoomMenu,
    ZoomIn,
    ZoomOut,
    ZoomFull,
    Fit,
    FitSelection,
    Overview,
    Undo,
    Redo,
    Group,
    Ungroup,
    AlignMenu,
    ArrangeMenu,
    Align(Alignment),
    Distribute(Axis),
    Arrange(bool),
    Clipboard(ClipboardEdit),
    SelectAll,
    Duplicate,
    Delete,
    Layer(String),
    Visible(String),
    Lock(String),
    LockSelection,
    Retry,
    Dismiss,
    Image,
    Ask,
    AskSend,
    AskPreview(bool),
    AskUse,
    AskDismiss,
    AskRetry,
    AskConversation,
}

pub(crate) struct Chrome {
    body: Entity,
    /// Beside the project's name: what the tool does, or that it is saving.
    note: Entity,
    noted: bool,
    title: Entity,
    notice: Entity,
    details: Entity,
    top_right: Entity,
    palette: Entity,
    bottom: Entity,
    ask: Entity,
    selection: Entity,
    shapes: Entity,
    strip: Entity,
    zoom: Entity,
    palette_open: bool,
    shapes_open: bool,
    details_open: bool,
    /// The overview shows where there is room for it and more to see.
    overview: bool,
    /// Whether part of the board is out of view, and what that was read from.
    beyond: bool,
    looked: Option<(u64, Camera, [f32; 2])>,
    /// A board opens whole, once the canvas has a size.
    pub(super) fit: bool,
    signature: String,
}

impl Chrome {
    pub(super) fn redraw(&mut self) {
        self.signature.clear();
    }
}

fn panel(w: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = w.spawn((layout,));
    set_parent(w, e, parent);
    e
}
fn align(w: &mut World, e: Entity, items: Items, justify: Justify) {
    w.insert(e, Align { items, justify });
}

/// A floating group over the canvas. It rests on someone's drawing, so it
/// keeps its own fill where other floating chrome turns to clear glass.
fn floating(w: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = panel(
        w,
        parent,
        Layout {
            width: Size::Hug,
            height: Size::Hug,
            ..layout
        },
    );
    visual::surface(w, e, visual::Surface::Floating);
    w.remove::<crate::shell_appearance::FloatingSurface>(e);
    w.insert(e, rndr_ui::SurfaceAppearance::Solid(Token::Overlay.into()));
    w.insert(e, CornerSmoothing::CONTINUOUS);
    e
}
fn bar() -> Layout {
    Layout {
        padding: 4.,
        gap: 2.,
        ..Layout::row()
    }
}
fn sheet() -> Layout {
    Layout {
        padding: 10.,
        gap: 8.,
        ..Layout::column()
    }
}

pub(super) fn mount(w: &mut World, body: Entity, slot: Entity) -> Chrome {
    // Clear containers leave the canvas its presses.
    let holder = |w: &mut World, parent, layout: Layout, at: Option<Absolute>| {
        let e = panel(
            w,
            parent,
            Layout {
                width: Size::Hug,
                height: Size::Hug,
                ..layout
            },
        );
        w.insert(e, PointerPassThrough);
        if let Some(at) = at {
            w.insert(e, at);
        }
        e
    };
    let at =
        |left: Option<f32>, top: Option<f32>, right: Option<f32>, bottom: Option<f32>| Absolute {
            left,
            top,
            right,
            bottom,
        };
    let gap = |gap, layout| Layout { gap, ..layout };
    let corner = at(Some(INSET), Some(INSET), None, None);
    let top_left = holder(w, body, gap(8., Layout::column()), Some(corner));
    align(w, top_left, Items::Start, Justify::Start);
    let first = holder(w, top_left, gap(10., Layout::row()), None);
    align(w, first, Items::Center, Justify::Start);
    let title = floating(w, first, bar());
    let note = floating(w, first, bar());
    let notice = floating(w, top_left, bar());
    let details = floating(
        w,
        top_left,
        Layout {
            padding: 6.,
            gap: 1.,
            ..Layout::column()
        },
    );
    w.get_mut::<Layout>(details).unwrap().width = Size::Px(DETAILS);
    w.insert(details, Scroll::default());
    let top_right = floating(w, body, bar());
    w.insert(top_right, at(None, Some(INSET), Some(INSET), None));
    let palette = floating(w, body, sheet());
    w.insert(palette, at(None, Some(TOP + 4.), Some(INSET), None));
    let low = at(Some(INSET), None, None, Some(INSET));
    let bottom = holder(w, body, gap(8., Layout::column()), Some(low));
    align(w, bottom, Items::Center, Justify::Start);
    let ask = floating(w, bottom, sheet());
    w.get_mut::<Layout>(ask).unwrap().width = Size::Px(ASK);
    let selection = floating(w, bottom, bar());
    let shapes = floating(w, bottom, bar());
    let strip = floating(w, bottom, bar());
    let zoom = floating(w, body, bar());
    w.insert(zoom, low);
    for e in [title, notice, top_right, selection, shapes, strip, zoom] {
        align(w, e, Items::Center, Justify::Start);
    }
    for e in [notice, details, palette, ask, selection, shapes] {
        w.insert(e, Hidden);
    }
    menus::attach(w, slot, move |w| context(w, slot));
    Chrome {
        body,
        note,
        noted: false,
        title,
        notice,
        details,
        top_right,
        palette,
        bottom,
        ask,
        selection,
        shapes,
        strip,
        zoom,
        palette_open: false,
        shapes_open: false,
        details_open: false,
        overview: true,
        beyond: false,
        looked: None,
        fit: false,
        signature: String::new(),
    }
}

/// Which piece of its group an entity is.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key(u64);
impl Component for Key {}
/// Create's other controls count up from `0x4352_1000`.
fn key(of: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    of.hash(&mut h);
    0x4353_0000_0000_0000 | (h.finish() & 0x0000_ffff_ffff_fff0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    /// Open, or waiting for you.
    On,
    /// The tool in hand, or the next step.
    Chosen,
}
fn on(yes: bool) -> Look {
    if yes { Look::On } else { Look::Plain }
}

/// Draws a group again. A piece drawn under the key it had keeps its entity;
/// one not drawn this time goes.
struct Draw<'a> {
    w: &'a mut World,
    s: &'a mut State,
    root: Entity,
    drawn: Vec<Entity>,
}

fn draw(w: &mut World, s: &mut State, root: Entity, f: impl FnOnce(&mut Draw)) {
    let mut d = Draw {
        w,
        s,
        root,
        drawn: vec![],
    };
    f(&mut d);
    let Draw { w, drawn, .. } = d;
    let mut order = drawn.clone();
    for e in children_of(w, root) {
        if drawn.contains(&e) {
            continue;
        }
        if !w.has::<Key>(e) {
            order.push(e);
            continue;
        }
        if let Some(f) = w.resource::<Focus>().and_then(|f| f.entity)
            && crate::surfaces::descendant(w, f, e)
        {
            w.resource_mut::<Focus>().unwrap().entity = None;
        }
        despawn(w, e);
    }
    if let Some(c) = w.get_mut::<Children>(root)
        && c.list != order
    {
        c.list = order;
    }
}

impl Draw<'_> {
    fn keep(&mut self, e: Entity, id: u64) {
        if !self.w.has::<Key>(e) {
            self.w.insert(e, Key(id));
        }
        self.drawn.push(e);
    }
    /// A piece that is not a control, and whether it is new.
    fn piece(&mut self, name: &str, new: impl FnOnce(&mut World, Entity) -> Entity) -> Entity {
        let id = key(name);
        let old = children_of(self.w, self.root)
            .into_iter()
            .find(|e| self.w.get::<Key>(*e) == Some(&Key(id)));
        let e = old.unwrap_or_else(|| new(self.w, self.root));
        self.keep(e, id);
        e
    }
    fn within(&mut self, root: Entity, f: impl FnOnce(&mut Draw)) {
        draw(self.w, self.s, root, f);
    }
    fn row(&mut self, name: &str, gap: f32, f: impl FnOnce(&mut Draw)) -> Entity {
        let e = self.piece(name, |w, p| {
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
            align(w, e, Items::Center, Justify::Start);
            e
        });
        self.within(e, f);
        e
    }
    fn register(&mut self, a: Do) -> u64 {
        let id = key(&format!("{a:?}"));
        self.s.actions.insert(id, Action::Canvas(a));
        id
    }
    fn icon(&mut self, icon: Icon, name: &str, a: Do, look: Look, enabled: bool) -> Entity {
        let id = self.register(a);
        let mut props = ButtonProps::new(name, HostIntent::Command(id));
        props.enabled = enabled;
        props.variant = match look {
            Look::Chosen => ButtonVariant::Primary,
            _ => ButtonVariant::Quiet,
        };
        let (w, p) = (&mut *self.w, self.root);
        let h = IconButton::icon(w, p, UiId(id), icon, name, props).unwrap();
        w.insert(h.label, LabelBox::CONTENT);
        w.insert(h.root, SelectedState(look != Look::Plain));
        visual::action_hint(w, h.root, name);
        let square = Layout {
            width: Size::Px(visual::ACTION_SIZE),
            height: Size::Px(visual::ACTION_SIZE),
            ..Layout::row()
        };
        if !w.has::<Key>(h.root) {
            w.insert(h.root, square);
            fill(w, h);
        }
        wash(w, h.root, look == Look::On);
        self.keep(h.root, id);
        h.root
    }
    /// A quiet action named in words, as the calendar's "Today".
    fn word(&mut self, name: &str, a: Do, look: Look, enabled: bool) -> Entity {
        let id = self.register(a);
        let mut props = ButtonProps::new(name, HostIntent::Command(id));
        props.enabled = enabled;
        let meta = NavigationMeta {
            selected: look != Look::Plain,
            ..Default::default()
        };
        let w = &mut *self.w;
        let h = NavigationRow::mount(w, self.root, UiId(id), props, meta).unwrap();
        let l = w.get_mut::<Layout>(h.root).unwrap();
        (l.height, l.padding) = (Size::Px(28.), 0.);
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
        self.keep(h.root, id);
        h.root
    }
    /// One of a few, in a well.
    fn choice(&mut self, name: &str, options: Vec<(&str, bool, Do)>) {
        let well = self.piece(name, |w, p| {
            let layout = Layout {
                width: Size::Hug,
                height: Size::Hug,
                padding: 2.,
                gap: 2.,
                ..Layout::row()
            };
            visual::inset_well(w, p, layout, visual::CONTROL_RADIUS + 2.)
        });
        let first = key(name);
        let names: Vec<_> = options.iter().map(|(n, on, _)| (*n, *on)).collect();
        visual::palette_tabs(self.w, well, first, &names, 90.);
        for (i, (.., a)) in options.into_iter().enumerate() {
            self.s.actions.insert(first + i as u64, Action::Canvas(a));
        }
    }
    /// A short line at its own width.
    fn caption(&mut self, name: &str, value: &str) -> Entity {
        let e = self.piece(name, |w, p| {
            let e = text(w, p, "", Typography::Secondary).unwrap();
            w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
            visual::section_heading(w, e);
            e
        });
        self.say(e, value);
        e
    }
    /// Text that wraps in the room there is.
    fn prose(&mut self, name: &str, value: &str) -> Entity {
        let e = self.piece(name, |w, p| {
            let e = text(w, p, "", Typography::Secondary).unwrap();
            w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
            w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
            e
        });
        self.say(e, value);
        e
    }
    fn say(&mut self, e: Entity, value: &str) {
        let label = self.w.get_mut::<Label>(e).unwrap();
        if label.text != value {
            label.text = value.into();
        }
    }
    fn divider(&mut self, name: &str) {
        self.piece(name, |w, p| {
            let e = panel(
                w,
                p,
                Layout {
                    width: Size::Px(1.),
                    height: Size::Px(20.),
                    ..Layout::column()
                },
            );
            visual::plane(w, e, Token::SubtleStroke);
            e
        });
    }
    /// A color on a quiet button, which keeps focus, hover and activation.
    fn swatch(&mut self, name: &str, color: &str, a: Do, chosen: bool) -> Entity {
        let root = self.icon(Icon::Circle, name, a, Look::Plain, true);
        let w = &mut *self.w;
        w.insert(root, SelectedState(chosen));
        let dot = children_of(w, root).into_iter().find(|e| w.has::<Dot>(*e));
        let dot = dot.unwrap_or_else(|| {
            // The dot is the glyph; the label keeps the accessible name.
            let clear = UiColor::Explicit(Color::TRANSPARENT);
            let mut inner = children_of(w, root);
            while let Some(e) = inner.pop() {
                if w.has::<Label>(e) {
                    let style = UiStyle {
                        foreground: Some(clear),
                        ..Default::default()
                    };
                    w.insert(e, style);
                }
                inner.extend(children_of(w, e));
            }
            let size = Size::Px(18.);
            let dot = panel(
                w,
                root,
                Layout {
                    width: size,
                    height: size,
                    ..Layout::column()
                },
            );
            w.insert(dot, Dot);
            w.insert(dot, IgnorePointer);
            w.insert(dot, Radius(9.));
            let at = (visual::ACTION_SIZE - 18.) / 2.;
            w.insert(
                dot,
                Absolute {
                    left: Some(at),
                    top: Some(at),
                    ..Default::default()
                },
            );
            dot
        });
        w.insert(dot, rndr_canvas_ui::paint::parse_color(color));
        let (color, width) = match chosen {
            true => (visual::color(w, Token::Text), 2.),
            false => (visual::color(w, Token::Tertiary), 1.),
        };
        w.insert(dot, Border { color, width });
        root
    }
}
/// The face takes the whole button, with the label in its middle.
fn fill(w: &mut World, h: rndr_ui::controls::ControlHandle) {
    let mut at = h.label;
    while let Some(layer) = w.get::<Parent>(at).map(|p| p.entity)
        && layer != h.root
    {
        if let Some(l) = w.get_mut::<Layout>(layer) {
            (l.width, l.height) = (Size::Fill, Size::Fill);
        }
        w.insert(layer, Align::center());
        at = layer;
    }
    w.get_mut::<Layout>(h.label).unwrap().width = Size::Hug;
}
struct Dot;
impl Component for Dot {}

/// What is open sits on the selected wash.
fn wash(w: &mut World, root: Entity, on: bool) {
    let Some(face) = visual::label_face(w, root) else {
        return;
    };
    // Face and border layer together, so it covers the whole control.
    let border = w.get::<Parent>(face).map(|p| p.entity);
    for layer in [Some(face), border.filter(|b| *b != root)]
        .into_iter()
        .flatten()
    {
        if on {
            visual::plane(w, layer, Token::Selected);
        } else {
            w.remove::<UiStyle>(layer);
        }
    }
}

fn is_shape(tool: Tool) -> bool {
    SHAPES.iter().any(|(t, ..)| *t == tool)
}

/// Words beside buttons.
const SPACED: LabelBox = LabelBox {
    inset_x: 8.,
    inset_y: 6.,
    min_height: 28.,
};

/// What the controls show, so they are drawn again only when that changes.
#[derive(Debug)]
struct Snapshot {
    title: String,
    tool: Tool,
    selection: Vec<String>,
    groups: bool,
    texts: bool,
    shapes: bool,
    stroke: String,
    fill: Fill,
    width: f64,
    font: f64,
    zoom: u32,
    undo: bool,
    redo: bool,
    editing: bool,
    revision: u64,
    /// Topmost first, while they show: id, label, depth, visible, locked.
    layers: Vec<(String, String, usize, bool, bool)>,
}

/// The layer list, topmost first, each group's or frame's children under it.
fn layers(nodes: &[Node]) -> Vec<(String, String, usize, bool, bool)> {
    fn walk(
        nodes: &[Node],
        parent: Option<&str>,
        depth: usize,
        out: &mut Vec<(String, String, usize, bool, bool)>,
    ) {
        for n in nodes
            .iter()
            .rev()
            .filter(|n| n.parent_id.as_deref() == parent)
        {
            let mut label = n.label();
            if let Some(first) = label.get(..1) {
                label = first.to_uppercase() + &label[1..];
            }
            out.push((n.id.clone(), label, depth, n.visible, n.locked));
            if depth < 8 {
                walk(nodes, Some(&n.id), depth + 1, out);
            }
        }
    }
    let mut out = vec![];
    walk(nodes, None, 0, &mut out);
    out
}

fn snapshot(v: &CanvasView, details: bool) -> Snapshot {
    let e = &v.editor;
    let nodes = e.nodes();
    let picked: Vec<&Node> = nodes
        .iter()
        .filter(|n| e.selection().contains(&n.id))
        .collect();
    Snapshot {
        title: match e.mutation().document.title.trim() {
            "" => "Untitled canvas".into(),
            title => title.into(),
        },
        revision: e.mutation().document.revision,
        tool: e.tool(),
        selection: e.selection().to_vec(),
        groups: picked.iter().any(|n| matches!(n.content, Content::Group)),
        texts: !picked.is_empty()
            && picked
                .iter()
                .all(|n| matches!(n.content, Content::Text { .. })),
        shapes: picked.iter().any(|n| {
            matches!(&n.content, Content::Shape { shape, .. } if *shape != ShapeKind::Line)
                || matches!(n.content, Content::Frame { .. })
        }),
        stroke: e.style.stroke.clone(),
        fill: Fill::of(&e.style.fill),
        width: e.style.stroke_width,
        font: e.style.font_size,
        zoom: (e.camera.zoom * 100.).round().max(1.) as u32,
        undo: e.mutation().can_undo,
        redo: e.mutation().can_redo,
        editing: e.editing_text().is_some(),
        layers: if details { layers(&nodes) } else { vec![] },
    }
}

/// medousa-home's hint for the current tool and selection.
fn hint(n: &Snapshot) -> String {
    if n.editing {
        return "Type here · Esc to finish".into();
    }
    match n.tool {
        Tool::Select if n.selection.len() > 1 => {
            format!("{} selected · Shift adds · ⌘G groups", n.selection.len())
        }
        Tool::Select if !n.selection.is_empty() => "Drag the round handle to rotate".into(),
        Tool::Select => String::new(),
        Tool::Hand => "Drag to move".into(),
        Tool::Pen | Tool::Highlighter => "Draw freely · Esc returns to Select".into(),
        Tool::Eraser => "Erase · Esc returns to Select".into(),
        Tool::Text => "Click to type".into(),
        Tool::Frame => "Drag to add a frame".into(),
        _ => "Drag to draw · release to select".into(),
    }
}

/// Comes in with a short fade, and goes at once.
fn show(w: &mut World, e: Entity, shown: bool) {
    if !shown {
        if !w.has::<Hidden>(e) {
            w.insert(e, Hidden);
        }
    } else if w.has::<Hidden>(e) {
        w.remove::<Hidden>(e);
        if w.resource::<Time>().is_some_and(|t| !t.delta.is_zero()) {
            motion::set(w, e, motion::Prop::Opacity, 0.);
            visual::ease(w, e, motion::Prop::Opacity, 1.);
        }
    }
}

pub(super) fn render(w: &mut World, s: &mut State) {
    let details_open = s.chrome.details_open;
    let Some(n) = w
        .resource::<CanvasView>()
        .map(|v| snapshot(v, details_open))
    else {
        return;
    };
    let c = &s.chrome;
    let signature = format!(
        "{n:?}|{}{}{}|{}|{:?}|{}|{}",
        c.palette_open,
        c.shapes_open,
        c.details_open,
        s.importing.is_some(),
        s.status,
        s.message,
        s.ask.signature(),
    );
    if signature == s.chrome.signature {
        return;
    }
    s.chrome.signature = signature;
    s.actions.retain(|_, a| !matches!(a, Action::Canvas(_)));

    let root = s.chrome.title;
    draw(w, s, root, |d| {
        d.icon(Icon::Layers, "Layers", Do::Details, on(details_open), true);
        d.word(&n.title, Do::Project, Look::Plain, true);
    });
    let (saving, stalled) = s.status;
    let mut note = hint(&n);
    if note.is_empty() && saving && !stalled {
        note = "Saving…".into();
    }
    // It keeps its words while it has none to show.
    if !note.is_empty() {
        let root = s.chrome.note;
        draw(w, s, root, |d| {
            let e = d.caption("note", &note);
            d.w.insert(e, SPACED);
        });
    }
    s.chrome.noted = !note.is_empty();
    let root = s.chrome.notice;
    let message = s.message.clone();
    show(w, root, stalled || !message.is_empty());
    draw(w, s, root, |d| {
        let text = match stalled {
            true => "Not saved. Your edits are kept here.",
            false => &message,
        };
        let e = d.caption("notice", text);
        let wide = visual::FitLabel {
            label: e,
            extra: 4.,
            min: 0.,
            max: 340.,
        };
        d.w.insert(e, wide);
        d.w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
        if stalled || d.s.creating.is_some() {
            d.word("Retry", Do::Retry, Look::Plain, true);
        } else {
            d.icon(Icon::X, "Dismiss", Do::Dismiss, Look::Plain, true);
        }
    });
    let root = s.chrome.details;
    show(w, root, details_open);
    draw(w, s, root, |d| layer_rows(d, &n));

    let palette = s.chrome.palette_open && n.tool != Tool::Hand;
    let root = s.chrome.top_right;
    draw(w, s, root, |d| {
        d.icon(Icon::Undo2, "Undo", Do::Undo, Look::Plain, n.undo);
        d.icon(Icon::Redo2, "Redo", Do::Redo, Look::Plain, n.redo);
        d.divider("style");
        let style = d.swatch("Style", &n.stroke, Do::Palette, false);
        wash(d.w, style, palette);
    });
    let root = s.chrome.palette;
    show(w, root, palette);
    draw(w, s, root, |d| style(d, &n));

    let root = s.chrome.ask;
    let asking = s.ask.open;
    show(w, root, asking);
    if asking {
        draw(w, s, root, |d| ask_panel(d, &n));
    } else {
        s.ask.field = None;
    }
    let picked = n.tool == Tool::Select && !n.selection.is_empty() && !n.editing;
    let root = s.chrome.selection;
    show(w, root, picked && !asking);
    draw(w, s, root, |d| {
        let count = d.caption("count", &format!("{} selected", n.selection.len()));
        d.w.insert(count, SPACED);
        if n.selection.len() > 1 {
            d.icon(Icon::Group, "Group selection", Do::Group, Look::Plain, true);
        }
        if n.groups {
            let name = "Ungroup selection";
            d.icon(Icon::Ungroup, name, Do::Ungroup, Look::Plain, true);
        }
        d.word("Align", Do::AlignMenu, Look::Plain, true);
        d.word("Arrange", Do::ArrangeMenu, Look::Plain, true);
        let name = "Duplicate selection";
        d.icon(Icon::CopyPlus, name, Do::Duplicate, Look::Plain, true);
        let name = "Delete selection";
        d.icon(Icon::Trash2, name, Do::Delete, Look::Plain, true);
    });
    let root = s.chrome.shapes;
    let shapes_open = s.chrome.shapes_open;
    show(w, root, shapes_open);
    draw(w, s, root, |d| {
        for (tool, glyph, name) in SHAPES {
            d.icon(glyph, name, Do::Tool(tool), chosen(n.tool == tool), true);
        }
    });
    let root = s.chrome.strip;
    draw(w, s, root, |d| {
        for (tool, glyph, name) in TOOLS {
            d.icon(glyph, name, Do::Tool(tool), chosen(n.tool == tool), true);
        }
        // The shape in hand stands for the rest.
        let shape = SHAPES.iter().find(|(t, ..)| *t == n.tool);
        let look = match shape {
            Some(_) => Look::Chosen,
            None => on(shapes_open),
        };
        let glyph = shape.map_or(Icon::Shapes, |(_, glyph, _)| *glyph);
        d.icon(glyph, "Shapes (R)", Do::Shapes, look, true);
        let look = chosen(n.tool == Tool::Text);
        d.icon(Icon::Type, "Text (T)", Do::Tool(Tool::Text), look, true);
        d.divider("extras");
        let idle = d.s.importing.is_none();
        d.icon(Icon::ImagePlus, "Add image", Do::Image, Look::Plain, idle);
        // Lit while open, or while a proposal waits for a decision.
        let waiting = d.s.ask.view.as_ref().is_some_and(|v| v.ready());
        let look = on(asking || waiting);
        d.icon(Icon::Sparkles, "Ask Medousa", Do::Ask, look, true);
    });
    let root = s.chrome.zoom;
    draw(w, s, root, |d| {
        d.icon(Icon::Minus, "Zoom out", Do::ZoomOut, Look::Plain, true);
        let percent = format!("{}%", n.zoom);
        let e = d.word(&percent, Do::ZoomMenu, Look::Plain, true);
        d.w.get_mut::<Semantics>(e).unwrap().name = Some(format!("Zoom, {percent}"));
        d.icon(Icon::Plus, "Zoom in", Do::ZoomIn, Look::Plain, true);
    });
}
fn chosen(yes: bool) -> Look {
    if yes { Look::Chosen } else { Look::Plain }
}

fn layer_rows(d: &mut Draw, n: &Snapshot) {
    if n.layers.is_empty() {
        d.prose("empty", "Nothing on the canvas yet.");
    }
    for (id, label, depth, visible, locked) in &n.layers {
        d.row(id, 0., |d| {
            if *depth > 0 {
                let width = Size::Px(14. * *depth as f32);
                let indent = d.piece("indent", |w, p| panel(w, p, Layout::row()));
                d.w.get_mut::<Layout>(indent).unwrap().width = width;
            }
            let picked = n.selection.contains(id);
            let pick = d.word(label, Do::Layer(id.clone()), on(picked), !*locked);
            d.w.remove::<visual::FitLabel>(pick);
            d.w.get_mut::<Layout>(pick).unwrap().width = Size::Fill;
            let (glyph, name) = match visible {
                true => (Icon::Eye, "Hide layer"),
                false => (Icon::EyeOff, "Show layer"),
            };
            d.icon(glyph, name, Do::Visible(id.clone()), Look::Plain, true);
            let name = match locked {
                true => "Unlock layer",
                false => "Lock layer",
            };
            d.icon(Icon::Lock, name, Do::Lock(id.clone()), on(*locked), true);
        });
    }
}

fn style(d: &mut Draw, n: &Snapshot) {
    let context = match n.selection.len() {
        0 if n.tool == Tool::Select => "Selection".to_string(),
        0 => "Next object".into(),
        k => format!("{k} selected"),
    };
    let head = d.row("head", 6., |d| {
        d.caption("context", &context);
        let name = "Hide style palette";
        d.icon(Icon::X, name, Do::Palette, Look::Plain, true);
    });
    align(d.w, head, Items::Center, Justify::SpaceBetween);
    if n.tool != Tool::Eraser {
        let colors = d.row("colors", 2., |d| {
            for (name, color) in COLORS {
                let chosen = n.stroke.eq_ignore_ascii_case(color);
                d.swatch(name, color, Do::Color(color), chosen);
            }
        });
        d.w.get_mut::<Layout>(colors).unwrap().width = Size::Px(5. * 34.);
        d.w.insert(colors, Wrap { line_gap: 2. });
    }
    d.caption("size", "Size");
    let text_sized = n.tool == Tool::Text || (n.tool == Tool::Select && n.texts);
    let sizes = SIZES
        .into_iter()
        .enumerate()
        .map(|(i, (name, width, font))| {
            let chosen = match text_sized {
                true => n.font == font,
                false => n.width == width,
            };
            (name, chosen, Do::Size(i))
        });
    d.choice("sizes", sizes.collect());
    if matches!(n.tool, Tool::Rectangle | Tool::Ellipse | Tool::Frame)
        || (n.tool == Tool::Select && n.shapes)
    {
        d.caption("fill", "Fill");
        let fills = [
            ("None", Fill::None),
            ("Soft", Fill::Soft),
            ("Solid", Fill::Solid),
        ];
        let fills = fills.map(|(name, fill)| (name, n.fill == fill, Do::Fill(fill)));
        d.choice("fills", fills.into());
    }
}

/// What is selected, the prompt, and the latest request.
fn ask_panel(d: &mut Draw, n: &Snapshot) {
    d.row("head", 6., |d| {
        let about = match n.selection.len() {
            0 => "Select an object or frame to work with Medousa".to_string(),
            1 => "1 object selected".into(),
            k => format!("{k} objects selected"),
        };
        d.prose("about", &about);
        let name = "Close Ask Medousa";
        d.icon(Icon::X, name, Do::Ask, Look::Plain, true);
    });
    let executing = d.s.ask.executing();
    let sending = d.s.ask.sending();
    let busy = sending || d.s.ask.pending.is_some() || executing;
    let well = d.piece("prompt", |w, p| {
        let layout = Layout {
            width: Size::Fill,
            height: Size::Hug,
            padding: 4.,
            gap: 4.,
            ..Layout::row()
        };
        let well = visual::inset_well(w, p, layout, visual::COMPOSER_RADIUS - 4.);
        align(w, well, Items::End, Justify::Start);
        well
    });
    d.within(well, |d| {
        let field = d.piece("field", |w, p| {
            view::field(w, p, "Ask about selected work", visual::ACTION_SIZE)
        });
        let draft = d.s.ask.draft.clone();
        d.say(field, &draft);
        if busy {
            d.w.remove::<Focusable>(field);
            d.w.remove::<Prompt>(field);
        } else if !d.w.has::<Focusable>(field) {
            d.w.insert(field, Focusable);
            let prompt = Prompt {
                submit_on_enter: true,
                max_lines: 4,
                ..Default::default()
            };
            d.w.insert(field, prompt);
        }
        let refining =
            d.s.ask
                .view
                .as_ref()
                .is_some_and(|v| v.source == Source::Job);
        let hint = match refining {
            true => "Keep refining this direction…",
            false => "Make this feel a little more playful…",
        };
        d.w.insert(field, Placeholder::new(hint));
        if d.s.ask.field != Some(field) {
            d.s.ask.field = Some(field);
            request_focus(d.w, field);
        }
        if executing {
            let name = "Cancel creative request";
            d.icon(Icon::Square, name, Do::AskDismiss, Look::Plain, !sending);
        } else {
            let ready = !busy && !n.selection.is_empty();
            let name = "Create a proposal";
            d.icon(Icon::ArrowUp, name, Do::AskSend, Look::Chosen, ready);
        }
    });

    // The latest request, as medousa-home words it.
    let view = d.s.ask.view.clone();
    if sending && d.s.ask.pending.is_some() {
        d.prose("status", "Sending request…");
    } else if d.s.ask.pending.is_some() {
        let kept = "Your request is saved here. Retry to confirm it was received.";
        d.prose("status", kept);
        d.word("Retry request", Do::AskRetry, Look::Plain, true);
    } else if let Some(v) = &view {
        use medousa_types::CreativeJobStatus as S;
        match v.status {
            S::Queued | S::Dispatching | S::Running => {
                d.prose("status", "Working on your selection…");
            }
            S::Ready | S::Stale if v.ready() => proposal(d, n, v),
            S::Accepted => {
                d.prose("status", "Applied to the canvas. You can undo this change.");
            }
            S::Cancelled => {
                d.prose("status", "Request cancelled. Your original is still here.");
            }
            S::Failed | S::Interrupted => {
                let lost = "This request couldn’t finish. Your original is still here.";
                d.prose("status", v.error.as_deref().unwrap_or(lost));
            }
            _ => {}
        }
        if !v.session.is_empty() {
            let name = "Open conversation";
            d.word(name, Do::AskConversation, Look::Plain, true);
        }
    }
    if let Some(error) = d.s.ask.error.clone() {
        d.prose("error", &error);
        if d.s.ask.decision.is_some() {
            d.word("Retry decision", Do::AskRetry, Look::Plain, !sending);
        }
    }
}

fn proposal(d: &mut Draw, n: &Snapshot, v: &ask::View) {
    use medousa_types::CreativeJobStatus as S;
    let sending = d.s.ask.sending();
    let stale = v.status == S::Stale || v.base.is_some_and(|b| b != n.revision);
    let head = d.row("proposal", 6., |d| {
        let from = match stale {
            true => "Medousa · Canvas updated",
            false => "Medousa · Preview",
        };
        d.caption("from", from);
        let name = "Dismiss proposal";
        d.icon(Icon::X, name, Do::AskDismiss, Look::Plain, !sending);
    });
    align(d.w, head, Items::Center, Justify::SpaceBetween);
    d.prose("status", v.label.as_deref().unwrap_or("Proposal"));
    if stale {
        let kept = "Keeps your latest canvas edits. Applying checks for conflicts again.";
        d.prose("stale", kept);
    }
    let choices = d.row("choices", 8., |d| {
        let preview = d.s.ask.preview;
        let sides = [
            ("Original", !preview, Do::AskPreview(false)),
            ("Preview", preview, Do::AskPreview(true)),
        ];
        d.choice("sides", sides.into());
        let id = d.register(Do::AskUse);
        let mut props = ButtonProps::new("Use this", HostIntent::Command(id));
        props.variant = ButtonVariant::Primary;
        props.enabled = !sending;
        let h = rndr_ui::controls::Button::mount(d.w, d.root, UiId(id), props).unwrap();
        d.w.insert(
            h.root,
            Layout {
                width: Size::Px(88.),
                height: Size::Px(visual::ACTION_SIZE),
                ..Layout::row()
            },
        );
        fill(d.w, h);
        d.keep(h.root, id);
    });
    align(d.w, choices, Items::Center, Justify::SpaceBetween);
}

/// Center the tools, size the layers to the canvas, and show the overview
/// where it clears both.
pub(super) fn place(w: &mut World, s: &mut State) {
    let c = &s.chrome;
    let Some(body) = w.get::<Rect>(c.body).copied().filter(|r| r.w > 0.) else {
        return;
    };
    let mut free = body.w;
    if let Some(bottom) = w.get::<Rect>(c.bottom).copied() {
        // A narrow canvas lifts the tools over the zoom.
        let zoom = w.get::<Rect>(c.zoom).map_or(0., |r| r.w);
        let left = ((body.w - bottom.w) / 2.).max(INSET).round();
        let lift = match left < zoom + 2. * INSET {
            true => INSET + 48.,
            false => INSET,
        };
        free = body.w - left - bottom.w;
        if let Some(at) = w.get_mut::<Absolute>(c.bottom)
            && (at.left, at.bottom) != (Some(left), Some(lift))
        {
            (at.left, at.bottom) = (Some(left), Some(lift));
        }
    }
    let asked = Size::Px(ASK.min(body.w - 2. * INSET));
    if let Some(l) = w.get_mut::<Layout>(c.ask)
        && l.width != asked
    {
        l.width = asked;
    }
    let rows = children_of(w, c.details);
    let natural = rows
        .iter()
        .filter_map(|e| w.get::<Rect>(*e).map(|r| r.h))
        .sum::<f32>()
        + rows.len().saturating_sub(1) as f32
        + 12.;
    let height = Size::Px(natural.min((body.h - TOP - BOTTOM - 60.).max(120.)).round());
    if let Some(l) = w.get_mut::<Layout>(c.details)
        && l.height != height
    {
        l.height = height;
    }
    // The hint gives way to the controls on the right.
    let right = w.get::<Rect>(c.top_right).map_or(0., |r| r.x);
    let crowded = w.get::<Rect>(c.title).map_or(0., |r| r.x + r.w) + 260. > right;
    let (note, noted) = (c.note, c.noted && !crowded);
    show(w, note, noted);
    let size = viewport(w, s);
    let looked = w
        .resource::<CanvasView>()
        .map(|v| (v.editor.generation(), v.editor.camera, size));
    if looked != s.chrome.looked {
        s.chrome.looked = looked;
        s.chrome.beyond = beyond(w, size);
    }
    let c = &s.chrome;
    let overview = c.overview && c.beyond && free >= OVERVIEW;
    if let Some(v) = w.resource_mut::<CanvasView>() {
        v.minimap = overview;
    }
    let open = w
        .resource::<CanvasView>()
        .is_some_and(|v| s.open.as_deref() == Some(v.editor.document_id()));
    if open && s.chrome.fit && w.get::<Rect>(s.slot).is_some_and(|r| r.w > 0.) {
        s.chrome.fit = false;
        let to = fitted(w, s, false);
        if let Some(v) = w.resource_mut::<CanvasView>() {
            v.editor.camera = to;
        }
    }
}

/// Part of the board is out of view.
fn beyond(w: &World, [width, height]: [f32; 2]) -> bool {
    let Some(v) = w.resource::<CanvasView>() else {
        return false;
    };
    let nodes = v.editor.nodes();
    let Some(b) = SceneIndex::new(&nodes).scene_bounds() else {
        return false;
    };
    let camera = v.editor.camera;
    let from = camera.scene_to_view(Vec2::new(b.x, b.y));
    let to = camera.scene_to_view(Vec2::new(b.x + b.width, b.y + b.height));
    from.x < 0. || from.y < 0. || to.x > width.into() || to.y > height.into()
}

fn viewport(w: &World, s: &State) -> [f32; 2] {
    w.get::<Rect>(s.slot).map_or([800., 600.], |r| [r.w, r.h])
}

fn measure(w: &World) -> Box<dyn rndr_canvas::TextMeasure> {
    match rndr_canvas_ui::paint::EngineMeasure::from_world(w) {
        Some(m) => Box::new(m),
        None => Box::new(rndr_canvas::EstimateMeasure),
    }
}

/// The whole board or the selection, clear of the bars.
fn fitted(w: &World, s: &State, selection: bool) -> Camera {
    let m = measure(w);
    let Some(v) = w.resource::<CanvasView>() else {
        return Camera::default();
    };
    let nodes = v.editor.nodes();
    let index = SceneIndex::with_measure(&nodes, m.as_ref());
    let bounds = selection
        .then(|| index.selection_bounds(v.editor.selection()))
        .flatten()
        .or_else(|| index.scene_bounds());
    if bounds.is_none() {
        return Camera::default();
    }
    let [width, height] = viewport(w, s);
    let room = (height - TOP - BOTTOM).max(80.);
    let mut to = Camera::fit(bounds, width.into(), room.into(), 24.);
    to.pan_y += f64::from(TOP);
    to
}

/// Glides there while a clock drives frames.
fn travel(w: &mut World, to: Camera) {
    let moving = w.resource::<Time>().is_some_and(|t| !t.delta.is_zero());
    let Some(v) = w.resource_mut::<CanvasView>() else {
        return;
    };
    if moving {
        v.glide_to(to);
    } else {
        v.editor.camera = to;
    }
}
fn zoom(w: &mut World, s: &State, to: impl FnOnce(f64) -> f64) {
    let [width, height] = viewport(w, s);
    let center = Vec2::new(f64::from(width) / 2., f64::from(height) / 2.);
    if let Some(camera) = w.resource::<CanvasView>().map(|v| v.editor.camera) {
        travel(w, camera.zoom_at(center, to(camera.zoom)));
    }
}

/// Items run between frames, through the same path as the buttons.
fn offer(menu: Menu, label: &str, a: Do) -> Menu {
    menu.item(label, move |w| {
        with_state(w, |w, s| run(w, s, a));
    })
}
fn shortcut(w: &World, shift: bool, letter: char) -> String {
    match (platform_of(w).primary_is_super(), shift) {
        (true, true) => format!("⇧⌘{letter}"),
        (true, false) => format!("⌘{letter}"),
        (false, true) => format!("Ctrl+Shift+{letter}"),
        (false, false) => format!("Ctrl+{letter}"),
    }
}
/// Under the control that opens it.
fn below(w: &mut World, group: Entity, a: &Do, menu: Menu) {
    let id = Key(key(&format!("{a:?}")));
    let Some(button) = children_of(w, group)
        .into_iter()
        .find(|e| w.get::<Key>(*e) == Some(&id))
    else {
        return;
    };
    let r = w.get::<Rect>(button).copied().unwrap_or_default();
    menus::open_at(w, button, [r.x, r.y + r.h + 4.], menu);
}

/// Right-clicking the canvas takes what is under the pointer, unless it is
/// already part of the selection.
fn context(w: &mut World, slot: Entity) -> Menu {
    let at = w
        .resource::<Input>()
        .map_or([0.; 2], |i| i.pointer.position);
    let rect = w.get::<Rect>(slot).copied().unwrap_or_default();
    let over = hit_test(w, at[0], at[1]) == Some(slot);
    let Some(v) = w.resource_mut::<CanvasView>() else {
        return Menu::default();
    };
    if over {
        let point = v.editor.camera.view_to_scene(Vec2::new(
            f64::from(at[0] - rect.x),
            f64::from(at[1] - rect.y),
        ));
        let nodes = v.editor.nodes();
        let hit = SceneIndex::new(&nodes)
            .hit(point, 4. / v.editor.camera.zoom)
            .map(|n| n.id.clone());
        match hit {
            Some(id) if !v.editor.selection().contains(&id) => v.editor.select(&[id]),
            None => v.editor.select(&[]),
            _ => {}
        }
    }
    let picked = v.editor.selection().to_vec();
    let groups = v
        .editor
        .nodes()
        .iter()
        .any(|n| picked.contains(&n.id) && matches!(n.content, Content::Group));
    let keys = |letter| shortcut(w, false, letter);
    let (cut, copy, paste) = (keys('X'), keys('C'), keys('V'));
    let clip = Do::Clipboard;
    if picked.is_empty() {
        let menu = offer(Menu::default(), "Paste", clip(ClipboardEdit::Paste)).keys(paste);
        let menu = offer(menu, "Select all", Do::SelectAll).keys(keys('A'));
        let menu = offer(menu.separator(), "Fit canvas", Do::Fit);
        return offer(menu, "Zoom to 100%", Do::ZoomFull);
    }
    let menu = offer(Menu::default(), "Cut", clip(ClipboardEdit::Cut)).keys(cut);
    let menu = offer(menu, "Copy", clip(ClipboardEdit::Copy)).keys(copy);
    let menu = offer(menu, "Paste", clip(ClipboardEdit::Paste)).keys(paste);
    let menu = offer(menu, "Duplicate", Do::Duplicate).keys(keys('D'));
    let menu = offer(menu.separator(), "Group", Do::Group)
        .keys(keys('G'))
        .enabled(picked.len() > 1);
    let menu = offer(menu, "Ungroup", Do::Ungroup)
        .keys(shortcut(w, true, 'G'))
        .enabled(groups);
    let menu = offer(menu, "Bring forward", Do::Arrange(true)).keys("]".into());
    let menu = offer(menu, "Send backward", Do::Arrange(false)).keys("[".into());
    let menu = offer(menu, "Lock", Do::LockSelection);
    let menu = offer(menu.separator(), "Ask Medousa…", Do::Ask);
    let menu = offer(menu, "Fit selection", Do::FitSelection);
    offer(menu.separator(), "Delete", Do::Delete).danger()
}

fn align_menu(w: &World) -> Menu {
    let three = w
        .resource::<CanvasView>()
        .is_some_and(|v| v.editor.selection().len() >= 3);
    let mut menu = Menu::default();
    for (i, (label, a)) in [
        ("Align left", Alignment::Left),
        ("Align center", Alignment::Center),
        ("Align right", Alignment::Right),
        ("Align top", Alignment::Top),
        ("Align middle", Alignment::Middle),
        ("Align bottom", Alignment::Bottom),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 3 {
            menu = menu.separator();
        }
        menu = offer(menu, label, Do::Align(a));
    }
    let (across, down) = ("Distribute horizontally", "Distribute vertically");
    let menu = offer(menu.separator(), across, Do::Distribute(Axis::X)).enabled(three);
    offer(menu, down, Do::Distribute(Axis::Y)).enabled(three)
}

pub(super) fn run(w: &mut World, s: &mut State, a: Do) {
    // After a click the keys are the canvas's again; a keyboard user keeps
    // their place.
    let clicked = w.resource::<FocusVisible>().is_some_and(|v| !v.0);
    if clicked
        && let Some(f) = w.resource::<Focus>().and_then(|f| f.entity)
        && Some(f) != s.ask.field
        && crate::surfaces::descendant(w, f, s.chrome.body)
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    let c = &mut s.chrome;
    match a {
        Do::Shapes => {
            c.shapes_open = !c.shapes_open;
            if c.shapes_open
                && let Some(v) = w.resource_mut::<CanvasView>()
                && !is_shape(v.editor.tool())
            {
                v.editor.set_tool(Tool::Rectangle);
            }
        }
        Do::Palette => c.palette_open = !c.palette_open,
        Do::Overview => c.overview = !c.overview,
        Do::Ask => {
            s.ask.open = !s.ask.open;
            if s.ask.open {
                ask::refresh(w, s);
            }
        }
        Do::AskSend => ask::start(w, s),
        Do::AskPreview(on) => s.ask.preview = on,
        Do::AskUse => ask::decide(w, s, true),
        Do::AskDismiss => ask::decide(w, s, false),
        Do::AskRetry => ask::retry(w, s),
        Do::AskConversation => {
            if let Some(session) = s.ask.view.as_ref().map(|v| v.session.clone())
                && !session.is_empty()
            {
                crate::ui::open_conversation(w, session);
            }
        }
        Do::Retry => retry(w, s),
        Do::Dismiss => {
            s.message.clear();
            s.redraw = true;
        }
        Do::Image => {
            if s.importing.is_none()
                && let Some(id) = w
                    .resource::<CanvasView>()
                    .map(|v| v.editor.document_id().to_string())
            {
                s.importing = Some(s.enqueue(Kind::Import(id)));
                s.message.clear();
                s.redraw = true;
            }
        }
        Do::Details => c.details_open = !c.details_open,
        Do::Project => {
            let root = c.title;
            if let Some(id) = s.open.clone() {
                let menu = projects::menu(w, s, &id, root);
                below(w, root, &a, menu);
            }
        }
        Do::AlignMenu => {
            let (root, menu) = (c.selection, align_menu(w));
            below(w, root, &a, menu);
        }
        Do::ArrangeMenu => {
            let menu = offer(Menu::default(), "Bring forward", Do::Arrange(true)).keys("]".into());
            let menu = offer(menu, "Send backward", Do::Arrange(false)).keys("[".into());
            below(w, c.selection, &a, menu);
        }
        Do::ZoomMenu => {
            let some = w
                .resource::<CanvasView>()
                .is_some_and(|v| !v.editor.selection().is_empty());
            let overview = match c.overview {
                true => "Hide overview",
                false => "Show overview",
            };
            let menu = offer(Menu::default(), "Fit canvas", Do::Fit);
            let menu = offer(menu, "Fit selection", Do::FitSelection).enabled(some);
            let menu = offer(menu, "Zoom to 100%", Do::ZoomFull);
            let menu = offer(menu.separator(), overview, Do::Overview).enabled(c.beyond);
            below(w, c.zoom, &a, menu);
        }
        Do::ZoomIn => zoom(w, s, |z| z * 1.25),
        Do::ZoomOut => zoom(w, s, |z| z * 0.8),
        Do::ZoomFull => zoom(w, s, |_| 1.),
        Do::Fit | Do::FitSelection => {
            let to = fitted(w, s, matches!(a, Do::FitSelection));
            travel(w, to);
        }
        Do::Clipboard(edit) => {
            canvas_view::clipboard(w, edit);
        }
        a => {
            if matches!(a, Do::Tool(_)) {
                // Picking a shape closes the picker; other tools do too.
                c.shapes_open = false;
            }
            let Some(v) = w.resource_mut::<CanvasView>() else {
                return;
            };
            edit(&mut v.editor, a);
        }
    }
    s.chrome.signature.clear();
}

fn edit(e: &mut CanvasEditor, a: Do) {
    match a {
        Do::Tool(tool) => e.set_tool(tool),
        Do::Color(color) => {
            e.apply_style(StyleChange::Stroke(color.into()));
        }
        Do::Size(i) => {
            let (_, width, font) = SIZES[i.min(SIZES.len() - 1)];
            let picked: Vec<Node> = e
                .nodes()
                .into_iter()
                .filter(|n| e.selection().contains(&n.id))
                .collect();
            let texts = !picked.is_empty()
                && picked
                    .iter()
                    .all(|n| matches!(n.content, Content::Text { .. }));
            if e.tool() == Tool::Text || (e.tool() == Tool::Select && texts) {
                e.apply_style(StyleChange::FontSize(font));
            } else {
                e.apply_style(StyleChange::StrokeWidth(width));
            }
        }
        Do::Fill(fill) => {
            let value = fill.value(&e.style.stroke);
            e.apply_style(StyleChange::Fill(value));
        }
        Do::Undo => {
            e.undo();
        }
        Do::Redo => {
            e.redo();
        }
        Do::Group => {
            e.group();
        }
        Do::Ungroup => {
            e.ungroup();
        }
        Do::Align(alignment) => {
            e.align(alignment);
        }
        Do::Distribute(axis) => {
            e.distribute(axis);
        }
        Do::Arrange(forward) => {
            e.arrange(forward);
        }
        Do::SelectAll => {
            let ids: Vec<String> = e
                .nodes()
                .into_iter()
                .filter(|n| n.parent_id.is_none())
                .map(|n| n.id)
                .collect();
            e.select(&ids);
        }
        Do::Duplicate => {
            e.duplicate();
        }
        Do::Delete => {
            e.delete_selection();
        }
        Do::Layer(id) => e.select(&[id]),
        Do::Visible(id) => {
            e.toggle_visible(&id);
        }
        Do::Lock(id) => {
            e.toggle_locked(&id);
        }
        Do::LockSelection => {
            for id in e.selection().to_vec() {
                e.toggle_locked(&id);
            }
        }
        _ => {}
    }
}
