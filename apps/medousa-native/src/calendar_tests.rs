use super::*;
use serde_json::json;
fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}
fn event() -> CalendarEvent {
    serde_json::from_value(json!({"uid":"fixture","summary":"Planning café 🦀","dtstart":"2026-11-18T09:00:00Z","dtend":"2026-11-18T10:00:00Z","all_day":false,"calendar_path":"calendar/team.ics","note_path":"meetings/plan.md","alarms":[{"trigger_minutes_before":15,"action":"display"}]})).unwrap()
}
fn app() -> App {
    let mut app = crate::ui::app();
    app.world_mut().insert_resource(Viewport::new(1200., 850.));
    app.update();
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Calendar);
    take_commands(app.world_mut());
    app
}
fn act(w: &mut World, a: Action) {
    let id = next();
    w.resource_mut::<State>().unwrap().actions.insert(id, a);
    assert!(action(w, &HostIntent::Command(id)));
    sync(w);
}
fn input(w: &mut World, i: usize, text: &str) {
    let e = w.resource::<State>().unwrap().fields[i];
    w.get_mut::<Label>(e).unwrap().text = text.into();
}
fn seeded() -> App {
    let mut app = app();
    let s = app.world_mut().resource_mut::<State>().unwrap();
    s.day = date("2026-11-18");
    s.events = vec![event()];
    s.read = None;
    s.redraw = true;
    sync(app.world_mut());
    app
}
#[test]
fn calendar_arithmetic_clamps_months_and_uses_sunday_grid() {
    assert_eq!(
        shift(date("2024-01-31"), Mode::Month, 1),
        date("2024-02-29")
    );
    assert_eq!(
        shift(date("2025-01-31"), Mode::Month, 1),
        date("2025-02-28")
    );
    assert_eq!(
        shift(date("2026-01-31"), Mode::Month, -1),
        date("2025-12-31")
    );
    assert_eq!(grid(date("2026-11-18")), date("2026-11-01"));
    assert_eq!(week(date("2026-11-18")), date("2026-11-15"));
}
#[test]
fn all_day_uses_utc_dates_and_exclusive_end() {
    let mut e = event();
    e.all_day = true;
    e.dtstart = bound("2026-11-18", "", true).unwrap();
    e.dtend = Some(bound("2026-11-20", "", true).unwrap());
    assert!(on_day(&e, date("2026-11-18")));
    assert!(on_day(&e, date("2026-11-19")));
    assert!(!on_day(&e, date("2026-11-20")));
    let d = Draft::event(e);
    // The form shows the last day itself.
    assert_eq!(d.values[3], "2026-11-19");
    let r = d.request("unused").unwrap();
    assert_eq!(r.dtstart.to_rfc3339(), "2026-11-18T00:00:00+00:00");
    assert_eq!(r.dtend.unwrap().date_naive(), date("2026-11-20"));
}
#[test]
fn midnight_end_is_not_shown_on_following_day() {
    let mut e = event();
    e.dtstart = bound("2026-11-18", "23:00", false).unwrap();
    e.dtend = Some(bound("2026-11-19", "00:00", false).unwrap());
    assert!(on_day(&e, date("2026-11-18")));
    assert!(!on_day(&e, date("2026-11-19")));
    e.dtend = Some(bound("2026-11-19", "00:30", false).unwrap());
    assert!(on_day(&e, date("2026-11-19")));
}
#[test]
fn edit_preserves_uid_calendar_note_and_alarm_metadata() {
    let mut d = Draft::event(event());
    d.values[0] = "Updated".into();
    let r = d.request("wrong").unwrap();
    assert_eq!(r.uid.as_deref(), Some("fixture"));
    assert_eq!(r.calendar_path.as_deref(), Some("calendar/team.ics"));
    assert_eq!(r.note_path.as_deref(), Some("meetings/plan.md"));
    assert_eq!(r.alarms[0].trigger_minutes_before, 15);
}
#[test]
fn invalid_and_recurring_writes_fail_closed() {
    let mut d = Draft::new(date("2026-11-18"));
    assert!(d.request("calendar/personal.ics").is_err());
    d.values[0] = "Test".into();
    d.values[2] = "25:00".into();
    assert!(d.request("x").is_err());
    d.values[2] = "11:00".into();
    assert!(d.request("x").is_err());
    d.values[2] = "09:00".into();
    assert!(d.request("x").is_ok());
    let mut e = event();
    e.recurrence_id = Some(e.dtstart);
    assert!(Draft::event(e).request("x").is_err());
}
#[test]
fn stale_range_response_cannot_replace_current_month() {
    let mut app = seeded();
    let w = app.world_mut();
    act(w, Action::Shift(1));
    let old = take_commands(w).pop().unwrap();
    act(w, Action::Shift(1));
    let current = take_commands(w).pop().unwrap();
    apply(
        w,
        Update {
            command: old,
            result: Ok(Response::Listed(CalendarListResponse {
                calendar_path: "wrong".into(),
                events: vec![],
            })),
        },
    );
    assert_eq!(w.resource::<State>().unwrap().events.len(), 1);
    assert_eq!(w.resource::<State>().unwrap().read, Some(current.serial));
}
#[test]
fn pending_mutation_is_single_flight_and_failure_retains_draft() {
    let mut app = seeded();
    let w = app.world_mut();
    act(w, Action::New);
    input(w, 0, "Do not duplicate 🦀");
    act(w, Action::Save);
    let cmd = take_commands(w).pop().unwrap();
    act(w, Action::Save);
    assert!(take_commands(w).is_empty());
    apply(
        w,
        Update {
            command: cmd,
            result: Err("connection lost".into()),
        },
    );
    sync(w);
    assert_eq!(
        w.resource::<State>()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .values[0],
        "Do not duplicate 🦀"
    );
    assert!(w.resource::<State>().unwrap().uncertain);
    act(w, Action::Save);
    assert!(take_commands(w).is_empty());
    assert!(
        w.resource::<State>()
            .unwrap()
            .message
            .contains("may have reached")
    );
}
#[test]
fn delete_requires_confirmation_and_recurring_is_guarded() {
    let mut app = seeded();
    let w = app.world_mut();
    act(w, Action::Open(0));
    act(w, Action::ConfirmDelete);
    assert!(take_commands(w).is_empty());
    act(w, Action::Delete);
    act(w, Action::ConfirmDelete);
    let c = take_commands(w).pop().unwrap();
    assert!(
        matches!(c.kind,Kind::Delete(ref uid,ref path) if uid=="fixture"&&path=="calendar/team.ics")
    );
}
#[test]
fn draft_and_field_entity_survive_surface_switch_and_normal_frames() {
    let mut app = seeded();
    act(app.world_mut(), Action::New);
    input(app.world_mut(), 0, "Retained draft");
    let entity = app.world().resource::<State>().unwrap().fields[0];
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Chat);
    app.update();
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Calendar);
    app.update();
    assert_eq!(app.world().resource::<State>().unwrap().fields[0], entity);
    assert_eq!(
        app.world().get::<Label>(entity).unwrap().text,
        "Retained draft"
    );
}
#[test]
fn ime_composition_defers_redraw_and_navigation() {
    let mut app = seeded();
    act(app.world_mut(), Action::New);
    let e = app.world().resource::<State>().unwrap().fields[0];
    app.world_mut().insert(
        e,
        ImePreview {
            text: "未".into(),
            cursor: None,
        },
    );
    app.world_mut().resource_mut::<State>().unwrap().redraw = true;
    sync(app.world_mut());
    assert_eq!(app.world().resource::<State>().unwrap().fields[0], e);
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Chat);
    assert_eq!(
        crate::surfaces::active(app.world()),
        crate::surfaces::SurfaceId::Calendar
    );
}
#[test]
fn all_day_toggle_has_valid_exclusive_end() {
    let mut app = seeded();
    let w = app.world_mut();
    act(w, Action::New);
    input(w, 0, "Day off");
    act(w, Action::AllDay);
    let d = w.resource::<State>().unwrap().draft.as_ref().unwrap();
    assert!(d.request("x").is_ok());
}

