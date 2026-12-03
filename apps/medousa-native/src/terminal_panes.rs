//! How attached shells are shown: tabs holding split panes, each a card with
//! a header naming the program it runs and the folder it is in.
use super::*;
use crate::multiplexer_model::{Axis as SplitAxis, Edge, SplitNode};
use rndr_ui::split::{PaneFill, SplitSash, SplitSashChange, SplitSashHandle, SplitSashProps};

const GAP: f32 = 8.;
const CARD_RADIUS: f32 = 12.;
const HEADER: f32 = 36.;
const BADGE: f32 = 20.;
/// Room between a card's edge and the first column of text.
const INSET: f32 = 14.;
const SPLIT: u64 = 0x5447_0000;

pub(super) struct Tab {
    pub id: u64,
    pub root: SplitNode,
    pub focused: u64,
    pub zoomed: bool,
}
impl Tab {
    pub fn new(pane: u64) -> Self {
        Self {
            id: pane,
            root: SplitNode::Group(pane),
            focused: pane,
            zoomed: false,
        }
    }
    pub fn panes(&self) -> Vec<u64> {
        self.root.group_ids()
    }
    pub fn visible(&self) -> Vec<u64> {
        if self.zoomed {
            vec![self.focused]
        } else {
            self.panes()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Command {
    Split(Edge),
    Zoom,
    Close,
    Reconnect,
}

pub(super) struct Card {
    root: Entity,
    badge: Entity,
    glyph: Entity,
    title: Entity,
    note: Entity,
    reconnect: Entity,
    tools: Vec<Entity>,
    /// The emulator's place inside the card.
    pub well: Entity,
}

/// What is on screen, rebuilt only when the arrangement changes. Titles,
/// focus and connection state are dressed onto it in place.
#[derive(Default)]
pub(super) struct Stage {
    shape: Option<(u64, String)>,
    root: Option<Entity>,
    pub cards: HashMap<u64, Card>,
    splits: Vec<(Vec<bool>, SplitSashHandle)>,
    pub commands: HashMap<u64, (u64, Command)>,
}

/// A program's family, which picks its badge.
pub(super) struct Face {
    pub icon: Icon,
    /// Index into the terminal palette.
    pub tone: usize,
    pub title: String,
    pub place: String,
}

pub(super) fn shell(program: &str) -> bool {
    matches!(
        program,
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "tcsh" | "csh" | "nu" | "xonsh" | "login"
    )
}
fn family(program: &str) -> (Icon, usize) {
    match program.to_ascii_lowercase().as_str() {
        p if shell(p) => (Icon::Terminal, 2),
        "claude" | "codex" | "gemini" | "aider" | "opencode" | "goose" | "ollama" => {
            (Icon::Sparkles, 5)
        }
        "git" | "lazygit" | "tig" | "gh" | "gitui" | "jj" => (Icon::GitBranch, 3),
        "vi" | "vim" | "nvim" | "emacs" | "nano" | "hx" | "helix" | "micro" => (Icon::FileCode, 4),
        "top" | "htop" | "btop" | "btm" => (Icon::Cpu, 1),
        "ssh" | "mosh" | "curl" | "wget" => (Icon::Globe, 6),
        "less" | "man" | "more" | "bat" => (Icon::Book, 7),
        "docker" | "kubectl" | "k9s" | "podman" => (Icon::Layers, 4),
        "psql" | "mysql" | "sqlite3" | "redis-cli" => (Icon::Table, 6),
        _ => (Icon::Code, 6),
    }
}
/// A folder as people write it: home is `~`, and long paths keep their ends.
pub(super) fn short_path(path: &str, home: Option<&str>) -> String {
    let path = match home
        .filter(|home| home.len() > 1)
        .and_then(|home| path.strip_prefix(home))
    {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_owned(),
    };
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() > 4 {
        format!("{}/…/{}", parts[0], parts[parts.len() - 2..].join("/"))
    } else {
        path
    }
}
/// A prompt's own title (`me@host:~/project`, or a bare path) says where the
/// shell is, not what it runs.
fn prompt_folder(title: &str) -> Option<&str> {
    let folder = title
        .split_once(':')
        .filter(|(who, _)| who.contains('@') && !who.contains(' '))
        .map_or(title, |(_, folder)| folder.trim());
    (folder.starts_with('~') || folder.starts_with('/')).then_some(folder)
}
/// Titles often lead with a spinner that changes many times a second.
pub(super) fn plain_title(title: &str) -> String {
    title
        .trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '~' | '/' | '.' | '('))
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>()
        .trim()
        .to_owned()
}
pub(super) fn face(p: &Pane) -> Face {
    let home = std::env::var("HOME").ok();
    let titled = prompt_folder(&p.title);
    let folder = p.here.as_deref().or(titled).unwrap_or(&p.cwd);
    let place = short_path(folder, home.as_deref());
    let own = (!p.title.is_empty() && titled.is_none()).then(|| p.title.clone());
    let (icon, tone) = family(p.program.as_deref().unwrap_or("sh"));
    let title = match &p.program {
        Some(program) if shell(program) => program.clone(),
        Some(program) => own.unwrap_or_else(|| program.clone()),
        None => own.unwrap_or_else(|| p.name.clone()),
    };
    Face {
        icon,
        tone,
        title,
        place,
    }
}
/// A label reading `title  place`, the place quieter. It shortens itself:
/// RNDR cannot elide a label that carries coloured ranges.
pub(super) struct Heading {
    title: String,
    place: String,
    quiet: Color,
    /// The text and width it last settled on.
    fitted: Option<(String, f32)>,
}
impl Component for Heading {}
pub(super) fn heading(w: &mut World, label: Entity, title: &str, place: &str, quiet: Color) {
    if w.get::<Heading>(label)
        .is_some_and(|h| h.title == title && h.place == place && h.quiet == quiet)
    {
        return;
    }
    w.remove::<Spans>(label);
    w.insert(
        label,
        Heading {
            title: title.into(),
            place: place.into(),
            quiet,
            fitted: None,
        },
    );
}
pub fn fit_headings(w: &mut World) {
    for e in w.entities_with::<Heading>() {
        let Some(width) = w.get::<Rect>(e).map(|r| r.w) else {
            continue;
        };
        let h = w.get::<Heading>(e).unwrap();
        let settled = h.fitted.as_ref().is_some_and(|(text, at)| {
            *at == width && w.get::<Label>(e).is_some_and(|l| l.text == *text)
        });
        if settled {
            continue;
        }
        let (title, place, quiet) = (h.title.clone(), h.place.clone(), h.quiet);
        let style = w.get::<TextStyle>(e).cloned().unwrap_or_default();
        let inset = w.get::<LabelBox>(e).map_or(0., |b| b.inset_x * 2.);
        let engine = text_engine(w);
        let full = format!("{title}  {place}").trim_end().to_owned();
        let fits = |text: &str| {
            engine.measure(text, &style, &[], f32::INFINITY).width <= width - inset - 1.
        };
        // A folder cut to a letter or two says less than the title alone.
        let crumb = title.char_indices().count() + 8;
        let room = full.chars().count() > crumb
            && fits(&format!(
                "{}…",
                full.chars().take(crumb).collect::<String>()
            ));
        let text = if fits(&full) {
            full
        } else if fits(&title) && !room {
            title.clone()
        } else {
            let ends: Vec<usize> = full.char_indices().map(|(i, _)| i).collect();
            let keep = ends.partition_point(|end| fits(&format!("{}…", full[..*end].trim_end())));
            match keep.checked_sub(1) {
                Some(at) => format!("{}…", full[..ends[at]].trim_end()),
                None => String::new(),
            }
        };
        if text.len() > title.len() && text.is_char_boundary(title.len()) {
            let run = TextSpan::new(title.len(), text.len(), quiet);
            w.insert(e, Spans { runs: vec![run] });
        } else {
            w.remove::<Spans>(e);
        }
        if let Some(label) = w.get_mut::<Label>(e) {
            label.text = text.clone();
        }
        w.get_mut::<Heading>(e).unwrap().fitted = Some((text, width));
    }
}

pub(super) fn active_tab(d: &View) -> Option<usize> {
    let selected = d.selected?;
    d.tabs_open
        .iter()
        .position(|t| t.panes().contains(&selected))
}
/// Panes the Terminal view shows now.
pub(super) fn visible(d: &View) -> Vec<u64> {
    active_tab(d).map_or_else(Vec::new, |i| d.tabs_open[i].visible())
}
pub(super) fn select(d: &mut View, pane: u64) {
    d.selected = Some(pane);
    if let Some(i) = active_tab(d) {
        let tab = &mut d.tabs_open[i];
        tab.zoomed &= tab.focused == pane;
        tab.focused = pane;
    }
    if let Some(p) = d.panes.get_mut(&pane) {
        p.unseen = false;
    }
    d.want_focus = true;
    d.redraw = true;
}
pub(super) fn select_tab(d: &mut View, tab: u64) {
    if let Some(pane) = d.tabs_open.iter().find(|t| t.id == tab).map(|t| t.focused) {
        let zoomed = d.tabs_open.iter().any(|t| t.id == tab && t.zoomed);
        select(d, pane);
        if let Some(i) = active_tab(d) {
            d.tabs_open[i].zoomed = zoomed;
        }
    }
}
/// Forget a closed pane; its space goes to its neighbour.
pub(super) fn forget(d: &mut View, pane: u64) {
    let Some(i) = d.tabs_open.iter().position(|t| t.panes().contains(&pane)) else {
        return;
    };
    let panes = d.tabs_open[i].panes();
    let at = panes.iter().position(|p| *p == pane).unwrap_or(0);
    let next = panes
        .get(at + 1)
        .or_else(|| at.checked_sub(1).and_then(|at| panes.get(at)))
        .copied();
    let tab = &mut d.tabs_open[i];
    match tab.root.clone().without(pane) {
        Some(root) => {
            tab.root = root;
            if tab.focused == pane {
                tab.zoomed = false;
                tab.focused = next.unwrap();
            }
        }
        None => {
            d.tabs_open.remove(i);
        }
    }
    if d.selected == Some(pane) {
        d.selected = next.or_else(|| {
            d.tabs_open
                .get(i)
                .or_else(|| d.tabs_open.last())
                .map(|t| t.focused)
        });
        d.want_focus = true;
    }
}

/// A place to the right of the selected pane, with its neighbours in view.
pub(super) fn beside(d: &mut View) -> Option<(u64, Edge)> {
    let i = active_tab(d)?;
    d.tabs_open[i].zoomed = false;
    Some((d.tabs_open[i].focused, Edge::Right))
}
pub(super) fn run(w: &mut World, d: &mut View, pane: u64, command: Command) {
    match command {
        Command::Split(edge) => {
            let Some((work, folder)) = d.panes.get(&pane).map(|p| (p.work.clone(), p.here.clone()))
            else {
                return;
            };
            select(d, pane);
            d.place = beside(d).map(|(pane, _)| (pane, edge));
            open_shell(w, d, work, folder);
            d.place = None;
        }
        Command::Zoom => {
            select(d, pane);
            if let Some(i) = active_tab(d)
                && d.tabs_open[i].panes().len() > 1
            {
                d.tabs_open[i].zoomed ^= true;
            }
        }
        Command::Close => close(w, d, pane),
        Command::Reconnect => {
            select(d, pane);
            connect(w, d, pane, false);
        }
    }
}

const BINDINGS: [(&str, Key, bool); 7] = [
    ("terminal.tab", Key::Letter('t', 't'), false),
    ("terminal.split-right", Key::Letter('d', 'd'), false),
    ("terminal.split-down", Key::Letter('d', 'e'), true),
    ("terminal.close", Key::Letter('w', 'w'), false),
    ("terminal.zoom", Key::Enter, true),
    ("terminal.next", Key::Letter(']', ']'), false),
    ("terminal.previous", Key::Letter('[', '['), false),
];
/// macOS letter, then the letter everywhere else.
enum Key {
    Letter(char, char),
    Enter,
}
pub(super) fn mac(w: &World) -> bool {
    w.resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host)
        .primary_is_super()
}
/// Shell shortcuts live on Cmd, which no shell program receives. Elsewhere
/// Ctrl belongs to the shell, so they take Ctrl+Shift as other terminals do.
pub fn install(app: &mut App) {
    // The emulator takes every key typed into it. Chords that are ours go
    // round it: lifted out before it reads the frame's keys, returned after.
    app.add_system_front(Schedule::Input, return_chords);
    app.add_plugin(rndr_term::TerminalPlugin);
    app.add_system_front(Schedule::Input, lift_chords);
    let mac = mac(app.world());
    let keymap = app.world_mut().resource_mut::<Keymap>().unwrap();
    for (name, ..) in BINDINGS {
        keymap.bind(KeyBinding::new(name, [stroke(mac, name)]).context("Terminal"));
    }
}
pub(super) fn stroke(mac: bool, name: &str) -> Keystroke {
    let (_, key, shift) = BINDINGS.iter().find(|b| b.0 == name).unwrap();
    let stroke = match key {
        Key::Letter(on_mac, other) => Keystroke::character(if mac { *on_mac } else { *other }),
        Key::Enter => Keystroke::named(NamedKey::Enter),
    }
    .primary();
    if *shift || !mac {
        stroke.shift()
    } else {
        stroke
    }
}
/// A copy or paste chord for the focused emulator's next frame.
#[derive(Default)]
struct Typed(Vec<KeyEvent>);
pub(super) fn type_chord(w: &mut World, letter: char) {
    let modifiers = if mac(w) {
        Modifiers {
            super_key: true,
            ..Default::default()
        }
    } else {
        Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        }
    };
    w.insert_resource(Typed(vec![KeyEvent::character(letter, modifiers)]));
    frame_wake(w).wake();
}
#[derive(Default)]
struct Lifted(Vec<KeyEvent>);
fn lift_chords(w: &mut World) {
    let typed = w
        .resource_mut::<Typed>()
        .map(|t| std::mem::take(&mut t.0))
        .unwrap_or_default();
    if !focused(w) {
        return;
    }
    let mac = mac(w);
    let Some(input) = w.resource_mut::<Input>() else {
        return;
    };
    let ours = |e: &KeyEvent| {
        let m = e.modifiers;
        let chord = if mac {
            m.super_key && !m.ctrl
        } else {
            m.ctrl && m.shift && !m.super_key
        };
        // Copy and paste belong to the emulator.
        chord
            && !matches!(e.logical, LogicalKey::Character(c) if matches!(c.to_ascii_lowercase(), 'c' | 'v'))
    };
    let (lifted, kept) = std::mem::take(&mut input.keys).into_iter().partition(ours);
    input.keys = kept;
    input.keys.extend(typed);
    w.insert_resource(Lifted(lifted));
}
fn return_chords(w: &mut World) {
    let lifted = w
        .resource_mut::<Lifted>()
        .map(|l| std::mem::take(&mut l.0))
        .unwrap_or_default();
    if let Some(input) = w.resource_mut::<Input>()
        && !lifted.is_empty()
    {
        input.keys.extend(lifted);
    }
}
pub(super) fn shortcuts(w: &mut World, d: &mut View) {
    let fired = w
        .resource::<KeymapFired>()
        .map(|k| k.actions.clone())
        .unwrap_or_default();
    for name in fired {
        let Some(pane) = d.selected else { return };
        match name.as_str() {
            "terminal.tab" => new_tab(w, d),
            "terminal.split-right" => run(w, d, pane, Command::Split(Edge::Right)),
            "terminal.split-down" => run(w, d, pane, Command::Split(Edge::Bottom)),
            "terminal.close" => run(w, d, pane, Command::Close),
            "terminal.zoom" => run(w, d, pane, Command::Zoom),
            step @ ("terminal.next" | "terminal.previous") => {
                // Through every pane of every tab, in reading order.
                let all: Vec<u64> = d.tabs_open.iter().flat_map(Tab::panes).collect();
                if let Some(at) = all.iter().position(|p| *p == pane) {
                    let by = if step == "terminal.next" {
                        1
                    } else {
                        all.len() - 1
                    };
                    select(d, all[(at + by) % all.len()]);
                }
            }
            _ => {}
        }
    }
}
/// A shell where you already are.
pub(super) fn new_tab(w: &mut World, d: &mut View) {
    let folder = d
        .selected
        .and_then(|id| d.panes.get(&id))
        .and_then(|p| p.here.clone());
    open_shell(w, d, String::new(), folder);
}

