use super::*;
use crate::surfaces::SurfaceId;
use medousa_types::UserProfileRecordDto;
use serde_json::json;

fn context() -> Value {
    json!({
        "graph_depth_used": 1,
        "user": {"user_id": "user:default", "timezone": "UTC", "preferences": {
            "timezone": "Europe/Lisbon",
            "display_name": "Dee Vaz",
            "reply_length": "short",
            "note_1": "Allergic to cilantro",
            "empty": ""
        }},
        "contacts": [
            {"contact_id": "c1", "display_name": "Sam"},
            {"contact_id": "c2", "display_name": "Alex"}
        ],
        "relationships": [
            {"relationship_id": "r1", "relationship_kind": "manager", "trust_level": 0.8,
             "confidence": 0.9, "policy_tags": ["role:engineering_lead", "employer:Acme"],
             "target_entity_ref": {"entity_type": "ContactEntity", "entity_id": "c1"}},
            {"relationship_id": "r2", "relationship_kind": {"type": "Legacy", "value": "mentor"},
             "trust_level": 0.5, "confidence": 0.4,
             "target_entity_ref": {"entity_type": "OrgEntity", "entity_id": "o1"}}
        ],
        "flattened_claims": [{"claim_id": "k1", "summary": "Builds Medousa", "confidence": 0.7}]
    })
}

fn profiles() -> ListUserProfilesResponse {
    let record = |id: &str, name: &str, default: bool| UserProfileRecordDto {
        profile_id: id.into(),
        display_name: name.into(),
        created_at: chrono::Utc::now(),
        is_default: default,
        archived: false,
    };
    ListUserProfilesResponse {
        profiles: vec![
            record("user:default", "Personal", true),
            record("user:work", "Work", false),
        ],
        active_profile_id: "user:default".into(),
        resolved_user_id: "user:default".into(),
    }
}

fn node(key: &str, when: &str, summary: &str) -> LocusNodeSummary {
    serde_json::from_value(json!({
        "sync_key": key, "session_id": "s1", "tier": "raw", "timestamp": when,
        "context_summary": summary, "psi": 1.0, "rho": 0.5, "kappa": 0.5,
        "user_avec": {"stability": 0.8, "friction": 0.2, "logic": 0.6, "autonomy": 0.7, "psi": 2.3}
    }))
    .unwrap()
}

#[test]
fn context_becomes_people_facts_preferences_and_connections() {
    let e = entries(&context());
    let titles: Vec<_> = e.iter().map(|e| (e.shelf, e.title.as_str())).collect();
    assert_eq!(
        titles,
        [
            (Shelf::Person, "Alex"),
            (Shelf::Person, "Sam"),
            (Shelf::Connection, "Mentor"),
            (Shelf::Fact, "Builds Medousa"),
            (Shelf::Fact, "Saved fact"),
            (Shelf::Preference, "Display Name"),
            (Shelf::Preference, "Reply Length"),
            (Shelf::Preference, "Timezone"),
        ]
    );
    let sam = e.iter().find(|e| e.title == "Sam").unwrap();
    assert_eq!(sam.detail, "Manager · engineering lead · at Acme");
    assert_eq!((sam.trust, sam.confidence), (Some(0.8), Some(0.9)));
    assert_eq!(sam.correction, "Sam is my ");
    let alex = e.iter().find(|e| e.title == "Alex").unwrap();
    assert_eq!(alex.detail, "Person in your profile");
    assert_eq!(alex.trust, None);
    let tz = e.iter().find(|e| e.title == "Timezone").unwrap();
    assert_eq!(
        tz.detail, "Europe/Lisbon",
        "the preference outranks the user field"
    );
    assert!(
        e.iter().all(|e| e.title != "Empty"),
        "blank preferences are left out"
    );
    assert!(entries(&json!({})).is_empty());
}

#[test]
fn telling_medousa_reads_people_preferences_and_notes() {
    let t = |s: &str| {
        let r = teach(s).unwrap();
        (r.fact_kind, r.subject, r.statement)
    };
    let own = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(t("Sam is my manager"), own("person", "Sam", "manager"));
    assert_eq!(
        t("my time zone is America/Chicago"),
        own("preference", "timezone", "America/Chicago")
    );
    assert_eq!(
        t("I prefer short answers"),
        own("preference", "preference", "short answers")
    );
    assert_eq!(t("call me Dee"), own("preference", "display_name", "Dee"));
    let long = "é".repeat(60);
    let (kind, subject, statement) = t(&long);
    assert_eq!((kind.as_str(), subject.chars().count()), ("note", 48));
    assert_eq!(statement, long);
    assert!(teach("   ").is_none());
    assert_eq!(teach("x").unwrap().source.as_deref(), Some("user_direct"));
}

fn app() -> (App, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = crate::ui::app();
    crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("authority-a", "Studio")],
    );
    // Settings is about the Studio. The fixture runs no worker, so the
    // reads wait for each test to answer them.
    app.world_mut()
        .resource_mut::<crate::workshops::Workshops>()
        .unwrap()
        .bindings
        .insert(SurfaceId::Settings, Binding::new("authority-a".into()));
    app.world_mut().insert_resource(Viewport::new(1280., 900.));
    app.update();
    (app, dir)
}

fn state(w: &World) -> &State {
    w.resource::<Slot>().unwrap().0.as_ref().unwrap()
}

/// Answer the queued reads as the daemon would.
fn answer(w: &mut World) {
    for command in take_commands(w) {
        let result = Ok(match &command.kind {
            Kind::Profiles => Response::Profiles(profiles()),
            Kind::Context(user) => {
                assert_eq!(user.as_deref(), Some("user:default"));
                Response::Context(context())
            }
            Kind::Nodes => Response::Nodes(LocusNodesListResponse {
                retrieved: 2,
                nodes: vec![
                    node("old", "2026-11-01T10:00:00Z", "An older chat"),
                    node(
                        "new",
                        "2026-12-01T10:00:00Z",
                        "Planned the profile\nwith rndr",
                    ),
                ],
            }),
            _ => continue,
        });
        apply(w, Update { command, result });
    }
}