#[test]
#[ignore = "Calendar Parley/GPU synthetic visual acceptance"]
fn native_calendar_visual_acceptance() {
    use std::sync::Arc;
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (width, height, light, mode, edit, name) in [
        (1200, 900, false, Mode::Month, false, "month-wide"),
        (1280, 900, false, Mode::Month, false, "month-reference"),
        (760, 850, false, Mode::Month, false, "month-narrow"),
        (1200, 900, true, Mode::Month, false, "month-light"),
        (1200, 850, false, Mode::Week, false, "week"),
        (760, 850, false, Mode::Week, false, "week-narrow"),
        (1200, 900, false, Mode::Day, false, "day-dark"),
        (1200, 900, false, Mode::Month, false, "buttons-hover"),
        (1200, 900, false, Mode::Month, false, "buttons-press"),
        (1200, 900, true, Mode::Month, false, "buttons-hover-light"),
        (1200, 900, false, Mode::Month, false, "search-wide"),
        (760, 850, true, Mode::Month, false, "search-narrow"),
        (760, 850, false, Mode::Month, false, "search-empty"),
        (1200, 1000, false, Mode::Month, true, "reminders-wide"),
        (760, 1000, true, Mode::Month, true, "reminders-narrow"),
        (760, 850, true, Mode::Day, false, "day-light"),
        (1200, 1000, false, Mode::Month, true, "editor-wide"),
        (760, 1000, true, Mode::Month, true, "editor-narrow"),
    ] {
        let mut app = seeded();
        let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
        app.world_mut().insert_resource(engine);
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(!light),
                ..Default::default()
            },
        );
        let s = app.world_mut().resource_mut::<State>().unwrap();
        s.mode = mode;
        s.redraw = true;
        let mut all = event();
        all.uid = "all-day".into();
        all.summary = "Focus day".into();
        all.all_day = true;
        all.dtstart = bound("2026-11-20", "", true).unwrap();
        all.dtend = Some(bound("2026-11-21", "", true).unwrap());
        s.events.push(all);
        if edit {
            act(app.world_mut(), Action::Open(0));
        }
        if name.starts_with("search-") {
            search(
                app.world_mut(),
                if name == "search-empty" {
                    "nothing matches"
                } else {
                    "CAFÉ"
                },
            );
        }
        if name.starts_with("reminders-") {
            act(app.world_mut(), Action::AddAlarm(1440));
        }
        for _ in 0..6 {
            rndr_paint::frame(&mut app);
        }
        // The month glides in.
        std::thread::sleep(std::time::Duration::from_millis(600));
        for _ in 0..3 {
            rndr_paint::frame(&mut app);
        }
        if name.starts_with("buttons-") {
            let root = app
                .world()
                .query::<Semantics>()
                .iter()
                .find(|(_, sem)| sem.name.as_deref() == Some("Month"))
                .map(|(e, _)| *e)
                .unwrap();
            let rect = *app.world().get::<Rect>(root).unwrap();
            let input = app.world_mut().resource_mut::<Input>().unwrap();
            input.pointer.position = [rect.x + rect.w / 2., rect.y + rect.h / 2.];
            input.pointer.button = PointerButton::Left;
            input.pointer.down = name == "buttons-press";
            input.pointer.pressed = name == "buttons-press";
            input.pointer.press_at = input.pointer.down.then_some(input.pointer.position);
            rndr_paint::frame(&mut app);
            app.world_mut()
                .resource_mut::<Input>()
                .unwrap()
                .pointer
                .pressed = false;
            for _ in 0..3 {
                rndr_paint::frame(&mut app);
            }
        }
        if name.starts_with("reminders-") {
            let root = app.world().resource::<State>().unwrap().root;
            let scrolls: Vec<_> = app
                .world()
                .query::<Scroll>()
                .into_iter()
                .filter(|(e, _)| crate::surfaces::descendant(app.world(), *e, root))
                .map(|(e, _)| e)
                .collect();
            for e in scrolls {
                app.world_mut().get_mut::<Scroll>(e).unwrap().offset[1] = -10000.;
            }
            for _ in 0..3 {
                rndr_paint::frame(&mut app);
            }
        }
        let root = app.world().resource::<State>().unwrap().root;
        let rect = app.world().get::<Rect>(root).unwrap();
        assert!(rect.x >= 0. && rect.x + rect.w <= width as f32 + 1.);
        if name.starts_with("month-") {
            let month = app
                .world()
                .resource::<State>()
                .unwrap()
                .months
                .unwrap()
                .view;
            for day in 0..42 {
                let day = view::date(date("2026-11-01") + Duration::days(day));
                let e = month.day(app.world(), day).unwrap().unwrap();
                let r = app.world().get::<Rect>(e).unwrap();
                assert!(
                    r.y >= rect.y && r.y + r.h <= rect.y + rect.h + 1.,
                    "{name}: date outside viewport: {r:?}"
                );
            }
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-calendar-{name}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

// Full native state -> SDK HTTP -> isolated fixture -> reopen/edit/reload flow.
// This validates the client's daemon contract; it is not a live-workshop mutation.
#[tokio::test]
async fn create_reopen_edit_reload_delete_over_typed_http() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration as StdDuration, Instant},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut stored: Option<CalendarEvent> = None;
        for expected in ["POST", "GET", "PUT", "GET", "DELETE", "GET"] {
            let deadline = Instant::now() + StdDuration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(StdDuration::from_millis(2))
                    }
                    Err(e) => panic!("missing {expected}: {e}"),
                }
            };
            // macOS hands on the listener's non-blocking mode.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(StdDuration::from_secs(3)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0; 4096];
            let header_end;
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
                if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = i + 4;
                    break;
                }
            }
            let head = String::from_utf8(raw[..header_end].to_vec()).unwrap();
            assert!(head.starts_with(expected), "{head}");
            assert!(
                head.to_ascii_lowercase()
                    .contains("authorization: bearer fixture")
            );
            let len = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|n| n.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            while raw.len() < header_end + len {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
            }
            let response=match expected {
                "POST"|"PUT"=>{
                    let r:CalendarWriteRequest=serde_json::from_slice(&raw[header_end..header_end+len]).unwrap();assert!(head.starts_with(if expected=="POST"{"POST /v1/calendar/events "}else{"PUT /v1/calendar/events/fixture "}));assert_eq!(r.calendar_path.as_deref(),Some("calendar/personal.ics"));
                    if expected=="PUT"{assert_eq!(r.uid.as_deref(),Some("fixture"));assert_eq!(r.summary,"Edited title");assert_eq!(r.alarms.iter().map(|a|a.trigger_minutes_before).collect::<Vec<_>>(),vec![1440]);}
                    let mut e=event();e.summary=r.summary;e.dtstart=r.dtstart;e.dtend=r.dtend;e.all_day=r.all_day;e.calendar_path=r.calendar_path.unwrap();e.alarms=r.alarms;e.note_path=r.note_path;e.description=r.description;e.location=r.location;stored=Some(e.clone());json!({"event":e,"created":expected=="POST"})
                },
                "GET"=>{assert!(head.starts_with("GET /v1/calendar/events?"));assert!(head.contains("from=")&&head.contains("to=")&&head.contains("path=calendar%2Fpersonal.ics"));json!({"calendar_path":"calendar/personal.ics","events":stored.iter().collect::<Vec<_>>()})},
                "DELETE"=>{assert!(head.starts_with("DELETE /v1/calendar/events/fixture?path=calendar%2Fpersonal.ics "));stored=None;json!({"uid":"fixture","deleted":true,"calendar_path":"calendar/personal.ics"})},_=>unreachable!()
            }.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
        }
    });
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        reqwest::header::HeaderValue::from_static("Bearer fixture"),
    );
    let http = reqwest::Client::builder()
        .default_headers(headers)
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let c = MedousaClient::with_transport(
        std::sync::Arc::new(medousa_sdk::HttpTransport::with_client(http)),
        origin,
    );
    let mut app = app();
    let w = app.world_mut();
    act(w, Action::New);
    input(w, 0, "New planning event");
    act(w, Action::AddAlarm(15));
    act(w, Action::Save);
    let cmd = take_commands(w).pop().unwrap();
    apply(w, execute(&c, cmd).await);
    let read = take_commands(w).pop().unwrap();
    apply(w, execute(&c, read).await);
    sync(w);
    assert_eq!(
        w.resource::<State>().unwrap().events[0].summary,
        "New planning event"
    );
    act(w, Action::Open(0));
    input(w, 0, "Edited title");
    assert_eq!(
        w.resource::<State>()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .alarms[0]
            .trigger_minutes_before,
        15
    );
    act(w, Action::RemoveAlarm(0));
    act(w, Action::AddAlarm(1440));
    act(w, Action::Save);
    let cmd = take_commands(w).pop().unwrap();
    apply(w, execute(&c, cmd).await);
    let read = take_commands(w).pop().unwrap();
    apply(w, execute(&c, read).await);
    sync(w);
    assert_eq!(
        w.resource::<State>().unwrap().events[0].summary,
        "Edited title"
    );
    assert_eq!(
        w.resource::<State>().unwrap().events[0].alarms[0].trigger_minutes_before,
        1440
    );
    act(w, Action::Open(0));
    act(w, Action::Delete);
    act(w, Action::ConfirmDelete);
    let cmd = take_commands(w).pop().unwrap();
    apply(w, execute(&c, cmd).await);
    let read = take_commands(w).pop().unwrap();
    apply(w, execute(&c, read).await);
    assert!(w.resource::<State>().unwrap().events.is_empty());
    server.join().unwrap();
}

