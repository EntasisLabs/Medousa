//! The profile as a space that answers "what does Medousa know?".
//!
//! The person's orb sits in the middle. Around it, four areas each answer
//! part of the question in a sentence: about you, the people around you,
//! your projects, and what happened lately. Each area is a cloud of orbs,
//! gathered into clusters by how things relate. The camera glides between
//! three levels in one plane: everything, one area, and one thing. A memory
//! up close opens into its posture; anything else opens its card, which says
//! where else it shows up. Following that glides across the space.
//!
//! Text keeps a steady size on screen, and shows only once there's room to
//! read it, so each level reads at its own zoom. Colours come from the
//! theme's hues; a memory's are mixed by how it felt.
use super::atmosphere::{self, Blob, Orb, Sky};
use super::*;
use crate::native_style as style;
use chrono::{DateTime, Utc};
use rndr_paint::pan_zoom::{self, Camera, PanZoom};
use rndr_core::GradientStop;
use rndr_core::motion::{self, Anim, Curve, Easing};
use rndr_paint::items::{self, Nav, Shape};
use rndr_paint::labels::{self, Clear};
use rndr_paint::{
    Affine, Canvas, CanvasPainter, CanvasRegistry, FillRule, Path, PathGradient, SceneLayer,
    Stroke, TextSource,
};
use rndr_ui::{Token, Typography, UiTheme};
use std::collections::{BTreeMap, HashSet};
use std::f64::consts::{PI, TAU};

/// The space's `SurfaceSlot`.
pub(super) const SLOT: u64 = 0x5052_5350;
/// About the bar's height, floating as glass along the space's top.
pub(super) const BAR: f32 = 50.;
/// The gap between the glass and the edge of the space.
pub(super) const GLASS: f32 = 10.;
/// The bar to tell or ask Medousa something, along the space's foot: its
/// height, and its width at most.
pub(super) const DOCK: f32 = 52.;
const DOCK_WIDTH: f32 = 600.;
/// The parts of how a memory felt, in posture order.
pub(super) const PARTS: [&str; 5] = ["Stability", "Friction", "Logic", "Autonomy", "ψ"];
pub(super) const HUES: [Token; 5] = [
    Token::HueBlue,
    Token::HueRed,
    Token::HueYellow,
    Token::HueGreen,
    Token::HuePurple,
];
/// The person's orb, and an item's, in space units.
const ME: f64 = 32.;
const ORB: f64 = 8.;
/// An area's hub, and a group's node off it.
const HUB: f64 = 14.;
const SUB: f64 = 8.;
/// How large you, a hub, a group's node and an item ever look, in view
/// points, however close the camera comes: zoomed in, things spread
/// apart rather than swelling into discs.
const MOST_ME: f64 = 44.;
const MOST_HUB: f64 = 20.;
const MOST_SUB: f64 = 12.;
const MOST_ITEM: f64 = 16.;
/// How much what you point at lifts, and how long that and an area's
/// fade take, in seconds.
const LIFT: f64 = 0.08;
const LIFT_TIME: f64 = 0.14;
const FOCUS_TIME: f64 = 0.3;
/// How long a memory takes to grow into its crystal, or back, in seconds.
const OPEN_TIME: f64 = 0.6;
/// The keys rndr eases what lifts, the fade round an open area, and a
/// memory opening, by.
const LIFTED: &str = "profile.lifted";
const FOCUSED: &str = "profile.focused";
const OPENED: &str = "profile.opened";
/// How far the areas sit from the person, at least.
const AREA_RING: f64 = 320.;
const MEMORY_ZOOM: f64 = 6.;
/// An opened memory's crystal, and how far it and its glow reach, in its
/// own radii.
const CRYSTAL: f64 = 3.;
const CRYSTAL_REACH: f64 = 3.45;
const ITEM_ZOOM: f64 = 2.6;
/// Sessions shown lately, and items per cluster; a session whose own
/// memories were read shows more.
const SESSIONS: usize = 8;
const PER_CLUSTER: usize = 12;
const PER_SESSION: usize = 40;
/// Items an area shows from above, at most; the rest wait until you go in.
const OVERVIEW: usize = 12;
/// A press that moves this far, in view points, pans instead of choosing.
const DRAG_SLOP: f32 = 4.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Region {
    You,
    People,
    Projects,
    Lately,
    Notes,
    Preferences,
}
/// Clockwise from the top.
const REGIONS: [Region; 6] = [
    Region::You,
    Region::People,
    Region::Projects,
    Region::Lately,
    Region::Notes,
    Region::Preferences,
];
impl Region {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::You => "About you",
            Self::People => "People",
            Self::Projects => "Projects",
            Self::Lately => "Lately",
            Self::Notes => "Notes",
            Self::Preferences => "Preferences",
        }
    }
    fn hue(self) -> Token {
        match self {
            Self::You => Token::HuePurple,
            Self::People => Token::HuePink,
            Self::Projects => Token::HueBlue,
            Self::Lately => Token::HueOrange,
            Self::Notes => Token::HueYellow,
            Self::Preferences => Token::HueGreen,
        }
    }
}

/// Something the space shows, by where its card comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Thing {
    Entry(String),
    Work(String),
    Memory(String),
    Note(String),
}
impl Thing {
    fn selected(&self) -> Selected {
        match self {
            Self::Entry(id) => Selected::Entry(id.clone()),
            Self::Work(id) => Selected::Work(id.clone()),
            Self::Memory(k) => Selected::Memory(k.clone()),
            Self::Note(p) => Selected::Note(p.clone()),
        }
    }
    pub(super) fn of(sel: &Selected) -> Self {
        match sel {
            Selected::Entry(id) => Self::Entry(id.clone()),
            Selected::Work(id) => Self::Work(id.clone()),
            Selected::Memory(k) => Self::Memory(k.clone()),
            Selected::Note(p) => Self::Note(p.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum Level {
    #[default]
    All,
    Region(Region),
    Item(Thing),
}

/// What the pointer or keyboard is on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Target {
    Me,
    Zone(Region),
    Chip(Thing),
    /// One of the suggestions round a profile with nothing in it yet.
    Example(usize),
}

/// What a brand-new profile suggests telling Medousa: a name, and how the
/// bar starts when you choose it.
pub(super) const EXAMPLES: [(&str, &str); 3] = [
    ("Your timezone", "My timezone is "),
    ("Someone you work with", "My manager is "),
    ("How you like answers", "I prefer answers that are "),
];
/// How far the suggestions sit from you, and which way each.
const EXAMPLE_RING: f64 = 150.;
const EXAMPLE_ANGLES: [f64; 3] = [-150., -30., 90.];

fn example_at(k: usize) -> [f64; 2] {
    let a = EXAMPLE_ANGLES[k].to_radians();
    [a.cos() * EXAMPLE_RING, a.sin() * EXAMPLE_RING]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tint {
    /// Anything that isn't a memory: neutral, so colour only ever means
    /// how something felt.
    Plain,
    Posture([f64; 5]),
}

struct Zone {
    region: Region,
    /// Which way from the person it sits.
    heading: [f64; 2],
    at: [f64; 2],
    r: f64,
    sentence: String,
    /// What's in it, and how much of that waits until you go in.
    count: usize,
    hidden: usize,
}
struct Cluster {
    region: Region,
    title: String,
    /// When, for a session: the Lately timeline's label.
    when: String,
    at: [f64; 2],
    /// How far its items ring it.
    r: f64,
    tint: Tint,
    /// Drawn as its own node off the area's hub; an area of one group
    /// rings its hub instead.
    node: bool,
}
struct Chip {
    thing: Thing,
    region: Region,
    cluster: usize,
    title: String,
    detail: String,
    at: [f64; 2],
    r: f64,
    tint: Tint,
    /// 1 for today, falling toward 0 over a few months.
    fresh: f64,
    /// Below one, Medousa isn't sure of it yet.
    sure: f64,
    /// Lowercase words to find mentions and answers in.
    words: String,
    seed: f64,
    /// Shown from above, not only once you go into its area.
    overview: bool,
}

#[derive(Default)]
struct Scene {
    zones: Vec<Zone>,
    clusters: Vec<Cluster>,
    chips: Vec<Chip>,
    /// People and what mentions them, as chip pairs.
    links: Vec<(usize, usize)>,
    /// How far, in space units, the camera has run ahead of where it was
    /// a moment ago: things farther back trail it and nearer ones lead.
    lag: [f64; 2],
}
impl Scene {
    fn chip(&self, t: &Thing) -> Option<usize> {
        self.chips.iter().position(|c| &c.thing == t)
    }
    fn zone(&self, r: Region) -> Option<&Zone> {
        self.zones.iter().find(|z| z.region == r)
    }
    /// Whether chip `i` shows with `open` the area you're in.
    fn shows(&self, i: usize, open: Option<Region>) -> bool {
        let c = &self.chips[i];
        c.overview || open == Some(c.region)
    }
    fn linked(&self, i: usize) -> Vec<usize> {
        self.links
            .iter()
            .filter_map(|&(a, b)| match (a == i, b == i) {
                (true, _) => Some(b),
                (_, true) => Some(a),
                _ => None,
            })
            .collect()
    }
    /// Where chip `i` is at `t` seconds of drift.
    fn pos(&self, i: usize, t: f64) -> [f64; 2] {
        let c = &self.chips[i];
        let a = t * (0.18 + c.seed * 0.12) + c.seed * TAU;
        let sway = 2.5;
        let k = (self.depth(i) - 0.5) * 2. * PARALLAX;
        // Its group swings slowly round, a little either way, and never so
        // far as to cross the thread in.
        let hub = self.clusters[c.cluster].at;
        let (s, cos) = (SWING * (t * 0.11 + c.cluster as f64 * 1.7).sin()).sin_cos();
        let d = [c.at[0] - hub[0], c.at[1] - hub[1]];
        let at = [
            hub[0] + d[0] * cos - d[1] * s,
            hub[1] + d[0] * s + d[1] * cos,
        ];
        [
            at[0] + a.cos() * sway + self.lag[0] * k,
            at[1] + (a * 1.3).sin() * sway + self.lag[1] * k,
        ]
    }
    /// How far back chip `i` sits, 0 nearest to 1 farthest: older things
    /// farther, with a little scatter so a group isn't flat.
    fn depth(&self, i: usize) -> f64 {
        let c = &self.chips[i];
        (1. - c.fresh) * 0.6 + c.seed * 0.4
    }
}

#[derive(Clone, Copy, Debug)]
struct Press {
    from: [f32; 2],
    last: [f32; 2],
    moved: bool,
}

pub(super) struct Space {
    pub(super) level: Level,
    camera: Camera,
    surface: PanZoom,
    scene: Scene,
    pub(super) stale: bool,
    pub(super) size: [f32; 2],
    /// View points on the right that the floating card covers.
    inset: f32,
    /// The camera still frames the level: the person hasn't moved it.
    framed: bool,
    /// The size and inset the camera last framed the level for.
    framed_for: [f32; 3],
    /// Seconds of drift so far.
    time: f64,
    /// Seconds an opened memory's crystal has turned.
    spin: f64,
    hovered: Option<Target>,
    pub(super) cursor: Option<Target>,
    press: Option<Press>,
    /// Sessions whose own memories were read.
    pub(super) read: HashSet<String>,
    /// What the ask field found nothing for.
    pub(super) said: Option<String>,
    /// The person has moved around: the hint on how to stops showing.
    pub(super) touched: bool,
    /// The text revision the glass's words were measured at.
    measured: u64,
    /// The appearance the glass's lit edges and colours were built in.
    built_in: Option<rndr_ui::Appearance>,
    /// Medousa knows nothing yet: you, and suggestions round you, instead
    /// of six empty areas.
    pub(super) fresh: bool,
    /// What a chosen suggestion starts the bar with, for the profile to
    /// put there.
    pub(super) prefill: Option<String>,
    /// What last lifted under the pointer.
    lifted: Option<Target>,
    /// The area last gone into, and how far the others have faded for
    /// it, 0 to 1: they fade in and out rather than at once.
    focused: Option<Region>,
    focus: f64,
    /// Where the middle of the view was last frame, and where it was a
    /// moment ago, following the camera a little behind; in space units.
    trail: Option<[[f64; 2]; 2]>,
    /// The memory open as a crystal, and the one last closed, which may
    /// still be shrinking back.
    opened: Option<Thing>,
    shut: Option<Thing>,
    /// Where the person was before, newest last, for going back.
    back: Vec<Level>,
}
impl Default for Space {
    fn default() -> Self {
        Self {
            level: Level::All,
            camera: Camera::default(),
            surface: PanZoom::new(SLOT),
            scene: Scene::default(),
            stale: true,
            size: [0., 0.],
            inset: 0.,
            framed: true,
            framed_for: [0.; 3],
            time: 0.,
            spin: 0.,
            hovered: None,
            cursor: None,
            press: None,
            read: HashSet::new(),
            said: None,
            touched: false,
            measured: 0,
            built_in: None,
            fresh: false,
            prefill: None,
            lifted: None,
            focused: None,
            focus: 0.,
            trail: None,
            opened: None,
            shut: None,
            back: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------- building

/// How much of the camera's lag the farthest things trail by, and the
/// nearest lead by.
const PARALLAX: f64 = 0.12;
/// How far, in radians, items swing either way round their group, and how
/// much larger and smaller they breathe.
const SWING: f64 = 0.07;
const BREATH: f64 = 0.04;

fn seed(s: &str) -> f64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    (h >> 11) as f64 / (1u64 << 53) as f64
}

pub(super) fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.max(2) - 1).collect();
    out.push('…');
    out
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A list read aloud: "Sam", "Sam and Alex", "Sam, Alex and Kim".
fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// One cluster before it is placed: a title and its items.
struct Draft {
    title: String,
    when: String,
    items: Vec<Item>,
}
struct Item {
    thing: Thing,
    title: String,
    detail: String,
    when: Option<DateTime<Utc>>,
    sure: f64,
    r: f64,
    tint: Tint,
    words: String,
}

fn entry_item(e: &Entry) -> Item {
    Item {
        thing: Thing::Entry(e.id.clone()),
        title: e.title.clone(),
        detail: if e.detail == e.title {
            String::new()
        } else {
            e.detail.clone()
        },
        when: None,
        sure: e.confidence.unwrap_or(1.),
        // Trust makes a person larger.
        r: ORB + e.trust.unwrap_or(0.) * 5.,
        tint: Tint::Plain,
        words: format!("{} {}", e.title, e.detail).to_lowercase(),
    }
}

fn note_item(n: &VaultNoteSummary) -> Item {
    let title = if n.title.trim().is_empty() {
        n.path.clone()
    } else {
        n.title.clone()
    };
    Item {
        thing: Thing::Note(n.path.clone()),
        words: format!("{title} {}", n.path).to_lowercase(),
        title,
        detail: "Note".into(),
        when: Some(n.modified_at_utc),
        sure: 1.,
        r: ORB - 2.,
        tint: Tint::Plain,
    }
}

/// Which kind of relationship a role names, by its words.
fn circle_of(detail: &str) -> &'static str {
    let d = detail.to_lowercase();
    let said: Vec<&str> = d
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .collect();
    let has = |words: &[&str]| {
        words.iter().any(|w| {
            said.iter()
                .any(|s| s == w || s.strip_suffix('s') == Some(*w))
        })
    };
    if has(&[
        "manager",
        "colleague",
        "coworker",
        "boss",
        "report",
        "client",
        "team",
        "lead",
        "work",
        "mentor",
        "cofounder",
        "co-founder",
    ]) {
        "Work"
    } else if has(&[
        "mother", "father", "mom", "dad", "sister", "brother", "partner", "wife", "husband", "son",
        "daughter", "family", "parent", "child", "cousin", "aunt", "uncle",
    ]) {
        "Family"
    } else if has(&["friend"]) {
        "Friends"
    } else {
        "Others"
    }
}

/// The repository a piece of Forge work is in, by its folder's name.
fn repo(item: &Value) -> String {
    item["target"]["repo_path"]
        .as_str()
        .and_then(|p| std::path::Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .map_or_else(|| "Other work".into(), str::to_string)
}

/// A piece of work's colour, by the stage it's at.
pub(super) fn stage(phase: &str) -> Token {
    let p = phase.to_lowercase();
    let has = |w: &[&str]| w.iter().any(|w| p.contains(w));
    if has(&["fail", "block", "conflict", "error"]) {
        Token::HueRed
    } else if has(&["review"]) {
        Token::HueYellow
    } else if has(&["accept", "merge", "done", "applied", "complete", "landed"]) {
        Token::HueGreen
    } else if has(&["draft", "new", "queued"]) {
        Token::HuePurple
    } else {
        Token::HueBlue
    }
}

/// The session a note was written in, from its `chat:` tag: the session
/// whose id starts with the longest such prefix.
fn note_session<'a>(note: &VaultNoteSummary, ids: &[&'a str]) -> Option<&'a str> {
    note.tags
        .iter()
        .filter_map(|t| {
            t.trim()
                .to_lowercase()
                .strip_prefix("chat:")
                .map(|p| p.trim().to_string())
        })
        .filter(|p| !p.is_empty())
        .flat_map(|p| {
            let n = p.len();
            ids.iter()
                .filter(move |id| id.to_lowercase().starts_with(&p))
                .map(move |id| (*id, n))
                .collect::<Vec<_>>()
        })
        .max_by_key(|(_, n)| *n)
        .map(|(id, _)| id)
}

/// A memory's posture as plain numbers.
fn feel(n: &LocusNodeSummary) -> Option<[f64; 5]> {
    posture(n).map(|p| p.map(|(_, v)| v))
}

fn average(ps: impl Iterator<Item = [f64; 5]>) -> Option<[f64; 5]> {
    let ps: Vec<[f64; 5]> = ps.collect();
    if ps.is_empty() {
        return None;
    }
    let mut sum = [0.; 5];
    for p in &ps {
        for k in 0..5 {
            sum[k] += p[k] / ps.len() as f64;
        }
    }
    Some(sum)
}

/// The sessions shown lately, newest first, with their memories newest
/// first.
fn sessions(nodes: &[LocusNodeSummary]) -> Vec<(&str, Vec<&LocusNodeSummary>)> {
    let mut by: BTreeMap<&str, Vec<&LocusNodeSummary>> = BTreeMap::new();
    for n in nodes {
        by.entry(n.session_id.as_str()).or_default().push(n);
    }
    let mut out: Vec<(&str, Vec<&LocusNodeSummary>)> = by.into_iter().collect();
    for (_, m) in &mut out {
        m.sort_by_key(|n| std::cmp::Reverse(n.timestamp));
    }
    out.sort_by_key(|(_, m)| std::cmp::Reverse(m.first().map(|n| n.timestamp)));
    out.truncate(SESSIONS);
    out
}

/// What the space is built from.
struct Known<'a> {
    entries: &'a [Entry],
    nodes: &'a [LocusNodeSummary],
    notes: &'a [VaultNoteSummary],
    work: &'a [Value],
    read: &'a HashSet<String>,
}

fn drafts(region: Region, k: &Known) -> Vec<Draft> {
    let shelf = |s: Shelf| -> Vec<Item> {
        k.entries
            .iter()
            .filter(|e| e.shelf == s)
            .map(entry_item)
            .collect()
    };
    let draft = |title: &str, items: Vec<Item>| Draft {
        title: title.into(),
        when: String::new(),
        items,
    };
    let shown = sessions(k.nodes);
    let ids: Vec<&str> = shown.iter().map(|(id, _)| *id).collect();
    let mut out = vec![];
    match region {
        Region::You => out.push(draft("Facts", shelf(Shelf::Fact))),
        Region::Preferences => out.push(draft("Preferences", shelf(Shelf::Preference))),
        Region::Notes => {
            // Notes from no chat shown lately; the others sit with theirs.
            let mut loose: Vec<&VaultNoteSummary> = k
                .notes
                .iter()
                .filter(|n| note_session(n, &ids).is_none())
                .collect();
            loose.sort_by_key(|n| std::cmp::Reverse(n.modified_at_utc));
            out.push(draft("Notes", loose.into_iter().map(note_item).collect()));
        }
        Region::People => {
            let mut circles: BTreeMap<&str, Vec<Item>> = BTreeMap::new();
            for e in k.entries.iter().filter(|e| e.shelf == Shelf::Person) {
                circles
                    .entry(circle_of(&e.detail))
                    .or_default()
                    .push(entry_item(e));
            }
            for name in ["Work", "Family", "Friends", "Others"] {
                if let Some(mut items) = circles.remove(name) {
                    items.sort_by(|a, b| b.r.total_cmp(&a.r));
                    out.push(draft(name, items));
                }
            }
            out.push(draft("Connections", shelf(Shelf::Connection)));
        }
        Region::Projects => {
            let updated = |w: &Value| {
                w["updated_at"]
                    .as_str()
                    .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| t.with_timezone(&Utc))
            };
            let mut by: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
            for w in k.work {
                by.entry(repo(w)).or_default().push(w);
            }
            let mut projects: Vec<(String, Vec<&Value>)> = by.into_iter().collect();
            for (_, items) in &mut projects {
                items.sort_by_key(|w| std::cmp::Reverse(updated(w)));
            }
            projects.sort_by_key(|(_, items)| {
                std::cmp::Reverse(items.first().and_then(|w| updated(w)))
            });
            for (name, items) in projects {
                let items = items
                    .into_iter()
                    .map(|w| {
                        let phase = w["human_phase"]
                            .as_str()
                            .unwrap_or_default()
                            .replace('_', " ");
                        let title = w["title"].as_str().unwrap_or("Untitled work");
                        Item {
                            thing: Thing::Work(w["id"].as_str().unwrap_or_default().into()),
                            words: format!("{title} {}", w["brief"].as_str().unwrap_or_default())
                                .to_lowercase(),
                            title: title.into(),
                            tint: Tint::Plain,
                            detail: phase,
                            when: updated(w),
                            sure: 1.,
                            r: ORB,
                        }
                    })
                    .collect();
                out.push(draft(&name, items));
            }
        }
        Region::Lately => {
            for (id, moments) in shown {
                let newest = moments.first().map(|n| n.timestamp);
                let mut items: Vec<Item> = moments
                    .iter()
                    .take(if k.read.contains(id) {
                        PER_SESSION
                    } else {
                        PER_CLUSTER
                    })
                    .map(|n| Item {
                        thing: Thing::Memory(n.sync_key.clone()),
                        title: view::headline(n),
                        detail: n
                            .timestamp
                            .with_timezone(&chrono::Local)
                            .format("%-I:%M %p")
                            .to_string(),
                        when: Some(n.timestamp),
                        sure: 1.,
                        r: ORB - 1. + (n.psi / 2.).clamp(0., 3.),
                        tint: feel(n).map_or(Tint::Plain, Tint::Posture),
                        words: format!("{} {}", view::headline(n), n.context_summary)
                            .to_lowercase(),
                    })
                    .collect();
                items.extend(
                    k.notes
                        .iter()
                        .filter(|n| note_session(n, &ids) == Some(id))
                        .map(note_item),
                );
                out.push(Draft {
                    title: clip(
                        &moments
                            .first()
                            .map(|n| view::headline(n))
                            .unwrap_or_default(),
                        28,
                    ),
                    when: newest.map(style::relative_day).unwrap_or_default(),
                    items,
                });
            }
        }
    }
    out.retain(|d| !d.items.is_empty());
    if region != Region::Lately {
        for d in &mut out {
            d.items.truncate(PER_CLUSTER);
        }
    }
    out
}

