//! The profile as a space. The person's orb sits in the middle, with the
//! people, preferences and facts Medousa knows around it. Their sessions
//! spread further out, each with its memories on an orbit. The camera glides
//! between four levels: You, All sessions, one Session, and one Memory. In
//! between, the person can pan and zoom anywhere.
//!
//! Layout and sizes follow Resonantia's Weaver. Sessions sit on a
//! golden-angle spiral and memories fan out on a squashed orbit. A session's
//! size comes from how much it holds and a memory's from its ψ. Colours come
//! from the theme's hues, mixed by how each memory felt.
use super::atmosphere::{self, Blob, Orb, Sky};
use super::*;
use crate::native_style as style;
use chrono::{DateTime, Utc};
use rndr_paint::pan_zoom::{self, Camera, PanZoom};
use rndr_paint::{
    Affine, Canvas, CanvasPainter, CanvasRegistry, FillRule, Path, Stroke, TextSource,
};
use rndr_ui::{
    SegmentedControl, Token, Typography, UiId, UiTheme,
    selection::{OptionId, SelectOption, SelectionProps},
};
use std::collections::{BTreeMap, HashSet};
use std::f64::consts::TAU;

/// The space's `SurfaceSlot`.
pub(super) const SLOT: u64 = 0x5052_5350;
/// π(3 − √5): consecutive sessions and memories turn by it, so none line up.
const GOLDEN: f64 = 2.399_963_229_728_653;
/// The person's orb.
const ME: f64 = 30.;
/// Facts circle close in. Preferences sit outside the people.
const FACTS: f64 = 62.;
const PREFERENCES: f64 = 210.;
/// Notes tied to no session sit on a ring outside the preferences.
const NOTE_RING: f64 = 250.;
/// Notes placed at once: the ones tied to a session first, then the newest.
const NOTES_SHOWN: usize = 60;
/// The parts of how a memory felt, in posture order.
pub(super) const PARTS: [&str; 5] = ["Stability", "Friction", "Logic", "Autonomy", "ψ"];
/// Memories sit on orbits squashed this much top to bottom.
const SQUASH: f64 = 0.72;
const MEMORY_ZOOM: f64 = 6.;
/// The timeline strip's height, floating as glass along the space's foot.
const TIMELINE: f32 = 32.;
/// Where the track starts inside the strip, after its name.
const TIMELINE_LEFT: f32 = 76.;
/// The timeline's own slot, painted on the glass strip.
pub(super) const TIMELINE_SLOT: u64 = 0x5052_544C;
/// About the level bar's height, floating as glass along the space's top.
pub(super) const BAR: f32 = 50.;
/// The gap between the glass and the edge of the space.
pub(super) const GLASS: f32 = 10.;
/// A press that moves this far, in view points, pans instead of choosing.
const DRAG_SLOP: f32 = 4.;
const LEVELS: [&str; 4] = ["You", "All sessions", "Session", "Memory"];

/// Where the camera is about.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum Level {
    #[default]
    You,
    Sessions,
    Session(String),
    Memory(String),
}
impl Level {
    fn index(&self) -> u64 {
        match self {
            Self::You => 0,
            Self::Sessions => 1,
            Self::Session(_) => 2,
            Self::Memory(_) => 3,
        }
    }
}

/// Something placed in the space.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Item {
    Me,
    Entry(String),
    Session(String),
    Moment(String),
    /// A note, by its path in the vault.
    Note(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tint {
    Accent,
    Hue(Token),
    /// Stability, friction, logic, autonomy and ψ.
    Posture([f64; 5]),
}

struct Body {
    item: Item,
    at: [f64; 2],
    r: f64,
    tint: Tint,
    label: String,
    /// Spoken by assistive technology, with the label.
    detail: String,
    seed: f64,
    /// How far it drifts.
    drift: f64,
    /// The session a memory circles: it drifts with it.
    host: Option<usize>,
    /// A person's trust, drawn as the thread to the person's orb.
    trust: Option<f64>,
}

struct Group {
    id: String,
    body: usize,
    orbit: f64,
    moments: Vec<usize>,
    /// Notes written in this session.
    notes: Vec<usize>,
    newest: DateTime<Utc>,
}

#[derive(Default)]
struct Scene {
    bodies: Vec<Body>,
    groups: Vec<Group>,
}

impl Scene {
    fn find(&self, item: &Item) -> Option<usize> {
        self.bodies.iter().position(|b| &b.item == item)
    }
    fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }
    /// The session a memory belongs to.
    fn group_of(&self, key: &str) -> Option<&Group> {
        let host = self.bodies[self.find(&Item::Moment(key.into()))?].host?;
        self.groups.iter().find(|g| g.body == host)
    }
    /// Where body `i` is at `t` seconds, drifting with its session.
    fn pos(&self, i: usize, t: f64) -> [f64; 2] {
        let b = &self.bodies[i];
        let [x, y] = add(b.at, sway(b, t));
        match b.host {
            Some(h) => add([x, y], sway(&self.bodies[h], t)),
            None => [x, y],
        }
    }
}

fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}
fn sway(b: &Body, t: f64) -> [f64; 2] {
    let phase = b.seed * TAU;
    [
        (t * 0.22 + phase).sin() * b.drift,
        (t * 0.19 + phase * 1.7).cos() * b.drift * SQUASH,
    ]
}
/// A stable fraction for `s`, so a layout doesn't move between reads.
fn seed(s: &str) -> f64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    (h >> 11) as f64 / (1u64 << 53) as f64
}
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n - 1).collect();
    out.push('…');
    out
}

