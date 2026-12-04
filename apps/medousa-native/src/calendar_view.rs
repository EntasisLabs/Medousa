use super::*;
use crate::native_style as visual;
use rndr_ui::{
    CalendarDate, CalendarItem, CalendarPick, HourGrid, HourProps, MonthPicker, MonthProps,
    MonthView, Switch, Typography, UiId,
    controls::{self, ButtonProps},
    text,
};
/// Stable regions of the sidebar and main pane, top to bottom.
pub(super) fn slots(w: &mut World, side: Entity, main: Entity) -> Slots {
    let mut region = |parent, height, gap| {
        panel(
            w,
            parent,
            Layout {
                width: Size::Fill,
                height,
                gap,
                ..Layout::column()
            },
        )
    };
    let mut slots = Slots {
        tools: region(side, Size::Hug, 4.),
        picker: region(side, Size::Hug, 0.),
        agenda: region(side, Size::Fill, 4.),
        head: region(main, Size::Hug, 8.),
        month: region(main, Size::Fill, 0.),
        hours: region(main, Size::Fill, 0.),
        body: region(main, Size::Fill, 8.),
        card: main,
    };
    slots.card = panel(
        w,
        main,
        Layout {
            width: Size::Px(CARD),
            height: Size::Hug,
            padding: 14.,
            gap: 8.,
            ..Layout::column()
        },
    );
    w.insert(slots.card, Absolute::default());
    w.insert(slots.card, Scroll::default());
    w.insert(slots.card, Hidden);
    visual::surface(w, slots.card, visual::Surface::Floating);
    // Glass would let the events under a form show through its text.
    w.remove::<crate::shell_appearance::FloatingSurface>(slots.card);
    w.insert(
        slots.card,
        rndr_ui::SurfaceAppearance::Solid(rndr_ui::Token::Overlay.into()),
    );
    slots
}
/// Width of the event editor, and its distance from what it sits beside.
const CARD: f32 = 340.;
const BESIDE: f32 = 8.;
/// The event being edited, when its dates make sense.
const NEW: u64 = u64::MAX;
fn preview(s: &State) -> Option<CalendarItem> {
    let d = s.draft.as_ref()?;
    let id = match &d.original {
        Some(old) => {
            s.events
                .iter()
                .position(|e| e.uid == old.uid && e.dtstart == old.dtstart)? as u64
        }
        None => NEW,
    };
    let mut named = d.clone();
    if named.values[0].trim().is_empty() {
        named.values[0] = "New event".into();
    }
    // The times alone decide what shows, not whether it may be saved.
    named.original = None;
    let r = named.request("").ok()?;
    let mut e = item(id, &r.summary, r.dtstart, r.dtend, r.all_day);
    e.fixed = true;
    Some(e)
}
pub(super) fn date(day: NaiveDate) -> CalendarDate {
    CalendarDate::new(day.year(), day.month(), day.day()).expect("a year the calendar shows")
}
pub(super) fn naive(date: CalendarDate) -> NaiveDate {
    let (year, month, day) = date.ymd();
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}
fn item(
    id: u64,
    title: &str,
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
    all_day: bool,
) -> CalendarItem {
    let (first, last) = days(start, end, all_day);
    let (from, end) = (
        start.with_timezone(&Local).naive_local(),
        end.unwrap_or(start).with_timezone(&Local).naive_local(),
    );
    CalendarItem {
        id,
        title: title.into(),
        time: from.format("%H:%M").to_string(),
        first: date(first),
        last: date(last),
        minutes: (!all_day).then(|| {
            let end = if end.date() > last { 1440 } else { minute(end) };
            [minute(from), end]
        }),
        fixed: false,
    }
}
fn items(s: &State) -> Vec<CalendarItem> {
    let mut items: Vec<_> = s
        .events
        .iter()
        .enumerate()
        .map(|(i, e)| CalendarItem {
            fixed: repeats(e),
            ..item(i as u64, &e.summary, e.dtstart, e.dtend, e.all_day)
        })
        .collect();
    if let Some(edited) = preview(s) {
        match items.iter_mut().find(|e| e.id == edited.id) {
            Some(e) => *e = edited,
            None => items.push(edited),
        }
    }
    items
}
fn minute(at: NaiveDateTime) -> u16 {
    (at.hour() * 60 + at.minute()) as u16
}
/// The sidebar's month, the main one and the hour grid, in place.
fn calendars(w: &mut World, s: &mut State, slots: Slots) {
    let props = MonthProps {
        selected: Some(date(s.day)),
        today: Some(date(clock().date())),
        ..MonthProps::new("Choose a day", date(s.day))
    };
    let start = grid(s.day);
    let busy: Vec<_> = (0..42)
        .map(|i| start + Duration::days(i))
        .filter(|day| s.events.iter().any(|e| on_day(e, *day)))
        .map(date)
        .collect();
    let picker = MonthPicker::mount(w, slots.picker, UiId(1), props.clone(), &busy).unwrap();
    let label = s.day.format("%B %Y").to_string();
    let props = MonthProps { label, ..props };
    let view = MonthView::mount(w, slots.month, UiId(1), props, &items(s)).unwrap();
    let hours = hours(w, s, slots);
    if s.months.is_none() {
        visual::frosted_sheet(w, view.sheet);
        visual::frosted_sheet(w, hours.sheet);
        for month in [picker, view] {
            attach_menu(w, month.root, move |w, e| month.pick_at(w, e), |_, _| None);
        }
        attach_menu(
            w,
            hours.root,
            move |w, e| hours.pick_at(w, e),
            move |w, at| Some(hours.time_at(w, at)?.1),
        );
    }
    s.preview = preview(s);
    s.months = Some(Months {
        picker,
        view,
        hours,
    });
}
fn hours(w: &mut World, s: &State, slots: Slots) -> rndr_ui::HourHandle {
    let (first, days) = match s.mode {
        Mode::Day => (s.day, 1),
        _ => (week(s.day), 7),
    };
    let now = clock();
    let props = HourProps {
        selected: Some(date(s.day)),
        now: Some((date(now.date()), minute(now))),
        editable: true,
        ..HourProps::new("Hours", date(first), days)
    };
    HourGrid::mount(w, slots.hours, UiId(1), props, &items(s)).unwrap()
}
/// Keep the current time moving while the hour grid shows.
pub(super) fn tick(w: &mut World, s: &mut State) {
    let Some(slots) = s.slots.filter(|slots| !w.has::<Hidden>(slots.hours)) else {
        s.minute = None;
        return;
    };
    let now = clock();
    let minute = now
        .with_second(0)
        .and_then(|t| t.with_nanosecond(0))
        .unwrap_or(now);
    if s.minute == Some(minute) {
        return;
    }
    s.minute = Some(minute);
    hours(w, s, slots);
    let left = std::time::Duration::from_secs(u64::from(60 - now.second().min(59)));
    after(w, left, Minute).detach();
}
/// Keep the editor beside its event, and the calendars showing what it says.
pub(super) fn follow(w: &mut World, s: &mut State) {
    let (Some(slots), Some(months), Some(d)) = (s.slots, s.months, &s.draft) else {
        return;
    };
    let (day, minute) = d.at;
    let shown = [
        (slots.month, months.view.day(w, date(day))),
        (slots.hours, months.hours.day(w, date(day))),
    ];
    let cell = shown
        .into_iter()
        .find(|(region, _)| !w.has::<Hidden>(*region))
        .and_then(|(region, cell)| {
            let r = *w.get::<Rect>(cell.ok()??)?;
            let timed = region == slots.hours && !d.all_day;
            let down = if timed {
                r.h * f32::from(minute) / 1440.
            } else {
                0.
            };
            Some((
                r,
                if timed || region == slots.month {
                    r.y + down
                } else {
                    f32::MIN
                },
            ))
        });
    if let (Some(main), Some(card)) = (
        w.get::<Rect>(s.main).copied(),
        w.get::<Rect>(slots.card).copied(),
    ) {
        let end = main.x + main.w - CARD - BESIDE;
        let (x, y) = match cell {
            Some((r, y)) if r.x + r.w + BESIDE <= end => (r.x + r.w + BESIDE, y),
            Some((r, y)) if r.x - CARD - BESIDE >= main.x => (r.x - CARD - BESIDE, y),
            Some((_, y)) => (end, y),
            None => (main.x + (main.w - CARD) / 2., main.y + 120.),
        };
        let lowest = (main.h - card.h - BESIDE).max(BESIDE);
        let at = Absolute {
            left: Some((x - main.x).max(BESIDE).round()),
            top: Some((y - main.y).clamp(BESIDE, lowest).round()),
            ..Default::default()
        };
        if w.get::<Absolute>(slots.card) != Some(&at) {
            w.insert(slots.card, at);
            frame_wake(w).wake();
        }
        w.insert(slots.card, MaxSize::height(main.h - 2. * BESIDE));
    }
    if preview(s) != s.preview {
        calendars(w, s, slots);
    }
}
/// What the day or event under the pointer offers.
fn attach_menu(
    w: &mut World,
    root: Entity,
    pick_at: impl Fn(&World, Entity) -> Option<CalendarPick> + Send + Sync + 'static,
    time_at: impl Fn(&World, [f32; 2]) -> Option<u16> + Send + Sync + 'static,
) {
    crate::menus::attach(w, root, move |w| {
        let at = w.resource::<Input>().map(|i| i.pointer.position);
        let under = at.and_then(|[x, y]| hit_test(w, x, y));
        match under.and_then(|e| pick_at(w, e)) {
            Some(CalendarPick::Day(d) | CalendarPick::More(d)) => {
                let minute = at.and_then(|at| time_at(w, at));
                day_menu(w, naive(d), minute)
            }
            Some(CalendarPick::Event(i)) => {
                let events = &w.resource::<State>().unwrap().events;
                match events.get(i as usize).cloned() {
                    Some(e) => event_menu(w, &e),
                    None => Menu::default(),
                }
            }
            None => Menu::default(),
        }
    });
}
fn panel(w: &mut World, p: Entity, l: Layout) -> Entity {
    let e = w.spawn((l,));
    set_parent(w, e, p);
    e
}
fn col(w: &mut World, p: Entity) -> Entity {
    panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 8.,
            ..Layout::column()
        },
    )
}
fn row(w: &mut World, p: Entity) -> Entity {
    let e = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 6.,
            ..Layout::row()
        },
    );
    w.insert(e, Wrap { line_gap: 6. });
    e
}
fn label(w: &mut World, p: Entity, value: &str, kind: Typography) {
    let e = text(w, p, value, kind).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
}
fn button(w: &mut World, p: Entity, s: &mut State, name: &str, a: Action, enabled: bool) {
    let id = next();
    visual::document_action(w, p, id, name, enabled);
    s.actions.insert(id, a);
}
fn time(e: &CalendarEvent) -> String {
    if e.all_day {
        "All day".into()
    } else {
        e.dtstart.with_timezone(&Local).format("%H:%M").to_string()
    }
}
fn attach_event(w: &mut World, row: Entity, e: &CalendarEvent) {
    let e = e.clone();
    crate::menus::attach(w, row, move |w| event_menu(w, &e));
}
/// An event as a row: in the sidebar or search results.
fn event(w: &mut World, p: Entity, s: &mut State, i: usize) {
    let e = &s.events[i];
    let repeats = if repeats(e) { " · repeats" } else { "" };
    let name = format!("{}   {}{repeats}", time(e), e.summary);
    let id = next();
    let mut props = ButtonProps::new(&name, HostIntent::Command(id));
    props.enabled = s.mutation.is_none();
    props.variant = controls::ButtonVariant::Quiet;
    let h = controls::Button::mount(w, p, UiId(id), props).unwrap();
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(30.),
        ..Layout::row()
    };
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    attach_event(w, h.root, &s.events[i]);
    s.actions.insert(id, Action::Open(i));
}
fn tool(w: &mut World, p: Entity, s: &mut State, icon: Icon, name: &str, a: Action, enabled: bool) {
    let id = next();
    visual::icon_action(w, p, id, icon, name, enabled);
    s.actions.insert(id, a);
}
/// A row of controls on one line.
fn bar(w: &mut World, p: Entity) -> Entity {
    let e = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Px(visual::ACTION_SIZE),
            gap: 2.,
            ..Layout::row()
        },
    );
    w.insert(
        e,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    e
}
fn centered(w: &mut World, p: Entity, height: f32) -> Entity {
    let e = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Px(height),
            ..Layout::column()
        },
    );
    w.insert(
        e,
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    );
    e
}
/// The visible period.
fn period(s: &State) -> (NaiveDate, i64) {
    match s.mode {
        Mode::Month => (grid(s.day), 42),
        Mode::Week => (week(s.day), 7),
        Mode::Day => (s.day, 1),
    }
}
/// Medousa-home's calendar rail: tools, a mini month and the agenda for the
/// visible period. Search narrows the agenda as well as the main view.
fn sidebar(w: &mut World, s: &mut State, slots: Slots) {
    let enabled = s.mutation.is_none();
    let p = slots.tools;
    let tools = bar(w, p);
    for (icon, name, a, enabled) in [
        (Icon::Plus, "New event", Action::New, enabled),
        (Icon::RefreshCw, "Refresh", Action::Refresh, true),
        (Icon::Search, "Search", Action::ToggleSearch, enabled),
    ] {
        tool(w, tools, s, icon, name, a, enabled);
    }
    if s.show_search {
        let search_bar = col(w, p);
        s.search_field = Some(field(
            w,
            search_bar,
            "Search title, location, description · current view only",
            &s.search_input,
            false,
            enabled,
        ));
        let search_actions = row(w, search_bar);
        button(w, search_actions, s, "Search", Action::Search, enabled);
        button(
            w,
            search_actions,
            s,
            "Clear search",
            Action::ClearSearch,
            enabled,
        );
    }
    let heading = bar(w, p);
    w.insert(
        heading,
        Padding {
            left: 8.,
            ..Default::default()
        },
    );
    let month = s.day.format("%B %Y").to_string();
    let name = text(w, heading, &month, Typography::Emphasis).unwrap();
    w.get_mut::<Layout>(name).unwrap().width = Size::Fill;
    for (icon, name, n) in [
        (Icon::ChevronLeft, "Previous month", -1),
        (Icon::ChevronRight, "Next month", 1),
    ] {
        tool(w, heading, s, icon, name, Action::ShiftMonth(n), enabled);
    }
    let p = slots.agenda;
    let list = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 2.,
            ..Layout::column()
        },
    );
    w.insert(list, Scroll::default());
    let (from, count) = period(s);
    let mut buckets = 0;
    for offset in 0..count {
        let day = from + Duration::days(offset);
        let indices: Vec<_> = s
            .events
            .iter()
            .enumerate()
            // Once each, on the first day it shows.
            .filter(|(_, e)| on_day(e, day) && (offset == 0 || span(e).0 == day))
            .filter(|(_, e)| s.search.is_empty() || search_matches(s, e))
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            continue;
        }
        let heading = panel(
            w,
            list,
            Layout {
                width: Size::Fill,
                height: Size::Px(30.),
                ..Layout::row()
            },
        );
        w.insert(
            heading,
            Padding {
                left: 8.,
                bottom: 4.,
                ..Default::default()
            },
        );
        w.insert(
            heading,
            Align {
                items: Items::End,
                ..Default::default()
            },
        );
        text(
            w,
            heading,
            &day.format("%a, %b %-d").to_string(),
            Typography::Caption,
        )
        .unwrap();
        for i in indices {
            event(w, list, s, i);
        }
        buckets += 1;
        if buckets >= 14 {
            break;
        }
    }
    if buckets == 0 {
        let empty = centered(w, list, 120.);
        text(
            w,
            empty,
            if s.search.is_empty() {
                "No events in this range"
            } else {
                "No events match"
            },
            Typography::Secondary,
        )
        .unwrap();
    }
    let footer = row(w, p);
    button(w, footer, s, "Calendar", Action::ToggleSource, enabled);
    if s.show_source {
        label(w, p, &s.path.clone(), Typography::Caption);
    }
}
fn field(w: &mut World, p: Entity, name: &str, value: &str, multi: bool, enabled: bool) -> Entity {
    label(w, p, name, Typography::Secondary);
    let e = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(if multi { 72. } else { 36. }),
            padding: 8.,
            ..Layout::column()
        },
        Label::new(value),
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    ));
    if enabled {
        w.insert(e, Focusable);
        w.insert(
            e,
            Prompt {
                submit_on_enter: false,
                max_lines: if multi { 3 } else { 1 },
                ..Default::default()
            },
        );
        w.insert(e, Placeholder::new(name));
    }
    set_parent(w, e, p);
    visual::plane(w, e, visual::rail());
    w.insert(e, Radius(5.));
    e
}
fn entry(w: &mut World, p: Entity, s: &mut State, i: usize, name: &str, width: Size, on: bool) {
    let value = s.draft.as_ref().unwrap().values[i].clone();
    let e = crate::settings::kit::input(w, p, name, &value, name, false);
    let layout = w.get_mut::<Layout>(e).unwrap();
    layout.width = width;
    layout.height = Size::Px(if i == 6 { 72. } else { 34. });
    // The same place for the text with and without the caret.
    w.remove::<LabelBox>(e);
    if i == 6 {
        w.remove::<TextField>(e);
        w.insert(
            e,
            Prompt {
                submit_on_enter: false,
                max_lines: 3,
                ..Default::default()
            },
        );
    }
    w.insert(e, visual::SemanticBorder(visual::stroke()));
    w.insert(e, KeyNavigation(field_key));
    if !on {
        w.remove::<TextField>(e);
        w.remove::<Prompt>(e);
        w.remove::<Focusable>(e);
        w.remove::<Placeholder>(e);
    }
    s.fields.push(e);
}
/// The small editor that floats beside an event.
fn editor(w: &mut World, p: Entity, s: &mut State) {
    let d = s.draft.as_ref().unwrap().clone();
    let busy = s.mutation.is_some();
    let on = !busy && !recurring(&d);
    let can = on && !s.uncertain;
    entry(w, p, s, 0, "Event title", Size::Fill, on);
    let line = |w: &mut World, name: &str| {
        let line = bar(w, p);
        w.get_mut::<Layout>(line).unwrap().height = Size::Px(34.);
        w.get_mut::<Layout>(line).unwrap().gap = 6.;
        let name = text(w, line, name, Typography::Secondary).unwrap();
        w.get_mut::<Layout>(name).unwrap().width = Size::Px(58.);
        w.insert(name, LabelBox::CONTENT);
        line
    };
    let all_day = line(w, "All day");
    let h = Switch::mount(w, all_day, UiId(next()), "All day", d.all_day, on).unwrap();
    s.all_day = Some(h.root);
    for (i, name) in [(1, "Starts"), (3, "Ends")] {
        let line = line(w, name);
        entry(w, line, s, i, &format!("{name} on"), Size::Fill, on);
        entry(w, line, s, i + 1, &format!("{name} at"), Size::Px(72.), on);
        if d.all_day {
            w.insert(*s.fields.last().unwrap(), Hidden);
        }
    }
    entry(w, p, s, 5, "Location", Size::Fill, on);
    entry(w, p, s, 6, "Notes", Size::Fill, on);
    let reminders = row(w, p);
    for (i, alarm) in d.alarms.iter().enumerate() {
        let name = format!("{} before ×", ahead(alarm.trigger_minutes_before));
        button(w, reminders, s, &name, Action::RemoveAlarm(i), can);
    }
    if can {
        button(w, reminders, s, "Add reminder", Action::Reminders, can);
    }
    if recurring(&d) {
        label(
            w,
            p,
            "Repeating events are view only here.",
            Typography::Secondary,
        );
    }
    if let Some(path) = d.original.as_ref().and_then(|e| e.note_path.as_ref()) {
        label(w, p, &format!("Linked note: {path}"), Typography::Caption);
    }
    if !s.message.is_empty() {
        label(w, p, &s.message.clone(), Typography::Secondary);
    }
    let foot = bar(w, p);
    if s.confirm {
        button(w, foot, s, "Confirm delete", Action::ConfirmDelete, can);
    } else if d.original.is_some() && !recurring(&d) {
        button(w, foot, s, "Delete", Action::Delete, can);
    }
    panel(
        w,
        foot,
        Layout {
            width: Size::Fill,
            height: Size::Px(1.),
            ..Layout::row()
        },
    );
    let close = if s.uncertain || recurring(&d) {
        "Close"
    } else {
        "Cancel"
    };
    button(w, foot, s, close, Action::Cancel, !busy);
    if !recurring(&d) {
        let id = next();
        let mut props = ButtonProps::new("Save", HostIntent::Command(id));
        props.enabled = can;
        props.variant = controls::ButtonVariant::Primary;
        let h = controls::Button::mount(w, foot, UiId(id), props).unwrap();
        w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(visual::ACTION_SIZE);
        w.insert(
            h.root,
            visual::FitLabel {
                label: h.label,
                extra: 0.,
                min: 40.,
                max: 120.,
            },
        );
        s.actions.insert(id, Action::Save);
    }
}
/// A reminder's lead time, in its largest whole unit.
fn ahead(minutes: i32) -> String {
    let (count, unit) = match minutes {
        m if m > 0 && m % 10080 == 0 => (m / 10080, "week"),
        m if m > 0 && m % 1440 == 0 => (m / 1440, "day"),
        m if m > 0 && m % 60 == 0 => (m / 60, "hour"),
        m => (m, "min"),
    };
    let plural = if count == 1 || unit == "min" { "" } else { "s" };
    format!("{count} {unit}{plural}")
}
pub(super) fn render(w: &mut World, s: &mut State) {
    let slots = s.slots.expect("mounted with its slots");
    let redrawn = [
        slots.tools,
        slots.agenda,
        slots.head,
        slots.body,
        slots.card,
    ];
    // Typing carries on in the same field.
    let focus = w.resource::<Focus>().and_then(|f| f.entity);
    let typing = match s.fields.iter().position(|e| focus == Some(*e)) {
        None if s.fields.is_empty() => Some(0),
        field => field,
    };
    if w.resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| {
            redrawn
                .iter()
                .any(|r| crate::surfaces::descendant(w, e, *r))
        })
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    for region in redrawn {
        for e in children_of(w, region) {
            despawn(w, e);
        }
    }
    s.actions.clear();
    s.fields.clear();
    s.search_field = None;
    s.all_day = None;
    *w.get_mut::<Layout>(s.main).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Fill,
        min_width: 0.,
        padding: if s.narrow { 12. } else { 24. },
        gap: 12.,
        ..Layout::column()
    };
    sidebar(w, s, slots);
    header(w, s, slots.head);
    calendars(w, s, slots);
    let shown = match s.mode {
        _ if !s.search.is_empty() => slots.body,
        Mode::Month => slots.month,
        Mode::Week | Mode::Day => slots.hours,
    };
    for region in [slots.month, slots.hours, slots.body] {
        if region == shown {
            w.remove::<Hidden>(region);
        } else {
            w.insert(region, Hidden);
        }
    }
    if shown == slots.body {
        let main = col(w, slots.body);
        w.get_mut::<Layout>(main).unwrap().height = Size::Fill;
        w.insert(main, Scroll::default());
        results(w, main, s);
    }
    if s.draft.is_some() {
        w.remove::<Hidden>(slots.card);
        editor(w, slots.card, s);
        if let Some(e) = typing.and_then(|i| s.fields.get(i)) {
            request_focus(w, *e);
        }
    } else {
        w.insert(slots.card, Hidden);
    }
}
/// The period's name and how to move between periods.
fn header(w: &mut World, s: &mut State, p: Entity) {
    let enabled = s.mutation.is_none();
    let head = bar(w, p);
    w.get_mut::<Layout>(head).unwrap().height = Size::Px(36.);
    let name = text(
        w,
        head,
        &s.day.format("%B %Y").to_string(),
        Typography::Title,
    )
    .unwrap();
    w.get_mut::<Layout>(name).unwrap().width = Size::Hug;
    let gap = |w: &mut World, p| {
        panel(
            w,
            p,
            Layout {
                width: Size::Fill,
                height: Size::Px(1.),
                ..Layout::row()
            },
        )
    };
    gap(w, head);
    let tabs = if s.narrow { bar(w, p) } else { head };
    let first = NEXT.fetch_add(3, Ordering::Relaxed);
    let modes = [
        ("Day", Mode::Day),
        ("Week", Mode::Week),
        ("Month", Mode::Month),
    ];
    let names = modes.map(|(name, mode)| (name, s.mode == mode));
    let group = panel(
        w,
        tabs,
        Layout {
            width: Size::Hug,
            height: Size::Hug,
            gap: 2.,
            ..Layout::row()
        },
    );
    visual::palette_tabs(w, group, first, &names, 90.);
    for (i, (_, mode)) in modes.into_iter().enumerate() {
        s.actions.insert(first + i as u64, Action::Mode(mode));
    }
    if s.narrow {
        gap(w, tabs);
    }
    let (back, on) = (Action::Shift(-1), Action::Shift(1));
    tool(
        w,
        tabs,
        s,
        Icon::ChevronLeft,
        "Previous period",
        back,
        enabled,
    );
    let today = panel(
        w,
        tabs,
        Layout {
            width: Size::Hug,
            height: Size::Hug,
            ..Layout::row()
        },
    );
    let id = next();
    visual::palette_tabs(w, today, id, &[("Today", false)], 90.);
    s.actions.insert(id, Action::Today);
    tool(w, tabs, s, Icon::ChevronRight, "Next period", on, enabled);
    if !s.message.is_empty() && s.draft.is_none() {
        label(w, p, &s.message.clone(), Typography::Secondary);
    }
}
/// Search results, in the calendar's place.
fn results(w: &mut World, main: Entity, s: &mut State) {
    label(
        w,
        main,
        &format!(
            "Results for ‘{}’ · current {} view only",
            s.search,
            match s.mode {
                Mode::Month => "Month",
                Mode::Week => "Week",
                Mode::Day => "Day",
            }
        ),
        Typography::Emphasis,
    );
    let indices: Vec<_> = s
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| search_matches(s, e))
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        label(
            w,
            main,
            "No matching events in this view",
            Typography::Secondary,
        );
    }
    for i in indices {
        label(
            w,
            main,
            &event_day(&s.events[i]).format("%a, %b %e, %Y").to_string(),
            Typography::Secondary,
        );
        event(w, main, s, i);
    }
}
