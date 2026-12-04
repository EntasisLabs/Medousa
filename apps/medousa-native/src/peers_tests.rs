use super::*;
use serde_json::json;
fn peer(id: &str) -> Value {
    json!({"workshopId":id,"workshopDeviceId":format!("device-{id}"),"label":format!("Workshop {id}"),"hasSessionToken":true})
}
fn message(id: &str) -> Value {
    json!({"id":format!("message-{id}"),"sinkKind":"peer","workshopId":id,"fromDeviceId":format!("device-{id}"),"toDeviceId":"me","direction":"in","body":"Hey! Shall we look at the native workspace together?","sentAt":"2026-11-19T09:30:00Z","readAt":null})
}
fn app() -> App {
    let mut a = crate::ui::app();
    a.world_mut().insert_resource(Viewport::new(1200., 850.));
    a.update();
    crate::surfaces::select(a.world_mut(), crate::surfaces::SurfaceId::Peers);
    let c = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command: c,
            result: Ok(Response::Snapshot {
                peers: vec![peer("one"), peer("two")],
                messages: vec![message("one"), message("two")],
                warnings: vec![],
            }),
        },
    );
    sync(a.world_mut());
    a
}
fn act(w: &mut World, a: Action) {
    let id = next();
    w.resource_mut::<State>().unwrap().actions.insert(id, a);
    assert!(action(w, &HostIntent::Command(id)));
    sync(w);
}
fn input(w: &mut World, t: &str) {
    let e = w.resource::<State>().unwrap().editor.unwrap();
    w.get_mut::<Label>(e).unwrap().text = t.into();
    sync(w);
}
#[test]
fn attachment_preview_is_read_only_and_stale_peer_reply_is_ignored() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "keep draft");
    act(
        w,
        Action::OpenAttachment(message("one"), "actual-imported.md".into(), false),
    );
    let c = take_commands(w).pop().unwrap();
    act(w, Action::Select("two".into()));
    apply(
        w,
        Update {
            command: c,
            result: Ok(Response::Attachment(
                json!({"vaultNotes":[{"path":"actual-imported.md","content":"private source"}]}),
            )),
        },
    );
    sync(w);
    assert!(w.resource::<State>().unwrap().attachment.is_none());
    act(w, Action::Select("one".into()));
    act(
        w,
        Action::OpenAttachment(message("one"), "actual-imported.md".into(), false),
    );
    let c = take_commands(w).pop().unwrap();
    apply(
        w,
        Update {
            command: c,
            result: Ok(Response::Attachment(
                json!({"vaultNotes":[{"path":"actual-imported.md","content":"<script>never execute</script>"}]}),
            )),
        },
    );
    sync(w);
    assert!(w.has::<Hidden>(w.resource::<State>().unwrap().compose));
    assert!(take_commands(w).is_empty());
    act(w, Action::CloseAttachment);
    assert_eq!(w.resource::<State>().unwrap().draft(), "keep draft");
    assert!(!w.has::<Hidden>(w.resource::<State>().unwrap().compose));
}
#[test]
fn exact_identity_and_unread() {
    let p = Peer::parse(&peer("one")).unwrap();
    assert!(involves(&message("one"), &p));
    assert!(!involves(&message("two"), &p));
    let mut m = message("one");
    assert!(unread(&m));
    m["readAt"] = json!("now");
    assert!(!unread(&m));
    m["readAt"] = Value::Null;
    m["direction"] = json!("out");
    assert!(!unread(&m));
    assert!(!involves(
        &json!({"sinkKind":"peer","workshopId":"one-prefix","fromDeviceId":"device-one"}),
        &p
    ));
}
#[test]
fn drafts_survive_peer_and_surface_switches() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "draft one 🦀");
    act(w, Action::Select("two".into()));
    input(w, "draft two");
    act(w, Action::Select("one".into()));
    assert_eq!(w.resource::<State>().unwrap().draft(), "draft one 🦀");
    crate::surfaces::select(w, crate::surfaces::SurfaceId::Calendar);
    crate::surfaces::select(w, crate::surfaces::SurfaceId::Peers);
    sync(w);
    assert_eq!(w.resource::<State>().unwrap().draft(), "draft one 🦀");
}
#[test]
fn send_completion_does_not_clear_newer_draft_or_other_peer() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "old");
    act(w, Action::Send);
    let c = take_commands(w).pop().unwrap();
    input(w, "newer");
    act(w, Action::Select("two".into()));
    input(w, "other");
    apply(
        w,
        Update {
            command: c,
            result: Ok(Response::Sent(message("one"))),
        },
    );
    sync(w);
    assert_eq!(w.resource::<State>().unwrap().drafts["one"], "newer");
    assert_eq!(w.resource::<State>().unwrap().drafts["two"], "other");
}
#[test]
fn uncertain_send_is_never_retried_and_requires_explicit_unlock() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "keep me");
    act(w, Action::Send);
    let c = take_commands(w).pop().unwrap();
    apply(
        w,
        Update {
            command: c,
            result: Err("timeout".into()),
        },
    );
    sync(w);
    assert!(take_commands(w).is_empty());
    act(w, Action::Send);
    assert!(take_commands(w).is_empty());
    assert_eq!(w.resource::<State>().unwrap().draft(), "keep me");
    act(w, Action::AllowResend);
    act(w, Action::Send);
    assert_eq!(take_commands(w).len(), 1);
}
#[test]
fn refresh_keeps_editor_focus_scroll_and_ignores_stale_reply() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "stable");
    let editor = w.resource::<State>().unwrap().editor.unwrap();
    w.resource_mut::<Focus>().unwrap().entity = Some(editor);
    let thread = w.resource::<State>().unwrap().thread;
    w.get_mut::<Scroll>(thread).unwrap().offset[1] = -50.;
    act(w, Action::Refresh);
    let c = take_commands(w).pop().unwrap();
    apply(
        w,
        Update {
            command: c.clone(),
            result: Err("unavailable".into()),
        },
    );
    sync(w);
    assert_eq!(w.resource::<State>().unwrap().editor, Some(editor));
    assert_eq!(w.resource::<Focus>().unwrap().entity, Some(editor));
    assert_eq!(w.get::<Scroll>(thread).unwrap().offset[1], -50.);
    apply(
        w,
        Update {
            command: c,
            result: Ok(Response::Snapshot {
                peers: vec![],
                messages: vec![],
                warnings: vec![],
            }),
        },
    );
    assert_eq!(w.resource::<State>().unwrap().peers.len(), 2);
}
fn marked(commands: Vec<Command>) -> Vec<String> {
    let read = |c: Command| match c.kind {
        Kind::Read { messages } => messages.iter().map(|m| text(m, "workshopId")).collect(),
        _ => vec![],
    };
    commands.into_iter().flat_map(read).collect()
}
#[test]
fn opening_a_conversation_marks_only_it_read_and_asks_once() {
    let mut a = app();
    let w = a.world_mut();
    assert!(take_commands(w).is_empty());
    act(w, Action::Select("one".into()));
    assert_eq!(marked(take_commands(w)), ["one"]);
    // The daemon may keep saying it is unread.
    act(w, Action::Refresh);
    let command = take_commands(w).pop().unwrap();
    let result = Ok(Response::Snapshot {
        peers: vec![peer("one"), peer("two")],
        messages: vec![message("one"), message("two")],
        warnings: vec![],
    });
    apply(w, Update { command, result });
    sync(w);
    assert!(take_commands(w).is_empty());
}
#[test]
fn enter_sends_the_draft() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "hello");
    take_commands(w);
    let entity = w.resource::<State>().unwrap().editor.unwrap();
    w.resource_mut::<Focus>().unwrap().entity = Some(entity);
    let text = "hello".into();
    send(w, Submitted { entity, text });
    for _ in 0..2 {
        a.update();
    }
    let s = a.world().resource::<State>().unwrap();
    assert!(s.mutation.is_some());
}
#[test]
fn it_looks_for_new_messages_only_while_open() {
    let mut a = app();
    let w = a.world_mut();
    assert!(w.resource::<State>().unwrap().poll.is_some());
    assert!(w.resource::<State>().unwrap().read.is_none());
    send(w, Poll);
    for _ in 0..2 {
        a.update();
    }
    let w = a.world_mut();
    assert!(w.resource::<State>().unwrap().read.is_some());
    take_commands(w);
    w.resource_mut::<State>().unwrap().read = None;
    crate::surfaces::select(w, crate::surfaces::SurfaceId::Calendar);
    sync(w);
    assert!(w.resource::<State>().unwrap().poll.is_none());
    assert!(take_commands(w).is_empty());
}
#[test]
fn searching_filters_as_it_is_typed() {
    let mut a = app();
    let w = a.world_mut();
    let (search, list) = {
        let s = w.resource::<State>().unwrap();
        (s.search, s.list)
    };
    assert_eq!(children_of(w, list).len(), 2);
    w.get_mut::<Label>(search).unwrap().text = "TWO".into();
    sync(w);
    assert_eq!(children_of(w, list).len(), 1);
}
#[test]
fn narrow_back_preserves_draft() {
    let mut a = app();
    let w = a.world_mut();
    w.insert_resource(Viewport::new(620., 850.));
    sync(w);
    assert!(w.has::<Hidden>(w.resource::<State>().unwrap().detail));
    act(w, Action::Select("one".into()));
    input(w, "narrow draft");
    assert!(w.has::<Hidden>(w.resource::<State>().unwrap().sidebar));
    act(w, Action::Back);
    assert!(!w.has::<Hidden>(w.resource::<State>().unwrap().sidebar));
    act(w, Action::Select("one".into()));
    assert_eq!(w.resource::<State>().unwrap().draft(), "narrow draft");
}
fn chat() -> Vec<Value> {
    let now = chrono::Utc::now();
    let mut said = vec![];
    for (i, (minutes, own, body)) in [
        (9000, false, "Hey! Shall we look at the native workspace together?"),
        (8995, true, "Yes please"),
        (1600, true, "I left the notes from this morning in the shared folder. Have a read when you get a minute, there are a couple of open questions at the end."),
        (1599, true, "No rush!"),
        (1590, false, "Reading now"),
        (40, false, "ok these are great"),
        (39, false, "The second question is the big one. I think we should try it both ways and see which one people reach for."),
        (5, true, "Agreed 🙌"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut m = message("one");
        m["id"] = json!(format!("chat-{i}"));
        m["direction"] = json!(if own { "out" } else { "in" });
        m["body"] = json!(body);
        m["sentAt"] = json!((now - chrono::Duration::minutes(minutes)).to_rfc3339());
        said.push(m);
    }
    let mut file = message("one");
    file["id"] = json!("file");
    file["body"] = json!("Here's the plan");
    file["attachment"] = json!({});
    file["attachmentResult"] =
        json!({"summary": "1 note imported", "imported": true, "vaultPaths": ["plan.md"]});
    file["sentAt"] = json!(now.to_rfc3339());
    said.push(file);
    said.push(message("two"));
    said
}
#[test]
#[ignore = "writes deterministic native peer visual fixtures"]
fn export_peers_visuals() {
    use std::sync::Arc;
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (name, width, height, light, selected) in [
        ("wide", 1280, 900, false, true),
        ("light", 1280, 900, true, true),
        ("narrow", 620, 850, false, true),
        ("list", 620, 850, false, false),
        ("empty", 1000, 800, false, false),
    ] {
        let mut a = app();
        a.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
        a.world_mut().insert_resource(engine);
        publish_system_appearance(
            a.world_mut(),
            SystemAppearance {
                dark: Some(!light),
                ..Default::default()
            },
        );
        a.world_mut().resource_mut::<State>().unwrap().messages = chat();
        if name == "empty" {
            let s = a.world_mut().resource_mut::<State>().unwrap();
            s.peers.clear();
            s.messages.clear();
            s.redraw = true;
        }
        if selected {
            act(a.world_mut(), Action::Select("one".into()));
            input(a.world_mut(), "Ayeee! Looking good — let's keep going.");
        }
        for _ in 0..6 {
            rndr_paint::frame(&mut a);
        }
        std::thread::sleep(Duration::from_millis(400));
        rndr_paint::frame(&mut a);
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut a, |w, f| {
            exporter
                .render_frame(Some(w), f, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-peers-{name}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
        let s = a.world().resource::<State>().unwrap();
        let visible = if selected { s.compose } else { s.sidebar };
        let r = a.world().get::<Rect>(visible).unwrap();
        assert!(
            r.x >= 0. && r.x + r.w <= width as f32 + 1. && r.y + r.h <= height as f32 + 1.,
            "{name}: {r:?}"
        );
    }
}

#[test]
fn a_send_outruns_a_refresh_whose_reply_is_then_ignored() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "hello");
    take_commands(w);
    act(w, Action::Refresh);
    let command = take_commands(w).pop().unwrap();
    act(w, Action::Send);
    assert_eq!(take_commands(w).len(), 1);
    let result = Ok(Response::Snapshot {
        peers: vec![],
        messages: vec![],
        warnings: vec![],
    });
    apply(w, Update { command, result });
    assert_eq!(w.resource::<State>().unwrap().peers.len(), 2);
    act(w, Action::Refresh);
    assert!(take_commands(w).is_empty());
}
#[test]
fn edited_then_restored_draft_is_not_cleared_by_old_send() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "same");
    act(w, Action::Send);
    let c = take_commands(w).pop().unwrap();
    input(w, "changed");
    input(w, "same");
    apply(
        w,
        Update {
            command: c,
            result: Ok(Response::Sent(message("one"))),
        },
    );
    sync(w);
    assert_eq!(w.resource::<State>().unwrap().draft(), "same");
}
#[test]
fn ime_blocks_peer_navigation_and_preserves_composition_on_send_completion() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    input(w, "pending");
    act(w, Action::Send);
    let c = take_commands(w).pop().unwrap();
    let e = w.resource::<State>().unwrap().editor.unwrap();
    w.insert(
        e,
        ImePreview {
            text: "界".into(),
            cursor: None,
        },
    );
    act(w, Action::Select("two".into()));
    assert_eq!(
        w.resource::<State>().unwrap().selected.as_deref(),
        Some("one")
    );
    apply(
        w,
        Update {
            command: c,
            result: Ok(Response::Sent(message("one"))),
        },
    );
    sync(w);
    assert_eq!(w.get::<ImePreview>(e).unwrap().text, "界");
    assert_eq!(w.get::<Label>(e).unwrap().text, "pending");
}
#[test]
fn redraw_does_not_accumulate_dead_controls() {
    let mut a = app();
    let w = a.world_mut();
    act(w, Action::Select("one".into()));
    let n = w.resource::<State>().unwrap().actions.len();
    for _ in 0..10 {
        w.resource_mut::<State>().unwrap().redraw = true;
        sync(w);
    }
    assert_eq!(w.resource::<State>().unwrap().actions.len(), n);
}
fn labelled(w: &World, parent: Entity, text: &str) -> Entity {
    let found = |e: &Entity| {
        w.get::<Label>(*e).unwrap().text.contains(text)
            && w.has::<Rect>(*e)
            && crate::surfaces::descendant(w, *e, parent)
    };
    w.entities_with::<Label>().into_iter().find(found).unwrap()
}
#[test]
fn peers_and_messages_have_their_own_menus() {
    use crate::menus::tests::{labels, middle, pick, right_click};
    let mut a = app();
    act(a.world_mut(), Action::Select("one".into()));
    for _ in 0..4 {
        a.update();
    }
    let s = a.world().resource::<State>().unwrap();
    let (list, thread) = (s.list, s.thread);
    let at = middle(a.world(), labelled(a.world(), thread, "Hey!"));
    right_click(&mut a, at);
    assert_eq!(labels(a.world()), ["Copy message"]);
    pick(&mut a, "Copy message");
    let copied = &a.world().resource::<Clipboard>().unwrap().text;
    assert_eq!(copied, message("one")["body"].as_str().unwrap());

    // Marking another peer's messages read leaves this conversation open.
    take_commands(a.world_mut());
    let at = middle(a.world(), labelled(a.world(), list, "Workshop two"));
    right_click(&mut a, at);
    assert_eq!(labels(a.world()), ["Open", "Mark read", "Copy device ID"]);
    run(a.world_mut(), Action::MarkRead("two".into()));
    assert_eq!(marked(take_commands(a.world_mut())), ["two"]);
    pick(&mut a, "Open");
    let s = a.world().resource::<State>().unwrap();
    assert_eq!(s.selected.as_deref(), Some("two"));
}
#[test]
#[ignore = "GPU capture of the peer menu"]
fn peer_menu_visual_acceptance() {
    let mut a = app();
    crate::menus::tests::render(&mut a, "peer-menu", |w| {
        labelled(w, w.resource::<State>().unwrap().list, "Workshop one")
    });
}

#[test]
#[ignore = "GPU capture of peers over a wallpaper"]
fn peers_glass_visual_acceptance() {
    use crate::shell_appearance::{self, Edit, Finish};
    let mut a = app();
    let dir = tempfile::tempdir().unwrap();
    shell_appearance::tests::load_test_wallpaper(&mut a, dir.path());
    shell_appearance::edit(a.world_mut(), Edit::Finish(Finish::Glass));
    let s = a.world_mut().resource_mut::<State>().unwrap();
    s.messages = chat();
    let mut twin = peer("three");
    twin["label"] = json!("Workshop two");
    s.peers.push(Peer::parse(&twin).unwrap());
    act(a.world_mut(), Action::Select("one".into()));
    for _ in 0..4 {
        a.update();
    }
    std::thread::sleep(Duration::from_millis(600));
    crate::ui::visual_tests::render_dark(&mut a, "native-peers-glass");
}
