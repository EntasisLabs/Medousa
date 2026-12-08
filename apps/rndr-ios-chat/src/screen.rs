//! RNDR scene in logical points. Layout and hits share the same rectangles.
use crate::transcript::RowIndex;
use medousa_fixture_chat::{
    chat::{ChatView, State},
    client::ChatError,
};
use medousa_types::TranscriptEntry;
use rndr::*;
use std::{collections::HashMap, ops::Range, sync::Arc};
const PAPER: Color = Color::rgb(0.95, 0.96, 0.94);
const INK: Color = Color::rgb(0.08, 0.17, 0.16);
const MUTED: Color = Color::rgb(0.27, 0.38, 0.35);
const GREEN: Color = Color::rgb(0.09, 0.35, 0.29);
const WHITE: Color = Color::rgb(1., 1., 1.);
const TINT: Color = Color::rgb(0.83, 0.91, 0.86);
const ALERT: Color = Color::rgb(0.43, 0.23, 0.09);
#[derive(Clone)]
pub enum Action {
    Pair,
    Reconnect,
    Refresh,
    More,
    Open(String),
    Back,
    Older,
    Review,
    Clear,
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
fn style(size: f32, bold: bool) -> TextStyle {
    TextStyle {
        family: "Inter".into(),
        size,
        weight: if bold { 700 } else { 400 },
        ..Default::default()
    }
}
fn label(s: &str, color: Color) -> Label {
    Label::new(s).with_color(color).overflow(TextOverflow::Wrap)
}

// Keep the three nearest settled rows on each edge eligible. Cache-only:
// offscreen rows have no entities, text layout pass, hit targets, or paint.
const WARM_ROWS_PER_EDGE: usize = 3;
const MAX_WARM_BYTES: usize = 16 * 1024;

#[derive(Default)]
pub(crate) struct NearbyText {
    history: Arc<Vec<TranscriptEntry>>,
    visible: Range<usize>,
    width: f32,
    epoch: u64,
    prepared: Vec<usize>,
}
impl NearbyText {
    fn indices(visible: Range<usize>, len: usize) -> impl Iterator<Item = usize> {
        let before = visible.start.min(len);
        let after = visible.end.min(len);
        let empty = visible.is_empty();
        (1..=WARM_ROWS_PER_EDGE).flat_map(move |distance| {
            [before.checked_sub(distance), Some(after + distance - 1)]
                .into_iter()
                .flatten()
                .filter(move |&i| !empty && i < len)
        })
    }

    fn set_window(
        w: &mut World,
        history: &Arc<Vec<TranscriptEntry>>,
        visible: Range<usize>,
        width: f32,
    ) {
        if w.resource::<Self>().is_none() {
            w.insert_resource(Self::default());
        }
        let cache = w.resource_mut::<Self>().unwrap();
        if !Arc::ptr_eq(&cache.history, history) || cache.width != width {
            cache.prepared.clear();
            cache.history = Arc::clone(history);
            cache.width = width;
        }
        if cache.visible != visible {
            cache
                .prepared
                .retain(|i| Self::indices(visible.clone(), history.len()).any(|j| j == *i));
            cache.visible = visible;
        }
    }

    fn candidates(&self) -> impl Iterator<Item = (usize, &str)> {
        Self::indices(self.visible.clone(), self.history.len()).filter_map(|i| {
            let text = self.history[i].turn.content.as_str();
            (text.len() <= MAX_WARM_BYTES).then_some((i, text))
        })
    }

    fn wrap_width(&self, engine: &dyn TextEngine, font: &TextStyle) -> f32 {
        if self.width > 0. {
            LabelBox::CONTENT.text_width(self.width, engine.unit_advance(font))
        } else {
            f32::INFINITY
        }
    }

    /// Run after RNDR rotates its two-frame cache and before it lays out text.
    /// Parley's touch_cached is hit-only. This also keeps a just-departed
    /// row hot for a reversal without keeping any of its scene entities.
    pub(crate) fn keep_hot(w: &mut World) {
        let Some(cache) = w.resource::<Self>() else {
            return;
        };
        let mut rows = cache.candidates().peekable();
        if rows.peek().is_none() {
            return;
        }
        let engine = text_engine(w);
        let font = style(17., false);
        let width = cache.wrap_width(engine.as_ref(), &font);
        for (_, text) in rows {
            engine.touch_cached(text, &font, &[], width);
        }
    }

