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
    assert_eq!(t("My manager is Sam"), own("person", "Sam", "manager"));
    assert_eq!(
        t("my team lead is Ana Ruiz"),
        own("person", "Ana Ruiz", "team lead")
    );
    assert_eq!(t("My favourite colour is blue").0, "note");
    // What each suggestion starts the bar with reads as what it suggests,
    // once finished.
    let finish = ["Europe/Lisbon", "Sam", "short"];
    let kinds = [
        own("preference", "timezone", "Europe/Lisbon"),
        own("person", "Sam", "manager"),
        own("preference", "preference", "answers that are short"),
    ];
    for ((_, start), (end, want)) in space::EXAMPLES.iter().zip(finish.iter().zip(kinds)) {
        assert_eq!(t(&format!("{start}{end}")), want);
    }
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

fn show(app: &mut App, mode: Mode) {
    let s = app
        .world_mut()
        .resource_mut::<Slot>()
        .unwrap()
        .0
        .as_mut()
        .unwrap();
    s.mode = mode;
    s.redraw = true;
    app.update();
}

fn state_mut(w: &mut World) -> &mut State {
    w.resource_mut::<Slot>().unwrap().0.as_mut().unwrap()
}

fn key(app: &mut App, k: NamedKey) -> bool {
    let event = KeyEvent::named(k, Modifiers::default());
    let used = space::key(state_mut(app.world_mut()), &event);
    app.update();
    used
}

/// Memories from two sessions: `a` with three, the newest, and `b` with one.
fn sessions() -> Vec<LocusNodeSummary> {
    let at = |key: &str, session: &str, when: &str| {
        let mut n = node(key, when, &format!("Memory {key}"));
        n.session_id = session.into();
        n
    };
    vec![
        at("a1", "a", "2026-12-01T09:00:00Z"),
        at("a2", "a", "2026-12-01T10:00:00Z"),
        at("a3", "a", "2026-12-01T11:00:00Z"),
        at("b1", "b", "2026-11-20T10:00:00Z"),
    ]
}

/// One note written in session `a`, and one on its own.
fn notes() -> Vec<VaultNoteSummary> {
    let note = |path: &str, title: &str, tags: &[&str]| VaultNoteSummary {
        path: path.into(),
        title: title.into(),
        modified_at_utc: chrono::Utc::now(),
        kind: "note".into(),
        tags: tags.iter().map(|t| t.to_string()).collect(),
    };
    vec![
        note("plans/profile.md", "Profile plan", &["chat:a", "design"]),
        note("ideas.md", "Ideas", &[]),
    ]
}

fn bundle_json() -> Value {
    json!({
        "format_version": 1,
        "profile_id": "user:work",
        "display_name": "Work",
        "exported_at": "2026-12-01T10:00:00Z",
        "identity": {"user_id": "user:work", "channel_id": "default", "identity_context": {}},
        "locus": {"profile_slug": "work", "sessions": [], "node_count": 0}
    })
}

/// Open the profile with what Medousa knows and two sessions of memories.
/// Forge work in two projects; the launch mentions Sam.
fn work() -> Value {
    json!([
        {"id": "w1", "title": "Ship the launch page", "brief": "Sam wants it before Friday",
         "human_phase": "in_review", "target": {"kind": "git", "repo_path": "/code/launch"},
         "updated_at": "2026-12-04T10:00:00Z"},
        {"id": "w2", "title": "Write the press note", "brief": "",
         "human_phase": "draft", "target": {"kind": "git", "repo_path": "/code/launch"},
         "updated_at": "2026-12-02T10:00:00Z"},
        {"id": "w3", "title": "Split the engine crate", "brief": "",
         "human_phase": "running", "target": {"kind": "git", "repo_path": "/code/medousa"},
         "updated_at": "2026-11-20T10:00:00Z"}
    ])
}

/// The profile open on its space, with everything answered.
fn open_space() -> (App, tempfile::TempDir) {
    open_space_with(work(), notes())
}

/// The profile open on its space, with this work and these notes.
fn open_space_with(work: Value, notes: Vec<VaultNoteSummary>) -> (App, tempfile::TempDir) {
    open_space_from(context(), sessions(), work, notes)
}

/// The profile open on its space, with everything answered as given.
fn open_space_from(
    context: Value,
    sessions: Vec<LocusNodeSummary>,
    work: Value,
    notes: Vec<VaultNoteSummary>,
) -> (App, tempfile::TempDir) {
    let (mut app, dir) = app();
    answer(app.world_mut());
    answer(app.world_mut());
    press(&mut app, OPEN);
    for _ in 0..2 {
        for command in take_commands(app.world_mut()) {
            let result = Ok(match &command.kind {
                Kind::Profiles => Response::Profiles(profiles()),
                Kind::Context(_) => Response::Context(context.clone()),
                Kind::Nodes => Response::Nodes(LocusNodesListResponse {
                    retrieved: sessions.len(),
                    nodes: sessions.clone(),
                }),
                Kind::Notes => Response::Notes(VaultNotesListResponse {
                    notes: notes.clone(),
                    vault_generation: None,
                    next_cursor: None,
                    truncated: false,
                    reset_required: false,
                }),
                Kind::Work => Response::Work(work.clone()),
                _ => continue,
            });
            apply(app.world_mut(), Update { command, result });
        }
    }
    app.update();
    app.update();
    (app, dir)
}

/// Land the camera where it's going, and draw.
fn land(app: &mut App) {
    app.update();
    space::settle(app.world_mut());
    app.update();
}

/// Where `t` shows in the window, at its middle.
fn on_screen(app: &App, t: &space::Target) -> [f32; 2] {
    let s = state(app.world());
    let rect = rndr_paint::pan_zoom::slot_rect(app.world(), space::SLOT).unwrap();
    let (at, _) = space::place(s, t).unwrap();
    let [x, y] = space::camera(s).content_to_view(at);
    [rect.x + x as f32, rect.y + y as f32]
}

fn click(app: &mut App, at: [f32; 2]) {
    pointer(app, at, true, true, false);
    pointer(app, at, false, false, true);
    pointer(app, at, false, false, false);
    take_commands(app.world_mut());
    land(app);
}

fn titles(clusters: Vec<(String, Vec<String>)>) -> Vec<String> {
    clusters.into_iter().map(|(t, _)| t).collect()
}

