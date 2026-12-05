use super::*;
use crate::menus::tests::{labels, pick};

fn inventory() -> Inventory {
    Inventory {
        parent_runtime_id: "here".into(),
        default_runtime_id: None,
        targets: vec![
            Target {
                runtime_id: "here".into(),
                label: "This Mac".into(),
                user_selectable: true,
                agent_selectable: true,
            },
            Target {
                runtime_id: "builder".into(),
                label: "Build box".into(),
                user_selectable: true,
                agent_selectable: true,
            },
        ],
    }
}
fn project(id: &str, title: &str, updated: &str) -> Project {
    Project {
        id: id.into(),
        title: title.into(),
        updated: updated.into(),
    }
}
fn session(app: &App) -> String {
    app.world()
        .resource::<Model>()
        .unwrap()
        .chat
        .session()
        .unwrap()
        .to_owned()
}
fn frames(app: &mut App) {
    for _ in 0..6 {
        app.update();
    }
}
/// A chat whose context has been read: no project yet, two workshops.
fn app() -> App {
    let mut app = crate::ui::app();
    app.world_mut().insert_resource(Viewport::new(1200., 800.));
    app.update();
    app.world_mut()
        .resource_mut::<Model>()
        .unwrap()
        .chat
        .hydrate(
            "chat".into(),
            "workshop".into(),
            vec![serde_json::json!({"entry_id":"user","entry_seq":1,"role":"user","content":"Hello"})],
            None,
        )
        .unwrap();
    frames(&mut app);
    let session = session(&app);
    // The pump sends commands each frame; what was asked is remembered.
    assert!(
        app.world()
            .resource::<Context>()
            .unwrap()
            .asked
            .contains(&session),
        "the chat's context is read once it is open"
    );
    apply(
        app.world_mut(),
        Update {
            command: Command {
                session,
                operation: Operation::Load,
            },
            result: Ok(Payload::Loaded {
                work: Ok(None),
                inventory: Some(inventory()),
                projects: Ok(vec![
                    project("w1", "medousa", "2026-12-03T10:00:00Z"),
                    project("w2", "rndr", "2026-12-04T09:00:00Z"),
                ]),
            }),
        },
    );
    frames(&mut app);
    app
}
fn chips(app: &App) -> Chips {
    app.world().resource::<Context>().unwrap().chips.unwrap()
}
fn label(app: &App, h: ControlHandle) -> String {
    app.world().get::<Label>(h.label).unwrap().text.clone()
}
fn shown(app: &App, e: Entity) -> bool {
    !app.world().has::<Hidden>(e)
}

#[test]
fn the_line_under_the_composer_names_the_project_and_workshop() {
    let app = app();
    let c = chips(&app);
    assert!(shown(&app, c.project.root) && shown(&app, c.workshop.root));
    assert_eq!(label(&app, c.project), "No project  ⌄");
    // Workers placed automatically until the chat picks a workshop.
    assert_eq!(label(&app, c.workshop), "Auto  ⌄");
    let card = app.world().resource::<Ui>().unwrap().compose;
    let line = app.world().get::<Parent>(c.project.root).unwrap().entity;
    assert_eq!(app.world().get::<Parent>(line).unwrap().entity, card);
}

#[test]
fn one_place_to_run_needs_no_workshop_picker() {
    let mut app = app();
    let only = Inventory {
        targets: inventory().targets.into_iter().take(1).collect(),
        ..inventory()
    };
    state(app.world_mut()).inventory = Some(only);
    state(app.world_mut()).shown.clear();
    frames(&mut app);
    let c = chips(&app);
    assert!(shown(&app, c.project.root));
    assert!(!shown(&app, c.workshop.root) && !shown(&app, c.dot));
}

#[test]
fn choosing_a_project_binds_it_and_runs_its_tools_where_it_lives() {
    let mut app = app();
    let session = session(&app);
    assert!(action(app.world_mut(), &HostIntent::Command(PROJECT)));
    frames(&mut app);
    let read = labels(app.world());
    // Most recent first, then a way out.
    assert_eq!(read, ["rndr", "medousa", "No project"]);
    pick(&mut app, "medousa");
    frames(&mut app);
    assert!(
        app.world()
            .resource::<Context>()
            .unwrap()
            .saving
            .contains(&session)
    );
    assert_eq!(label(&app, chips(&app).project), "Saving…  ⌄");
    assert_eq!(
        turn_target(app.world(), &session),
        Some(ExecutionTargetSelection::Exact {
            runtime_id: "here".into()
        })
    );
    apply(
        app.world_mut(),
        Update {
            command: Command {
                session: session.clone(),
                operation: Operation::Unbind,
            },
            result: Ok(Payload::Bound(Some("w1".into()))),
        },
    );
    frames(&mut app);
    assert_eq!(label(&app, chips(&app).project), "medousa  ⌄");
    assert_eq!(label(&app, chips(&app).workshop), "This Mac  ⌄");
}