fn build(entries: &[Entry], nodes: &[LocusNodeSummary], notes: &[VaultNoteSummary]) -> Scene {
    let mut bodies = vec![Body {
        item: Item::Me,
        at: [0., 0.],
        r: ME,
        tint: Tint::Accent,
        label: String::new(),
        detail: String::new(),
        seed: 0.,
        drift: 0.,
        host: None,
        trust: None,
    }];
    let shelf =
        |s: &[Shelf]| -> Vec<&Entry> { entries.iter().filter(|e| s.contains(&e.shelf)).collect() };
    let ring = |bodies: &mut Vec<Body>,
                list: Vec<&Entry>,
                turn: f64,
                place: &dyn Fn(&Entry) -> (f64, f64, Token)| {
        let n = list.len().max(1) as f64;
        for (i, e) in list.into_iter().enumerate() {
            let (radius, r, hue) = place(e);
            let a = turn + i as f64 / n * TAU;
            bodies.push(Body {
                item: Item::Entry(e.id.clone()),
                at: [a.cos() * radius, a.sin() * radius],
                r,
                tint: Tint::Hue(hue),
                label: clip(&e.title, 28),
                detail: e.shelf.label().into(),
                seed: seed(&e.id),
                drift: 2.5,
                host: None,
                trust: e.trust,
            });
        }
    };
    ring(&mut bodies, shelf(&[Shelf::Fact]), 0.4, &|_| {
        (FACTS, 4.5, Token::HueYellow)
    });
    // Trust pulls a person in.
    ring(
        &mut bodies,
        shelf(&[Shelf::Person, Shelf::Connection]),
        -0.6,
        &|e| {
            let hue = match e.shelf {
                Shelf::Person => Token::HuePink,
                _ => Token::HuePurple,
            };
            (
                96. + (1. - e.trust.unwrap_or(0.5).clamp(0., 1.)) * 64.,
                11.,
                hue,
            )
        },
    );
    ring(&mut bodies, shelf(&[Shelf::Preference]), 1.1, &|_| {
        (PREFERENCES, 7., Token::HueGreen)
    });

    // Sessions, newest nearest the person.
    let mut by: BTreeMap<&str, Vec<&LocusNodeSummary>> = BTreeMap::new();
    for n in nodes {
        by.entry(n.session_id.as_str()).or_default().push(n);
    }
    let mut sessions: Vec<(&str, Vec<&LocusNodeSummary>)> = by.into_iter().collect();
    for (_, moments) in &mut sessions {
        moments.sort_by_key(|n| n.timestamp);
    }
    sessions.sort_by_key(|(_, m)| std::cmp::Reverse(m.last().map(|n| n.timestamp)));
    let size = |count: f64| {
        let r = (8. + count * 1.65).min(28.);
        let inner = (r + 8.) / SQUASH;
        (r, inner, (inner + 20. + count.min(40.) * 1.6).max(66.))
    };
    let widest = sessions
        .iter()
        .map(|(_, m)| size(m.len() as f64).2)
        .fold(66., f64::max);
    let spacing = widest * 1.15;
    let start = NOTE_RING + 30. + widest;
    let mut groups = vec![];
    for (i, (id, moments)) in sessions.into_iter().enumerate() {
        let count = moments.len() as f64;
        let s = seed(id);
        let (r, inner, orbit) = size(count);
        let angle = i as f64 * GOLDEN + s * 1.8;
        let radial = (start * start + spacing * spacing * (i as f64 + 0.5)).sqrt();
        let center = [angle.cos() * radial, angle.sin() * radial];
        let postures: Vec<[f64; 5]> = moments.iter().filter_map(|n| feel(n)).collect();
        let tint = if postures.is_empty() {
            Tint::Hue(Token::HueBlue)
        } else {
            let mut sum = [0.; 5];
            for p in &postures {
                for k in 0..5 {
                    sum[k] += p[k] / postures.len() as f64;
                }
            }
            Tint::Posture(sum)
        };
        let newest = moments.last().map_or_else(Utc::now, |n| n.timestamp);
        let body = bodies.len();
        bodies.push(Body {
            item: Item::Session(id.to_string()),
            at: center,
            r,
            tint,
            label: clip(
                &moments
                    .last()
                    .map(|n| view::headline(n))
                    .unwrap_or_default(),
                32,
            ),
            detail: match moments.len() {
                1 => "1 memory".into(),
                n => format!("{n} memories"),
            },
            seed: s,
            drift: 8. + (count * 0.35).min(12.),
            host: None,
            trust: None,
        });
        let mut members = vec![];
        for (k, n) in moments.iter().enumerate() {
            let progress = (k as f64 + 0.5) / count;
            let radius = inner + (orbit - inner) * progress.sqrt();
            let a = s * TAU + k as f64 * GOLDEN;
            let p = feel(n);
            members.push(bodies.len());
            bodies.push(Body {
                item: Item::Moment(n.sync_key.clone()),
                at: [
                    center[0] + a.cos() * radius,
                    center[1] + a.sin() * radius * SQUASH,
                ],
                r: (3.4 + n.psi.max(0.) * 1.08).clamp(3., 9.),
                tint: p.map_or(Tint::Hue(Token::HueBlue), Tint::Posture),
                label: clip(&view::headline(n), 40),
                detail: style::relative_day(n.timestamp),
                seed: seed(&n.sync_key),
                drift: (2.2 + n.psi.max(0.) * 0.22 + p.map_or(0., |p| p[3]) * 2.1).min(6.),
                host: Some(body),
                trust: None,
            });
        }
        groups.push(Group {
            id: id.to_string(),
            body,
            orbit,
            moments: members,
            notes: vec![],
            newest,
        });
    }
    let mut scene = Scene { bodies, groups };
    place_notes(&mut scene, notes);
    scene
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

/// Notes as small pages: beside the session they were written in, on its
/// outer edge, or on a ring of their own around the person.
fn place_notes(scene: &mut Scene, notes: &[VaultNoteSummary]) {
    let ids: Vec<String> = scene.groups.iter().map(|g| g.id.clone()).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut ranked: Vec<(&VaultNoteSummary, Option<&str>)> =
        notes.iter().map(|n| (n, note_session(n, &ids))).collect();
    ranked.sort_by_key(|(n, linked)| (linked.is_none(), std::cmp::Reverse(n.modified_at_utc)));
    ranked.truncate(NOTES_SHOWN);
    let loose = ranked.iter().filter(|(_, l)| l.is_none()).count().max(1) as f64;
    let mut k = 0.;
    for (note, linked) in ranked {
        let s = seed(&note.path);
        let (at, host) = match linked.and_then(|id| scene.groups.iter().position(|g| g.id == id)) {
            Some(g) => {
                let group = &scene.groups[g];
                let c = scene.bodies[group.body].at;
                let a = s * TAU + group.notes.len() as f64 * GOLDEN + std::f64::consts::PI;
                let r = group.orbit + 18.;
                ([c[0] + a.cos() * r, c[1] + a.sin() * r * SQUASH], Some(g))
            }
            None => {
                let a = 2. + k / loose * TAU;
                k += 1.;
                ([a.cos() * NOTE_RING, a.sin() * NOTE_RING], None)
            }
        };
        let i = scene.bodies.len();
        scene.bodies.push(Body {
            item: Item::Note(note.path.clone()),
            at,
            r: 5.,
            tint: Tint::Hue(Token::HueOrange),
            label: clip(
                if note.title.trim().is_empty() {
                    &note.path
                } else {
                    &note.title
                },
                32,
            ),
            detail: "Note".into(),
            seed: s,
            drift: 2.,
            host: host.map(|g| scene.groups[g].body),
            trust: None,
        });
        if let Some(g) = host {
            scene.groups[g].notes.push(i);
        }
    }
}

/// The strongest part of how a memory felt.
fn strongest(t: Tint) -> Option<usize> {
    let Tint::Posture(p) = t else {
        return None;
    };
    let w = weights(p);
    (0..5).max_by(|a, b| w[*a].total_cmp(&w[*b]))
}

/// How much body `i` shows under the feeling filter: memories that felt
/// mostly some other way fade, and so do sessions with none that match.
fn felt_shows(scene: &Scene, i: usize, felt: Option<usize>) -> bool {
    let Some(part) = felt else {
        return true;
    };
    let b = &scene.bodies[i];
    match &b.item {
        Item::Moment(_) => strongest(b.tint) == Some(part),
        Item::Session(_) => scene.groups.iter().find(|g| g.body == i).is_some_and(|g| {
            g.moments
                .iter()
                .any(|m| strongest(scene.bodies[*m].tint) == Some(part))
        }),
        _ => true,
    }
}

/// The feeling filter's menu.
pub(super) fn felt_menu(felt: Option<usize>) -> crate::menus::Menu {
    let mut menu = crate::menus::Menu::default()
        .item("Any feeling", |w| run(w, Action::Felt(None)))
        .checked(felt.is_none());
    for (k, name) in PARTS.iter().enumerate() {
        menu = menu
            .item(format!("Mostly {name}"), move |w| {
                run(w, Action::Felt(Some(k)))
            })
            .checked(felt == Some(k));
    }
    menu
}

/// A memory's posture as plain numbers.
fn feel(n: &LocusNodeSummary) -> Option<[f64; 5]> {
    posture(n).map(|p| p.map(|(_, v)| v))
}

#[derive(Clone, Copy, Debug)]
struct Press {
    item: Option<usize>,
    from: [f32; 2],
    last: [f32; 2],
    moved: bool,
    timeline: bool,
}

pub(super) struct Space {
    pub(super) level: Level,
    camera: Camera,
    surface: PanZoom,
    scene: Scene,
    pub(super) stale: bool,
    size: [f32; 2],
    /// The camera still frames the level: the person hasn't moved it.
    framed: bool,
    /// Seconds of drift so far.
    time: f64,
    hovered: Option<Item>,
    pub(super) cursor: Option<Item>,
    press: Option<Press>,
    access: Vec<(Item, u64)>,
    /// Sessions whose own memories were read.
    pub(super) read: HashSet<String>,
    last_session: Option<String>,
    last_memory: Option<String>,
    /// View points on the right that the floating card covers.
    inset: f32,
    /// The size and inset the camera last framed the level for.
    framed_for: [f32; 3],
    /// The timeline strip, in view points: x, y, width, height.
    strip: Option<[f32; 4]>,
}
impl Default for Space {
    fn default() -> Self {
        Self {
            level: Level::You,
            camera: Camera::default(),
            surface: PanZoom::new(SLOT),
            scene: Scene::default(),
            stale: true,
            size: [0., 0.],
            framed: true,
            time: 0.,
            hovered: None,
            cursor: None,
            press: None,
            access: vec![],
            read: HashSet::new(),
            last_session: None,
            last_memory: None,
            inset: 0.,
            framed_for: [0.; 3],
            strip: None,
        }
    }
}

impl Space {
    /// The top and height memories are centred in: below the level bar,
    /// and above the timeline when there is one.
    fn stage(&self) -> (f64, f64) {
        let top = BAR + 2. * GLASS;
        let foot = if self.scene.groups.is_empty() {
            0.
        } else {
            TIMELINE + 2. * GLASS
        };
        (f64::from(top), f64::from(self.size[1] - top - foot).max(1.))
    }
    /// The camera that frames `level` in the current view.
    fn frame(&self, level: &Level) -> Camera {
        // Centred in what the card leaves uncovered.
        let w = f64::from(self.size[0] - self.inset);
        let (top, h) = self.stage();
        let scene = &self.scene;
        let t = self.time;
        let (center, zoom) = match level {
            Level::You => ([0., 0.], (w.min(h) / 2. / 260.).clamp(0.35, 1.2)),
            Level::Sessions => {
                let (mut lo, mut hi): ([f64; 2], [f64; 2]) = ([-260., -260.], [260., 260.]);
                for g in &scene.groups {
                    let [x, y] = scene.pos(g.body, t);
                    let pad = g.orbit + 24.;
                    lo = [lo[0].min(x - pad), lo[1].min(y - pad)];
                    hi = [hi[0].max(x + pad), hi[1].max(y + pad)];
                }
                let zoom = ((w - 48.) / (hi[0] - lo[0]))
                    .min((h - 48.) / (hi[1] - lo[1]))
                    .clamp(0.04, 0.6);
                ([(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.], zoom)
            }
            Level::Session(id) => match scene.group(id) {
                Some(g) => (
                    scene.pos(g.body, t),
                    ((w * 0.4) / (g.orbit + 24.))
                        .min((h * 0.34) / (g.orbit * SQUASH + 28.))
                        .clamp(0.8, 3.1),
                ),
                None => ([0., 0.], 1.),
            },
            Level::Memory(key) => match scene.find(&Item::Moment(key.clone())) {
                Some(i) => (scene.pos(i, t), MEMORY_ZOOM),
                None => ([0., 0.], 1.),
            },
        };
        Camera {
            zoom,
            pan_x: w / 2. - center[0] * zoom,
            pan_y: top + h / 2. - center[1] * zoom,
        }
    }
    /// The bodies the keyboard moves between at this level.
    fn reachable(&self, felt: Option<usize>) -> Vec<usize> {
        let scene = &self.scene;
        let all: Vec<usize> = match &self.level {
            Level::You => scene
                .bodies
                .iter()
                .enumerate()
                .filter(|(_, b)| {
                    matches!(b.item, Item::Me | Item::Entry(_))
                        || (matches!(b.item, Item::Note(_)) && b.host.is_none())
                })
                .map(|(i, _)| i)
                .collect(),
            Level::Sessions => scene.groups.iter().map(|g| g.body).collect(),
            Level::Session(id) => scene
                .group(id)
                .map(|g| [g.moments.clone(), g.notes.clone()].concat())
                .unwrap_or_default(),
            Level::Memory(key) => scene
                .group_of(key)
                .map(|g| g.moments.clone())
                .unwrap_or_default(),
        };
        all.into_iter()
            .filter(|&i| felt_shows(scene, i, felt))
            .collect()
    }
    /// The body under view point `at`, if one shows large enough to choose.
    fn hit(&self, at: [f32; 2]) -> Option<usize> {
        let z = self.camera.zoom;
        let c = self
            .camera
            .view_to_content([f64::from(at[0]), f64::from(at[1])]);
        self.scene
            .bodies
            .iter()
            .enumerate()
            .filter(|(_, b)| b.r * z >= 2.5)
            .filter_map(|(i, b)| {
                let [x, y] = self.scene.pos(i, self.time);
                let gap = (c[0] - x).hypot(c[1] - y) * z - b.r * z;
                (gap <= 6f64.max(10. - b.r * z)).then_some((i, gap))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
    /// The session dot on the timeline under view point `at`.
    fn timeline_hit(&self, at: [f32; 2]) -> Option<usize> {
        let track = timeline(self)?;
        track
            .iter()
            .map(|&(g, x)| (g, (x - at[0]).abs()))
            .filter(|(_, d)| *d <= 8.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(g, _)| g)
    }
    fn on_timeline(&self, at: [f32; 2]) -> bool {
        self.strip.is_some_and(|[x, y, w, h]| {
            at[0] >= x && at[0] <= x + w && at[1] >= y && at[1] <= y + h
        })
    }
}

/// Each session's x on the timeline, by when it last happened.
fn timeline(sp: &Space) -> Option<Vec<(usize, f32)>> {
    let groups = &sp.scene.groups;
    let first = groups.iter().map(|g| g.newest).min()?;
    let last = groups.iter().map(|g| g.newest).max()?;
    let span = (last - first).num_seconds() as f32;
    let [x, _, w, _] = sp.strip?;
    let (left, right) = (x + TIMELINE_LEFT, x + w - 16.);
    Some(
        groups
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let u = if span > 0. {
                    (g.newest - first).num_seconds() as f32 / span
                } else {
                    0.5
                };
                (i, left + (right - left) * u)
            })
            .collect(),
    )
}

/// Registers the painter. The slot itself is laid out by [`view`].
pub(super) fn install(w: &mut World) {
    if w.resource::<CanvasRegistry>().is_none() {
        w.insert_resource(CanvasRegistry::new());
    }
    if let Some(r) = w.resource_mut::<CanvasRegistry>() {
        r.insert(SLOT, Painter);
        r.insert(TIMELINE_SLOT, Track);
    }
    w.insert_resource(MotionWatch { active: true });
    let sky = atmosphere::install(w, atmosphere::EFFECT);
    w.insert_resource(Heavens(sky));
    let face = atmosphere::install(w, atmosphere::AVATAR);
    w.insert_resource(Face(face));
}

/// The sky the rail avatar's orb reads.
struct Face(atmosphere::Shared);

/// How the person's memories felt, on average.
fn mood(nodes: &[LocusNodeSummary]) -> Option<[f64; 5]> {
    let felt: Vec<[f64; 5]> = nodes.iter().filter_map(feel).collect();
    if felt.is_empty() {
        return None;
    }
    let mut sum = [0.; 5];
    for p in &felt {
        for k in 0..5 {
            sum[k] += p[k] / felt.len() as f64;
        }
    }
    Some(sum)
}

/// The rail avatar's orb: lit in the colours of how the person's memories
/// felt on average, or the accent until those are read. `size` is the
/// avatar's width in points.
pub(super) fn avatar(w: &mut World, s: &State, size: f32) {
    let Some(ui) = w.resource::<UiTheme>() else {
        return;
    };
    let hues: [[f32; 4]; 5] = match s.nodes.as_deref().and_then(mood) {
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
        light: ui.appearance == rndr_ui::Appearance::Light,
        ..Sky::default()
    };
    if let Some(f) = w.resource::<Face>()
        && f.0.get() != next
    {
        f.0.set(next);
    }
}

/// The sky the atmosphere effect reads.
struct Heavens(atmosphere::Shared);

/// The levels above the space, and the space in a well below them.
/// `card` is the floating card's width while one is open. Returns the well,
/// which the card floats in.
pub(super) fn view(w: &mut World, s: &mut State, parent: Entity, card: f32) -> Entity {
    s.space.inset = if s.selected.is_some() { card + 24. } else { 0. };
    // The levels float as glass along the top of the space.
    let bar = w.spawn((
        Layout {
            gap: 8.,
            padding: 4.,
            ..Layout::row()
        },
        Absolute {
            top: Some(GLASS),
            left: Some(GLASS),
            right: Some(GLASS),
            ..Default::default()
        },
    ));
    w.insert(
        bar,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    style::plane(w, bar, Token::Glass);
    style::frosted_sheet(w, bar);
    let sp = &s.space;
    let can = [
        true,
        !sp.scene.groups.is_empty(),
        !sp.scene.groups.is_empty(),
        sp.scene.groups.iter().any(|g| !g.moments.is_empty()),
    ];
    let options: Vec<SelectOption> = LEVELS
        .iter()
        .zip(can)
        .enumerate()
        .map(|(i, (label, enabled))| SelectOption {
            enabled,
            ..SelectOption::new(i as u64, *label)
        })
        .collect();
    s.levels = SegmentedControl::mount(
        w,
        bar,
        UiId(next()),
        SelectionProps::new("Show"),
        &options,
        Some(OptionId(sp.level.index())),
    )
    .ok()
    .map(|h| h.root);
    let place = match &sp.level {
        Level::Session(id) => sp
            .scene
            .group(id)
            .map(|g| sp.scene.bodies[g.body].label.clone()),
        Level::Memory(key) => sp.scene.group_of(key).map(|g| {
            let b = &sp.scene.bodies[g.body];
            format!("{} · {}", b.label, b.detail)
        }),
        _ => None,
    };
    let place = match s.felt {
        Some(k) => {
            let n = sp
                .scene
                .bodies
                .iter()
                .filter(|b| matches!(b.item, Item::Moment(_)) && strongest(b.tint) == Some(k))
                .count();
            Some(match n {
                1 => format!("1 memory felt mostly like {}", PARTS[k]),
                n => format!("{n} memories felt mostly like {}", PARTS[k]),
            })
        }
        None => place,
    };
    let hint = rndr_ui::text(
        w,
        bar,
        &place.unwrap_or_else(|| "Scroll to move, pinch to zoom".into()),
        Typography::Caption,
    )
    .unwrap();
    w.get_mut::<Layout>(hint).unwrap().width = Size::Fill;
    w.get_mut::<Label>(hint).unwrap().overflow = TextOverflow::Ellipsis;
    view::quiet(w, hint);
    let id = next();
    s.actions.insert(id, Action::FeltMenu);
    let label = match s.felt {
        Some(k) => format!("Felt: {}", PARTS[k]),
        None => "Felt: any".into(),
    };
    let enabled = s
        .space
        .scene
        .bodies
        .iter()
        .any(|b| matches!(b.tint, Tint::Posture(_)));
    s.felt_button = Some(style::document_action(w, bar, id, &label, enabled).root);
    let well = style::inset_well(
        w,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
        12.,
    );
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
            name: Some("Your profile as a space".into()),
            ..Default::default()
        },
    ));
    set_parent(w, slot, sky);
    w.insert(slot, Focusable);
    w.insert(slot, KeyNavigation(keys));
    w.insert(slot, AccessOverlayActivate(assist));
    set_parent(w, bar, well);
    // The timeline floats as glass along the foot. Presses fall through it
    // to the space, which knows where its dots are.
    if !s.space.scene.groups.is_empty() {
        let strip = w.spawn((
            Layout {
                height: Size::Px(TIMELINE),
                ..Layout::column()
            },
            Absolute {
                left: Some(GLASS),
                right: Some(GLASS),
                bottom: Some(GLASS),
                ..Default::default()
            },
            IgnorePointer,
        ));
        set_parent(w, strip, well);
        style::plane(w, strip, Token::Glass);
        style::frosted_sheet(w, strip);
        let track = w.spawn((
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                ..Layout::column()
            },
            SurfaceSlot { id: TIMELINE_SLOT },
        ));
        set_parent(w, track, strip);
    }
    well
}

