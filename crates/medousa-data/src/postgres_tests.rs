use super::*;
use crate::{Caller, Workbench};
use medousa_types::data::{DataCancelRequest, DataDialect, DataRunRequest};

#[test]
fn qualified_identifiers_keep_case_and_embedded_punctuation() {
    assert_eq!(
        object_parts("\"Org.Schema\".\"An\"\"order\"").unwrap(),
        ["Org.Schema", "An\"order"]
    );
    assert_eq!(object_parts("Sales.Orders").unwrap(), ["sales", "orders"]);
    assert!(object_parts("other.sales.orders").is_err());
    assert!(object_parts("sales.orders; SELECT 1").is_err());
}

#[test]
fn read_policy_accepts_postgres_queries_and_rejects_writes() {
    for sql in [
        "SELECT * FROM generate_series(1, 10)",
        "WITH records AS (SELECT 1 AS id) SELECT id FROM records",
        "SELECT ';' AS value",
    ] {
        assert!(
            statement(DataOperation::Query { sql: sql.into() }).is_ok(),
            "{sql}"
        );
    }
    for sql in [
        "SELECT 1; SELECT 2",
        "SELECT * INTO backup FROM sales.orders",
        "SELECT * FROM sales.orders FOR UPDATE",
        "WITH changed AS (DELETE FROM sales.orders RETURNING id) SELECT id FROM changed",
        "UPDATE sales.orders SET id = 42",
    ] {
        assert!(
            matches!(
                statement(DataOperation::Query { sql: sql.into() }),
                Err(Error::PostgresRejected)
            ),
            "{sql}"
        );
    }
}

fn postgres_request(port_variable: &str, label: &str) -> DataPostgresRegisterRequest {
    let var = |name| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    DataPostgresRegisterRequest {
        label: label.into(),
        host: var("MEDOUSA_TEST_POSTGRES_HOST"),
        port: var(port_variable).parse().unwrap(),
        database: var("MEDOUSA_TEST_POSTGRES_DATABASE"),
        username: var("MEDOUSA_TEST_POSTGRES_USERNAME"),
        password: var("MEDOUSA_TEST_POSTGRES_PASSWORD"),
        trust_server_certificate: std::env::var("MEDOUSA_TEST_POSTGRES_TRUST_SERVER_CERTIFICATE")
            .as_deref()
            == Ok("1"),
    }
}

fn request(connection_id: &str, operation: DataOperation) -> DataRunRequest {
    DataRunRequest {
        connection_id: connection_id.into(),
        run_id: Uuid::new_v4().to_string(),
        operation,
    }
}

fn query(sql: &str) -> DataOperation {
    DataOperation::Query { sql: sql.into() }
}

#[tokio::test]
#[ignore = "requires two disposable TLS-enabled PostgreSQL endpoints"]
async fn live_postgres_browse_switch_and_cancel() {
    let primary_port = "MEDOUSA_TEST_POSTGRES_PORT";
    let primary = || postgres_request(primary_port, "Primary fixture");
    let secondary = postgres_request("MEDOUSA_TEST_POSTGRES_SECOND_PORT", "Secondary fixture");
    let service = Workbench::default();
    let owner = Caller::Owner;
    let first = service.register_postgres(&owner, primary()).await.unwrap();
    let second = service.register_postgres(&owner, secondary).await.unwrap();
    assert_eq!(first.dialect, DataDialect::Postgresql);
    assert_eq!(second.dialect, DataDialect::Postgresql);
    assert_ne!(first.id, second.id);
    assert_eq!(service.list(&owner).unwrap().connections.len(), 2);
    let run = |connection_id: &str, operation| {
        let request = request(connection_id, operation);
        async { service.run(&owner, request).await.unwrap() }
    };

    let catalog = run(&first.id, DataOperation::Objects).await;
    assert_eq!(
        catalog.rows,
        vec![
            vec![json!("reporting.orders"), json!("table")],
            vec![json!("sales.orders"), json!("table")],
            vec![json!("sales.visible_orders"), json!("view")],
        ]
    );
    let columns = run(
        &first.id,
        DataOperation::Columns {
            object: "sales.orders".into(),
        },
    )
    .await;
    assert_eq!(columns.rows, vec![vec![json!("id"), json!("integer")]]);
    for (id, object, value) in [
        (&first.id, "reporting.orders", 101),
        (&first.id, "sales.orders", 102),
        (&second.id, "reporting.orders", 201),
        (&first.id, "reporting.orders", 101),
    ] {
        let result = run(
            id,
            DataOperation::Preview {
                object: object.into(),
            },
        )
        .await;
        assert_eq!(result.rows, vec![vec![json!(value)]]);
    }
    let values = run(&first.id, query(
        "SELECT -123456789012345678901234567890.000012300::numeric AS exact, '{\"paid\":true}'::jsonb AS payload, NULL::text AS missing"
    )).await;
    assert_eq!(
        values.rows,
        vec![vec![
            json!("-123456789012345678901234567890.000012300"),
            json!({"paid":true}),
            Value::Null
        ]]
    );
    let capped = run(
        &second.id,
        query("SELECT i FROM generate_series(1, 201) AS i"),
    )
    .await;
    assert_eq!(capped.rows.len(), 200);
    assert!(capped.truncated);

    let monitor = Connection::new(primary()).unwrap().connect().await.unwrap();
    let active_on_server = "SELECT EXISTS (
        SELECT 1 FROM pg_catalog.pg_stat_activity
        WHERE pid <> pg_backend_pid() AND state = 'active' AND query LIKE $1
    )";
    let marker = "%medousa-postgres-cancellation%";
    let long = request(
        &first.id,
        query("SELECT 1 /* medousa-postgres-cancellation */ FROM (SELECT pg_sleep(30)) AS pause"),
    );
    let run_id = long.run_id.clone();
    let started = Instant::now();
    let (result, ()) = tokio::join!(service.run(&owner, long), async {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let active: bool = monitor
                    .client
                    .query_one(active_on_server, &[&marker])
                    .await
                    .unwrap()
                    .get(0);
                if active {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("PostgreSQL never reported the query running");
        assert!(
            !service
                .cancel(
                    &owner,
                    DataCancelRequest {
                        connection_id: second.id.clone(),
                        run_id: run_id.clone(),
                    }
                )
                .unwrap()
                .changed
        );
        assert!(
            service
                .cancel(
                    &owner,
                    DataCancelRequest {
                        connection_id: first.id.clone(),
                        run_id,
                    }
                )
                .unwrap()
                .changed
        );
    });
    assert_eq!(result.unwrap_err(), Error::Cancelled);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let active: bool = monitor
                .client
                .query_one(active_on_server, &[&marker])
                .await
                .unwrap()
                .get(0);
            if !active {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("PostgreSQL kept running the cancelled query");
    assert!(started.elapsed() < QUERY_TIMEOUT);
    assert_eq!(
        run(&first.id, query("SELECT 1")).await.rows,
        vec![vec![json!(1)]]
    );
}
