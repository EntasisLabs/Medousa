//! Hermetic tests of the real retained-resource coordinator, not stand-in panels.
use super::*;
use crate::{
    surfaces,
    ui::{self, conversations},
};
use rndr_core::editing::{DocumentId, SourceDocuments};

fn fixture() -> App {
    let mut app = ui::app();
    app.world_mut().insert_resource(Viewport::new(1400., 900.));
    app.update();
    app
}

#[derive(Clone)]
struct ChatFixture {
    route: u64,
    root: Entity,
    original: Entity,
    document: DocumentId,
    draft: String,
    resource: Resource,
}
fn chat(app: &mut App, session: &str, draft: &str) -> ChatFixture {
    conversations::workspace_new(app.world_mut());
    let m = app.world_mut().resource_mut::<ui::Model>().unwrap();
    m.owner = "fixture-owner".into();
    m.chat
        .hydrate(session.into(), "assistant".into(), vec![], None)
        .unwrap();
    let document = m.document_id();
    let doc = app
        .world_mut()
        .resource_mut::<SourceDocuments>()
        .unwrap()
        .get_mut(document)
        .unwrap();
    doc.reload(doc.revision(), draft).unwrap();
    let item = conversations::workspace_items(app.world())
        .into_iter()
        .find(|i| i.session.as_deref() == Some(session))
        .unwrap();
    ChatFixture {
        route: item.route,
        root: item.entity,
        original: app.world().get::<Parent>(item.entity).unwrap().entity,
        document,
        draft: draft.into(),
        resource: Resource::Chat {
            session_id: session.into(),
            workshop_id: item.owner,
        },
    }
}
fn enter(app: &mut App) {
    surfaces::select(app.world_mut(), SurfaceId::Workspace);
    sync(app.world_mut());
}
fn command(app: &mut App, a: Action) {
    let s = app.world_mut().resource_mut::<State>().unwrap();
    s.next += 1;
    let id = s.next;
    s.actions.insert(id, a);
    assert!(action(app.world_mut(), &HostIntent::Command(id)));
}
fn assert_retained(app: &App, chats: &[&ChatFixture]) {
    let w = app.world();
    for c in chats {
        assert!(
            w.get::<Layout>(c.root).is_some(),
            "canonical root was despawned"
        );
        assert_eq!(
            w.resource::<SourceDocuments>()
                .unwrap()
                .get(c.document)
                .unwrap()
                .text()
                .to_string(),
            c.draft
        );
        assert_eq!(
            conversations::workspace_items(w)
                .iter()
                .find(|i| i.route == c.route)
                .unwrap()
                .entity,
            c.root
        );
    }
}
fn tab(w: &World, resource: &Resource) -> u64 {
    w.resource::<State>()
        .unwrap()
        .model
        .active()
        .groups
        .iter()
        .flat_map(|g| &g.tabs)
        .find(|t| &t.resource == resource)
        .unwrap()
        .id
}

#[test]
fn workspace_tab_wheel_scrolls_only_the_hovered_strip_without_selecting_a_tab() {
    let mut app = fixture();
    enter(&mut app);
    let model = &mut app.world_mut().resource_mut::<State>().unwrap().model;
    for n in 0..24 {
        model
            .open(
                Resource::Chat {
                    session_id: format!("session-{n}"),
                    workshop_id: "workshop".into(),
                },
                format!("Workspace session {n}"),
            )
            .unwrap();
    }
    sync(app.world_mut());
    for _ in 0..4 {
        app.update();
    }
    let state = app.world().resource::<State>().unwrap();
    let strip = state.chrome.as_ref().unwrap().groups[0].strip.unwrap();
    let selected = state.model.active().groups[0].active_tab;
    let port = strip.scroll;
    let rect = *app.world().get::<Rect>(port).unwrap();
    let inside = [rect.x + rect.w * 0.5, rect.y + rect.h * 0.5];
    let scroll = *app.world().get::<Scroll>(port).unwrap();
    assert!(scroll.content[0] - rect.w > 64.);
    assert!(!app.world().has::<ScrollIndicator>(port));
    let step = if scroll.offset[0] < -64. { 32. } else { -32. };
    let mut wheel = |position, delta| {
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = position;
        input.scroll = delta;
        app.update();
        app.world().get::<Scroll>(port).unwrap().offset[0]
    };
    assert_eq!(wheel(inside, [0., step]), scroll.offset[0] + step);
    assert_eq!(
        wheel([inside[0], rect.y + rect.h + 30.], [0., step]),
        scroll.offset[0] + step
    );
    assert_eq!(wheel(inside, [-step, 0.]), scroll.offset[0]);
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .model
            .active()
            .groups[0]
            .active_tab,
        selected
    );
    assert!(!app.world().has::<ScrollIndicator>(port));
}

#[test]
fn arrangement_changes_keep_canonical_chat_roots_and_source_documents() {
    let mut app = fixture();
    let a = chat(&mut app, "chat-a", "draft A: keep undo and ownership");
    let b = chat(&mut app, "chat-b", "draft B: independent source");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Open(b.resource.clone()));
    let first = app
        .world()
        .resource::<State>()
        .unwrap()
        .model
        .active()
        .focused_group;
    let b_tab = tab(app.world(), &b.resource);
    command(&mut app, Action::Split(Edge::Right));
    let second = app
        .world()
        .resource::<State>()
        .unwrap()
        .model
        .active()
        .focused_group;
    assert_ne!(first, second);
    app.world_mut()
        .resource_mut::<State>()
        .unwrap()
        .model
        .move_tab(b_tab, second, 0)
        .unwrap();
    sync(app.world_mut());
    for _ in 0..4 {
        app.update();
    }
    assert_retained(&app, &[&a, &b]);
    for c in [&a, &b] {
        assert!(!app.world().has::<Hidden>(c.root));
    }
    assert_ne!(
        app.world().get::<Parent>(a.root).unwrap().entity,
        app.world().get::<Parent>(b.root).unwrap().entity
    );
    // Arrangement only; how a zoom moves has its own test.
    app.world_mut().insert_resource(motion::MotionSettings {
        reduced_motion: true,
        ..Default::default()
    });
    command(&mut app, Action::Zoom);
    assert_retained(&app, &[&a, &b]);
    assert!(app.world().has::<Hidden>(a.root));
    assert!(!app.world().has::<Hidden>(b.root));
    command(&mut app, Action::Zoom);
    let original_desktop = app
        .world()
        .resource::<State>()
        .unwrap()
        .model
        .active_desktop;
    command(&mut app, Action::Duplicate);
    assert_ne!(
        app.world()
            .resource::<State>()
            .unwrap()
            .model
            .active_desktop,
        original_desktop
    );
    assert_retained(&app, &[&a, &b]);
    let copy_tab = tab(app.world(), &b.resource);
    app.world_mut()
        .resource_mut::<State>()
        .unwrap()
        .model
        .close_tab(copy_tab)
        .unwrap();
    sync(app.world_mut());
    assert!(app.world().has::<Hidden>(b.root));
    assert_retained(&app, &[&a, &b]);
    command(&mut app, Action::Desktop(original_desktop));
    for _ in 0..3 {
        app.update();
    }
    assert!(!app.world().has::<Hidden>(b.root));
    assert_retained(&app, &[&a, &b]);
    // The dedicated Chat destination must reclaim its own active root immediately.
    surfaces::select(app.world_mut(), SurfaceId::Chat);
    for _ in 0..3 {
        app.update();
    }
    for c in [&a, &b] {
        assert_eq!(
            app.world().get::<Parent>(c.root).unwrap().entity,
            c.original
        );
    }
    assert!(conversations::workspace_focus(app.world_mut(), b.route));
    app.update();
    assert!(!app.world().has::<Hidden>(b.root));
    assert_retained(&app, &[&a, &b]);
}