/// What an area says from above: the answer, not a count.
fn sentence(region: Region, name: Option<&str>, entries: &[Entry], drafts: &[Draft]) -> String {
    let count = |s: Shelf| entries.iter().filter(|e| e.shelf == s).count();
    match region {
        Region::You => {
            let tz = entries
                .iter()
                .find(|e| e.id == "pref:timezone")
                .map(|e| e.detail.clone());
            let who = match (name, tz) {
                (Some(n), Some(tz)) => format!("You go by {n} and keep {tz} time."),
                (Some(n), None) => format!("You go by {n}."),
                (None, Some(tz)) => format!("You keep {tz} time."),
                (None, None) => "Medousa is still getting to know you.".into(),
            };
            format!(
                "{who} It knows {} about you.",
                plural(count(Shelf::Fact), "fact", "facts")
            )
        }
        Region::Preferences => {
            let names: Vec<String> = entries
                .iter()
                .filter(|e| e.shelf == Shelf::Preference)
                .map(|e| e.title.clone())
                .collect();
            match names.len() {
                0 => "No preferences yet. Tell Medousa, like “I prefer short answers”.".into(),
                n if n > 3 => format!(
                    "{}: {}, and {} more.",
                    plural(n, "preference", "preferences"),
                    names[..3].join(", "),
                    n - 3
                ),
                n => format!(
                    "{}: {}.",
                    plural(n, "preference", "preferences"),
                    and(&names)
                ),
            }
        }
        Region::Notes => match drafts.first().and_then(|d| d.items.first()) {
            None => "No notes of your own yet. Notes from a chat sit with it, under Lately.".into(),
            Some(newest) => format!(
                "{} of your own. The newest is “{}”.",
                plural(drafts[0].items.len(), "note", "notes"),
                newest.title
            ),
        },
        Region::People => {
            let mut people: Vec<&Entry> = entries
                .iter()
                .filter(|e| e.shelf == Shelf::Person)
                .collect();
            if people.is_empty() {
                return "No one yet. Tell Medousa about someone, like “Sam is my manager”.".into();
            }
            people.sort_by(|a, b| b.trust.unwrap_or(0.).total_cmp(&a.trust.unwrap_or(0.)));
            let names: Vec<String> = people.iter().take(3).map(|e| e.title.clone()).collect();
            let more = people.len().saturating_sub(3);
            let list = if more > 0 {
                format!("{}, and {} more", names.join(", "), more)
            } else {
                and(&names)
            };
            match people.first().filter(|p| p.trust.is_some()) {
                Some(p) if people.len() > 1 => format!("{list}. It trusts {} most.", p.title),
                _ => format!("{list}."),
            }
        }
        Region::Projects => {
            if drafts.is_empty() {
                return "No projects yet. Work you start in Code shows up here.".into();
            }
            let pieces: usize = drafts.iter().map(|d| d.items.len()).sum();
            format!(
                "{} with {} of work. Busiest lately: {}.",
                plural(drafts.len(), "project", "projects"),
                plural(pieces, "piece", "pieces"),
                drafts[0].title
            )
        }
        Region::Lately => match drafts.first() {
            None => "Nothing saved from your chats yet.".into(),
            Some(d) => format!(
                "Memories from {} lately. The newest, “{}”, is from {}.",
                plural(drafts.len(), "session", "sessions"),
                d.title,
                d.when.to_lowercase()
            ),
        },
    }
}

/// How fresh something is: 1 today, about half after a month.
fn fresh(when: Option<DateTime<Utc>>) -> f64 {
    when.map_or(1., |t| {
        let days = (Utc::now() - t).num_hours().max(0) as f64 / 24.;
        (1. / (1. + days / 30.)).clamp(0.15, 1.)
    })
}

/// A cluster's tint: how its memories felt on average, if it has any.
fn cluster_tint(items: &[Item]) -> Tint {
    average(items.iter().filter_map(|i| match i.tint {
        Tint::Posture(p) => Some(p),
        Tint::Plain => None,
    }))
    .map_or(Tint::Plain, Tint::Posture)
}

fn build(name: Option<&str>, k: &Known) -> Scene {
    let mut scene = Scene::default();
    let drafted: Vec<(Region, Vec<Draft>)> = REGIONS.iter().map(|&r| (r, drafts(r, k))).collect();
    let counts: Vec<usize> = drafted
        .iter()
        .map(|(_, ds)| ds.iter().map(|d| d.items.len()).sum())
        .collect();
    for ((region, ds), (angle, width)) in drafted.into_iter().zip(slices(&counts)) {
        let said = sentence(region, name, k.entries, &ds);
        let count: usize = ds.iter().map(|d| d.items.len()).sum();
        let quota = quotas(&ds.iter().map(|d| d.items.len()).collect::<Vec<_>>(), OVERVIEW);
        // A tree: the area's hub, a node for each of its groups around it
        // when there's more than one, and each group's items around that.
        let rings: Vec<f64> = ds
            .iter()
            .map(|d| {
                let n = d.items.len() as f64;
                let biggest = d.items.iter().map(|i| i.r).fold(ORB, f64::max);
                (n * (biggest * 2. + 14.) / TAU).max(biggest * 2. + 34.)
            })
            .collect();
        let grouped = ds.len() > 1;
        // Nothing sits on the thread in from you: things start half a step
        // round from it.
        let h = [angle.cos(), angle.sin()];
        let inward = (-h[1]).atan2(-h[0]);
        let widest = rings.iter().copied().fold(0., f64::max);
        let mut placed: Vec<[f64; 2]> = vec![];
        let r = if grouped {
            // Groups around the hub, clockwise from the top; lately, the
            // newest session first.
            let around: f64 = rings.iter().map(|q| q * 2. + 36.).sum();
            let spoke = (around / TAU).max(widest + HUB + 44.);
            let n = ds.len() as f64;
            for j in 0..ds.len() {
                let a = inward + (j as f64 + 0.5) / n * TAU;
                placed.push([a.cos() * spoke, a.sin() * spoke]);
            }
            spoke + widest + ORB + 26.
        } else {
            placed.push([0., 0.]);
            widest + ORB + 26.
        };
        let r = r.max(HUB + 50.);
        // Far enough out that the area fits the angle it was given.
        let d = AREA_RING
            .max(r + ME + 120.)
            .max((r + 30.) / (width / 2.).min(1.2).sin());
        let at = [h[0] * d, h[1] * d];
        scene.zones.push(Zone {
            region,
            heading: h,
            at,
            r,
            sentence: said,
            count,
            hidden: count - quota.iter().sum::<usize>(),
        });
        for (((draft, ring), off), shown) in ds.into_iter().zip(rings).zip(placed).zip(quota) {
            let c = [at[0] + off[0], at[1] + off[1]];
            let cluster = scene.clusters.len();
            // Around a group's own node, or the hub, clear of the spoke in
            // and of the name below.
            let toward = if grouped {
                (-off[1]).atan2(-off[0])
            } else {
                inward
            };
            let free = open_arc(&[(toward, 0.3), (PI / 2., 0.55)]);
            scene.clusters.push(Cluster {
                region,
                tint: cluster_tint(&draft.items),
                title: draft.title,
                when: draft.when,
                at: c,
                r: ring,
                node: grouped,
            });
            let n = draft.items.len().max(1) as f64;
            let slot = slots(draft.items.len(), shown);
            for (j, it) in draft.items.into_iter().enumerate() {
                let a = free
                    [(((slot[j] as f64 + 0.5) / n) * free.len() as f64) as usize % free.len()];
                let s = match &it.thing {
                    Thing::Entry(x) | Thing::Work(x) | Thing::Memory(x) | Thing::Note(x) => seed(x),
                };
                scene.chips.push(Chip {
                    thing: it.thing,
                    region,
                    cluster,
                    title: it.title,
                    detail: it.detail,
                    at: [c[0] + a.cos() * ring, c[1] + a.sin() * ring],
                    r: it.r,
                    tint: it.tint,
                    fresh: fresh(it.when),
                    sure: it.sure,
                    words: it.words,
                    seed: s,
                    overview: j < shown,
                });
            }
        }
    }
    // Neighbouring areas mustn't overlap: push them out until they don't.
    for _ in 0..6 {
        let mut moved = false;
        for a in 0..scene.zones.len() {
            for b in a + 1..scene.zones.len() {
                let (za, zb) = (&scene.zones[a], &scene.zones[b]);
                let gap = (za.at[0] - zb.at[0]).hypot(za.at[1] - zb.at[1]) - za.r - zb.r - 60.;
                if gap < 0. {
                    for z in [a, b] {
                        let h = scene.zones[z].heading;
                        shift(&mut scene, z, [h[0] * -gap * 0.75, h[1] * -gap * 0.75]);
                    }
                    moved = true;
                }
            }
        }
        if !moved {
            break;
        }
    }
    // A person links to the work, memories and notes that mention them by
    // name.
    let people: Vec<(usize, String)> = scene
        .chips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.region == Region::People)
        .filter_map(|(i, c)| {
            let first = c.title.split_whitespace().next()?.to_lowercase();
            (first.chars().count() >= 3).then_some((i, first))
        })
        .collect();
    for (p, name) in people {
        for (i, c) in scene.chips.iter().enumerate() {
            let about = matches!(c.thing, Thing::Work(_) | Thing::Memory(_) | Thing::Note(_));
            if about
                && c.words
                    .split(|ch: char| !ch.is_alphanumeric())
                    .any(|w| w == name)
            {
                scene.links.push((p, i));
            }
        }
    }
    scene
}

/// Each area's direction from you and the angle it's given, clockwise
/// with the first centred at the top. Each gets a floor, smaller when
/// empty, and shares the rest by the square root of how much it holds, so
/// a full area has room without crowding the others out.
pub(super) fn slices(counts: &[usize]) -> Vec<(f64, f64)> {
    let floor = |n: usize| if n == 0 { 0.35 } else { 0.5 };
    let weights: Vec<f64> = counts.iter().map(|&n| (n as f64).sqrt()).collect();
    let total: f64 = weights.iter().sum();
    let spare = TAU - counts.iter().map(|&n| floor(n)).sum::<f64>();
    let widths: Vec<f64> = counts
        .iter()
        .zip(&weights)
        .map(|(&n, w)| {
            floor(n)
                + if total > 0. {
                    spare * w / total
                } else {
                    spare / counts.len() as f64
                }
        })
        .collect();
    let mut at = -PI / 2. - widths.first().copied().unwrap_or(0.) / 2.;
    widths
        .iter()
        .map(|&w| {
            let centre = at + w / 2.;
            at += w;
            (centre, w)
        })
        .collect()
}

/// How many of each group's items show from above: one at a time to each
/// group in turn, first group first, until `cap` in all.
pub(super) fn quotas(sizes: &[usize], cap: usize) -> Vec<usize> {
    let mut q = vec![0; sizes.len()];
    let mut left = cap;
    loop {
        let mut gave = false;
        for (k, &n) in sizes.iter().enumerate() {
            if left > 0 && q[k] < n {
                q[k] += 1;
                left -= 1;
                gave = true;
            }
        }
        if !gave {
            return q;
        }
    }
}