/// The timeline strip in the space's view points, while it is laid out.
fn strip(w: &World) -> Option<[f32; 4]> {
    let space = pan_zoom::slot_rect(w, SLOT)?;
    let r = pan_zoom::slot_rect(w, TIMELINE_SLOT)?;
    Some([r.x - space.x, r.y - space.y, r.w, r.h])
}

/// The level a segmented option asks for: Session and Memory return to the
/// last one visited, or start at the newest.
pub(super) fn level_for(s: &State, option: u64) -> Option<Level> {
    let sp = &s.space;
    let groups = &sp.scene.groups;
    Some(match option {
        0 => Level::You,
        1 => Level::Sessions,
        2 => Level::Session(
            sp.last_session
                .clone()
                .filter(|id| sp.scene.group(id).is_some())
                .or_else(|| groups.first().map(|g| g.id.clone()))?,
        ),
        3 => {
            let newest = || {
                let g = groups.iter().find(|g| !g.moments.is_empty())?;
                match &sp.scene.bodies[*g.moments.last()?].item {
                    Item::Moment(k) => Some(k.clone()),
                    _ => None,
                }
            };
            Level::Memory(
                sp.last_memory
                    .clone()
                    .filter(|k| sp.scene.find(&Item::Moment(k.clone())).is_some())
                    .or_else(newest)?,
            )
        }
        _ => return None,
    })
}