#[test]
fn missing_reference_uses_workspace_context_not_previous_chat() {
    let mut app = fixture();
    let a = chat(&mut app, "present", "do not dispatch this draft");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    assert_eq!(surfaces::effective(app.world()), SurfaceId::Chat);
    command(
        &mut app,
        Action::Open(Resource::Chat {
            session_id: "not-loaded".into(),
            workshop_id: "other-owner".into(),
        }),
    );
    assert_eq!(surfaces::effective(app.world()), SurfaceId::Workspace);
    assert_eq!(focused_surface(app.world()), None);
    assert!(app.world().has::<Hidden>(a.root));
    assert_retained(&app, &[&a]);
}

#[test]
fn pending_promotion_is_fenced_by_kind_owner_and_terminal_work() {
    let chat = |s: &str, w: &str| Resource::Chat {
        session_id: s.into(),
        workshop_id: w.into(),
    };
    let shell = |s: &str, w: &str, work: Option<&str>| Resource::Terminal {
        session_id: s.into(),
        workshop_id: w.into(),
        work_id: work.map(str::to_owned),
    };
    assert!(pending_promotes(
        &chat("pending:1", "a"),
        &chat("session", "a")
    ));
    assert!(!pending_promotes(
        &chat("pending:1", "a"),
        &chat("session", "b")
    ));
    assert!(!pending_promotes(&chat("session", "a"), &chat("next", "a")));
    assert!(!pending_promotes(
        &chat("pending:1", "a"),
        &chat("pending:2", "a")
    ));
    assert!(pending_promotes(
        &shell("pending:1", "a", None),
        &shell("s", "a", None)
    ));
    assert!(!pending_promotes(
        &shell("pending:1", "a", None),
        &shell("s", "a", Some("work"))
    ));
    assert!(!pending_promotes(
        &shell("pending:1", "a", Some("w")),
        &shell("s", "b", Some("w"))
    ));
    assert!(!pending_promotes(
        &chat("pending:1", "a"),
        &shell("s", "a", None)
    ));
}

#[test]
fn sidebar_import_moves_existing_resource_into_focused_empty_group() {
    let mut app = fixture();
    let a = chat(&mut app, "a", "draft A");
    let b = chat(&mut app, "b", "draft B");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Open(b.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    let group = app
        .world()
        .resource::<State>()
        .unwrap()
        .model
        .active()
        .focused_group;
    command(&mut app, Action::Open(a.resource.clone()));
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .model
            .active()
            .tab_group(tab(app.world(), &a.resource)),
        Some(group)
    );
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .model
            .active()
            .groups
            .len(),
        2
    );
    command(&mut app, Action::Open(a.resource.clone()));
    assert_retained(&app, &[&a, &b]);
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .model
            .active()
            .groups
            .iter()
            .map(|g| g.tabs.len())
            .sum::<usize>(),
        2
    );
}
#[test]
fn empty_group_accepts_only_tab_payloads_owned_by_this_workspace() {
    let mut app = fixture();
    let a = chat(&mut app, "a", "keep A");
    let b = chat(&mut app, "b", "keep B");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Open(b.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    let s = app.world().resource::<State>().unwrap();
    let group = s.model.active().focused_group;
    let c = s.chrome.as_ref().unwrap();
    let target = c.groups.iter().find(|g| g.id == group).unwrap().root;
    let owner = c
        .groups
        .iter()
        .find_map(|g| g.strip.map(|h| h.root))
        .unwrap();
    assert!(
        app.world()
            .get::<rndr_ui::drag::DropTarget>(target)
            .unwrap()
            .kinds
            .contains(&rndr_ui::tabs::TAB)
    );
    let mut drop = rndr_ui::drag::DragDrop {
        payload: rndr_ui::drag::DragPayload {
            kind: rndr_ui::tabs::TAB,
            value: tab(app.world(), &a.resource),
            owner: None,
        },
        target,
        place: rndr_ui::drag::DropPlace::Inside,
    };
    assert!(!empty_drop(app.world_mut(), drop));
    drop.payload.owner = Some(owner);
    assert!(empty_drop(app.world_mut(), drop));
    sync(app.world_mut());
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .model
            .active()
            .tab_group(tab(app.world(), &a.resource)),
        Some(group)
    );
    assert_retained(&app, &[&a, &b]);
}
#[test]
fn empty_group_close_keeps_backing_resources() {
    let mut app = fixture();
    let a = chat(&mut app, "a", "keep draft");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Bottom));
    let group = app
        .world()
        .resource::<State>()
        .unwrap()
        .model
        .active()
        .focused_group;
    command(&mut app, Action::CloseGroup(group));
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .model
            .active()
            .groups
            .len(),
        1
    );
    assert_retained(&app, &[&a]);
}
#[test]
fn same_group_move_uses_pre_removal_drop_boundaries() {
    let mut m = Multiplexer::default();
    let mut ids = vec![];
    for s in ["a", "b", "c", "d"] {
        ids.push(
            m.open(
                Resource::Chat {
                    session_id: s.into(),
                    workshop_id: "owner".into(),
                },
                s,
            )
            .unwrap(),
        );
    }
    let g = m.active().focused_group;
    let order = |m: &Multiplexer| {
        m.active()
            .group(g)
            .unwrap()
            .tabs
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>()
    };
    move_at(&mut m, ids[0], g, 4).unwrap();
    assert_eq!(order(&m), vec![ids[1], ids[2], ids[3], ids[0]]);
    move_at(&mut m, ids[0], g, 0).unwrap();
    assert_eq!(order(&m), ids);
    move_at(&mut m, ids[1], g, 2).unwrap();
    assert_eq!(
        order(&m),
        ids,
        "dropping immediately after oneself is a no-op"
    );
    move_at(&mut m, ids[3], g, 1).unwrap();
    assert_eq!(order(&m), vec![ids[0], ids[3], ids[1], ids[2]]);
}

#[test]
fn split_ratio_updates_keep_live_sash_entities_across_syncs() {
    let mut app = fixture();
    let a = chat(&mut app, "ratio", "draft");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    for _ in 0..4 {
        app.update();
    }
    let handle = app
        .world()
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .splits[0]
        .1;
    for ratio in [0.35, 0.65, 0.45] {
        app.world_mut()
            .resource_mut::<State>()
            .unwrap()
            .model
            .set_split_ratio(&[], ratio)
            .unwrap();
        sync(app.world_mut());
        sync(app.world_mut());
        assert_eq!(
            app.world()
                .resource::<State>()
                .unwrap()
                .chrome
                .as_ref()
                .unwrap()
                .splits[0]
                .1,
            handle
        );
    }
    // Native event path must also update persistence without rebuilding the drag owner.
    send(
        app.world_mut(),
        SplitSashChange {
            sash: handle.sash,
            ratio: 0.6,
        },
    );
    app.update();
    sync(app.world_mut());
    match &app.world().resource::<State>().unwrap().model.active().root {
        SplitNode::Split { ratio, .. } => assert!((*ratio - 0.6).abs() < 0.001),
        _ => panic!("split lost"),
    }
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .chrome
            .as_ref()
            .unwrap()
            .splits[0]
            .1,
        handle
    );
    for width in [1400., 760., 1600.] {
        app.world_mut().insert_resource(Viewport::new(width, 900.));
        for _ in 0..4 {
            app.update();
        }
        let rect = app.world().get::<Rect>(handle.root).unwrap();
        assert!(rect.w.is_finite() && rect.w > 0. && rect.h > 0.);
        assert_retained(&app, &[&a]);
    }
}