/// Where round a ring of `n` each item goes, in order: the first `q`,
/// which show from above, spread evenly, and the rest between them.
pub(super) fn slots(n: usize, q: usize) -> Vec<usize> {
    let q = q.min(n);
    let mut taken = vec![false; n];
    let mut out: Vec<usize> = (0..q).map(|j| j * n / q).collect();
    for &s in &out {
        taken[s] = true;
    }
    out.extend((0..n).filter(|s| !taken[*s]));
    out
}

/// The angles around a circle, a degree apart, outside each `(angle,
/// half width)` wedge.
fn open_arc(wedges: &[(f64, f64)]) -> Vec<f64> {
    let off = |a: f64, b: f64| ((a - b + PI).rem_euclid(TAU) - PI).abs();
    let free: Vec<f64> = (0..360)
        .map(|d| f64::from(d) / 360. * TAU)
        .filter(|a| wedges.iter().all(|(w, half)| off(*a, *w) > *half))
        .collect();
    if free.is_empty() {
        (0..360).map(|d| f64::from(d) / 360. * TAU).collect()
    } else {
        free
    }
}

/// Move area `z` and everything in it by `d`.
fn shift(scene: &mut Scene, z: usize, d: [f64; 2]) {
    let region = scene.zones[z].region;
    let add = |p: &mut [f64; 2]| {
        p[0] += d[0];
        p[1] += d[1];
    };
    add(&mut scene.zones[z].at);
    for c in scene.clusters.iter_mut().filter(|c| c.region == region) {
        add(&mut c.at);
    }
    for c in scene.chips.iter_mut().filter(|c| c.region == region) {
        add(&mut c.at);
    }
}

// ---------------------------------------------------------------- camera

impl Space {
    fn stage(&self) -> (f64, f64, f64) {
        // Clear of the glass along the top, and of the bar along the foot.
        let top = f64::from(BAR + 2. * GLASS);
        let foot = f64::from(DOCK + 2. * GLASS);
        let w = f64::from(self.size[0] - self.inset);
        (top, w, (f64::from(self.size[1]) - top - foot).max(1.))
    }
    fn region_of(&self, level: &Level) -> Option<Region> {
        match level {
            Level::All => None,
            Level::Region(r) => Some(*r),
            Level::Item(t) => self.scene.chip(t).map(|i| self.scene.chips[i].region),
        }
    }
    /// How much area `region` shows, 0 to 1: the others fade while you're
    /// in one, and while a memory is read.
    fn presence(&self, region: Region, faded: f64, reading: f64) -> f64 {
        let away = self.focused.is_some_and(|r| r != region);
        let f = if away {
            1. - (1. - faded) * self.focus
        } else {
            1.
        };
        f * if self.reading().is_some() { reading } else { 1. }
    }
    /// How much `t` is lifted: up to [`LIFT`] larger, eased in while the
    /// pointer is on it and back out once it leaves.
    fn lifted(w: &World, t: &Target) -> f64 {
        1. + LIFT * motion::value_of(w, (LIFTED, t)).map_or(0., f64::from)
    }
    /// The area the pointer, or the keyboard when its focus shows, is on,
    /// from above.
    fn near(&self, keyboard: bool) -> Option<Region> {
        match (&self.hovered, &self.cursor) {
            (Some(Target::Zone(r)), _) => Some(*r),
            (_, Some(Target::Zone(r))) if keyboard => Some(*r),
            _ => None,
        }
        .filter(|_| self.region_of(&self.level).is_none())
    }
    /// How far memory `t` has grown into its crystal, 0 to 1, eased.
    fn opening(w: &World, t: &Thing) -> f64 {
        motion::value_of(w, (OPENED, Target::Chip(t.clone()))).map_or(0., f64::from)
    }
    /// The memory being read up close.
    fn reading(&self) -> Option<usize> {
        match &self.level {
            Level::Item(t @ Thing::Memory(_)) => self.scene.chip(t),
            _ => None,
        }
    }
    fn frame(&self, level: &Level) -> Camera {
        let (top, w, h) = self.stage();
        let fit = |c: [f64; 2], half: [f64; 2], most: f64| {
            let z = ((w - 48.) / (half[0] * 2.))
                .min((h - 48.) / (half[1] * 2.))
                .clamp(0.04, most);
            (c, z)
        };
        let (c, zoom) = match level {
            Level::All if self.fresh => fit([0., 0.], [EXAMPLE_RING + 120., EXAMPLE_RING + 60.], 1.),
            Level::All => {
                let (mut lo, mut hi) = ([-ME, -ME], [ME, ME]);
                for z in &self.scene.zones {
                    lo = [lo[0].min(z.at[0] - z.r), lo[1].min(z.at[1] - z.r)];
                    hi = [hi[0].max(z.at[0] + z.r), hi[1].max(z.at[1] + z.r)];
                }
                fit(
                    [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.],
                    [(hi[0] - lo[0]) / 2., (hi[1] - lo[1]) / 2.],
                    1.,
                )
            }
            Level::Region(r) => match self.scene.zone(*r) {
                Some(z) => fit(z.at, [z.r, z.r], 2.),
                None => ([0., 0.], 1.),
            },
            // A memory opens as large as it can with its petals, their
            // names and its own name clear of the glass.
            Level::Item(t) => match self.scene.chip(t) {
                Some(i) => (
                    self.scene.pos(i, self.time),
                    if matches!(t, Thing::Memory(_)) {
                        let reach = self.scene.chips[i].r * CRYSTAL_REACH;
                        MEMORY_ZOOM
                            .min((w / 2. - 72.) / reach)
                            .min((h / 2. - 36.) / reach)
                            .max(1.)
                    } else {
                        ITEM_ZOOM
                    },
                ),
                None => ([0., 0.], 1.),
            },
        };
        Camera {
            zoom,
            pan_x: w / 2. - c[0] * zoom,
            pan_y: top + h / 2. - c[1] * zoom,
        }
    }
    /// Where `t` is and how big, in space units.
    #[cfg(test)]
    fn place(&self, t: &Target) -> Option<([f64; 2], f64)> {
        match t {
            Target::Me => Some(([0., 0.], ME)),
            Target::Example(k) => Some((example_at(*k), ORB + 2.)),
            Target::Zone(r) => self.scene.zone(*r).map(|z| (z.at, z.r)),
            Target::Chip(thing) => self
                .scene
                .chip(thing)
                .map(|i| (self.scene.pos(i, self.time), self.scene.chips[i].r)),
        }
    }
    /// What can be chosen, where it's drawn in view points. The pointer
    /// finds an item big enough to aim at, then a suggestion, then the
    /// person, then the area around them. What's at this level is named,
    /// in reading order, for the keyboard and screen readers.
    fn items(&self) -> Vec<items::Item<Target>> {
        let z = self.camera.zoom;
        let open = self.region_of(&self.level);
        let view = |c: [f64; 2]| self.camera.content_to_view(c);
        let mut out = Vec::new();
        for (i, c) in self.scene.chips.iter().enumerate() {
            let aimed = c.r * z >= 3. && self.scene.shows(i, open);
            let listed = open == Some(c.region);
            if !aimed && !listed {
                continue;
            }
            let r = if self.reading() == Some(i) {
                c.r
            } else {
                drawn(c.r, z, MOST_ITEM)
            };
            let t = Target::Chip(c.thing.clone());
            let item =
                items::Item::new(t, Shape::circle(view(self.scene.pos(i, self.time)), r * z));
            let item = if aimed {
                item.reach(6.)
            } else {
                item.unpointed()
            };
            out.push(if listed {
                item.named(if c.detail.is_empty() {
                    c.title.clone()
                } else {
                    format!("{}, {}", c.title, c.detail)
                })
            } else {
                item
            });
        }
        if self.fresh && open.is_none() {
            let r = drawn(ORB + 2., z, MOST_ITEM) * z;
            for (k, (title, _)) in EXAMPLES.iter().enumerate() {
                let item =
                    items::Item::new(Target::Example(k), Shape::circle(view(example_at(k)), r))
                        .named(format!("Suggestion: {title}"))
                        .rank(1);
                out.push(if self.level == Level::All {
                    item.reach(8.)
                } else {
                    item.unpointed()
                });
            }
        }
        let me = drawn(ME, z, MOST_ME) * z;
        out.push(
            items::Item::new(Target::Me, Shape::circle(view([0., 0.]), me))
                .reach(6.)
                .rank(2),
        );
        if !self.fresh {
            for region in REGIONS {
                let Some(zone) = self.scene.zone(region) else {
                    continue;
                };
                let item = items::Item::new(
                    Target::Zone(region),
                    Shape::circle(view(zone.at), zone.r * z),
                )
                .rank(3);
                out.push(if open.is_none() {
                    item.named(format!("{}. {}", region.title(), zone.sentence))
                } else {
                    item
                });
            }
        }
        out
    }
    /// What's under view point `at`.
    fn hit(&self, at: [f32; 2]) -> Option<Target> {
        items::hit(&self.items(), [f64::from(at[0]), f64::from(at[1])])
    }
    /// The glass over a space of `size`, as `[x, y, w, h]` in view points:
    /// where you are and the feelings along the top, the bar along the
    /// foot, and an open card at the right.
    fn glass(&self, [fw, fh]: [f64; 2]) -> [[f64; 4]; 3] {
        let top = f64::from(BAR + 2. * GLASS);
        let card = f64::from(self.inset);
        let room = fw - card - 2. * f64::from(GLASS);
        let dock = if room > 0. {
            room.min(f64::from(DOCK_WIDTH))
        } else {
            f64::from(DOCK_WIDTH)
        };
        let foot = f64::from(DOCK + 2. * GLASS);
        [
            [0., 0., fw, top],
            [(fw - card - dock) / 2., fh - foot, dock, foot],
            [fw - card, 0., card, fh],
        ]
    }
}

/// Registers the painter, the atmosphere and the avatar's orb. The slot
/// itself is laid out by [`view`].
pub(super) fn install(w: &mut World) {
    if w.resource::<CanvasRegistry>().is_none() {
        w.insert_resource(CanvasRegistry::new());
    }
    if let Some(r) = w.resource_mut::<CanvasRegistry>() {
        r.insert(SLOT, Painter);
    }
    w.insert_resource(MotionWatch { active: true });
    let sky = atmosphere::install(w, atmosphere::EFFECT);
    w.insert_resource(Heavens(sky));
    let face = atmosphere::install(w, atmosphere::AVATAR);
    w.insert_resource(Face(face));
}

/// The sky the atmosphere effect reads.
struct Heavens(atmosphere::Shared);
/// The sky the rail avatar's orb reads.
struct Face(atmosphere::Shared);

/// The rail avatar's orb: lit in the colours of how the person's memories
/// felt on average, or the accent until those are read. `size` is the
/// avatar's width in points.
pub(super) fn avatar(w: &mut World, s: &State, size: f32) {
    let Some(ui) = w.resource::<UiTheme>() else {
        return;
    };
    let mood = s
        .nodes
        .as_deref()
        .and_then(|n| average(n.iter().filter_map(feel)));
    let hues: [[f32; 4]; 5] = match mood {
        Some(p) => {
            let weights = weights(p);
            std::array::from_fn(|k| {
                let c = ui.color(HUES[k]);
                [c.r, c.g, c.b, weights[k] as f32]
            })
        }
        None => {
            let c = ui.color(Token::Accent);
            [[c.r, c.g, c.b, 1.]; 5]
        }
    };
    let next = Sky {
        orb: Some(Orb {
            at: [size / 2., size / 2.],
            r: size / 2. - 1.5,
            hues,
        }),
        fit: true,
        light: ui.appearance == rndr_ui::Appearance::Light,
        ..Sky::default()
    };
    if let Some(f) = w.resource::<Face>()
        && f.0.get() != next
    {
        f.0.set(next);
    }
}

/// How many places back are remembered.
const HISTORY: usize = 32;
/// How far below a level's own framing zooming out pulls back out of it.
const PULL_OUT: f64 = 0.55;

pub(super) fn go(s: &mut State, level: Level) {
    let sp = &mut s.space;
    if sp.level != level {
        if sp.back.len() == HISTORY {
            sp.back.remove(0);
        }
        sp.back.push(sp.level.clone());
    }
    visit(s, level);
}

/// Back to where the person was before, passing over what's gone since.
/// Returns whether there was somewhere.
fn back(s: &mut State) -> bool {
    while let Some(level) = s.space.back.pop() {
        let there = match &level {
            Level::All => true,
            Level::Region(r) => s.space.scene.zone(*r).is_some(),
            Level::Item(t) => s.space.scene.chip(t).is_some(),
        };
        if there && level != s.space.level {
            visit(s, level);
            return true;
        }
    }
    false
}

fn visit(s: &mut State, level: Level) {
    let sp = &mut s.space;
    sp.said = None;
    sp.touched = true;
    sp.cursor = match (&sp.level, &level) {
        (_, Level::Item(t)) => Some(Target::Chip(t.clone())),
        (Level::Item(t), Level::Region(_)) => Some(Target::Chip(t.clone())),
        (Level::Region(r), Level::All) => Some(Target::Zone(*r)),
        (Level::Item(t), Level::All) => sp
            .scene
            .chip(t)
            .map(|i| Target::Zone(sp.scene.chips[i].region)),
        _ => None,
    };
    s.selected = match &level {
        Level::Item(t) => Some(t.selected()),
        _ => None,
    };
    // Opening a memory reads the rest of its session.
    if let Level::Item(Thing::Memory(k)) = &level {
        let session = s
            .nodes
            .iter()
            .flatten()
            .find(|n| &n.sync_key == k)
            .map(|n| n.session_id.clone());
        if let Some(id) = session {
            let asked = s.session_read.as_ref().is_some_and(|(_, at)| *at == id);
            if !s.space.read.contains(&id) && !asked && s.binding.is_some() {
                let serial = next();
                s.queue.push(Command {
                    serial,
                    kind: Kind::Session(id.clone()),
                });
                s.session_read = Some((serial, id));
            }
        }
    }
    let sp = &mut s.space;
    sp.level = level;
    sp.framed = true;
    if sp.size[0] > 0. {
        let to = sp.frame(&sp.level);
        sp.surface.glide_to(sp.camera, to);
    }
    s.redraw = true;
}

/// One level out. Returns whether there was one.
pub(super) fn up(s: &mut State) -> bool {
    let to = match &s.space.level {
        Level::Item(_) => match s.space.region_of(&s.space.level) {
            Some(r) => Level::Region(r),
            None => Level::All,
        },
        Level::Region(_) => Level::All,
        Level::All => return false,
    };
    go(s, to);
    true
}

fn choose(s: &mut State, t: Target) {
    s.space.cursor = Some(t.clone());
    match t {
        Target::Me => go(s, Level::All),
        Target::Example(k) => {
            s.space.touched = true;
            s.space.prefill = Some(EXAMPLES[k].1.into());
        }
        Target::Zone(r) => {
            if s.space.region_of(&s.space.level) != Some(r) {
                go(s, Level::Region(r));
            }
        }
        Target::Chip(thing) => {
            if s.space.level == Level::Item(thing.clone()) {
                up(s);
            } else {
                go(s, Level::Item(thing));
            }
        }
    }
}

/// Merge a session's own memories into the ones read already.
pub(super) fn merge(s: &mut State, id: String, more: Vec<LocusNodeSummary>) {
    let nodes = s.nodes.get_or_insert_with(Vec::new);
    let known: HashSet<String> = nodes.iter().map(|n| n.sync_key.clone()).collect();
    nodes.extend(more.into_iter().filter(|n| !known.contains(&n.sync_key)));
    nodes.sort_by_key(|n| std::cmp::Reverse(n.timestamp));
    s.space.read.insert(id);
    s.space.stale = true;
}

/// Find what the person asked about and glide to it.
pub(super) fn ask(s: &mut State, query: &str) {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return;
    }
    let score = |c: &Chip| {
        let title = c.title.to_lowercase();
        if title == q {
            3
        } else if title.starts_with(&q) {
            2
        } else if c.words.contains(&q) {
            1
        } else {
            0
        }
    };
    let best = s
        .space
        .scene
        .chips
        .iter()
        .map(|c| (score(c), c))
        .filter(|(k, _)| *k > 0)
        .max_by_key(|(k, c)| (*k, (c.fresh * 100.) as i64))
        .map(|(_, c)| c.thing.clone());
    let region = REGIONS
        .iter()
        .find(|r| r.title().to_lowercase().contains(&q))
        .copied();
    match (best, region) {
        (Some(t), _) => go(s, Level::Item(t)),
        (None, Some(r)) => go(s, Level::Region(r)),
        (None, None) => {
            s.space.said = Some(format!(
                "Medousa doesn't know anything about “{}” yet.",
                query.trim()
            ));
            s.redraw = true;
        }
    }
}

/// Where else the selected thing shows up, for its card.
pub(super) fn also(s: &State, sel: &Selected) -> Vec<(String, Thing)> {
    let scene = &s.space.scene;
    let Some(i) = scene.chip(&Thing::of(sel)) else {
        return vec![];
    };
    scene
        .linked(i)
        .into_iter()
        .map(|j| {
            let c = &scene.chips[j];
            let place = &scene.clusters[c.cluster].title;
            (
                format!("{} · {}", clip(&c.title, 30), clip(place, 20)),
                c.thing.clone(),
            )
        })
        .collect()
}

