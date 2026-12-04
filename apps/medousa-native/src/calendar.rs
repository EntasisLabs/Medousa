//! Retained personal calendar. Dates are local for timed events and UTC calendar
//! dates for all-day events. Only the workshop daemon reads/writes calendar files.
use crate::menus::Menu;
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc,
};
use medousa_sdk::MedousaClient;
use medousa_types::{
    CalendarAlarm, CalendarEvent, CalendarListQuery, CalendarListResponse, CalendarWriteRequest,
};
use rndr_core::*;
use rndr_ui::controls::HostIntent;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};
#[path = "calendar_view.rs"]
mod view;
static NEXT: AtomicU64 = AtomicU64::new(0x4341_0000);
#[cfg(test)]
thread_local!(static CLOCK: std::cell::Cell<Option<NaiveDateTime>> = const { std::cell::Cell::new(None) });
/// The local time, which tests can hold still.
fn clock() -> NaiveDateTime {
    #[cfg(test)]
    if let Some(now) = CLOCK.get() {
        return now;
    }
    Local::now().naive_local()
}
/// Woken as a minute passes, to move the current time in the hour grid.
struct Minute;
impl Event for Minute {}
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Month,
    Week,
    Day,
}
#[derive(Clone, Debug)]
pub struct Command {
    serial: u64,
    kind: Kind,
}
#[derive(Clone, Debug)]
enum Kind {
    List(CalendarListQuery),
    Save(Box<CalendarWriteRequest>),
    Delete(String, String),
}
pub struct Update {
    command: Command,
    result: Result<Response, String>,
}
enum Response {
    Listed(CalendarListResponse),
    Saved,
    Deleted(bool),
}
#[derive(Clone)]
enum Action {
    Shift(i32),
    /// Another month, whatever period shows.
    ShiftMonth(i32),
    Today,
    Mode(Mode),
    Day(NaiveDate),
    Show(NaiveDate),
    New,
    NewOn(NaiveDate),
    /// A range dragged out in the hour grid: a new event, or an event's new
    /// time, by index.
    Dragged(Option<usize>, [(NaiveDate, u16); 2]),
    Reminders,
    Open(usize),
    AllDay,
    Save,
    Cancel,
    /// Cancel, unless something was typed.
    Close,
    Delete,
    ConfirmDelete,
    Remove(usize),
    Refresh,
    AddAlarm(i32),
    RemoveAlarm(usize),
    Search,
    ClearSearch,
    ToggleSearch,
    ToggleSource,
}
#[derive(Clone)]
struct Draft {
    original: Option<CalendarEvent>,
    values: [String; 7],
    all_day: bool,
    alarms: Vec<CalendarAlarm>,
    /// Where it was when the editor opened, which the editor sits beside.
    at: (NaiveDate, u16),
    /// The fields as they were then.
    opened: [String; 7],
}
// title, start date, start time, last date, end time, location, description.
// Advanced metadata is preserved, not silently cleared.
impl Draft {
    fn new(day: NaiveDate) -> Self {
        Self::over([(day, 9 * 60), (day, 10 * 60)])
    }
    fn over(range: [(NaiveDate, u16); 2]) -> Self {
        let mut d = Self {
            original: None,
            values: Default::default(),
            all_day: false,
            alarms: vec![],
            at: range[0],
            opened: Default::default(),
        };
        d.move_to(range);
        d.opened = d.values.clone();
        d
    }
    /// Midnight at the end of a day is the next day's 00:00.
    fn move_to(&mut self, range: [(NaiveDate, u16); 2]) {
        for (i, (day, minute)) in range.into_iter().enumerate() {
            let day = day + Duration::days(i64::from(minute / 1440));
            self.values[1 + i * 2] = day.to_string();
            self.values[2 + i * 2] = format!("{:02}:{:02}", minute / 60 % 24, minute % 60);
        }
    }
    /// Nothing would be lost by closing it.
    fn untouched(&self) -> bool {
        let old = self.original.as_ref();
        self.values == self.opened
            && self.all_day == old.is_some_and(|e| e.all_day)
            && self.alarms == old.map_or(vec![], |e| e.alarms.clone())
    }
    fn event(e: CalendarEvent) -> Self {
        let mut d = Self::new(event_day(&e));
        let end = e.dtend.unwrap_or(
            e.dtstart
                + if e.all_day {
                    Duration::days(1)
                } else {
                    Duration::hours(1)
                },
        );
        d.values[0] = e.summary.clone();
        if e.all_day {
            // Times wait, in case it becomes a timed event.
            d.values[3] = (end.date_naive() - Duration::days(1))
                .max(event_day(&e))
                .to_string();
        } else {
            let local = |t: DateTime<Utc>| {
                let t = t.with_timezone(&Local);
                (t.date_naive(), (t.hour() * 60 + t.minute()) as u16)
            };
            d.at = local(e.dtstart);
            d.move_to([d.at, local(end)]);
        }
        d.values[5] = e.location.clone().unwrap_or_default();
        d.values[6] = e.description.clone().unwrap_or_default();
        d.opened = d.values.clone();
        d.all_day = e.all_day;
        d.alarms = e.alarms.clone();
        d.original = Some(e);
        d
    }
    fn request(&self, path: &str) -> Result<CalendarWriteRequest, String> {
        if self.values[0].trim().is_empty() {
            return Err("Give the event a title.".into());
        }
        if self
            .original
            .as_ref()
            .is_some_and(|e| e.rrule.is_some() || e.recurrence_id.is_some())
        {
            return Err("Recurring events are read-only in this first native slice. Edit the series in the reference app.".into());
        }
        let start = bound(&self.values[1], &self.values[2], self.all_day)?;
        let mut end = bound(&self.values[3], &self.values[4], self.all_day)?;
        if self.all_day {
            // Stored as the day after the last.
            end += Duration::days(1);
        }
        if end <= start {
            return Err("The event must end after it starts.".into());
        }
        let old = self.original.as_ref();
        Ok(CalendarWriteRequest {
            uid: old.map(|e| e.uid.clone()),
            summary: self.values[0].trim().into(),
            description: nonempty(&self.values[6]),
            location: nonempty(&self.values[5]),
            dtstart: start,
            dtend: Some(end),
            all_day: self.all_day,
            rrule: old.and_then(|e| e.rrule.clone()),
            calendar_path: Some(old.map_or(path, |e| &e.calendar_path).into()),
            note_path: old.and_then(|e| e.note_path.clone()),
            alarms: self.alarms.clone(),
        })
    }
}
fn recurring(d: &Draft) -> bool {
    d.original
        .as_ref()
        .is_some_and(|e| e.rrule.is_some() || e.recurrence_id.is_some())
}
fn search_matches(s: &State, e: &CalendarEvent) -> bool {
    let start = match s.mode {
        Mode::Month => grid(s.day),
        Mode::Week => week(s.day),
        Mode::Day => s.day,
    };
    let days = match s.mode {
        Mode::Month => 42,
        Mode::Week => 7,
        Mode::Day => 1,
    };
    (0..days).any(|i| on_day(e, start + Duration::days(i)))
        && [
            &e.summary,
            e.location.as_deref().unwrap_or(""),
            e.description.as_deref().unwrap_or(""),
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(&s.search))
}
fn nonempty(s: &str) -> Option<String> {
    if s.is_empty() { None } else { Some(s.into()) }
}
fn bound(day: &str, time: &str, all_day: bool) -> Result<DateTime<Utc>, String> {
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|_| "Use dates in YYYY-MM-DD format.".to_string())?;
    if all_day {
        return Ok(date.and_hms_opt(0, 0, 0).unwrap().and_utc());
    }
    let dt = NaiveDateTime::parse_from_str(&format!("{day} {time}"), "%Y-%m-%d %H:%M")
        .map_err(|_| "Use time in 24-hour HH:MM format.".to_string())?;
    Local.from_local_datetime(&dt).single().map(|t| t.with_timezone(&Utc)).ok_or_else(||"This local time is ambiguous or does not exist due to daylight saving. Choose another time.".into())
}
fn event_day(e: &CalendarEvent) -> NaiveDate {
    if e.all_day {
        e.dtstart.date_naive()
    } else {
        e.dtstart.with_timezone(&Local).date_naive()
    }
}
/// First and last day an event touches. Midnight ends the day before.
fn span(e: &CalendarEvent) -> (NaiveDate, NaiveDate) {
    days(e.dtstart, e.dtend, e.all_day)
}
fn days(start: DateTime<Utc>, end: Option<DateTime<Utc>>, all_day: bool) -> (NaiveDate, NaiveDate) {
    let day = |t: DateTime<Utc>| {
        if all_day {
            t.date_naive()
        } else {
            t.with_timezone(&Local).date_naive()
        }
    };
    let first = day(start);
    (
        first,
        day(end.unwrap_or(start) - Duration::nanoseconds(1)).max(first),
    )
}
fn on_day(e: &CalendarEvent, day: NaiveDate) -> bool {
    let (first, last) = span(e);
    (first..=last).contains(&day)
}
fn week(day: NaiveDate) -> NaiveDate {
    day - Duration::days(day.weekday().num_days_from_sunday() as i64)
}
fn grid(day: NaiveDate) -> NaiveDate {
    week(day.with_day(1).unwrap())
}
fn shift(day: NaiveDate, mode: Mode, n: i32) -> NaiveDate {
    match mode {
        Mode::Day => day + Duration::days(n as i64),
        Mode::Week => day + Duration::days(n as i64 * 7),
        Mode::Month => {
            let months = day.year() * 12 + day.month0() as i32 + n;
            let first =
                NaiveDate::from_ymd_opt(months.div_euclid(12), months.rem_euclid(12) as u32 + 1, 1)
                    .unwrap();
            let next = if first.month() == 12 {
                NaiveDate::from_ymd_opt(first.year() + 1, 1, 1).unwrap()
            } else {
                first.with_month(first.month() + 1).unwrap()
            };
            first
                .with_day(day.day().min((next - Duration::days(1)).day()))
                .unwrap()
        }
    }
}
/// Regions that stay while their contents are redrawn. The calendars stay
/// whole, so a pick moves within them instead of rebuilding the view.
#[derive(Clone, Copy)]
struct Slots {
    tools: Entity,
    picker: Entity,
    agenda: Entity,
    head: Entity,
    month: Entity,
    hours: Entity,
    body: Entity,
    /// The event editor, floating over the calendar.
    card: Entity,
}
#[derive(Clone, Copy)]
struct Months {
    picker: rndr_ui::MonthHandle,
    view: rndr_ui::MonthHandle,
    hours: rndr_ui::HourHandle,
}
struct State {
    root: Entity,
    slots: Option<Slots>,
    months: Option<Months>,
    /// What the hour grid shows as now, while it shows.
    minute: Option<NaiveDateTime>,
    /// How the calendars show the event being edited.
    preview: Option<rndr_ui::CalendarItem>,
    all_day: Option<Entity>,
    main: Entity,
    mode: Mode,
    day: NaiveDate,
    events: Vec<CalendarEvent>,
    path: String,
    draft: Option<Draft>,
    fields: Vec<Entity>,
    actions: HashMap<u64, Action>,
    queue: Vec<Command>,
    read: Option<u64>,
    mutation: Option<u64>,
    started: bool,
    redraw: bool,
    message: String,
    uncertain: bool,
    confirm: bool,
    narrow: bool,
    search: String,
    search_input: String,
    search_field: Option<Entity>,
    show_search: bool,
    show_source: bool,
}
impl State {
    fn enqueue(&mut self, kind: Kind) -> u64 {
        let serial = next();
        self.queue.push(Command { serial, kind });
        serial
    }
    fn refresh(&mut self) {
        // Every period lies in its month's grid, which the sidebar also marks.
        let start = grid(self.day);
        // Include UTC all-day bounds as well as local timed bounds, including DST.
        let from = (start - Duration::days(1))
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        let to = (start + Duration::days(43))
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        self.read = Some(self.enqueue(Kind::List(CalendarListQuery {
            from: Some(from),
            to: Some(to),
            path: Some(self.path.clone()),
        })));
        self.redraw = true;
    }
}
/// Calendar is a sidebar (mini month, agenda, tools) beside the period view,
/// like Notes and Code. Both panes are stable; only their contents re-render.
pub fn mount(w: &mut World, parent: Entity) {
    let root = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::row()
    },));
    set_parent(w, root, parent);
    let sidebar = w.spawn((Layout {
        width: Size::Px(288.),
        height: Size::Fill,
        gap: 4.,
        ..Layout::column()
    },));
    set_parent(w, sidebar, root);
    crate::native_style::navigation_frame(w, sidebar);
    let main = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        min_width: 0.,
        ..Layout::column()
    },));
    set_parent(w, main, root);
    crate::ui::chrome::frame_body(w, main);
    let slots = view::slots(w, sidebar, main);
    w.insert_resource(State {
        root,
        slots: Some(slots),
        months: None,
        minute: None,
        preview: None,
        all_day: None,
        main,
        mode: Mode::Month,
        day: Local::now().date_naive(),
        events: vec![],
        path: "calendar/personal.ics".into(),
        draft: None,
        fields: vec![],
        actions: HashMap::new(),
        queue: vec![],
        read: None,
        mutation: None,
        started: false,
        redraw: true,
        message: String::new(),
        uncertain: false,
        confirm: false,
        narrow: false,
        search: String::new(),
        search_input: String::new(),
        search_field: None,
        show_search: false,
        show_source: false,
    });
}
pub fn activate(w: &mut World) {
    if let Some(s) = w.resource_mut::<State>() {
        if !s.started {
            s.started = true;
            s.refresh();
        }
    }
}
fn capture(w: &World, s: &mut State) {
    if let Some(l) = s.search_field.and_then(|e| w.get::<Label>(e)) {
        s.search_input = l.text.clone();
    }
    if let Some(d) = &mut s.draft {
        for (i, e) in s.fields.iter().enumerate() {
            if let Some(l) = w.get::<Label>(*e) {
                d.values[i] = l.text.clone();
            }
        }
    }
}
pub fn can_deactivate(w: &World) -> bool {
    w.resource::<State>().is_none_or(|s| {
        s.fields
            .iter()
            .chain(s.search_field.iter())
            .all(|e| !w.has::<ImePreview>(*e))
    })
}
/// Days and events picked in any of the calendars.
fn picked(w: &mut World) {
    let Some(months) = w.resource::<State>().and_then(|s| s.months) else {
        return;
    };
    let picks: Vec<_> = events::<rndr_ui::CalendarPicked>(w)
        .iter()
        .filter(|p| [months.picker.root, months.view.root, months.hours.root].contains(&p.control))
        .map(|p| p.pick)
        .collect();
    for pick in picks {
        run(
            w,
            match pick {
                rndr_ui::CalendarPick::Day(d) => Action::Day(view::naive(d)),
                rndr_ui::CalendarPick::More(d) => Action::Show(view::naive(d)),
                rndr_ui::CalendarPick::Event(i) => Action::Open(i as usize),
            },
        );
    }
    let drags: Vec<_> = events::<rndr_ui::CalendarDragged>(w)
        .iter()
        .filter(|d| d.control == months.hours.root)
        .copied()
        .collect();
    for d in drags {
        let range = [
            (view::naive(d.first), d.minutes[0]),
            (view::naive(d.last), d.minutes[1]),
        ];
        run(w, Action::Dragged(d.event.map(|i| i as usize), range));
    }
    let toggle = w.resource::<State>().and_then(|s| s.all_day);
    let toggled = |e: &rndr_ui::SwitchChanged| Some(e.entity) == toggle;
    if events::<rndr_ui::SwitchChanged>(w).iter().any(toggled) {
        run(w, Action::AllDay);
    }
    let fields = w.resource::<State>().map(|s| s.fields.clone());
    let entered = |e: &Submitted| fields.as_ref().is_some_and(|f| f.contains(&e.entity));
    if events::<Submitted>(w).iter().any(entered) {
        run(w, Action::Save);
    }
}
/// Escape in one of the editor's fields, which would keep the key.
fn field_key(w: &mut World, _: Entity, key: &KeyEvent) -> bool {
    let escape = key.logical == LogicalKey::Named(NamedKey::Escape);
    if escape && !key.released && can_deactivate(w) {
        run(w, Action::Close);
    }
    escape
}
/// Escape anywhere else closes the editor too.
fn dismiss(w: &mut World) {
    let open = w
        .resource::<State>()
        .is_some_and(|s| s.draft.is_some() && s.mutation.is_none());
    let escape = |k: &KeyEvent| !k.released && k.logical == LogicalKey::Named(NamedKey::Escape);
    if open
        && crate::surfaces::active(w) == crate::surfaces::SurfaceId::Calendar
        && can_deactivate(w)
        && !crate::menus::is_open(w)
        && w.resource::<Input>()
            .is_some_and(|i| i.keys.iter().any(escape))
    {
        run(w, Action::Close);
    }
}
pub fn sync(w: &mut World) {
    picked(w);
    dismiss(w);
    let can_render = can_deactivate(w);
    let Some(mut s) = w
        .resource_mut::<State>()
        .map(|s| std::mem::replace(s, empty_state(s.root)))
    else {
        return;
    };
    capture(w, &mut s);
    let narrow = w.resource::<Viewport>().is_some_and(|v| v.width < 1000.);
    if narrow != s.narrow {
        s.narrow = narrow;
        s.redraw = true;
    }
    if s.redraw && can_render && !crate::menus::is_open(w) {
        view::render(w, &mut s);
        s.redraw = false;
    }
    view::tick(w, &mut s);
    view::follow(w, &mut s);
    w.insert_resource(s);
}
// Only used while the real state is temporarily borrowed out for UI building.
fn empty_state(root: Entity) -> State {
    State {
        root,
        slots: None,
        months: None,
        minute: None,
        preview: None,
        all_day: None,
        main: root,
        mode: Mode::Month,
        day: Local::now().date_naive(),
        events: vec![],
        path: String::new(),
        draft: None,
        fields: vec![],
        actions: HashMap::new(),
        queue: vec![],
        read: None,
        mutation: None,
        started: false,
        redraw: false,
        message: String::new(),
        uncertain: false,
        confirm: false,
        narrow: false,
        search: String::new(),
        search_input: String::new(),
        search_field: None,
        show_search: false,
        show_source: false,
    }
}
pub fn action(w: &mut World, host: &HostIntent) -> bool {
    let HostIntent::Command(id) = host else {
        return false;
    };
    let Some(a) = w
        .resource::<State>()
        .and_then(|s| s.actions.get(id))
        .cloned()
    else {
        return false;
    };
    if !can_deactivate(w) {
        return true;
    }
    let root = w.resource::<State>().unwrap().root;
    let mut s = std::mem::replace(w.resource_mut::<State>().unwrap(), empty_state(root));
    capture(w, &mut s);
    if matches!(a, Action::Reminders) {
        let menu = reminder_menu(&s);
        let anchor = s.slots.map_or(s.main, |slots| slots.card);
        let at = w
            .resource::<Input>()
            .map_or([0.; 2], |i| i.pointer.position);
        w.insert_resource(s);
        crate::menus::open_at(w, anchor, at, menu);
        return true;
    }
    // Anything but the editor's own controls closes it first.
    let editing = matches!(
        a,
        Action::AllDay
            | Action::Save
            | Action::Cancel
            | Action::Delete
            | Action::ConfirmDelete
            | Action::AddAlarm(_)
            | Action::RemoveAlarm(_)
            | Action::Refresh
    );
    if s.mutation.is_some() {
        if matches!(a, Action::Dragged(..)) {
            s.message = "Still saving the last change. Try again in a moment.".into();
        }
        s.redraw = true;
    } else if !editing
        && s.draft.is_some()
        && (s.uncertain || !s.draft.as_ref().unwrap().untouched())
    {
        if !s.uncertain {
            s.message = "Save or cancel this event first.".into();
        }
        s.redraw = true;
    } else {
        if !editing && s.draft.take().is_some() {
            s.confirm = false;
            s.message.clear();
        }
        match a {
            Action::Shift(n) if s.draft.is_none() => {
                s.day = shift(s.day, s.mode, n);
                s.refresh();
            }
            Action::Today if s.draft.is_none() => {
                s.day = Local::now().date_naive();
                s.refresh();
            }
            Action::Mode(m) if s.draft.is_none() => {
                s.mode = m;
                s.refresh();
            }
            Action::ShiftMonth(n) if s.draft.is_none() => {
                s.day = shift(s.day, Mode::Month, n);
                s.refresh();
            }
            Action::Day(d) if s.draft.is_none() => {
                let loaded = grid(s.day) == grid(d);
                s.day = d;
                if !loaded {
                    s.refresh();
                }
            }
            Action::Show(d) if s.draft.is_none() => {
                (s.day, s.mode) = (d, Mode::Day);
                s.refresh();
            }
            Action::Refresh => {
                s.refresh();
            }
            Action::ToggleSearch if s.draft.is_none() => {
                s.show_search = !s.show_search;
            }
            Action::ToggleSource if s.draft.is_none() => {
                s.show_source = !s.show_source;
            }
            Action::Search if s.draft.is_none() => {
                s.search = s.search_input.trim().to_lowercase();
            }
            Action::ClearSearch if s.draft.is_none() => {
                s.search.clear();
                s.search_input.clear();
                s.search_field = None;
            }
            Action::AddAlarm(minutes) if !s.uncertain => {
                if let Some(d) = &mut s.draft {
                    if !recurring(d)
                        && minutes > 0
                        && !d.alarms.iter().any(|a| a.trigger_minutes_before == minutes)
                    {
                        d.alarms.push(CalendarAlarm {
                            trigger_minutes_before: minutes,
                            action: "display".into(),
                        });
                        d.alarms.sort_by_key(|a| a.trigger_minutes_before);
                    }
                }
            }
            Action::RemoveAlarm(index) if !s.uncertain => {
                if let Some(d) = &mut s.draft {
                    if !recurring(d) && index < d.alarms.len() {
                        d.alarms.remove(index);
                    }
                }
            }
            Action::Dragged(None, range) => {
                s.draft = Some(Draft::over(range));
                s.message.clear();
            }
            Action::Dragged(Some(i), range) => {
                if let Some(e) = s.events.get(i).filter(|e| !repeats(e)) {
                    let mut d = Draft::event(e.clone());
                    d.move_to(range);
                    match d.request(&s.path) {
                        Ok(r) => {
                            // Shown at once; a failure loads what was kept.
                            (s.events[i].dtstart, s.events[i].dtend) = (r.dtstart, r.dtend);
                            s.read = None;
                            s.mutation = Some(s.enqueue(Kind::Save(Box::new(r))));
                            s.message.clear();
                        }
                        Err(e) => s.message = e,
                    }
                }
            }
            Action::New | Action::NewOn(_) if s.draft.is_none() => {
                let day = match a {
                    Action::NewOn(day) => day,
                    _ => s.day,
                };
                s.draft = Some(Draft::new(day));
                s.message.clear();
                s.uncertain = false;
            }
            Action::Open(i) if s.draft.is_none() => {
                if let Some(e) = s.events.get(i) {
                    s.draft = Some(Draft::event(e.clone()));
                    s.message.clear();
                    s.uncertain = false;
                }
            }
            Action::Cancel => {
                s.draft = None;
                s.confirm = false;
                s.uncertain = false;
                s.message.clear();
            }
            Action::AllDay => {
                s.fields.clear();
                if let Some(d) = &mut s.draft {
                    d.all_day = !d.all_day;
                }
            }
            Action::Save if !s.uncertain => {
                if let Some(d) = &s.draft {
                    match d.request(&s.path) {
                        Ok(r) => {
                            s.read = None;
                            s.mutation = Some(s.enqueue(Kind::Save(Box::new(r))));
                            s.message = "Saving…".into();
                        }
                        Err(e) => s.message = e,
                    }
                }
            }
            Action::Delete if !s.uncertain => {
                s.confirm = true;
            }
            Action::ConfirmDelete if s.confirm && !s.uncertain => {
                if let Some(e) = s
                    .draft
                    .as_ref()
                    .and_then(|d| d.original.as_ref())
                    .filter(|e| e.rrule.is_none() && e.recurrence_id.is_none())
                {
                    let (uid, path) = (e.uid.clone(), e.calendar_path.clone());
                    s.read = None;
                    s.mutation = Some(s.enqueue(Kind::Delete(uid, path)));
                    s.message = "Deleting…".into();
                }
            }
            Action::Remove(i) if s.draft.is_none() => {
                if let Some(e) = s.events.get(i).filter(|e| !repeats(e)) {
                    let (uid, path) = (e.uid.clone(), e.calendar_path.clone());
                    s.read = None;
                    s.mutation = Some(s.enqueue(Kind::Delete(uid, path)));
                    s.message = "Deleting…".into();
                }
            }
            _ => {}
        }
        s.redraw = true;
    }
    w.insert_resource(s);
    true
}
fn run(w: &mut World, a: Action) {
    let id = next();
    w.resource_mut::<State>().unwrap().actions.insert(id, a);
    action(w, &HostIntent::Command(id));
}
fn repeats(e: &CalendarEvent) -> bool {
    e.rrule.is_some() || e.recurrence_id.is_some()
}
fn event_menu(w: &mut World, e: &CalendarEvent) -> Menu {
    let (uid, start) = (e.uid.clone(), e.dtstart);
    // Found again when picked: a refresh may have moved it meanwhile.
    let on = move |make: fn(usize) -> Action| {
        let uid = uid.clone();
        move |w: &mut World| {
            let s = w.resource::<State>().unwrap();
            let found = |e: &CalendarEvent| e.uid == uid && e.dtstart == start;
            if let Some(i) = s.events.iter().position(found) {
                run(w, make(i));
            }
        }
    };
    let s = w.resource::<State>().unwrap();
    let free = s.mutation.is_none();
    let (remove, question) = (on(Action::Remove), format!("Delete “{}”?", e.summary));
    Menu::default()
        .item("Open", on(Action::Open))
        .enabled(free)
        .separator()
        .item("Delete event…", move |w| {
            crate::menus::confirm(w, question, "Delete event", remove);
        })
        .enabled(free && !repeats(e))
        .danger()
}
fn reminder_menu(s: &State) -> Menu {
    let mut menu = Menu::default();
    let Some(d) = &s.draft else {
        return menu;
    };
    for (name, minutes) in [
        ("5 minutes before", 5),
        ("15 minutes before", 15),
        ("30 minutes before", 30),
        ("1 hour before", 60),
        ("1 day before", 1440),
        ("2 days before", 2880),
        ("1 week before", 10080),
    ] {
        if !d.alarms.iter().any(|a| a.trigger_minutes_before == minutes) {
            menu = menu.item(name, move |w| run(w, Action::AddAlarm(minutes)));
        }
    }
    menu
}
/// `minute` is the time under the pointer, in the hour grid.
fn day_menu(w: &mut World, day: NaiveDate, minute: Option<u16>) -> Menu {
    let s = w.resource::<State>().unwrap();
    let free = s.mutation.is_none();
    let new = match minute {
        Some(m) => Action::Dragged(None, [(day, m), (day, (m + 60).min(1440))]),
        None => Action::NewOn(day),
    };
    Menu::default()
        .item("New event", move |w| run(w, new))
        .enabled(free)
        .item("Show day", move |w| run(w, Action::Show(day)))
        .enabled(free)
}
pub fn take_commands(w: &mut World) -> Vec<Command> {
    w.resource_mut::<State>()
        .map(|s| std::mem::take(&mut s.queue))
        .unwrap_or_default()
}
pub async fn execute(client: &MedousaClient, command: Command) -> Update {
    let result = match &command.kind {
        Kind::List(q) => client.calendar().list_events(q).await.map(Response::Listed),
        Kind::Save(r) => {
            if let Some(uid) = &r.uid {
                client.calendar().update_event(uid, r).await
            } else {
                client.calendar().create_event(r).await
            }
        }
        .map(|_| Response::Saved),
        Kind::Delete(uid, path) => client
            .calendar()
            .delete_event(
                uid,
                &medousa_types::CalendarExportQuery {
                    path: Some(path.clone()),
                },
            )
            .await
            .map(|r| Response::Deleted(r.deleted)),
    }
    .map_err(|e| e.to_string());
    Update { command, result }
}
pub fn apply(w: &mut World, u: Update) {
    let Some(mut s) = w
        .resource_mut::<State>()
        .map(|s| std::mem::replace(s, empty_state(s.root)))
    else {
        return;
    };
    capture(w, &mut s);
    let reading = matches!(u.command.kind, Kind::List(_));
    if (if reading { s.read } else { s.mutation }) != Some(u.command.serial) {
        w.insert_resource(s);
        return;
    }
    if reading {
        s.read = None;
    } else {
        s.mutation = None;
    }
    match u.result {
        Ok(Response::Listed(r)) => {
            s.events = r.events;
            s.events.sort_by_key(|e| e.dtstart);
            s.path = r.calendar_path;
        }
        Ok(Response::Saved) | Ok(Response::Deleted(true)) => {
            // The calendar shows the result.
            s.draft = None;
            s.confirm = false;
            s.uncertain = false;
            s.message.clear();
            s.refresh();
        }
        Ok(Response::Deleted(false)) => {
            s.message = "Event was not deleted. Refresh to inspect the current calendar.".into();
        }
        Err(e) => {
            s.message = if reading {
                format!("Calendar could not be loaded: {e}")
            } else {
                s.uncertain = s.draft.is_some();
                let next = if s.uncertain {
                    "Draft retained; close and refresh"
                } else {
                    "Refresh"
                };
                format!(
                    "Could not confirm the change: {e}. It may have reached the daemon. {next} to inspect before trying again."
                )
            };
            if !reading && s.draft.is_none() {
                s.refresh();
            }
        }
    }
    s.redraw = true;
    w.insert_resource(s);
}
#[cfg(test)]
#[path = "calendar_tests.rs"]
mod tests;