#[test]
fn picking_a_workshop_is_remembered_for_the_chat_and_sent_with_turns() {
    let mut app = app();
    let session = session(&app);
    let key = format!("session:{}", crate::routing::wire_owned(&session));
    assert_eq!(
        turn_target(app.world(), &session),
        Some(ExecutionTargetSelection::Auto {
            requirements: ExecutionTargetRequirements {
                selection_key: Some(key),
                ..Default::default()
            }
        })
    );
    assert!(action(app.world_mut(), &HostIntent::Command(WORKSHOP)));
    frames(&mut app);
    assert_eq!(labels(app.world()), ["Auto", "This workshop", "Build box"]);
    pick(&mut app, "Build box");
    frames(&mut app);
    assert_eq!(label(&app, chips(&app).workshop), "Build box  ⌄");
    assert_eq!(
        turn_target(app.world(), &session),
        Some(ExecutionTargetSelection::Exact {
            runtime_id: "builder".into()
        })
    );
}

#[test]
fn coder_without_a_project_asks_for_one_before_sending() {
    let mut app = app();
    let session = session(&app);
    app.world_mut().resource_mut::<Model>().unwrap().mode = Some("coder".into());
    frames(&mut app);
    assert_eq!(label(&app, chips(&app).project), "Choose project  ⌄");
    assert!(before_send(app.world_mut(), &session).is_none());
    frames(&mut app);
    assert!(
        labels(app.world()).contains(&"Let Medousa set one up".to_owned()),
        "the project menu opens instead"
    );
    pick(&mut app, "Let Medousa set one up");
    frames(&mut app);
    // That pick is the explicit go-ahead for exactly one turn.
    let (_, setup) = before_send(app.world_mut(), &session).unwrap();
    assert!(setup);
    assert!(before_send(app.world_mut(), &session).is_none());
}

#[test]
fn binding_names_the_project_and_its_workshop() {
    let mut w = crate::ui::app();
    let w = w.world_mut();
    state(w).inventory = Some(inventory());
    choose(w, "chat", "w1");
    let commands = drain_commands(w);
    assert!(commands.iter().any(|c| c.session == "chat"
        && matches!(
            &c.operation,
            Operation::Bind { work, runtime } if work == "w1" && runtime.as_deref() == Some("here")
        )));
}

#[test]
#[ignore = "Parley/GPU picture of the context line and its menus"]
fn context_line_visual_acceptance() {
    use crate::ui::visual_tests::render_sized;
    for (width, name) in [(1200, "wide"), (760, "narrow")] {
        let mut app = app();
        let chat = session(&app);
        apply(
            app.world_mut(),
            Update {
                command: Command {
                    session: chat,
                    operation: Operation::Unbind,
                },
                result: Ok(Payload::Bound(Some("w1".into()))),
            },
        );
        render_sized(&mut app, &format!("native-chat-context-{name}"), width, 800);
        if width == 1200 {
            assert!(action(app.world_mut(), &HostIntent::Command(PROJECT)));
            render_sized(&mut app, "native-chat-context-projects", width, 800);
            // Menus fade in on the clock; let it settle, as menus' own pictures do.
            std::thread::sleep(std::time::Duration::from_millis(400));
            render_sized(&mut app, "native-chat-context-projects", width, 800);
            crate::menus::tests::pick(&mut app, "No project");
            assert!(action(app.world_mut(), &HostIntent::Command(WORKSHOP)));
            render_sized(&mut app, "native-chat-context-workshops", width, 800);
            std::thread::sleep(std::time::Duration::from_millis(400));
            render_sized(&mut app, "native-chat-context-workshops", width, 800);
            crate::menus::tests::pick(&mut app, "Build box");
            let chat = session(&app);
            apply(
                app.world_mut(),
                Update {
                    command: Command {
                        session: chat,
                        operation: Operation::Unbind,
                    },
                    result: Ok(Payload::Bound(None)),
                },
            );
            app.world_mut().resource_mut::<Model>().unwrap().mode = Some("coder".into());
            render_sized(&mut app, "native-chat-context-coder", width, 800);
        }
    }
}