/// The breadcrumb's steps: each level up to the current one, and where a
/// step goes. The current one goes nowhere.
pub(super) fn crumbs(s: &State) -> Vec<(String, Option<Level>)> {
    let sp = &s.space;
    let mut out = vec![("Everything".to_string(), Some(Level::All))];
    if let Some(r) = sp.region_of(&sp.level) {
        out.push((r.title().into(), Some(Level::Region(r))));
    }
    if let Level::Item(t) = &sp.level
        && let Some(i) = sp.scene.chip(t)
    {
        out.push((clip(&sp.scene.chips[i].title, 32), None));
    }
    if let Some(last) = out.last_mut() {
        last.1 = None;
    }
    out
}

/// The strongest part of how a memory felt.
fn strongest(t: Tint) -> Option<usize> {
    let Tint::Posture(p) = t else {
        return None;
    };
    let w = weights(p);
    (0..5).max_by(|a, b| w[*a].total_cmp(&w[*b]))
}

/// Whether chip `i` shows under the feeling filter: memories that felt
/// mostly some other way fade. Everything that isn't a memory shows.
fn felt_shows(scene: &Scene, i: usize, felt: Option<usize>) -> bool {
    let c = &scene.chips[i];
    match (felt, &c.thing) {
        (Some(part), Thing::Memory(_)) => strongest(c.tint) == Some(part),
        _ => true,
    }
}

pub(super) fn take_wheel(w: &mut World, s: &mut State) {
    s.space.surface.take_wheel(w);
}

/// The space, on its own sky below the header. Where you are floats as
/// glass at its top left, the feeling filter at its top right, and the bar
/// to tell or ask Medousa something along its foot. Returns the space,
/// which the card floats in.
pub(super) fn view(w: &mut World, s: &mut State, parent: Entity, card: f32) -> Entity {
    s.space.inset = if s.selected.is_some() { card + 24. } else { 0. };
    let well = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        min_width: 0.,
        min_height: 0.,
        ..Layout::column()
    },));
    set_parent(w, well, parent);
    w.insert(well, Radius(sky_radius(w)));
    // The atmosphere draws first; the painted space is its child, on top.
    let sky = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
        EffectSlot::new(atmosphere::EFFECT),
    ));
    set_parent(w, sky, well);
    let slot = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
        SurfaceSlot { id: SLOT },
        Semantics {
            name: Some("What Medousa knows".into()),
            ..Default::default()
        },
    ));
    set_parent(w, slot, sky);
    w.insert(slot, Focusable);
    w.insert(slot, KeyNavigation(keys));
    w.insert(slot, AccessOverlayActivate(assist));
    whereabouts(w, s, well);
    feelings(w, s, well);
    let dock = w.spawn((
        Layout {
            width: Size::Fill,
            ..Layout::row()
        },
        Absolute {
            left: Some(GLASS),
            right: Some(GLASS + s.space.inset),
            bottom: Some(GLASS),
            ..Default::default()
        },
        Align {
            items: Items::End,
            justify: Justify::Center,
        },
        PointerPassThrough,
    ));
    set_parent(w, dock, well);
    let room = s.space.size[0] - s.space.inset - 2. * GLASS;
    let width = if room > 0. { room.min(DOCK_WIDTH) } else { DOCK_WIDTH };
    view::command_bar(w, s, dock, width);
    well
}

/// The sky's corners: a card's.
fn sky_radius(w: &World) -> f32 {
    w.resource::<rndr_ui::RadiusScale>()
        .copied()
        .unwrap_or_default()
        .of(rndr_ui::RadiusRole::Card)
}

/// What the space says under the breadcrumb: what was asked or filtered
/// for, what Medousa knows in the area that's open, or, until the person
/// has moved, how to get around.
fn caption(s: &State) -> String {
    if let Some(k) = s.felt {
        let n = s
            .space
            .scene
            .chips
            .iter()
            .filter(|c| matches!(c.thing, Thing::Memory(_)) && strongest(c.tint) == Some(k))
            .count();
        return match n {
            0 => format!("No memory felt mostly like {}", PARTS[k]),
            1 => format!("1 memory felt mostly like {}", PARTS[k]),
            n => format!("{n} memories felt mostly like {}", PARTS[k]),
        };
    }
    match &s.space.level {
        Level::Region(r) => s
            .space
            .scene
            .zone(*r)
            .map(|z| z.sentence.clone())
            .unwrap_or_default(),
        Level::All if s.space.fresh => {
            "Nothing here yet. Choose a suggestion, or tell Medousa something below.".into()
        }
        Level::All if !s.space.touched => {
            "Drag to move · Scroll to zoom · Click an area to go in".into()
        }
        _ => String::new(),
    }
}

/// Glass over the space: frosted, with its edge lit from the upper left,
/// the light everything in the space is lit by.
pub(super) fn glass_sheet(w: &mut World, e: Entity) {
    style::plane(w, e, Token::Glass);
    style::frosted_sheet(w, e);
    let Some(ui) = w.resource::<UiTheme>() else {
        return;
    };
    let light = ui.appearance == rndr_ui::Appearance::Light;
    let line = ui.color(Token::SubtleStroke);
    let white = Color::rgba(1., 1., 1., 1.);
    w.insert(
        e,
        rndr_core::BorderGradient::new(rndr_core::Gradient::Linear {
            // From the upper left corner down to the lower right.
            angle: -std::f32::consts::FRAC_PI_4,
            stops: vec![
                rndr_core::GradientStop::new(0., alpha(white, if light { 1. } else { 0.2 })),
                rndr_core::GradientStop::new(0.4, line),
                rndr_core::GradientStop::new(1., alpha(line, 0.6)),
            ],
        }),
    );
}

