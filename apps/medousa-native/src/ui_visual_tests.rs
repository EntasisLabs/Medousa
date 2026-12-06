//! Synthetic integrated-shell acceptance; never connects to the daemon.
use super::*;
use std::sync::Arc;

fn fixture() -> (App, tokio::sync::mpsc::UnboundedReceiver<Request>) {
    let mut app = app();
    app.world_mut().insert_resource(Viewport::new(1200., 850.));
    app.update();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let m = app.world_mut().resource_mut::<Model>().unwrap();
    m.commands = Some(tx);
    m.chat.hydrate("s".into(), "a".into(), vec![
        serde_json::json!({"entry_id":"u", "entry_seq":1, "role":"user", "content":"Can we make the native app feel more cohesive without changing how it works?"}),
        serde_json::json!({"entry_id":"a", "entry_seq":2, "role":"assistant", "content":"Absolutely. The strongest improvements are in **hierarchy, rhythm, and consistency**—not a different layout.\n\n### One visual language\n\nThe sidebar stays quiet, the conversation gets a clear reading lane, and the composer becomes one cohesive control.\n\n- Preserve native editing, selection, and keyboard navigation.\n- Keep model, runtime, mode, and behavior controls available.\n- Use opaque surfaces instead of expensive decorative effects.\n\nThe performance checkpoint is saved as `4443ac77`."}),
    ], None).unwrap();
    m.models = vec![("openai-codex".into(), "gpt-6.1-sol".into())];
    m.selected = Some(0);
    m.modes = vec![("coder".into(), "Coder".into(), true)];
    m.mode = Some("coder".into());
    m.sessions = vec![
        ("s".into(), "Native app polish".into()),
        ("other".into(), "RNDR performance".into()),
        ("notes".into(), "Workspace notes and Code".into()),
    ];
    for _ in 0..8 {
        app.update();
    }
    (app, rx)
}

#[test]
fn retained_composer_follows_live_appearance_without_pinning_mount_color() {
    let (mut app, _rx) = fixture();
    // RNDR eases fill changes; this checks where the fill lands, not the fade.
    app.world_mut()
        .insert_resource(rndr_ui::InteractionMotion::snap());
    let ui = *app.world().resource::<Ui>().unwrap();
    let document = app.world().resource::<Model>().unwrap().document;
    for dark in [true, false, true] {
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(dark),
                ..Default::default()
            },
        );
        app.update();
        app.update();
        let w = app.world();
        let expected = visual::color(w, visual::raised());
        // The editor stays clear so the card's fill is drawn once.
        assert_eq!(
            w.get::<Color>(ui.composer.editor),
            Some(&Color::TRANSPARENT)
        );
        // `compose` is the unpainted column wrapper, not the Raised surface.
        assert!(
            children_of(w, ui.compose)
                .iter()
                .any(|e| w.get::<Color>(*e) == Some(&expected))
        );
        assert_eq!(w.resource::<Model>().unwrap().document, document);
        assert_eq!(
            w.resource::<Ui>().unwrap().composer.editor,
            ui.composer.editor
        );
    }
}

#[test]
fn cohesive_composer_geometry_and_header_accessibility() {
    let (mut app, _rx) = fixture();
    for width in [1200., 760., 1600.] {
        app.world_mut().insert_resource(Viewport::new(width, 850.));
        for _ in 0..8 {
            app.update();
        }
        let w = app.world();
        let ui = *w.resource::<Ui>().unwrap();
        let shell = w.get::<Rect>(ui.compose).unwrap();
        let editor = w.get::<Rect>(ui.composer.editor).unwrap();
        let mode = w.get::<Rect>(ui.mode).unwrap();
        assert!(mode.y >= editor.y + editor.h);
        assert!(mode.x >= shell.x && mode.x + mode.w <= shell.x + shell.w + 1.);
        assert!(
            mode.y + mode.h <= shell.y + shell.h + 1.,
            "footer must stay inside centered column"
        );
        let card = children_of(w, ui.compose)
            .into_iter()
            .find(|e| w.has::<Radius>(*e))
            .and_then(|e| w.get::<Rect>(e))
            .unwrap();
        assert!(
            mode.y + mode.h <= card.y + card.h + 1.,
            "agent, mode and behavior share the writing card's control row"
        );
        // Send must stay reachable at every width, not pushed off the card.
        let send = w
            .query::<Semantics>()
            .iter()
            .find(|(_, s)| s.name.as_deref() == Some("Send message"))
            .and_then(|(e, _)| w.get::<Rect>(*e))
            .copied()
            .unwrap();
        assert!(
            send.x + send.w <= card.x + card.w + 1.,
            "send {send:?} escapes card {card:?} at {width}"
        );
        assert!(card.h < 125., "idle card stays compact: {card:?}");
        assert!(shell.x + shell.w <= width);
        for name in ["Toggle conversation sidebar", "Conversation actions"] {
            assert!(
                w.query::<Semantics>()
                    .iter()
                    .any(|(_, semantics)| semantics.name.as_deref() == Some(name))
            );
        }
    }
}

fn behavior_trigger(w: &World) -> Entity {
    let popup = w.resource::<Ui>().unwrap().behavior;
    w.get::<AnchoredPopup>(popup).unwrap().anchor
}
fn settle(app: &mut App) {
    for _ in 0..4 {
        app.update();
    }
}
fn escape(app: &mut App) {
    app.world_mut().resource_mut::<Input>().unwrap().keys =
        vec![KeyEvent::named(NamedKey::Escape, Modifiers::default())];
    app.update();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .keys
        .clear();
    settle(app);
}

#[test]
fn behavior_overlay_is_anchored_stable_and_escape_returns_focus() {
    let (mut app, _rx) = fixture();
    let ui = *app.world().resource::<Ui>().unwrap();
    let trigger = behavior_trigger(app.world());
    for width in [1200., 760.] {
        app.world_mut().insert_resource(Viewport::new(width, 650.));
        settle(&mut app);
        let before = *app.world().get::<Rect>(ui.compose).unwrap();
        eprintln!(
            "ANCHOR {:?} MAIN {:?} COMPOSE {:?}",
            app.world().get::<Rect>(trigger),
            app.world().get::<Rect>(ui.exchange.main),
            app.world().get::<Rect>(ui.compose)
        );
        assert_eq!(
            try_activate(app.world_mut(), trigger),
            ActivationResult::Accepted
        );
        settle(&mut app);
        let w = app.world();
        assert!(!w.has::<Hidden>(ui.behavior));
        assert_eq!(w.resource::<Focus>().unwrap().entity, Some(ui.depth));
        assert_eq!(*w.get::<Rect>(ui.compose).unwrap(), before);
        let r = w.get::<Rect>(ui.behavior).unwrap();
        assert!(
            r.x >= 0. && r.y >= 0. && r.x + r.w <= width && r.y + r.h <= 650.,
            "{r:?}"
        );
        let state = w.get::<SelectionAccess>(trigger).unwrap();
        assert_eq!(state.expanded, Some(true));
        assert_eq!(state.controls, Some(ui.behavior));
        escape(&mut app);
        let w = app.world();
        assert!(w.has::<Hidden>(ui.behavior) && !w.has::<Modal>(ui.behavior));
        assert_eq!(w.resource::<Focus>().unwrap().entity, Some(trigger));
        assert_eq!(
            w.get::<SelectionAccess>(trigger).unwrap().expanded,
            Some(false)
        );
    }
}

#[test]
fn nested_depth_selector_dismisses_inside_out_and_accepts_selection() {
    let (mut app, _rx) = fixture();
    let ui = *app.world().resource::<Ui>().unwrap();
    let trigger = behavior_trigger(app.world());
    assert_eq!(
        try_activate(app.world_mut(), trigger),
        ActivationResult::Accepted
    );
    settle(&mut app);
    let depth = selection::SelectionHandle { root: ui.depth };
    assert_eq!(
        try_activate(app.world_mut(), ui.depth),
        ActivationResult::Accepted
    );
    settle(&mut app);
    let popup = depth.popup(app.world()).unwrap();
    assert!(!app.world().has::<Hidden>(popup));
    escape(&mut app);
    assert!(app.world().has::<Hidden>(popup));
    assert!(!app.world().has::<Hidden>(ui.behavior));
    assert_eq!(
        app.world().resource::<Focus>().unwrap().entity,
        Some(ui.depth)
    );
    assert_eq!(
        try_activate(app.world_mut(), ui.depth),
        ActivationResult::Accepted
    );
    settle(&mut app);
    let option = depth.option(app.world(), OptionId(2)).unwrap();
    assert_eq!(
        try_activate(app.world_mut(), option),
        ActivationResult::Accepted
    );
    settle(&mut app);
    assert_eq!(app.world().resource::<Model>().unwrap().depth, 2);
    assert!(app.world().has::<Hidden>(popup));
    assert!(!app.world().has::<Hidden>(ui.behavior));
    escape(&mut app);
    assert!(app.world().has::<Hidden>(ui.behavior));
}

