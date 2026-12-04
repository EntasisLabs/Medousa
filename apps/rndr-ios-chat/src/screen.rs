//! RNDR scene in logical points. Layout and hits share the same rectangles.
use medousa_fixture_chat::{
    chat::{ChatView, State},
    client::ChatError,
};
use rndr::*;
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
#[derive(Default)]
pub struct Scene {
    entities: Vec<Entity>,
    pub hits: Vec<(Rect, Action)>,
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
        self.entities.push(w.spawn((
            r,
            Label::new(s).with_color(color).overflow(TextOverflow::Wrap),
            LabelBox::CONTENT,
            font,
            Layer(z),
        )));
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
        let mut rows: Vec<(String, String)> = m
            .history
            .iter()
            .map(|e| (e.turn.role.clone(), e.turn.content.clone()))
            .collect();
        if let Some(p) = m.pending()
            && let Some(turn) = &p.turn
        {
            if !m.history.iter().any(|e| {
                e.turn.role == "user"
                    && e.caused_by
                        .as_ref()
                        .is_some_and(|c| c.execution_id.as_str() == turn)
            }) {
                rows.push(("user".into(), p.intent.text.clone()))
            }
            let preview = p.preview();
            rows.push((
                "reply".into(),
                if preview.is_empty() {
                    "Waiting for reply...".into()
                } else {
                    preview
                },
            ));
        }
        let bubble_w = inner - 30.;
        let engine = text_engine(w);
        let font = style(17., false);
        let sizes: Vec<_> = rows
            .iter()
            .map(|(_, s)| engine.measure(s, &font, &[], bubble_w - 28.).height.ceil() + 46.)
            .collect();
        let older_h = if m.older() { 54. } else { 0. };
        let total = older_h + sizes.iter().map(|n| n + 10.).sum::<f32>();
        self.max_scroll = (total - self.body.h).max(0.);
        self.scroll = self.scroll.clamp(0., self.max_scroll);
        let mut cy = stop - total + self.scroll;
        if total < self.body.h {
            cy = body_top;
        }
        if m.older() {
            let r = rect(x, cy, inner, 44.);
            if cy >= body_top - 0.1 && cy + 44. <= stop {
                self.button(w, r, "Earlier messages", Action::Older)
            }
            cy += older_h;
        }
        for ((role, s), h) in rows.iter().zip(sizes) {
            if cy + h > body_top && cy < stop {
                let user = role == "user";
                let bx = if user { x + 30. } else { x };
                self.panel(
                    w,
                    rect(bx, cy, bubble_w, h),
                    if user { TINT } else { WHITE },
                    12.,
                    1,
                );
                let who = match role.as_str() {
                    "user" => "You",
                    "reply" => "Medousa - streaming",
                    _ => "Medousa",
                };
                // Bubble content and surface sit below the header masks.
                self.text(
                    w,
                    rect(bx + 14., cy + 7., bubble_w - 28., 20.),
                    who,
                    style(13., true),
                    GREEN,
                    2,
                );
                self.text(
                    w,
                    rect(bx + 14., cy + 26., bubble_w - 28., h - 26.),
                    s,
                    style(17., false),
                    INK,
                    2,
                );
            }
            cy += h + 10.;
        }
    }
}