#[test]
fn local_dst_boundaries_reject_ambiguous_or_nonexistent_time() {
    if std::env::var("TZ").as_deref() != Ok("America/Los_Angeles") {
        return;
    }
    assert!(bound("2026-03-08", "02:30", false).is_err());
    assert!(bound("2026-11-01", "01:30", false).is_err());
    assert_eq!(
        bound("2026-03-08", "03:30", false).unwrap().to_rfc3339(),
        "2026-03-08T10:30:00+00:00"
    );
    assert_eq!(
        bound("2026-11-01", "02:30", false).unwrap().to_rfc3339(),
        "2026-11-01T10:30:00+00:00"
    );
    assert_eq!(
        bound("2026-11-01", "", true).unwrap().to_rfc3339(),
        "2026-11-01T00:00:00+00:00"
    );
}

#[test]
fn alarm_actions_preserve_custom_metadata_deduplicate_and_save() {
    let mut app = seeded();
    let w = app.world_mut();
    let custom = CalendarAlarm {
        trigger_minutes_before: 47,
        action: "display".into(),
    };
    w.resource_mut::<State>().unwrap().events[0]
        .alarms
        .push(custom.clone());
    act(w, Action::Open(0));
    input(w, 0, "Unsaved title survives alarm rebuild");
    act(w, Action::AddAlarm(60));
    act(w, Action::AddAlarm(60));
    act(w, Action::AddAlarm(0));
    act(w, Action::AddAlarm(-5));
    let d = w.resource::<State>().unwrap().draft.as_ref().unwrap();
    assert_eq!(d.values[0], "Unsaved title survives alarm rebuild");
    assert_eq!(
        d.alarms
            .iter()
            .map(|a| a.trigger_minutes_before)
            .collect::<Vec<_>>(),
        vec![15, 47, 60]
    );
    assert_eq!(d.alarms[1], custom);
    act(w, Action::RemoveAlarm(0));
    act(w, Action::RemoveAlarm(99));
    act(w, Action::Save);
    let c = take_commands(w).pop().unwrap();
    let Kind::Save(r) = c.kind else {
        panic!("expected save")
    };
    assert_eq!(
        r.alarms,
        vec![
            custom,
            CalendarAlarm {
                trigger_minutes_before: 60,
                action: "display".into()
            }
        ]
    );
    assert_eq!(r.note_path.as_deref(), Some("meetings/plan.md"));
}
#[test]
fn recurring_and_uncertain_reminder_changes_are_guarded() {
    let mut app = seeded();
    let w = app.world_mut();
    w.resource_mut::<State>().unwrap().events[0].rrule = Some("FREQ=DAILY".into());
    act(w, Action::Open(0));
    act(w, Action::AddAlarm(60));
    act(w, Action::RemoveAlarm(0));
    assert_eq!(
        w.resource::<State>()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .alarms
            .len(),
        1
    );
    act(w, Action::Save);
    assert!(take_commands(w).is_empty());
    act(w, Action::Cancel);
    act(w, Action::New);
    w.resource_mut::<State>().unwrap().uncertain = true;
    act(w, Action::AddAlarm(60));
    assert!(
        w.resource::<State>()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .alarms
            .is_empty()
    );
}
fn search(w: &mut World, query: &str) {
    if !w.resource::<State>().unwrap().show_search {
        act(w, Action::ToggleSearch);
    }
    let field = w.resource::<State>().unwrap().search_field.unwrap();
    w.get_mut::<Label>(field).unwrap().text = query.into();
    act(w, Action::Search);
}
#[test]
fn search_is_case_insensitive_scoped_and_returns_original_event_indices() {
    let mut app = seeded();
    let w = app.world_mut();
    let mut other = event();
    other.summary = "Another meeting".into();
    other.uid = "other".into();
    other.location = Some("Zürich".into());
    other.description = Some("Release 🦀 notes".into());
    w.resource_mut::<State>().unwrap().events.push(other);
    search(w, "  CAFÉ  ");
    let s = w.resource::<State>().unwrap();
    assert_eq!(s.search, "café");
    assert!(search_matches(s, &s.events[0]));
    assert!(!search_matches(s, &s.events[1]));
    search(w, "ZÜRICH");
    let s = w.resource::<State>().unwrap();
    assert!(search_matches(s, &s.events[1]));
    let id = s
        .actions
        .iter()
        .find_map(|(id, a)| matches!(a, Action::Open(1)).then_some(*id))
        .unwrap();
    action(w, &HostIntent::Command(id));
    sync(w);
    assert_eq!(
        w.resource::<State>()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .uid,
        "other"
    );
    act(w, Action::Cancel);
    search(w, "🦀 notes");
    assert!(search_matches(
        w.resource::<State>().unwrap(),
        &w.resource::<State>().unwrap().events[1]
    ));
    assert!(take_commands(w).is_empty());
    act(w, Action::ClearSearch);
    let s = w.resource::<State>().unwrap();
    assert!(s.search.is_empty());
    assert!(s.search_input.is_empty());
    assert_eq!(w.get::<Label>(s.search_field.unwrap()).unwrap().text, "");
}
#[test]
fn search_excludes_query_buffer_and_tracks_navigation_and_all_day_bounds() {
    let mut app = seeded();
    let w = app.world_mut();
    let mut e = event();
    e.all_day = true;
    e.summary = "Travel".into();
    e.dtstart = bound("2026-11-17", "", true).unwrap();
    e.dtend = Some(bound("2026-11-19", "", true).unwrap());
    w.resource_mut::<State>().unwrap().events = vec![e];
    act(w, Action::Mode(Mode::Day));
    take_commands(w);
    search(w, "travel");
    let s = w.resource::<State>().unwrap();
    assert!(search_matches(s, &s.events[0]));
    act(w, Action::Shift(1));
    let s = w.resource::<State>().unwrap();
    assert_eq!(s.search, "travel");
    assert!(!search_matches(s, &s.events[0]));
    act(w, Action::Mode(Mode::Month));
    let s = w.resource::<State>().unwrap();
    assert!(search_matches(s, &s.events[0]));
    let mut outside = s.events[0].clone();
    outside.dtstart = bound("2026-10-31", "", true).unwrap();
    outside.dtend = Some(bound("2026-11-01", "", true).unwrap());
    assert!(!search_matches(s, &outside));
}
#[test]
fn search_input_retains_identity_and_ime_defers_action_and_resize() {
    let mut app = seeded();
    let w = app.world_mut();
    act(w, Action::ToggleSearch);
    let e = w.resource::<State>().unwrap().search_field.unwrap();
    w.get_mut::<Label>(e).unwrap().text = "未完成".into();
    sync(w);
    assert_eq!(w.resource::<State>().unwrap().search_field, Some(e));
    w.insert(
        e,
        ImePreview {
            text: "未".into(),
            cursor: None,
        },
    );
    w.insert_resource(Viewport::new(760., 850.));
    act(w, Action::Search);
    assert_eq!(w.resource::<State>().unwrap().search_field, Some(e));
    assert!(w.resource::<State>().unwrap().search.is_empty());
    assert!(!can_deactivate(w));
    w.remove::<ImePreview>(e);
    act(w, Action::Search);
    assert_eq!(w.resource::<State>().unwrap().search, "未完成");
}