#[test]
fn composing_chat_refuses_workspace_topology_transition() {
    use rndr_core::editing::{attached_source, prepare_source_input};
    let mut app = fixture();
    let a = chat(&mut app, "ime", "native composition");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    let editor = app
        .world()
        .entities_with::<Buffer>()
        .into_iter()
        .find(|e| attached_source(app.world(), *e) == Some(a.document))
        .unwrap();
    app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(editor);
    app.world_mut().resource_mut::<Input>().unwrap().ime_preedit = "かな".into();
    prepare_source_input(app.world_mut());
    assert!(
        app.world()
            .resource::<SourceDocuments>()
            .unwrap()
            .get(a.document)
            .unwrap()
            .is_composing()
    );
    let before = app.world().resource::<State>().unwrap().model.to_json();
    command(&mut app, Action::Split(Edge::Right));
    assert_eq!(
        app.world().resource::<State>().unwrap().model.to_json(),
        before
    );
    assert_retained(&app, &[&a]);
}

#[test]
fn workspace_paints_terminal_at_current_size_during_split_and_window_resizes() {
    let mut app = fixture();
    let dir = tempfile::tempdir().unwrap();
    let _channels = crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("fixture-owner", "Workshop")],
    );
    let chat = chat(&mut app, "beside-terminal", "draft");
    assert!(crate::workshops::navigate_binding(
        app.world_mut(),
        SurfaceId::Terminal,
        "fixture-owner"
    ));
    let terminal = crate::terminal::tests::preview(app.world_mut(), "resizing");
    enter(&mut app);
    let resource = items(app.world())
        .into_iter()
        .find(|i| i.entity == terminal)
        .unwrap()
        .resource;
    command(&mut app, Action::Open(resource));
    command(&mut app, Action::Split(Edge::Right));
    command(&mut app, Action::Open(chat.resource.clone()));
    for _ in 0..6 {
        app.update();
    }
    let sash = app
        .world()
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .splits[0]
        .1
        .sash;
    let r = *app.world().get::<Rect>(sash).unwrap();
    let at = [r.x + r.w / 2., r.y + r.h / 2.];
    {
        let pointer = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
        pointer.position = at;
        pointer.press_at = Some(at);
        pointer.pressed = true;
        pointer.down = true;
        pointer.button = PointerButton::Left;
    }
    app.update();
    assert_eq!(app.world().resource::<Drag>().unwrap().entity, Some(sash));
    let mut observations = Vec::new();
    let mut observe = |app: &mut App| {
        let (_, row) = rndr_paint::frame_with_snapshot(app, |world| {
            let r = world.get::<Rect>(terminal).unwrap();
            let grid = world.get::<MonoGrid>(terminal).unwrap();
            let expected = (
                (r.w / grid.cell_w).floor() as u16,
                (r.h / grid.cell_h).floor() as u16,
            );
            ((grid.cols, grid.rows), expected)
        });
        observations.push(row);
    };
    for dx in [40., 100., -80., -140., 60.] {
        let pointer = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
        pointer.position = [at[0] + dx, at[1]];
        pointer.press_at = None;
        pointer.pressed = false;
        observe(&mut app);
    }
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .pointer
        .down = false;
    observe(&mut app);
    for (w, h) in [(900., 700.), (1500., 950.), (1120., 670.)] {
        app.world_mut().insert_resource(Viewport::new(w, h));
        observe(&mut app);
    }
    observe(&mut app);
    assert_eq!(
        observations[8].1, observations[9].1,
        "pane kept moving at rest"
    );
    assert!(observations[..5].windows(2).all(|p| p[0].1.0 != p[1].1.0));
    assert!(
        observations
            .iter()
            .all(|(painted, expected)| painted == expected),
        "{observations:?}"
    );
}

