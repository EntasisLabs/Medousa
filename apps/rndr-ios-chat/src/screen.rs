//! RNDR scene in logical points. Layout and hits share the same rectangles.
use crate::transcript::RowIndex;
use medousa_fixture_chat::{
    chat::{ChatView, State},
    client::ChatError,
};
use medousa_types::TranscriptEntry;
use rndr::*;
use std::{collections::HashMap, sync::Arc};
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
            // History indices may shift on prepend or replacement. Never reuse
            // their labels by index across snapshots.
            for (_, row) in self.rows.drain() {
                despawn(w, row);
            }
            self.history = Arc::clone(&m.history);
            self.index.truncate(0);
            for entry in self.history.iter() {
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
    pub fn draw(
        &mut self,
        w: &mut World,
        m: &ChatView,
        [width, height, left, top, right, bottom]: [f32; 6],
        scale: f64,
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
        // The header and composer masks keep partial bubbles inside the viewport.
        self.panel(
            w,
            rect(0., 0., width + left + right, body_top),
            PAPER,
            0.,
            3,
        );
        let stop = bottom - 8.;
        self.panel(
            w,
            rect(0., stop, width + left + right, (height - stop).max(0.)),
            PAPER,
            0.,
            3,
        );
        self.body = rect(x, body_top, inner, (stop - body_top).max(0.));
        self.transcript.sync(w, m, inner - 58., scale);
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
                    .filter(|(_, r)| r.contains(x, y))
                    .map(|_| Action::Older)
            })
    }

    pub fn scroll_transcript(&mut self, w: &mut World) {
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
                move_entities(w, *entities, [surface, text]);
                *hit = surface;
            } else {
                t.earlier_button = Some((
                    [
                        w.spawn((surface, GREEN, Radius(12.), Layer(4))),
                        w.spawn((
                            text,
                            label("Earlier messages", WHITE),
                            LabelBox::CONTENT,
                            style(17., true),
                            Layer(5),
                        )),
                    ],
                    surface,
                ));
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
                move_entities(w, entities, [surface, byline, content]);
            } else {
                let who = match role {
                    "user" => "You",
                    "reply" => "Medousa - streaming",
                    _ => "Medousa",
                };
                // Same layer order: partial bubbles remain behind the masks.
                t.rows.insert(
                    i,
                    [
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
                    ],
                );
            }
        }
    }
}

fn move_entities<const N: usize>(w: &mut World, entities: [Entity; N], rects: [Rect; N]) {
    for (entity, rect) in entities.into_iter().zip(rects) {
        *w.get_mut::<Rect>(entity).unwrap() = rect;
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

    #[test]
    fn long_transcript_scroll_retains_entities_and_does_not_remeasure_history() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().to_owned());
        let mut chat = Chat::open(
            store.clone(),
            Fixture::open(store, Scenario::LongTranscript).unwrap(),
        )
        .unwrap();
        chat.pair();
        chat.tick().unwrap();
        chat.tick().unwrap();
        chat.select("workshop-chat").unwrap();
        assert_eq!(chat.history.len(), 270);

        let mut world = World::new();
        let engine: Arc<dyn TextEngine> = Arc::new(ParleyText::bundled());
        world.insert_resource(engine.clone());
        let mut scene = Scene::default();
        let metrics = [402., 874., 0., 62., 0., 780.];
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