#[test]
fn calendar_chrome_is_collapsed_and_day_selection_drives_the_sidebar() {
    let mut app = seeded();
    let w = app.world_mut();
    let s = w.resource::<State>().unwrap();
    assert!(!s.show_search && !s.show_source);
    assert!(s.search_field.is_none());
    act(w, Action::ToggleSearch);
    let e = w.resource::<State>().unwrap().search_field.unwrap();
    w.get_mut::<Label>(e).unwrap().text = "Planning".into();
    act(w, Action::ToggleSearch);
    assert_eq!(w.resource::<State>().unwrap().search_input, "Planning");
    act(w, Action::ToggleSearch);
    let e = w.resource::<State>().unwrap().search_field.unwrap();
    assert_eq!(w.get::<Label>(e).unwrap().text, "Planning");
    act(w, Action::Day(date("2026-11-20")));
    assert_eq!(w.resource::<State>().unwrap().day, date("2026-11-20"));
    // The sidebar lists the seeded event under its day, opening it on click.
    let s = w.resource::<State>().unwrap();
    assert!(s.actions.values().any(|a| matches!(a, Action::Open(0))));
    let side = children_of(w, s.root)[0];
    assert!(
        w.query::<Label>()
            .iter()
            .any(|(e, l)| l.text == "Wed, Nov 18" && crate::surfaces::descendant(w, *e, side))
    );
    act(w, Action::ToggleSource);
    assert!(w.resource::<State>().unwrap().show_source);
}