#[test]
fn the_space_answers_what_medousa_knows_a_level_at_a_time() {
    let (mut app, _dir) = open_space();
    let s = state(app.world());
    assert_eq!(s.mode, Mode::Space, "the profile opens on its space");
    assert_eq!(s.space.level, space::Level::All);
    let said = |r| space::sentence_of(state(app.world()), r).unwrap();
    assert_eq!(
        said(space::Region::You),
        "You go by Dee Vaz and keep Europe/Lisbon time. It knows 2 facts about you."
    );
    assert_eq!(
        said(space::Region::People),
        "Sam and Alex. It trusts Sam most."
    );
    assert_eq!(
        said(space::Region::Projects),
        "2 projects with 3 pieces of work. Busiest lately: launch."
    );
    assert_eq!(
        said(space::Region::Preferences),
        "3 preferences: Display Name, Reply Length and Timezone."
    );
    assert!(
        said(space::Region::Lately)
            .starts_with("Memories from 2 sessions lately. The newest, “Memory a3”")
    );
    // People gather by how they relate, not by kind; projects by repository.
    assert_eq!(
        titles(space::clusters_of(
            state(app.world()),
            space::Region::People
        )),
        ["Work", "Others", "Connections"]
    );
    assert_eq!(
        space::clusters_of(state(app.world()), space::Region::Projects),
        [
            (
                "launch".to_string(),
                vec![
                    "Ship the launch page".to_string(),
                    "Write the press note".to_string()
                ]
            ),
            (
                "medousa".to_string(),
                vec!["Split the engine crate".to_string()]
            )
        ]
    );

    // Choosing an area glides in to it; choosing a thing opens it.
    land(&mut app);
    let people = on_screen(&app, &space::Target::Zone(space::Region::People));
    click(&mut app, people);
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Region(space::Region::People)
    );
    let sam = space::Target::Chip(space::Thing::Entry("contact:c1".into()));
    let at = on_screen(&app, &sam);
    click(&mut app, at);
    let s = state(app.world());
    assert_eq!(
        s.space.level,
        space::Level::Item(space::Thing::Entry("contact:c1".into()))
    );
    assert_eq!(s.selected, Some(Selected::Entry("contact:c1".into())));

    // Sam's card says where else Sam shows up, and following it glides
    // across to the project.
    let also = space::also(s, &Selected::Entry("contact:c1".into()));
    assert_eq!(
        also,
        [(
            "Ship the launch page · launch".to_string(),
            space::Thing::Work("w1".into())
        )]
    );
    let visit = s
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Visit(space::Level::Item(space::Thing::Work(id))) if id == "w1"))
        .map(|(id, _)| *id)
        .expect("the card offers the project");
    press(&mut app, visit);
    let s = state(app.world());
    assert_eq!(
        s.space.level,
        space::Level::Item(space::Thing::Work("w1".into()))
    );
    assert_eq!(s.selected, Some(Selected::Work("w1".into())));
    // The breadcrumb says where the camera is, and leads back out.
    assert_eq!(
        space::crumbs(s),
        [
            ("Everything".to_string(), Some(space::Level::All)),
            (
                "Projects".to_string(),
                Some(space::Level::Region(space::Region::Projects))
            ),
            ("Ship the launch page".to_string(), None),
        ]
    );
    assert!(s.actions.values().any(|a| matches!(
        a,
        Action::Visit(space::Level::Region(space::Region::Projects))
    )));
    // Its stage is on the card, in words; the space leaves it uncoloured.
    assert!(
        app.world()
            .query::<Label>()
            .iter()
            .any(|(_, l)| l.text == "In review"),
        "the card names the work's stage"
    );

    // Escape steps back out, a level at a time.
    assert!(key(&mut app, NamedKey::Escape));
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Region(space::Region::Projects)
    );
    assert!(state(app.world()).selected.is_none(), "the card closes");
    assert!(key(&mut app, NamedKey::Escape));
    assert_eq!(state(app.world()).space.level, space::Level::All);
    assert!(!key(&mut app, NamedKey::Escape), "nothing further out");
}

#[test]
fn asking_glides_to_the_answer_and_the_keyboard_walks_the_space() {
    let (mut app, _dir) = open_space();
    assert!(
        app.world()
            .has::<Focusable>(rndr_paint::pan_zoom::slot_entity(app.world(), space::SLOT).unwrap())
    );
    space::ask(state_mut(app.world_mut()), "  sam ");
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Item(space::Thing::Entry("contact:c1".into()))
    );
    space::ask(state_mut(app.world_mut()), "projects");
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Region(space::Region::Projects)
    );
    space::ask(state_mut(app.world_mut()), "kites");
    assert_eq!(
        state(app.world()).space.said.as_deref(),
        Some("Medousa doesn't know anything about “kites” yet.")
    );

    space::go(state_mut(app.world_mut()), space::Level::All);
    land(&mut app);
    // From about you, right is people; Enter goes in.
    assert!(key(&mut app, NamedKey::Home));
    assert!(key(&mut app, NamedKey::ArrowRight));
    assert_eq!(
        state(app.world()).space.cursor,
        Some(space::Target::Zone(space::Region::People))
    );
    assert!(key(&mut app, NamedKey::Enter));
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Region(space::Region::People)
    );
    // Inside, the keyboard reaches the people; Enter opens one.
    assert!(key(&mut app, NamedKey::Home));
    assert!(key(&mut app, NamedKey::Enter));
    assert!(matches!(
        state(app.world()).selected,
        Some(Selected::Entry(_))
    ));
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
    // The initials sit on a small version of the person's orb, in the
    // accent until their memories are read.
    let orb = children_of(w, state(w).face)[0];
    assert_eq!(
        w.get::<EffectSlot>(orb).map(|e| e.id),
        Some(atmosphere::AVATAR)
    );
    let initials = children_of(w, orb)[0];
    assert_eq!(w.get::<Label>(initials).unwrap().text, "DV");
    let face = space::face_now(w);
    let accent = w
        .resource::<rndr_ui::UiTheme>()
        .unwrap()
        .color(rndr_ui::Token::Accent);
    let lit = face.orb.expect("an orb");
    assert_eq!(lit.hues[0][..3], [accent.r, accent.g, accent.b]);
    assert!(face.blobs.is_empty() && !face.stars, "only the orb");

    press(&mut app, OPEN);
    assert_eq!(crate::surfaces::active(app.world()), SurfaceId::Profile);
    answer(app.world_mut());
    show(&mut app, Mode::List);
    let s = state(app.world());
    assert_eq!(s.nodes.as_ref().unwrap()[0].sync_key, "new", "newest first");
    let felt = space::face_now(app.world()).orb.unwrap();
    assert_ne!(felt.hues, lit.hues, "the orb takes how memories felt");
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
fn opening_a_memory_reads_its_session_and_opens_it_as_a_crystal() {
    let (mut app, _dir) = open_space();
    space::go(
        state_mut(app.world_mut()),
        space::Level::Item(space::Thing::Memory("a2".into())),
    );
    // The session's own memories are read past the newest 200.
    let commands = take_commands(app.world_mut());
    let [command] = &commands[..] else {
        panic!("one session read")
    };
    assert!(matches!(&command.kind, Kind::Session(id) if id == "a"));
    let mut older = node("a0", "2026-10-01T10:00:00Z", "Where it began");
    older.session_id = "a".into();
    apply(
        app.world_mut(),
        Update {
            command: commands.into_iter().next().unwrap(),
            result: Ok(Response::Nodes(LocusNodesListResponse {
                retrieved: 1,
                nodes: vec![older],
            })),
        },
    );
    land(&mut app);
    let s = state(app.world());
    assert!(space::place(s, &space::Target::Chip(space::Thing::Memory("a0".into()))).is_some());
    assert_eq!(
        s.selected,
        Some(Selected::Memory("a2".into())),
        "its card opens"
    );

    // The card floats over the space; the camera moves clear of it.
    let camera = space::camera(s);
    assert_eq!(camera.zoom, 6.);
    let (at, _) = space::place(s, &space::Target::Chip(space::Thing::Memory("a2".into()))).unwrap();
    let view = camera.content_to_view(at);
    let rect = rndr_paint::pan_zoom::slot_rect(app.world(), space::SLOT).unwrap();
    // The card floats over the right: 320 wide, with 24 to spare.
    assert!(
        (view[0] - f64::from(rect.w - 344.) / 2.).abs() < 1.,
        "the memory is centred in what the card leaves"
    );
    // How it felt: a bar for each part but ψ, in that part's colour. The
    // card stays as it is from frame to frame, even once the text engine
    // has changed, so its bars are drawn.
    app.world_mut().insert_resource(
        std::sync::Arc::new(rndr_render::ParleyText::new()) as std::sync::Arc<dyn rndr_core::TextEngine>,
    );
    for _ in 0..3 {
        app.update();
    }
    let bars = |app: &App| -> Vec<(Entity, String, Option<Color>)> {
        let w = app.world();
        w.entities_with::<AccessMark>()
            .into_iter()
            .filter(|e| w.get::<AccessMark>(*e).map(|m| m.0) == Some(AccessRole::ProgressIndicator))
            .map(|e| {
                let name = w.get::<Semantics>(e).and_then(|s| s.name.clone()).unwrap_or_default();
                let fill = rndr_core::children_of(w, e)
                    .into_iter()
                    .find(|c| !w.has::<Hidden>(*c))
                    .and_then(|c| w.get::<Color>(c).copied());
                (e, name, fill)
            })
            .collect()
    };
    let before = bars(&app);
    app.update();
    assert_eq!(bars(&app), before, "the card isn't built again every frame");
    let ui = app.world().resource::<rndr_ui::UiTheme>().unwrap();
    for (k, part) in space::PARTS[..4].iter().enumerate() {
        let hue = ui.color(space::HUES[k]);
        assert!(
            before.iter().any(|(_, name, fill)| name == part && *fill == Some(hue)),
            "{part} in its colour: {before:?}"
        );
    }
    // It's drawn as a crystal that turns, not by the atmosphere.
    assert!(space::sky_now(app.world()).orb.is_none());
    let clock = rndr_core::ManualClock::handle();
    app.set_clock(clock.clone());
    let before = space::spin_of(state(app.world()));
    for _ in 0..5 {
        clock.advance(std::time::Duration::from_millis(16));
        app.update();
    }
    assert!(space::spin_of(state(app.world())) > before, "it turns");

    assert!(key(&mut app, NamedKey::Escape));
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Region(space::Region::Lately)
    );
    let still = space::spin_of(state(app.world()));
    clock.advance(std::time::Duration::from_millis(16));
    app.update();
    assert_eq!(space::spin_of(state(app.world())), still, "and stops once it's closed");
}