#[test]
fn outside_click_and_route_change_leave_no_behavior_modal() {
    let (mut app, _rx) = fixture();
    let ui = *app.world().resource::<Ui>().unwrap();
    let trigger = behavior_trigger(app.world());
    for _ in 0..6 {
        eprintln!(
            "ANCHOR {:?} MAIN {:?} COMPOSE {:?}",
            app.world().get::<Rect>(trigger),
            app.world().get::<Rect>(ui.exchange.main),
            app.world().get::<Rect>(ui.compose)
        );
        assert_eq!(
            try_activate(app.world_mut(), trigger),
            ActivationResult::Accepted
        );
        settle(&mut app);
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = [400., 200.];
        input.pointer.press_at = Some(input.pointer.position);
        input.pointer.pressed = true;
        input.pointer.down = true;
        input.pointer.button = PointerButton::Left;
        app.update();
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.pressed = false;
        input.pointer.down = false;
        input.pointer.released = true;
        app.update();
        settle(&mut app);
        assert!(app.world().has::<Hidden>(ui.behavior));
        assert!(!app.world().has::<Modal>(ui.behavior));
    }
    assert_eq!(
        try_activate(app.world_mut(), trigger),
        ActivationResult::Accepted
    );
    settle(&mut app);
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Notes);
    settle(&mut app);
    assert!(app.world().has::<Hidden>(ui.behavior));
    assert!(!app.world().has::<Modal>(ui.behavior));
}

#[test]
fn shared_action_hints_preserve_focus_and_escape_suppression() {
    let (mut app, _rx) = fixture();
    let target = app
        .world()
        .query::<Semantics>()
        .iter()
        .find(|(e, s)| {
            s.name.as_deref() == Some("Toggle conversation sidebar")
                && !app.world().has::<PassivePopup>(*e)
        })
        .unwrap()
        .0;
    let tip = visual::action_hint(app.world_mut(), target, "Toggle conversation sidebar");
    for reduced_motion in [true, false] {
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                reduced_motion,
                ..Default::default()
            },
        );
        request_focus(app.world_mut(), target);
        settle(&mut app);
        assert!(!app.world().has::<Hidden>(tip));
        assert_eq!(
            app.world().resource::<Focus>().unwrap().entity,
            Some(target)
        );
        escape(&mut app);
        assert!(app.world().has::<Hidden>(tip));
        settle(&mut app);
        assert!(app.world().has::<Hidden>(tip));
        let editor = app.world().resource::<Ui>().unwrap().composer.editor;
        request_focus(app.world_mut(), editor);
        settle(&mut app);
    }
}

#[test]
#[ignore = "Assistant image persisted-history GPU acceptance"]
fn assistant_image_visual_acceptance() {
    let (mut app, _rx) = fixture();
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine);
    app.world_mut().resource_mut::<Model>().unwrap().chat.hydrate("s".into(), "a".into(), vec![
        serde_json::json!({"entry_id":"u","entry_seq":1,"role":"user","content":"Can you show me what the calmer layout would look like?"}),
        serde_json::json!({"entry_id":"a","entry_seq":2,"role":"assistant","content":"Here is the conversation-first concept.","parts":[
            {"kind":"text","segment_id":"intro","markdown":"Here is the **conversation-first** concept."},
            {"kind":"tool_run","run_id":"image","tool_name":"cognition_image_view","status":"succeeded","input_summary":"Conversation-first concept","started_at":"2026-11-15T15:00:00Z","artifact_refs":[
                {"role":"output","content_type":"image/png","byte_size":42,"hash64":"h","artifact_id":"art:fixture:concept","label":"Conversation first"}
                ]},
            {"kind":"tool_run","run_id":"image2","started_at":"2026-11-15T15:01:00Z","input_summary":"Alternate views","tool_name":"cognition_image_view","status":"succeeded","artifact_refs":[
                {"role":"output","content_type":"image/png","byte_size":42,"hash64":"i","artifact_id":"art:fixture:second","label":"Alternate"},
                {"role":"output","content_type":"image/png","byte_size":42,"hash64":"j","artifact_id":"art:fixture:third","label":"Detail"},
                {"role":"output","content_type":"image/png","byte_size":42,"hash64":"k","artifact_id":"art:fixture:intermediate","label":"Intermediate"}
            ]},
            {"kind":"text","segment_id":"reply","markdown":"Here are the options."}
        ]}),
    ], None).unwrap();
    let bytes = std::fs::read("verification/concepts/01-conversation-first.png").unwrap();
    let mut exporter = rndr_render::Exporter::new().unwrap();
    for (width, height, suffix) in [(1200, 850, "wide"), (760, 650, "narrow")] {
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(suffix == "wide"),
                ..Default::default()
            },
        );
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        for _ in 0..8 {
            app.update();
        }
        crate::media_preview::resolve_fixture(app.world_mut(), &bytes);
        for _ in 0..12 {
            rndr_paint::frame(&mut app);
        }
        let images: Vec<_> = app
            .world()
            .entities_with::<ImageView>()
            .into_iter()
            .filter(|e| {
                app.world()
                    .get::<Button>(*e)
                    .is_some_and(|b| b.action == "expand-image")
            })
            .collect();
        assert_eq!(
            images.len(),
            2,
            "remaining image is available through overflow"
        );
        let badge = app
            .world()
            .query::<Semantics>()
            .iter()
            .find(|(_, s)| s.name.as_deref() == Some("Show 2 more images"))
            .map(|(e, _)| *e)
            .unwrap();
        assert!(
            app.world().get::<Rect>(badge).unwrap().w <= 49.,
            "overflow is a badge, not a bar"
        );
        let first = app.world().get::<Rect>(images[0]).unwrap();
        let second = app.world().get::<Rect>(images[1]).unwrap();
        assert!((first.y - second.y).abs() < 1. && (first.x - second.x).abs() >= first.w - 1.);
        for image in images {
            let rect = app.world().get::<Rect>(image).unwrap();
            assert!(rect.w > 0. && rect.h > 0. && rect.w <= 600.1 && rect.h <= 340.1);
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-assistant-image-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
        let thumbnail = app
            .world()
            .query::<Button>()
            .iter()
            .find(|(_, b)| b.action == "expand-image")
            .map(|(e, _)| *e)
            .unwrap();
        assert_eq!(
            try_activate(app.world_mut(), thumbnail),
            ActivationResult::Accepted
        );
        settle(&mut app);
        crate::media_preview::resolve_fixture(app.world_mut(), &bytes);
        for _ in 0..12 {
            rndr_paint::frame(&mut app);
        }
        let large = app
            .world()
            .query::<ImageView>()
            .iter()
            .filter_map(|(e, _)| app.world().get::<Rect>(*e))
            .any(|r| r.w > 500. && r.h > 300.);
        assert!(large, "expanded preview must use available window space");
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-image-viewer-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
        let zoom = app
            .world()
            .query::<Semantics>()
            .iter()
            .find(|(e, s)| app.world().has::<Button>(*e) && s.name.as_deref() == Some("Zoom in"))
            .map(|(e, _)| *e)
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                try_activate(app.world_mut(), zoom),
                ActivationResult::Accepted
            );
            settle(&mut app);
        }
        for _ in 0..8 {
            rndr_paint::frame(&mut app);
        }
        let scroll = app
            .world()
            .query::<Scroll>()
            .iter()
            .find(|(e, s)| {
                app.world()
                    .get::<Rect>(*e)
                    .is_some_and(|r| s.content[0] > r.w + 100. && s.content[1] > r.h + 100.)
            })
            .map(|(e, _)| *e)
            .expect("zoom must provide scrollable overflow on both axes");
        app.world_mut().get_mut::<Scroll>(scroll).unwrap().offset = [-50., -50.];
        for _ in 0..4 {
            rndr_paint::frame(&mut app);
        }
        assert_eq!(
            app.world().get::<Scroll>(scroll).unwrap().offset,
            [-50., -50.]
        );
        app.world_mut().resource_mut::<Input>().unwrap().keys =
            vec![KeyEvent::named(NamedKey::Escape, Modifiers::default())];
        settle(&mut app);
        assert!(
            !app.world()
                .query::<Semantics>()
                .iter()
                .any(|(_, s)| s.name.as_deref() == Some("Image preview"))
        );
    }
}

