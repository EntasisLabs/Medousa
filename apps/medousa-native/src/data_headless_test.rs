//! Headless Data UI smoke against an isolated local workshop.
use super::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

fn frame(app: &mut App) {
    rndr_paint::frame(app);
    // The headless host, like the window host, owns one-frame pointer edges.
    let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
    p.pressed = false;
    p.released = false;
    p.press_at = None;
}

fn click(app: &mut App, entity: Entity) {
    let rect = *app.world().get::<Rect>(entity).expect("laid-out control");
    assert!(rect.w > 0. && rect.h > 0., "empty control: {rect:?}");
    let at = [rect.x + rect.w / 2., rect.y + rect.h / 2.];
    let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
    p.position = at;
    p.press_at = Some(at);
    p.button = PointerButton::Left;
    p.down = true;
    p.pressed = true;
    frame(app);
    let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
    p.down = false;
    p.released = true;
    frame(app);
}

fn click_button(app: &mut App, title: &str) {
    // Control updates can change visibility after the preceding frame's layout.
    frame(app);
    let world = app.world();
    let root = crate::surfaces::root(world, crate::surfaces::SurfaceId::Data).unwrap();
    let entity = world
        .query::<Semantics>()
        .into_iter()
        .find(|(e, s)| {
            s.name.as_deref() == Some(title) && crate::surfaces::descendant(world, *e, root)
        })
        .unwrap_or_else(|| panic!("missing Data button {title}"))
        .0;
    let r = world
        .get::<Rect>(entity)
        .unwrap_or_else(|| panic!("{title} has no layout"));
    let hit = hit_test(world, r.x + r.w / 2., r.y + r.h / 2.);
    assert!(
        hit.is_some_and(|e| crate::surfaces::descendant(world, e, entity)),
        "{title} at {r:?} is occluded; hit {hit:?}"
    );
    click(app, entity);
    eprintln!("RNDR pointer clicked {title}");
}

fn enter_sql(app: &mut App, field: Entity, sql: &str) {
    click(app, field);
    assert_eq!(app.world().resource::<Focus>().unwrap().entity, Some(field));
    let mac = Platform::host().primary_is_super();
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.keys = vec![KeyEvent::character(
        'a',
        Modifiers {
            ctrl: !mac,
            super_key: mac,
            ..Modifiers::default()
        },
    )];
    frame(app);
    app.world_mut().resource_mut::<Input>().unwrap().ime_commit = sql.into();
    frame(app);
    assert_eq!(
        sql_text(app.world()),
        sql,
        "SQL editor did not accept input"
    );
}

fn state(world: &World) -> &State {
    world.resource::<State>().unwrap()
}

fn wait_idle(app: &mut App) -> String {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        frame(app);
        let world = app.world();
        let status = edit_value(world, state(world).status);
        if can_rebind(world) {
            return status;
        }
        assert!(Instant::now() < deadline, "Data did not settle: {status}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn client() -> Arc<MedousaClient> {
    let addr: std::net::SocketAddr = std::env::var("MEDOUSA_DATA_SMOKE_ADDR")
        .unwrap()
        .parse()
        .unwrap();
    assert!(addr.ip().is_loopback());
    let secret: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var_os("MEDOUSA_DATA_SMOKE_TOKEN_FILE").unwrap()).unwrap(),
    )
    .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    let mut authorization = reqwest::header::HeaderValue::from_str(&format!(
        "Bearer {}",
        secret["token"].as_str().unwrap()
    ))
    .unwrap();
    authorization.set_sensitive(true);
    headers.insert(reqwest::header::AUTHORIZATION, authorization);
    let transport = medousa_sdk::HttpTransport::with_client(
        reqwest::Client::builder()
            .default_headers(headers)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap(),
    );
    Arc::new(MedousaClient::with_transport(
        Arc::new(transport),
        format!("http://{addr}"),
    ))
}