fn pointer(app: &mut App, at: [f32; 2], pressed: bool, down: bool, released: bool) {
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.pointer.position = at;
    input.pointer.press_at = pressed.then_some(at).or(input.pointer.press_at);
    input.pointer.pressed = pressed;
    input.pointer.down = down;
    input.pointer.released = released;
    input.pointer.button = PointerButton::Left;
    app.update();
}

#[test]
fn areas_share_the_circle_by_how_much_they_hold() {
    // Equal areas split it evenly, the first centred at the top.
    let even = space::slices(&[3; 6]);
    for (k, (centre, width)) in even.iter().enumerate() {
        assert!((width - std::f64::consts::TAU / 6.).abs() < 1e-9);
        let want = -std::f64::consts::FRAC_PI_2 + k as f64 * std::f64::consts::TAU / 6.;
        assert!((centre - want).abs() < 1e-9);
    }
    // A full area gets more, but not so much it crowds the rest out; an
    // empty one gets least.
    let w: Vec<f64> = space::slices(&[3, 3, 90, 3, 0, 3]).iter().map(|s| s.1).collect();
    assert!((w.iter().sum::<f64>() - std::f64::consts::TAU).abs() < 1e-9);
    assert!(w[2] > w[0] * 2. && w[2] < std::f64::consts::PI);
    assert!(w[4] < w[0] && w[4] > 0.3);

    // From above, each group gets a turn until twelve show.
    assert_eq!(space::quotas(&[40, 2, 30], 12), [5, 2, 5]);
    assert_eq!(space::quotas(&[3, 2], 12), [3, 2]);
    // The ones that show spread round their ring, the rest fill between.
    assert_eq!(space::slots(6, 3), [0, 2, 4, 1, 3, 5]);
    assert_eq!(space::slots(3, 5), [0, 1, 2]);
}

/// Paint `app` at `size` on `level` and check the text the space drew:
/// inside it, clear of the glass, of every other label, and of everything
/// that can be pointed at.
fn labels_hold(app: &mut App, size: [f32; 2], level: Option<space::Level>, scene: &str) {
    use rndr_paint::items::Shape;
    app.world_mut()
        .insert_resource(Viewport::new(size[0], size[1]));
    if let Some(level) = level.clone() {
        space::go(state_mut(app.world_mut()), level);
    }
    land(app);
    let frame = rndr_paint::frame(app);
    let w = app.world();
    let slot = rndr_paint::pan_zoom::slot_entity(w, space::SLOT).unwrap();
    let r = *w.get::<Rect>(slot).unwrap();
    let [x0, y0, x1, y1] = [r.x, r.y, r.x + r.w, r.y + r.h].map(f64::from);
    let s = state(w);
    let glass = space::glass(s, [x1 - x0, y1 - y0]).map(|g| [g[0] + x0, g[1] + y0, g[2], g[3]]);
    let dots: Vec<([f64; 2], f64)> = space::items_of(s)
        .into_iter()
        .filter(|i| i.reach.is_some() && !matches!(i.key, space::Target::Zone(_)))
        .filter_map(|i| match i.shape {
            Shape::Circle { center, radius } => Some(([center[0] + x0, center[1] + y0], radius)),
            Shape::Rect { .. } => None,
        })
        .collect();
    // The space's text: what's drawn with its middle in the space.
    let texts: Vec<(String, [f64; 4])> = frame
        .texts()
        .into_iter()
        .map(|t| {
            let b = t.bounds;
            (t.text, [b.x, b.y, b.w, b.h].map(f64::from))
        })
        .filter(|(_, b)| {
            let [cx, cy] = [b[0] + b[2] / 2., b[1] + b[3] / 2.];
            cx > x0 && cx < x1 && cy > y0 && cy < y1
        })
        .collect();
    let at = format!("{scene} at {size:?} on {level:?}");
    assert!(!texts.is_empty(), "nothing named, {at}");
    // Glyph boxes can run a hair past their advance into the next run.
    let hits = |a: &[f64; 4], b: &[f64; 4]| {
        a[0] + 1. < b[0] + b[2]
            && b[0] + 1. < a[0] + a[2]
            && a[1] + 1. < b[1] + b[3]
            && b[1] + 1. < a[1] + a[3]
    };
    for (k, (said, b)) in texts.iter().enumerate() {
        assert!(
            b[0] >= x0 && b[1] >= y0 && b[0] + b[2] <= x1 && b[1] + b[3] <= y1,
            "{said:?} past the edge, {at}: {b:?}"
        );
        for g in &glass {
            assert!(!hits(b, g), "{said:?} under the glass {g:?}, {at}");
        }
        for (other, c) in &texts[k + 1..] {
            assert!(!hits(b, c), "{said:?} over {other:?}, {at}: {b:?} {c:?}");
        }
        for (c, r) in &dots {
            let x = c[0].clamp(b[0], b[0] + b[2]);
            let y = c[1].clamp(b[1], b[1] + b[3]);
            assert!(
                (x - c[0]).hypot(y - c[1]) >= *r,
                "{said:?} over a node at {c:?}, {at}: {b:?}"
            );
        }
    }
}

#[test]
fn labels_never_overlap_anywhere_in_the_space() {
    use space::{Level, Region, Thing};
    let sizes = [[1280., 860.], [760., 700.]];
    let areas = [
        Region::You,
        Region::People,
        Region::Projects,
        Region::Lately,
        Region::Notes,
        Region::Preferences,
    ];
    let engine = || {
        std::sync::Arc::new(rndr_render::ParleyText::new()) as std::sync::Arc<dyn rndr_core::TextEngine>
    };

    let (mut app, _dir) = open_space();
    app.world_mut().insert_resource(engine());
    for size in sizes {
        labels_hold(&mut app, size, Some(Level::All), "the fixture");
        // Pointed at, an area's name opens into a card.
        let people = on_screen(&app, &space::Target::Zone(Region::People));
        pointer(&mut app, people, false, false, false);
        labels_hold(&mut app, size, None, "the fixture, pointing at People");
        pointer(&mut app, [2., 2.], false, false, false);
        for r in areas {
            labels_hold(&mut app, size, Some(Level::Region(r)), "the fixture");
        }
        for thing in [
            Thing::Entry("contact:c1".into()),
            Thing::Work("w1".into()),
            Thing::Memory("a2".into()),
        ] {
            labels_hold(&mut app, size, Some(Level::Item(thing)), "the fixture");
        }
        run(app.world_mut(), Action::Felt(Some(1)));
        labels_hold(&mut app, size, Some(Level::Region(Region::Lately)), "felt");
        run(app.world_mut(), Action::Felt(None));
    }

    let (mut app, _dir) = open_space_with(many_tasks(30), vec![]);
    app.world_mut().insert_resource(engine());
    for size in sizes {
        labels_hold(&mut app, size, Some(Level::All), "a full profile");
        labels_hold(&mut app, size, Some(Level::Region(Region::Projects)), "a full profile");
        labels_hold(&mut app, size, Some(Level::Item(Thing::Work("w7".into()))), "a full profile");
    }

    let (mut app, _dir) = blank();
    app.world_mut().insert_resource(engine());
    for size in sizes {
        labels_hold(&mut app, size, Some(Level::All), "a new profile");
    }
}