/// The breadcrumb, as glass at the space's top left, with its caption.
fn whereabouts(w: &mut World, s: &mut State, well: Entity) {
    let glass = w.spawn((
        Layout {
            padding: 4.,
            gap: 0.,
            ..Layout::column()
        },
        Absolute {
            top: Some(GLASS),
            left: Some(GLASS),
            ..Default::default()
        },
    ));
    set_parent(w, glass, well);
    glass_sheet(w, glass);
    let row = w.spawn((
        Layout {
            gap: 2.,
            height: Size::Px(BAR - 14.),
            ..Layout::row()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
    ));
    set_parent(w, row, glass);
    let steps = crumbs(s);
    let last = steps.len() - 1;
    // Out a level, always in the same place.
    if last > 0
        && let (name, Some(level)) = &steps[last - 1]
    {
        let id = next();
        s.actions.insert(id, Action::Visit(level.clone()));
        let h = style::icon_action(
            w,
            row,
            id,
            Icon::ChevronLeft,
            &format!("Back to {name}"),
            true,
        );
        view::quiet(w, h.label);
    }
    for (k, (name, to)) in steps.into_iter().enumerate() {
        match to {
            Some(level) => {
                let id = next();
                s.actions.insert(id, Action::Visit(level));
                let h = style::document_action(w, row, id, &name, true);
                view::quiet(w, h.label);
            }
            None => {
                let cell = inset(w, row, 8., 8., 0.);
                let t = rndr_ui::text(w, cell, &name, Typography::Emphasis).unwrap();
                w.get_mut::<Layout>(t).unwrap().width = Size::Hug;
            }
        }
        if k < last {
            let t = rndr_ui::text(w, row, "›", Typography::Label).unwrap();
            w.get_mut::<Layout>(t).unwrap().width = Size::Hug;
            view::quiet(w, t);
            w.insert(
                t,
                Padding {
                    left: 2.,
                    right: 2.,
                    ..Padding::default()
                },
            );
        }
    }
    // Measured again whenever the text engine or its fonts change; with
    // nothing to say there's nothing to measure, and nothing to redo.
    s.space.measured = rndr_core::text_revision(w);
    let said = caption(s);
    if said.is_empty() {
        return;
    }
    // As wide as the words, up to a reading measure.
    let room = (s.space.size[0] - s.space.inset - 2. * GLASS - 220.).clamp(200., 420.);
    let ui = w.resource::<UiTheme>().cloned().unwrap_or_default();
    let style = ui.typography(Typography::Caption);
    let wide = rndr_core::text_engine(w).layout(&said, &style, &[], f32::INFINITY).width;
    let room = room.min(wide.ceil() + 2.);
    let cell = inset(w, glass, 8., 8., 6.);
    let t = rndr_ui::text(w, cell, &said, Typography::Caption).unwrap();
    w.get_mut::<Layout>(t).unwrap().width = Size::Px(room);
    w.get_mut::<Label>(t).unwrap().overflow = TextOverflow::Wrap;
    view::quiet(w, t);
}

/// A cell inset from its sides, for words that need room round them.
fn inset(w: &mut World, parent: Entity, left: f32, right: f32, bottom: f32) -> Entity {
    let cell = w.spawn((Layout::row(),));
    set_parent(w, cell, parent);
    w.insert(
        cell,
        Padding {
            left,
            right,
            bottom,
            top: 0.,
        },
    );
    cell
}

/// The feeling filter: a dot in each part's colour, as glass at the space's
/// top right. Choosing one fades memories that felt mostly some other way;
/// choosing it again shows them all. Only while some memory has a feeling.
fn feelings(w: &mut World, s: &mut State, well: Entity) {
    let any = s
        .space
        .scene
        .chips
        .iter()
        .any(|c| matches!(c.tint, Tint::Posture(_)));
    if !any {
        return;
    }
    let glass = w.spawn((
        Layout {
            padding: 4.,
            gap: 0.,
            ..Layout::row()
        },
        Absolute {
            top: Some(GLASS),
            right: Some(GLASS),
            ..Default::default()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
    ));
    set_parent(w, glass, well);
    glass_sheet(w, glass);
    let label = rndr_ui::text(w, glass, "Felt", Typography::Caption).unwrap();
    w.get_mut::<Layout>(label).unwrap().width = Size::Hug;
    view::quiet(w, label);
    w.insert(
        label,
        Padding {
            left: 8.,
            right: 4.,
            ..Padding::default()
        },
    );
    for (k, part) in PARTS.iter().enumerate() {
        let on = s.felt == Some(k);
        let id = next();
        s.actions.insert(id, Action::Felt((!on).then_some(k)));
        let name = if on {
            format!("Showing what felt mostly {part}: show every feeling")
        } else {
            format!("Show what felt mostly {part}")
        };
        let h = style::icon_action(w, glass, id, Icon::Circle, &name, true);
        w.insert(h.label, Hidden);
        let size = if on { 14. } else { 10. };
        let dot = w.spawn((
            Layout {
                width: Size::Px(size),
                height: Size::Px(size),
                ..Layout::column()
            },
            Absolute {
                left: Some((style::ACTION_SIZE - size) / 2.),
                top: Some((style::ACTION_SIZE - size) / 2.),
                ..Default::default()
            },
            IgnorePointer,
        ));
        set_parent(w, dot, h.root);
        style::plane(w, dot, HUES[k]);
        w.insert(dot, Radius(size / 2.));
        if on {
            let ring = style::color(w, Token::Text);
            w.insert(
                dot,
                Border {
                    color: ring,
                    width: 1.5,
                },
            );
        } else if s.felt.is_some() {
            w.insert(dot, Opacity(0.35));
        }
    }
}

/// Each frame while the space shows: lay out what changed, take the input,
/// keep the camera on its level, light the sky, and publish the space to
/// assistive technology.
pub(super) fn update(w: &mut World, s: &mut State) {
    if s.space.measured != rndr_core::text_revision(w) {
        s.redraw = true;
    }
    let appearance = w.resource::<UiTheme>().map(|ui| ui.appearance);
    if s.space.built_in != appearance {
        s.space.built_in = appearance;
        s.redraw = true;
    }
    if s.space.stale {
        s.space.stale = false;
        let name = s.person();
        let known = Known {
            entries: &s.entries,
            nodes: s.nodes.as_deref().unwrap_or(&[]),
            notes: s.notes.as_deref().unwrap_or(&[]),
            work: s.work.as_deref().unwrap_or(&[]),
            read: &s.space.read,
        };
        let scene = build(name.as_deref(), &known);
        let loaded = s.context.is_some();
        let sp = &mut s.space;
        sp.fresh = loaded && scene.zones.iter().all(|z| z.count == 0);
        let lag = sp.scene.lag;
        sp.scene = scene;
        sp.scene.lag = lag;
        if let Level::Item(t) = &sp.level
            && sp.scene.chip(t).is_none()
        {
            sp.level = Level::All;
            s.selected = None;
        }
        let sp = &mut s.space;
        if sp.framed && !sp.surface.gliding() && sp.size[0] > 0. {
            sp.camera = sp.frame(&sp.level);
        }
        s.redraw = true;
    }
    let felt = s.felt;
    let reduced = rndr_core::motion::reduced_motion(w);
    let delta = w
        .resource::<rndr_core::Time>()
        .map_or(1. / 60., |t| t.delta.as_secs_f64());
    let mut way = way_back(w, s);
    let sp = &mut s.space;
    let Some(frame) = sp.surface.update(w, sp.camera) else {
        return;
    };
    sp.camera = frame.camera;
    // Zooming well out past what the level frames pulls back out of it.
    if frame.moved
        && sp.level != Level::All
        && !sp.surface.gliding()
        && sp.camera.zoom < sp.frame(&sp.level).zoom * PULL_OUT
    {
        way = way.or(Some(Way::Up));
    }
    if frame.moved {
        sp.framed = false;
        if !sp.touched {
            sp.touched = true;
            s.redraw = true;
        }
    }
    sp.size = [frame.rect.w, frame.rect.h];
    let fit = [frame.rect.w, frame.rect.h, sp.inset];
    if fit != sp.framed_for {
        let first = sp.framed_for[0] <= 0.;
        sp.framed_for = fit;
        if first || (sp.framed && !sp.surface.gliding()) {
            sp.camera = sp.frame(&sp.level);
        } else if sp.framed {
            // The card opened or closed mid-glide: land where the level
            // sits in the new size.
            let to = sp.frame(&sp.level);
            sp.surface.glide_to(sp.camera, to);
        }
    }
    // Things drift, except while a memory is read, under reduced motion,
    // or while the window is in the background.
    let away = w
        .resource::<rndr_core::WindowPhase>()
        .is_some_and(|p| p.armed && (!p.focused || !p.visible));
    let drifting = !reduced && !away && sp.reading().is_none();
    if drifting {
        sp.time += delta.clamp(0., 0.1);
    }
    let spinning = !reduced && !away && sp.reading().is_some();
    if spinning {
        sp.spin += delta.clamp(0., 0.1);
    }
    // Moving the camera leaves things farther back trailing it and nearer
    // ones running ahead, settling once it stops. A camera that jumps
    // rather than moves leaves nothing behind, and nothing trails under
    // reduced motion or while a memory is read.
    let z = sp.camera.zoom;
    let centre = sp
        .camera
        .view_to_content(sp.size.map(|v| f64::from(v) / 2.));
    let [last, trail] = sp.trail.unwrap_or([centre, centre]);
    let jumped = (centre[0] - last[0]).hypot(centre[1] - last[1]) * z > 150.;
    let trail = if jumped { centre } else { trail };
    let k = 1. - (-delta.clamp(0., 0.1) / 0.3).exp();
    let trail = [
        trail[0] + (centre[0] - trail[0]) * k,
        trail[1] + (centre[1] - trail[1]) * k,
    ];
    sp.trail = Some([centre, trail]);
    let lag = [centre[0] - trail[0], centre[1] - trail[1]];
    let most = 120. / z;
    let len = lag[0].hypot(lag[1]);
    sp.scene.lag = if reduced || sp.reading().is_some() || len < 1e-3 {
        [0., 0.]
    } else {
        lag.map(|v| v * (most / len).min(1.))
    };

    let input = w.resource::<Input>().cloned().unwrap_or_default();
    let p = &input.pointer;
    let at = frame.pointer;
    if let Some(at) = at.filter(|_| p.pressed && p.button == PointerButton::Left) {
        sp.press = Some(Press {
            from: at,
            last: at,
            moved: false,
        });
        sp.surface.set_captured(true);
    }
    if let (Some(at), true, Some(press)) = (at, p.down, sp.press.as_mut()) {
        if !press.moved && (at[0] - press.from[0]).hypot(at[1] - press.from[1]) >= DRAG_SLOP {
            press.moved = true;
        }
        if press.moved {
            sp.camera.pan_x += f64::from(at[0] - press.last[0]);
            sp.camera.pan_y += f64::from(at[1] - press.last[1]);
            sp.framed = false;
        }
        press.last = at;
    }
    // An area is only something to choose from outside it.
    let open = sp.region_of(&sp.level);
    let choosable = |t: &Target| match t {
        Target::Zone(r) => open != Some(*r),
        _ => true,
    };
    let mut chosen = None;
    if p.released || !p.down {
        if let Some(press) = sp.press.take().filter(|p| !p.moved) {
            // A click on nothing goes out a level.
            match sp.hit(press.from) {
                Some(t) => chosen = Some(t).filter(choosable),
                None => way = way.or(Some(Way::Up)),
            }
        }
        sp.surface.set_captured(false);
    }
    let over = at.and_then(|at| sp.hit(at)).filter(choosable);
    sp.hovered = over.clone();
    // What the pointer is on lifts and settles back once it leaves, and
    // the other areas fade while you're in one. rndr eases both, keeps
    // frames coming meanwhile, and jumps them under reduced motion.
    let tween = |secs: f64| Anim::new(Curve::tween(secs as f32, Easing::EaseInOut));
    if sp.hovered != sp.lifted {
        if let Some(left) = sp.lifted.take() {
            motion::animate_value(w, (LIFTED, left), 0., tween(LIFT_TIME));
        }
        if let Some(on) = sp.hovered.clone() {
            if motion::value_of(w, (LIFTED, &on)).is_none() {
                motion::set_value(w, (LIFTED, &on), 0.);
            }
            motion::animate_value(w, (LIFTED, &on), 1., tween(LIFT_TIME));
        }
        sp.lifted = sp.hovered.clone();
    }
    if open.is_some() {
        sp.focused = open;
    }
    let focus = if open.is_some() { 1. } else { 0. };
    motion::animate_value(w, FOCUSED, focus, tween(FOCUS_TIME));
    sp.focus = motion::value_of(w, FOCUSED).map_or(f64::from(focus), f64::from);
    // A memory grows from its small crystal into the large one as it opens,
    // and shrinks back as it closes.
    let opened = sp.reading().map(|i| sp.scene.chips[i].thing.clone());
    if opened != sp.opened {
        if let Some(was) = sp.opened.take() {
            motion::animate_value(w, (OPENED, Target::Chip(was.clone())), 0., tween(OPEN_TIME));
            sp.shut = Some(was);
        }
        if let Some(now) = &opened {
            let key = (OPENED, Target::Chip(now.clone()));
            if motion::value_of(w, &key).is_none() {
                motion::set_value(w, &key, 0.);
            }
            motion::animate_value(w, &key, 1., tween(OPEN_TIME));
        }
        sp.opened = opened;
    }
    let cursor = match (&sp.press, &over) {
        (Some(p), _) if p.moved => Some(CursorStyle::Grabbing),
        (_, Some(_)) => Some(CursorStyle::Hand),
        _ => at.map(|_| CursorStyle::Arrow),
    };
    let held = sp.press.is_some();
    sp.surface.keep_awake(w, drifting || spinning || held);
    sky(w, sp, drifting, felt);
    if let Some(cursor) = cursor {
        w.insert_resource(cursor);
    }
    if let Some(t) = chosen {
        choose(s, t);
    }
    match way {
        Some(Way::Up) => {
            up(s);
        }
        Some(Way::Back) => {
            back(s);
        }
        None => {}
    }
    publish(w, s);
}

/// Ways back out of where the person is.
enum Way {
    /// One level out.
    Up,
    /// To where they were before.
    Back,
}

/// Escape goes out a level from anywhere in the space, and the mouse's
/// back button or ⌘[ (Ctrl+[ elsewhere) back to where the person was;
/// except while they type in the bar or a menu is open. The space itself
/// takes Escape while it has the keys.
fn way_back(w: &World, s: &State) -> Option<Way> {
    let input = w.resource::<Input>()?;
    if input.pointer.pressed && input.pointer.button == PointerButton::Other(8) {
        return Some(Way::Back);
    }
    let focus = w.resource::<Focus>().and_then(|f| f.entity);
    let typing = focus.is_some() && (focus == s.teach || focus == s.ask);
    if typing || crate::menus::is_open(w) {
        return None;
    }
    let platform = w
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let held = |k: &&KeyEvent| !k.released;
    if input
        .keys
        .iter()
        .filter(held)
        .any(|k| Keystroke::character('[').primary().matches(k, platform))
    {
        return Some(Way::Back);
    }
    let spaced = focus
        .and_then(|f| w.get::<SurfaceSlot>(f))
        .is_some_and(|f| f.id == SLOT);
    let escape = |k: &&KeyEvent| k.logical == LogicalKey::Named(NamedKey::Escape);
    if !spaced && input.keys.iter().filter(held).any(|k| escape(&k)) {
        return Some(Way::Up);
    }
    None
}

/// The glow behind what shows: the person, each area, its clusters and
/// items, and the memory being read as a lit orb.
fn sky(w: &mut World, sp: &Space, drifting: bool, felt: Option<usize>) {
    let corner = sky_radius(w);
    let Some(ui) = w.resource::<UiTheme>() else {
        return;
    };
    let cam = sp.camera;
    let z = cam.zoom;
    let scene = &sp.scene;
    let rgb = |c: Color| [c.r, c.g, c.b];
    let [width, height] = sp.size.map(f64::from);
    let open = sp.region_of(&sp.level);
    // Only the area you point at, or are in, glows as a whole.
    let keyboard = pan_zoom::slot_entity(w, SLOT).is_some_and(|e| focus_ring_visible(w, e));
    let lit = sp.near(keyboard).or(open);
    let mut blobs = vec![];
    let mut add = |at: [f64; 2], reach: f64, weight: f64, color: Color| {
        let r = reach * z;
        let [x, y] = cam.content_to_view(at);
        let seen = x > -r * 3. && y > -r * 3. && x < width + r * 3. && y < height + r * 3.;
        if seen && r >= 1.5 {
            blobs.push(Blob {
                at: [x as f32, y as f32],
                r: r as f32,
                weight: weight as f32,
                color: rgb(color),
            });
        }
    };
    let quiet = |region: Region| sp.presence(region, 0.4, 0.35);
    add([0., 0.], drawn(ME, z, MOST_ME) * 2.6, 1., ui.color(Token::Accent));
    for zone in scene.zones.iter().filter(|z| lit == Some(z.region)) {
        add(
            zone.at,
            zone.r * 0.85,
            0.12 * quiet(zone.region),
            color(ui, Tint::Plain),
        );
    }
    // Only what has a feeling glows in colour; everything else stays
    // neutral.
    let felt_at = |t: Tint| matches!(t, Tint::Posture(_));
    for c in scene
        .clusters
        .iter()
        .filter(|c| lit == Some(c.region) && felt_at(c.tint))
    {
        add(c.at, c.r * 0.8, 0.45 * quiet(c.region), color(ui, c.tint));
    }
    for (i, c) in scene.chips.iter().enumerate() {
        if !felt_at(c.tint) || !scene.shows(i, open) {
            continue;
        }
        let shows = if felt_shows(scene, i, felt) { 1. } else { 0.15 };
        // A memory opening glows out with its crystal, and back as it
        // closes.
        let grown = if [&sp.opened, &sp.shut].contains(&&Some(c.thing.clone())) {
            Space::opening(w, &c.thing)
        } else {
            0.
        };
        let lit = 1. + (1. / quiet(c.region) - 1.) * grown;
        let small = drawn(c.r, z, MOST_ITEM);
        let r = small + (c.r - small) * grown;
        add(
            scene.pos(i, sp.time),
            r * 2.6,
            0.55 * quiet(c.region) * shows * lit,
            color(ui, c.tint),
        );
    }
    blobs.sort_by(|a, b| b.r.total_cmp(&a.r));
    blobs.truncate(atmosphere::MAX);
    // Its own night (or day), so the wallpaper never shows through what
    // the space's colours mean.
    let light = ui.appearance == rndr_ui::Appearance::Light;
    let canvas = ui.color(Token::Canvas);
    let base = if light {
        canvas
    } else {
        mix(canvas, Color::rgba(0., 0., 0., 1.), 0.35)
    };
    // Far behind it all, a faint nebula in the mix of how memories felt,
    // stronger the more there are.
    let moods: Vec<Color> = scene
        .chips
        .iter()
        .filter(|c| felt_at(c.tint))
        .map(|c| color(ui, c.tint))
        .collect();
    let nebula = (!moods.is_empty()).then(|| {
        let n = moods.len() as f32;
        let sum = |f: fn(&Color) -> f32| moods.iter().map(f).sum::<f32>() / n;
        let [r, g, b] = [sum(|c| c.r), sum(|c| c.g), sum(|c| c.b)];
        // Mixed colours grey out: give the mix back its hue.
        let grey = (r + g + b) / 3.;
        let hue = |v: f32| (grey + (v - grey) * 2.2).clamp(0., 1.);
        [hue(r), hue(g), hue(b), (n / 6.).min(1.)]
    });
    let next = Sky {
        blobs,
        nebula,
        pan: [cam.pan_x as f32, cam.pan_y as f32],
        time: sp.time as f32,
        light,
        stars: true,
        orb: None,
        fit: false,
        base: Some([base.r, base.g, base.b]),
        radius: corner,
    };
    if let Some(h) = w.resource::<Heavens>() {
        h.0.set(next);
    }
    // Frames keep coming for the twinkle only while the space drifts.
    let slot = w.entities_with::<EffectSlot>().into_iter().find(|e| {
        w.get::<EffectSlot>(*e)
            .is_some_and(|s| s.id == atmosphere::EFFECT)
    });
    if let Some(e) = slot
        && let Some(effect) = w.get_mut::<EffectSlot>(e)
        && effect.animated != drifting
    {
        effect.animated = drifting;
    }
}

/// What can be chosen, as list items on the slot, the keyboard's one
/// focused.
fn publish(w: &mut World, s: &State) {
    items::publish(w, SLOT, &s.space.items(), s.space.cursor.as_ref());
}

/// An assistive Click on a published item.
fn assist(w: &mut World, owner: Entity, id: u64) -> AccessCommandResult {
    let Some(t) = items::key_of::<Target>(w, owner, id) else {
        return AccessCommandResult::Rejected;
    };
    with(w, |_, s| choose(s, t)).map_or(AccessCommandResult::Rejected, |_| {
        AccessCommandResult::Applied
    })
}

fn keys(w: &mut World, _owner: Entity, e: &KeyEvent) -> bool {
    with(w, |_, s| key(s, e)).unwrap_or(false)
}

/// Arrows move between what's at this level, Home and End to the first and
/// last, Enter or Space choose, and Escape goes out a level.
pub(super) fn key(s: &mut State, e: &KeyEvent) -> bool {
    let list = s.space.items();
    match items::navigate(&list, s.space.cursor.as_ref(), e) {
        None => false,
        Some(Nav::Stay) => true,
        Some(Nav::Leave) => up(s),
        Some(Nav::Activate(t)) => {
            choose(s, t);
            true
        }
        Some(Nav::Focus(t)) => {
            // Moving between things while one is open opens the next.
            if let (Level::Item(_), Target::Chip(thing)) = (&s.space.level, &t) {
                visit(s, Level::Item(thing.clone()));
            }
            s.space.cursor = Some(t);
            true
        }
    }
}

// ---------------------------------------------------------------- tests

/// Land the camera on its level, and a memory opening or closing, at once.
#[cfg(test)]
pub(super) fn settle(w: &mut World) {
    let Some(s) = w.resource_mut::<Slot>().and_then(|s| s.0.as_mut()) else {
        return;
    };
    s.space.surface = PanZoom::new(SLOT);
    s.space.camera = s.space.frame(&s.space.level);
    // What the level opens, whether or not a frame has seen it yet.
    let opened = s
        .space
        .reading()
        .map(|i| s.space.scene.chips[i].thing.clone());
    s.space.opened = opened.clone();
    let shut = s.space.shut.clone().filter(|t| Some(t) != opened.as_ref());
    for (t, to) in [(opened, 1.), (shut, 0.)] {
        if let Some(t) = t {
            motion::set_value(w, (OPENED, Target::Chip(t)), to);
        }
    }
}

/// What's under `at`, in the space's own view points.
#[cfg(test)]
pub(super) fn hit_of(s: &State, at: [f32; 2]) -> Option<Target> {
    s.space.hit(at)
}

/// How far memory `t` has grown into its crystal, 0 to 1.
#[cfg(test)]
pub(super) fn opening_of(w: &World, t: &Thing) -> f64 {
    Space::opening(w, t)
}

/// How far back `t` sits, 0 nearest to 1 farthest.
#[cfg(test)]
pub(super) fn depth_of(s: &State, t: &Thing) -> Option<f64> {
    s.space.scene.chip(t).map(|i| s.space.scene.depth(i))
}

/// How far, in space units, `t` is drawn from its place by the camera's
/// lag.
#[cfg(test)]
pub(super) fn trailing(s: &State, t: &Thing) -> [f64; 2] {
    let scene = &s.space.scene;
    scene.chip(t).map_or([0., 0.], |i| {
        let k = (scene.depth(i) - 0.5) * 2. * PARALLAX;
        scene.lag.map(|v| v * k)
    })
}

/// How long an opened memory's crystal has turned, in seconds.
#[cfg(test)]
pub(super) fn spin_of(s: &State) -> f64 {
    s.space.spin
}

/// How much `t` is lifted, 1 at rest.
#[cfg(test)]
pub(super) fn lift_of(w: &World, t: &Target) -> f64 {
    Space::lifted(w, t)
}

#[cfg(test)]
pub(super) fn camera(s: &State) -> Camera {
    s.space.camera
}

/// The glass over the space at `size`, in view points.
#[cfg(test)]
pub(super) fn glass(s: &State, size: [f64; 2]) -> [[f64; 4]; 3] {
    s.space.glass(size)
}

/// What can be chosen, in view points.
#[cfg(test)]
pub(super) fn items_of(s: &State) -> Vec<items::Item<Target>> {
    s.space.items()
}

/// Where `t` is and how big, in space units.
#[cfg(test)]
pub(super) fn place(s: &State, t: &Target) -> Option<([f64; 2], f64)> {
    s.space.place(t)
}

#[cfg(test)]
pub(super) fn sentence_of(s: &State, r: Region) -> Option<String> {
    s.space.scene.zone(r).map(|z| z.sentence.clone())
}

/// An area's clusters, in order, with their items' titles.
#[cfg(test)]
pub(super) fn clusters_of(s: &State, r: Region) -> Vec<(String, Vec<String>)> {
    let sc = &s.space.scene;
    sc.clusters
        .iter()
        .enumerate()
        .filter(|(_, c)| c.region == r)
        .map(|(i, c)| {
            let items = sc
                .chips
                .iter()
                .filter(|k| k.cluster == i)
                .map(|k| k.title.clone())
                .collect();
            (c.title.clone(), items)
        })
        .collect()
}

/// Each area: where it sits, how far it reaches, what's in it, and how
/// much of that waits until you go in.
#[cfg(test)]
pub(super) fn zones(s: &State) -> Vec<(Region, [f64; 2], f64, usize, usize)> {
    s.space
        .scene
        .zones
        .iter()
        .map(|z| (z.region, z.at, z.r, z.count, z.hidden))
        .collect()
}

/// How much an area shows, 0 to 1, as the painter fades it.
#[cfg(test)]
pub(super) fn presence_of(s: &State, r: Region) -> f64 {
    s.space.presence(r, 0.3, 0.4)
}

/// How many of an area's items show where the camera is.
#[cfg(test)]
pub(super) fn shown(s: &State, r: Region) -> usize {
    let sc = &s.space.scene;
    let open = s.space.region_of(&s.space.level);
    (0..sc.chips.len())
        .filter(|&i| sc.chips[i].region == r && sc.shows(i, open))
        .count()
}

/// The memories that show under the feeling filter.
#[cfg(test)]
pub(super) fn showing(s: &State) -> Vec<String> {
    let sc = &s.space.scene;
    (0..sc.chips.len())
        .filter(|&i| matches!(sc.chips[i].thing, Thing::Memory(_)))
        .filter(|&i| felt_shows(sc, i, s.felt))
        .map(|i| sc.chips[i].title.clone())
        .collect()
}

#[cfg(test)]
pub(super) fn sky_now(w: &World) -> Sky {
    w.resource::<Heavens>()
        .map(|h| h.0.get())
        .unwrap_or_default()
}

#[cfg(test)]
pub(super) fn face_now(w: &World) -> Sky {
    w.resource::<Face>().map(|f| f.0.get()).unwrap_or_default()
}

// ---------------------------------------------------------------- painting

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

/// How strongly each part of a posture shows, 0 to 1. ψ runs past one, so
/// it is scaled down.
fn weights(p: [f64; 5]) -> [f64; 5] {
    let mut w = p.map(|v| v.clamp(0., 1.));
    w[4] = (p[4] / 4.).clamp(0., 1.);
    w
}

/// A colour for a tint: a posture's two strongest parts, mixed by how
/// strong each is.
fn color(ui: &UiTheme, t: Tint) -> Color {
    match t {
        Tint::Plain => mix(ui.color(Token::Secondary), ui.color(Token::Text), 0.35),
        Tint::Posture(p) => {
            let w = weights(p);
            let mut order = [0, 1, 2, 3, 4];
            order.sort_by(|a, b| w[*b].total_cmp(&w[*a]));
            let (a, b) = (order[0], order[1]);
            let sum = w[a] + w[b];
            let t = if sum > 0. { w[b] / sum } else { 0. };
            mix(ui.color(HUES[a]), ui.color(HUES[b]), t as f32)
        }
    }
}

fn alpha(c: Color, a: f32) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a * a)
}

/// The icosahedron a memory is drawn as: twelve corners round the origin,
/// and its twenty faces, wound the same way.
const PHI: f64 = std::f64::consts::GOLDEN_RATIO;
const ICOSA_VERTS: [[f64; 3]; 12] = [
    [-1., PHI, 0.],
    [1., PHI, 0.],
    [-1., -PHI, 0.],
    [1., -PHI, 0.],
    [0., -1., PHI],
    [0., 1., PHI],
    [0., -1., -PHI],
    [0., 1., -PHI],
    [PHI, 0., -1.],
    [PHI, 0., 1.],
    [-PHI, 0., -1.],
    [-PHI, 0., 1.],
];
const ICOSA_FACES: [[usize; 3]; 20] = [
    [0, 11, 5],
    [0, 5, 1],
    [0, 1, 7],
    [0, 7, 10],
    [0, 10, 11],
    [1, 5, 9],
    [5, 11, 4],
    [11, 10, 2],
    [10, 7, 6],
    [7, 1, 8],
    [3, 9, 4],
    [3, 4, 2],
    [3, 2, 6],
    [3, 6, 8],
    [3, 8, 9],
    [4, 9, 5],
    [2, 4, 11],
    [6, 2, 10],
    [8, 6, 7],
    [9, 8, 1],
];