fn bx(w: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = w.spawn((layout, ResolvedColor));
    set_parent(w, e, parent);
    e
}
fn tool(
    w: &mut World,
    d: &mut View,
    parent: Entity,
    pane: u64,
    command: Command,
    icon: Icon,
    label: &str,
) -> Entity {
    let id = next();
    d.stage.commands.insert(id, (pane, command));
    let h = visual::icon_action(w, parent, id, icon, label, true);
    w.insert(h.label, visual::IconSize(15.));
    if let Command::Split(edge) = command {
        // A window cut in two: the square's own divider.
        let mid = visual::ACTION_SIZE / 2.;
        let (width, height) = if edge == Edge::Right {
            (1.25, 10.)
        } else {
            (10., 1.25)
        };
        let line = w.spawn((
            Layout {
                width: Size::Px(width),
                height: Size::Px(height),
                ..Layout::column()
            },
            Absolute {
                left: Some(mid - width / 2.),
                top: Some(mid - height / 2.),
                ..Default::default()
            },
            ToolInk,
            ResolvedColor,
        ));
        set_parent(w, line, h.root);
    }
    w.insert(h.label, ToolInk);
    h.root
}
/// Header glyphs: cards are dark in every appearance, so their ink is the
/// terminal's, not the app's.
struct ToolInk;
impl Component for ToolInk {}