/// Synthetic GPU acceptance: no daemon, PTY process, app control, or network.
#[test]
#[ignore = "Mixed Workspace Parley/GPU offscreen acceptance"]
fn mixed_chat_and_terminal_dark_light_narrow_visual_acceptance() {
    use std::sync::Arc;
    let mut app = fixture();
    let dir = tempfile::tempdir().unwrap();
    let _channels = crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("fixture-owner", "Synthetic workshop")],
    );
    let a = chat(
        &mut app,
        "mixed-chat",
        "Keep this draft while moving between desktops.",
    );
    assert!(crate::workshops::navigate_binding(
        app.world_mut(),
        SurfaceId::Terminal,
        "fixture-owner"
    ));
    let terminal = crate::terminal::tests::preview(app.world_mut(), "workspace-visual");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    let shell = items(app.world())
        .into_iter()
        .find(|i| i.entity == terminal)
        .unwrap();
    command(&mut app, Action::Open(shell.resource));
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    app.world_mut()
        .insert_resource(rndr_ui::InteractionMotion::snap());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (suffix, width, height, dark) in [
        ("dark", 1600u32, 1000u32, true),
        ("light", 1600, 1000, false),
        ("narrow", 900, 900, true),
    ] {
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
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
        assert_retained(&app, &[&a]);
        assert!(!app.world().has::<Hidden>(a.root));
        assert!(!app.world().has::<Hidden>(terminal));
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-workspace-mixed-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
#[ignore = "Empty pane launcher Parley/GPU offscreen acceptance"]
fn empty_pane_launcher_visual_acceptance() {
    use std::sync::Arc;
    let mut app = fixture();
    let a = chat(&mut app, "launcher-chat", "");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    let first = app
        .world()
        .resource::<State>()
        .unwrap()
        .model
        .active_desktop;
    command(&mut app, Action::NewDesktop);
    command(&mut app, Action::Desktop(first));
    let d = app.world().resource::<State>().unwrap().model.active();
    assert_eq!(d.groups.len(), 2);
    assert!(d.groups.iter().any(|g| g.tabs.is_empty()));
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    app.world_mut()
        .insert_resource(rndr_ui::InteractionMotion::snap());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    let (width, height) = (1400u32, 900u32);
    app.world_mut()
        .insert_resource(Viewport::new(width as f32, height as f32));
    publish_system_appearance(
        app.world_mut(),
        SystemAppearance {
            dark: Some(true),
            ..Default::default()
        },
    );
    for _ in 0..10 {
        app.update();
    }
    let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
        exporter
            .render_frame(Some(world), frame, width, height, 1.)
            .unwrap()
    });
    image::save_buffer(
        "verification/native-workspace-empty-pane.png",
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
    crate::sidebars::toggle(app.world_mut());
    for _ in 0..8 {
        app.update();
    }
    let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
        exporter
            .render_frame(Some(world), frame, width, height, 1.)
            .unwrap()
    });
    image::save_buffer(
        "verification/native-workspace-collapsed.png",
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
    crate::sidebars::toggle(app.world_mut());
    let dir = tempfile::tempdir().unwrap();
    let _channels = crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("fixture-owner", "Synthetic workshop")],
    );
    let sessions = (0..40)
        .map(|n| {
            (
                crate::routing::SessionKey::new("fixture-owner", &format!("session-{n}")).handle(),
                format!("Dispositor P{n:02} — transport recovery and integration checks"),
            )
        })
        .collect();
    app.world_mut()
        .resource_mut::<ui::Model>()
        .unwrap()
        .set_sessions_for_test(sessions);
    picker::open(app.world_mut(), None);
    for (width, height, name) in [
        (width, height, "picker"),
        (460, 420, "picker-narrow"),
        (460, 420, "picker-chats"),
    ] {
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        if name == "picker-chats" {
            assert!(action(
                app.world_mut(),
                &HostIntent::Command(picker::FILTER + 1)
            ));
        }
        // Capture the settled palette after its opening fade.
        for _ in 0..6 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            rndr_paint::frame(&mut app);
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-workspace-{name}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

fn picker_scope(w: &World) -> Option<SurfaceId> {
    w.resource::<State>()
        .unwrap()
        .picker
        .as_ref()
        .unwrap()
        .scope
}
#[test]
fn workspace_picker_moves_between_categories_scoped_items_and_global_search() {
    let mut app = fixture();
    enter(&mut app);
    picker::open(app.world_mut(), None);
    let h = app
        .world()
        .resource::<State>()
        .unwrap()
        .picker
        .as_ref()
        .unwrap()
        .handle;
    for _ in 0..3 {
        app.update();
    }
    let selected = |app: &App| picker_scope(app.world());
    assert_eq!(selected(&app), None);
    h.set_query(app.world_mut(), "new").unwrap();
    app.world_mut().insert_resource(Viewport::new(420., 360.));
    for _ in 0..4 {
        app.update();
    }
    // Choosing a kind keeps what was typed.
    assert!(action(
        app.world_mut(),
        &HostIntent::Command(picker::FILTER + 1)
    ));
    assert_eq!(selected(&app), Some(SurfaceId::Chat));
    assert_eq!(h.query(app.world()).unwrap().text, "new");
    h.set_query(app.world_mut(), "").unwrap();
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(
        app.world().resource::<Focus>().unwrap().entity,
        Some(h.field)
    );
    let world = app.world();
    let icon = world
        .query::<Label>()
        .iter()
        .find_map(|(e, l)| {
            (l.text == Icon::MessageCircle.scalar().to_string()
                && ancestor_with::<rndr_ui::collections::VirtualListPolicy>(world, *e)
                    == Some(h.list)
                && world.get::<Rect>(*e).is_some_and(|r| r.w > 0.))
            .then_some(*e)
        })
        .expect("visible chat row icon");
    let glyph = world.get::<Rect>(icon).unwrap();
    let well = world
        .get::<Rect>(world.get::<Parent>(icon).unwrap().entity)
        .unwrap();
    assert!(
        glyph.x >= well.x
            && glyph.y >= well.y
            && glyph.x + glyph.w <= well.x + well.w + 0.01
            && glyph.y + glyph.h <= well.y + well.h + 0.01,
        "{glyph:?} in {well:?}"
    );
    let popup = *app.world().get::<Rect>(h.root).unwrap();
    assert!(
        popup.x >= 0. && popup.y >= 0. && popup.x + popup.w <= 420. && popup.y + popup.h <= 360.,
        "{popup:?}"
    );
    let tabs = children_of(app.world(), h.header);
    assert_eq!(tabs.len(), 8);
    let list = *app.world().get::<Rect>(h.list).unwrap();
    for tab in tabs {
        let rect = app.world().get::<Rect>(tab).unwrap();
        assert!(
            rect.x >= popup.x && rect.x + rect.w <= popup.x + popup.w && rect.y + rect.h <= list.y
        );
    }
    assert!(list.y + list.h <= popup.y + popup.h);
    for (key, expected) in [
        (NamedKey::Tab, Some(SurfaceId::Terminal)),
        (NamedKey::ArrowLeft, Some(SurfaceId::Chat)),
        (NamedKey::ArrowLeft, None),
        (NamedKey::ArrowLeft, Some(SurfaceId::Web)),
    ] {
        let key = KeyEvent::named(key, Modifiers::default());
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.keys = vec![key];
        app.update();
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.keys.clear();
        assert_eq!(selected(&app), expected);
    }
    h.close(app.world_mut());
    picker::open(app.world_mut(), Some(SurfaceId::Chat));
    assert!(h.query(app.world()).unwrap().text.is_empty());
}

#[test]
#[ignore = "GPU capture of the picker over glass"]
fn picker_over_glass_visual_acceptance() {
    use crate::shell_appearance::{self, Edit, Finish};
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture();
    let a = chat(&mut app, "glass-chat", "Inside a pane.");
    shell_appearance::tests::load_test_wallpaper(&mut app, dir.path());
    shell_appearance::edit(app.world_mut(), Edit::Finish(Finish::Glass));
    enter(&mut app);
    command(&mut app, Action::Open(a.resource));
    command(&mut app, Action::Split(Edge::Right));
    picker::open(app.world_mut(), None);
    app.update();
    std::thread::sleep(std::time::Duration::from_millis(400));
    ui::visual_tests::render_dark(&mut app, "native-workspace-picker-glass");
}
#[test]
fn picker_opens_a_known_chat_with_enter() {
    check_picker_open(|app, _| {
        app.world_mut().resource_mut::<Input>().unwrap().keys =
            vec![KeyEvent::named(NamedKey::Enter, Modifiers::default())];
        app.update();
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .keys
            .clear();
    });
}

#[test]
fn picker_opens_a_known_chat_on_one_completed_click() {
    check_picker_open(|app, handle| {
        let list = rndr_ui::collections::VirtualViewHandle { root: handle.list };
        let row = list
            .row(app.world(), handle.active(app.world()).unwrap())
            .unwrap();
        let rect = app.world().get::<Rect>(row.root).unwrap();
        let at = [rect.x + rect.w / 2., rect.y + rect.h / 2.];
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .pointer
            .position = at;
        app.update();
        assert!(handle.is_open(app.world()));
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.press_at = Some(at);
        input.pointer.pressed = true;
        input.pointer.down = true;
        input.pointer.button = PointerButton::Left;
        app.update();
        assert!(handle.is_open(app.world()));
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
    });
}

fn check_picker_open(activate: impl FnOnce(&mut App, rndr_ui::palette::PaletteHandle)) {
    let mut app = fixture();
    let dir = tempfile::tempdir().unwrap();
    let _channels = crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("fixture-owner", "Synthetic workshop")],
    );
    let session = crate::routing::SessionKey::new("fixture-owner", "picked-chat").handle();
    app.world_mut()
        .resource_mut::<ui::Model>()
        .unwrap()
        .set_sessions_for_test(vec![(session.clone(), "Picked conversation".into())]);
    enter(&mut app);
    let titles: Vec<_> = picker::ids(app.world(), Some(SurfaceId::Chat))
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(titles.first().map(String::as_str), Some("New chat"));
    assert!(
        titles.iter().any(|t| t == "Picked conversation"),
        "{titles:?}"
    );
    assert_eq!(titles.last().map(String::as_str), Some("Browse all chats…"));
    // A kind filter keeps other kinds out.
    assert!(!titles.iter().any(|t| t == "New shell"));
    picker::open(app.world_mut(), Some(SurfaceId::Chat));
    let handle = app
        .world()
        .resource::<State>()
        .unwrap()
        .picker
        .as_ref()
        .unwrap()
        .handle;
    handle
        .set_query(app.world_mut(), "Picked conversation")
        .unwrap();
    app.update();
    activate(&mut app, handle);
    for _ in 0..3 {
        app.update();
    }
    assert!(!handle.is_open(app.world()));
    assert_eq!(surfaces::active(app.world()), SurfaceId::Workspace);
    let s = app.world().resource::<State>().unwrap();
    let d = s.model.active();
    let tab = d.group(d.focused_group).unwrap().active().unwrap();
    assert_eq!(
        tab.resource,
        Resource::Chat {
            session_id: session,
            workshop_id: "fixture-owner".into()
        }
    );
    assert_eq!(tab.title, "Picked conversation");
    picker::open(app.world_mut(), Some(SurfaceId::Chat));
    for _ in 0..3 {
        app.update();
    }
    assert!(
        app.world()
            .query::<Label>()
            .iter()
            .any(|(e, l)| l.text == "Recently opened" && interaction_visible(app.world(), *e))
    );
    assert_eq!(
        picker::ids(app.world(), Some(SurfaceId::Chat))[1].0,
        "Picked conversation"
    );
}