fn press(app: &mut App, id: u64) {
    let host = HostIntent::Command(id);
    let w = app.world_mut();
    assert!(crate::surfaces::action(w, &host) || action(w, &host));
    app.update();
}

#[test]
fn the_rail_avatar_opens_the_profile_with_what_medousa_knows() {
    let (mut app, _dir) = app();
    // The rail learns the person's name before the profile ever opens.
    answer(app.world_mut());
    answer(app.world_mut());
    app.update();
    let w = app.world();
    assert_eq!(state(w).name().as_deref(), Some("Dee Vaz"));
    assert!(
        state(w).nodes.is_none(),
        "memories wait for the profile to open"
    );
    let rail = crate::surfaces::rail(w).unwrap();
    let children = &w.get::<Children>(rail).unwrap().list;
    let avatar = state(w).avatar;
    assert_eq!(
        children[children.len() - 2],
        avatar,
        "the avatar sits just above Settings"
    );
    assert!(
        w.has::<Hidden>(state(w).glyph),
        "initials replace the glyph"
    );

    press(&mut app, OPEN);
    assert_eq!(crate::surfaces::active(app.world()), SurfaceId::Profile);
    answer(app.world_mut());
    app.update();
    let s = state(app.world());
    assert_eq!(s.nodes.as_ref().unwrap()[0].sync_key, "new", "newest first");
    assert!(s.switch.is_some(), "two profiles offer a switch");
    let wash = children_of(app.world(), avatar)[0];
    assert!(
        !app.world().has::<Hidden>(wash),
        "the avatar shows it is current"
    );

    // Selecting a person opens the card; correcting prefills the field.
    let sam = s
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Select(Selected::Entry(id)) if id == "contact:c1"))
        .map(|(id, _)| *id)
        .unwrap();
    press(&mut app, sam);
    let s = state(app.world());
    assert_eq!(s.selected, Some(Selected::Entry("contact:c1".into())));
    let correct = s
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Correct(_)))
        .map(|(id, _)| *id)
        .unwrap();
    press(&mut app, correct);
    let s = state(app.world());
    let field = s.teach.unwrap();
    assert_eq!(app.world().get::<Label>(field).unwrap().text, "Sam is my ");
}

#[test]
fn remembering_sends_the_resolved_user_and_reloads() {
    let (mut app, _dir) = app();
    answer(app.world_mut());
    answer(app.world_mut());
    press(&mut app, OPEN);
    answer(app.world_mut());
    answer(app.world_mut());
    app.update();
    let field = state(app.world()).teach.unwrap();
    app.world_mut().get_mut::<Label>(field).unwrap().text = "Sam is my manager".into();
    app.update();
    run(app.world_mut(), Action::Remember);
    let commands = take_commands(app.world_mut());
    let [command] = &commands[..] else {
        panic!("one remember request")
    };
    let Kind::Remember(r) = &command.kind else {
        panic!("a remember request")
    };
    assert_eq!(r.user_id.as_deref(), Some("user:default"));
    assert_eq!(r.fact_kind, "person");
    let command = commands.into_iter().next().unwrap();
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Remembered(IdentityRememberResponse {
                committed: true,
                requires_confirmation: false,
                proposal_ids: vec![],
                digest_preview: None,
                message: String::new(),
            })),
        },
    );
    app.update();
    let s = state(app.world());
    assert_eq!(s.notice.as_deref(), Some("Remembered."));
    assert!(s.profiles_read.is_some(), "the profile reloads");
    let field = s.teach.unwrap();
    assert!(app.world().get::<Label>(field).unwrap().text.is_empty());
}

#[test]
fn stale_answers_and_another_workshop_leave_the_profile_alone() {
    let (mut app, _dir) = app();
    let stale = take_commands(app.world_mut());
    assert_eq!(stale.len(), 1);
    // A newer read replaces the one in flight.
    {
        let s = app
            .world_mut()
            .resource_mut::<Slot>()
            .unwrap()
            .0
            .as_mut()
            .unwrap();
        s.profiles_read = None;
        s.refresh();
    }
    for command in stale {
        apply(
            app.world_mut(),
            Update {
                command,
                result: Ok(Response::Profiles(profiles())),
            },
        );
    }
    assert!(
        state(app.world()).profiles.is_none(),
        "an old answer is dropped"
    );
    answer(app.world_mut());
    answer(app.world_mut());
    assert!(state(app.world()).context.is_some());
    // Pointing Settings at another workshop starts over.
    let w = app.world_mut();
    let mut binding = crate::workshops::binding(w, SurfaceId::Settings).unwrap();
    binding.select("authority-b".into());
    w.resource_mut::<crate::workshops::Workshops>()
        .unwrap()
        .bindings
        .insert(SurfaceId::Settings, binding);
    app.update();
    let s = state(app.world());
    assert!(s.context.is_none() && s.entries.is_empty());
    assert!(s.profiles_read.is_some(), "the new workshop is read");
}

#[test]
#[ignore = "GPU capture of the profile"]
fn profile_visual_acceptance() {
    let (mut app, _dir) = app();
    answer(app.world_mut());
    answer(app.world_mut());
    press(&mut app, OPEN);
    answer(app.world_mut());
    answer(app.world_mut());
    run(
        app.world_mut(),
        Action::Select(Selected::Memory("new".into())),
    );
    crate::ui::visual_tests::render_sized(&mut app, "profile", 1280, 860);
}