fn open_data(client: Arc<MedousaClient>) -> (App, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = crate::ui::app();
    let world = app.world_mut();
    let owner = "disposable-data-daemon";
    let _channels = crate::workshops::install_fixture(
        world,
        dir.path().join("sources.json"),
        &[(owner, "Data smoke")],
    );
    let auxiliary = crate::auxiliary::Auxiliary::start(client, world);
    let workshops = world.resource_mut::<crate::workshops::Workshops>().unwrap();
    let surface = crate::surfaces::SurfaceId::Data;
    workshops.auxiliaries.insert(owner.into(), auxiliary);
    workshops
        .bindings
        .insert(surface, crate::routing::Binding::new(owner.into()));
    world.insert_resource(Viewport::new(1280., 900.));
    frame(&mut app);
    crate::surfaces::select(app.world_mut(), surface);
    (app, dir)
}

#[test]
#[ignore = "requires a fresh disposable daemon and registered SQLite fixture"]
fn headless_data_cancel_and_reuse() {
    // The probe runtime parks outside block_on. Keep its pooled connections
    // separate from the Native Auxiliary runtime.
    let probe = client();
    let (mut app, _dir) = open_data(client());
    let status = wait_idle(&mut app);
    let s = state(app.world());
    assert!(
        !s.objects.is_empty(),
        "fixture schema was not loaded: {status}"
    );
    let connection_id = s.connection.as_ref().unwrap().id.clone();
    let (field, result) = (s.sql, s.result);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    enter_sql(
        &mut app,
        field,
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n",
    );
    let started = Instant::now();
    click_button(&mut app, "Run SQL");
    let run_id = state(app.world())
        .active
        .clone()
        .expect("Run SQL did not start");
    // A read-only competitor confirms the daemon owns the one execution slot.
    // No other request in this fixture can own it or issue cancellation.
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let reply = probe
                    .data()
                    .run(&DataRunRequest {
                        connection_id: connection_id.clone(),
                        run_id: uuid::Uuid::new_v4().to_string(),
                        operation: DataOperation::Query {
                            sql: "SELECT 0".into(),
                        },
                    })
                    .await;
                match reply {
                    Err(medousa_sdk::SdkError::Http(msg))
                        if msg.starts_with("409") && msg.contains("Data Workbench is busy") =>
                    {
                        break;
                    }
                    Ok(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                    Err(e) => panic!("unexpected busy probe response: {e}"),
                }
            }
        })
        .await
        .expect("daemon never reported an in-flight query");
    });
    eprintln!(
        "Daemon returned Busy while Native run {run_id} owned the slot ({:?})",
        started.elapsed()
    );
    assert_eq!(state(app.world()).active.as_deref(), Some(run_id.as_str()));
    click_button(&mut app, "Cancel");
    assert!(
        state(app.world()).cancelling,
        "Data did not dispatch Cancel"
    );
    // Only a terminal daemon response can produce this status and clear active;
    // the Cancel acknowledgement and SQLite's own deadline use different text.
    assert_eq!(wait_idle(&mut app), "Query cancelled");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "cancel did not settle before the SQLite deadline"
    );
    eprintln!(
        "Native rendered daemon's terminal Query cancelled response ({:?})",
        started.elapsed()
    );

    enter_sql(&mut app, field, "SELECT 1");
    click_button(&mut app, "Run SQL");
    let status = wait_idle(&mut app);
    assert!(status.starts_with("1 row ·"), "unexpected result: {status}");
    let world = app.world();
    assert_eq!(state(world).result, result, "Data view was remounted");
    let (columns, rows) = state(world).data.clone().expect("result grid");
    assert_eq!(
        (columns.len(), rows.len()),
        (1, 1),
        "expected one column and row"
    );
    let table = state(world).table.expect("result grid mounted");
    let slot = table
        .cell(
            world,
            rndr_ui::collections::ItemId(1),
            rndr_ui::data::ColumnId(COLUMN),
        )
        .expect("first result cell");
    let cell = children_of(world, slot.content)[0];
    assert_eq!(edit_value(world, cell), "1");
    let rect = world.get::<Rect>(cell).expect("result cell laid out");
    assert!(rect.w > 0. && rect.h > 0.);
    eprintln!("Same Data view rendered SELECT 1 → one row, cell 1 at {rect:?}");
}

