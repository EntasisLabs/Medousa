use std::path::Path;
use tempfile::TempDir;

use super::*;
use serde_json::json;

const LONG: &str = "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n";

struct Fixture {
    _directory: TempDir,
    path: PathBuf,
    service: Workbench,
    id: String,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .canonicalize()
            .unwrap()
            .join("disposable.sqlite");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE signups(at TEXT, payload TEXT);
            INSERT INTO signups VALUES ('2026-12-01', 'a'), ('2026-12-02', 'b'), ('2026-12-08', 'c');
            CREATE VIEW signup_dates AS SELECT at FROM signups;
            CREATE TABLE padding(value TEXT);
            INSERT INTO padding SELECT replace(hex(zeroblob(8000)), '0', 'a');").unwrap();
        drop(db);
        let service = Workbench::default();
        let id = service
            .register(&Caller::Owner, registration(&path))
            .await
            .unwrap()
            .id;
        Self {
            _directory: directory,
            path,
            service,
            id,
        }
    }

    fn request(&self, operation: DataOperation) -> DataRunRequest {
        DataRunRequest {
            connection_id: self.id.clone(),
            run_id: Uuid::new_v4().to_string(),
            operation,
        }
    }

    async fn run(&self, operation: DataOperation) -> Result<DataResult, Error> {
        self.service
            .run(&Caller::Owner, self.request(operation))
            .await
    }
}

fn registration(path: &Path) -> DataRegisterRequest {
    DataRegisterRequest {
        path: path.to_str().unwrap().into(),
        label: "Fixture".into(),
    }
}
fn query(sql: &str) -> DataOperation {
    DataOperation::Query { sql: sql.into() }
}

#[tokio::test]
async fn browse_preview_and_weekly_aggregate() {
    let f = Fixture::new().await;
    let objects = f.run(DataOperation::Objects).await.unwrap();
    assert_eq!(
        json!(objects.rows),
        json!([
            ["padding", "table"],
            ["signup_dates", "view"],
            ["signups", "table"]
        ])
    );
    let object = "signup_dates".into();
    let columns = f.run(DataOperation::Columns { object }).await.unwrap();
    assert_eq!(json!(columns.rows), json!([["at", "TEXT"]]));
    assert_eq!(
        f.run(DataOperation::Preview {
            object: "signups".into()
        })
        .await
        .unwrap()
        .rows
        .len(),
        3
    );
    let result = f.run(query("SELECT strftime('%Y-%W', at) AS week, count(*) AS signups FROM signup_dates GROUP BY 1 ORDER BY 1;")).await.unwrap();
    assert_eq!(json!(result.rows), json!([["2026-48", 2], ["2026-49", 1]]));
}

#[tokio::test]
async fn sqlite_authorizer_denies_non_reads_and_virtual_tables() {
    let f = Fixture::new().await;
    for sql in [
        "WITH n AS (SELECT 1) DELETE FROM signups RETURNING at",
        "CREATE TEMP TABLE made(x)",
        "ATTACH DATABASE ':memory:' AS other",
        "BEGIN",
        "PRAGMA query_only=OFF",
        "PRAGMA database_list",
        "SELECT * FROM pragma_database_list",
        "SELECT load_extension('test')",
        "VACUUM INTO 'never-created.sqlite'",
        "SELECT 1; SELECT 2",
        "SELECT 1; -- tail\nSELECT 2",
    ] {
        assert!(
            matches!(
                f.run(query(sql)).await,
                Err(Error::Rejected | Error::InvalidRequest)
            ),
            "accepted {sql}"
        );
    }
    assert_eq!(
        json!(f.run(query("SELECT 'a;b';")).await.unwrap().rows),
        json!([["a;b"]])
    );
    assert_eq!(
        json!(
            f.run(query("SELECT count(*) FROM signups"))
                .await
                .unwrap()
                .rows
        ),
        json!([[3]])
    );
}

#[tokio::test]
async fn rows_bytes_and_deadline_are_bounded() {
    let f = Fixture::new().await;
    let rows = f.run(query("WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<200) SELECT x FROM n")).await.unwrap();
    assert!(rows.truncated);
    assert_eq!(rows.rows.len(), 200);
    let bytes = f.run(query("WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<100) SELECT value FROM n, padding")).await.unwrap();
    assert!(bytes.truncated && bytes.rows.len() < 100);
    assert!(serde_json::to_vec(&bytes).unwrap().len() <= 256 * 1024);
    assert_eq!(f.run(query(LONG)).await.unwrap_err(), Error::Timeout);
    assert!(f.run(query("SELECT 1")).await.is_ok());
}