#[test]
fn desktops_live_in_the_sidebar_with_inline_rename() {
    let mut app = fixture();
    enter(&mut app);
    command(&mut app, Action::NewDesktop);
    let (first, second) = {
        let m = &app.world().resource::<State>().unwrap().model;
        (m.desktops[0].id, m.desktops[1].id)
    };
    command(&mut app, Action::Desktop(first));
    let row = app
        .world()
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .name_row;
    assert!(app.world().has::<Hidden>(row));
    command(&mut app, Action::StartRename);
    assert!(!app.world().has::<Hidden>(row));
    let name = app
        .world()
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .name;
    app.world_mut().get_mut::<Label>(name).unwrap().text = "Research".into();
    command(&mut app, Action::Rename);
    assert!(app.world().has::<Hidden>(row));
    command(&mut app, Action::Delete(second));
    let m = &app.world().resource::<State>().unwrap().model;
    assert_eq!(m.desktops.len(), 1);
    assert_eq!(m.active().name, "Research");
}

fn model(app: &App) -> &Multiplexer {
    &app.world().resource::<State>().unwrap().model
}
fn settled(app: &mut App) {
    for _ in 0..4 {
        app.update();
    }
}
/// Right-click whatever is marked for a menu and named `name`.
fn menu_on(app: &mut App, name: &str) -> Vec<String> {
    use crate::menus::tests::{labels, middle, right_click};
    let w = app.world();
    let named = |e: &Entity| {
        w.get::<Semantics>(*e).and_then(|s| s.name.as_deref()) == Some(name)
            || w.get::<Label>(*e).is_some_and(|l| l.text == name)
    };
    let seen = |e: &Entity| {
        let r = w.get::<Rect>(*e).copied().unwrap_or_default();
        let at = [r.x + r.w / 2., r.y + r.h / 2.];
        r.w > 0. && hit_test(w, at[0], at[1]).is_some_and(|hit| surfaces::descendant(w, hit, *e))
    };
    let sidebar = w
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .catalog;
    let all = w.entities_with::<Rect>().into_iter();
    let e = all
        .filter(named)
        .filter(seen)
        .find(|e| surfaces::descendant(w, *e, sidebar))
        .unwrap_or_else(|| panic!("no row {name}"));
    let at = middle(app.world(), e);
    right_click(app, at);
    labels(app.world())
}
fn tab_at(app: &App, resource: &Resource) -> [f32; 2] {
    let id = TabId(tab(app.world(), resource));
    let groups = &app
        .world()
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups;
    let mut tabs = groups.iter().filter_map(|g| g.strip?.tab(app.world(), id));
    crate::menus::tests::middle(app.world(), tabs.next().unwrap())
}

#[test]
fn tabs_split_move_and_close_from_their_menu() {
    use crate::menus::tests::{labels, pick, right_click};
    let mut app = fixture();
    let a = chat(&mut app, "chat-a", "draft A");
    let b = chat(&mut app, "chat-b", "draft B");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Open(b.resource.clone()));
    settled(&mut app);
    let at = tab_at(&app, &a.resource);
    right_click(&mut app, at);
    let shown = labels(app.world());
    assert!(shown.iter().any(|l| l == "New desktop"), "{shown:?}");
    pick(&mut app, "Split right");
    settled(&mut app);
    assert_eq!(model(&app).active().groups.len(), 2);

    // The other pane was not focused: focusing it must not lose the menu.
    let other = model(&app)
        .active()
        .tab_group(tab(app.world(), &b.resource));
    assert_ne!(other, Some(model(&app).active().focused_group));
    let at = tab_at(&app, &b.resource);
    right_click(&mut app, at);
    assert_eq!(labels(app.world()).first().unwrap(), "Split right");
    app.update();
    pick(&mut app, "Close tab");
    settled(&mut app);
    assert_eq!(model(&app).active().groups.len(), 1);
    assert_retained(&app, &[&a, &b]);
}

#[test]
fn a_tab_moves_to_another_desktop_from_its_menu() {
    use crate::menus::tests::{expand, pick, right_click};
    let mut app = fixture();
    let a = chat(&mut app, "chat-a", "draft A");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    settled(&mut app);
    let here = model(&app).active_desktop;
    let at = tab_at(&app, &a.resource);
    right_click(&mut app, at);
    expand(&mut app, "Move to desktop");
    pick(&mut app, "New desktop");
    settled(&mut app);
    let m = model(&app);
    assert_eq!((m.active_desktop, m.desktops.len()), (here, 2));
    assert!(m.active().groups[0].tabs.is_empty());
    assert_eq!(m.desktops[1].groups[0].tabs[0].resource, a.resource);
    assert_retained(&app, &[&a]);
}

#[test]
#[ignore = "Workspace menu Parley/GPU acceptance"]
fn tab_menu_visual_acceptance() {
    use crate::menus::tests::{expand, right_click};
    use std::sync::Arc;
    let mut app = fixture();
    let a = chat(&mut app, "menu-chat", "");
    let b = chat(&mut app, "other-chat", "");
    enter(&mut app);
    command(&mut app, Action::NewDesktop);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Open(b.resource.clone()));
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for _ in 0..10 {
        rndr_paint::frame(&mut app);
    }
    let at = tab_at(&app, &b.resource);
    right_click(&mut app, at);
    let settle = |app: &mut App| {
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            rndr_paint::frame(app);
        }
    };
    settle(&mut app);
    expand(&mut app, "Move to desktop");
    settle(&mut app);
    let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
        exporter
            .render_frame(Some(world), frame, 1400, 900, 1.)
            .unwrap()
    });
    image::save_buffer(
        "verification/native-workspace-tab-menu.png",
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
}