    /// One candidate per quiet host callback, not on a scroll update. A
    /// jump or an oversized body can still take the normal visible path.
    pub(crate) fn prewarm_one(w: &mut World) -> bool {
        if w.resource::<Self>()
            .is_none_or(|cache| cache.candidates().next().is_none())
        {
            return false;
        }
        let engine = text_engine(w);
        let cache = w.resource_mut::<Self>().unwrap();
        let epoch = engine.cache_epoch();
        if cache.epoch != epoch {
            cache.prepared.clear();
            cache.epoch = epoch;
        }
        let font = style(17., false);
        let width = cache.wrap_width(engine.as_ref(), &font);
        let Some((index, text)) = cache
            .candidates()
            .find(|(i, _)| !cache.prepared.contains(i))
        else {
            return false;
        };
        drop(engine.layout(text, &font, &[], width));
        cache.prepared.push(index);
        true
    }
}

#[derive(Default)]
struct Transcript {
    history: Arc<Vec<TranscriptEntry>>,
    index: RowIndex,
    // Full width and display scale affect text geometry, not the viewport's height.
    measure_at: Option<(f32, f64)>,
    turn: Option<String>,
    user_in_history: bool,
    user: Option<(String, f32)>,
    reply: Option<(String, f32)>,
    earlier: bool,
    rows: HashMap<usize, [Entity; 3]>,
    earlier_button: Option<([Entity; 2], Rect)>,
}
impl Transcript {
    fn sync(&mut self, w: &mut World, m: &ChatView, width: f32, scale: f64) {
        let reflow = self.measure_at != Some((width, scale));
        let history_changed = !Arc::ptr_eq(&self.history, &m.history);
        let engine = text_engine(w);
        let font = style(17., false);
        let measure = |s: &str| engine.measure(s, &font, &[], width).height.ceil() + 46.;
        if history_changed || reflow {
            // Recovery often appends a settled row. Preserve measurements and
            // mounted labels for the unchanged prefix; invalidate shifted rows
            // on prepend and all rows on width/scale reflow.
            let prefix = if reflow {
                0
            } else {
                self.history
                    .iter()
                    .zip(m.history.iter())
                    .take_while(|(a, b)| {
                        a.entry_id == b.entry_id
                            && a.turn.role == b.turn.role
                            && a.turn.content == b.turn.content
                    })
                    .count()
            };
            self.rows.retain(|&index, row| {
                if index < prefix {
                    true
                } else {
                    despawn(w, *row);
                    false
                }
            });
            self.history = Arc::clone(&m.history);
            self.index.truncate(prefix);
            for entry in self.history.iter().skip(prefix) {
                self.index.push(measure(&entry.turn.content));
            }
            self.measure_at = Some((width, scale));
        }
        let pending = m.pending().and_then(|p| Some((p.turn.as_deref()?, p)));
        let turn = pending.map(|(turn, _)| turn);
        if history_changed || self.turn.as_deref() != turn {
            self.user_in_history = turn.is_some_and(|id| {
                self.history.iter().any(|e| {
                    e.turn.role == "user"
                        && e.caused_by
                            .as_ref()
                            .is_some_and(|c| c.execution_id.as_str() == id)
                })
            });
            self.turn = turn.map(str::to_owned);
        }
        let user = pending
            .filter(|_| !self.user_in_history)
            .map(|(_, p)| p.intent.text.as_str());
        let preview = pending.map(|(_, p)| p.preview());
        let reply = preview.as_deref().map(|s| {
            if s.is_empty() {
                "Waiting for reply..."
            } else {
                s
            }
        });
        let mut i = self.history.len();
        self.index.truncate(i);
        for (row, text) in [(&mut self.user, user), (&mut self.reply, reply)] {
            if reflow || row.as_ref().map(|(s, _)| s.as_str()) != text {
                // If the pending user row comes or goes, the reply's index
                // also shifts. Clear the remaining tail, not settled rows.
                self.rows.retain(|&index, entities| {
                    if index < i {
                        true
                    } else {
                        despawn(w, *entities);
                        false
                    }
                });
                *row = text.map(|s| (s.to_owned(), measure(s)));
            }
            if let Some((_, h)) = row {
                self.index.push(*h);
                i += 1;
            }
        }
        self.earlier = m.older();
    }
}

fn despawn<const N: usize>(w: &mut World, entities: [Entity; N]) {
    for entity in entities {
        w.despawn_entity(entity);
    }
}

#[derive(Default)]
pub struct Scene {
    entities: Vec<Entity>,
    hits: Vec<(Rect, Action)>,
    transcript: Transcript,
    pub scroll: f32,
    pub max_scroll: f32,
    pub body: Rect,
    #[cfg(test)]
    opaque_transcript: bool,
}
impl Scene {
    fn clear(&mut self, w: &mut World) {
        for e in self.entities.drain(..) {
            w.despawn_entity(e)
        }
        self.hits.clear();
    }
    fn panel(&mut self, w: &mut World, r: Rect, color: Color, radius: f32, z: i32) {
        self.entities
            .push(w.spawn((r, color, Radius(radius), Layer(z))));
    }
    fn text(&mut self, w: &mut World, r: Rect, s: &str, font: TextStyle, color: Color, z: i32) {
        self.entities
            .push(w.spawn((r, label(s, color), LabelBox::CONTENT, font, Layer(z))));
    }
    fn button(&mut self, w: &mut World, r: Rect, s: &str, action: Action) {
        self.panel(w, r, GREEN, 12., 4);
        self.text(
            w,
            rect(r.x + 14., r.y + 12., r.w - 22., 32.),
            s,
            style(17., true),
            WHITE,
            5,
        );
        self.hits.push((r, action));
    }
    fn clips_transcript(&self) -> bool {
        #[cfg(test)]
        if self.opaque_transcript {
            return false;
        }
        true
    }

    #[cfg(test)]
    pub fn draw(&mut self, w: &mut World, m: &ChatView, metrics: [f32; 6], scale: f64) {
        self.draw_changed(w, m, metrics, scale, true);
    }