#[tokio::test]
async fn cancel_running_query_and_release_worker_slot() {
    let f = Fixture::new().await;
    let request = f.request(query(LONG));
    let cancel = DataCancelRequest {
        connection_id: f.id.clone(),
        run_id: request.run_id.clone(),
    };
    let running = tokio::spawn({
        let service = f.service.clone();
        async move { service.run(&Caller::Owner, request).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!running.is_finished());
    assert_eq!(f.run(query("SELECT 1")).await.unwrap_err(), Error::Busy);
    assert!(f.service.cancel(&Caller::Owner, cancel).unwrap().changed);
    let outcome = tokio::time::timeout(Duration::from_secs(1), running)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.unwrap_err(), Error::Cancelled);
    assert!(f.run(query("SELECT 1")).await.is_ok());
}

fn bot(suffix: char) -> medousa_types::BotId {
    medousa_types::BotId::parse(format!("bot_{}", suffix.to_string().repeat(32))).unwrap()
}

fn grant(f: &Fixture, query: bool, result_context: bool) {
    f.service
        .set_agent_grant(
            &Caller::Owner,
            DataAgentGrant {
                connection_id: f.id.clone(),
                bot_id: bot('a'),
                query,
                result_context,
            },
        )
        .unwrap();
}

#[tokio::test]
async fn agent_context_and_connection_revocations_are_independent() {
    let f = Fixture::new().await;
    let agent = Caller::Agent(bot('a'));
    let other = Caller::Agent(bot('b'));
    let request = f.request(query("SELECT 1"));
    assert_eq!(
        f.service
            .register(&agent, registration(&f.path))
            .await
            .unwrap_err(),
        Error::Denied
    );
    assert_eq!(f.service.list(&agent).unwrap_err(), Error::Denied);
    grant(&f, false, true);
    assert_eq!(
        f.service.agent_run(&agent, request.clone()).await,
        Err(Error::Denied)
    );
    grant(&f, true, false);
    assert_eq!(f.service.list(&agent).unwrap().connections[0].id, f.id);
    // The owner's list reports the grant; the Bot's does not.
    let reported = f.service.list(&Caller::Owner).unwrap().agent_grant.unwrap();
    assert_eq!((reported.bot_id, reported.query), (bot('a'), true));
    assert!(f.service.list(&agent).unwrap().agent_grant.is_none());
    assert_eq!(
        f.service.agent_run(&agent, request.clone()).await,
        Err(Error::Denied)
    );
    grant(&f, true, true);
    assert_eq!(
        f.service.agent_run(&other, request.clone()).await,
        Err(Error::Denied)
    );
    assert_eq!(
        f.service.agent_run(&Caller::Owner, request.clone()).await,
        Err(Error::Denied)
    );
    assert_eq!(
        f.service.run(&agent, request.clone()).await.unwrap_err(),
        Error::Denied
    );
    assert_eq!(f.service.agent_run(&agent, request.clone()).await, Ok(()));
    grant(&f, false, false);
    assert_eq!(
        f.service.agent_run(&agent, request).await,
        Err(Error::Denied)
    );
    assert!(
        f.service
            .list(&Caller::Owner)
            .unwrap()
            .agent_grant
            .is_none()
    );
    assert!(f.run(query("SELECT 1")).await.is_ok());
    f.service.revoke(&Caller::Owner, &f.id).unwrap();
    assert_eq!(f.run(query("SELECT 1")).await.unwrap_err(), Error::Missing);
}

#[tokio::test]
async fn registration_refuses_relative_paths_directories_and_non_databases() {
    let f = Fixture::new().await;
    let refused = |path: PathBuf| async move {
        Workbench::default()
            .register(&Caller::Owner, registration(&path))
            .await
            .unwrap_err()
    };
    assert_eq!(
        refused(PathBuf::from("disposable.sqlite")).await,
        Error::InvalidDatabase
    );
    assert_eq!(
        refused(f.path.parent().unwrap().to_owned()).await,
        Error::InvalidDatabase
    );
    let text = f.path.with_file_name("notes.txt");
    std::fs::write(&text, "not a database, just some notes for the team").unwrap();
    assert_eq!(refused(text).await, Error::InvalidDatabase);
    assert_eq!(
        refused(f.path.with_file_name("missing.sqlite")).await,
        Error::InvalidDatabase
    );
}

#[cfg(unix)]
#[tokio::test]
async fn registration_refuses_a_symbolic_link_to_the_file() {
    let f = Fixture::new().await;
    let symlink = f.path.with_file_name("symlink.sqlite");
    std::os::unix::fs::symlink(&f.path, &symlink).unwrap();
    assert_eq!(
        Workbench::default()
            .register(&Caller::Owner, registration(&symlink))
            .await
            .unwrap_err(),
        Error::InvalidDatabase
    );
}

#[tokio::test]
async fn reads_are_live_and_several_files_can_be_open() {
    let f = Fixture::new().await;
    let count = |f: &Fixture| {
        let f = f.service.clone();
        let id = f.list(&Caller::Owner).unwrap().connections[0].id.clone();
        async move {
            f.run(
                &Caller::Owner,
                DataRunRequest {
                    connection_id: id,
                    run_id: Uuid::new_v4().to_string(),
                    operation: query("SELECT count(*) FROM signups"),
                },
            )
            .await
            .unwrap()
            .rows
        }
    };
    assert_eq!(json!(count(&f).await), json!([[3]]));
    rusqlite::Connection::open(&f.path)
        .unwrap()
        .execute("INSERT INTO signups VALUES ('2026-12-09', 'd')", [])
        .unwrap();
    assert_eq!(json!(count(&f).await), json!([[4]]));
    // The same file, or another, can be added beside it.
    assert!(
        f.service
            .register(&Caller::Owner, registration(&f.path))
            .await
            .is_ok()
    );
    assert_eq!(f.service.list(&Caller::Owner).unwrap().connections.len(), 2);
    // A file that goes away fails its runs as a database, not a statement.
    std::fs::remove_file(&f.path).unwrap();
    assert_eq!(
        f.run(query("SELECT 1")).await.unwrap_err(),
        Error::InvalidDatabase
    );
}

#[tokio::test]
async fn a_wal_database_in_use_by_its_app_is_read_in_place() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("app.sqlite");
    // The app keeps its connection open, so -wal and -shm stay beside the file.
    let app = rusqlite::Connection::open(&path).unwrap();
    app.pragma_update(None, "journal_mode", "WAL").unwrap();
    app.execute_batch("CREATE TABLE events(at TEXT); INSERT INTO events VALUES ('one');")
        .unwrap();
    assert!(path.with_file_name("app.sqlite-wal").exists());
    let service = Workbench::default();
    let id = service
        .register(&Caller::Owner, registration(&path))
        .await
        .unwrap()
        .id;
    let count = || {
        service.run(
            &Caller::Owner,
            DataRunRequest {
                connection_id: id.clone(),
                run_id: Uuid::new_v4().to_string(),
                operation: query("SELECT count(*) FROM events"),
            },
        )
    };
    assert_eq!(json!(count().await.unwrap().rows), json!([[1]]));
    app.execute("INSERT INTO events VALUES ('two')", [])
        .unwrap();
    assert_eq!(json!(count().await.unwrap().rows), json!([[2]]));
}