#[test]
fn a_full_area_shows_twelve_from_above_and_an_empty_one_sleeps() {
    let (mut app, _dir) = open_space_with(many_tasks(30), vec![]);
    land(&mut app);
    let s = state(app.world());
    let zones = space::zones(s);
    let of = |r: space::Region| zones.iter().find(|z| z.0 == r).unwrap();
    let projects = of(space::Region::Projects);
    assert_eq!((projects.3, projects.4), (30, 18), "30 in it, 18 wait inside");
    assert_eq!(space::shown(s, space::Region::Projects), 12);
    assert_eq!(of(space::Region::Notes).3, 0, "no notes: Notes sleeps");
    for (k, a) in zones.iter().enumerate() {
        for b in &zones[k + 1..] {
            let apart = (a.1[0] - b.1[0]).hypot(a.1[1] - b.1[1]);
            assert!(apart >= a.2 + b.2, "{:?} and {:?} overlap", a.0, b.0);
        }
    }
    // Going in shows everything.
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::Projects),
    );
    land(&mut app);
    assert_eq!(space::shown(state(app.world()), space::Region::Projects), 30);
}

#[test]
fn going_into_an_area_fades_the_others_gradually_and_back() {
    let (mut app, _dir) = open_space();
    let clock = rndr_core::ManualClock::handle();
    app.set_clock(clock.clone());
    land(&mut app);
    let frame = |app: &mut App| {
        clock.advance(std::time::Duration::from_millis(16));
        app.update();
    };
    let others = |app: &App| space::presence_of(state(app.world()), space::Region::Projects);
    assert_eq!(others(&app), 1.);
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::People),
    );
    frame(&mut app);
    frame(&mut app);
    let first = others(&app);
    assert!(first < 1. && first > 0.3, "it starts to fade: {first}");
    assert_eq!(
        space::presence_of(state(app.world()), space::Region::People),
        1.,
        "the area you're in stays"
    );
    for _ in 0..40 {
        frame(&mut app);
    }
    assert!((others(&app) - 0.3).abs() < 1e-9, "then rests faded");
    space::go(state_mut(app.world_mut()), space::Level::All);
    frame(&mut app);
    frame(&mut app);
    let back = others(&app);
    assert!(back > 0.3 && back < 1., "and comes back the same way: {back}");
    for _ in 0..40 {
        frame(&mut app);
    }
    assert_eq!(others(&app), 1.);
}

#[test]
fn what_you_point_at_lifts_and_settles_back_once_you_leave() {
    let (mut app, _dir) = open_space();
    let clock = rndr_core::ManualClock::handle();
    app.set_clock(clock.clone());
    land(&mut app);
    let frame = |app: &mut App| {
        clock.advance(std::time::Duration::from_millis(16));
        app.update();
    };
    let people = space::Target::Zone(space::Region::People);
    let lift = |app: &App| space::lift_of(app.world(), &space::Target::Zone(space::Region::People));
    assert_eq!(lift(&app), 1.);
    let at = on_screen(&app, &people);
    pointer(&mut app, at, false, false, false);
    for _ in 0..3 {
        frame(&mut app);
    }
    let rising = lift(&app);
    assert!(rising > 1. && rising < 1.08, "it eases up: {rising}");
    for _ in 0..20 {
        frame(&mut app);
    }
    assert!((lift(&app) - 1.08).abs() < 1e-6, "then rests lifted");
    // Leaving, it settles back rather than dropping.
    pointer(&mut app, [2., 2.], false, false, false);
    for _ in 0..3 {
        frame(&mut app);
    }
    let settling = lift(&app);
    assert!(settling > 1. && settling < 1.08, "it eases back: {settling}");
    for _ in 0..20 {
        frame(&mut app);
    }
    assert_eq!(lift(&app), 1.);
}

fn blank() -> (App, tempfile::TempDir) {
    open_space_from(
        json!({"graph_depth_used": 1, "user": {"user_id": "user:default"}}),
        vec![],
        json!([]),
        vec![],
    )
}

#[test]
fn a_new_profile_suggests_what_to_tell_and_choosing_one_starts_the_bar() {
    let (mut app, _dir) = blank();
    land(&mut app);
    let s = state(app.world());
    assert!(s.space.fresh, "nothing known yet");
    let shown = |app: &App, words: &str| {
        app.world()
            .query::<Label>()
            .iter()
            .any(|(_, l)| l.text == words)
    };
    assert!(shown(
        &app,
        "Nothing here yet. Choose a suggestion, or tell Medousa something below."
    ));
    // The areas wait: where People would be, nothing answers.
    let people = on_screen(&app, &space::Target::Zone(space::Region::People));
    click(&mut app, people);
    assert_eq!(state(app.world()).space.level, space::Level::All);

    // Ask first, then choose a suggestion: the bar turns to Tell and starts
    // the sentence.
    run(app.world_mut(), Action::Asking(true));
    app.update();
    let manager = on_screen(&app, &space::Target::Example(1));
    click(&mut app, manager);
    app.update();
    let s = state(app.world());
    assert!(!s.asking);
    assert_eq!(s.teach_text, "My manager is ");
    let field = s.teach.expect("the tell field");
    assert_eq!(app.world().get::<Label>(field).unwrap().text, "My manager is ");

    // Once Medousa knows something, the areas come back.
    let (mut app, _dir) = open_space();
    land(&mut app);
    assert!(!state(app.world()).space.fresh);
}

#[test]
fn an_area_glows_only_while_you_point_at_it() {
    let (mut app, _dir) = open_space();
    land(&mut app);
    let resting = space::sky_now(app.world()).blobs.len();
    let people = on_screen(&app, &space::Target::Zone(space::Region::People));
    pointer(&mut app, people, false, false, false);
    let pointed = space::sky_now(app.world()).blobs.len();
    assert!(
        pointed > resting,
        "the area and its groups glow: {resting} clouds at rest, {pointed} pointed at"
    );
    pointer(&mut app, [2., 2.], false, false, false);
    assert_eq!(space::sky_now(app.world()).blobs.len(), resting);
}