fn card(w: &mut World, d: &mut View, parent: Entity, pane: u64, several: bool) {
    let root = bx(
        w,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    w.insert(root, Radius(CARD_RADIUS));
    w.insert(root, crate::shell_appearance::TerminalWell);
    crate::menus::attach(w, root, move |w| context::pane(w, pane));
    let header = bx(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Px(HEADER),
            gap: 8.,
            ..Layout::row()
        },
    );
    w.insert(
        header,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    w.insert(
        header,
        Padding {
            left: INSET - 4.,
            right: 4.,
            top: 2.,
            bottom: 0.,
        },
    );
    let badge = bx(
        w,
        header,
        Layout {
            width: Size::Px(BADGE),
            height: Size::Px(BADGE),
            ..Layout::row()
        },
    );
    w.insert(badge, Radius(6.));
    w.insert(badge, Align::center());
    let glyph = w.spawn((
        Layout {
            width: Size::Px(12.),
            height: Size::Px(12.),
            ..Layout::row()
        },
        Label::new(""),
        visual::IconSize(12.),
        ResolvedColor,
    ));
    set_parent(w, glyph, badge);
    let title = text(w, header, " ", Typography::Label).unwrap();
    w.get_mut::<Layout>(title).unwrap().width = Size::Fill;
    w.get_mut::<Label>(title).unwrap().overflow = TextOverflow::Ellipsis;
    let note = text(w, header, " ", Typography::Caption).unwrap();
    w.get_mut::<Label>(note).unwrap().overflow = TextOverflow::Ellipsis;
    w.insert(
        note,
        visual::FitLabel {
            label: note,
            extra: 0.,
            min: 0.,
            max: 260.,
        },
    );
    let reconnect = tool(
        w,
        d,
        header,
        pane,
        Command::Reconnect,
        Icon::RefreshCw,
        "Reconnect",
    );
    // One tight group, so the title keeps the room.
    let group = bx(
        w,
        header,
        Layout {
            width: Size::Hug,
            height: Size::Px(visual::ACTION_SIZE),
            ..Layout::row()
        },
    );
    let mut tools = vec![
        tool(
            w,
            d,
            group,
            pane,
            Command::Split(Edge::Right),
            Icon::Square,
            "Split right",
        ),
        tool(
            w,
            d,
            group,
            pane,
            Command::Split(Edge::Bottom),
            Icon::Square,
            "Split down",
        ),
    ];
    if several {
        let zoomed = active_tab(d).is_some_and(|i| d.tabs_open[i].zoomed);
        let (icon, label) = if zoomed {
            (Icon::Minimize2, "Restore pane")
        } else {
            (Icon::Maximize2, "Expand pane")
        };
        tools.push(tool(w, d, group, pane, Command::Zoom, icon, label));
    }
    tools.push(tool(
        w,
        d,
        group,
        pane,
        Command::Close,
        Icon::X,
        "Close pane (the shell keeps running)",
    ));
    let well = bx(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    w.insert(
        well,
        Padding {
            left: INSET,
            right: INSET,
            top: 4.,
            bottom: 10.,
        },
    );
    if let Some(p) = d.panes.get(&pane) {
        set_parent(w, p.entity, well);
    }
    d.stage.cards.insert(
        pane,
        Card {
            root,
            badge,
            glyph,
            title,
            note,
            reconnect,
            tools,
            well,
        },
    );
}
fn build(
    w: &mut World,
    d: &mut View,
    parent: Entity,
    node: &SplitNode,
    path: Vec<bool>,
    several: bool,
) {
    match node {
        SplitNode::Group(pane) => card(w, d, parent, *pane, several),
        SplitNode::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let mut props = SplitSashProps::new("Terminal split");
            props.axis = match axis {
                SplitAxis::Horizontal => Axis::Row,
                SplitAxis::Vertical => Axis::Column,
            };
            (props.min_leading, props.min_trailing) = (160., 160.);
            if props.axis == Axis::Column {
                (props.min_leading, props.min_trailing) = (90., 90.);
            }
            props.leading_fill = PaneFill::Transparent;
            props.trailing_fill = PaneFill::Transparent;
            let id = UiId(SPLIT + d.stage.splits.len() as u64);
            let h = SplitSash::mount(w, parent, id, props, *ratio).unwrap();
            // The gap between cards is the divider; it needs no line.
            w.insert(h.sash, crate::sidebars::NavigationDivider);
            d.stage.splits.push((path.clone(), h));
            let (mut a, mut b) = (path.clone(), path);
            a.push(false);
            b.push(true);
            build(w, d, h.leading, first, a, several);
            build(w, d, h.trailing, second, b, several);
        }
    }
}
/// Return every emulator to its own keeping before its card goes.
fn clear(w: &mut World, d: &mut View) {
    for p in d.panes.values() {
        let shown = w.get::<Parent>(p.entity).map(|p| p.entity);
        if d.stage.cards.values().any(|c| Some(c.well) == shown) {
            set_parent(w, p.entity, d.park);
        }
    }
    if let Some(root) = d.stage.root.take() {
        despawn(w, root);
    }
    d.stage = Stage::default();
}
fn outline(node: &SplitNode, out: &mut String) {
    match node {
        SplitNode::Group(id) => out.push_str(&id.to_string()),
        SplitNode::Split {
            axis,
            first,
            second,
            ..
        } => {
            out.push(if *axis == SplitAxis::Horizontal {
                '|'
            } else {
                '-'
            });
            out.push('(');
            outline(first, out);
            out.push(' ');
            outline(second, out);
            out.push(')');
        }
    }
}
pub(super) fn arrange(w: &mut World, d: &mut View) {
    let Some(i) = active_tab(d) else {
        if d.stage.root.is_some() {
            clear(w, d);
        }
        return;
    };
    let tab = &d.tabs_open[i];
    let several = tab.panes().len() > 1;
    let node = if tab.zoomed {
        SplitNode::Group(tab.focused)
    } else {
        tab.root.clone()
    };
    let mut shape = format!("{several} ");
    outline(&node, &mut shape);
    let shape = Some((tab.id, shape));
    let seated = node.group_ids().iter().all(|id| {
        d.stage.cards.get(id).is_some_and(|c| {
            d.panes.get(id).is_some_and(|p| {
                w.get::<Parent>(p.entity)
                    .is_some_and(|e| e.entity == c.well)
            })
        })
    });
    if d.stage.shape == shape && seated {
        return;
    }
    clear(w, d);
    let root = column(w, d.body);
    w.insert(
        root,
        Padding {
            left: GAP,
            right: GAP,
            top: 0.,
            bottom: GAP,
        },
    );
    d.stage.root = Some(root);
    d.stage.shape = shape;
    build(w, d, root, &node, vec![], several);
}
pub(super) fn resized(w: &World, d: &mut View) {
    let Some(i) = active_tab(d).filter(|i| !d.tabs_open[*i].zoomed) else {
        return;
    };
    for change in events::<SplitSashChange>(w) {
        if let Some((path, _)) = d.stage.splits.iter().find(|(_, h)| h.sash == change.sash) {
            let _ = d.tabs_open[i].root.set_ratio(path, change.ratio);
        }
    }
}

fn show(w: &mut World, e: Entity, shown: bool) {
    if shown == w.has::<Hidden>(e) {
        if shown {
            w.remove::<Hidden>(e);
        } else {
            w.insert(e, Hidden);
        }
    }
}
pub(super) fn palette(w: &World) -> rndr_term::TerminalPalette {
    crate::theme::terminal_palette(
        &w.resource::<rndr_ui::UiTheme>()
            .cloned()
            .unwrap_or_default(),
    )
}
/// Names, focus and connection state, onto the cards already there.
pub(super) fn dress(w: &mut World, d: &View) {
    let palette = palette(w);
    let ink = palette.foreground;
    let quiet = ink.with_alpha(0.55);
    let theme = w
        .resource::<rndr_ui::UiTheme>()
        .cloned()
        .unwrap_or_default();
    let dark = |token| theme.palette.color(rndr_ui::Appearance::Dark, token);
    let line = dark(rndr_ui::Token::SubtleStroke);
    let lit = dark(rndr_ui::Token::Quiet).with_alpha(0.6);
    let pointer = w.resource::<Input>().map(|i| i.pointer.position);
    let several = d.stage.cards.len() > 1;
    for (id, card) in &d.stage.cards {
        let Some(p) = d.panes.get(id) else { continue };
        let chosen = d.selected == Some(*id);
        let hovered = pointer
            .zip(w.get::<Rect>(card.root))
            .is_some_and(|([x, y], r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + HEADER);
        let face = face(p);
        let strong = if chosen { ink } else { ink.with_alpha(0.72) };
        heading(w, card.title, &face.title, &face.place, quiet);
        w.get_mut::<Label>(card.title).unwrap().color = Some(strong);
        let tone = palette.ansi[face.tone];
        let scalar = face.icon.scalar().to_string();
        if w.get::<Label>(card.glyph).is_some_and(|l| l.text != scalar) {
            w.get_mut::<Label>(card.glyph).unwrap().text = scalar;
        }
        w.get_mut::<Label>(card.glyph).unwrap().color = Some(tone);
        w.insert(card.badge, tone.with_alpha(0.18));
        let note = if p.connected { "" } else { p.status.as_str() };
        let label = w.get_mut::<Label>(card.note).unwrap();
        if label.text != note {
            label.text = note.into();
        }
        label.color = Some(quiet);
        show(w, card.note, !note.is_empty());
        show(
            w,
            card.reconnect,
            !p.connected && p.frames.is_none() && p.session.is_some(),
        );
        for tool in &card.tools {
            show(w, *tool, chosen || hovered);
        }
        let edge = Border {
            color: if chosen && several { lit } else { line },
            width: 1.,
        };
        if w.get::<Border>(card.root) != Some(&edge) {
            w.insert(card.root, edge);
        }
    }
    for e in w.entities_with::<ToolInk>() {
        if let Some(label) = w.get_mut::<Label>(e) {
            label.color = Some(ink.with_alpha(0.7));
            w.insert(
                e,
                rndr_ui::UiStyle {
                    foreground: Some(rndr_ui::UiColor::Explicit(ink.with_alpha(0.7))),
                    ..Default::default()
                },
            );
        } else {
            w.insert(e, ink.with_alpha(0.7));
        }
    }
}

pub(super) fn last(place: &str) -> &str {
    place.rsplit('/').next().unwrap_or(place)
}
/// A running shell nothing here is attached to.
pub(super) fn listed(session: &Value, name: &str) -> Face {
    let home = std::env::var("HOME").ok();
    let now = &session["foreground"];
    let program = now["program"].as_str();
    let folder = now["cwd"].as_str().or(session["cwd"].as_str());
    let (icon, tone) = family(program.unwrap_or("sh"));
    Face {
        icon,
        tone,
        title: program.unwrap_or(name).to_owned(),
        place: short_path(folder.unwrap_or_default(), home.as_deref()),
    }
}

pub(super) fn tab_specs(d: &View) -> Vec<TabSpec> {
    d.tabs_open
        .iter()
        .filter_map(|tab| {
            let face = face(d.panes.get(&tab.focused)?);
            Some(TabSpec::new(tab.id, tab_label(tab, &face)).icon(face.icon))
        })
        .collect()
}
fn tab_label(tab: &Tab, face: &Face) -> String {
    let more = tab.panes().len() - 1;
    let more = if more > 0 {
        format!("  +{more}")
    } else {
        String::new()
    };
    format!("{}  {}{more}", face.title, last(&face.place))
        .trim_end()
        .to_owned()
}
/// The folder quieter than the program, the icon in the program's colour, and
/// a mark on a tab that finished something while you were elsewhere.
pub(super) fn dress_tabs(w: &mut World, d: &View, strip: TabStripHandle) {
    let palette = palette(w);
    let quiet = visual::color(w, rndr_ui::Token::Quiet);
    for tab in &d.tabs_open {
        let (Some(p), Some(e)) = (d.panes.get(&tab.focused), strip.tab(w, TabId(tab.id))) else {
            continue;
        };
        let id = tab.id;
        crate::menus::attach(w, e, move |w| context::tab(w, id));
        let face = face(p);
        let label = tab_label(tab, &face);
        let unseen = tab
            .panes()
            .iter()
            .any(|id| d.panes.get(id).is_some_and(|p| p.unseen));
        for child in children_of(w, e) {
            if w.get::<Label>(child).is_some_and(|l| l.text == label) {
                let place = label[face.title.len()..].trim_start().to_owned();
                w.remove::<Heading>(child);
                heading(w, child, &face.title, &place, quiet);
            }
        }
        // The terminal's colours are mixed for its dark background.
        let dark = w
            .resource::<rndr_ui::UiTheme>()
            .is_some_and(|t| t.appearance == rndr_ui::Appearance::Dark);
        if unseen {
            let accent = visual::color(w, rndr_ui::Token::Accent);
            w.insert(e, crate::ui::chrome::TabTone(accent));
        } else if dark {
            w.insert(e, crate::ui::chrome::TabTone(palette.ansi[face.tone]));
        } else {
            w.remove::<crate::ui::chrome::TabTone>(e);
        }
        if let Some(session) = &p.session {
            let mark = if unseen { " · finished" } else { "" };
            visual::action_hint(
                w,
                e,
                &format!("{}{mark}\n{}\nSession: {session}", p.name, face.place),
            );
        }
    }
}

struct TabTools;
impl Component for TabTools {}
pub(super) fn tab_tools(w: &mut World, strip: TabStripHandle, room: bool) {
    let Some(bar) = w.get::<Parent>(strip.scroll).map(|p| p.entity) else {
        return;
    };
    for child in children_of(w, bar) {
        if w.has::<TabTools>(child) {
            despawn(w, child);
        }
    }
    let h = visual::icon_action(w, bar, GENERAL, Icon::Plus, "New terminal", room);
    w.insert(h.root, TabTools);
}