#[test]
#[ignore = "requires a disposable local workshop and two TLS-enabled PostgreSQL endpoints"]
fn headless_postgres_browses_switches_and_cancels() {
    let (mut app, _dir) = open_data(client());
    wait_idle(&mut app);
    click_button(&mut app, "PostgreSQL");
    assert_eq!(state(app.world()).form_dialect, DataDialect::Postgresql);
    assert_eq!(
        edit_value(app.world(), state(app.world()).server_port),
        "5432"
    );

    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let register = |app: &mut App, label: &str, port_variable: &str| {
        let world = app.world_mut();
        let s = state(world);
        let trust = s.trust_server_certificate;
        for (field, value) in [
            (s.label, label.into()),
            (s.server_host, var("MEDOUSA_TEST_POSTGRES_HOST")),
            (s.server_port, var(port_variable)),
            (s.server_database, var("MEDOUSA_TEST_POSTGRES_DATABASE")),
            (s.server_username, var("MEDOUSA_TEST_POSTGRES_USERNAME")),
            (s.server_password, var("MEDOUSA_TEST_POSTGRES_PASSWORD")),
        ] {
            set_text(world, field, &value);
        }
        trust
            .set_checked(
                world,
                std::env::var("MEDOUSA_TEST_POSTGRES_TRUST_SERVER_CERTIFICATE").as_deref()
                    == Ok("1"),
            )
            .unwrap();
        click_button(app, "Connect");
        let status = wait_idle(app);
        assert_eq!(
            state(app.world())
                .connection
                .as_ref()
                .map(|c| (c.label.as_str(), c.dialect)),
            Some((label, DataDialect::Postgresql)),
            "{status}",
        );
        assert!(
            state(app.world())
                .objects
                .iter()
                .any(|(name, _)| name == "reporting.orders")
        );
    };
    let preview = |app: &mut App, object: &str, expected: i32| {
        click_button(app, object);
        let status = wait_idle(app);
        let s = state(app.world());
        let (columns, rows) = s.data.as_ref().unwrap_or_else(|| panic!("{status}"));
        assert_eq!(columns, &["id"]);
        assert_eq!(rows[0].1, vec![serde_json::json!(expected)]);
        assert_eq!(
            s.described[object].as_ref().unwrap(),
            &[("id".into(), "integer".into())]
        );
    };

    register(&mut app, "Primary fixture", "MEDOUSA_TEST_POSTGRES_PORT");
    preview(&mut app, "reporting.orders", 101);
    preview(&mut app, "sales.orders", 102);
    let field = state(app.world()).sql;
    enter_sql(&mut app, field, "SELECT 'primary draft'");
    click_button(&mut app, "Add a data connection");
    register(
        &mut app,
        "Secondary fixture",
        "MEDOUSA_TEST_POSTGRES_SECOND_PORT",
    );
    preview(&mut app, "reporting.orders", 201);
    click_button(&mut app, "Primary fixture · PostgreSQL");
    wait_idle(&mut app);
    assert_eq!(sql_text(app.world()), "SELECT 'primary draft'");
    preview(&mut app, "reporting.orders", 101);

    let field = state(app.world()).sql;
    enter_sql(
        &mut app,
        field,
        "SELECT 1 FROM (SELECT pg_sleep(30)) AS pause",
    );
    click_button(&mut app, "Run SQL");
    assert!(state(app.world()).active.is_some());
    std::thread::sleep(Duration::from_millis(150));
    click_button(&mut app, "Cancel");
    assert_eq!(wait_idle(&mut app), "Query cancelled");
    enter_sql(&mut app, field, "SELECT 1");
    click_button(&mut app, "Run SQL");
    let status = wait_idle(&mut app);
    let (_, rows) = state(app.world())
        .data
        .as_ref()
        .unwrap_or_else(|| panic!("{status}"));
    assert_eq!(rows[0].1, vec![serde_json::json!(1)]);
}