#[test]
fn an_empty_pane_splits_and_closes_from_its_menu() {
    use crate::menus::tests::{labels, pick, right_click};
    let mut app = fixture();
    let a = chat(&mut app, "chat-a", "draft A");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    settled(&mut app);
    let full = model(&app)
        .active()
        .tab_group(tab(app.world(), &a.resource));
    let groups = &app
        .world()
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups;
    let empty = groups.iter().find(|g| Some(g.id) != full).unwrap().body;
    let r = *app.world().get::<Rect>(empty).unwrap();
    right_click(&mut app, [r.x + 12., r.y + r.h - 12.]);
    let items = [
        "Open or create…",
        "Split right",
        "Split down",
        "Zoom pane",
        "Close pane",
    ];
    assert_eq!(labels(app.world()), items);
    pick(&mut app, "Split down");
    settled(&mut app);
    assert_eq!(model(&app).active().groups.len(), 3);
    let groups = &app
        .world()
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups;
    let empty = groups.iter().find(|g| Some(g.id) != full).unwrap().body;
    let r = *app.world().get::<Rect>(empty).unwrap();
    right_click(&mut app, [r.x + 12., r.y + r.h - 12.]);
    pick(&mut app, "Close pane");
    settled(&mut app);
    assert_eq!(model(&app).active().groups.len(), 2);
}

#[test]
fn sidebar_rows_have_menus() {
    use crate::menus::tests::pick;
    let mut app = fixture();
    let a = chat(&mut app, "chat-a", "draft A");
    enter(&mut app);
    command(&mut app, Action::NewDesktop);
    command(&mut app, Action::SaveTemplate);
    settled(&mut app);
    let items = ["Open", "Rename", "Duplicate", "Delete desktop…"];
    assert_eq!(menu_on(&mut app, "Desktop 1"), items);
    pick(&mut app, "Rename");
    settled(&mut app);
    assert_eq!(model(&app).active().name, "Desktop 1");
    assert!(app.world().resource::<State>().unwrap().renaming);
    command(&mut app, Action::CancelRename);
    settled(&mut app);
    menu_on(&mut app, "Desktop 1");
    pick(&mut app, "Delete desktop…");
    assert_eq!(model(&app).desktops.len(), 2);
    pick(&mut app, "Delete desktop");
    settled(&mut app);
    assert_eq!(model(&app).desktops.len(), 1);

    let items = &app.world().resource::<State>().unwrap().items;
    let item = items.iter().find(|i| i.resource == a.resource).unwrap();
    let title = picker::display_title(item);
    assert_eq!(menu_on(&mut app, &title), ["Open here", "Open in split"]);
    pick(&mut app, "Open here");
    settled(&mut app);
    assert_eq!(model(&app).active().groups[0].tabs[0].resource, a.resource);
    assert_retained(&app, &[&a]);

    let layout = format!("Apply layout {}", model(&app).templates[0].name);
    menu_on(&mut app, &layout);
    pick(&mut app, "Delete layout");
    assert!(model(&app).templates.is_empty());
}

#[test]
fn pane_headers_rise_into_the_titlebar_and_the_band_steps_aside() {
    let mut app = fixture();
    let a = chat(&mut app, "rising-chat", "");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    for _ in 0..6 {
        app.update();
    }
    let w = app.world();
    // With the sidebar open nothing of the band remains over the panes.
    let overlay = crate::ui::chrome::titlebar_overlay(w);
    let headers: Vec<_> = w
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups
        .iter()
        .map(|g| g.header)
        .collect();
    assert_eq!(headers.len(), 2);
    for header in headers {
        let r = *w.get::<Rect>(header).unwrap();
        assert!(r.y + r.h <= crate::ui::chrome::HEIGHT, "{r:?}");
        assert!(w.has::<WindowDrag>(header));
        // Content starts clear of the traffic lights and sidebar toggle.
        let left = w.get::<Padding>(header).unwrap().left;
        if let Some(band) = overlay.filter(|b| r.x < b.x + b.w) {
            assert!(r.x + left >= band.x + band.w, "{r:?} {band:?}");
        }
    }
    // The sidebar toggle lives inside the top-left card, not across its edge.
    let first = &w
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups[0];
    let card = *w.get::<Rect>(first.root).unwrap();
    let toggle = children_of(w, first.header)
        .into_iter()
        .find(|e| {
            w.get::<Semantics>(*e)
                .and_then(|s| s.name.as_deref())
                .is_some_and(|n| n == "Toggle sidebar")
        })
        .expect("toggle in the first header");
    let t = *w.get::<Rect>(toggle).unwrap();
    assert!(
        t.x >= card.x && t.x + t.w <= card.x + card.w,
        "{t:?} {card:?}"
    );
    surfaces::select(app.world_mut(), SurfaceId::Notes);
    for _ in 0..3 {
        app.update();
    }
    assert!(crate::ui::chrome::titlebar_overlay(app.world()).is_none());
}

#[test]
#[ignore = "GPU wallpaper and material acceptance"]
fn mixed_workspace_wallpaper_visual_acceptance() {
    use crate::shell_appearance::{self, Edit, Finish};
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture();
    let a = chat(&mut app, "glass-chat", "Inside a pane.");
    shell_appearance::tests::load_test_wallpaper(&mut app, dir.path());
    shell_appearance::edit(app.world_mut(), Edit::Finish(Finish::Glass));
    ui::visual_tests::render_dark(&mut app, "standalone-glass");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource));
    command(&mut app, Action::Split(Edge::Right));
    for (finish, name) in [
        (Finish::Solid, "mixed-solid"),
        (Finish::Glass, "mixed-glass"),
    ] {
        shell_appearance::edit(app.world_mut(), Edit::Finish(finish));
        ui::visual_tests::render_dark(&mut app, name);
    }
    let standalone = image::open("verification/standalone-glass.png")
        .unwrap()
        .to_rgb8();
    let solid = image::open("verification/mixed-solid.png")
        .unwrap()
        .to_rgb8();
    let glass = image::open("verification/mixed-glass.png")
        .unwrap()
        .to_rgb8();
    let w = app.world();
    let groups = &w
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups;
    assert_eq!(groups.len(), 2);
    for group in groups {
        let rect = w.get::<Rect>(group.root).unwrap();
        let x = (rect.x + rect.w / 2.) as u32;
        let y = (rect.y + rect.h * 0.75) as u32;
        assert_ne!(
            solid.get_pixel(x, y),
            glass.get_pixel(x, y),
            "pane at {rect:?}"
        );
        assert_eq!(
            standalone.get_pixel(x, y),
            glass.get_pixel(x, y),
            "pane at {rect:?}"
        );
    }
}

#[test]
fn a_chat_in_a_pane_is_not_a_card_within_a_card() {
    let mut app = fixture();
    let a = chat(&mut app, "pane-chat", "Inside a pane.");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    for _ in 0..4 {
        app.update();
    }
    let w = app.world();
    let group = &w
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups[0];
    let header = w.get::<Rect>(group.header).unwrap();
    let content = w.get::<Rect>(a.root).unwrap();
    assert_eq!(header.x, content.x);
    assert_eq!(header.w, content.w);
    assert_eq!(header.y + header.h, content.y);
}