#[test]
fn the_sky_carries_clouds_for_what_shows_and_packs_them_in_order() {
    let (app, _dir) = open_space();
    let sky = space::sky_now(app.world());
    assert!(sky.orb.is_none(), "no orb until a memory is read");
    let ui = app.world().resource::<rndr_ui::UiTheme>().unwrap();
    assert_eq!(sky.light, ui.appearance == rndr_ui::Appearance::Light);
    let me = sky.blobs.first().expect("clouds");
    assert!(
        sky.blobs.windows(2).all(|w| w[0].r >= w[1].r),
        "largest first, so the cap keeps them"
    );
    assert!(me.r > 0. && me.weight > 0.);

    let many = atmosphere::Sky {
        blobs: vec![
            atmosphere::Blob {
                at: [1., 2.],
                r: 3.,
                weight: 0.5,
                color: [0.1, 0.2, 0.3],
            };
            atmosphere::MAX + 10
        ],
        time: 4.,
        ..Default::default()
    };
    let inputs = std::sync::Arc::new(atmosphere::inputs());
    let blank = || inputs.values(rndr_render::wgpu::TextureFormat::Rgba8Unorm);
    let mut v = blank();
    atmosphere::fill(&many, &mut v);
    assert_eq!(v.get("time"), [4.]);
    assert_eq!(v.get("count"), [atmosphere::MAX as f32], "at most MAX clouds");
    assert_eq!(v.get("base"), [0., 0., 0., 0.], "no base: the sky stays clear");
    assert_eq!(v.get("blobs")[..8], [1., 2., 3., 0.5, 0.1, 0.2, 0.3, 0.]);
    let based = atmosphere::Sky {
        base: Some([0.1, 0.1, 0.15]),
        radius: 14.,
        fit: true,
        ..Default::default()
    };
    let mut v = blank();
    atmosphere::fill(&based, &mut v);
    assert_eq!(v.get("fit"), [1.]);
    assert_eq!(v.get("radius"), [14.], "fits, with its corners");
    assert_eq!(v.get("base"), [0.1, 0.1, 0.15, 1.], "an opaque base");
    assert_eq!(v.get("nebula"), [0.; 4], "no memories, no nebula");
    let misty = atmosphere::Sky {
        nebula: Some([0.2, 0.5, 0.4, 0.5]),
        ..Default::default()
    };
    let mut v = blank();
    atmosphere::fill(&misty, &mut v);
    assert_eq!(
        v.get("nebula"),
        [0.2, 0.5, 0.4, 0.5],
        "its colour and strength"
    );
}

#[test]
fn clicking_an_orb_goes_there_and_dragging_the_space_moves_it() {
    let (mut app, _dir) = open_space();
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::Lately),
    );
    land(&mut app);

    // A drag pans and chooses nothing.
    let b1 = space::Target::Chip(space::Thing::Memory("b1".into()));
    let from = on_screen(&app, &b1);
    let before = space::camera(state(app.world()));
    pointer(&mut app, from, true, true, false);
    pointer(&mut app, [from[0] + 40., from[1] + 30.], false, true, false);
    pointer(&mut app, [from[0] + 40., from[1] + 30.], false, false, true);
    let after = space::camera(state(app.world()));
    assert!((after.pan_x - before.pan_x - 40.).abs() < 1.);
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Region(space::Region::Lately)
    );

    // A click takes the camera to the memory.
    let at = on_screen(&app, &b1);
    click(&mut app, at);
    assert_eq!(
        state(app.world()).space.level,
        space::Level::Item(space::Thing::Memory("b1".into()))
    );
}

#[test]
fn a_memory_grows_into_its_crystal_and_back() {
    let (mut app, _dir) = open_space();
    let clock = rndr_core::ManualClock::handle();
    app.set_clock(clock.clone());
    let step = |app: &mut App, secs: f64| {
        clock.advance(std::time::Duration::from_secs_f64(secs));
        app.update();
    };
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::Lately),
    );
    land(&mut app);
    let a2 = space::Thing::Memory("a2".into());
    let grown = |app: &App| space::opening_of(app.world(), &a2);
    assert_eq!(grown(&app), 0.);

    // Opening it, its small crystal grows into the large one over a
    // moment rather than at once.
    space::go(state_mut(app.world_mut()), space::Level::Item(a2.clone()));
    step(&mut app, 0.);
    step(&mut app, 0.25);
    let part = grown(&app);
    assert!(part > 0.05 && part < 0.95, "partway open: {part}");
    step(&mut app, 0.5);
    assert_eq!(grown(&app), 1.);

    // Closing, it shrinks back the same way.
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::Lately),
    );
    step(&mut app, 0.);
    step(&mut app, 0.25);
    let part = grown(&app);
    assert!(part > 0.05 && part < 0.95, "partway closed: {part}");
    step(&mut app, 0.5);
    assert_eq!(grown(&app), 0.);

    // Under reduced motion it opens at once.
    app.world_mut()
        .insert_resource(rndr_core::motion::MotionSettings {
            reduced_motion: true,
            ..Default::default()
        });
    space::go(state_mut(app.world_mut()), space::Level::Item(a2.clone()));
    step(&mut app, 0.);
    assert_eq!(grown(&app), 1.);
}

#[test]
fn panning_leaves_far_things_trailing_until_it_stops() {
    let (mut app, _dir) = open_space();
    let clock = rndr_core::ManualClock::handle();
    app.set_clock(clock.clone());
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::Lately),
    );
    land(&mut app);
    let memory = |id: &str| space::Thing::Memory(id.into());
    let mut by_depth: Vec<space::Thing> = ["a1", "a2", "a3", "b1"].map(memory).into();
    by_depth.sort_by(|a, b| {
        let depth = |t| space::depth_of(state(app.world()), t).unwrap();
        depth(a).total_cmp(&depth(b))
    });
    let (near, far) = (&by_depth[0], &by_depth[3]);
    let trailing = |app: &App, t| space::trailing(state(app.world()), t);
    assert_eq!(trailing(&app, far), [0., 0.], "at rest, all in place");

    // Dragging to the right: what's farther back moves less than what's
    // nearer, as if it were deeper.
    let from = on_screen(&app, &space::Target::Chip(memory("b1")));
    pointer(&mut app, from, true, true, false);
    for k in 1..=6 {
        let at = [from[0] + 15. * k as f32, from[1]];
        pointer(&mut app, at, false, true, false);
    }
    let (n, f) = (trailing(&app, near), trailing(&app, far));
    assert!(f[0] + 0.5 < n[0], "far {f:?} trails near {n:?}");
    pointer(&mut app, [from[0] + 90., from[1]], false, false, true);

    // Once the camera stops, everything settles back in place.
    for _ in 0..180 {
        clock.advance(std::time::Duration::from_secs_f64(1. / 60.));
        app.update();
    }
    assert!(trailing(&app, far)[0].abs() < 0.05);

    // A camera that jumps leaves nothing behind.
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::Projects),
    );
    land(&mut app);
    space::go(
        state_mut(app.world_mut()),
        space::Level::Region(space::Region::Lately),
    );
    land(&mut app);
    assert_eq!(trailing(&app, far), [0., 0.]);

    // Nor does a drag under reduced motion.
    app.world_mut()
        .insert_resource(rndr_core::motion::MotionSettings {
            reduced_motion: true,
            ..Default::default()
        });
    let from = on_screen(&app, &space::Target::Chip(memory("b1")));
    pointer(&mut app, from, true, true, false);
    pointer(&mut app, [from[0] + 60., from[1]], false, true, false);
    assert_eq!(trailing(&app, far), [0., 0.]);
    assert_eq!(trailing(&app, near), [0., 0.]);
}

/// The nearest of `e`'s ancestors that floats as glass.
fn glass_over(w: &World, e: Entity) -> Option<Entity> {
    let mut at = w.get::<Parent>(e)?.entity;
    loop {
        if w.has::<BackdropBlur>(at) {
            return Some(at);
        }
        at = w.get::<Parent>(at)?.entity;
    }
}

