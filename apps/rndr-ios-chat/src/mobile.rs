use crate::screen::{Action, NearbyText, Scene};
#[cfg(feature = "live")]
use medousa_fixture_chat::client::ChatError;
use medousa_fixture_chat::{chat::State, store::Store};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rndr::*;
use std::{
    cell::RefCell,
    ffi::{CStr, CString, c_char, c_void},
    path::PathBuf,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn composer_attach(view: *mut c_void) -> *mut c_void;
    fn composer_update(bar: *mut c_void, visible: bool, enabled: bool, draft: *const c_char)
    -> f32;
    fn composer_take_submit(bar: *mut c_void) -> bool;
    fn composer_detach(bar: *mut c_void);
}
use crate::mobile_worker::{Model, send_enabled};
#[cfg(not(feature = "live"))]
use medousa_fixture_chat::fixture::Scenario;
#[cfg(feature = "live")]
unsafe extern "C" {
    fn composer_invite(bar: *mut c_void);
}
#[cfg(feature = "live")]
#[unsafe(no_mangle)]
unsafe extern "C" fn chat_invite(raw: *const c_char) {
    let link = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    MODEL.with(|slot| {
        if let Some(model) = slot.borrow().upgrade() {
            model.borrow_mut().queue(move |chat| {
                chat.client.set_invite(link);
                chat.pair();
                Ok(())
            });
        }
    });
}
thread_local! { static MODEL:RefCell<Weak<RefCell<Model>>>=RefCell::default(); }
#[cfg(feature = "live")]
#[unsafe(no_mangle)]
extern "C" fn chat_path_changed() {
    MODEL.with(|slot| {
        if let Some(model) = slot.borrow().upgrade() {
            let mut model = model.borrow_mut();
            if matches!(
                model.state,
                State::Online | State::Offline | State::Connecting
            ) {
                model.lifecycle(false);
                model.lifecycle(true);
            }
        }
    });
}
#[unsafe(no_mangle)]
extern "C" fn chat_lifecycle(active: bool) {
    MODEL.with(|slot| {
        if let Some(model) = slot.borrow().upgrade() {
            model.borrow_mut().lifecycle(active);
        }
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn chat_edited(raw: *const c_char) {
    let value = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    MODEL.with(|slot| {
        if let Some(model) = slot.borrow().upgrade() {
            model.borrow_mut().edit(value);
        }
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn chat_submit(raw: *const c_char) -> bool {
    let text = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    if text.trim().is_empty() {
        return false;
    }
    MODEL.with(|slot| {
        let Some(model) = slot.borrow().upgrade() else {
            return false;
        };
        let mut m = model.borrow_mut();
        if !send_enabled(&m, m.busy()) {
            return false;
        }
        // Queue at the explicit UIKit action, in FIFO order with edits. The
        // captured text cannot be replaced by a later edit before a frame.
        m.queue(move |chat| {
            chat.send(text)?;
            #[cfg(feature = "live")]
            if chat.error == Some(ChatError::DeliveryUnknown) {
                chat.reconcile()?;
            }
            Ok(())
        })
    })
}

#[derive(Default)]
struct Touches(Vec<Contact>);
fn collect_touches(w: &mut World) {
    let contacts = w
        .resource::<Pointers>()
        .unwrap()
        .iter()
        .filter(|c| {
            c.kind == PointerKind::Touch
                && (c.pressed || c.released || c.cancelled || !c.samples.is_empty())
        })
        .cloned()
        .collect::<Vec<_>>();
    w.resource_mut::<Touches>().unwrap().0.extend(contacts)
}
struct Host {
    model: Rc<RefCell<Model>>,
    bar: *mut c_void,
    scene: Scene,
    metrics: [f32; 6],
    scale: f64,
    gesture: Option<(u64, f32, f32, bool)>,
    tick: Instant,
    stream_step: Duration,
}
impl Host {
    fn action(&mut self, a: Action) {
        let mut m = self.model.borrow_mut();
        if m.busy() {
            return;
        }
        #[cfg(feature = "live")]
        if matches!(a, Action::Pair) {
            drop(m);
            unsafe { composer_invite(self.bar) };
            return;
        }
        if matches!(a, Action::Open(_) | Action::Back | Action::Refresh) {
            self.scene.scroll = 0.;
        }
        m.queue(move |m| match a {
            Action::Pair => {
                m.pair();
                Ok(())
            }
            Action::Reconnect => {
                m.reconnect();
                Ok(())
            }
            Action::Refresh => m.list(false),
            Action::More => m.list(true),
            Action::Open(id) => m.select(&id),
            Action::Back => m.back(),
            Action::Older => m.load_older(),
            Action::Review => m.reconcile(),
            Action::Clear => m.acknowledge_review(),
        });
        self.tick = Instant::now() + Duration::from_millis(320);
    }
    fn touch(&mut self, c: Contact) {
        if c.pressed {
            let [_, y] = c.press_at.unwrap_or(c.position);
            self.gesture = Some((c.id, y, y, false));
        }
        let Some((id, start, prev, drag)) = &mut self.gesture else {
            return;
        };
        if c.id != *id {
            return;
        }
        let [x, y] = c.position;
        *drag |= (y - *start).abs() > 7.;
        if *drag && *start >= self.scene.body.y && *start < self.scene.body.y + self.scene.body.h {
            let delta = if self.model.borrow().selected().is_some() {
                y - *prev
            } else {
                *prev - y
            };
            self.scene.scroll = (self.scene.scroll + delta).clamp(0., self.scene.max_scroll);
        }
        *prev = y;
        if c.released || c.cancelled {
            let tap = !*drag && !c.cancelled;
            self.gesture = None;
            if tap && let Some(action) = self.scene.hit(x, y) {
                self.action(action);
            }
        }
    }
}
impl NativeHost for Host {
    fn frame(&mut self, w: &mut World, ctx: NativeHostContext<'_>) -> Option<Duration> {
        if self.bar.is_null() {
            let RawWindowHandle::UiKit(handle) = ctx.window.window_handle().ok()?.as_raw() else {
                return None;
            };
            self.bar = unsafe { composer_attach(handle.ui_view.as_ptr()) };
        }
        let changes = self.model.borrow_mut().poll();
        let touches = std::mem::take(&mut w.resource_mut::<Touches>().unwrap().0);
        let scroll_before = self.scene.scroll;
        for c in touches {
            self.touch(c)
        }
        if unsafe { composer_take_submit(self.bar) } {
            self.scene.scroll = 0.;
            self.tick = Instant::now() + Duration::from_millis(600);
        }
        let (visible, enabled, draft, state) = {
            let mut m = self.model.borrow_mut();
            if !m.busy()
                && Instant::now() >= self.tick
                && (matches!(m.state, State::Connecting | State::Pairing)
                    || (m.state == State::Online && m.pending().is_some() && m.error.is_none()))
            {
                #[cfg(feature = "live")]
                let _ = m.queue(|chat| chat.live_tick());
                #[cfg(not(feature = "live"))]
                let _ = m.queue(|chat| chat.tick());
                self.tick = Instant::now() + self.stream_step;
            }
            (
                m.selected().is_some(),
                send_enabled(&m, m.busy()),
                (!m.draft_pending() && !m.busy())
                    .then(|| CString::new(m.draft().replace('\0', "")).unwrap()),
                m.state,
            )
        };
        let draft = draft.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        let bar_y = unsafe { composer_update(self.bar, visible, enabled, draft) };
        let insets = ctx.window.safe_area().to_logical::<f32>(ctx.scale_factor);
        let [width, height] = ctx
            .physical_size
            .map(|n| n as f32 / ctx.scale_factor as f32);
        let metrics = [
            width,
            height,
            insets.left,
            insets.top,
            insets.right,
            if visible {
                bar_y
            } else {
                height - insets.bottom
            },
        ];
        let scrolled = self.scene.scroll != scroll_before;
        if changes.scene
            || metrics != self.metrics
            || ctx.scale_factor != self.scale
            || (scrolled && !visible)
        {
            self.metrics = metrics;
            self.scale = ctx.scale_factor;
            self.scene.draw_changed(
                w,
                &self.model.borrow(),
                metrics,
                self.scale,
                changes.transcript,
            );
            ctx.request_redraw()
        } else if scrolled {
            self.scene.scroll_transcript(w);
            ctx.request_redraw()
        } else if visible && ctx.visible && NearbyText::prewarm_one(w) {
            // Fill the small lookahead between presents without forcing a redraw.
            return Some(Duration::from_millis(16));
        }
        Some(Duration::from_millis(if state == State::Suspended {
            500
        } else {
            75
        }))
    }
    fn detach(&mut self, _: &mut World) {
        if !self.bar.is_null() {
            unsafe { composer_detach(self.bar) };
            self.bar = std::ptr::null_mut();
        }
    }
}
pub fn run() {
    #[cfg(not(feature = "live"))]
    let scenario = std::env::var("MEDOUSA_FIXTURE").unwrap_or_else(|_| "normal".into());
    #[cfg(not(feature = "live"))]
    let script = Scenario::parse(&scenario).expect("Unknown fixture scenario");
    let base = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join("Library/Application Support/Medousa");
    #[cfg(feature = "live")]
    let model = Model::open(Store(base.join("live")));
    #[cfg(not(feature = "live"))]
    let model = {
        let mut dir = base.join(scenario);
        // XCTest gets its own run namespace and can cold-launch it again.
        if let Ok(run) = std::env::var("MEDOUSA_FIXTURE_RUN")
            && let Ok(id) = uuid::Uuid::parse_str(&run)
        {
            dir = dir.join(id.to_string())
        }
        let store = Store(dir);
        Model::open(store, script)
    };
    let mut app = App::new();
    let model = match model {
        Ok(model) => model,
        Err(error) => {
            app.world_mut().spawn((
                Rect {
                    x: 18.,
                    y: 100.,
                    w: 320.,
                    h: 60.,
                },
                Label::new(error.label()),
            ));
            rndr::run(app);
            return;
        }
    };
    let model = Rc::new(RefCell::new(model));
    MODEL.with(|slot| *slot.borrow_mut() = Rc::downgrade(&model));
    app.world_mut().insert_resource(Touches::default());
    app.add_system(Schedule::Update, collect_touches);
    app.add_system(Schedule::PostUpdate, NearbyText::keep_hot);
    Session::new(app)
        .native_host(move |_| {
            Box::new(Host {
                model: model.clone(),
                bar: std::ptr::null_mut(),
                scene: Scene::default(),
                metrics: [0.; 6],
                scale: 0.,
                gesture: None,
                tick: Instant::now(),
                #[cfg(feature = "live")]
                stream_step: Duration::ZERO,
                #[cfg(not(feature = "live"))]
                stream_step: Duration::from_millis(if script == Scenario::Away {
                    1900
                } else {
                    650
                }),
            })
        })
        .run()
}