#[test]
fn picking_in_a_month_moves_the_day_and_opens_events_without_rebuilding() {
    use rndr_ui::{CalendarPick, CalendarPicked};
    let mut app = seeded();
    for _ in 0..3 {
        app.update();
    }
    let state = |app: &App| {
        let s = app.world().resource::<State>().unwrap();
        (s.day, s.mode, s.months.unwrap())
    };
    let (_, _, months) = state(&app);
    let at = |d: &str| view::date(date(d));
    let pick = |app: &mut App, control, pick| {
        send(app.world_mut(), CalendarPicked { control, pick });
        for _ in 0..2 {
            app.update();
        }
    };
    let cell = months.picker.day(app.world(), at("2026-11-20")).unwrap();
    pick(
        &mut app,
        months.picker.root,
        CalendarPick::Day(at("2026-11-20")),
    );
    assert_eq!(state(&app).0, date("2026-11-20"));
    // The month is already loaded, and neither calendar was replaced.
    let loading = |app: &App| app.world().resource::<State>().unwrap().read.is_some();
    assert!(!loading(&app));
    assert_eq!(
        months.picker.day(app.world(), at("2026-11-20")).unwrap(),
        cell
    );
    pick(
        &mut app,
        months.picker.root,
        CalendarPick::Day(at("2026-12-24")),
    );
    assert!(loading(&app));

    pick(
        &mut app,
        months.view.root,
        CalendarPick::More(at("2026-11-18")),
    );
    assert_eq!(
        (state(&app).0, state(&app).1),
        (date("2026-11-18"), Mode::Day)
    );
    pick(&mut app, months.view.root, CalendarPick::Event(0));
    let s = app.world().resource::<State>().unwrap();
    let draft = s.draft.as_ref().unwrap();
    assert_eq!(draft.original.as_ref().unwrap().uid, "fixture");
}
#[test]
fn the_hour_grid_opens_events_and_follows_the_clock() {
    let at = |h, m| Some(date("2026-11-18").and_hms_opt(h, m, 5).unwrap());
    CLOCK.set(at(10, 0));
    let mut app = seeded();
    let mut night = event();
    (night.uid, night.summary) = ("night".into(), "Night train".into());
    night.dtstart = bound("2026-11-18", "22:00", false).unwrap();
    night.dtend = Some(bound("2026-11-19", "00:00", false).unwrap());
    let s = app.world_mut().resource_mut::<State>().unwrap();
    s.events = vec![night];
    act(app.world_mut(), Action::Mode(Mode::Week));
    let frames = |app: &mut App| {
        for _ in 0..4 {
            app.update();
        }
    };
    frames(&mut app);
    let grid = |app: &App| {
        app.world()
            .resource::<State>()
            .unwrap()
            .months
            .unwrap()
            .hours
    };
    let hours = grid(&app);
    let rect = |app: &App, e| *app.world().get::<Rect>(e).unwrap();
    let column = |app: &App, d| {
        let day = hours.day(app.world(), view::date(date(d))).unwrap();
        rect(app, day.unwrap())
    };
    // A midnight end stays on its own day, with the port showing ten o'clock.
    let wednesday = column(&app, "2026-11-18");
    let y = wednesday.y + wednesday.h / 24. * 10.;
    let port = rect(&app, hours.port);
    assert!(y > port.y && y < port.y + port.h);
    let block = labelled(app.world(), "Night train");
    let end = rect(&app, app.world().get::<Parent>(block).unwrap().entity);
    assert!((end.y + end.h - wednesday.y - wednesday.h).abs() < 2.);
    assert_eq!(
        hours.pick_at(app.world(), block),
        Some(rndr_ui::CalendarPick::Event(0))
    );

    let minute = |app: &App| app.world().resource::<State>().unwrap().minute;
    assert_eq!(minute(&app), date("2026-11-18").and_hms_opt(10, 0, 0));
    CLOCK.set(at(10, 1));
    frames(&mut app);
    assert_eq!(minute(&app), date("2026-11-18").and_hms_opt(10, 1, 0));
    assert!(app.world().is_alive(block));

    send(
        app.world_mut(),
        rndr_ui::CalendarPicked {
            control: hours.root,
            pick: rndr_ui::CalendarPick::Event(0),
        },
    );
    frames(&mut app);
    let s = app.world().resource::<State>().unwrap();
    let draft = s.draft.as_ref().unwrap();
    assert_eq!(draft.original.as_ref().unwrap().uid, "night");
    act(app.world_mut(), Action::Cancel);
    frames(&mut app);
    assert_eq!(grid(&app), hours);
}
#[test]
fn dragged_hours_open_the_editor_and_dragged_events_save_at_once() {
    let mut app = seeded();
    act(app.world_mut(), Action::Mode(Mode::Week));
    take_commands(app.world_mut());
    let control = app
        .world()
        .resource::<State>()
        .unwrap()
        .months
        .unwrap()
        .hours
        .root;
    let drag = |app: &mut App, event, minutes| {
        let day = view::date(date("2026-11-19"));
        send(
            app.world_mut(),
            rndr_ui::CalendarDragged {
                control,
                event,
                first: day,
                last: day,
                minutes,
            },
        );
        for _ in 0..3 {
            app.update();
        }
    };
    let draft = |app: &App| app.world().resource::<State>().unwrap().draft.clone();
    drag(&mut app, None, [22 * 60, 1440]);
    let d = draft(&app).unwrap();
    assert_eq!(
        d.values[1..5],
        ["2026-11-19", "22:00", "2026-11-20", "00:00"]
    );
    let focus = app.world().resource::<Focus>().unwrap().entity;
    let title = app.world().resource::<State>().unwrap().fields[0];
    assert_eq!(focus, Some(title));

    // Untouched, it gives way. The event moves now and saves what it had.
    let day = date("2026-11-19");
    act(
        app.world_mut(),
        Action::Dragged(Some(0), [(day, 600), (day, 690)]),
    );
    assert!(draft(&app).is_none());
    let moved = app.world().resource::<State>().unwrap().events[0].clone();
    assert_eq!(
        Some(moved.dtstart),
        bound("2026-11-19", "10:00", false).ok()
    );
    let saved = take_commands(app.world_mut())
        .into_iter()
        .find_map(|c| match &c.kind {
            Kind::Save(r) => Some((c.clone(), r.clone())),
            _ => None,
        });
    let (command, r) = saved.unwrap();
    assert_eq!(r.uid.as_deref(), Some("fixture"));
    assert_eq!(r.dtend, bound("2026-11-19", "11:30", false).ok());
    assert_eq!(r.note_path.as_deref(), Some("meetings/plan.md"));
    // A failure says so and loads what the workshop kept.
    let result = Err("offline".into());
    apply(app.world_mut(), Update { command, result });
    let s = app.world().resource::<State>().unwrap();
    assert!(s.message.contains("offline") && s.read.is_some());

    // Repeating events stay put.
    let s = app.world_mut().resource_mut::<State>().unwrap();
    s.events[0].rrule = Some("FREQ=DAILY".into());
    take_commands(app.world_mut());
    act(
        app.world_mut(),
        Action::Dragged(Some(0), [(day, 60), (day, 120)]),
    );
    assert!(take_commands(app.world_mut()).is_empty());
}
#[test]
fn the_editor_closes_unless_something_was_typed() {
    let mut app = seeded();
    let escape = |app: &mut App| {
        app.world_mut().resource_mut::<Input>().unwrap().keys =
            vec![KeyEvent::named(NamedKey::Escape, Modifiers::default())];
        app.update();
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .keys
            .clear();
        app.update();
    };
    let title = |app: &App| {
        let s = app.world().resource::<State>().unwrap();
        s.draft.as_ref().map(|d| d.values[0].clone())
    };
    act(app.world_mut(), Action::Open(0));
    escape(&mut app);
    assert_eq!(title(&app), None);

    act(app.world_mut(), Action::Open(0));
    input(app.world_mut(), 0, "Changed");
    escape(&mut app);
    act(app.world_mut(), Action::Day(date("2026-11-20")));
    assert_eq!(title(&app).as_deref(), Some("Changed"));
    let s = app.world().resource::<State>().unwrap();
    assert_eq!(s.day, date("2026-11-18"));
    assert!(s.message.contains("Save or cancel"));
    // The calendar shows the new title as it is typed.
    for _ in 0..3 {
        app.update();
    }
    let month = app
        .world()
        .resource::<State>()
        .unwrap()
        .months
        .unwrap()
        .view;
    // The editor's own field reads the same; the bar is the one in the month.
    assert!(app.world().query::<Label>().iter().any(|(e, l)| {
        l.text.contains("Changed") && crate::surfaces::descendant(app.world(), *e, month.root)
    }));
    act(app.world_mut(), Action::Cancel);
    assert_eq!(title(&app), None);
}
fn labelled(w: &World, text: &str) -> Entity {
    let main = w.resource::<State>().unwrap().main;
    let found = |e: &Entity| {
        let mut up = Some(*e);
        while let Some(at) = up.filter(|at| *at != main) {
            if w.has::<Hidden>(at) {
                return false;
            }
            up = w.get::<Parent>(at).map(|p| p.entity);
        }
        up.is_some() && w.get::<Label>(*e).unwrap().text.contains(text)
    };
    w.entities_with::<Label>().into_iter().find(found).unwrap()
}
#[test]
fn events_and_days_have_their_own_menus() {
    use crate::menus::tests::{labels, middle, pick, right_click};
    let mut app = seeded();
    let open = |app: &mut App, text: &str| {
        for _ in 0..4 {
            app.update();
        }
        let at = middle(app.world(), labelled(app.world(), text));
        right_click(app, at);
    };
    open(&mut app, "Planning");
    assert_eq!(labels(app.world()), ["Open", "Delete event…"]);
    pick(&mut app, "Delete event…");
    assert!(take_commands(app.world_mut()).is_empty());
    pick(&mut app, "Delete event");
    let s = app.world().resource::<State>().unwrap();
    let serial = s.mutation.expect("the delete is on its way");
    let kind = Kind::Delete("fixture".into(), "calendar/team.ics".into());
    let command = Command { serial, kind };
    let result = Err("offline".into());
    apply(app.world_mut(), Update { command, result });
    let s = app.world().resource::<State>().unwrap();
    assert!(s.message.contains("Refresh to inspect"), "{}", s.message);
    assert!(!s.uncertain && s.draft.is_none());

    open(&mut app, "Planning");
    pick(&mut app, "Open");
    let s = app.world().resource::<State>().unwrap();
    assert_eq!(
        s.draft.as_ref().unwrap().original.as_ref().unwrap().uid,
        "fixture"
    );
    act(app.world_mut(), Action::Cancel);

    open(&mut app, "24");
    assert_eq!(labels(app.world()), ["New event", "Show day"]);
    pick(&mut app, "New event");
    let s = app.world().resource::<State>().unwrap();
    assert_eq!(s.draft.as_ref().unwrap().values[1], "2026-11-24");
    act(app.world_mut(), Action::Cancel);
    open(&mut app, "24");
    pick(&mut app, "Show day");
    let s = app.world().resource::<State>().unwrap();
    assert_eq!((s.day, s.mode), (date("2026-11-24"), Mode::Day));
}
#[test]
#[ignore = "GPU capture of the event menu"]
fn event_menu_visual_acceptance() {
    let mut app = seeded();
    crate::menus::tests::render(&mut app, "calendar-menu", |w| labelled(w, "Planning"));
}