#[test]
fn the_breadcrumb_and_the_bar_float_as_glass() {
    let (mut app, _dir) = open_space();
    // The bar tells Medousa something until it's switched to ask.
    let s = state(app.world());
    assert!(s.teach.is_some() && s.ask.is_none(), "it tells first");
    assert!(glass_over(app.world(), s.teach.unwrap()).is_some());
    run(app.world_mut(), Action::Asking(true));
    app.update();
    let w = app.world();
    let ask = state(w).ask.expect("the ask field");
    assert!(state(w).teach.is_none(), "one field at a time");
    // It floats along the foot, in a dock whose margins let the space
    // take the pointer.
    let bar = glass_over(w, ask).expect("glass");
    let dock = w.get::<Parent>(bar).unwrap().entity;
    assert!(w.has::<Absolute>(dock) && w.has::<PointerPassThrough>(dock));
    assert!(
        state(w)
            .actions
            .values()
            .all(|a| !matches!(a, Action::Visit(_))),
        "at everything, the breadcrumb has nowhere further out to go"
    );

    // Each glass edge is lit from the upper left, faintly by night; once
    // the appearance changes it's built again in the new one's light.
    fn lit(w: &World, e: Entity) -> f32 {
        match w.get::<rndr_core::BorderGradient>(e).map(|b| &b.gradient) {
            Some(rndr_core::Gradient::Linear { stops, .. }) => stops[0].color.a,
            _ => panic!("a lit edge"),
        }
    }
    assert!(w.has::<rndr_core::BorderGradient>(bar));
    let edge = |app: &mut App, dark: bool| {
        rndr_core::publish_system_appearance(
            app.world_mut(),
            rndr_core::SystemAppearance {
                dark: Some(dark),
                ..Default::default()
            },
        );
        for _ in 0..3 {
            app.update();
        }
        let w = app.world();
        lit(w, glass_over(w, state(w).ask.unwrap()).unwrap())
    };
    let night = edge(&mut app, true);
    assert!(night > 0. && night < 0.5, "faint by night: {night}");
    assert_eq!(edge(&mut app, false), 1., "by day, a full white edge");
}

#[test]
#[ignore = "GPU capture of the profile"]
fn profile_space_visual_acceptance() {
    let (mut app, _dir) = open_space();
    let capture = |app: &mut App, name: &str, level: Option<space::Level>| {
        if let Some(level) = level {
            space::go(state_mut(app.world_mut()), level);
        }
        app.update();
        answer_stored(app);
        land(app);
        // Each capture is a new GPU device; the effects register afresh
        // for it.
        space::install(app.world_mut());
        crate::ui::visual_tests::render_sized(app, name, 1280, 860);
    };
    capture(&mut app, "profile-space-all", None);
    // The same view in a light appearance: no stars, and the edges fall
    // off only a little.
    space::install(app.world_mut());
    crate::ui::visual_tests::render_sized_as(&mut app, "profile-space-light", 1280, 860, false);
    // Pointed at, an area glows as a whole.
    let people = on_screen(&app, &space::Target::Zone(space::Region::People));
    pointer(&mut app, people, false, false, false);
    capture(&mut app, "profile-space-hover", None);
    pointer(&mut app, [2., 2.], false, false, false);
    capture(
        &mut app,
        "profile-space-people",
        Some(space::Level::Region(space::Region::People)),
    );
    capture(
        &mut app,
        "profile-space-sam",
        Some(space::Level::Item(space::Thing::Entry("contact:c1".into()))),
    );
    capture(
        &mut app,
        "profile-space-projects",
        Some(space::Level::Region(space::Region::Projects)),
    );
    capture(
        &mut app,
        "profile-space-work",
        Some(space::Level::Item(space::Thing::Work("w1".into()))),
    );
    capture(
        &mut app,
        "profile-space-lately",
        Some(space::Level::Region(space::Region::Lately)),
    );
    capture(
        &mut app,
        "profile-space-memory",
        Some(space::Level::Item(space::Thing::Memory("a2".into()))),
    );
    // Its stored form, the card scrolled down to it.
    run(app.world_mut(), Action::Stored(Some("a2".into())));
    // Drawn once at the capture's size, so the card is measured for it.
    space::install(app.world_mut());
    crate::ui::visual_tests::render_sized(&mut app, "profile-space-memory-stored", 1280, 860);
    land(&mut app);
    let body = state(app.world()).card.unwrap();
    let shown = app.world().get::<Rect>(body).unwrap().h;
    let scroll = app
        .world_mut()
        .get_mut::<Scroll>(body)
        .expect("the card scrolls");
    scroll.offset[1] = shown - scroll.content[1];
    // Drawn as it stands: the capture helper's fresh text engine would
    // redraw the card, back at its top.
    space::install(app.world_mut());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
        exporter
            .render_frame(Some(world), frame, 1280, 860, 1.)
            .unwrap()
    });
    image::save_buffer(
        "verification/profile-space-memory-stored.png",
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
    run(app.world_mut(), Action::Stored(None));
    run(app.world_mut(), Action::Felt(Some(1)));
    capture(
        &mut app,
        "profile-space-felt",
        Some(space::Level::Region(space::Region::Lately)),
    );
    run(app.world_mut(), Action::Felt(None));
    // A narrow window, dark and light: what's named gives way, and an
    // open card leaves the space beside it.
    for dark in [true, false] {
        let shade = if dark { "dark" } else { "light" };
        for (name, level) in [
            ("all", space::Level::All),
            ("people", space::Level::Region(space::Region::People)),
            ("sam", space::Level::Item(space::Thing::Entry("contact:c1".into()))),
            ("memory", space::Level::Item(space::Thing::Memory("a2".into()))),
        ] {
            space::go(state_mut(app.world_mut()), level);
            land(&mut app);
            space::install(app.world_mut());
            crate::ui::visual_tests::render_sized_as(
                &mut app,
                &format!("profile-space-narrow-{shade}-{name}"),
                760,
                700,
                dark,
            );
        }
    }

    // A profile with nothing in it yet: you, and three suggestions.
    let (mut app, _dir) = blank();
    capture(&mut app, "profile-space-new", None);
    let manager = on_screen(&app, &space::Target::Example(1));
    pointer(&mut app, manager, false, false, false);
    capture(&mut app, "profile-space-new-hover", None);
    pointer(&mut app, [2., 2.], false, false, false);
    space::install(app.world_mut());
    crate::ui::visual_tests::render_sized_as(&mut app, "profile-space-new-light", 1280, 860, false);
    space::install(app.world_mut());
    crate::ui::visual_tests::render_sized_as(&mut app, "profile-space-new-narrow", 760, 700, true);

    // A full area takes more of the circle and shows twelve from above;
    // an empty one sleeps.
    let (mut app, _dir) = open_space_with(many_tasks(30), vec![]);
    capture(&mut app, "profile-space-full", None);
    capture(
        &mut app,
        "profile-space-full-projects",
        Some(space::Level::Region(space::Region::Projects)),
    );
    space::go(state_mut(app.world_mut()), space::Level::All);
    land(&mut app);
    space::install(app.world_mut());
    crate::ui::visual_tests::render_sized_as(&mut app, "profile-space-full-narrow-light", 760, 700, false);
}

fn many_tasks(n: usize) -> Value {
    Value::Array(
        (0..n)
            .map(|i| {
                json!({"id": format!("w{i}"), "title": format!("Task {i}"), "brief": "",
                       "human_phase": "running",
                       "target": {"kind": "git", "repo_path": format!("/code/repo{}", i % 3)},
                       "updated_at": "2026-12-01T10:00:00Z"})
            })
            .collect(),
    )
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
    show(&mut app, Mode::List);
    run(
        app.world_mut(),
        Action::Select(Selected::Memory("new".into())),
    );
    crate::ui::visual_tests::render_sized(&mut app, "profile", 1280, 860);
}

#[test]
fn notes_and_sessions_sit_lately_in_the_order_they_happened() {
    let (mut app, _dir) = open_space();
    let s = state(app.world());
    let lately = space::clusters_of(s, space::Region::Lately);
    assert_eq!(titles(lately.clone()), ["Memory a3", "Memory b1"]);
    assert!(
        lately[0].1.contains(&"Profile plan".to_string()),
        "the chat: tag ties the note to its session"
    );
    assert_eq!(
        space::clusters_of(s, space::Region::Notes),
        [("Notes".to_string(), vec!["Ideas".to_string()])],
        "a note of its own sits with your notes"
    );
    assert_eq!(
        space::sentence_of(s, space::Region::Notes).unwrap(),
        "1 note of your own. The newest is “Ideas”."
    );

    // Asking for the note opens its card.
    space::ask(state_mut(app.world_mut()), "profile plan");
    assert_eq!(
        state(app.world()).selected,
        Some(Selected::Note("plans/profile.md".into()))
    );
    // The list shows notes too.
    show(&mut app, Mode::List);
    assert!(
        state(app.world())
            .actions
            .values()
            .any(|a| matches!(a, Action::Select(Selected::Note(p)) if p == "ideas.md"))
    );
}