    pub fn draw_changed(
        &mut self,
        w: &mut World,
        m: &ChatView,
        [width, height, left, top, right, bottom]: [f32; 6],
        scale: f64,
        transcript_changed: bool,
    ) {
        self.clear(w);
        let x = left + 16.;
        let width = width - left - right;
        let inner = width - 32.;
        let y = top + 12.;
        self.panel(w, rect(0., 0., width + left + right, height), PAPER, 0., 0);
        let chat = m.selected().is_some();
        self.panel(w, rect(0., 0., width + left + right, y + 92.), PAPER, 0., 3);
        self.text(
            w,
            rect(x, y, inner - 100., 32.),
            "Medousa",
            style(18., true),
            GREEN,
            4,
        );
        self.text(
            w,
            rect(x + inner - 122., y, 122., 32.),
            m.state.label(),
            style(15., true),
            MUTED,
            4,
        );
        let title = m.chat_title().unwrap_or(if m.state == State::Online {
            "Chats"
        } else {
            if cfg!(feature = "live") {
                "Workshop"
            } else {
                "Demo workshop"
            }
        });
        self.text(
            w,
            rect(x, y + 38., inner - 70., 48.),
            title,
            style(26., true),
            INK,
            4,
        );
        if chat && m.pending().is_none() && m.state == State::Online {
            self.button(
                w,
                rect(x + inner - 80., y + 27., 80., 44.),
                "Chats",
                Action::Back,
            )
        }
        let mut body_top = y + 92.;
        if let Some(e) = m.error {
            self.text(
                w,
                rect(x, body_top, inner, 34.),
                e.label(),
                style(18., true),
                ALERT,
                4,
            );
            body_top += 34.;
        }
        if chat && let Some(outcome) = m.outcome_label() {
            self.text(
                w,
                rect(x, body_top, inner, 34.),
                outcome,
                style(17., true),
                ALERT,
                4,
            );
            body_top += 34.;
        }
        let action = match m.state {
            State::Unpaired | State::NeedsPairing => Some((
                if cfg!(feature = "live") {
                    "Pair workshop"
                } else {
                    "Connect fixture"
                },
                Action::Pair,
            )),
            State::Offline => Some(("Reconnect", Action::Reconnect)),
            State::Online if m.error == Some(ChatError::DeliveryUnknown) => {
                if m.reviewed {
                    Some(("Reviewed - allow new message", Action::Clear))
                } else {
                    Some(("Review workshop history", Action::Review))
                }
            }
            State::Online if chat && m.error.is_some() && m.pending().is_some() => {
                Some(("Check history", Action::Review))
            }
            _ => None,
        };
        if let Some((label, action)) = action {
            self.button(w, rect(x, body_top, inner, 48.), label, action);
            body_top += 60.;
        }
        if !chat {
            for (_, row) in self.transcript.rows.drain() {
                despawn(w, row);
            }
            if let Some((button, _)) = self.transcript.earlier_button.take() {
                despawn(w, button);
            }
            self.transcript = Transcript::default();
            if let Some(cache) = w.resource_mut::<NearbyText>() {
                *cache = NearbyText::default();
            }
            if m.state == State::Online {
                self.body = rect(x, body_top, inner, (bottom - body_top).max(0.));
                self.max_scroll = (m.sessions.len() as f32 * 72. + 54. - self.body.h).max(0.);
                self.scroll = self.scroll.clamp(0., self.max_scroll);
                body_top -= self.scroll;
                if m.sessions.is_empty() {
                    self.text(
                        w,
                        rect(x, body_top, inner, 36.),
                        "No chats yet",
                        style(18., false),
                        MUTED,
                        1,
                    );
                    body_top += 46.;
                }
                for row in &m.sessions {
                    let r = rect(x, body_top, inner, 60.);
                    body_top += 72.;
                    if r.y < self.body.y || r.y + r.h > bottom {
                        continue;
                    }
                    self.panel(w, r, WHITE, 12., 1);
                    self.text(
                        w,
                        rect(x + 14., r.y + 17., inner - 32., 32.),
                        row.display_name.as_deref().unwrap_or(&row.session_id),
                        style(19., true),
                        INK,
                        2,
                    );
                    self.hits.push((r, Action::Open(row.session_id.clone())));
                }
                let (label, action) = if m.more_chats() {
                    ("More chats", Action::More)
                } else {
                    ("Refresh chats", Action::Refresh)
                };
                if body_top >= self.body.y && body_top + 46. <= bottom {
                    self.button(w, rect(x, body_top, inner, 46.), label, action);
                }
            } else if m.state == State::Unpaired {
                self.text(
                    w,
                    rect(x, body_top, inner, 90.),
                    if cfg!(feature = "live") {
                        "Use a full pairing invite from your workshop."
                    } else {
                        "Try chat with a local fixture workshop."
                    },
                    style(17., false),
                    MUTED,
                    1,
                );
            }
            if m.state != State::Online {
                self.body = Rect::default();
            }
            return;
        }
        let stop = bottom - 8.;
        // Build 3 control for the simulator CPU/geometry comparison.
        #[cfg(test)]
        if !self.clips_transcript() {
            self.panel(
                w,
                rect(0., 0., width + left + right, body_top),
                PAPER,
                0.,
                3,
            );
            self.panel(
                w,
                rect(0., stop, width + left + right, (height - stop).max(0.)),
                PAPER,
                0.,
                3,
            );
        }
        self.body = rect(x, body_top, inner, (stop - body_top).max(0.));
        if transcript_changed || self.transcript.measure_at != Some((inner - 58., scale)) {
            self.transcript.sync(w, m, inner - 58., scale);
        }
        self.scroll_transcript(w);
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Action> {
        self.hits
            .iter()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, action)| action.clone())
            .or_else(|| {
                self.transcript
                    .earlier_button
                    .filter(|(_, r)| self.body.contains(x, y) && r.contains(x, y))
                    .map(|_| Action::Older)
            })
    }

