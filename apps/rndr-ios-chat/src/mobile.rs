use crate::screen::{Action, Scene};
use medousa_fixture_chat::{
    chat::{Chat, State},
    client::ChatError,
    fixture::{Fixture, Scenario},
    store::Store,
};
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
type Model = Chat<Fixture>;
thread_local! { static MODEL:RefCell<Weak<RefCell<Model>>>=RefCell::default(); }
#[unsafe(no_mangle)]
extern "C" fn chat_lifecycle(active: bool) {
    MODEL.with(|slot| {
        if let Some(model) = slot.borrow().upgrade() {
            let mut m = model.borrow_mut();
            if active {
                m.resume()
            } else if let Err(e) = m.suspend() {
                m.fail(e)
            }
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
            let mut m = model.borrow_mut();
            if let Err(e) = m.set_draft(value) {
                m.fail(e)
            }
        }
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
            c.kind == PointerKind::Touch && (c.pressed || c.released || !c.samples.is_empty())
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
    gesture: Option<(u64, f32, f32, bool)>,
    tick: Instant,
    stream_step: Duration,
    last_state: Option<State>,
}
impl Host {
    fn action(&mut self, a: Action) {
        let mut m = self.model.borrow_mut();
        let result = match a {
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
            Action::Open(id) => {
                self.scene.scroll = 0.;
                m.select(&id)
            }
            Action::Back => m.back(),
            Action::Older => m.load_older(),
            Action::Review => m.reconcile(),
            Action::Clear => m.acknowledge_review(),
        };
        if let Err(e) = result {
            m.fail(e)
        }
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
            self.scene.scroll = (self.scene.scroll + y - *prev).clamp(0., self.scene.max_scroll);
        }
        *prev = y;
        if c.released || c.cancelled {
            let tap = !*drag && !c.cancelled;
            self.gesture = None;
            if tap && let Some((_, action)) = self.scene.hits.iter().find(|(r, _)| r.contains(x, y))
            {
                self.action(action.clone());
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
        let touches = std::mem::take(&mut w.resource_mut::<Touches>().unwrap().0);
        let mut dirty = !touches.is_empty();
        for c in touches {
            self.touch(c)
        }
        let submitted = unsafe { composer_take_submit(self.bar) };
        let (visible, enabled, draft, state) = {
            let mut m = self.model.borrow_mut();
            if submitted && m.can_send() {
                let text = m.draft().to_owned();
                if let Err(e) = m.send(text) {
                    m.fail(e)
                }
                self.scene.scroll = 0.;
                dirty = true;
                self.tick = Instant::now() + Duration::from_millis(600);
            }
            if Instant::now() >= self.tick
                && (matches!(m.state, State::Connecting | State::Pairing)
                    || (m.state == State::Online && m.pending().is_some() && m.error.is_none()))
            {
                if let Err(e) = m.tick() {
                    m.fail(e)
                }
                dirty = true;
                self.tick = Instant::now() + self.stream_step;
            }
            (
                m.selected().is_some(),
                m.can_send(),
                CString::new(m.draft().replace('\0', "")).unwrap(),
                m.state,
            )
        };
        let bar_y = unsafe { composer_update(self.bar, visible, enabled, draft.as_ptr()) };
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
        if dirty || metrics != self.metrics || Some(state) != self.last_state {
            self.metrics = metrics;
            self.last_state = Some(state);
            self.scene.draw(w, &self.model.borrow(), metrics);
            ctx.request_redraw()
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
    let scenario = std::env::var("MEDOUSA_FIXTURE").unwrap_or_else(|_| "normal".into());
    let script = Scenario::parse(&scenario).expect("Unknown fixture scenario");
    let mut dir = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join("Library/Application Support/Medousa")
        .join(scenario);
    // XCTest gets its own run namespace and can cold-launch it again.
    if let Ok(run) = std::env::var("MEDOUSA_FIXTURE_RUN")
        && let Ok(id) = uuid::Uuid::parse_str(&run)
    {
        dir = dir.join(id.to_string())
    }
    let store = Store(dir);
    let model = Fixture::open(store.clone(), script).and_then(|client| Chat::open(store, client));
    let mut app = App::new();
    let Ok(model) = model else {
        app.world_mut().spawn((
            Rect {
                x: 18.,
                y: 100.,
                w: 320.,
                h: 60.,
            },
            Label::new(ChatError::Storage.label()),
        ));
        rndr::run(app);
        return;
    };
    let model = Rc::new(RefCell::new(model));
    MODEL.with(|slot| *slot.borrow_mut() = Rc::downgrade(&model));
    app.world_mut().insert_resource(Touches::default());
    app.add_system(Schedule::Update, collect_touches);
    Session::new(app)
        .native_host(move |_| {
            Box::new(Host {
                model: model.clone(),
                bar: std::ptr::null_mut(),
                scene: Scene::default(),
                metrics: [0.; 6],
                gesture: None,
                tick: Instant::now(),
                stream_step: Duration::from_millis(if script == Scenario::Away {
                    1900
                } else {
                    650
                }),
                last_state: None,
            })
        })
        .run()
}