#[test]
#[ignore = "GPU captures of the native shell across destinations"]
fn shared_workspace_frame_visual_acceptance() {
    let mut app = ui::app();
    let mut workspace = crate::workspace::Workspace::default();
    workspace.prefs.sidebar_open = false;
    for side in &mut workspace.prefs.sides {
        side.open = false;
    }
    app.world_mut().insert_resource(workspace);
    let nord = crate::theme::resolve("nord");
    app.world_mut()
        .resource_mut::<rndr_ui::UiTheme>()
        .unwrap()
        .palette = nord.palette;
    app.world_mut().insert_resource(nord.radii);
    app.update();
    let conversation = chat(&mut app, "linux-mini", "Pick up where we left off");
    enter(&mut app);
    command(&mut app, Action::Open(conversation.resource));
    for (id, name) in [
        (SurfaceId::Workspace, "shell-home"),
        (SurfaceId::Chat, "shell-chat"),
        (SurfaceId::Peers, "shell-peers"),
    ] {
        surfaces::select(app.world_mut(), id);
        ui::visual_tests::render_dark(&mut app, name);
        assert_eq!(surfaces::active(app.world()), id);
    }
}

#[test]
#[ignore = "GPU acceptance; writes verification/terminal-{solid,glass}.png"]
fn themed_terminal_over_wallpaper_visual_acceptance() {
    use crate::shell_appearance::{Edit, Finish, edit, tests::load_test_wallpaper};
    let mut app = fixture();
    let dir = tempfile::tempdir().unwrap();
    let _channels = crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("fixture-owner", "Synthetic workshop")],
    );
    assert!(crate::workshops::navigate_binding(
        app.world_mut(),
        SurfaceId::Terminal,
        "fixture-owner"
    ));
    let terminal = crate::terminal::tests::preview(app.world_mut(), "terminal-visual");
    // Every palette slot, normal then bright, as text and as a swatch.
    let mut sample = b"\r\n".to_vec();
    for (row, base) in [(30, "normal "), (90, "bright ")] {
        sample.extend_from_slice(base.as_bytes());
        for i in 0..8 {
            sample.extend_from_slice(format!("\x1b[{}m{i}{i}\x1b[0m ", row + i).as_bytes());
        }
        for i in 0..8 {
            sample.extend_from_slice(format!("\x1b[{}m  \x1b[0m", row + 10 + i).as_bytes());
        }
        sample.extend_from_slice(b"\r\n");
    }
    sample.extend_from_slice(b"\x1b[1mbold\x1b[0m \x1b[3mitalic\x1b[0m \x1b[4munderline\x1b[0m \x1b[7m inverse \x1b[0m\r\n$ ");
    assert!(rndr_term::feed_terminal(app.world_mut(), terminal, &sample));
    enter(&mut app);
    let shell = items(app.world())
        .into_iter()
        .find(|i| i.entity == terminal)
        .unwrap();
    command(&mut app, Action::Open(shell.resource));
    load_test_wallpaper(&mut app, dir.path());
    for (finish, name) in [
        (Finish::Solid, "terminal-solid"),
        (Finish::Glass, "terminal-glass"),
    ] {
        edit(app.world_mut(), Edit::Finish(finish));
        crate::ui::visual_tests::render_dark(&mut app, name);
        assert!(!app.world().has::<Hidden>(terminal));
    }
    // The well around default cells follows the look; the emulator itself
    // stays clear inside it so the two do not stack.
    let well = app.world().get::<Parent>(terminal).unwrap().entity;
    assert!(
        app.world()
            .has::<crate::shell_appearance::TerminalWell>(well)
    );
    assert!(app.world().get::<Color>(well).unwrap().a < 1.);
    assert_eq!(
        app.world().get::<Color>(terminal),
        Some(&Color::TRANSPARENT)
    );
}

/// Where a pane is drawn, sampled once per 16 ms frame.
fn pane_frames(app: &mut App, clock: &ManualClock, group: u64, n: usize) -> Vec<Rect> {
    let mut frames = vec![];
    for _ in 0..n {
        clock.advance(std::time::Duration::from_millis(16));
        app.update();
        let pane = pane(app, group);
        let w = app.world();
        let rect = *w.get::<Rect>(pane).unwrap();
        let clip = *w.get::<Clip>(pane).unwrap();
        frames.push(Rect {
            w: rect.w.min(clip.w),
            h: rect.h.min(clip.h),
            ..rect
        });
    }
    frames
}
fn pane(app: &App, group: u64) -> Entity {
    let chrome = app.world().resource::<State>().unwrap().chrome.as_ref();
    let groups = &chrome.unwrap().groups;
    groups.iter().find(|g| g.id == group).unwrap().root
}

#[test]
fn zooming_a_pane_glides_it_and_keeps_neighbours_until_they_are_gone() {
    let mut app = fixture();
    let a = chat(&mut app, "chat-a", "left");
    let b = chat(&mut app, "chat-b", "right");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    command(&mut app, Action::Open(b.resource.clone()));
    let group = model(&app).active().focused_group;
    let clock = ManualClock::handle();
    app.set_clock(clock.clone());
    let slot = *pane_frames(&mut app, &clock, group, 40).last().unwrap();

    command(&mut app, Action::Zoom);
    let frames = pane_frames(&mut app, &clock, group, 4);
    assert!(
        frames[0].x < slot.x + 0.1 && frames[0].x > slot.x * 0.6,
        "starts near its slot: {frames:?}"
    );
    assert!(
        frames
            .windows(2)
            .all(|f| f[1].x < f[0].x && f[1].w > f[0].w)
    );
    assert!(
        !app.world().has::<Hidden>(a.root),
        "the neighbour is still there"
    );

    // Changing your mind turns it round from where it is.
    command(&mut app, Action::Zoom);
    let back = pane_frames(&mut app, &clock, group, 60);
    assert!((back[0].x - frames[3].x).abs() < slot.w * 0.15, "{back:?}");
    assert!((back[59].x - slot.x).abs() < 0.1 && (back[59].w - slot.w).abs() < 0.1);

    command(&mut app, Action::Zoom);
    let full = pane_frames(&mut app, &clock, group, 60)[59];
    assert!(full.x < slot.x && full.w > slot.w * 1.8);
    assert!(
        app.world().has::<Hidden>(a.root),
        "out of sight, it is parked"
    );
    assert_eq!(
        app.world()
            .resource::<State>()
            .unwrap()
            .chrome
            .as_ref()
            .unwrap()
            .groups
            .len(),
        1
    );
    assert_retained(&app, &[&a, &b]);

    command(&mut app, Action::Zoom);
    pane_frames(&mut app, &clock, group, 60);
    assert!(!app.world().has::<Hidden>(a.root));
    let state = app.world().resource::<State>().unwrap();
    assert!(state.glide.is_none());

    // With motion reduced it jumps, as it always did.
    app.world_mut().insert_resource(motion::MotionSettings {
        reduced_motion: true,
        ..Default::default()
    });
    command(&mut app, Action::Zoom);
    assert!(app.world().has::<Hidden>(a.root));
    let frame = pane_frames(&mut app, &clock, group, 1)[0];
    assert!((frame.w - full.w).abs() < 0.1);
}

