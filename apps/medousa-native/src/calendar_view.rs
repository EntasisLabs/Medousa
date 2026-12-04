use super::*;
use crate::native_style as visual;
use rndr_ui::{
    CalendarDate, MonthEvent, MonthHandle, MonthPick, MonthPicker, MonthProps, MonthView,
    Typography, UiId,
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
    Slots {
        tools: region(side, Size::Hug, 4.),
        picker: region(side, Size::Hug, 0.),
        agenda: region(side, Size::Fill, 4.),
        head: region(main, Size::Hug, 8.),
        month: region(main, Size::Fill, 0.),
        body: region(main, Size::Fill, 8.),
    }
}
pub(super) fn date(day: NaiveDate) -> CalendarDate {
    CalendarDate::new(day.year(), day.month(), day.day()).expect("a year the calendar shows")
}
pub(super) fn naive(date: CalendarDate) -> NaiveDate {
    let (year, month, day) = date.ymd();
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}
/// The sidebar's month and the main one, in place.
fn months(w: &mut World, s: &mut State, slots: Slots) {
    let props = MonthProps {
        selected: Some(date(s.day)),
        today: Some(date(Local::now().date_naive())),
        enabled: s.draft.is_none() && s.mutation.is_none(),
        ..MonthProps::new("Choose a day", date(s.day))
    };
    let events: Vec<_> = s
        .events
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let (first, last) = span(e);
            MonthEvent {
                id: i as u64,
                title: e.summary.clone(),
                time: if e.all_day { String::new() } else { time(e) },
                first: date(first),
                last: date(last),
            }
        })
        .collect();
    let start = grid(s.day);
    let busy: Vec<_> = (0..42)
        .map(|i| start + Duration::days(i))
        .filter(|day| s.events.iter().any(|e| on_day(e, *day)))
        .map(date)
        .collect();
    let picker = MonthPicker::mount(w, slots.picker, UiId(1), props.clone(), &busy).unwrap();
    let label = s.day.format("%B %Y").to_string();
    let props = MonthProps { label, ..props };
    let view = MonthView::mount(w, slots.month, UiId(1), props, &events).unwrap();
    if s.months.is_none() {
        visual::frosted_sheet(w, view.sheet);
        for month in [picker, view] {
            crate::menus::attach(w, month.root, move |w| month_menu(w, month));
        }
    }
    s.months = Some(Months { picker, view });
}
/// What the day or event under the pointer offers.
fn month_menu(w: &mut World, month: MonthHandle) -> Menu {
    let at = w.resource::<Input>().map(|i| i.pointer.position);
    match at
        .and_then(|[x, y]| hit_test(w, x, y))
        .and_then(|e| month.pick_at(w, e))
    {
        Some(MonthPick::Day(d) | MonthPick::More(d)) => day_menu(w, naive(d)),
        Some(MonthPick::Event(i)) => match w.resource::<State>().unwrap().events.get(i as usize) {
            Some(e) => {
                let e = e.clone();
                event_menu(w, &e)
            }
            None => Menu::default(),
        },
        None => Menu::default(),
    }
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
/// An event as a row: in the sidebar, a day's agenda or search results.
fn event(w: &mut World, p: Entity, s: &mut State, i: usize) {
    let e = &s.events[i];
    let repeats = if repeats(e) { " · repeats" } else { "" };
    let name = format!("{}   {}{repeats}", time(e), e.summary);
    let id = next();
    let mut props = ButtonProps::new(&name, HostIntent::Command(id));
    props.enabled = s.draft.is_none() && s.mutation.is_none();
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
fn agenda(w: &mut World, p: Entity, s: &mut State, day: NaiveDate) {
    label(
        w,
        p,
        &day.format("%A, %B %e").to_string(),
        Typography::Emphasis,
    );
    let indices: Vec<_> = s
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| on_day(e, day))
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        label(w, p, "No events planned", Typography::Secondary);
    }
    for i in indices {
        event(w, p, s, i);
        if let Some(location) = s.events[i].location.clone().filter(|l| !l.is_empty()) {
            label(w, p, &location, Typography::Secondary);
        }
    }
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
    let enabled = s.draft.is_none() && s.mutation.is_none();
    let p = slots.tools;
    let tools = bar(w, p);
    for (icon, name, a, enabled) in [
        (Icon::Plus, "New event", Action::New, enabled),
        (Icon::RefreshCw, "Refresh", Action::Refresh, true),
        (Icon::Search, "Search", Action::ToggleSearch, enabled),
    ] {
        tool(w, tools, s, icon, name, a, enabled);
    }
    if s.draft.is_none() && s.show_search {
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
fn editor(w: &mut World, p: Entity, s: &mut State) {
    let d = s.draft.as_ref().unwrap().clone();
    let busy = s.mutation.is_some();
    let recurring = d
        .original
        .as_ref()
        .is_some_and(|e| e.rrule.is_some() || e.recurrence_id.is_some());
    label(
        w,
        p,
        if d.original.is_some() {
            "Event details"
        } else {
            "New event"
        },
        Typography::Emphasis,
    );
    label(
        w,
        p,
        &format!(
            "Times use this device’s local zone ({})",
            Local::now().format("%Z %:z")
        ),
        Typography::Secondary,
    );
    let names = [
        "Title",
        "Start date · YYYY-MM-DD",
        "Start time · HH:MM",
        "End date · YYYY-MM-DD",
        "End time · HH:MM",
        "Location",
        "Description",
    ];
    for (i, name) in names.iter().enumerate() {
        let holder = col(w, p);
        let e = field(w, holder, name, &d.values[i], i == 6, !busy && !recurring);
        s.fields.push(e);
        if i == 0 {
            let bar = row(w, p);
            button(
                w,
                bar,
                s,
                if d.all_day {
                    "All day · on"
                } else {
                    "All day · off"
                },
                Action::AllDay,
                !busy && !recurring,
            );
        }
        if d.all_day && (i == 2 || i == 4) {
            w.insert(holder, Hidden);
        }
    }
    if d.all_day {
        label(
            w,
            p,
            "All-day dates do not shift with time zones. End date is exclusive (the day after the last event day).",
            Typography::Secondary,
        );
    }
    label(w, p, "Event reminders", Typography::Emphasis);
    label(
        w,
        p,
        "Saved as calendar display alarms. Native notification delivery is not enabled.",
        Typography::Secondary,
    );
    if d.alarms.is_empty() {
        label(w, p, "No reminders", Typography::Secondary);
    }
    for (i, alarm) in d.alarms.iter().enumerate() {
        let bar = row(w, p);
        label(
            w,
            bar,
            &format!(
                "{} minutes before · {}",
                alarm.trigger_minutes_before, alarm.action
            ),
            Typography::Secondary,
        );
        button(
            w,
            bar,
            s,
            "Remove reminder",
            Action::RemoveAlarm(i),
            !busy && !recurring && !s.uncertain,
        );
    }
    label(w, p, "Add reminder before event", Typography::Secondary);
    let presets = row(w, p);
    for (name, minutes) in [
        ("+5 min", 5),
        ("+15 min", 15),
        ("+30 min", 30),
        ("+1 hour", 60),
        ("+1 day", 1440),
        ("+2 days", 2880),
        ("+1 week", 10080),
    ] {
        button(
            w,
            presets,
            s,
            name,
            Action::AddAlarm(minutes),
            !busy
                && !recurring
                && !s.uncertain
                && !d.alarms.iter().any(|a| a.trigger_minutes_before == minutes),
        );
    }
    if recurring {
        label(
            w,
            p,
            "Recurring occurrence · read-only. Series editing will follow in a later parity pass.",
            Typography::Secondary,
        );
    }
    if let Some(e) = &d.original {
        if let Some(path) = &e.note_path {
            label(w, p, &format!("Linked note: {path}"), Typography::Secondary);
        }
    }
    let bar = row(w, p);
    if s.confirm {
        button(
            w,
            bar,
            s,
            "Confirm delete",
            Action::ConfirmDelete,
            !busy && !recurring && !s.uncertain,
        );
        label(
            w,
            p,
            "Delete this event from the workshop calendar?",
            Typography::Secondary,
        );
    } else {
        button(
            w,
            bar,
            s,
            "Save event",
            Action::Save,
            !busy && !recurring && !s.uncertain,
        );
        if d.original.is_some() {
            button(
                w,
                bar,
                s,
                "Delete event",
                Action::Delete,
                !busy && !recurring && !s.uncertain,
            );
        }
    }
    button(
        w,
        bar,
        s,
        if s.uncertain {
            "Close and inspect calendar"
        } else {
            "Cancel"
        },
        Action::Cancel,
        !busy,
    );
}
pub(super) fn render(w: &mut World, s: &mut State) {
    let slots = s.slots.expect("mounted with its slots");
    let redrawn = [slots.tools, slots.agenda, slots.head, slots.body];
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
    months(w, s, slots);
    let month = s.mode == Mode::Month && s.draft.is_none() && s.search.is_empty();
    let (shown, hidden) = if month {
        (slots.month, slots.body)
    } else {
        (slots.body, slots.month)
    };
    w.remove::<Hidden>(shown);
    w.insert(hidden, Hidden);
    if !month {
        let main = col(w, slots.body);
        w.get_mut::<Layout>(main).unwrap().height = Size::Fill;
        w.insert(main, Scroll::default());
        body(w, main, s);
    }
}
/// The period's name and how to move between periods.
fn header(w: &mut World, s: &mut State, p: Entity) {
    let enabled = s.draft.is_none() && s.mutation.is_none();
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
    if !s.message.is_empty() {
        label(w, p, &s.message.clone(), Typography::Secondary);
    }
}
/// Everything the month view does not show: the editor, search results and
/// the day and week agendas.
fn body(w: &mut World, main: Entity, s: &mut State) {
    if s.draft.is_some() {
        editor(w, main, s);
        return;
    }
    if !s.search.is_empty() {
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
        return;
    }
    let (from, count) = period(s);
    for i in 0..count {
        agenda(w, main, s, from + Duration::days(i));
        if count > 1 {
            visual::rule(w, main);
        }
    }
}