    pub fn scroll_transcript(&mut self, w: &mut World) {
        let viewport = self.clips_transcript().then(|| Clip::from_rect(self.body));
        let t = &mut self.transcript;
        let Rect {
            x,
            y: top,
            w: inner,
            h,
        } = self.body;
        let window = t.index.window(t.earlier, top, top + h, self.scroll);
        self.max_scroll = window.max_scroll;
        self.scroll = window.scroll;
        if let Some(y) = window.earlier_y {
            let surface = rect(x, y, inner, 44.);
            let text = rect(x + 14., y + 12., inner - 22., 32.);
            if let Some((entities, hit)) = &mut t.earlier_button {
                move_entities(w, *entities, [surface, text], viewport);
                *hit = surface;
            } else {
                let entities = [
                    w.spawn((surface, GREEN, Radius(12.), Layer(4))),
                    w.spawn((
                        text,
                        label("Earlier messages", WHITE),
                        LabelBox::CONTENT,
                        style(17., true),
                        Layer(5),
                    )),
                ];
                move_entities(w, entities, [surface, text], viewport);
                t.earlier_button = Some((entities, surface));
            }
        } else if let Some((entities, _)) = t.earlier_button.take() {
            despawn(w, entities);
        }
        t.rows.retain(|i, entities| {
            if window.visible.contains(i) {
                true
            } else {
                despawn(w, *entities);
                false
            }
        });
        let bubble_w = inner - 30.;
        NearbyText::set_window(w, &t.history, window.visible.clone(), bubble_w - 28.);
        for i in window.visible.clone() {
            let (y, h) = t.index.row(i, &window);
            let (role, text) = if let Some(entry) = t.history.get(i) {
                (entry.turn.role.as_str(), entry.turn.content.as_str())
            } else if i == t.history.len()
                && let Some((text, _)) = &t.user
            {
                ("user", text.as_str())
            } else {
                ("reply", t.reply.as_ref().unwrap().0.as_str())
            };
            let user = role == "user";
            let bx = if user { x + 30. } else { x };
            let [surface, byline, content] = [
                rect(bx, y, bubble_w, h),
                rect(bx + 14., y + 7., bubble_w - 28., 20.),
                rect(bx + 14., y + 26., bubble_w - 28., h - 26.),
            ];
            if let Some(&entities) = t.rows.get(&i) {
                move_entities(w, entities, [surface, byline, content], viewport);
            } else {
                let who = match role {
                    "user" => "You",
                    "reply" => "Medousa - streaming",
                    _ => "Medousa",
                };
                let entities = [
                    w.spawn((
                        surface,
                        if user { TINT } else { WHITE },
                        Radius(12.),
                        Layer(1),
                    )),
                    w.spawn((
                        byline,
                        label(who, GREEN),
                        LabelBox::CONTENT,
                        style(13., true),
                        Layer(2),
                    )),
                    w.spawn((
                        content,
                        label(text, INK),
                        LabelBox::CONTENT,
                        style(17., false),
                        Layer(2),
                    )),
                ];
                move_entities(w, entities, [surface, byline, content], viewport);
                t.rows.insert(i, entities);
            }
        }
    }
}