#[test]
#[ignore = "GPU capture of the calendar over a wallpaper"]
fn calendar_over_glass_visual_acceptance() {
    use crate::shell_appearance::{self, Edit, Finish};
    CLOCK.set(Some(date("2026-11-18").and_hms_opt(11, 20, 0).unwrap()));
    let dir = tempfile::tempdir().unwrap();
    for (mode, name) in [
        (Mode::Month, "month"),
        (Mode::Week, "week"),
        (Mode::Day, "day"),
    ] {
        let mut app = seeded();
        shell_appearance::tests::load_test_wallpaper(&mut app, dir.path());
        shell_appearance::edit(app.world_mut(), Edit::Finish(Finish::Glass));
        for (i, (title, from, to)) in [
            ("Launch week", "2026-11-09", "2026-11-14"),
            ("Trip to the coast", "2026-11-12", "2026-11-18"),
            ("Focus day", "2026-11-24", "2026-11-25"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut e = event();
            (e.uid, e.summary, e.all_day) = (format!("long-{i}"), title.into(), true);
            e.dtstart = bound(from, "", true).unwrap();
            e.dtend = Some(bound(to, "", true).unwrap());
            let s = app.world_mut().resource_mut::<State>().unwrap();
            s.events.push(e);
        }
        for hour in 9..15 {
            let mut e = event();
            e.uid = format!("busy-{hour}");
            e.dtstart = bound("2026-11-26", &format!("{hour:02}:00"), false).unwrap();
            e.dtend = Some(e.dtstart + Duration::hours(1));
            let s = app.world_mut().resource_mut::<State>().unwrap();
            s.events.push(e);
        }
        for (i, (title, day, from, to)) in [
            ("Standup", "2026-11-18", "09:30", "09:45"),
            ("Design review", "2026-11-18", "10:00", "11:30"),
            ("Call with Sam", "2026-11-18", "10:30", "11:00"),
            ("Lunch", "2026-11-18", "12:00", "13:00"),
            ("Writing", "2026-11-16", "09:00", "12:00"),
            ("Planning", "2026-11-20", "13:00", "14:30"),
            ("Budget", "2026-11-20", "13:30", "15:00"),
            ("Interview", "2026-11-20", "14:00", "15:00"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut e = event();
            (e.uid, e.summary) = (format!("timed-{i}"), title.into());
            e.dtstart = bound(day, from, false).unwrap();
            e.dtend = Some(bound(day, to, false).unwrap());
            let s = app.world_mut().resource_mut::<State>().unwrap();
            s.events.push(e);
        }
        act(app.world_mut(), Action::Mode(mode));
        app.update();
        if mode == Mode::Week {
            let day = date("2026-11-17");
            act(
                app.world_mut(),
                Action::Dragged(None, [(day, 600), (day, 690)]),
            );
            for _ in 0..4 {
                app.update();
            }
            std::thread::sleep(std::time::Duration::from_millis(600));
            crate::ui::visual_tests::render_dark(&mut app, "native-calendar-glass-editor");
            act(app.world_mut(), Action::Cancel);
            let hours = app
                .world()
                .resource::<State>()
                .unwrap()
                .months
                .unwrap()
                .hours;
            app.update();
            let day = hours.day(app.world(), view::date(date("2026-11-16")));
            let r = *app.world().get::<Rect>(day.unwrap().unwrap()).unwrap();
            let y = r.y + r.h * 10. / 24.;
            for (pressed, at) in [(true, [r.x + 30., y]), (false, [r.x + 30. + r.w, y + 80.])] {
                let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
                (p.position, p.pressed, p.down) = (at, pressed, true);
                p.button = PointerButton::Left;
                p.press_at = pressed.then_some(at);
                app.update();
            }
            crate::ui::visual_tests::render_dark(&mut app, "native-calendar-glass-drag");
            let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
            p.down = false;
            app.update();
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
        crate::ui::visual_tests::render_dark(&mut app, &format!("native-calendar-glass-{name}"));
    }
}