#[test]
#[ignore = "Pane zoom filmstrip GPU offscreen acceptance"]
fn zoom_glide_visual_acceptance() {
    use std::sync::Arc;
    let mut app = fixture();
    let dir = tempfile::tempdir().unwrap();
    let _channels = crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("fixture-owner", "Synthetic workshop")],
    );
    let a = chat(&mut app, "zoom-chat", "Keep this draft while zooming.");
    let b = chat(&mut app, "zoom-second", "A third pane.");
    assert!(crate::workshops::navigate_binding(
        app.world_mut(),
        SurfaceId::Terminal,
        "fixture-owner"
    ));
    let terminal = crate::terminal::tests::preview(app.world_mut(), "workspace-zoom");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    command(&mut app, Action::Open(b.resource.clone()));
    command(&mut app, Action::Split(Edge::Bottom));
    let shell = items(app.world())
        .into_iter()
        .find(|i| i.entity == terminal)
        .unwrap();
    command(&mut app, Action::Open(shell.resource));
    app.world_mut()
        .insert_resource(Arc::new(rndr_render::ParleyText::new()) as Arc<dyn TextEngine>);
    let clock = ManualClock::handle();
    app.set_clock(clock.clone());
    let (width, height) = (1200u32, 800u32);
    app.world_mut()
        .insert_resource(Viewport::new(width as f32, height as f32));
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    let shell = model(&app).active().focused_group;
    let chat = tab(app.world(), &b.resource);
    for name in ["zoom", "restore", "chat-zoom", "chat-restore"] {
        if name == "chat-zoom" {
            command(&mut app, Action::Tab(chat));
        }
        let group = model(&app).active().focused_group;
        assert_eq!(group == shell, !name.starts_with("chat"));
        pane_frames(&mut app, &clock, group, 60);
        command(&mut app, Action::Zoom);
        let mut strip = image::RgbaImage::new(width * 2, height * 3);
        for (i, n) in [1, 3, 3, 4, 6, 60].into_iter().enumerate() {
            pane_frames(&mut app, &clock, group, n - 1);
            clock.advance(std::time::Duration::from_millis(16));
            let (_, frame) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                exporter
                    .render_frame(Some(world), frame, width, height, 1.)
                    .unwrap()
            });
            let frame =
                image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba.to_vec()).unwrap();
            let (x, y) = (i as u32 % 2 * width, i as u32 / 2 * height);
            image::imageops::replace(&mut strip, &frame, x.into(), y.into());
        }
        strip
            .save(format!("verification/native-workspace-{name}-glide.png"))
            .unwrap();
    }
}
/// Left edge of every sidebar toggle drawn over the panes.
fn toggles(app: &App) -> Vec<f32> {
    let w = app.world();
    let body = w.resource::<State>().unwrap().chrome.as_ref().unwrap().body;
    let mut found = vec![];
    let mut stack = vec![(body, 0.)];
    while let Some((e, x)) = stack.pop() {
        let x = x + w.get::<Transform>(e).map_or(0., |t| t.translate[0]);
        let name = w.get::<Semantics>(e).and_then(|s| s.name.as_deref());
        if name == Some("Toggle sidebar") {
            found.push(w.get::<Rect>(e).unwrap().x + x);
        }
        stack.extend(children_of(w, e).into_iter().map(|e| (e, x)));
    }
    found
}

#[test]
fn headers_stay_clear_of_the_traffic_lights_while_a_pane_glides() {
    let mut app = fixture();
    let a = chat(&mut app, "chat-a", "left");
    let b = chat(&mut app, "chat-b", "right");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    command(&mut app, Action::Open(b.resource.clone()));
    command(&mut app, Action::ToggleSidebar);
    let clock = ManualClock::handle();
    app.set_clock(clock.clone());
    let right = model(&app).active().focused_group;
    pane_frames(&mut app, &clock, right, 60);
    let Some(band) = crate::ui::chrome::titlebar_overlay(app.world()) else {
        return; // Only macOS keeps its controls over the panes.
    };
    let home = toggles(&app)[0];
    assert!(home >= band.x + band.w);
    for resource in [&b.resource, &a.resource] {
        let tab = tab(app.world(), resource);
        command(&mut app, Action::Tab(tab));
        pane_frames(&mut app, &clock, right, 2);
        for _ in 0..2 {
            command(&mut app, Action::Zoom);
            let group = model(&app).active().focused_group;
            for frame in 0..60 {
                pane_frames(&mut app, &clock, group, 1);
                assert_eq!(toggles(&app), [home], "frame {frame}");
                let w = app.world();
                let groups = &w
                    .resource::<State>()
                    .unwrap()
                    .chrome
                    .as_ref()
                    .unwrap()
                    .groups;
                for g in groups {
                    let tabs = w.get::<Rect>(g.strip.unwrap().scroll).unwrap();
                    assert!(tabs.w > 170., "frame {frame}: tabs were squeezed, {tabs:?}");
                }
            }
        }
    }
}

#[test]
fn the_device_browser_opens_in_a_pane_beside_a_chat() {
    let mut app = fixture();
    let a = chat(&mut app, "session-a", "draft");
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    // Offered like anything else that can go in a pane.
    let picks = picker::ids(app.world(), None);
    assert!(
        picks
            .iter()
            .any(|(t, p)| t == "Browser" && matches!(p, picker::Pick::Open(Resource::Browser, _)))
    );
    assert!(picks.iter().any(|(t, _)| t == "Open Browser…"));
    assert!(!crate::browser::in_front(app.world()));
    command(&mut app, Action::Split(Edge::Right));
    command(&mut app, Action::Open(Resource::Browser));
    app.update();
    let w = app.world();
    let (_, root) = crate::browser::workspace_item(w).unwrap();
    let bodies: Vec<_> = w
        .resource::<State>()
        .unwrap()
        .chrome
        .as_ref()
        .unwrap()
        .groups
        .iter()
        .map(|g| g.body)
        .collect();
    assert!(bodies.iter().any(|b| surfaces::descendant(w, root, *b)));
    assert!(bodies.iter().any(|b| surfaces::descendant(w, a.root, *b)));
    assert!(crate::browser::in_front(w));
    assert_eq!(surfaces::effective(w), SurfaceId::Web);
    // A link followed here loads in the pane; the Workspace stays.
    assert!(crate::browser::open(
        app.world_mut(),
        "https://example.org/"
    ));
    assert_eq!(surfaces::active(app.world()), SurfaceId::Workspace);
    let (title, _) = crate::browser::workspace_item(app.world()).unwrap();
    assert_eq!(title, "example.org");
    // Leaving gives the browser back to its own destination.
    surfaces::select(app.world_mut(), SurfaceId::Chat);
    app.update();
    assert!(!crate::browser::in_front(app.world()));
    surfaces::select(app.world_mut(), SurfaceId::Web);
    app.update();
    assert!(crate::browser::in_front(app.world()));
    assert_eq!(
        title,
        crate::browser::workspace_item(app.world()).unwrap().0
    );
}

#[test]
#[ignore = "GPU acceptance; writes verification/workspace-browser.png"]
fn browser_beside_chat_visual_acceptance() {
    let mut app = fixture();
    let a = chat(
        &mut app,
        "session-a",
        "What does this page say about lifetimes?",
    );
    enter(&mut app);
    command(&mut app, Action::Open(a.resource.clone()));
    command(&mut app, Action::Split(Edge::Right));
    command(&mut app, Action::Open(Resource::Browser));
    crate::browser::open(app.world_mut(), "https://doc.rust-lang.org/book/");
    ui::visual_tests::render_sized(&mut app, "workspace-browser", 1400, 860);
}