#[test]
fn filtering_by_feeling_leaves_only_memories_that_felt_that_way() {
    let (mut app, _dir) = open_space();
    assert_eq!(space::showing(state(app.world())).len(), 4);
    // Every fixture memory felt most like stability.
    run(app.world_mut(), Action::Felt(Some(1)));
    app.update();
    assert!(
        space::showing(state(app.world())).is_empty(),
        "no memory felt mostly like friction"
    );
    run(app.world_mut(), Action::Felt(Some(0)));
    app.update();
    assert_eq!(space::showing(state(app.world())).len(), 4);
}

#[test]
fn profile_files_read_as_bundles_and_names_become_file_names() {
    let plain = serde_json::to_vec(&bundle_json()).unwrap();
    assert_eq!(bundle(&plain).unwrap().display_name, "Work");
    let wrapped = serde_json::to_vec(&json!({"bundle": bundle_json()})).unwrap();
    assert_eq!(bundle(&wrapped).unwrap().profile_id, "user:work");
    assert!(bundle(b"not json").is_err());
    assert!(bundle(br#"{"hello": 1}"#).is_err());
    assert_eq!(file_label("Dee's Work!", "user:x"), "dee-s-work");
    assert_eq!(file_label("  ", "user:abc123456"), "userabc1");
}

#[test]
fn exporting_saves_the_active_profile_and_importing_asks_first() {
    let (mut app, _dir) = open_space();
    run(app.world_mut(), Action::Export);
    let commands = take_commands(app.world_mut());
    assert!(matches!(
        &commands[..],
        [Command { kind: Kind::Export(id, label), .. }] if id == "user:default" && label == "personal"
    ));
    let command = commands.into_iter().next().unwrap();
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Exported(true)),
        },
    );
    assert_eq!(
        state(app.world()).notice.as_deref(),
        Some("Exported your profile.")
    );

    run(app.world_mut(), Action::Import);
    let command = take_commands(app.world_mut()).into_iter().next().unwrap();
    assert!(matches!(command.kind, Kind::Pick), "choose a file first");
    let preview = ImportUserProfileResponse {
        dry_run: true,
        profile_id: "user:work".into(),
        created_profile: true,
        identity_user_imported: true,
        contacts_imported: 2,
        relationships_imported: 1,
        locus_nodes_imported: 40,
        locus_sessions_touched: 3,
        message: String::new(),
    };
    let bundle: ProfileExportBundle = serde_json::from_value(bundle_json()).unwrap();
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Picked(Some((Box::new(bundle), preview.clone())))),
        },
    );
    app.update();
    assert!(state(app.world()).pending.is_some(), "nothing imports yet");
    assert!(take_commands(app.world_mut()).is_empty());
    let shown = app.world().query::<Label>().iter().any(|(_, l)| {
        l.text
            .contains("adds 2 people, 1 connection and 40 memories as a new profile")
    });
    assert!(shown, "the dry run says what importing adds");

    run(app.world_mut(), Action::ConfirmImport);
    let command = take_commands(app.world_mut()).into_iter().next().unwrap();
    assert!(matches!(command.kind, Kind::Import(_)));
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Imported(ImportUserProfileResponse {
                dry_run: false,
                message: "Imported Work.".into(),
                ..preview
            })),
        },
    );
    let s = state(app.world());
    assert_eq!(s.notice.as_deref(), Some("Imported Work."));
    assert!(s.pending.is_none());
    assert!(s.profiles_read.is_some(), "everything is read again");
}

/// Somewhere in the space with nothing under it, clear of the glass.
fn empty_spot(app: &App) -> [f32; 2] {
    let s = state(app.world());
    let rect = rndr_paint::pan_zoom::slot_rect(app.world(), space::SLOT).unwrap();
    (3..8)
        .flat_map(|i| (3..8).map(move |j| [rect.w * i as f32 / 10., rect.h * j as f32 / 10.]))
        .find(|at| space::hit_of(s, *at).is_none())
        .map(|[x, y]| [rect.x + x, rect.y + y])
        .expect("an empty spot")
}

fn escape_anywhere(app: &mut App) {
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.keys = vec![KeyEvent::named(NamedKey::Escape, Modifiers::default())];
    app.update();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .keys
        .clear();
    land(app);
}

#[test]
fn there_is_always_a_way_back_out() {
    use space::{Level, Region, Thing};
    let (mut app, _dir) = open_space();
    land(&mut app);
    let memory = Level::Item(Thing::Memory("a2".into()));
    let lately = Level::Region(Region::Lately);
    let level = |app: &App| state(app.world()).space.level.clone();

    // The card's × goes out a level, as Escape does.
    space::go(state_mut(app.world_mut()), memory.clone());
    take_commands(app.world_mut());
    land(&mut app);
    let close = state(app.world())
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Close))
        .map(|(id, _)| *id)
        .expect("the card has its ×");
    press(&mut app, close);
    land(&mut app);
    assert_eq!(level(&app), lately);
    assert_eq!(state(app.world()).selected, None, "and the card closes");

    // The breadcrumb leads back out from the same place every time.
    let back = |app: &App| {
        state(app.world())
            .actions
            .iter()
            .find(|(_, a)| matches!(a, Action::Visit(Level::All)))
            .is_some()
    };
    assert!(back(&app));
    assert!(
        app.world()
            .query::<Semantics>()
            .iter()
            .any(|(_, s)| s.name.as_deref() == Some("Back to Everything")),
        "it says where it leads"
    );

    // Escape goes out a level whatever has the keys, except the bar.
    escape_anywhere(&mut app);
    assert_eq!(level(&app), Level::All);
    assert!(
        !app.world()
            .query::<Semantics>()
            .iter()
            .any(|(_, s)| s.name.as_deref() == Some("Back to Everything")),
        "there's nowhere out from everything"
    );
    space::go(state_mut(app.world_mut()), lately.clone());
    land(&mut app);
    let teach = state(app.world()).teach.expect("the bar");
    app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(teach);
    escape_anywhere(&mut app);
    assert_eq!(
        level(&app),
        lately,
        "typing in the bar keeps you where you are"
    );
    app.world_mut().resource_mut::<Focus>().unwrap().entity = None;

    // A click on nothing goes out a level; a drag only moves.
    let at = empty_spot(&app);
    pointer(&mut app, at, true, true, false);
    pointer(&mut app, [at[0] + 40., at[1]], false, true, false);
    pointer(&mut app, [at[0] + 40., at[1]], false, false, true);
    pointer(&mut app, [at[0] + 40., at[1]], false, false, false);
    assert_eq!(level(&app), lately, "a drag stays");
    land(&mut app);
    let at = empty_spot(&app);
    click(&mut app, at);
    assert_eq!(level(&app), Level::All);

    // Zooming well out past an area pulls back out of it; a little doesn't.
    space::go(state_mut(app.world_mut()), lately.clone());
    land(&mut app);
    let middle = {
        let rect = rndr_paint::pan_zoom::slot_rect(app.world(), space::SLOT).unwrap();
        [rect.x + rect.w * 0.4, rect.y + rect.h * 0.5]
    };
    let zoom = |app: &mut App, by: f32| {
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.pointer.position = middle;
        input.super_key = true;
        input.ctrl = true;
        input.scroll = [0., by];
        app.update();
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.scroll = [0., 0.];
        input.super_key = false;
        input.ctrl = false;
        app.update();
    };
    zoom(&mut app, -20.);
    assert_eq!(level(&app), lately, "a little zoom stays in");
    zoom(&mut app, -60.);
    assert_eq!(level(&app), Level::All);

    // The mouse's back button and ⌘[ go back to where you just were,
    // such as across from a card's "Also shows up in".
    space::go(state_mut(app.world_mut()), memory.clone());
    take_commands(app.world_mut());
    land(&mut app);
    space::go(state_mut(app.world_mut()), Level::Region(Region::Notes));
    land(&mut app);
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.pointer.pressed = true;
    input.pointer.button = PointerButton::Other(8);
    app.update();
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.pointer.pressed = false;
    input.pointer.button = PointerButton::Left;
    land(&mut app);
    assert_eq!(level(&app), memory);
    let platform = app
        .world()
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let modifiers = Modifiers {
        super_key: platform == Platform::Mac,
        ctrl: platform != Platform::Mac,
        ..Default::default()
    };
    app.world_mut().resource_mut::<Input>().unwrap().keys =
        vec![KeyEvent::character('[', modifiers)];
    app.update();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .keys
        .clear();
    land(&mut app);
    assert_eq!(level(&app), Level::All, "and back again before that");
}