// These are host-positioned roots, not managed by RNDR layout. Keep the
// original geometry for shaping and scroll anchors; constrain paint separately.
fn move_entities<const N: usize>(
    w: &mut World,
    entities: [Entity; N],
    rects: [Rect; N],
    viewport: Option<Clip>,
) {
    for (entity, rect) in entities.into_iter().zip(rects) {
        *w.get_mut::<Rect>(entity).unwrap() = rect;
        if let Some(viewport) = viewport {
            let clip = viewport.intersect(Clip::from_rect(rect));
            if let Some(existing) = w.get_mut::<Clip>(entity) {
                *existing = clip;
            } else {
                w.insert(entity, clip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use medousa_fixture_chat::{
        chat::Chat,
        fixture::{Fixture, Scenario},
        store::Store,
    };

    fn fixture(scenario: Scenario) -> (tempfile::TempDir, Chat<Fixture>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().to_owned());
        let mut chat = Chat::open(store.clone(), Fixture::open(store, scenario).unwrap()).unwrap();
        chat.pair();
        chat.tick().unwrap();
        chat.tick().unwrap();
        chat.select("workshop-chat").unwrap();
        (dir, chat)
    }

    const METRICS: [f32; 6] = [402., 874., 0., 62., 0., 780.];

    #[test]
    fn chat_state_scroll_cpu_probe() {
        use crate::mobile_worker::send_enabled;
        use medousa_fixture_chat::chat::State;
        use std::time::Instant;
        for (phase, scenario) in [
            ("quiet", Scenario::TallMessage),
            ("draft", Scenario::TallMessage),
            ("empty", Scenario::TallDelayed),
            ("transient", Scenario::TallTransient),
            ("titles", Scenario::TitleList),
        ] {
            let (_dir, mut chat) = fixture(scenario);
            let mut app = App::new();
            let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
            app.world_mut().insert_resource(engine);
            app.add_system(Schedule::PostUpdate, NearbyText::keep_hot);
            rndr::window::publish_metrics(app.world_mut(), 1206, 2622, 3.);
            let mut scene = Scene::default();
            if phase == "titles" {
                chat.back().unwrap();
            }
            if matches!(phase, "empty" | "transient") {
                chat.send("Fixture send".into()).unwrap();
            }
            scene.draw(app.world_mut(), &chat, METRICS, 3.);
            let base = if phase == "titles" {
                0.
            } else {
                let i = chat
                    .history
                    .iter()
                    .position(|e| e.turn.content.starts_with("Tall message start"))
                    .unwrap();
                let top = scene.body.y;
                let index = &scene.transcript.index;
                let (y, h) = index.row(i, &index.window(false, top, top + scene.body.h, 0.));
                assert!(h > 3000.);
                top - y - 1250.
            };
            if phase != "titles" {
                scene.scroll = base;
                scene.scroll_transcript(app.world_mut());
            } else {
                assert!(scene.max_scroll > 240.);
            }
            for _ in 0..3 {
                rndr::frame(&mut app);
            }
            let mut samples = Vec::new();
            let (mut draws, mut send_changes, mut jobs, mut follows, mut recoveries) =
                (0, 0, 0, 0, 0);
            let mut enabled = chat.can_send();
            let mut syncs = 0;
            let mut view = (*chat).clone();
            for n in 0..120 {
                let mut completed = false;
                if n % 3 == 0 && matches!(phase, "draft" | "empty" | "transient") {
                    let busy_enabled = send_enabled(&chat, false);
                    send_changes += usize::from(enabled != busy_enabled);
                    enabled = busy_enabled;
                    chat.set_draft(format!("Fixture draft {n}")).unwrap();
                    jobs += 1;
                    completed = true;
                } else if matches!(phase, "empty" | "transient") && chat.pending().is_some() {
                    match chat.state {
                        State::Offline => chat.reconnect(),
                        State::Connecting => {
                            recoveries += 1;
                            chat.tick().unwrap();
                        }
                        State::Online => {
                            follows += 1;
                            if let Err(error) = chat.tick() {
                                chat.fail(error);
                            }
                        }
                        s => panic!("Unexpected fixture state {s:?}"),
                    }
                    jobs += 1;
                    completed = true;
                }
                send_changes += usize::from(enabled != chat.can_send());
                enabled = chat.can_send();
                // Jobs above model the serialized worker. Time only main-thread
                // scene and RNDR CPU work, with the same drag in each arm.
                let start = Instant::now();
                scene.scroll = base + (n % 31) as f32 * 8.;
                let changed = completed && !view.same_scene(&chat);
                let transcript_changed = changed && !view.same_transcript(&chat);
                if changed || phase == "titles" {
                    draws += 1;
                    syncs += usize::from(transcript_changed);
                    scene.draw_changed(app.world_mut(), &chat, METRICS, 3., transcript_changed);
                } else {
                    scene.scroll_transcript(app.world_mut());
                }
                rndr::frame(&mut app);
                samples.push(start.elapsed().as_micros());
                if completed {
                    view = (*chat).clone();
                }
            }
            samples.sort_unstable();
            let tails = [50usize, 95, 99].map(|p| samples[(samples.len() * p).div_ceil(100) - 1]);
            println!(
                "{phase}: samples={} jobs={jobs} follow={follows} recover={recoveries} full_draws={draws} transcript_syncs={syncs} send_enabled_changes={send_changes} CPU_us p50/p95/p99={tails:?}",
                samples.len()
            );
            assert_eq!(
                chat.client.post_count(),
                usize::from(matches!(phase, "empty" | "transient"))
            );
            let (expected_draws, expected_syncs, expected_send_changes) = match phase {
                "quiet" | "draft" => (0, 0, 0),
                "empty" => (3, 3, 1),
                "transient" => (9, 4, 1),
                "titles" => (120, 0, 0),
                _ => unreachable!(),
            };
            assert_eq!(
                (draws, syncs, send_changes),
                (expected_draws, expected_syncs, expected_send_changes)
            );
            if matches!(phase, "empty" | "transient") {
                assert_eq!(follows, 40);
                assert_eq!(recoveries, if phase == "transient" { 2 } else { 0 });
                assert!(chat.pending().is_none());
            }
        }
    }
    #[test]
    fn viewport_clip_bounds_tall_transcript_geometry() {
        // Same fixture rows, app, engine, and coordinates for both arms.
        // Simulator CPU wall time only: no surface, input queue, or GPU here.
        let scenarios = [
            ("steady", Scenario::TallMessage),
            ("edges/reverse", Scenario::TallMessage),
            ("short control", Scenario::LongTranscript),
        ];
        for (phase, scenario) in scenarios {
            let (_dir, chat) = fixture(scenario);
            let i = chat
                .history
                .iter()
                .position(|e| {
                    if scenario == Scenario::TallMessage {
                        e.turn.content.starts_with("Tall message start")
                    } else {
                        e.turn.content.starts_with("Fixture message 251\n")
                    }
                })
                .unwrap();
            let sample = |opaque_transcript| {
                let mut app = App::new();
                let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
                app.world_mut().insert_resource(engine.clone());
                app.add_system(Schedule::PostUpdate, NearbyText::keep_hot);
                rndr::window::publish_metrics(app.world_mut(), 1206, 2622, 3.);
                let mut scene = Scene {
                    opaque_transcript,
                    ..Scene::default()
                };
                scene.draw(app.world_mut(), &chat, METRICS, 3.);
                let top = scene.body.y;
                let bottom = top + scene.body.h;
                let index = &scene.transcript.index;
                let (y, h) = index.row(i, &index.window(false, top, bottom, 0.));
                let offsets: Vec<_> = match phase {
                    "steady" => {
                        assert!(h > scene.body.h + 2000.);
                        let start = top - y - 1250.;
                        (0..96).map(|n| start + n as f32 * 9.).collect()
                    }
                    "edges/reverse" => [bottom - y, top - y - h]
                        .into_iter()
                        .flat_map(|edge| {
                            (-32..32)
                                .chain((-32..32).rev())
                                .map(move |n| edge + n as f32 * 7.)
                        })
                        .collect(),
                    _ => (0..96).map(|n| bottom - y - 200. + n as f32 * 9.).collect(),
                };
                scene.scroll = offsets[0];
                scene.scroll_transcript(app.world_mut());
                for _ in 0..3 {
                    rndr::frame(&mut app);
                }
                app.world_mut()
                    .insert_resource(FrameTimings::new(offsets.len()));
                let shapes = engine.shape_count();
                let mut emitted = 0;
                let mut laid_out = 0;
                let mut quad_max = 0;
                let mut presence = Vec::new();
                let mut cpu = Vec::new();
                for offset in offsets {
                    assert!((0. ..=scene.max_scroll).contains(&offset));
                    let start = std::time::Instant::now();
                    scene.scroll = offset;
                    scene.scroll_transcript(app.world_mut());
                    let frame = rndr::frame(&mut app);
                    cpu.push(start.elapsed());
                    emitted += frame.quads.len();
                    quad_max = quad_max.max(frame.quads.len());
                    assert!(frame.draws.is_empty()); // standard quad upload path
                    let world = app.world();
                    let row = scene.transcript.rows.get(&i);
                    presence.push(row.is_some());
                    if let Some(row) = row {
                        let body = world.get::<Rect>(row[2]).copied().unwrap();
                        let clip = Clip::from_rect(scene.body).intersect(Clip::from_rect(body));
                        if !opaque_transcript {
                            assert_eq!(world.get::<Clip>(row[2]), Some(&clip));
                            // The viewport is still applied after RNDR Layout and before upload.
                            for q in frame
                                .quads
                                .iter()
                                .filter(|q| q.color == INK && q.rect.y >= top)
                            {
                                assert_eq!(q.clip.intersect(Clip::from_rect(scene.body)), q.clip);
                            }
                        }
                        let layout = world.get::<TextLayout>(row[2]).unwrap();
                        assert_eq!(
                            world.get::<Label>(row[2]).unwrap().text,
                            chat.history[i].turn.content
                        );
                        laid_out += layout.glyphs.len();
                    }
                }
                let timings = app.world().resource::<FrameTimings>().unwrap();
                let summary = |stage| {
                    let t = timings.summary(stage).unwrap();
                    [t.p50, t.p95, t.p99].map(|d| d.as_micros())
                };
                let shapes = engine.shape_count() - shapes;
                cpu.sort_unstable();
                let tail = |p| cpu[(cpu.len() * p as usize).div_ceil(100) - 1].as_micros();
                println!(
                    "{phase} {} n={} shapes={shapes} target layout glyphs={laid_out} quads={emitted} peak={quad_max} CPU us p50/p95/p99: total={:?} update={:?} text={:?} paint={:?}",
                    if opaque_transcript { "opaque" } else { "clip" },
                    presence.len(),
                    [tail(50), tail(95), tail(99)],
                    summary(FrameStage::Update),
                    summary(FrameStage::Text),
                    summary(FrameStage::Paint)
                );
                (emitted, laid_out, shapes, presence)
            };
            let opaque = sample(true);
            let clipped = sample(false);
            assert_eq!(opaque.1, clipped.1);
            assert_eq!(opaque.3, clipped.3);
            assert!(clipped.0 < opaque.0);
            if phase == "steady" {
                assert_eq!((opaque.2, clipped.2), (0, 0));
                assert!(clipped.3.iter().all(|&visible| visible));
                assert!(2 * clipped.0 < opaque.0);
            } else if phase == "edges/reverse" {
                // Ignore the synthetic jump between the two edge sweeps.
                for edge in clipped.3.chunks_exact(128) {
                    assert!(edge.windows(2).any(|v| v == [false, true]));
                    assert!(edge.windows(2).any(|v| v == [true, false]));
                }
            }
        }
    }

    #[test]
    fn nearby_warming_moves_cold_shapes_off_message_entry() {
        let (_dir, chat) = fixture(Scenario::LongTranscript);
        let sample = |warm| {
            let mut app = App::new();
            let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
            app.world_mut().insert_resource(engine.clone());
            if warm {
                app.add_system(Schedule::PostUpdate, NearbyText::keep_hot);
            }
            let mut scene = Scene::default();
            scene.draw(app.world_mut(), &chat, METRICS, 1.);
            scene.scroll = scene.max_scroll / 2.;
            scene.scroll_transcript(app.world_mut());
            // Expire the one-off geometry measurement cache. Real RNDR
            // frames perform the same cache rotation and label layout.
            for _ in 0..3 {
                rndr::frame(&mut app);
            }
            let mut entry_shapes = 0;
            let mut entering = 0;
            let mut warmed_shapes = 0;
            let mut seen = std::collections::HashSet::new();
            let start = scene.scroll;
            for offset in (0..220)
                .map(|i| i as f32 * 13.)
                .chain([2820., 2810., 2820.])
            {
                if warm {
                    // One quiet callback between these logical scroll steps.
                    let before = engine.shape_count();
                    NearbyText::prewarm_one(app.world_mut());
                    warmed_shapes += engine.shape_count() - before;
                    assert!(engine.shape_count() - before <= 1);
                }
                let before = engine.shape_count();
                let old = scene.transcript.rows.clone();
                scene.scroll = start + offset;
                scene.scroll_transcript(app.world_mut());
                rndr::frame(&mut app);
                let new_count = scene
                    .transcript
                    .rows
                    .keys()
                    .filter(|i| !old.contains_key(i))
                    .count();
                let cache = app.world().resource::<NearbyText>().unwrap();
                assert_eq!(scene.transcript.rows.len(), cache.visible.len());
                assert!(cache.prepared.len() <= 2 * WARM_ROWS_PER_EDGE);
                assert!(
                    scene
                        .transcript
                        .rows
                        .keys()
                        .all(|i| cache.visible.contains(i))
                );
                for (i, entities) in old {
                    if let Some(row) = scene.transcript.rows.get(&i) {
                        assert_eq!(*row, entities);
                    } else {
                        assert!(entities.iter().all(|&e| !app.world().is_alive(e)));
                    }
                }
                if new_count > 0 {
                    entering += new_count;
                    entry_shapes += engine.shape_count() - before;
                }
                seen.extend(scene.transcript.rows.keys().copied());
            }
            assert!(seen.len() > 15);
            (entering, entry_shapes, warmed_shapes)
        };
        let baseline = sample(false);
        let warmed = sample(true);
        println!(
            "270 mixed rows; (row creations, entry-frame shapes, quiet-callback shapes): baseline {baseline:?}, warmed {warmed:?}"
        );
        assert_eq!(baseline.0, warmed.0);
        assert!(baseline.1 > 10);
        assert!(warmed.1 * 2 < baseline.1);
    }

    #[test]
    fn tall_row_and_its_neighbors_survive_immediate_direction_change() {
        let (_dir, chat) = fixture(Scenario::LongTranscript);
        let mut view = (*chat).clone();
        let i = 135;
        Arc::make_mut(&mut view.history)[i].turn.content = "A distinct tall message. ".repeat(240);
        let mut app = App::new();
        let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
        app.world_mut().insert_resource(engine.clone());
        app.add_system(Schedule::PostUpdate, NearbyText::keep_hot);
        let mut scene = Scene::default();
        scene.draw(app.world_mut(), &view, METRICS, 1.);
        let bottom = scene.body.y + scene.body.h;
        let window = scene
            .transcript
            .index
            .window(false, scene.body.y, bottom, 0.);
        let (y, h) = scene.transcript.index.row(i, &window);
        assert!(h > scene.body.h + 100.);
        scene.scroll = scene.body.y - y - 100.;
        scene.scroll_transcript(app.world_mut());
        rndr::frame(&mut app);
        let row = scene.transcript.rows[&i];
        let shapes = engine.shape_count();
        scene.scroll += 30.;
        scene.scroll_transcript(app.world_mut());
        rndr::frame(&mut app);
        assert_eq!(scene.transcript.rows[&i], row);
        assert_eq!(engine.shape_count(), shapes);

        // Move off the tall body, then back in the next frame with no idle
        // warmup. Its existing Parley entry is promoted while offscreen.
        scene.scroll = bottom - y + 1.;
        scene.scroll_transcript(app.world_mut());
        rndr::frame(&mut app);
        assert!(!scene.transcript.rows.contains_key(&i));
        let shapes = engine.shape_count();
        scene.scroll -= 2.;
        scene.scroll_transcript(app.world_mut());
        rndr::frame(&mut app);
        assert_ne!(scene.transcript.rows[&i], row);
        assert_eq!(engine.shape_count(), shapes);
    }

    #[test]
    fn loading_earlier_preserves_shared_rows_on_screen() {
        let (_dir, mut chat) = fixture(Scenario::Normal);
        let mut world = World::new();
        let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
        world.insert_resource(engine);
        let mut scene = Scene::default();
        scene.draw(&mut world, &chat, METRICS, 1.);
        scene.scroll = f32::MAX;
        scene.scroll_transcript(&mut world);
        let (entities, hit) = scene.transcript.earlier_button.unwrap();
        assert_eq!(
            world.get::<Clip>(entities[0]),
            Some(&Clip::from_rect(hit).intersect(Clip::from_rect(scene.body)))
        );
        // A partially covered pagination button cannot steal a chrome tap.
        let outside_x = scene.body.x - 1.;
        scene.transcript.earlier_button.as_mut().unwrap().1 = rect(outside_x, hit.y, 10., hit.h);
        assert!(!matches!(
            scene.hit(outside_x + 0.5, hit.y + 4.),
            Some(Action::Older)
        ));
        scene.transcript.earlier_button.as_mut().unwrap().1 = hit;
        assert!(matches!(
            scene.hit(hit.x + 4., hit.y + 4.),
            Some(Action::Older)
        ));
        let anchors: Vec<_> = scene
            .transcript
            .rows
            .iter()
            .map(|(&i, row)| {
                (
                    chat.history[i].entry_id.clone(),
                    world.get::<Rect>(row[0]).unwrap().y,
                )
            })
            .collect();
        let count = chat.history.len();
        chat.load_older().unwrap();
        assert!(chat.history.len() > count);
        scene.draw(&mut world, &chat, METRICS, 1.);
        for (id, y) in anchors {
            let i = chat
                .history
                .iter()
                .position(|row| row.entry_id == id)
                .unwrap();
            let row = scene.transcript.rows[&i];
            assert_eq!(world.get::<Rect>(row[0]).unwrap().y, y);
        }
        assert!(scene.transcript.earlier_button.is_none());
        scene.scroll = -1.;
        scene.scroll_transcript(&mut world);
        assert_eq!(scene.scroll, 0.);
        assert!(
            scene
                .transcript
                .rows
                .contains_key(&(chat.history.len() - 1))
        );
    }

    #[test]
    fn lookahead_skips_oversized_rows_and_resets_on_width_or_scale_change() {
        let (_dir, chat) = fixture(Scenario::LongTranscript);
        let mut history = chat.history.clone();
        let window = 131..138;
        Arc::make_mut(&mut history)[130].turn.content = "x".repeat(MAX_WARM_BYTES + 1);
        let mut world = World::new();
        let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
        world.insert_resource(engine.clone());
        NearbyText::set_window(&mut world, &history, window.clone(), 300.);
        let indices: Vec<_> = world
            .resource::<NearbyText>()
            .unwrap()
            .candidates()
            .map(|(i, _)| i)
            .collect();
        assert_eq!(indices, [138, 129, 139, 128, 140]);
        for _ in &indices {
            assert!(NearbyText::prewarm_one(&mut world));
        }
        assert!(!NearbyText::prewarm_one(&mut world));
        engine.set_pixels_per_point(3.);
        assert!(NearbyText::prewarm_one(&mut world));
        assert_eq!(world.resource::<NearbyText>().unwrap().prepared, [138]);
        NearbyText::set_window(&mut world, &history, window, 280.);
        assert!(world.resource::<NearbyText>().unwrap().prepared.is_empty());
        assert!(NearbyText::prewarm_one(&mut world));
    }

    #[test]
    fn long_transcript_scroll_retains_entities_and_does_not_remeasure_history() {
        let (_dir, mut chat) = fixture(Scenario::LongTranscript);
        assert_eq!(chat.history.len(), 270);

        let mut world = World::new();
        let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
        world.insert_resource(engine.clone());
        let mut scene = Scene::default();
        let metrics = METRICS;
        scene.draw(&mut world, &chat, metrics, 3.);
        let first = scene.transcript.rows.clone();
        let shapes = engine.shape_count();
        scene.scroll = 1.;
        scene.scroll_transcript(&mut world);
        assert_eq!(shapes, engine.shape_count());
        let retained = first
            .iter()
            .filter(|(i, e)| scene.transcript.rows.get(i) == Some(*e))
            .count();
        assert!(retained > 0);
        assert!(
            first
                .iter()
                .all(|(i, e)| match scene.transcript.rows.get(i) {
                    Some(row) => row == e,
                    None => e.iter().all(|entity| !world.is_alive(*entity)),
                })
        );
        println!(
            "270 mixed rows: retained {retained}/{} visible rows after a 1pt drag; no extra app-side Parley shapes",
            first.len()
        );

        let history = chat.history.clone();
        scene.scroll = 0.;
        chat.send("Streaming fixture".into()).unwrap();
        scene.draw(&mut world, &chat, metrics, 3.);
        let shapes = engine.shape_count();
        chat.tick().unwrap();
        chat.tick().unwrap();
        assert!(Arc::ptr_eq(&history, &chat.history));
        scene.draw(&mut world, &chat, metrics, 3.);
        assert_eq!(
            engine.shape_count() - shapes,
            1,
            "only the new preview is shaped"
        );
        assert_eq!(scene.scroll, 0.);
        assert_eq!(scene.transcript.reply.as_ref().unwrap().0, "hel");
    }
}