/// An opened memory as an icosahedron of `scale` space units about `at`:
/// its faces tinted by stability, friction, logic and autonomy as strongly
/// as each was felt, streams of each running in from either side, and a
/// pearl at its heart. `spin` seconds turn it. `open`, 0 to 1, is how far
/// it has grown from a small crystal turned by `from`: its light, streams
/// and heart fade in as it does.
#[allow(clippy::too_many_arguments)]
fn crystal(
    canvas: &mut Canvas,
    ui: &UiTheme,
    at: [f64; 2],
    scale: f64,
    weights: [f64; 5],
    spin: f64,
    z: f64,
    open: f64,
    from: [f64; 3],
) {
    let hue = |k: usize| ui.color(HUES[k]);
    let w = |k: usize| weights[k];
    // What it felt like overall: the four parts, mixed by strength.
    let total: f64 = (0..4).map(w).sum::<f64>().max(1e-6);
    let mixed = (0..4).fold(Color::rgba(0., 0., 0., 1.), |c, k| {
        let h = hue(k);
        let f = (w(k) / total) as f32;
        Color::rgba(c.r + h.r * f, c.g + h.g * f, c.b + h.b * f, 1.)
    });
    let white = Color::rgba(1., 1., 1., 1.);
    let px = |v: f64| v / z;
    // It turns, and breathes a little.
    let t = 6. + spin * 0.48;
    let scale = scale * (1. + (t * 0.28).sin() * 0.03);
    let unit = scale / 78.;

    let stop = |offset: f64, c: Color, a: f64| {
        GradientStop::new(offset as f32, alpha(c, (a * open) as f32))
    };
    let glow = |r: f64, stops: [(f64, f64); 3]| {
        PathGradient::radial(
            [at[0] as f32, at[1] as f32],
            r as f32,
            stops.iter().map(|&(o, a)| stop(o, mixed, a)).collect(),
        )
    };
    // A soft light around it.
    canvas.fill_gradient(
        circle(at, scale * 1.55),
        glow(scale * 1.55, [(0., 0.11), (0.5, 0.05), (1., 0.)]),
        FillRule::NonZero,
    );

    // Streams of each part, the strongest first, running in from either
    // side and fading in and out.
    let mut order = [0, 1, 2, 3];
    order.sort_by(|a, b| w(*b).total_cmp(&w(*a)));
    let mut seed: f64 = 0.;
    for side in [-1., 1.] {
        for (n, &k) in order.iter().enumerate() {
            let count = (w(k) * 3.).round() as usize + 1;
            let (from, to) = (hue(k), hue(order[(n + 1) % 4]));
            for j in 0..count {
                seed += 1.;
                let phase = (seed * 12.9898).sin().fract().abs() * TAU;
                let speed = 0.35 + (seed * 78.233).sin().fract().abs() * 0.25;
                let offset = (j as f64 - (count as f64 - 1.) / 2.) * 6. * unit;
                let (sx, ex) = (at[0] + side * 2.08 * scale, at[0] + side * 0.85 * scale);
                let y = at[1] + offset;
                let wave = (t * speed + phase).sin() * (10. * unit + offset.abs() * 0.4);
                let mut path = Path::builder();
                path.move_to([sx as f32, y as f32]).cubic_to(
                    [(sx + (ex - sx) * 0.37) as f32, (y + wave) as f32],
                    [(sx + (ex - sx) * 0.79) as f32, (y - wave * 0.5) as f32],
                    [ex as f32, (y + offset * 0.1) as f32],
                );
                // From where it starts to the crystal's edge.
                let stops = if side < 0. {
                    vec![stop(0., from, 0.), stop(0.4, from, 0.48), stop(0.85, to, 0.28), stop(1., to, 0.)]
                } else {
                    vec![stop(0., from, 0.), stop(0.15, from, 0.28), stop(0.6, to, 0.48), stop(1., to, 0.)]
                };
                canvas.stroke_gradient(
                    path.build(),
                    PathGradient::linear([sx as f32, 0.], [ex as f32, 0.], stops),
                    Stroke::solid(((w(k) * 2.4 + 0.4) * unit) as f32).with_cap(rndr_paint::Cap::Round),
                );
            }
        }
    }

    // A soft light inside it.
    canvas.fill_gradient(
        circle(at, scale * 0.75),
        glow(scale * 0.75, [(0., 0.15), (0.5, 0.07), (1., 0.)]),
        FillRule::NonZero,
    );

    // Its faces, the far ones first.
    let own = [t * 0.17, t * 0.23, t * 0.07];
    let seen = turned(
        &ICOSA_VERTS,
        at,
        scale,
        [0, 1, 2].map(|k| from[k] + (own[k] - from[k]) * open),
    );
    let mut faces: Vec<(usize, f64)> = ICOSA_FACES
        .iter()
        .enumerate()
        .map(|(i, f)| (i, f.iter().map(|&v| seen[v].1).sum::<f64>() / 3.))
        .collect();
    faces.sort_by(|a, b| a.1.total_cmp(&b.1));
    // Each corner is lit by how near it is, and shines a little where it
    // faces the light at the upper left, as the pearl does; the colours
    // blend across each face.
    let corner = |v: usize, k: usize| {
        let (p, depth) = seen[v];
        let near = (depth + 1.) / 2.;
        let bright = 0.14 + near * 0.42;
        let lit = ((at[0] - p[0]) + (at[1] - p[1])) / (scale * std::f64::consts::SQRT_2);
        let shine = (lit.max(0.) * near * 0.35) as f32;
        let h = hue(k);
        let c = Color::rgba(
            h.r + (1. - h.r) * shine,
            h.g + (1. - h.g) * shine,
            h.b + (1. - h.b) * shine,
            1.,
        );
        alpha(
            c,
            ((bright * w(k) * 0.65 + bright * 0.28).min(0.82) * open) as f32,
        )
    };
    for (i, depth) in faces {
        let near = (depth + 1.) / 2.;
        let k = i % 4;
        let points = ICOSA_FACES[i].map(|v| [seen[v].0[0] as f32, seen[v].0[1] as f32]);
        canvas.triangles(&points, &ICOSA_FACES[i].map(|v| corner(v, k)), &[0, 1, 2]);
        let [a, b, c] = points;
        let mut path = Path::builder();
        path.move_to(a).line_to(b).line_to(c).close();
        canvas.stroke(
            path.build(),
            alpha(white, ((0.07 + near * 0.11) * open) as f32),
            Stroke::solid(px(0.5) as f32),
        );
    }

    // The pearl at its heart, lit from the upper left.
    let r = scale * 0.22;
    let lit = [at[0] - r * 0.3, at[1] - r * 0.35];
    canvas.fill_gradient(
        circle(at, r),
        PathGradient::radial(
            [lit[0] as f32, lit[1] as f32],
            (r * 1.35) as f32,
            vec![
                stop(0., white, 0.88 + (t * 0.56).sin() * 0.08),
                stop(0.4 / 1.35, mixed, 0.72),
                stop(1., mixed, 0.),
            ],
        ),
        FillRule::NonZero,
    );
}

/// How memory `seed`'s small crystal is turned after `t` seconds.
fn gem_turn(seed: usize, t: f64) -> [f64; 3] {
    let spin = seed as f64 * 2.399 + t * 0.06;
    [spin * 0.7 + 0.4, spin, seed as f64 * 0.9]
}

/// `verts`, turned by `[rx, ry, rz]` and seen from in front: where each
/// lands about `at` at `scale`, and how near it is, -1 to 1.
fn turned(
    verts: &[[f64; 3]],
    at: [f64; 2],
    scale: f64,
    [rx, ry, rz]: [f64; 3],
) -> Vec<([f64; 2], f64)> {
    verts
        .iter()
        .map(|v| {
            let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let [x, y, z] = [v[0] / n, v[1] / n, v[2] / n];
            let (y1, z1) = (y * rx.cos() - z * rx.sin(), y * rx.sin() + z * rx.cos());
            let (x2, z2) = (x * ry.cos() + z1 * ry.sin(), -x * ry.sin() + z1 * ry.cos());
            let (x3, y3) = (x2 * rz.cos() - y1 * rz.sin(), x2 * rz.sin() + y1 * rz.cos());
            let fov = 3. / (3. + z2);
            ([at[0] + x3 * scale * fov, at[1] + y3 * scale * fov], z2)
        })
        .collect()
}

/// Where the space's light comes from: the upper left, as on the crystal
/// and its pearl.
const LIGHT: [f64; 2] = [
    -std::f64::consts::FRAC_1_SQRT_2,
    -std::f64::consts::FRAC_1_SQRT_2,
];

/// How much `p` faces the light, from `at` on a form `r` across: 1 on its
/// lit side, 0 through its middle, and below on its far side.
fn facing(at: [f64; 2], p: [f64; 2], r: f64) -> f64 {
    ((p[0] - at[0]) * LIGHT[0] + (p[1] - at[1]) * LIGHT[1]) / r.max(1e-9)
}

/// Below this many view points across, a form is a plain dot; below
/// `DETAIL` it keeps its shading but not its shadow and glint.
const DOT: f64 = 5.;
const DETAIL: f64 = 12.;

fn at32(p: [f64; 2]) -> [f32; 2] {
    [p[0] as f32, p[1] as f32]
}

/// A soft shadow under a form `r` across at `at`, falling away from the
/// light.
fn shadow(canvas: &mut Canvas, at: [f64; 2], r: f64, strength: f32) {
    let below = [at[0] - LIGHT[0] * r * 0.22, at[1] - LIGHT[1] * r * 0.3];
    let black = Color::rgba(0., 0., 0., 1.);
    canvas.fill_gradient(
        circle(below, r * 1.3),
        PathGradient::radial(
            at32(below),
            (r * 1.3) as f32,
            vec![
                GradientStop::new(0., alpha(black, strength)),
                GradientStop::new(0.55, alpha(black, strength * 0.45)),
                GradientStop::new(1., alpha(black, 0.)),
            ],
        ),
        FillRule::NonZero,
    );
}

/// A small lit sphere of `body`, `r` across at `at`, at opacity `f`:
/// brighter toward the light, darker away from it, with a glint and a
/// soft shadow once it's large enough to see them. `z` is the zoom.
fn pearl(canvas: &mut Canvas, ui: &UiTheme, at: [f64; 2], r: f64, body: Color, f: f32, z: f64) {
    let seen = r * z * 2.;
    if seen < DOT {
        canvas.fill(circle(at, r), alpha(body, f), FillRule::NonZero);
        return;
    }
    let light = ui.appearance == rndr_ui::Appearance::Light;
    let white = Color::rgba(1., 1., 1., 1.);
    let black = Color::rgba(0., 0., 0., 1.);
    // By day the grey is a lighter pearl rather than a ball of lead.
    let body = if light { mix(body, white, 0.3) } else { body };
    if seen >= DETAIL {
        shadow(canvas, at, r, if light { 0.12 } else { 0.4 } * f);
    }
    let lit = [at[0] + LIGHT[0] * r * 0.45, at[1] + LIGHT[1] * r * 0.45];
    canvas.fill_gradient(
        circle(at, r),
        PathGradient::radial(
            at32(lit),
            (r * 1.45) as f32,
            vec![
                GradientStop::new(0., alpha(mix(body, white, 0.45), f)),
                GradientStop::new(0.45, alpha(body, f)),
                GradientStop::new(
                    1.,
                    alpha(mix(body, black, if light { 0.2 } else { 0.55 }), f),
                ),
            ],
        ),
        FillRule::NonZero,
    );
    if seen >= DETAIL {
        let glint = [at[0] + LIGHT[0] * r * 0.45, at[1] + LIGHT[1] * r * 0.45];
        canvas.fill_gradient(
            circle(glint, r * 0.38),
            PathGradient::radial(
                at32(glint),
                (r * 0.38) as f32,
                vec![
                    GradientStop::new(0., alpha(white, 0.55 * f)),
                    GradientStop::new(1., alpha(white, 0.)),
                ],
            ),
            FillRule::NonZero,
        );
    }
}

/// Faces of a solid, lit: each corner darker the farther it is and
/// brighter where it faces the light, from the colour and opacity `paint`
/// gives its face, blended across each face, far faces first. The near
/// faces' edges are drawn in `edge`.
#[allow(clippy::too_many_arguments)]
fn facets(
    canvas: &mut Canvas,
    seen: &[([f64; 2], f64)],
    faces: &[[usize; 3]],
    at: [f64; 2],
    r: f64,
    paint: impl Fn(usize) -> (Color, f64),
    edge: Color,
    width: f64,
) {
    let mut order: Vec<usize> = (0..faces.len()).collect();
    let depth = |k: usize| faces[k].iter().map(|&v| seen[v].1).sum::<f64>();
    order.sort_by(|a, b| depth(*a).total_cmp(&depth(*b)));
    let white = Color::rgba(1., 1., 1., 1.);
    let black = Color::rgba(0., 0., 0., 1.);
    let mut points = Vec::with_capacity(faces.len() * 3);
    let mut colors = Vec::with_capacity(faces.len() * 3);
    let mut rims = Path::builder();
    for &k in &order {
        let (hue, strength) = paint(k);
        for &v in &faces[k] {
            let (p, depth) = seen[v];
            let near = (depth + 1.) / 2.;
            // Far corners fall into shade; near ones facing the light shine.
            let dark = ((1. - near) * 0.6) as f32;
            let shine = (facing(at, p, r).max(0.) * near * 0.45) as f32;
            points.push(at32(p));
            colors.push(alpha(
                mix(mix(hue, black, dark), white, shine),
                strength as f32,
            ));
        }
        let [a, b, c] = faces[k].map(|v| seen[v].0);
        // A face turned toward us winds the other way once projected.
        let turn = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if turn < 0. {
            rims.move_to(at32(a))
                .line_to(at32(b))
                .line_to(at32(c))
                .close();
        }
    }
    let indices: Vec<u32> = (0..points.len() as u32).collect();
    canvas.triangles(&points, &colors, &indices);
    canvas.stroke(rims.build(), edge, Stroke::solid(width as f32));
}

/// A memory not being read: a small crystal, its faces in the colours of
/// how it felt, turned its own way and turning slowly with `t`. Small, it
/// is a dot in its mixed colour.
#[allow(clippy::too_many_arguments)]
fn gem(
    canvas: &mut Canvas,
    ui: &UiTheme,
    at: [f64; 2],
    r: f64,
    posture: [f64; 5],
    seed: usize,
    t: f64,
    f: f32,
    z: f64,
) {
    let mixed = color(ui, Tint::Posture(posture));
    let weights = weights(posture);
    if r * z * 2. < DOT {
        canvas.fill(circle(at, r), alpha(mixed, f), FillRule::NonZero);
        return;
    }
    if r * z * 2. >= DETAIL {
        let light = ui.appearance == rndr_ui::Appearance::Light;
        shadow(canvas, at, r * 0.9, if light { 0.1 } else { 0.35 } * f);
    }
    let seen = turned(&ICOSA_VERTS, at, r * 1.08, gem_turn(seed, t));
    let white = Color::rgba(1., 1., 1., 1.);
    facets(
        canvas,
        &seen,
        &ICOSA_FACES,
        at,
        r,
        |k| {
            let part = k % 4;
            (
                ui.color(HUES[part]),
                (0.35 + weights[part] * 0.65) * f64::from(f),
            )
        },
        alpha(white, 0.14 * f),
        0.5 / z,
    );
}

/// The octahedron an area's hub is drawn as.
const OCTA_VERTS: [[f64; 3]; 6] = [
    [1., 0., 0.],
    [-1., 0., 0.],
    [0., 1., 0.],
    [0., -1., 0.],
    [0., 0., 1.],
    [0., 0., -1.],
];
const OCTA_FACES: [[usize; 3]; 8] = [
    [0, 2, 4],
    [2, 1, 4],
    [1, 3, 4],
    [3, 0, 4],
    [2, 0, 5],
    [1, 2, 5],
    [3, 1, 5],
    [0, 3, 5],
];

/// An area's hub: a grey glass octahedron `r` across, lit like the rest,
/// turning very slowly.
#[allow(clippy::too_many_arguments)]
fn hub_glass(
    canvas: &mut Canvas,
    ui: &UiTheme,
    at: [f64; 2],
    r: f64,
    body: Color,
    seed: usize,
    t: f64,
    f: f32,
    z: f64,
) {
    if r * z * 2. < DOT {
        canvas.fill(circle(at, r), alpha(body, f), FillRule::NonZero);
        return;
    }
    let light = ui.appearance == rndr_ui::Appearance::Light;
    shadow(canvas, at, r, if light { 0.12 } else { 0.4 } * f);
    let spin = seed as f64 * 1.1 + t * 0.03;
    let seen = turned(&OCTA_VERTS, at, r * 1.2, [0.5, spin, 0.18]);
    let white = Color::rgba(1., 1., 1., 1.);
    let body = if light { mix(body, white, 0.3) } else { body };
    facets(
        canvas,
        &seen,
        &OCTA_FACES,
        at,
        r,
        |_| (body, f64::from(f)),
        alpha(mix(body, white, 0.6), 0.6 * f),
        0.8 / z,
    );
}