/// Move the camera to `level`, choosing what it is about: a memory opens its
/// card, a session reads the rest of its memories.
pub(super) fn go(s: &mut State, level: Level) {
    let from = s.space.level.clone();
    let sp = &mut s.space;
    sp.cursor = match (&from, &level) {
        (_, Level::Memory(k)) => Some(Item::Moment(k.clone())),
        (Level::Memory(k), Level::Session(_)) => Some(Item::Moment(k.clone())),
        (Level::Session(id), Level::Sessions) => Some(Item::Session(id.clone())),
        (Level::Memory(k), Level::Sessions) => {
            sp.scene.group_of(k).map(|g| Item::Session(g.id.clone()))
        }
        (_, Level::You) => Some(Item::Me),
        _ => None,
    };
    let session = match &level {
        Level::Session(id) => Some(id.clone()),
        Level::Memory(k) => sp.scene.group_of(k).map(|g| g.id.clone()),
        _ => None,
    };
    if let Level::Memory(k) = &level {
        sp.last_memory = Some(k.clone());
        s.selected = Some(Selected::Memory(k.clone()));
    } else if matches!(s.selected, Some(Selected::Memory(_))) {
        s.selected = None;
    }
    if let Some(id) = session {
        sp.last_session = Some(id.clone());
        let asked = s.session_read.as_ref().is_some_and(|(_, at)| *at == id);
        if !sp.read.contains(&id) && !asked && s.binding.is_some() {
            let serial = next();
            s.queue.push(Command {
                serial,
                kind: Kind::Session(id.clone()),
            });
            s.session_read = Some((serial, id));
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
fn up(s: &mut State) -> bool {
    let to = match &s.space.level {
        Level::Memory(k) => match s.space.scene.group_of(k) {
            Some(g) => Level::Session(g.id.clone()),
            None => Level::Sessions,
        },
        Level::Session(_) => Level::Sessions,
        Level::Sessions => Level::You,
        Level::You => {
            if s.selected.take().is_some() {
                s.redraw = true;
                return true;
            }
            return false;
        }
    };
    go(s, to);
    true
}

/// Choose body `i`: a person or fact opens its card, a session or memory
/// takes the camera there, and the person's orb returns to You.
fn choose(s: &mut State, i: usize) {
    let Some(item) = s.space.scene.bodies.get(i).map(|b| b.item.clone()) else {
        return;
    };
    s.space.cursor = Some(item.clone());
    match item {
        Item::Me => go(s, Level::You),
        Item::Entry(id) => {
            if s.space.level != Level::You {
                go(s, Level::You);
            }
            let sel = Selected::Entry(id);
            s.selected = (s.selected.as_ref() != Some(&sel)).then_some(sel);
            s.space.cursor = Some(s.space.scene.bodies[i].item.clone());
            s.redraw = true;
        }
        Item::Session(id) => go(s, Level::Session(id)),
        Item::Moment(k) => go(s, Level::Memory(k)),
        Item::Note(path) => {
            let sel = Selected::Note(path);
            s.selected = (s.selected.as_ref() != Some(&sel)).then_some(sel);
            s.redraw = true;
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

pub(super) fn take_wheel(w: &mut World, s: &mut State) {
    s.space.surface.take_wheel(w);
}

/// Each frame while the space shows: lay out what changed, take the input,
/// keep the camera on its level, and publish the space to assistive
/// technology.
pub(super) fn update(w: &mut World, s: &mut State) {
    let felt = s.felt;
    if s.space.stale {
        s.space.stale = false;
        s.space.scene = build(
            &s.entries,
            s.nodes.as_deref().unwrap_or(&[]),
            s.notes.as_deref().unwrap_or(&[]),
        );
        // A session or memory that's gone takes the camera out a level.
        let sp = &s.space;
        let gone = match &sp.level {
            Level::Session(id) => sp.scene.group(id).is_none(),
            Level::Memory(k) => sp.scene.find(&Item::Moment(k.clone())).is_none(),
            _ => false,
        };
        if gone {
            s.space.level = Level::Sessions;
            if matches!(s.selected, Some(Selected::Memory(_))) {
                s.selected = None;
            }
            s.space.framed = true;
            s.redraw = true;
        }
        if s.space.framed && !s.space.surface.gliding() && s.space.size[0] > 0. {
            s.space.camera = s.space.frame(&s.space.level);
        }
        s.redraw = true;
    }
    let reduced = rndr_core::motion::reduced_motion(w);
    let delta = w
        .resource::<rndr_core::Time>()
        .map_or(1. / 60., |t| t.delta.as_secs_f64());
    let sp = &mut s.space;
    let Some(frame) = sp.surface.update(w, sp.camera) else {
        return;
    };
    sp.camera = frame.camera;
    if frame.moved {
        sp.framed = false;
    }
    sp.size = [frame.rect.w, frame.rect.h];
    sp.strip = if sp.scene.groups.is_empty() {
        None
    } else {
        strip(w)
    };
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
    // Memories hold still while one is read, and under reduced motion.
    // Nor while the window is in the background.
    let away = w
        .resource::<rndr_core::WindowPhase>()
        .is_some_and(|p| p.armed && (!p.focused || !p.visible));
    let drifting = !reduced && !away && !matches!(sp.level, Level::Memory(_));
    if drifting {
        sp.time += delta.clamp(0., 0.1);
    }

    let input = w.resource::<Input>().cloned().unwrap_or_default();
    let p = &input.pointer;
    let at = frame.pointer;
    if let Some(at) = at.filter(|_| p.pressed && p.button == PointerButton::Left) {
        let timeline = sp.on_timeline(at);
        sp.press = Some(Press {
            item: if timeline { None } else { sp.hit(at) },
            from: at,
            last: at,
            moved: false,
            timeline,
        });
        sp.surface.set_captured(true);
    }
    if let (Some(at), true, Some(press)) = (at, p.down, sp.press.as_mut()) {
        if !press.moved && (at[0] - press.from[0]).hypot(at[1] - press.from[1]) >= DRAG_SLOP {
            press.moved = true;
        }
        if press.moved && !press.timeline {
            sp.camera.pan_x += f64::from(at[0] - press.last[0]);
            sp.camera.pan_y += f64::from(at[1] - press.last[1]);
            sp.framed = false;
        }
        press.last = at;
    }
    let mut chosen = None;
    let mut dated = None;
    if p.released || !p.down {
        if let Some(press) = sp.press.take().filter(|p| !p.moved) {
            if press.timeline {
                dated = sp.timeline_hit(press.from);
            } else {
                chosen = press.item;
            }
        }
        sp.surface.set_captured(false);
    }
    let over = at.and_then(|at| {
        if sp.on_timeline(at) {
            sp.timeline_hit(at).map(|g| sp.scene.groups[g].body)
        } else {
            sp.hit(at)
        }
    });
    sp.hovered = over.map(|i| sp.scene.bodies[i].item.clone());
    let cursor = match (&sp.press, over) {
        (Some(p), _) if p.moved && !p.timeline => Some(CursorStyle::Grabbing),
        (_, Some(_)) => Some(CursorStyle::Hand),
        _ => at.map(|_| CursorStyle::Arrow),
    };
    let held = sp.press.is_some();
    sp.surface.keep_awake(w, drifting || held);
    sky(w, sp, drifting, felt);
    if let Some(cursor) = cursor {
        w.insert_resource(cursor);
    }
    if let Some(i) = chosen {
        choose(s, i);
    } else if let Some(g) = dated {
        let id = s.space.scene.groups[g].id.clone();
        go(s, Level::Session(id));
    }
    publish(w, s);
}

/// The reachable bodies as list items on the slot, the keyboard's one
/// focused.
fn publish(w: &mut World, s: &mut State) {
    let Some(owner) = pan_zoom::slot_entity(w, SLOT) else {
        return;
    };
    let Some(rect) = w.get::<Rect>(owner).copied() else {
        return;
    };
    let reach = s.space.reachable(s.felt);
    let fresh: Vec<Item> = reach
        .iter()
        .map(|&i| s.space.scene.bodies[i].item.clone())
        .filter(|item| s.space.access.iter().all(|(k, _)| k != item))
        .collect();
    for item in fresh {
        let id = allocate_access_overlay_id(w);
        s.space.access.push((item, id));
    }
    let sp = &s.space;
    let name = s.name();
    let nodes = reach
        .iter()
        .filter_map(|&i| {
            let b = &sp.scene.bodies[i];
            let id = sp.access.iter().find(|(k, _)| *k == b.item)?.1;
            let at = sp.camera.content_to_view(sp.scene.pos(i, sp.time));
            let r = (b.r * sp.camera.zoom).max(4.);
            let focused = sp.cursor.as_ref() == Some(&b.item);
            let label = match &b.item {
                Item::Me => name.clone().unwrap_or_else(|| "You".into()),
                _ => b.label.clone(),
            };
            Some(AccessNode {
                id,
                role: AccessRole::ListItem,
                name: if b.detail.is_empty() {
                    label
                } else {
                    format!("{label}, {}", b.detail)
                },
                value: String::new(),
                bounds: Rect {
                    x: rect.x + (at[0] - r) as f32,
                    y: rect.y + (at[1] - r) as f32,
                    w: (r * 2.) as f32,
                    h: (r * 2.) as f32,
                },
                children: vec![],
                focusable: true,
                focused,
                selected: focused,
                enabled: true,
                expanded: None,
                level: None,
            })
        })
        .collect();
    w.insert(owner, AccessOverlay { nodes });
}

/// An assistive Click on a published body.
fn assist(w: &mut World, _owner: Entity, id: u64) -> AccessCommandResult {
    with(w, |_, s| {
        let item = s.space.access.iter().find(|(_, v)| *v == id)?.0.clone();
        let i = s.space.scene.find(&item)?;
        choose(s, i);
        Some(())
    })
    .flatten()
    .map_or(AccessCommandResult::Rejected, |_| {
        AccessCommandResult::Applied
    })
}

/// Keys while the space has focus: arrows move between what's at this
/// level, Home and End to the first and last, Enter or Space choose, and
/// Escape goes out a level.
fn keys(w: &mut World, _owner: Entity, e: &KeyEvent) -> bool {
    if e.released {
        return false;
    }
    with(w, |_, s| key(s, e)).unwrap_or(false)
}

pub(super) fn key(s: &mut State, e: &KeyEvent) -> bool {
    let reach = s.space.reachable(s.felt);
    let sp = &s.space;
    let current = sp
        .cursor
        .as_ref()
        .and_then(|c| sp.scene.find(c))
        .filter(|i| reach.contains(i));
    let direction = match &e.logical {
        LogicalKey::Named(NamedKey::ArrowLeft) => Some([-1., 0.]),
        LogicalKey::Named(NamedKey::ArrowRight) => Some([1., 0.]),
        LogicalKey::Named(NamedKey::ArrowUp) => Some([0., -1.]),
        LogicalKey::Named(NamedKey::ArrowDown) => Some([0., 1.]),
        _ => None,
    };
    let to = match (&e.logical, direction) {
        (_, Some(d)) => match current {
            Some(from) => toward(sp, &reach, from, d).or(Some(from)),
            None => nearest(sp, &reach),
        },
        (LogicalKey::Named(NamedKey::Home), _) => reach.first().copied(),
        (LogicalKey::Named(NamedKey::End), _) => reach.last().copied(),
        (LogicalKey::Named(NamedKey::Enter | NamedKey::Space), _) => {
            let Some(i) = current else {
                return false;
            };
            if !e.repeat {
                choose(s, i);
            }
            return true;
        }
        (LogicalKey::Named(NamedKey::Escape), _) => return up(s),
        _ => return false,
    };
    if let Some(i) = to {
        let item = s.space.scene.bodies[i].item.clone();
        // Moving between memories at Memory level reads the next one.
        if let (Level::Memory(_), Item::Moment(k)) = (&s.space.level, &item) {
            go(s, Level::Memory(k.clone()));
        }
        s.space.cursor = Some(item);
    }
    true
}

/// Where the keyboard starts: what's nearest the middle of the view.
fn nearest(sp: &Space, reach: &[usize]) -> Option<usize> {
    let (top, h) = sp.stage();
    let middle = sp
        .camera
        .view_to_content([f64::from(sp.size[0]) / 2., top + h / 2.]);
    reach
        .iter()
        .map(|&i| {
            let [x, y] = sp.scene.pos(i, sp.time);
            (i, (x - middle[0]).hypot(y - middle[1]))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// The nearest body from `from` within about 60° of `d`, straight ahead
/// before off to the side.
fn toward(sp: &Space, reach: &[usize], from: usize, d: [f64; 2]) -> Option<usize> {
    let [fx, fy] = sp.scene.pos(from, sp.time);
    reach
        .iter()
        .filter(|&&i| i != from)
        .filter_map(|&i| {
            let [x, y] = sp.scene.pos(i, sp.time);
            let (dx, dy) = (x - fx, y - fy);
            let ahead = dx * d[0] + dy * d[1];
            let distance = dx.hypot(dy);
            (ahead > 0. && ahead >= distance * 0.5).then(|| (i, distance * (2. - ahead / distance)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

#[cfg(test)]
pub(super) fn settle(s: &mut State) {
    let sp = &mut s.space;
    sp.surface = PanZoom::new(SLOT);
    sp.camera = sp.frame(&sp.level);
}

#[cfg(test)]
pub(super) fn camera(s: &State) -> Camera {
    s.space.camera
}

#[cfg(test)]
pub(super) fn place(s: &State, item: &Item) -> Option<([f64; 2], f64)> {
    let i = s.space.scene.find(item)?;
    Some((
        s.space.scene.pos(i, s.space.time),
        s.space.scene.bodies[i].r,
    ))
}

/// Hand the atmosphere this frame's clouds, in view points: the person,
/// what Medousa knows, each session and memory, and the memory being read
/// as its orb. The largest clouds win when there are too many.
fn sky(w: &mut World, sp: &Space, drifting: bool, felt: Option<usize>) {
    let Some(ui) = w.resource::<UiTheme>() else {
        return;
    };
    let cam = sp.camera;
    let z = cam.zoom;
    let scene = &sp.scene;
    let reading = match &sp.level {
        Level::Memory(k) => scene.find(&Item::Moment(k.clone())),
        _ => None,
    };
    let rgb = |c: Color| [c.r, c.g, c.b];
    let [width, height] = sp.size.map(f64::from);
    let mut blobs: Vec<Blob> = scene
        .bodies
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let (reach, weight) = match &b.item {
                Item::Me => (b.r * 2.6, 1.),
                Item::Entry(_) => (b.r * 2.2, 0.5),
                Item::Session(_) => {
                    let orbit = scene
                        .groups
                        .iter()
                        .find(|g| g.body == i)
                        .map_or(b.r * 3., |g| g.orbit);
                    (orbit * 0.75, 0.8)
                }
                Item::Moment(_) => (b.r * 3., 0.6),
                Item::Note(_) => (b.r * 2.4, 0.35),
            };
            let r = reach * z;
            let [x, y] = cam.content_to_view(scene.pos(i, sp.time));
            let seen = x > -r * 3. && y > -r * 3. && x < width + r * 3. && y < height + r * 3.;
            if !seen || r < 1.5 {
                return None;
            }
            let quiet = match reading {
                Some(at) if at != i => 0.35,
                _ => 1.,
            } * if felt_shows(scene, i, felt) { 1. } else { 0.15 };
            Some(Blob {
                at: [x as f32, y as f32],
                r: r as f32,
                weight: (weight * quiet) as f32,
                color: rgb(color(ui, b.tint)),
            })
        })
        .collect();
    blobs.sort_by(|a, b| b.r.total_cmp(&a.r));
    blobs.truncate(atmosphere::MAX);
    let orb = reading.and_then(|i| {
        let Tint::Posture(p) = scene.bodies[i].tint else {
            return None;
        };
        let weights = weights(p);
        let [x, y] = cam.content_to_view(scene.pos(i, sp.time));
        Some(Orb {
            at: [x as f32, y as f32],
            r: (scene.bodies[i].r * z) as f32,
            hues: std::array::from_fn(|k| {
                let c = ui.color(HUES[k]);
                [c.r, c.g, c.b, weights[k] as f32]
            }),
        })
    });
    let next = Sky {
        blobs,
        pan: [cam.pan_x as f32, cam.pan_y as f32],
        time: sp.time as f32,
        light: ui.appearance == rndr_ui::Appearance::Light,
        stars: true,
        orb,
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

#[cfg(test)]
pub(super) fn face_now(w: &World) -> Sky {
    w.resource::<Face>().map(|f| f.0.get()).unwrap_or_default()
}

/// Where session `g`'s dot sits on the timeline, in view points.
#[cfg(test)]
pub(super) fn dot(s: &State, id: &str) -> Option<[f32; 2]> {
    let sp = &s.space;
    let g = sp.scene.groups.iter().position(|g| g.id == id)?;
    let [_, y, _, h] = sp.strip?;
    let x = timeline(sp)?.into_iter().find(|t| t.0 == g)?.1;
    Some([x, y + h / 2.])
}

#[cfg(test)]
pub(super) fn sky_now(w: &World) -> Sky {
    w.resource::<Heavens>()
        .map(|h| h.0.get())
        .unwrap_or_default()
}

const HUES: [Token; 5] = [
    Token::HueBlue,
    Token::HueRed,
    Token::HueYellow,
    Token::HueGreen,
    Token::HuePurple,
];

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

/// A posture's colour: its two strongest parts, mixed by how strong each is.
fn color(ui: &UiTheme, t: Tint) -> Color {
    match t {
        Tint::Accent => ui.color(Token::Accent),
        Tint::Hue(k) => ui.color(k),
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

fn circle(at: [f64; 2], r: f64) -> Path {
    Path::ellipse([at[0] as f32, at[1] as f32], [r as f32, r as f32])
}

struct Painter;

impl CanvasPainter for Painter {
    fn paint(&self, world: &World, canvas: &mut Canvas) {
        let Some(s) = world.resource::<Slot>().and_then(|s| s.0.as_ref()) else {
            return;
        };
        let Some(rect) = pan_zoom::slot_rect(world, SLOT) else {
            return;
        };
        let Some(ui) = world.resource::<UiTheme>() else {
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
        let line = |px: f64| Stroke::solid((px / z) as f32);
        let faint = alpha(ui.color(Token::Text), 0.10);
        let text = ui.color(Token::Text);
        let quiet = ui.color(Token::Secondary);
        let keyboard =
            pan_zoom::slot_entity(world, SLOT).is_some_and(|e| focus_ring_visible(world, e));
        let selected = match &s.selected {
            Some(Selected::Entry(id)) => Some(Item::Entry(id.clone())),
            Some(Selected::Memory(k)) => Some(Item::Moment(k.clone())),
            Some(Selected::Note(p)) => Some(Item::Note(p.clone())),
            None => None,
        };
        let lit = |item: &Item| {
            sp.hovered.as_ref() == Some(item)
                || selected.as_ref() == Some(item)
                || (keyboard && sp.cursor.as_ref() == Some(item))
        };

        // The rings around the person, and a thread to each person as
        // strong as Medousa's trust in them.
        for r in [FACTS, PREFERENCES] {
            canvas.stroke(circle([0., 0.], r), faint, line(1.));
        }
        for (i, b) in scene.bodies.iter().enumerate() {
            if let Some(trust) = b.trust {
                let at = scene.pos(i, t);
                let mut path = Path::builder();
                path.move_to([0., 0.]).line_to([at[0] as f32, at[1] as f32]);
                canvas.stroke(
                    path.build(),
                    alpha(color(ui, b.tint), 0.15 + 0.45 * trust as f32),
                    line(1.),
                );
            }
        }
        // Each session's orbit, and threads out to its memories, once the
        // orbit shows large enough to read.
        for g in &scene.groups {
            let c = scene.pos(g.body, t);
            if !seen(c, g.orbit) || g.orbit * z < 24. {
                continue;
            }
            let tint = color(ui, scene.bodies[g.body].tint);
            canvas.stroke(
                Path::ellipse(
                    [c[0] as f32, c[1] as f32],
                    [g.orbit as f32, (g.orbit * SQUASH) as f32],
                ),
                alpha(tint, 0.22),
                line(1.).dashed(vec![(3. / z) as f32, (5. / z) as f32]),
            );
            if g.orbit * z >= 90. {
                for &m in &g.moments {
                    let at = scene.pos(m, t);
                    let mut path = Path::builder();
                    path.move_to([c[0] as f32, c[1] as f32])
                        .line_to([at[0] as f32, at[1] as f32]);
                    canvas.stroke(path.build(), alpha(tint, 0.12), line(1.));
                }
            }
        }

        // The memory being read opens into its posture: a petal for each
        // part, as long as it was strong.
        let reading = match &sp.level {
            Level::Memory(k) => scene.find(&Item::Moment(k.clone())),
            _ => None,
        };
        let petals = reading.and_then(|i| match scene.bodies[i].tint {
            Tint::Posture(p) => Some((i, weights(p))),
            _ => None,
        });

        // While a memory is read, the rest of the space steps back.
        let dim = |i: usize| {
            let filtered = if felt_shows(scene, i, s.felt) {
                1.
            } else {
                0.2
            };
            filtered
                * match reading {
                    Some(r) if r != i => 0.35,
                    _ => 1.,
                }
        };
        if let Some((i, w)) = petals {
            let at = scene.pos(i, t);
            let r = scene.bodies[i].r;
            for (k, v) in w.iter().enumerate() {
                let a = -std::f64::consts::FRAC_PI_2 + k as f64 * TAU / 5.;
                let (dx, dy) = (a.cos(), a.sin());
                let (px, py) = (-dy, dx);
                let length = r * (1.3 + 3.2 * v);
                let tip = [at[0] + dx * length, at[1] + dy * length];
                let bend = |side: f64| {
                    [
                        (at[0] + dx * length * 0.55 + px * length * 0.3 * side) as f32,
                        (at[1] + dy * length * 0.55 + py * length * 0.3 * side) as f32,
                    ]
                };
                // Each petal grows from the orb's edge.
                let base = [(at[0] + dx * r) as f32, (at[1] + dy * r) as f32];
                let mut path = Path::builder();
                path.move_to(base)
                    .quad_to(bend(1.), [tip[0] as f32, tip[1] as f32])
                    .quad_to(bend(-1.), base)
                    .close();
                let hue = ui.color(HUES[k]);
                canvas.fill_stroke(
                    path.build(),
                    alpha(hue, 0.35),
                    FillRule::NonZero,
                    alpha(hue, 0.8),
                    line(1.),
                );
                let name = ["Stability", "Friction", "Logic", "Autonomy", "ψ"][k];
                // Beyond the tip: left of it on the left, centred above
                // or below it in the middle.
                let wide = across(name, 10.) / z;
                let off = 6. / z;
                let x = if dx < -0.3 {
                    tip[0] - off - wide
                } else if dx > 0.3 {
                    tip[0] + off
                } else {
                    tip[0] - wide / 2.
                };
                let y = tip[1] + dy * (off + 6. / z);
                label(
                    canvas,
                    world,
                    ui,
                    name,
                    [x, y],
                    10.,
                    z,
                    alpha(hue, 0.95),
                    500,
                );
            }
        }

        // The bodies, then rings for what's hovered, chosen, or the
        // keyboard's.
        let focus = ui.color(Token::Focus);
        for (i, b) in scene.bodies.iter().enumerate() {
            let at = scene.pos(i, t);
            if !seen(at, b.r) {
                continue;
            }
            let tint = color(ui, b.tint);
            // The atmosphere draws the memory being read as its orb.
            let orb = reading == Some(i);
            let fill = if b.item == Item::Me {
                tint
            } else {
                mix(tint, ui.color(Token::Raised), 0.15)
            };
            let shape = match b.item {
                // A note is a small page.
                Item::Note(_) => Path::round_rect(
                    Rect {
                        x: (at[0] - b.r) as f32,
                        y: (at[1] - b.r) as f32,
                        w: (b.r * 2.) as f32,
                        h: (b.r * 2.) as f32,
                    },
                    (b.r * 0.35) as f32,
                ),
                _ => circle(at, b.r),
            };
            if !orb {
                canvas.fill_stroke(
                    shape,
                    alpha(fill, dim(i)),
                    FillRule::NonZero,
                    alpha(tint, 0.9 * dim(i)),
                    line(1.),
                );
            }
            if sp.hovered.as_ref() == Some(&b.item) || selected.as_ref() == Some(&b.item) {
                canvas.stroke(circle(at, b.r + 4. / z), alpha(tint, 0.9), line(2.));
            }
            if keyboard && sp.cursor.as_ref() == Some(&b.item) {
                canvas.stroke(circle(at, b.r + 7. / z), focus, line(2.));
            }
        }

        // Labels, when there's room to read them.
        let name = s.name().unwrap_or_else(|| "You".into());
        // A session's memories are named while it is in front, if there
        // are few enough to read.
        let hub = match &sp.level {
            Level::Session(id) => scene
                .group(id)
                .filter(|g| g.moments.len() <= 12)
                .map(|g| g.body),
            _ => None,
        };
        for (i, b) in scene.bodies.iter().enumerate() {
            let at = scene.pos(i, t);
            if !seen(at, b.r + 200. / z) {
                continue;
            }
            let on = lit(&b.item);
            let shown = on
                || match &b.item {
                    Item::Me => true,
                    Item::Entry(_) => z >= if b.r < 6. { 1.6 } else { 0.7 },
                    Item::Session(_) => b.r * z >= 7. && !matches!(sp.level, Level::Memory(_)),
                    Item::Moment(_) | Item::Note(_) => z >= 4. || (hub.is_some() && b.host == hub),
                };
            if !shown {
                continue;
            }
            let (words, px, weight) = match &b.item {
                Item::Me => (name.as_str(), 14., 600),
                Item::Moment(_) if reading == Some(i) => (b.label.as_str(), 13., 600),
                Item::Session(_) => (b.label.as_str(), 12., 500),
                _ => (b.label.as_str(), if b.r < 6. { 11. } else { 12. }, 500),
            };
            let color = alpha(
                if on || b.item == Item::Me {
                    text
                } else {
                    quiet
                },
                dim(i),
            );
            // The memory being read is named under its posture.
            let place = if reading == Some(i) {
                [
                    at[0] - across(words, px) / z / 2.,
                    at[1] + b.r * 4.6 + 14. / z,
                ]
            } else {
                [at[0] + b.r + 6. / z, at[1]]
            };
            label(canvas, world, ui, words, place, px, z, color, weight);
        }
    }
}

/// Paints the timeline on its glass strip, in the space's view points.
struct Track;

impl CanvasPainter for Track {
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
        let (Some(track), Some([x0, y0, w, h])) = (timeline(sp), strip(world)) else {
            return;
        };
        canvas.set_camera(Affine::translate(rect.x, rect.y));
        let faint = alpha(ui.color(Token::Text), 0.12);
        let text = ui.color(Token::Text);
        let quiet = ui.color(Token::Secondary);
        let y = f64::from(y0 + h / 2.);
        label(
            canvas,
            world,
            ui,
            "Timeline",
            [f64::from(x0) + 12., y],
            11.,
            1.,
            quiet,
            600,
        );
        let mut path = Path::builder();
        path.move_to([x0 + TIMELINE_LEFT, y as f32])
            .line_to([x0 + w - 16., y as f32]);
        canvas.stroke(path.build(), faint, Stroke::solid(1.));
        let current = match &sp.level {
            Level::Session(id) => scene.group(id).map(|g| g.body),
            Level::Memory(k) => scene.group_of(k).map(|g| g.body),
            _ => None,
        };
        for (g, x) in track {
            let body = scene.groups[g].body;
            let b = &scene.bodies[body];
            let on = current == Some(body) || sp.hovered.as_ref() == Some(&b.item);
            let r = if on { 5. } else { 3.5 };
            let shows = if felt_shows(scene, body, s.felt) {
                1.
            } else {
                0.25
            };
            canvas.fill(
                circle([f64::from(x), y], r),
                alpha(color(ui, b.tint), shows),
                FillRule::NonZero,
            );
            if on {
                canvas.stroke(
                    circle([f64::from(x), y], r + 3.),
                    alpha(text, 0.6),
                    Stroke::solid(1.5),
                );
            }
        }
    }
}

/// About how wide `words` set at `px` reads, in view points.
fn across(words: &str, px: f32) -> f64 {
    words.chars().count() as f64 * f64::from(px) * 0.56
}

#[allow(clippy::too_many_arguments)]
fn label(
    canvas: &mut Canvas,
    world: &World,
    ui: &UiTheme,
    words: &str,
    at: [f64; 2],
    px: f32,
    z: f64,
    color: Color,
    weight: u16,
) {
    let mut style = ui.typography(Typography::Caption);
    style.size = px / z as f32;
    style.weight = weight;
    let size = style.size;
    canvas.text(
        world,
        TextSource {
            text: words.to_string(),
            style,
            spans: vec![],
            max_width: f32::INFINITY,
            origin: [at[0] as f32, at[1] as f32 - size * 0.62],
            color,
        },
    );
}