#[test]
#[ignore = "Synthetic integrated Parley/GPU offscreen visual acceptance"]
fn native_polish_visual_acceptance() {
    let (mut app, _rx) = fixture();
    // Capture settled fills; appearance switches below would otherwise catch
    // RNDR's 120 ms fill ease mid-way.
    app.world_mut()
        .insert_resource(rndr_ui::InteractionMotion::snap());
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine.clone());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (width, height, suffix) in [
        (1200, 850, "wide"),
        (760, 650, "narrow"),
        (1600, 950, "large"),
        (1200, 850, "tooltip"),
        (1200, 850, "frameless"),
        (1400, 850, "split"),
        (760, 650, "split-narrow"),
        (1200, 850, "overflow"),
        (1200, 850, "light"),
        (760, 650, "light-zoom"),
        (1200, 850, "dark-zoom"),
        (1200, 850, "behavior"),
        (760, 650, "light-behavior"),
        (760, 650, "depth-popup"),
    ] {
        if suffix.contains("behavior") || suffix == "depth-popup" {
            app = fixture().0;
            app.world_mut().insert_resource(engine.clone());
        }
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(!suffix.starts_with("light")),
                ..Default::default()
            },
        );
        app.world_mut()
            .resource_mut::<UiTheme>()
            .unwrap()
            .reading_scale = if suffix.ends_with("zoom") { 1.5 } else { 1. };
        if suffix == "tooltip" {
            let target = app
                .world()
                .query::<Semantics>()
                .iter()
                .find(|(e, s)| {
                    s.name.as_deref() == Some("Toggle conversation sidebar")
                        && !app.world().has::<PassivePopup>(*e)
                })
                .unwrap()
                .0;
            app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(target);
        } else {
            app.world_mut().resource_mut::<Focus>().unwrap().entity = None;
        }
        app.world_mut().insert_resource(WindowChrome {
            draws_controls: suffix == "frameless",
            ..Default::default()
        });
        if suffix == "split" || suffix == "overflow" {
            let count = if suffix == "split" { 1 } else { 6 };
            for i in 0..count {
                let session = format!("visual-{suffix}-{i}");
                conversations::open(app.world_mut(), Some(session.clone()));
                let generation = app.world().resource::<Model>().unwrap().generation;
                conversations::reply(
                    app.world_mut(),
                    Reply {
                        generation,
                        update: Update::History(
                            session,
                            "a".into(),
                            vec![
                                serde_json::json!({"entry_id":"g", "entry_seq":1,"role":"assistant","content":"A second retained workspace. Its editor, timeline, and draft stay independent."}),
                            ],
                            None,
                        ),
                    },
                );
                for _ in 0..8 {
                    app.update();
                }
            }
            conversations::action(app.world_mut(), if suffix == "split" { 40 } else { 41 });
        }
        if suffix.contains("behavior") || suffix == "depth-popup" {
            for _ in 0..8 {
                rndr_paint::frame(&mut app);
            }
            let trigger = behavior_trigger(app.world());
            assert_eq!(
                try_activate(app.world_mut(), trigger),
                ActivationResult::Accepted
            );
            settle(&mut app);
            if suffix == "depth-popup" {
                let depth = app.world().resource::<Ui>().unwrap().depth;
                try_activate(app.world_mut(), depth);
            }
        }
        for _ in 0..12 {
            rndr_paint::frame(&mut app);
        }
        if suffix.contains("behavior") || suffix == "depth-popup" {
            let popup = app.world().resource::<Ui>().unwrap().behavior;
            assert!(
                !app.world().has::<Hidden>(popup),
                "overlay fixture {suffix} must actually be open; focus={:?}, anchor={:?}, clip={:?}",
                app.world().resource::<Focus>().unwrap().entity,
                app.world().get::<Rect>(behavior_trigger(app.world())),
                app.world().get::<Clip>(behavior_trigger(app.world()))
            );
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        let behavior = app.world().resource::<Ui>().unwrap().behavior;
        close_popup(app.world_mut(), behavior, false);
        image::save_buffer(
            format!("verification/native-shared-polish-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
#[ignore = "Composer long-draft Parley/GPU acceptance"]
fn composer_long_draft_visual_acceptance() {
    let (mut app, _rx) = fixture();
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine);
    let mut exporter = rndr_render::Exporter::new().unwrap();
    for (width, suffix) in [(1200, "wide"), (760, "narrow")] {
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, 850.));
        for _ in 0..8 {
            rndr_paint::frame(&mut app);
        }
        let ui = *app.world().resource::<Ui>().unwrap();
        request_focus(app.world_mut(), ui.composer.editor);
        app.world_mut().resource_mut::<Input>().unwrap().chars = "This is a longer composer draft that should wrap naturally inside the message box, keeping every word and the insertion point visible while I continue typing. ".repeat(3);
        rndr_paint::frame(&mut app);
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .chars
            .clear();
        for _ in 0..8 {
            rndr_paint::frame(&mut app);
        }
        let w = app.world();
        let editor = w.get::<Rect>(ui.composer.editor).unwrap();
        let shell = w.get::<Rect>(ui.compose).unwrap();
        assert!(
            editor.h > 80. && editor.h <= 297.5,
            "bounded growth: {editor:?}"
        );
        assert!(editor.x >= shell.x && editor.x + editor.w <= shell.x + shell.w);
        let caret = w.get::<Caret>(ui.composer.editor).unwrap();
        let layout = w.get::<TextLayout>(ui.composer.editor).unwrap();
        let row = layout
            .lines
            .iter()
            .position(|l| caret.index >= l.start && caret.index <= l.end)
            .expect("caret in visible source window");
        assert!(
            layout.lines[row].y + layout.lines[row].h <= editor.h - 8. + 0.5,
            "caret row {row} outside {editor:?}"
        );
        assert!(layout.lines.iter().all(|l| l.width <= editor.w + 0.5));
        assert!(
            w.get::<Label>(ui.composer.editor)
                .unwrap()
                .text
                .ends_with("typing. ")
        );
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, 850, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-composer-wrap-{suffix}.png"),
            &image.rgba,
            width,
            850,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
fn composer_grows_with_draft_then_shrinks_without_replacing_document() {
    let (mut app, _rx) = fixture();
    let document = app.world().resource::<Model>().unwrap().document;
    let editor = app.world().resource::<Ui>().unwrap().composer;
    request_focus(app.world_mut(), editor.editor);
    app.world_mut().resource_mut::<Input>().unwrap().chars =
        "A long naturally wrapped draft. ".repeat(80);
    for _ in 0..8 {
        app.update();
    }
    let grown = app.world().get::<Rect>(editor.editor).unwrap().h;
    assert!(
        grown > 80. && grown <= 297.5,
        "bounded editor height {grown}"
    );
    {
        let doc = app
            .world_mut()
            .resource_mut::<SourceDocuments>()
            .unwrap()
            .get_mut(document)
            .unwrap();
        doc.reload(doc.revision(), "short draft").unwrap();
    }
    for _ in 0..8 {
        app.update();
    }
    assert_eq!(app.world().resource::<Model>().unwrap().document, document);
    assert!(app.world().get::<Rect>(editor.editor).unwrap().h <= 60.);
    assert_eq!(
        app.world()
            .resource::<SourceDocuments>()
            .unwrap()
            .get(document)
            .unwrap()
            .text(),
        "short draft"
    );
}

#[test]
fn sidebar_search_is_disclosed_and_clears_filter_on_close() {
    let (mut app, _rx) = fixture();
    let ui = *app.world().resource::<Ui>().unwrap();
    assert!(app.world().has::<Hidden>(ui.search));
    action(app.world_mut(), TOGGLE_SEARCH);
    settle(&mut app);
    assert!(!app.world().has::<Hidden>(ui.search));
    assert_eq!(
        app.world().resource::<Focus>().unwrap().entity,
        Some(ui.search)
    );
    app.world_mut().get_mut::<Label>(ui.search).unwrap().text = "Native".into();
    settle(&mut app);
    action(app.world_mut(), TOGGLE_SEARCH);
    settle(&mut app);
    assert!(app.world().has::<Hidden>(ui.search));
    assert!(app.world().get::<Label>(ui.search).unwrap().text.is_empty());
    assert!(
        app.world()
            .resource::<Model>()
            .unwrap()
            .search_query
            .is_empty()
    );
    assert_eq!(
        app.world().resource::<Focus>().unwrap().entity,
        Some(ui.composer.editor)
    );
}

#[test]
fn composer_scrollbar_is_narrow_and_keeps_the_native_target() {
    let (app, _rx) = fixture();
    let w = app.world();
    let ui = w.resource::<Ui>().unwrap();
    let bar = children_of(w, ui.composer.root)
        .into_iter()
        .find(|e| w.has::<Scrollbar>(*e))
        .unwrap();
    assert_eq!(w.get::<Scrollbar>(bar).unwrap().target, ui.composer.editor);
    assert_eq!(w.get::<Layout>(bar).unwrap().width, Size::Px(8.));
    assert!(w.has::<Focusable>(bar));
    assert_eq!(w.get::<Color>(bar), Some(&Color::TRANSPARENT));
}

#[test]
fn composer_expands_during_incremental_typing_and_resize() {
    let (mut app, _rx) = fixture();
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    for _ in 0..4 {
        app.update();
    }
    let ui = *app.world().resource::<Ui>().unwrap();
    let document = app.world().resource::<Model>().unwrap().document;
    request_focus(app.world_mut(), ui.composer.editor);
    let initial = app.world().get::<Rect>(ui.composer.editor).unwrap().h;
    for ch in "A naturally wrapping prompt with enough words to grow while typing. "
        .repeat(8)
        .chars()
    {
        app.world_mut().resource_mut::<Input>().unwrap().chars = ch.to_string();
        app.update();
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .chars
            .clear();
        app.update();
    }
    let wide = *app.world().get::<Rect>(ui.composer.editor).unwrap();
    assert!(wide.h > initial + 40., "{initial} -> {wide:?}");
    app.world_mut().insert_resource(Viewport::new(760., 850.));
    for _ in 0..8 {
        app.update();
    }
    let narrow = *app.world().get::<Rect>(ui.composer.editor).unwrap();
    assert!(
        narrow.h >= wide.h && narrow.h <= 297.5,
        "{wide:?} -> {narrow:?}"
    );
    assert_eq!(app.world().resource::<Model>().unwrap().document, document);
    assert_eq!(
        app.world().resource::<Ui>().unwrap().composer.editor,
        ui.composer.editor
    );
}

#[test]
fn timeline_keeps_one_draggable_scrollbar_without_passive_overlay() {
    let (mut app, _rx) = fixture();
    for _ in 0..3 {
        settle(&mut app);
        let w = app.world();
        let root = w.resource::<Ui>().unwrap().timeline;
        assert!(w.has::<Scroll>(root));
        assert!(!w.has::<ScrollIndicator>(root));
        let bars: Vec<_> = w
            .entities_with::<Scrollbar>()
            .into_iter()
            .filter(|e| w.get::<Scrollbar>(*e).unwrap().target == root)
            .collect();
        assert_eq!(bars.len(), 1);
        assert!(w.has::<Focusable>(bars[0]));
    }
}

#[test]
#[ignore = "Overflowing timeline scrollbar GPU acceptance"]
fn timeline_single_scrollbar_visual_acceptance() {
    let (mut app, _rx) = fixture();
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    let content = "The conversation keeps one draggable scrollbar while the left navigation stays available.\n\n".repeat(40);
    app.world_mut().resource_mut::<Model>().unwrap().chat.hydrate("s".into(), "a".into(), vec![
        serde_json::json!({"entry_id":"u", "entry_seq":1, "role":"user", "content":"Keep the left nav; remove the duplicate scrollbar."}),
        serde_json::json!({"entry_id":"a", "entry_seq":2, "role":"assistant", "content":content}),
    ], None).unwrap();
    let mut exporter = rndr_render::Exporter::new().unwrap();
    for (width, height, suffix) in [(1200, 850, "wide"), (760, 650, "narrow")] {
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        for _ in 0..12 {
            rndr_paint::frame(&mut app);
        }
        let root = app.world().resource::<Ui>().unwrap().timeline;
        let scroll = app.world().get::<Scroll>(root).unwrap();
        assert!(scroll.content[1] > app.world().get::<Rect>(root).unwrap().h);
        assert!(!app.world().has::<ScrollIndicator>(root));
        let bars: Vec<_> = app
            .world()
            .entities_with::<Scrollbar>()
            .into_iter()
            .filter(|e| app.world().get::<Scrollbar>(*e).unwrap().target == root)
            .collect();
        assert_eq!(bars.len(), 1);
        assert_eq!(app.world().get::<Opacity>(bars[0]).unwrap().0, 1.);
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-single-scrollbar-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
#[ignore = "Sealed Forge Reviews Parley/GPU visual acceptance"]
fn native_reviews_visual_acceptance() {
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (width, height, light, changes, confirm, name) in [
        (1200, 850, false, false, false, "summary-wide"),
        (760, 850, false, false, false, "summary-narrow"),
        (1200, 850, false, true, false, "changes-wide"),
        (760, 760, false, true, false, "changes-narrow"),
        (1200, 850, true, true, false, "changes-light"),
        (760, 850, true, false, true, "confirm-narrow"),
    ] {
        let (mut app, _rx) = fixture();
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
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Reviews);
        crate::reviews::take_commands(app.world_mut());
        crate::reviews::tests::seed_visual(app.world_mut(), changes, confirm);
        for _ in 0..4 {
            rndr_paint::frame(&mut app);
        }
        crate::reviews::tests::assert_visual_geometry(app.world(), changes);
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-reviews-{name}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
        if changes {
            let root = app
                .world()
                .query::<Semantics>()
                .into_iter()
                .find(|(_, sem)| sem.name.as_deref() == Some("Sealed changes to src/main.rs"))
                .unwrap()
                .0;
            let port = *app.world().get::<Rect>(root).unwrap();
            let extent = app.world().get::<Scroll>(root).unwrap().content[0];
            assert!(
                extent > port.w + 100.,
                "Long source must establish a horizontal range"
            );
            app.world_mut().get_mut::<Scroll>(root).unwrap().offset[0] = port.w - extent;
            for _ in 0..4 {
                rndr_paint::frame(&mut app);
            }
            assert!(app.world().get::<Scroll>(root).unwrap().offset[0] < -100.);
            let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                exporter
                    .render_frame(Some(world), frame, width, height, 1.)
                    .unwrap()
            });
            image::save_buffer(
                format!("verification/native-reviews-{name}-horizontal-tail.png"),
                &image.rgba,
                image.width,
                image.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
            app.world_mut().get_mut::<Scroll>(root).unwrap().offset[0] = 0.;
            crate::reviews::tests::scroll_visual_diff_to_end(app.world_mut());
            for _ in 0..4 {
                rndr_paint::frame(&mut app);
            }
            crate::reviews::tests::assert_visual_diff_end(app.world());
            crate::reviews::tests::assert_visual_geometry(app.world(), true);
            let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                exporter
                    .render_frame(Some(world), frame, width, height, 1.)
                    .unwrap()
            });
            image::save_buffer(
                format!("verification/native-reviews-{name}-end.png"),
                &image.rgba,
                image.width,
                image.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
            for expanded in [true, false] {
                crate::reviews::tests::visual_accordions(app.world_mut(), expanded);
                for _ in 0..4 {
                    rndr_paint::frame(&mut app);
                }
                let count = app
                    .world()
                    .query::<Semantics>()
                    .into_iter()
                    .filter(|(_, sem)| {
                        sem.name
                            .as_deref()
                            .is_some_and(|n| n.starts_with("Sealed changes to "))
                    })
                    .count();
                assert_eq!(count, if expanded { 2 } else { 0 });
                let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                    exporter
                        .render_frame(Some(world), frame, width, height, 1.)
                        .unwrap()
                });
                image::save_buffer(
                    format!(
                        "verification/native-reviews-{name}-accordions-{}.png",
                        if expanded { "expanded" } else { "collapsed" }
                    ),
                    &image.rgba,
                    image.width,
                    image.height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            for expanded in [false, true] {
                crate::reviews::tests::visual_context(app.world_mut(), expanded);
                for _ in 0..4 {
                    rndr_paint::frame(&mut app);
                }
                let control = if expanded {
                    "Collapse unchanged context"
                } else {
                    "Show unchanged context"
                };
                assert!(
                    app.world()
                        .query::<Label>()
                        .iter()
                        .any(|(_, l)| l.text == control)
                );
                let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                    exporter
                        .render_frame(Some(world), frame, width, height, 1.)
                        .unwrap()
                });
                image::save_buffer(
                    format!(
                        "verification/native-reviews-{name}-context-{}.png",
                        if expanded { "expanded" } else { "collapsed" }
                    ),
                    &image.rgba,
                    image.width,
                    image.height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
        }
    }
}

#[test]
#[ignore = "Empty conversation presence Parley/GPU acceptance"]
fn empty_presence_visual_acceptance() {
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (width, height, suffix) in [
        (1200, 850, "dark"),
        (1200, 850, "light"),
        (760, 650, "narrow"),
    ] {
        let (mut app, _rx) = fixture();
        app.world_mut().insert_resource(engine.clone());
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(suffix != "light"),
                ..Default::default()
            },
        );
        let m = app.world_mut().resource_mut::<Model>().unwrap();
        m.chat
            .hydrate("empty".into(), "a".into(), vec![], None)
            .unwrap();
        app.world_mut().resource_mut::<Focus>().unwrap().entity = None;
        for _ in 0..12 {
            rndr_paint::frame(&mut app);
        }
        let ui = *app.world().resource::<Ui>().unwrap();
        assert!(!app.world().has::<Hidden>(ui.empty_presence));
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-empty-presence-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

/// A workshop with something of every kind.
fn command_center_fixture(w: &mut World) {
    use crate::multiplexer_model::{Edge, Multiplexer, Resource};
    use medousa_types::WorkBoardColumn;
    let note = |path: &str, title: &str, date: &str| {
        serde_json::from_value(
            serde_json::json!({"path":path,"title":title,"modified_at_utc":date}),
        )
        .unwrap()
    };
    crate::notes::set_list(
        w,
        vec![
            note(
                "plans/launch.md",
                "Launch checklist",
                "2026-11-30T09:00:00Z",
            ),
            note("ideas/ranking.md", "Ranking ideas", "2026-11-24T09:00:00Z"),
        ],
    );
    let bot = |id: char, name: &str, about: &str, avatar: &str| {
        serde_json::from_value(serde_json::json!({"schema_version":3,"bot_id":format!("bot_{}", id.to_string().repeat(32)),"owner_profile_id":"user:default","display_name":name,"role_description":about,"avatar_ref":avatar,"primary_manuscript_id":"m","additional_manuscript_ids":[],"memory_scope_id":"memory","revision":7,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"})).unwrap()
    };
    crate::bots::set_roster(
        w,
        vec![
            bot(
                'a',
                "Ada",
                "Your thoughtful coding companion",
                "jellyfish-default",
            ),
            bot(
                'b',
                "Nori",
                "Keeps release notes up to date",
                "starfish-happy",
            ),
        ],
    );
    let work = |title: &str, column, status: &str| workshop_status::Work {
        title: title.into(),
        column,
        status: status.into(),
        session: Some("other".into()),
    };
    workshop_status::set_work(
        w,
        vec![
            work("Index vault notes", WorkBoardColumn::InFlight, "Running"),
            work("Nightly sync", WorkBoardColumn::Blocked, "Needs approval"),
        ],
    );
    let mut m = Multiplexer::default();
    let chat = |id: &str| Resource::Chat {
        session_id: id.into(),
        workshop_id: "a".into(),
    };
    let note = |path: &str| Resource::Note {
        path: path.into(),
        workshop_id: "a".into(),
    };
    m.create_desktop("Research").unwrap();
    m.open(chat("s"), "Native app polish").unwrap();
    m.open(chat("other"), "RNDR performance").unwrap();
    let group = m.active().focused_group;
    m.split_group(group, Edge::Right).unwrap();
    m.open(note("plans/launch.md"), "Launch checklist").unwrap();
    let group = m.active().focused_group;
    m.split_group(group, Edge::Bottom).unwrap();
    m.open(note("ideas/ranking.md"), "Ranking ideas").unwrap();
    m.create_desktop("Launch").unwrap();
    crate::multiplexer::set_desktops(w, m);
    let server = |name: &str, address: &str| crate::terminal::Server {
        id: name.into(),
        name: name.into(),
        address: address.into(),
    };
    crate::terminal::set_servers(
        w,
        crate::terminal::Servers::Ready(vec![
            server("Build box", "ada@build.local"),
            server("Media server", "ada@media.local:2222"),
        ]),
    );
    use command_catalog::Target;
    command_memory::toggle(w, &Target::Chat("other".into()), "RNDR performance");
    command_memory::toggle(
        w,
        &Target::Note("plans/launch.md".into()),
        "Launch checklist",
    );
}

#[test]
#[ignore = "Command palette Parley/GPU acceptance"]
fn command_palette_visual_acceptance() {
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    let cases = [
        (1200, 850, true, None, "dark"),
        (1200, 850, false, None, "light"),
        (1200, 850, true, Some("no"), "search"),
        (1200, 850, true, Some(""), "desktop"),
        (760, 540, true, None, "small"),
        (1200, 850, true, Some("Quarterly plan"), "prompt"),
        (1200, 850, false, Some("ran"), "notes"),
        (1200, 850, true, Some(""), "servers"),
        (1200, 850, true, None, "activity"),
        (760, 540, false, None, "activity-small"),
        (1200, 850, false, Some("task"), "activity-search"),
    ];
    for (width, height, dark, query, suffix) in cases {
        let (mut app, _rx) = fixture();
        command_center_fixture(app.world_mut());
        app.world_mut()
            .insert_resource(rndr_ui::InteractionMotion::snap());
        app.world_mut().insert_resource(engine.clone());
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(dark),
                ..Default::default()
            },
        );
        for _ in 0..8 {
            rndr_paint::frame(&mut app);
        }
        if suffix.starts_with("activity") {
            workshop_activity::set(app.world_mut(), activity_tree::tests::busy());
            for row in ["session:plan", "card:research"] {
                workshop_activity::expand(app.world_mut(), row, Some(true));
            }
            command_palette::open_activity(app.world_mut());
        } else {
            command_palette::open(app.world_mut());
        }
        use command_catalog::{Prompt, Step};
        let step = match suffix {
            "prompt" => Some(Step::Prompt(Prompt::Note)),
            "notes" => Some(Step::Notes),
            "servers" => Some(Step::Servers),
            _ => None,
        };
        if let Some(step) = step.clone() {
            command_palette::enter(app.world_mut(), step);
        }
        match query {
            Some("") if step.is_some() => {}
            Some("") => command_palette::search_desktop(app.world_mut(), 1),
            Some(text) => {
                let palette = command_palette::handle(app.world());
                palette.set_query(app.world_mut(), text).unwrap();
            }
            None => {}
        }
        // Let RNDR's popup entrance ease finish so the capture is settled.
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            rndr_paint::frame(&mut app);
        }
        assert!(command_palette::handle(app.world()).is_open(app.world()));
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-command-palette-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
fn icon_buttons_are_one_square_shape_with_a_centred_glyph() {
    let (mut app, _rx) = fixture();
    for surface in [
        crate::surfaces::SurfaceId::Chat,
        crate::surfaces::SurfaceId::Notes,
        crate::surfaces::SurfaceId::Code,
        crate::surfaces::SurfaceId::Calendar,
    ] {
        crate::surfaces::select(app.world_mut(), surface);
        for _ in 0..8 {
            app.update();
        }
        let w = app.world();
        let mut checked = 0;
        for (e, label) in w.query::<Label>().iter() {
            let mut chars = label.text.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                continue;
            };
            if !rndr_core::is_icon_scalar(ch) {
                continue;
            }
            let (mut node, mut root, mut shown) = (*e, None, true);
            loop {
                shown &= !w.has::<Hidden>(node);
                if root.is_none() && w.has::<Button>(node) {
                    root = Some(node);
                }
                match w.get::<Parent>(node) {
                    Some(p) => node = p.entity,
                    None => break,
                }
            }
            let (Some(root), true) = (root, shown) else {
                continue;
            };
            // A tab's glyphs are sized and placed with the tab itself.
            if w.get::<Parent>(*e).is_some_and(|p| w.has::<Tab>(p.entity))
                || w.get::<Parent>(root)
                    .is_some_and(|p| w.has::<Tab>(p.entity))
            {
                continue;
            }
            let (r, l) = (*w.get::<Rect>(root).unwrap(), *w.get::<Rect>(*e).unwrap());
            // Full-width rows (disclosures) lead with their glyph by design.
            if r.w > 48. || r.w < 1. {
                continue;
            }
            assert_eq!((l.w, l.h), (visual::ACTION_ICON, visual::ACTION_ICON));
            let name = w.get::<Semantics>(root).and_then(|s| s.name.as_deref());
            if r.w >= 24. && name != Some("Send message") {
                let size = if matches!(name, Some("Customize navigation" | "Your profile")) {
                    crate::surfaces::NAV_TARGET
                } else {
                    visual::ACTION_SIZE
                };
                assert_eq!((r.w, r.h), (size, size), "{surface:?} {name:?}");
            }
            let dx = (l.x + l.w / 2.) - (r.x + r.w / 2.);
            let dy = (l.y + l.h / 2.) - (r.y + r.h / 2.);
            assert!(
                dx.abs() < 0.6 && dy.abs() < 0.6,
                "{surface:?} {:?} off centre by ({dx}, {dy})",
                w.get::<Semantics>(root).and_then(|s| s.name.clone())
            );
            checked += 1;
        }
        assert!(checked > 0, "{surface:?} has icon buttons");
    }
}

#[test]
fn destination_sidebars_collapse_expand_and_resize_like_chat() {
    let (mut app, _rx) = fixture();
    for surface in [
        crate::surfaces::SurfaceId::Notes,
        crate::surfaces::SurfaceId::Code,
        crate::surfaces::SurfaceId::Create,
        crate::surfaces::SurfaceId::Reviews,
        crate::surfaces::SurfaceId::Calendar,
        crate::surfaces::SurfaceId::Peers,
        crate::surfaces::SurfaceId::Settings,
    ] {
        crate::surfaces::select(app.world_mut(), surface);
        for _ in 0..8 {
            app.update();
        }
        let sidebar_rect = |app: &App| {
            let w = app.world();
            let root = crate::surfaces::root(w, surface).unwrap();
            let mut stack = vec![root];
            while let Some(e) = stack.pop() {
                if w.has::<visual::DocumentSidebar>(e) || w.has::<visual::SidebarPane>(e) {
                    let mut n = e;
                    let mut shown = true;
                    loop {
                        shown &= !w.has::<Hidden>(n);
                        match w.get::<Parent>(n) {
                            Some(p) => n = p.entity,
                            None => break,
                        }
                    }
                    return shown.then(|| *w.get::<Rect>(e).unwrap());
                }
                stack.extend(children_of(w, e));
            }
            None
        };
        let before = sidebar_rect(&app).expect("sidebar shown");
        assert!(
            (before.w - crate::workspace::SIDE_DEFAULT).abs() < 1.,
            "{surface:?} {before:?}"
        );
        // Collapse and expand by clicking the band's toggle, through the same
        // pointer and intent routing a real click takes.
        let click = |app: &mut App| {
            let w = app.world();
            let r = w
                .query::<Semantics>()
                .iter()
                .filter(|(e, s)| {
                    s.name.as_deref() == Some("Toggle sidebar")
                        && w.has::<Button>(*e)
                        && !w.has::<Hidden>(*e)
                })
                .filter_map(|(e, _)| w.get::<Rect>(*e).filter(|r| r.w > 0.).copied())
                .next()
                .expect("the band's sidebar toggle");
            let at = [r.x + r.w / 2., r.y + r.h / 2.];
            let input = app.world_mut().resource_mut::<Input>().unwrap();
            input.pointer.position = at;
            input.pointer.press_at = Some(at);
            input.pointer.pressed = true;
            input.pointer.down = true;
            input.pointer.button = PointerButton::Left;
            app.update();
            let input = app.world_mut().resource_mut::<Input>().unwrap();
            input.pointer.pressed = false;
            input.pointer.press_at = None;
            input.pointer.down = false;
            input.pointer.released = true;
            app.update();
            app.world_mut()
                .resource_mut::<Input>()
                .unwrap()
                .pointer
                .released = false;
            for _ in 0..2 {
                app.update();
            }
            // A destination that re-renders on its own (Peers refreshes) must
            // not bring a collapsed sidebar back.
            crate::peers::redraw_fixture(app.world_mut());
            for _ in 0..3 {
                app.update();
            }
        };
        click(&mut app);
        assert!(sidebar_rect(&app).is_none(), "{surface:?} collapsed");
        click(&mut app);
        let open = sidebar_rect(&app).expect("expanded");
        // Expanded navigation starts below the full-width titlebar.
        let band = *app
            .world()
            .get::<Rect>(chrome::band(app.world()).unwrap())
            .unwrap();
        assert!(
            band.y + band.h <= open.y + 1.,
            "{surface:?} band {band:?} over {open:?}"
        );
        // Drag its divider 60pt wider.
        let w = app.world();
        let sash = w
            .query::<Semantics>()
            .iter()
            .filter(|(e, s)| s.name.as_deref() == Some("Sidebar width") && !w.has::<Hidden>(*e))
            .filter_map(|(e, _)| w.get::<Rect>(*e).filter(|r| r.w > 0.).copied())
            .find(|r| (r.x - (before.x + before.w)).abs() < 2.)
            .expect("a divider after the sidebar");
        let at = [sash.x + sash.w / 2., sash.y + sash.h / 2.];
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = at;
        input.pointer.press_at = Some(at);
        input.pointer.pressed = true;
        input.pointer.down = true;
        input.pointer.button = PointerButton::Left;
        app.update();
        for step in 1..=6 {
            let input = app.world_mut().resource_mut::<Input>().unwrap();
            input.pointer.position = [at[0] + step as f32 * 10., at[1]];
            input.pointer.press_at = None;
            input.pointer.pressed = false;
            app.update();
        }
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .pointer
            .down = false;
        for _ in 0..3 {
            app.update();
        }
        let after = sidebar_rect(&app).unwrap();
        assert!(
            (after.w - before.w - 60.).abs() < 2.,
            "{surface:?} {before:?} -> {after:?}"
        );
        let i = [
            "notes", "code", "create", "reviews", "calendar", "peers", "settings",
        ]
        .iter()
        .position(|n| format!("{surface:?}").to_lowercase() == *n)
        .unwrap();
        let saved = app
            .world()
            .resource::<workspace::Workspace>()
            .unwrap()
            .prefs
            .sides[i];
        assert!(
            (saved.width - after.w).abs() < 1. && saved.open,
            "{surface:?} {saved:?}"
        );
    }
}

/// A turn with two tool rounds: the first a mix of shell and reads with one
/// failure, the second larger. Calls carry an `intent` like the coder's.
fn tool_rounds() -> serde_json::Value {
    let intents = [
        "Inspect icon and packaging configuration",
        "Read desktop example and packaging script",
        "Trace runtime identity and startup",
        "Find native naming and build configuration",
        "Choose platform integration surface",
        "Confirm winit exports and build features",
    ];
    let mut parts = vec![
        serde_json::json!({"kind":"text","segment_id":"intro","markdown":"Let me look at how icons are registered today."}),
    ];
    for (i, intent) in intents.iter().enumerate() {
        let tool = if i == 1 {
            "cognition_coder_read_batch"
        } else {
            "cognition_coder_shell_run"
        };
        parts.push(serde_json::json!({"kind":"tool_run","run_id":format!("a{i}"),"tool_name":tool,
            "status": if i == 3 { "failed" } else { "succeeded" }, "tool_round":1,
            "input_summary": intent, "started_at":"2026-11-15T15:00:00Z",
            "input_params":[{"key":"intent","value":intent},{"key":"command","value":"rg -n \"set_window_icon|bundle_identifier\" crates apps --glob '*.rs'"}],
            "output_summary": if i == 3 { "exit 2: rg: apps/medousa-native/build.rs: No such file or directory".to_string() } else { format!("crates/rndr_core/src/desktop.rs:212: fn set_window_icon(&self, rgba: &[u8])\n… {} matches", 3 + i) }}));
    }
    parts.push(serde_json::json!({"kind":"text","segment_id":"mid","markdown":"`rndr` can set the running app's Dock icon; the bundle icon is still app-owned."}));
    for i in 0..9 {
        parts.push(serde_json::json!({"kind":"tool_run","run_id":format!("b{i}"),"tool_name":"cognition_coder_shell_run",
            "status":"succeeded","tool_round":2,"input_summary":format!("Check platform export {i}"),"started_at":"2026-11-15T15:01:00Z",
            "input_params":[{"key":"intent","value":format!("Check platform export {i}")}],"output_summary":"ok"}));
    }
    parts.push(serde_json::json!({"kind":"text","segment_id":"reply","markdown":"**Short answer:** yes for the running Dock icon, not yet for a shipped bundle icon.\n\n| Platform | What works today | What's still app-owned |\n|---|---|---|\n| macOS | `rndr::set_app_icon` sets the Dock and Cmd+Tab icon. | Each app's bundle ID and bundled icon. |"}));
    serde_json::json!({"entry_id":"a","entry_seq":2,"role":"assistant","content":"Short answer.","parts":parts})
}

#[test]
#[ignore = "Tool activity presentation GPU acceptance"]
fn tool_activity_stream_and_history_visual_acceptance() {
    let (mut app, _rx) = fixture();
    let mut parts = vec![
        serde_json::json!({"kind":"text","segment_id":"intro","markdown":"I’ll check the checkout and run the build."}),
    ];
    for (i, (tool, request, status)) in [
        ("shell_session_run", serde_json::json!({"intent":"Inspect the checkout before building","command":"git status -sb"}), "succeeded"),
        ("shell_session_run", serde_json::json!({"command":"git worktree list --porcelain"}), "succeeded"),
        ("shell_session_run", serde_json::json!({"poll":true,"session_id":"build"}), "succeeded"),
        ("shell_session_run", serde_json::json!({"poll":true,"session_id":"build"}), "succeeded"),
        ("schema", serde_json::json!({"types":["turn.finish"]}), "succeeded"),
        ("shell_session_run", serde_json::json!({"reason":"Verify the release build","command":"cargo build --release"}), "running"),
        ("store_read", serde_json::json!({"action":"work.get"}), "failed"),
        ("shell_session_run", serde_json::json!({"command":"git status --short --branch"}), "succeeded"),
        ("shell_session_run", serde_json::json!({"command":"git log -8 --oneline"}), "succeeded"),
        ("shell_session_run", serde_json::json!({"command":"git worktree list --porcelain | sed -n '1,8p'"}), "succeeded"),
        ("store_read", serde_json::json!({"action":"assignment.get"}), "succeeded"),
        ("schema", serde_json::json!({"types":["turn.checkpoint","assignment.get"]}), "succeeded"),
        ("turn", serde_json::json!({"reason":"Record the completed checkout inspection"}), "succeeded"),
    ].into_iter().enumerate() {
        parts.push(serde_json::json!({"kind":"tool_run","run_id":format!("call-{i}"),"tool_name":format!("cognition_{tool}"),"tool_round":1,"status":status,"input_summary":request.to_string(),"started_at":"2026-12-01T12:00:00Z"}));
    }
    app.world_mut().resource_mut::<Model>().unwrap().chat.hydrate("s".into(), "a".into(), vec![
        serde_json::json!({"entry_id":"a","entry_seq":1,"role":"assistant","content":"","parts":parts}),
    ], None).unwrap();
    settle(&mut app);
    let trigger = app
        .world()
        .query::<Semantics>()
        .into_iter()
        .find(|(_, s)| {
            s.name
                .as_deref()
                .is_some_and(|n| n.starts_with("Open tool activity:"))
        })
        .unwrap()
        .0;
    assert_eq!(
        try_activate(app.world_mut(), trigger),
        ActivationResult::Accepted
    );
    let nord = crate::theme::resolve("nord");
    app.world_mut()
        .resource_mut::<rndr_ui::UiTheme>()
        .unwrap()
        .palette = nord.palette;
    app.world_mut().insert_resource(nord.radii);
    render_dark(&mut app, "native-tool-activity");
    assert!(
        app.world()
            .query::<Semantics>()
            .into_iter()
            .any(|(_, s)| s.name.as_deref() == Some("Expand Check shell session ×2"))
    );
}

#[test]
#[ignore = "Tool thread panel GPU acceptance"]
fn tool_thread_visual_acceptance() {
    let (mut app, _rx) = fixture();
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine);
    app.world_mut().resource_mut::<Model>().unwrap().chat.hydrate("s".into(), "a".into(), vec![
        serde_json::json!({"entry_id":"u","entry_seq":1,"role":"user","content":"ok now do we support proper icon registration for apps? for dock, os icon you know?"}),
        tool_rounds(),
    ], None).unwrap();
    let mut exporter = rndr_render::Exporter::new().unwrap();
    for (width, height, suffix) in [
        (1300, 850, "wide"),
        (1210, 850, "mid"),
        (820, 700, "narrow"),
        (1210, 560, "short"),
    ] {
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(suffix != "narrow"),
                ..Default::default()
            },
        );
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        settle(&mut app);
        settle(&mut app);
        let w = app.world();
        let ui = *w.resource::<Ui>().unwrap();
        if w.query::<Semantics>()
            .iter()
            .all(|(_, s)| s.name.as_deref() != Some("Tool activity"))
        {
            // The first round's summary: the one higher in the transcript.
            let pill = w
                .query::<Semantics>()
                .iter()
                .filter(|(_, s)| {
                    s.name
                        .as_deref()
                        .is_some_and(|n| n.starts_with("Open tool activity:"))
                })
                .map(|(e, _)| *e)
                .min_by(|a, b| {
                    let y = |e: &Entity| w.get::<Rect>(*e).map_or(f32::MAX, |r| r.y);
                    y(a).total_cmp(&y(b))
                })
                .expect("round summary is in the transcript");
            assert_eq!(
                try_activate(app.world_mut(), pill),
                ActivationResult::Accepted
            );
            settle(&mut app);
            let row = app
                .world()
                .query::<Semantics>()
                .iter()
                .find(|(_, s)| {
                    s.name
                        .as_deref()
                        .is_some_and(|n| n.starts_with("Expand Find native naming"))
                })
                .map(|(e, _)| *e)
                .expect("the failed call is listed by its intent");
            assert_eq!(
                try_activate(app.world_mut(), row),
                ActivationResult::Accepted
            );
        }
        // Focus scroll-into-view while the lane narrows used to leave the
        // transcript shifted sideways, cut off on the left.
        let timeline = app.world().resource::<Ui>().unwrap().timeline;
        app.world_mut().get_mut::<Scroll>(timeline).unwrap().offset[0] = -300.;
        for _ in 0..12 {
            rndr_paint::frame(&mut app);
        }
        assert_eq!(app.world().get::<Scroll>(timeline).unwrap().offset[0], 0.);
        // The panel's list scrolls with exactly one scrollbar.
        let body = app
            .world()
            .query::<Semantics>()
            .iter()
            .find(|(_, s)| s.name.as_deref() == Some("Tool activity"))
            .map(|(e, _)| *e)
            .unwrap();
        let bars = app
            .world()
            .query::<Scrollbar>()
            .iter()
            .filter(|(e, _)| {
                let mut e = *e;
                loop {
                    if e == body {
                        break true;
                    }
                    match app.world().get::<Parent>(e) {
                        Some(p) => e = p.entity,
                        None => break false,
                    }
                }
            })
            .count();
        assert_eq!(bars, 0, "no extra rail beside the toolkit's indicator");
        let w = app.world();
        let panel = w
            .query::<Semantics>()
            .iter()
            .find(|(_, s)| s.name.as_deref() == Some("Tool activity"))
            .map(|(e, _)| *w.get::<Rect>(*e).unwrap())
            .unwrap();
        let timeline = *w.get::<Rect>(ui.timeline).unwrap();
        let editor = *w.get::<Rect>(ui.composer.editor).unwrap();
        let sidebar = *w.get::<Rect>(ui.sidebar).unwrap();
        assert!(panel.x + panel.w <= width as f32 + 0.5, "{panel:?}");
        let main = *w.get::<Rect>(ui.exchange.main).unwrap();
        let dock = *w
            .get::<Rect>(w.get::<Parent>(ui.exchange.main).unwrap().entity)
            .unwrap();
        eprintln!(
            "GEOM {suffix} dock={dock:?} main={main:?} timeline={timeline:?} panel={panel:?} editor={editor:?} sidebar={sidebar:?}"
        );
        if suffix == "wide" {
            // Docked: the conversation and its composer narrow beside it.
            assert!(
                timeline.x + timeline.w <= panel.x + 0.5,
                "{timeline:?} {panel:?}"
            );
            assert!(editor.x + editor.w <= panel.x + 0.5, "{editor:?} {panel:?}");
            assert!(
                timeline.x >= sidebar.x + sidebar.w - 0.5,
                "{timeline:?} {sidebar:?}"
            );
            assert!(
                panel.y <= timeline.y + 0.5 && panel.y + panel.h >= editor.y + editor.h - 0.5,
                "{panel:?}"
            );
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-tool-thread-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
#[ignore = "Landing states of each destination, Parley/GPU offscreen"]
fn destination_landing_visual_acceptance() {
    use crate::surfaces::SurfaceId;
    let mut app = app();
    app.world_mut().insert_resource(Viewport::new(1200., 800.));
    app.world_mut()
        .insert_resource(rndr_ui::InteractionMotion::snap());
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    publish_system_appearance(
        app.world_mut(),
        SystemAppearance {
            dark: Some(true),
            ..Default::default()
        },
    );
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    app.update();
    for (surface, name) in [
        (SurfaceId::Code, "code"),
        (SurfaceId::Reviews, "reviews"),
        (SurfaceId::Create, "create"),
        (SurfaceId::Terminal, "terminal"),
        (SurfaceId::Artifacts, "artifacts"),
    ] {
        crate::surfaces::select(app.world_mut(), surface);
        for _ in 0..10 {
            app.update();
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, 1200, 800, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-landing-{name}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
#[ignore = "Single-line and wrapped user bubble GPU acceptance"]
fn user_bubble_alignment_visual_acceptance() {
    let (mut app, _rx) = fixture();
    app.world_mut().resource_mut::<Model>().unwrap().chat.hydrate("s".into(), "a".into(), vec![
        serde_json::json!({"entry_id":"u1","entry_seq":1,"role":"user","content":"Looks good"}),
        serde_json::json!({"entry_id":"u2","entry_seq":2,"role":"user","content":"ayeeee perfect! okay could you do me a favor and clean up disk from all the worktrees we used"}),
    ], None).unwrap();
    render_dark(&mut app, "native-user-bubble-alignment");
    let world = app.world();
    let views = world.query::<MarkdownView>();
    let bubble = |needle: &str| {
        let (view, _) = views
            .iter()
            .find(|(_, view)| view.source().contains(needle))
            .unwrap();
        *world
            .get::<Rect>(world.get::<Parent>(*view).unwrap().entity)
            .unwrap()
    };
    let short = bubble("Looks good");
    let wrapped = bubble("worktrees");
    let viewport = world
        .get::<Rect>(world.resource::<Ui>().unwrap().timeline)
        .unwrap();
    assert!(short.h < 50., "short message wrapped");
    assert!(wrapped.h > short.h + 15.);
    assert!((short.x + short.w - wrapped.x - wrapped.w).abs() <= 1.);
    assert!(wrapped.x + wrapped.w <= viewport.x + viewport.w);
}

/// Settle `app` in dark mode and save `verification/{name}.png` at 1200×800.
pub(crate) fn render_dark(app: &mut App, name: &str) {
    render_sized(app, name, 1200, 800);
}
pub(crate) fn render_sized(app: &mut App, name: &str, width: u32, height: u32) {
    render_sized_as(app, name, width, height, true);
}

/// [`render_sized`] in a dark or light system appearance.
pub(crate) fn render_sized_as(app: &mut App, name: &str, width: u32, height: u32, dark: bool) {
    app.world_mut()
        .insert_resource(Viewport::new(width as f32, height as f32));
    app.world_mut()
        .insert_resource(rndr_ui::InteractionMotion::snap());
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    publish_system_appearance(
        app.world_mut(),
        SystemAppearance {
            dark: Some(dark),
            ..Default::default()
        },
    );
    for _ in 0..10 {
        app.update();
    }
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    let (_, image) = rndr_paint::frame_with_snapshot_frame(app, |world, frame| {
        exporter
            .render_frame(Some(world), frame, width, height, 1.)
            .unwrap()
    });
    image::save_buffer(
        format!("verification/{name}.png"),
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
}

#[test]
#[ignore = "Chat code cards GPU acceptance"]
fn chat_code_cards_visual_acceptance() {
    let (mut app, _rx) = fixture();
    let markdown = "The workshop returned this error.\n\n```text\nport failure: daemon 403 Forbidden: session host returned 403 Forbidden: environment drifted after seal: shell cwd requires an open attached-checkout project.\n```\n\nPackage the native app from the repository.\n\n```bash\ncd /Users/theelevators/medousa/Medousa\nsh scripts/package-native-macos.sh\n```\n\nCurrent assignments\n\n```\nlinux-mini                     2 running\n├─ Fix RabbitMQ redelivery     Running\n│  Codex · p10-rabbitmq\n└─ Verify gRPC recovery        In review\n   Medousa Coder · p10-grpc\n```";
    app.world_mut().resource_mut::<Model>().unwrap().chat.hydrate("cards".into(),"a".into(),vec![serde_json::json!({"entry_id":"examples","entry_seq":1,"role":"assistant","content":markdown})],None).unwrap();
    render_dark(&mut app, "native-chat-code-cards");
    app.world_mut().insert_resource(Viewport::new(760., 700.));
    publish_system_appearance(
        app.world_mut(),
        SystemAppearance {
            dark: Some(false),
            ..Default::default()
        },
    );
    for _ in 0..10 {
        rndr_paint::frame(&mut app);
    }
    let mut exporter = rndr_render::Exporter::new().unwrap();
    let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |w, f| {
        exporter.render_frame(Some(w), f, 760, 700, 1.).unwrap()
    });
    image::save_buffer(
        "verification/native-chat-code-cards-narrow.png",
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
    let w = app.world();
    let viewport = w.get::<Rect>(w.resource::<Ui>().unwrap().timeline).unwrap();
    let mut count = 0;
    for (entity, _) in w.query::<Selectable>().iter() {
        let body = w.get::<Parent>(*entity).unwrap().entity;
        let panel = w.get::<Parent>(body).unwrap().entity;
        let rect = w.get::<Rect>(panel).unwrap();
        assert!(rect.x + rect.w <= viewport.x + viewport.w + 1.);
        count += 1;
    }
    assert_eq!(count, 3);
}

#[test]
#[ignore = "Native chat table-copy action visual acceptance"]
fn chat_table_copy_visual_acceptance() {
    let (mut app, _rx) = fixture();
    let clock = ManualClock::handle();
    app.set_clock(clock.clone());
    let settle = |app: &mut App| {
        for _ in 0..20 {
            clock.advance(std::time::Duration::from_millis(16));
            app.update();
        }
    };
    app.world_mut().resource_mut::<Model>().unwrap().chat.hydrate("tables".into(),"a".into(),vec![
        serde_json::json!({"entry_id":"summary","entry_seq":1,"role":"assistant","content":"Here are the results from the workshop.\n\n| Component | Owner | Status |\n| --- | --- | --- |\n| Session catalog | Medousa | Verified |\n| Native sidebar | Codex | In review |"})
    ],None).unwrap();
    settle(&mut app);
    let w = app.world();
    let control = |name| {
        w.query::<Semantics>()
            .iter()
            .find_map(|(e, s)| {
                (s.name.as_deref() == Some(name) && w.has::<Button>(*e)).then_some(*e)
            })
            .unwrap()
    };
    let copy = control("Copy message");
    let table = control("Copy table");
    let opacity = |app: &App, e| app.world().get::<Opacity>(e).unwrap().0;
    assert_eq!((opacity(&app, copy), opacity(&app, table)), (0., 0.));
    let at = w.get::<Rect>(table).unwrap();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .pointer
        .position = [at.x + 4., at.y + 4.];
    settle(&mut app);
    render_dark(&mut app, "native-chat-table-copy");
    assert_eq!((opacity(&app, copy), opacity(&app, table)), (1., 1.));
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .pointer
        .position = [0., 0.];
    settle(&mut app);
    assert_eq!((opacity(&app, copy), opacity(&app, table)), (0., 0.));
    app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(table);
    settle(&mut app);
    assert_eq!(opacity(&app, table), 1.);
}

#[test]
#[ignore = "Native navigation frame expanded and collapsed visual acceptance"]
fn navigation_frame_visual_acceptance() {
    let (mut app, _rx) = fixture();
    app.world_mut()
        .resource_mut::<Model>()
        .unwrap()
        .sidebar_open = true;
    render_dark(&mut app, "native-navigation-frame-expanded");
    app.world_mut()
        .resource_mut::<Model>()
        .unwrap()
        .sidebar_open = false;
    render_dark(&mut app, "native-navigation-frame-collapsed");
    for (surface, capture) in [
        (
            crate::surfaces::SurfaceId::Reviews,
            "native-navigation-frame-reviews",
        ),
        (
            crate::surfaces::SurfaceId::Workspace,
            "native-navigation-frame-workspace",
        ),
    ] {
        crate::surfaces::select(app.world_mut(), surface);
        render_dark(&mut app, capture);
    }
}

#[test]
#[ignore = "GPU wallpaper and material acceptance"]
fn popover_frost_visual_acceptance() {
    use crate::shell_appearance::{self, Edit, Finish};
    use rndr_ui::menu::{MenuAt, MenuEntry, MenuItem, open_menu_with};
    let dir = tempfile::tempdir().unwrap();
    let mut captures = vec![];
    for (finish, name) in [(Finish::Solid, "menu-solid"), (Finish::Glass, "menu-glass")] {
        let (mut app, _rx) = fixture();
        shell_appearance::tests::load_test_wallpaper(&mut app, dir.path());
        shell_appearance::edit(app.world_mut(), Edit::Finish(finish));
        // Settle the look first, so the menu opens under it.
        render_dark(&mut app, name);
        let anchor = app.world().resource::<Ui>().unwrap().composer.root;
        let entries: Vec<MenuEntry> = ["Rename", "Duplicate", "Move to desktop", "Archive"]
            .into_iter()
            .enumerate()
            .map(|(i, label)| MenuEntry::from(MenuItem::new(i as u64 + 1, label)))
            .collect();
        let menu = open_menu_with(
            app.world_mut(),
            anchor,
            MenuAt::Point([700., 200.]),
            &entries,
            rndr_ui::OverlayChrome::default(),
        )
        .unwrap();
        // Popups ease in on the wall clock; capture once the entrance is done.
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            app.update();
        }
        render_dark(&mut app, name);
        let rect = *app.world().get::<Rect>(menu.root).unwrap();
        let blur = app
            .world()
            .get::<BackdropBlur>(menu.root)
            .map(|b| b.sigma());
        let image = image::open(format!("verification/{name}.png"))
            .unwrap()
            .to_rgb8();
        captures.push((rect, image, blur));
    }
    let [(rect, solid, solid_blur), (_, glass, glass_blur)] = &captures[..] else {
        unreachable!()
    };
    assert!(solid_blur.is_none_or(|s| s == 0.), "{solid_blur:?}");
    assert!(glass_blur.is_some_and(|s| s > 0.), "{glass_blur:?}");
    // Inside the menu, the frost lets the wallpaper's colors in.
    let (x, y) = (
        (rect.x + rect.w - 12.) as u32,
        (rect.y + rect.h / 2.) as u32,
    );
    assert_ne!(solid.get_pixel(x, y), glass.get_pixel(x, y));
}

#[test]
#[ignore = "Message menu Parley/GPU acceptance"]
fn message_menu_visual_acceptance() {
    use crate::menus::tests::{labels, pick, right_click};
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    let (mut app, mut rx) = fixture();
    app.world_mut().insert_resource(engine);
    let m = app.world_mut().resource_mut::<Model>().unwrap();
    let reply = "Read [the RNDR guide](https://example.org/guide) before changing layout.";
    let turns = vec![
        serde_json::json!({"entry_id":"u", "entry_seq":1, "role":"user", "content":"Where do I *start*?"}),
        serde_json::json!({"entry_id":"a", "entry_seq":2, "role":"assistant", "content":reply}),
        serde_json::json!({"entry_id":"v", "entry_seq":3, "role":"user", "content":"Thanks"}),
    ];
    m.chat
        .hydrate("menu".into(), "a".into(), turns, None)
        .unwrap();
    for _ in 0..12 {
        rndr_paint::frame(&mut app);
    }
    let w = app.world();
    let label = w
        .entities_with::<Label>()
        .into_iter()
        .find(|e| {
            w.get::<Label>(*e)
                .unwrap()
                .text
                .starts_with("Read the RNDR")
        })
        .unwrap();
    let r = *w.get::<Rect>(label).unwrap();
    right_click(&mut app, [r.x + 80., r.y + r.h / 2.]);
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(40));
        rndr_paint::frame(&mut app);
    }
    assert_eq!(
        labels(app.world()),
        [
            "Open link",
            "Open in default browser",
            "Copy link",
            "Copy message",
            "Fork from here"
        ]
    );
    let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
        exporter
            .render_frame(Some(world), frame, 1200, 850, 1.)
            .unwrap()
    });
    image::save_buffer(
        "verification/native-message-menu.png",
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
    while rx.try_recv().is_ok() {}
    pick(&mut app, "Fork from here");
    let sent = std::iter::from_fn(|| rx.try_recv().ok())
        .any(|r| matches!(r.command, Command::Fork(session, Some(2)) if session == "menu"));
    assert!(sent);
}

#[test]
#[ignore = "GitHub pull requests in Reviews: Parley/GPU visual acceptance"]
fn native_pull_request_visual_acceptance() {
    use crate::reviews::tests as reviews;
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (width, lens, name, pushed) in [
        (1200, None, "summary-wide", false),
        (1200, Some("changes"), "changes-wide", false),
        (1200, Some("checks"), "checks-wide", false),
        (760, None, "summary-narrow", false),
        (1200, Some("changes"), "since-changes-wide", true),
        (1200, Some("viewed"), "viewed-changes-wide", false),
        (1200, Some("tabs"), "tabs-wide", false),
        (760, Some("tabs"), "tabs-narrow", false),
        (1440, Some("beside"), "beside-wide", false),
    ] {
        let (mut app, _rx) = fixture();
        let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
        app.world_mut().insert_resource(engine);
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, 850.));
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(true),
                ..Default::default()
            },
        );
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Reviews);
        crate::reviews::take_commands(app.world_mut());
        reviews::seed_visual(app.world_mut(), false, false);
        reviews::hosted_world(app.world_mut());
        reviews::open_pull_request(app.world_mut());
        if pushed {
            reviews::push_again(app.world_mut());
        }
        if lens == Some("viewed") {
            reviews::view_first_file(app.world_mut());
        } else if lens == Some("tabs") || lens == Some("beside") {
            reviews::open_second_tab(app.world_mut(), lens == Some("beside"));
        } else if let Some(lens) = lens {
            reviews::show_lens(app.world_mut(), lens);
        }
        for _ in 0..4 {
            rndr_paint::frame(&mut app);
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, 850, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-pull-request-{name}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