/// A quadratic curve from `a` round `mid` to `b`, as eight straight
/// pieces.
fn bent(a: [f64; 2], mid: [f64; 2], b: [f64; 2]) -> Vec<([f64; 2], [f64; 2])> {
    let at = |t: f64| along(a, mid, b, t);
    (0..8)
        .map(|k| (at(f64::from(k) / 8.), at(f64::from(k + 1) / 8.)))
        .collect()
}

/// The point `t` of the way along the quadratic curve from `a` round
/// `mid` to `b`.
fn along(a: [f64; 2], mid: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    let u = 1. - t;
    [
        u * u * a[0] + 2. * u * t * mid[0] + t * t * b[0],
        u * u * a[1] + 2. * u * t * mid[1] + t * t * b[1],
    ]
}

/// A thread from `a` round `mid` to `b` that narrows as it goes: `wide`
/// view points across at each end, and `color` at opacity `f` at each
/// end, so it's heavier and brighter where it starts. `z` is the zoom.
fn strand(
    canvas: &mut Canvas,
    [a, mid, b]: [[f64; 2]; 3],
    wide: [f64; 2],
    color: Color,
    f: [f32; 2],
    z: f64,
) {
    const STEPS: usize = 16;
    let (mut left, mut right) = (vec![], vec![]);
    for k in 0..=STEPS {
        let t = k as f64 / STEPS as f64;
        let p = along(a, mid, b, t);
        // Which way the curve runs here, for the thread's two sides.
        let d = [
            2. * (1. - t) * (mid[0] - a[0]) + 2. * t * (b[0] - mid[0]),
            2. * (1. - t) * (mid[1] - a[1]) + 2. * t * (b[1] - mid[1]),
        ];
        let len = d[0].hypot(d[1]).max(1e-9);
        let half = (wide[0] + (wide[1] - wide[0]) * t) / z / 2.;
        let n = [-d[1] / len * half, d[0] / len * half];
        left.push(at32([p[0] + n[0], p[1] + n[1]]));
        right.push(at32([p[0] - n[0], p[1] - n[1]]));
    }
    right.reverse();
    left.extend(right);
    canvas.fill_gradient(
        Path::polygon(&left),
        PathGradient::linear(
            at32(a),
            at32(b),
            vec![
                GradientStop::new(0., alpha(color, f[0])),
                GradientStop::new(1., alpha(color, f[1])),
            ],
        ),
        FillRule::NonZero,
    );
}

/// `count` soft glints carried along the thread from `b` in to `a`, a
/// pass every `1 / speed` seconds of `t`, fading in and out at the ends.
/// `size` is in view points at zoom `z`; `seed` keeps threads out of step.
#[allow(clippy::too_many_arguments)]
fn pulses(
    canvas: &mut Canvas,
    [a, mid, b]: [[f64; 2]; 3],
    count: usize,
    speed: f64,
    t: f64,
    seed: f64,
    color: Color,
    f: f32,
    size: f64,
    z: f64,
) {
    let r = size / z;
    for k in 0..count {
        let gone = (k as f64 / count as f64 + seed + t * speed).fract();
        let at = along(a, mid, b, 1. - gone);
        let f = f * (gone * std::f64::consts::PI).sin().powf(0.7) as f32;
        canvas.fill_gradient(
            circle(at, r),
            PathGradient::radial(
                at32(at),
                r as f32,
                vec![
                    GradientStop::new(0., alpha(color, f)),
                    GradientStop::new(0.12, alpha(color, f * 0.6)),
                    GradientStop::new(0.4, alpha(color, f * 0.15)),
                    GradientStop::new(1., alpha(color, 0.)),
                ],
            ),
            FillRule::NonZero,
        );
    }
}

fn circle(at: [f64; 2], r: f64) -> Path {
    Path::ellipse([at[0] as f32, at[1] as f32], [r as f32, r as f32])
}

/// `r` space units, no larger than `most` view points at zoom `z`.
fn drawn(r: f64, z: f64, most: f64) -> f64 {
    r.min(most / z)
}

/// How wide and tall `words` set at `px` view points, wrapped at `wrap`,
/// read: measured by the text engine that draws them.
fn measure(world: &World, ui: &UiTheme, words: &str, px: f64, weight: u16, wrap: f64) -> [f64; 2] {
    let mut style = ui.typography(Typography::Caption);
    style.size = px as f32;
    style.weight = weight;
    let laid = rndr_core::text_engine(world).layout(words, &style, &[], wrap as f32);
    [f64::from(laid.width), f64::from(laid.height)]
}

/// One piece of a label's line.
struct Run {
    words: String,
    px: f64,
    weight: u16,
    color: Color,
    /// Wraps at this many view points.
    wrap: f64,
}
impl Run {
    fn new(words: impl Into<String>, px: f64, weight: u16, color: Color) -> Self {
        Self {
            words: words.into(),
            px,
            weight,
            color,
            wrap: f64::INFINITY,
        }
    }
}

/// A label: lines of runs on a backing, by a node.
struct Tag {
    lines: Vec<Vec<Run>>,
    /// The node, in space units, and its radius in view points.
    at: [f64; 2],
    r: f64,
    first: [f64; 2],
    must: bool,
    /// A card, for a sentence, rather than a pill.
    card: bool,
    fade: f32,
}

/// Words at `px` screen points with their top left at `at`, wrapped at
/// `wrap` screen points.
#[allow(clippy::too_many_arguments)]
fn words(
    canvas: &mut Canvas,
    world: &World,
    ui: &UiTheme,
    text: &str,
    at: [f64; 2],
    px: f64,
    wrap: f64,
    z: f64,
    color: Color,
    weight: u16,
) {
    let mut style = ui.typography(Typography::Caption);
    style.size = (px / z) as f32;
    style.weight = weight;
    canvas.text(
        world,
        TextSource {
            text: text.to_string(),
            style,
            spans: vec![],
            max_width: (wrap / z) as f32,
            origin: [at[0] as f32, at[1] as f32],
            color,
        },
    );
}

struct Painter;

impl CanvasPainter for Painter {
    fn paint(&self, world: &World, canvas: &mut Canvas) {
        let Some(s) = world.resource::<Slot>().and_then(|s| s.0.as_ref()) else {
            return;
        };
        let (Some(rect), Some(ui)) = (
            pan_zoom::slot_rect(world, SLOT),
            world.resource::<UiTheme>(),
        ) else {
            return;
        };
        let sp = &s.space;
        let scene = &sp.scene;
        let cam = sp.camera;
        let z = cam.zoom;
        let t = sp.time;
        canvas.set_camera(cam.affine().then(Affine::translate(rect.x, rect.y)));
        let [vx, vy, vw, vh] = cam.visible([rect.w, rect.h], 80.);
        let seen = |at: [f64; 2], r: f64| {
            at[0] + r >= vx && at[0] - r <= vx + vw && at[1] + r >= vy && at[1] - r <= vy + vh
        };
        // Screen points in space units, so lines and text keep their size.
        let px = |v: f64| v / z;
        let line = |v: f64| Stroke::solid(px(v) as f32);
        let text = ui.color(Token::Text);
        let quiet = ui.color(Token::Secondary);
        let raised = ui.color(Token::Raised);
        let focus_ring = ui.color(Token::Focus);
        let keyboard =
            pan_zoom::slot_entity(world, SLOT).is_some_and(|e| focus_ring_visible(world, e));
        let open = sp.region_of(&sp.level);
        let reading = sp.reading();
        let picked = match &sp.level {
            Level::Item(th) => scene.chip(th),
            _ => None,
        };
        let hover_chip = match &sp.hovered {
            Some(Target::Chip(th)) => scene.chip(th),
            _ => None,
        };
        let near = sp.near(keyboard);
        let lit: Vec<usize> = picked
            .or(hover_chip)
            .map(|i| scene.linked(i))
            .unwrap_or_default()
            .into_iter()
            .filter(|&j| scene.shows(j, open))
            .collect();
        let fade = |region: Region| sp.presence(region, 0.3, 0.4);
        let hub_of = |region: Region| scene.zone(region).map_or([0., 0.], |z| z.at);
        // How large each thing looks: never more than a few dozen points
        // across, and what the pointer is on a little larger.
        let me_r = drawn(ME, z, MOST_ME) * Space::lifted(world, &Target::Me);
        let hub_r = |zone: &Zone| {
            let r = if zone.count == 0 { HUB * 0.7 } else { HUB };
            drawn(r, z, MOST_HUB) * Space::lifted(world, &Target::Zone(zone.region))
        };
        let sub_r = drawn(SUB, z, MOST_SUB);
        // An item as it sits among the others: farther back, a little
        // smaller, and each breathing slowly in its own time.
        let small_r = |i: usize| {
            let c = &scene.chips[i];
            drawn(c.r, z, MOST_ITEM)
                * Space::lifted(world, &Target::Chip(c.thing.clone()))
                * (1. - 0.2 * scene.depth(i))
                * (1. + BREATH * (t * 0.9 + c.seed * TAU).sin())
        };
        let chip_r = |i: usize| {
            if reading == Some(i) {
                scene.chips[i].r
            } else {
                small_r(i)
            }
        };
        // Memories open as crystals, or growing into or out of one, and
        // how far.
        let growing: Vec<(usize, f64)> = [&sp.opened, &sp.shut]
            .into_iter()
            .flatten()
            .filter_map(|t| scene.chip(t).map(|i| (i, Space::opening(world, t))))
            .filter(|&(_, o)| o > 0.001)
            .collect();
        let open_of = |i: usize| growing.iter().find(|g| g.0 == i).map_or(0., |g| g.1);

        // While Medousa knows nothing yet, the areas wait: you, and the
        // suggestions round you, instead.
        let zones = scene.zones.iter().filter(|_| !sp.fresh);
        // Every line drawn, in space units, for the names to keep off.
        let mut lines: Vec<([f64; 2], [f64; 2])> = vec![];
        // A curved thread from you to each area, heavier the more it holds.
        for zone in zones.clone() {
            let [x, y] = zone.at;
            let len = x.hypot(y).max(1.);
            let bend = len * 0.12;
            let mid = [x / 2. - y / len * bend, y / 2. + x / len * bend];
            lines.extend(bent([0., 0.], mid, [x, y]));
            let on = near == Some(zone.region) || open == Some(zone.region);
            let f = fade(zone.region) as f32;
            // To an area with nothing in it yet, a faint broken thread.
            if zone.count == 0 {
                let mut path = Path::builder();
                path.move_to([0., 0.])
                    .quad_to([mid[0] as f32, mid[1] as f32], [x as f32, y as f32]);
                canvas.stroke(
                    path.build(),
                    alpha(text, (if on { 0.55 } else { 0.12 }) * f),
                    line(1.).dashed(vec![px(3.) as f32, px(4.) as f32]),
                );
                continue;
            }
            // Heavier and brighter by you, narrowing out to the area, and
            // carrying glints in toward you, quicker the more it holds.
            let heavy = (zone.count as f64).sqrt();
            let wide = 1. + (heavy * 0.3).min(2.);
            let strength: f32 = if on { 0.55 } else { 0.22 };
            let curve = [[0., 0.], mid, [x, y]];
            strand(
                canvas,
                curve,
                [wide * 1.8, wide * 0.6],
                text,
                [(strength * 1.6).min(0.65) * f, strength * 0.6 * f],
                z,
            );
            pulses(
                canvas,
                curve,
                if heavy > 3. { 3 } else { 2 },
                (0.06 + heavy * 0.012).min(0.16),
                t,
                zone.region as usize as f64 * 0.37,
                text,
                (if on { 0.7 } else { 0.45 }) * f,
                7. + wide * 2.,
                z,
            );
        }
        // Spokes: from each hub to its groups, narrowing outward, and in
        // the area you're at or pointing to, carrying glints in to the hub.
        for (k, c) in scene.clusters.iter().enumerate() {
            if c.node && seen(c.at, c.r) {
                let hub = hub_of(c.region);
                lines.push((hub, c.at));
                let f = fade(c.region) as f32;
                let mid = [(hub[0] + c.at[0]) / 2., (hub[1] + c.at[1]) / 2.];
                let curve = [hub, mid, c.at];
                strand(canvas, curve, [1.8, 0.7], text, [0.3 * f, 0.12 * f], z);
                if open == Some(c.region) || near == Some(c.region) {
                    pulses(
                        canvas,
                        curve,
                        1,
                        0.11,
                        t,
                        k as f64 * 0.29,
                        text,
                        0.4 * f,
                        7.,
                        z,
                    );
                }
            }
        }
        // Items hang off their group by a faint spoke, only seen close up
        // or on the area you point at.
        for (i, c) in scene.chips.iter().enumerate() {
            let at = scene.pos(i, t);
            let close = open == Some(c.region) || near == Some(c.region);
            if !close || !scene.shows(i, open) || !seen(at, c.r + 200.) {
                continue;
            }
            let from = scene.clusters[c.cluster].at;
            let shows = if felt_shows(scene, i, s.felt) {
                1.
            } else {
                0.3
            };
            lines.push((from, at));
            let mut path = Path::builder();
            path.move_to([from[0] as f32, from[1] as f32])
                .line_to([at[0] as f32, at[1] as f32]);
            canvas.stroke(
                path.build(),
                alpha(color(ui, c.tint), (0.16 * fade(c.region) * shows) as f32),
                line(1.),
            );
        }
        // Lines to where the open or hovered thing also shows up.
        if let Some(from) = picked.or(hover_chip) {
            let a = scene.pos(from, t);
            for &j in &lit {
                let b = scene.pos(j, t);
                let bend = (b[0] - a[0]).hypot(b[1] - a[1]) * 0.18;
                let mid = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2. - bend];
                lines.extend(bent(a, mid, b));
                let mut path = Path::builder();
                path.move_to([a[0] as f32, a[1] as f32])
                    .quad_to([mid[0] as f32, mid[1] as f32], [b[0] as f32, b[1] as f32]);
                canvas.stroke(
                    path.build(),
                    alpha(text, 0.5),
                    line(1.5).dashed(vec![px(4.) as f32, px(4.) as f32]),
                );
            }
        }

        // The memory being read opens into a crystal, turning slowly: it
        // grows out of its small one, and back into it as it closes.
        for (k, &(i, o)) in growing.iter().enumerate() {
            if growing[..k].iter().any(|g| g.0 == i) {
                continue;
            }
            if let Tint::Posture(p) = scene.chips[i].tint {
                let from = small_r(i) * 1.08;
                let scale = from + (scene.chips[i].r * CRYSTAL - from) * o;
                let turn = gem_turn(i, t);
                crystal(
                    canvas,
                    ui,
                    scene.pos(i, t),
                    scale,
                    weights(p),
                    sp.spin,
                    z,
                    o,
                    turn,
                );
            }
        }