#[test]
fn a_memory_card_shows_what_the_memory_holds() {
    use space::{Level, Thing};
    let (mut app, _dir) = open_space();
    land(&mut app);
    space::go(
        state_mut(app.world_mut()),
        Level::Item(Thing::Memory("a2".into())),
    );
    app.update();
    let stored: Vec<Command> = take_commands(app.world_mut())
        .into_iter()
        .filter(|c| matches!(&c.kind, Kind::Stored(k) if k == "a2"))
        .collect();
    let [command] = <[Command; 1]>::try_from(stored)
        .ok()
        .expect("one read of how it's stored");
    let labels = |app: &App| -> Vec<String> {
        app.world()
            .query::<Label>()
            .iter()
            .map(|(_, l)| l.text.clone())
            .collect()
    };
    assert!(labels(&app).iter().any(|l| l == "Reading what it holds…"));
    let raw = r#"⊕⟨ ⏣0{ trigger: manual, semantic_links: [{ rel: "depends_on", target: "node:a1", confidence: 0.9 }, { rel: "applies_to", target: "src/parser.rs", confidence: 0.9 }] } ⟩
⦿⟨ ⏣0{ tier: raw, session_id: "a" } ⟩
◈⟨ ⏣0{ memory_kind(.99): "decision", summary(.98): "Memory a2", repo_id(.99): "repo-1", dedupe_key(.99): "dk", author_agent(.99): "coder", paths(.98): ["src/parser.rs"], symbols(.4): ["Parser::value"] } ⟩
⍉⟨ ⏣0{ rho: 0.9, kappa: 0.9, psi: 2.9 } ⟩"#;
    let detail = LocusNodeDetailResponse {
        node: state(app.world())
            .nodes
            .iter()
            .flatten()
            .find(|n| n.sync_key == "a2")
            .cloned()
            .unwrap(),
        raw: raw.into(),
    };
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Stored(detail)),
        },
    );
    land(&mut app);
    let shown = labels(&app);
    for want in [
        "What it holds",
        "Kind",
        "decision",
        "Files",
        "src/parser.rs",
        "In the code · not sure",
        "Connected to",
        "Applies to: src/parser.rs",
        "How it felt",
        "Show how it's stored",
    ] {
        assert!(shown.iter().any(|l| l == want), "the card shows {want:?}");
    }
    for hidden in [
        "Repo id",
        "repo-1",
        "Dedupe key",
        "Author agent",
        "Summary",
        "Reading what it holds…",
    ] {
        assert!(
            !shown.iter().any(|l| l == hidden),
            "the card leaves out {hidden:?}"
        );
    }
    // The stored form shows on asking, as it is.
    let s = state(app.world());
    let show = s
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Stored(Some(_))))
        .map(|(id, _)| *id)
        .unwrap();
    press(&mut app, show);
    land(&mut app);
    assert!(labels(&app).iter().any(|l| l == raw.trim()));
    assert!(labels(&app).iter().any(|l| l == "Hide how it's stored"));
    // A link to a memory Medousa has read leads to it.
    let to_a1 = state(app.world())
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Visit(Level::Item(Thing::Memory(k))) if k == "a1"))
        .map(|(id, _)| *id)
        .expect("the linked memory is a way across");
    press(&mut app, to_a1);
    land(&mut app);
    assert_eq!(
        state(app.world()).space.level,
        Level::Item(Thing::Memory("a1".into()))
    );

    // An engine that can't say how a memory's stored leaves the card as it was.
    app.update();
    let commands = take_commands(app.world_mut());
    let command = commands
        .into_iter()
        .find(|c| matches!(&c.kind, Kind::Stored(k) if k == "a1"))
        .expect("the next memory is read too");
    apply(
        app.world_mut(),
        Update {
            command,
            result: Err("404 Not Found".into()),
        },
    );
    land(&mut app);
    let shown = labels(&app);
    assert!(shown.iter().any(|l| l == "How it felt"));
    assert!(
        !shown
            .iter()
            .any(|l| l == "What it holds" || l == "Reading what it holds…")
    );
    app.update();
    assert!(
        !take_commands(app.world_mut())
            .iter()
            .any(|c| matches!(&c.kind, Kind::Stored(_))),
        "and doesn't ask again"
    );
}

/// A memory Coder saved, as the engine stores it.
const STORED: &str = r#"⊕⟨ ⏣0{ trigger: manual, response_format: temporal_node, origin_session: "a", compression_depth: 1, parent_node: null, semantic_links: [{ rel: "depends_on", target: "node:a1", confidence: 0.900 }, { rel: "applies_to", target: "the profile space", confidence: 0.800 }], prime: { attractor_config: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84 }, context_summary: "decision: Memory a2", relevant_tier: raw, retrieval_budget: 12, semantic_tags: ["kind:decision"] } } ⟩
⦿⟨ ⏣0{ timestamp: "2026-12-01T10:00:00.000Z", tier: raw, session_id: "a", schema_version: "sttp-1.0", user_avec: { stability: 0.90, friction: 0.20, logic: 0.96, autonomy: 0.84, psi: 2.90 }, model_avec: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84, psi: 2.93 } } ⟩
◈⟨ ⏣0{
    memory_kind(.99): "decision",
    summary(.98): "Memory a2",
    observed_head(.99): "4b0ad6d1d",
    dedupe_key(.99): "4f1c",
    repo_id(.99): "repo-1",
    work_id(.99): "w1",
    branch(.99): "medousa/native-polish",
    environment_id(.99): "9a:g1",
    environment_generation(.99): 1,
    author_agent(.99): "coder",
    author_session(.99): "a",
    author_turn(.99): "t-3",
    author_attempt(.99): "1",
    details(.95): "Light the profile's glass from the same side as the space, so every lit edge agrees.",
    paths(.98): ["apps/medousa-native/src/profile_space.rs", "apps/medousa-native/src/profile_view.rs"],
    symbols(.5): ["glass_sheet"]
} ⟩
⍉⟨ ⏣0{ rho: 0.98, kappa: 0.99, psi: 2.93, compression_avec: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84, psi: 2.93 } } ⟩"#;

/// Answer any memory asked for as it's stored with [`STORED`].
fn answer_stored(app: &mut App) {
    for command in take_commands(app.world_mut()) {
        let Kind::Stored(key) = &command.kind else {
            continue;
        };
        let Some(node) = state(app.world())
            .nodes
            .iter()
            .flatten()
            .find(|n| &n.sync_key == key)
            .cloned()
        else {
            continue;
        };
        let raw = STORED.into();
        apply(
            app.world_mut(),
            Update {
                command,
                result: Ok(Response::Stored(LocusNodeDetailResponse { node, raw })),
            },
        );
    }
}