#[tokio::test]
async fn revocation_interrupts_active_execution() {
    let f = Fixture::new().await;
    let caller = Caller::Agent(bot('a'));
    grant(&f, true, true);
    let request = f.request(query(LONG));
    let running = tokio::spawn({
        let service = f.service.clone();
        async move { service.agent_run(&caller, request).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(f.run(query("SELECT 1")).await.unwrap_err(), Error::Busy);
    f.service.revoke(&Caller::Owner, &f.id).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), running)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err(),
        Error::Denied
    );
    assert!(
        f.service
            .register(&Caller::Owner, registration(&f.path))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn connection_scope_is_preserved_with_different_backends_registered() {
    let fixture = Fixture::new().await;
    let owner = Caller::Owner;
    let service = &fixture.service;
    let server = sql_server::Connection::new(DataSqlServerRegisterRequest {
        label: "Reporting".into(),
        host: "127.0.0.1".into(),
        port: 1433,
        database: "reporting".into(),
        username: "reader".into(),
        password: "fixture-password".into(),
        trust_server_certificate: false,
    })
    .unwrap();
    let server = service
        .add_profile("Reporting".into(), Backend::SqlServer(server))
        .unwrap();
    assert_eq!(service.list(&owner).unwrap().connections.len(), 2);
    grant(&fixture, true, true);
    let agent = Caller::Agent(bot('a'));
    assert_eq!(service.list(&agent).unwrap().connections[0].id, fixture.id);
    // A grant can name any connection; the one Bot grant moves with it.
    let server_grant = |connection_id: &str| DataAgentGrant {
        connection_id: connection_id.into(),
        bot_id: bot('a'),
        query: true,
        result_context: true,
    };
    assert!(
        service
            .set_agent_grant(&owner, server_grant(&server.id))
            .unwrap()
            .changed
    );
    assert_eq!(service.list(&agent).unwrap().connections[0].id, server.id);
    service
        .set_agent_grant(&owner, server_grant(&fixture.id))
        .unwrap();

    let request = fixture.request(query(LONG));
    let run_id = request.run_id.clone();
    let run = tokio::spawn({
        let service = fixture.service.clone();
        async move { service.run(&Caller::Owner, request).await }
    });
    // Wait for execution to reserve the slot before issuing either cancel.
    for _ in 0..50 {
        if service.0.lock().unwrap().active.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let cancel = |connection_id| DataCancelRequest {
        connection_id,
        run_id: run_id.clone(),
    };
    assert!(
        !service
            .cancel(&owner, cancel(server.id.clone()))
            .unwrap()
            .changed
    );
    service.revoke(&owner, &server.id).unwrap();
    assert!(
        service
            .cancel(&owner, cancel(fixture.id.clone()))
            .unwrap()
            .changed
    );
    assert_eq!(run.await.unwrap().unwrap_err(), Error::Cancelled);
    assert_eq!(service.list(&agent).unwrap().connections[0].id, fixture.id);
}