        // You, inside two tilted orbits that turn slowly.
        let me = ui.color(Token::Accent);
        let dim = if reading.is_some() { 0.4 } else { 1. };
        for (tilt, way) in [(0.5, 1.), (-0.65, -1.)] {
            let turn: f64 = tilt + t * 0.04 * way;
            let (a, b) = (me_r * 2.3, me_r * 0.8);
            let mut path = Path::builder();
            for step in 0..=72 {
                let u = f64::from(step) / 72. * TAU;
                let (x, y) = (u.cos() * a, u.sin() * b);
                let p = [
                    (x * turn.cos() - y * turn.sin()) as f32,
                    (x * turn.sin() + y * turn.cos()) as f32,
                ];
                if step == 0 {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                }
            }
            canvas.stroke(path.build(), alpha(me, 0.35 * dim), line(1.));
        }
        pearl(
            canvas,
            ui,
            [0., 0.],
            me_r,
            mix(me, text, 0.15),
            0.95 * dim,
            z,
        );
        canvas.stroke(
            circle([0., 0.], me_r),
            alpha(mix(me, text, 0.5), 0.6 * dim),
            line(1.),
        );
        if sp.hovered == Some(Target::Me) {
            canvas.stroke(circle([0., 0.], me_r + px(4.)), alpha(me, 0.9), line(2.));
        }
        // Round a profile with nothing in it, three suggestions of what to
        // tell Medousa: faint and broken-edged until you point at one.
        if sp.fresh && open.is_none() {
            for k in 0..EXAMPLES.len() {
                let at = example_at(k);
                let target = Target::Example(k);
                let on = sp.hovered.as_ref() == Some(&target);
                let r = drawn(ORB + 2., z, MOST_ITEM) * Space::lifted(world, &target);
                let mut path = Path::builder();
                path.move_to([0., 0.]).line_to([at[0] as f32, at[1] as f32]);
                canvas.stroke(
                    path.build(),
                    alpha(text, if on { 0.35 } else { 0.14 }),
                    line(1.).dashed(vec![px(3.) as f32, px(5.) as f32]),
                );
                let hub = color(ui, Tint::Plain);
                pearl(
                    canvas,
                    ui,
                    at,
                    r,
                    mix(hub, raised, 0.7),
                    if on { 0.9 } else { 0.55 },
                    z,
                );
                canvas.stroke(
                    circle(at, r),
                    alpha(hub, if on { 0.95 } else { 0.55 }),
                    line(1.).dashed(vec![px(3.) as f32, px(3.) as f32]),
                );
                if keyboard && sp.cursor.as_ref() == Some(&target) {
                    canvas.stroke(circle(at, r + px(7.)), focus_ring, line(2.));
                }
            }
        }
        // Each area's hub, and each group's node off it.
        // Hubs are neutral; an area shows its own colour only as a thin
        // ring while you point at it or are in it.
        let hub = color(ui, Tint::Plain);
        for zone in zones.clone() {
            // An area with nothing in it yet is dormant: smaller, fainter,
            // and only outlined.
            let dormant = zone.count == 0;
            let f = fade(zone.region) as f32 * if dormant { 0.6 } else { 1. };
            let size = hub_r(zone);
            let edge = if dormant {
                line(1.).dashed(vec![px(3.) as f32, px(3.) as f32])
            } else {
                line(1.)
            };
            if dormant {
                canvas.fill_stroke(
                    circle(zone.at, size),
                    alpha(mix(hub, raised, 0.85), f),
                    FillRule::NonZero,
                    alpha(hub, 0.9 * f),
                    edge,
                );
            } else {
                let seed = REGIONS.iter().position(|r| *r == zone.region).unwrap_or(0);
                hub_glass(
                    canvas,
                    ui,
                    zone.at,
                    size,
                    mix(hub, raised, 0.45),
                    seed,
                    t,
                    f,
                    z,
                );
            }
            if near == Some(zone.region) || open == Some(zone.region) {
                let hue = ui.color(zone.region.hue());
                canvas.stroke(circle(zone.at, size + px(4.)), alpha(hue, 0.9), line(1.5));
            }
            if keyboard && sp.cursor == Some(Target::Zone(zone.region)) {
                canvas.stroke(circle(zone.at, size + px(7.)), focus_ring, line(2.));
            }
        }
        for c in scene.clusters.iter().filter(|c| c.node) {
            if !seen(c.at, sub_r) {
                continue;
            }
            let tint = color(ui, c.tint);
            let f = fade(c.region) as f32;
            let body = mix(
                tint,
                raised,
                if matches!(c.tint, Tint::Plain) {
                    0.5
                } else {
                    0.2
                },
            );
            pearl(canvas, ui, c.at, sub_r, body, f, z);
            canvas.stroke(circle(c.at, sub_r), alpha(tint, 0.45 * f), line(1.));
        }
        // The items, with rings for what's hovered, open, linked, or the
        // keyboard's, farthest first. What sits well back, large enough to
        // tell, and isn't pointed at, open or linked is softened in one
        // blurred layer beneath the rest.
        let soft = |i: usize| {
            let c = &scene.chips[i];
            let near = reading == Some(i)
                || picked == Some(i)
                || hover_chip == Some(i)
                || lit.contains(&i)
                || sp.cursor == Some(Target::Chip(c.thing.clone()));
            !near && scene.depth(i) > 0.55 && chip_r(i) * z * 2. >= DETAIL
        };
        let mut order: Vec<usize> = (0..scene.chips.len())
            .filter(|&i| scene.shows(i, open) && seen(scene.pos(i, t), scene.chips[i].r))
            .collect();
        order.sort_by(|&a, &b| {
            soft(b)
                .cmp(&soft(a))
                .then(scene.depth(b).total_cmp(&scene.depth(a)))
        });
        let mut softened = false;
        for i in order {
            let c = &scene.chips[i];
            let at = scene.pos(i, t);
            if soft(i) != softened {
                if softened {
                    canvas.pop_layer();
                } else {
                    canvas.push_layer(SceneLayer::default().with_blur(px(0.9) as f32));
                }
                softened = !softened;
            }
            let tint = color(ui, c.tint);
            let shows = if felt_shows(scene, i, s.felt) {
                1.
            } else {
                0.2
            };
            let dim = if reading == Some(i) {
                1.
            } else {
                (fade(c.region) * shows * (0.5 + 0.5 * c.fresh) * (1. - 0.2 * scene.depth(i)))
                    as f32
            };
            let cr = chip_r(i);
            let shape = match c.thing {
                // A note is a small page.
                Thing::Note(_) => Path::round_rect(
                    Rect {
                        x: (at[0] - cr) as f32,
                        y: (at[1] - cr) as f32,
                        w: (cr * 2.) as f32,
                        h: (cr * 2.) as f32,
                    },
                    (cr * 0.35) as f32,
                ),
                _ => circle(at, cr),
            };
            // The memory being read is its crystal, and its small one fades
            // as that grows.
            let grown = open_of(i);
            if grown < 0.999 {
                let mut edge = line(1.);
                // What Medousa isn't sure of yet has a broken edge.
                if c.sure < 0.6 {
                    edge = edge.dashed(vec![px(3.) as f32, px(2.) as f32]);
                }
                // A memory is a small crystal in how it felt, a note a lit
                // page, anything else a pearl.
                match (&c.thing, c.tint) {
                    (_, Tint::Posture(p)) => {
                        let dim = dim * (1. - grown) as f32;
                        gem(canvas, ui, at, small_r(i), p, i, t, dim, z);
                        if c.sure < 0.6 {
                            canvas.stroke(circle(at, cr), alpha(tint, 0.6 * dim), edge);
                        }
                    }
                    (Thing::Note(_), _) => {
                        let white = Color::rgba(1., 1., 1., 1.);
                        let black = Color::rgba(0., 0., 0., 1.);
                        let body = mix(tint, raised, 0.5);
                        let corner =
                            |k: f64| at32([at[0] + LIGHT[0] * cr * k, at[1] + LIGHT[1] * cr * k]);
                        if cr * z * 2. >= DETAIL {
                            shadow(canvas, at, cr, 0.3 * dim);
                        }
                        canvas.fill_gradient(
                            shape.clone(),
                            PathGradient::linear(
                                corner(1.),
                                corner(-1.),
                                vec![
                                    GradientStop::new(0., alpha(mix(body, white, 0.35), dim)),
                                    GradientStop::new(1., alpha(mix(body, black, 0.35), dim)),
                                ],
                            ),
                            FillRule::NonZero,
                        );
                        canvas.stroke(shape, alpha(tint, 0.6 * dim), edge);
                    }
                    _ => {
                        pearl(canvas, ui, at, cr, mix(tint, raised, 0.5), dim, z);
                        canvas.stroke(shape, alpha(tint, 0.5 * dim), edge);
                    }
                }
            }
            let open = reading == Some(i);
            if !open && (picked == Some(i) || hover_chip == Some(i) || lit.contains(&i)) {
                let ring = if lit.contains(&i) { text } else { tint };
                canvas.stroke(circle(at, cr + px(4.)), alpha(ring, 0.9), line(2.));
            }
            if keyboard && sp.cursor == Some(Target::Chip(c.thing.clone())) {
                let cr = if open { c.r * CRYSTAL_REACH } else { cr };
                canvas.stroke(circle(at, cr + px(7.)), focus_ring, line(2.));
            }
        }
        if softened {
            canvas.pop_layer();
        }

        // Words, at a size that reads at any zoom. Each label is measured,
        // sits on a soft backing, and takes the first side of its node
        // that's clear of other nodes and of the labels placed before it:
        // you first, then areas, groups, and items last.
        let light_ui = ui.appearance == rndr_ui::Appearance::Light;
        let shade = if light_ui {
            ui.color(Token::Canvas)
        } else {
            mix(ui.color(Token::Canvas), Color::rgba(0., 0., 0., 1.), 0.35)
        };
        let view = |p: [f64; 2]| cam.content_to_view(p);
        let mut tags: Vec<Tag> = vec![];
        if reading.is_none() {
            let name = s.person().unwrap_or_else(|| "You".into());
            tags.push(Tag {
                lines: vec![vec![Run::new(name, 14., 600, text)]],
                at: [0., 0.],
                r: me_r * z,
                first: [0., 1.],
                must: true,
                card: false,
                fade: 1.,
            });
        }
        if sp.fresh && open.is_none() {
            for (k, (name, _)) in EXAMPLES.iter().enumerate() {
                let on = sp.hovered == Some(Target::Example(k));
                tags.push(Tag {
                    lines: vec![vec![Run::new(
                        *name,
                        12.,
                        if on { 600 } else { 500 },
                        if on { text } else { quiet },
                    )]],
                    at: example_at(k),
                    r: drawn(ORB + 2., z, MOST_ITEM) * z,
                    first: example_at(k),
                    must: true,
                    card: false,
                    fade: 1.,
                });
            }
        }
        if let Some(i) = reading {
            // Named under its posture.
            let c = &scene.chips[i];
            let mut run = Run::new(c.title.clone(), 13., 600, text);
            run.wrap = 260.;
            tags.push(Tag {
                lines: vec![vec![run]],
                at: scene.pos(i, t),
                r: c.r * CRYSTAL_REACH * z,
                first: [0., 1.],
                must: true,
                card: false,
                fade: 1.,
            });
        }
        // Each area's name and how much it holds, on the side away from
        // you; from above, how much more waits inside, and for the one the
        // pointer is on, what Medousa knows there, as a card.
        for zone in zones.clone() {
            if reading.is_some() || !seen(zone.at, zone.r) {
                continue;
            }
            let f = fade(zone.region) as f32;
            let mut lines = vec![if zone.count == 0 {
                vec![Run::new(
                    format!("{} · none yet", zone.region.title()),
                    12.,
                    500,
                    quiet,
                )]
            } else {
                vec![
                    Run::new(zone.region.title(), 13., 600, text),
                    Run::new(format!(" · {}", zone.count), 12., 500, quiet),
                ]
            }];
            let pointed = near == Some(zone.region);
            if open.is_none() && zone.hidden > 0 && !pointed {
                lines.push(vec![Run::new(
                    format!("{} more inside", zone.hidden),
                    11.,
                    500,
                    quiet,
                )]);
            }
            if pointed {
                let mut said = Run::new(zone.sentence.clone(), 12., 450, quiet);
                said.wrap = 240.;
                lines.push(vec![said]);
            }
            tags.push(Tag {
                lines,
                at: zone.at,
                r: hub_r(zone) * z,
                first: zone.heading,
                must: true,
                card: pointed,
                fade: f,
            });
        }
        // Inside an area, each group's name by its node, and for a session
        // when it happened, away from the hub.
        for c in scene.clusters.iter().filter(|c| c.node) {
            if open != Some(c.region) || reading.is_some() || !seen(c.at, c.r + px(200.)) {
                continue;
            }
            let [hx, hy] = hub_of(c.region);
            let mut lines = vec![vec![Run::new(clip(&c.title, 26), 12., 600, text)]];
            if !c.when.is_empty() {
                lines.push(vec![Run::new(c.when.clone(), 11., 500, quiet)]);
            }
            tags.push(Tag {
                lines,
                at: c.at,
                r: sub_r * z,
                first: [c.at[0] - hx, c.at[1] - hy],
                must: false,
                card: false,
                fade: 1.,
            });
        }
        // Items: what's hovered, open or linked first, as they must show;
        // then, inside an area, the rest where there's room, beside each on
        // the side away from its group.
        let mut items: Vec<(bool, usize)> = vec![];
        for (i, c) in scene.chips.iter().enumerate() {
            let at = scene.pos(i, t);
            let on = picked == Some(i) || hover_chip == Some(i) || lit.contains(&i);
            let room = c.r * z >= 6. && open == Some(c.region);
            if reading == Some(i) || !(on || room) || !seen(at, c.r + px(200.)) {
                continue;
            }
            if reading.is_some() && !lit.contains(&i) {
                continue;
            }
            items.push((on, i));
        }
        items.sort_by_key(|(on, _)| !on);
        for (on, i) in items {
            let c = &scene.chips[i];
            let at = scene.pos(i, t);
            let from = scene.clusters[c.cluster].at;
            let shows = if felt_shows(scene, i, s.felt) {
                1.
            } else {
                0.3
            };
            tags.push(Tag {
                lines: vec![vec![Run::new(
                    clip(&c.title, 30),
                    12.,
                    if on { 600 } else { 500 },
                    if on { text } else { quiet },
                )]],
                at,
                r: chip_r(i) * z,
                first: [at[0] - from[0], at[1] - from[1]],
                must: on,
                card: false,
                fade: shows,
            });
        }

        // What labels keep clear of: every node that shows, in view points.
        let mut nodes: Vec<([f64; 2], f64)> = vec![(view([0., 0.]), me_r * z)];
        for zone in zones.clone() {
            nodes.push((view(zone.at), hub_r(zone) * z + 2.));
        }
        if sp.fresh && open.is_none() {
            for k in 0..EXAMPLES.len() {
                nodes.push((view(example_at(k)), drawn(ORB + 2., z, MOST_ITEM) * z + 2.));
            }
        }
        for c in scene.clusters.iter().filter(|c| c.node) {
            nodes.push((view(c.at), sub_r * z + 2.));
        }
        for (i, c) in scene.chips.iter().enumerate() {
            if scene.shows(i, open) && c.r * z >= 1. {
                let r = if reading == Some(i) {
                    c.r * CRYSTAL_REACH
                } else {
                    chip_r(i)
                };
                nodes.push((view(scene.pos(i, t)), r * z + 2.));
            }
        }

        // Each label's lines, measured, with room round them on the backing.
        let pad = |card: bool| if card { [10., 7.] } else { [6., 2.] };
        // Each run's size, line by line, and the whole label's.
        type Sized = (Vec<Vec<[f64; 2]>>, [f64; 2]);
        let sized: Vec<Sized> = tags
            .iter()
            .map(|tag| {
                let runs: Vec<Vec<[f64; 2]>> = tag
                    .lines
                    .iter()
                    .map(|line| {
                        line.iter()
                            .map(|r| measure(world, ui, &r.words, r.px, r.weight, r.wrap))
                            .collect()
                    })
                    .collect();
                let [px_, py_] = pad(tag.card);
                let w_ = runs
                    .iter()
                    .map(|l| l.iter().map(|m| m[0]).sum::<f64>())
                    .fold(0., f64::max);
                let h_: f64 = runs
                    .iter()
                    .map(|l| l.iter().map(|m| m[1]).fold(0., f64::max))
                    .sum();
                (runs, [w_ + px_ * 2., h_ + py_ * 2.])
            })
            .collect();
        let pt = |p: [f64; 2]| [p[0] as f32, p[1] as f32];
        let wants: Vec<labels::Want> = tags
            .iter()
            .zip(&sized)
            .map(|(tag, (_, size))| labels::Want {
                size: pt(*size),
                at: pt(view(tag.at)),
                radius: tag.r as f32,
                toward: pt(tag.first),
                must: tag.must,
            })
            .collect();
        let (fw, fh) = (f64::from(rect.w), f64::from(rect.h));
        let taken = sp.glass([fw, fh]);
        let clear = Clear {
            frame: [fw as f32, fh as f32],
            boxes: taken
                .iter()
                .map(|t| Rect {
                    x: t[0] as f32,
                    y: t[1] as f32,
                    w: t[2] as f32,
                    h: t[3] as f32,
                })
                .collect(),
            dots: nodes.iter().map(|(c, r)| (pt(*c), *r as f32)).collect(),
            lines: lines.iter().map(|(a, b)| (pt(view(*a)), pt(view(*b)))).collect(),
        };
        let spots: Vec<Option<[f64; 4]>> = labels::place(&wants, &clear)
            .into_iter()
            .map(|b| b.map(|b| [b.x, b.y, b.w, b.h].map(f64::from)))
            .collect();
        for ((tag, (runs, _)), b) in tags.iter().zip(&sized).zip(spots) {
            let Some([bx, by, bw, bh]) = b else {
                continue;
            };
            let o = cam.view_to_content([bx, by]);
            let backing = Path::round_rect(
                Rect {
                    x: o[0] as f32,
                    y: o[1] as f32,
                    w: px(bw) as f32,
                    h: px(bh) as f32,
                },
                px(if tag.card { 8. } else { bh / 2. }) as f32,
            );
            let body = if tag.card {
                alpha(mix(shade, text, 0.08), 0.95 * tag.fade)
            } else {
                alpha(shade, 0.62 * tag.fade)
            };
            canvas.fill(backing.clone(), body, FillRule::NonZero);
            // Its edge catches the light at the upper left, as the glass
            // over the space does.
            let white = Color::rgba(1., 1., 1., 1.);
            // Blended in linear light, a faint white still shows plainly:
            // a name's edge is lit only there, a card's outlined faintly.
            let lit = if light_ui { 1. } else { 0.25 };
            let tail = alpha(text, if tag.card { 0.06 } else { 0. } * tag.fade);
            canvas.stroke_gradient(
                backing,
                PathGradient::linear(
                    // Across its upper left corner only, however long it is.
                    at32(o),
                    at32([o[0] + px(bh), o[1] + px(bh)]),
                    vec![
                        GradientStop::new(0., alpha(white, lit * tag.fade)),
                        GradientStop::new(0.7, tail),
                        GradientStop::new(1., tail),
                    ],
                ),
                line(1.),
            );
            let [px_, py_] = pad(tag.card);
            let mut y = by + py_;
            for (line, sizes) in tag.lines.iter().zip(runs) {
                let tall = sizes.iter().map(|m| m[1]).fold(0., f64::max);
                let mut x = bx + px_;
                for (run, m) in line.iter().zip(sizes) {
                    words(
                        canvas,
                        world,
                        ui,
                        &run.words,
                        cam.view_to_content([x, y + (tall - m[1])]),
                        run.px,
                        run.wrap,
                        z,
                        alpha(run.color, tag.fade),
                        run.weight,
                    );
                    x += m[0];
                }
                y += tall;
            }
        }

    }
}
