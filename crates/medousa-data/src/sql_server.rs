//! SQL Server operations over a fresh authenticated session for each run.
use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use chrono::{Duration as ChronoDuration, FixedOffset, NaiveDate, NaiveTime};
use medousa_types::data::{DataOperation, DataResult, DataSqlServerRegisterRequest};
use mssql_tds::{
    connection::{
        client_context::{ClientContext, TdsAuthenticationMethod},
        tds_client::{ExecuteOptions, ResultSet, TdsClient},
    },
    connection_provider::tds_connection_provider::TdsConnectionProvider,
    core::{CancelHandle, EncryptionSetting},
    datatypes::{column_values::ColumnValues, sqldatatypes::TdsDataType},
    error::Error as TdsError,
};
use serde_json::{Value, json};
use sqlparser::{
    ast::{ObjectName, Query, SetExpr, Statement, TableFactor, Visit, Visitor},
    dialect::MsSqlDialect,
    parser::Parser,
    tokenizer::Token,
};
use tokio_util::sync::CancellationToken;
use tracing::instrument::WithSubscriber;

use super::Error;

const LOGIN_SECONDS: u32 = 5;
const QUERY_SECONDS: u32 = 5;
const SETTLE_SECONDS: u32 = 1;
const CELL_BYTES: usize = 64 * 1024;

const OBJECTS: &str = "SELECT QUOTENAME(s.name) + N'.' + QUOTENAME(o.name) AS name, \
    CASE o.type WHEN 'U' THEN 'table' ELSE 'view' END AS type \
    FROM sys.objects AS o JOIN sys.schemas AS s ON s.schema_id = o.schema_id \
    WHERE o.type IN ('U', 'V') AND o.is_ms_shipped = 0 ORDER BY s.name, o.name";

pub(super) struct Connection {
    endpoint: String,
    database: String,
    username: String,
    password: String,
    trust_server_certificate: bool,
}

impl Connection {
    pub(super) fn new(request: DataSqlServerRegisterRequest) -> Result<Self, Error> {
        let host = request.host.trim();
        let is_host = !host.is_empty()
            && host.len() <= 253
            && host.split('.').all(|part| {
                !part.is_empty()
                    && part.len() <= 63
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            });
        let valid = |value: &str, max| {
            !value.trim().is_empty()
                && value.encode_utf16().count() <= max
                && !value.chars().any(char::is_control)
        };
        if !is_host
            || request.port == 0
            || !valid(&request.database, 128)
            || !valid(&request.username, 128)
            || !valid(&request.password, 128)
        {
            return Err(Error::InvalidRequest);
        }
        Ok(Self {
            endpoint: format!("tcp:{host},{}", request.port),
            database: request.database,
            username: request.username,
            password: request.password,
            trust_server_certificate: request.trust_server_certificate,
        })
    }

    fn client_context(&self) -> ClientContext {
        let mut context = ClientContext::default();
        context.encryption_options.mode = EncryptionSetting::On;
        context.encryption_options.trust_server_certificate = self.trust_server_certificate;
        context.connect_retry_count = 0;
        context.connect_timeout = LOGIN_SECONDS;
        context.login_timeout = Some(LOGIN_SECONDS);
        context.database.clone_from(&self.database);
        context.user_name.clone_from(&self.username);
        context.password.clone_from(&self.password);
        context.application_name = "Medousa Data".into();
        context.tds_authentication_method = TdsAuthenticationMethod::Password;
        context
    }

    async fn connect(&self, cancel: &CancelHandle) -> Result<TdsClient, Error> {
        TdsConnectionProvider {}
            .create_client(self.client_context(), &self.endpoint, Some(cancel))
            .await
            .map_err(|error| match error {
                TdsError::OperationCancelledError(_) => Error::Cancelled,
                TdsError::TimeoutError(_) => Error::Timeout,
                TdsError::TlsHandshakeError { .. }
                | TdsError::TlsError(_)
                | TdsError::CertificateMismatch => Error::SqlServerTls,
                _ => Error::SqlServerConnect,
            })
    }

    pub(super) async fn probe(&self) -> Result<(), Error> {
        self.connect(&CancelHandle::new())
            .with_subscriber(tracing::subscriber::NoSubscriber::default())
            .await
            .map(drop)
    }

    pub(super) async fn run_read_only(
        &self,
        operation: DataOperation,
        stop: CancellationToken,
    ) -> Result<DataResult, Error> {
        let (sql, limit) = statement(operation)?;
        let started = Instant::now();
        let mut cancel = CancelHandle::new();
        cancel.set_cancel_timeout_secs(SETTLE_SECONDS);
        // Driver tracing can include command text. Keep it outside daemon logs.
        let run = async {
            let mut client = self.connect(&cancel).await?;
            let options = || {
                ExecuteOptions::new()
                    .timeout_secs(QUERY_SECONDS)
                    .cancel(&cancel)
            };
            client
                .execute(format!("SET TEXTSIZE {CELL_BYTES}"), options())
                .await
                .map_err(query_error)?;
            client.close_query().await.map_err(query_error)?;
            client.execute(sql, options()).await.map_err(query_error)?;
            collect(&mut client, limit, started).await
        }
        .with_subscriber(tracing::subscriber::NoSubscriber::default());
        tokio::pin!(run);
        tokio::select! {
            biased;
            _ = stop.cancelled() => {
                cancel.cancel();
                // Keep polling so the driver can send ATTENTION and settle the response.
                let _ = tokio::time::timeout(Duration::from_secs(u64::from(SETTLE_SECONDS) + 1), &mut run).await;
                Err(Error::Cancelled)
            }
            result = &mut run => result,
        }
    }
}

fn statement(operation: DataOperation) -> Result<(String, usize), Error> {
    Ok(match operation {
        DataOperation::Objects => (OBJECTS.into(), super::ROWS),
        DataOperation::Columns { object } => {
            let object = qualified_name(&object)?;
            // Build a metadata filter from the canonical quoted identifier.
            let object = object.replace('\'', "''");
            (
                format!(
                    "SELECT c.name, t.name AS declared_type \
                FROM sys.columns AS c JOIN sys.types AS t ON t.user_type_id = c.user_type_id \
                JOIN sys.objects AS o ON o.object_id = c.object_id \
                WHERE c.object_id = OBJECT_ID(N'{object}') AND o.type IN ('U', 'V') \
                AND c.is_hidden = 0 ORDER BY c.column_id"
                ),
                super::ROWS,
            )
        }
        DataOperation::Preview { object } => {
            let object = qualified_name(&object)?;
            (
                format!("SELECT TOP ({}) * FROM {object}", super::PREVIEW_ROWS + 1),
                super::PREVIEW_ROWS,
            )
        }
        DataOperation::Query { sql } => {
            validate_query(&sql)?;
            (sql, super::ROWS)
        }
    })
}

fn qualified_name(name: &str) -> Result<String, Error> {
    if name.len() > 2048 || name.contains('\0') {
        return Err(Error::InvalidRequest);
    }
    let mut parser = Parser::new(&MsSqlDialect {})
        .try_with_sql(name)
        .map_err(|_| Error::InvalidRequest)?;
    let parsed = parser
        .parse_object_name(false)
        .map_err(|_| Error::InvalidRequest)?;
    let [schema, object] = parsed.0.as_slice() else {
        return Err(Error::InvalidRequest);
    };
    if parser.peek_token().token != Token::EOF
        || [schema, object]
            .iter()
            .any(|part| part.value.is_empty() || part.value.encode_utf16().count() > 128)
    {
        return Err(Error::InvalidRequest);
    }
    let quote = |value: &str| format!("[{}]", value.replace(']', "]]"));
    Ok(format!("{}.{}", quote(&schema.value), quote(&object.value)))
}

fn validate_query(sql: &str) -> Result<(), Error> {
    if sql.trim().is_empty() || sql.len() > super::SQL_BYTES || sql.contains('\0') {
        return Err(Error::InvalidRequest);
    }
    let statements = Parser::new(&MsSqlDialect {})
        .with_recursion_limit(48)
        .try_with_sql(sql)
        .and_then(|mut parser| parser.parse_statements())
        .map_err(|_| Error::SqlServerRejected)?;
    let [Statement::Query(query)] = statements.as_slice() else {
        return Err(Error::SqlServerRejected);
    };
    match query.visit(&mut ReadOnly) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(Error::SqlServerRejected),
    }
}

struct ReadOnly;

impl Visitor for ReadOnly {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        fn is_select(body: &SetExpr) -> bool {
            match body {
                SetExpr::Select(select) => select.into.is_none(),
                SetExpr::SetOperation { left, right, .. } => is_select(left) && is_select(right),
                SetExpr::Query(_) => true, // The visitor checks the inner query.
                _ => false,
            }
        }
        if query.locks.is_empty() && query.for_clause.is_none() && is_select(&query.body) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }

    fn pre_visit_table_factor(&mut self, factor: &TableFactor) -> ControlFlow<()> {
        match factor {
            TableFactor::Table {
                args: None,
                with_hints,
                ..
            } if with_hints.is_empty() => ControlFlow::Continue(()),
            TableFactor::Derived { .. } | TableFactor::NestedJoin { .. } => {
                ControlFlow::Continue(())
            }
            _ => ControlFlow::Break(()),
        }
    }

    fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<()> {
        if relation.0.len() <= 2 {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }
}

async fn collect(
    client: &mut TdsClient,
    limit: usize,
    started: Instant,
) -> Result<DataResult, Error> {
    if !client.on_rows()
        || client.get_metadata().len() > 64
        || client.get_metadata().iter().any(|column| {
            matches!(
                column.data_type,
                TdsDataType::Xml | TdsDataType::Json | TdsDataType::Udt
            )
        })
    {
        let _ = client.cancel_query(SETTLE_SECONDS).await;
        return Err(Error::SqlServerRejected);
    }
    let mut result = DataResult {
        columns: client
            .get_metadata()
            .iter()
            .map(|c| c.column_name.clone())
            .collect(),
        rows: Vec::new(),
        truncated: false,
        elapsed_ms: 0,
    };
    let mut budget = (super::BYTES - 1024)
        .checked_sub(json_bytes(&result.columns)?)
        .ok_or(Error::SqlServerRejected)?;
    while let Some(row) = client.next_row().await.map_err(query_error)? {
        if result.rows.len() == limit || row.iter().any(at_cell_limit) {
            result.truncated = true;
            break;
        }
        let values: Vec<_> = row.into_iter().map(cell).collect::<Result<_, _>>()?;
        let Some(remaining) = budget.checked_sub(json_bytes(&values)? + 1) else {
            result.truncated = true;
            break;
        };
        budget = remaining;
        result.rows.push(values);
    }
    if result.truncated {
        let _ = client.cancel_query(SETTLE_SECONDS).await;
    } else {
        client.close_query().await.map_err(query_error)?;
    }
    result.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(result)
}

fn json_bytes(value: &impl serde::Serialize) -> Result<usize, Error> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| Error::SqlServerRejected)
}

fn at_cell_limit(value: &ColumnValues) -> bool {
    match value {
        ColumnValues::String(value) => value.bytes.len() >= CELL_BYTES,
        ColumnValues::Bytes(value) => value.len() >= CELL_BYTES,
        _ => false,
    }
}

fn query_error(error: TdsError) -> Error {
    match error {
        TdsError::TimeoutError(_) => Error::Timeout,
        TdsError::OperationCancelledError(_) => Error::Cancelled,
        _ => Error::SqlServerRejected,
    }
}

fn cell(value: ColumnValues) -> Result<Value, Error> {
    use ColumnValues::*;
    let date = |year, days| {
        NaiveDate::from_ymd_opt(year, 1, 1)?.checked_add_signed(ChronoDuration::days(days))
    };
    let time = |nanos: u64| {
        NaiveTime::from_num_seconds_from_midnight_opt(
            u32::try_from(nanos / 1_000_000_000).ok()?,
            (nanos % 1_000_000_000) as u32,
        )
    };
    let invalid = Error::SqlServerRejected;
    Ok(match value {
        Null => Value::Null,
        TinyInt(n) => json!(n),
        SmallInt(n) => json!(n),
        Int(n) => json!(n),
        BigInt(n) => json!(n),
        Real(n) => json!(n),
        Float(n) => json!(n),
        Bit(n) => json!(n),
        String(s) => json!(s.to_string()),
        Decimal(n) | Numeric(n) => json!(n.to_string()),
        SmallMoney(n) => json!(money(i64::from(n.int_val))),
        Money(n) => json!(money(
            (i64::from(n.msb_part) << 32) | i64::from(n.lsb_part as u32)
        )),
        Bytes(bytes) => json!({"blob_bytes": bytes.len()}),
        Uuid(id) => json!(id.to_string()),
        Date(d) => json!(date(1, i64::from(d.get_days())).ok_or(invalid)?.to_string()),
        Time(t) => json!(time(t.time_nanoseconds).ok_or(invalid)?.to_string()),
        SmallDateTime(d) => json!(
            date(1900, i64::from(d.days))
                .and_then(|day| day.and_hms_opt(u32::from(d.time) / 60, u32::from(d.time) % 60, 0))
                .ok_or(invalid)?
                .to_string()
        ),
        DateTime(d) => json!(
            date(1900, i64::from(d.days))
                .ok_or(invalid)?
                .and_time(
                    time(((u64::from(d.time) * 1_000 + 150) / 300) * 1_000_000).ok_or(invalid)?
                )
                .to_string()
        ),
        DateTime2(d) => json!(
            date(1, i64::from(d.days))
                .ok_or(invalid)?
                .and_time(time(d.time.time_nanoseconds).ok_or(invalid)?)
                .to_string()
        ),
        DateTimeOffset(d) => {
            let utc = date(1, i64::from(d.datetime2.days))
                .ok_or(invalid)?
                .and_time(time(d.datetime2.time.time_nanoseconds).ok_or(invalid)?);
            let offset = FixedOffset::east_opt(i32::from(d.offset) * 60).ok_or(invalid)?;
            json!(utc.and_utc().with_timezone(&offset).to_rfc3339())
        }
        Xml(_) | Json(_) | Vector(_) => return Err(invalid),
    })
}

fn money(value: i64) -> String {
    let magnitude = value.unsigned_abs();
    let sign = if value < 0 { "-" } else { "" };
    format!("{sign}{}.{:04}", magnitude / 10_000, magnitude % 10_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_admission_accepts_select_ctes_and_blocks_writes_and_batches() {
        for sql in [
            "SELECT TOP (5) * FROM [reporting].[orders];",
            "WITH totals AS (SELECT COUNT(*) AS n FROM dbo.orders) SELECT n FROM totals",
            "SELECT ';' AS value /* a comment */;",
            "SELECT * FROM dbo.orders UNION ALL SELECT * FROM sales.orders",
        ] {
            assert_eq!(validate_query(sql), Ok(()), "{sql}");
        }
        for sql in [
            "UPDATE dbo.orders SET status = 'sent'",
            "SELECT * INTO dbo.copy FROM dbo.orders",
            "SELECT * INTO #copy FROM dbo.orders",
            "SELECT 1; SELECT 2",
            "EXEC dbo.report",
            "SELECT * FROM other_db.dbo.orders",
            "SELECT * FROM dbo.orders WITH (UPDLOCK)",
            "SELECT NEXT VALUE FOR dbo.serial",
            "WITH x AS (SELECT TOP 1 * FROM dbo.orders) DELETE FROM x",
        ] {
            assert_eq!(validate_query(sql), Err(Error::SqlServerRejected), "{sql}");
        }
    }

    #[test]
    fn qualified_names_preserve_dots_brackets_and_quotes() {
        let name = "[weird.schema].[O'Brian ]] sales]";
        assert_eq!(qualified_name(name).unwrap(), name);
        assert_eq!(qualified_name("sales.orders").unwrap(), "[sales].[orders]");
        assert!(qualified_name("[db].[schema].[table]").is_err());
        assert!(qualified_name("[dbo].[orders]; SELECT 1").is_err());
    }

    #[test]
    fn displays_exact_decimal_money_and_sql_null() {
        use mssql_tds::datatypes::decoder::DecimalParts;
        let decimal = DecimalParts::new(false, 38, 5, 12345678901234567890123456789012345678);
        assert_eq!(
            cell(ColumnValues::Numeric(decimal)).unwrap(),
            json!("-123456789012345678901234567890123.45678")
        );
        assert_eq!(money(i64::MIN), "-922337203685477.5808");
        assert_eq!(cell(ColumnValues::Null).unwrap(), Value::Null);
    }

    #[test]
    fn trusted_certificate_is_opt_in_and_keeps_encryption_required() {
        let mut request: DataSqlServerRegisterRequest = serde_json::from_value(json!({
            "label": "Fixture",
            "host": "localhost",
            "port": 1433,
            "database": "fixture",
            "username": "reader",
            "password": "fixture-password"
        }))
        .unwrap();
        assert!(!request.trust_server_certificate);
        assert!(
            serde_json::to_value(&request)
                .unwrap()
                .get("trust_server_certificate")
                .is_none()
        );
        let verified = Connection::new(
            serde_json::from_value(serde_json::to_value(&request).unwrap()).unwrap(),
        )
        .unwrap()
        .client_context()
        .encryption_options;

        request.trust_server_certificate = true;
        assert_eq!(
            serde_json::to_value(&request).unwrap()["trust_server_certificate"],
            true
        );
        let dev = Connection::new(request)
            .unwrap()
            .client_context()
            .encryption_options;
        assert_eq!(verified.mode, EncryptionSetting::On);
        assert_eq!(dev.mode, EncryptionSetting::On);
        assert!(!verified.trust_server_certificate);
        assert!(dev.trust_server_certificate);
    }

    #[tokio::test]
    async fn cancelling_a_stalled_login_closes_the_socket() {
        use tokio::{io::AsyncReadExt, net::TcpListener};

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let connection = Connection::new(DataSqlServerRegisterRequest {
            label: "Fixture".into(),
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            database: "fixture".into(),
            username: "fixture_reader".into(),
            password: "fixture_password".into(),
            trust_server_certificate: false,
        })
        .unwrap();
        let stop = CancellationToken::new();
        let run = connection.run_read_only(DataOperation::Objects, stop.clone());
        let mock = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut packet = [0; 512];
            assert_ne!(socket.read(&mut packet).await.unwrap(), 0);
            stop.cancel();
            loop {
                match socket.read(&mut packet).await {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => break,
                    Err(error) => panic!("{error}"),
                }
            }
        };
        let (result, ()) =
            tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(run, mock) })
                .await
                .expect("cancellation closed the unresponsive server's connection");
        assert_eq!(result.unwrap_err(), Error::Cancelled);
    }

    /// Run manually against a disposable SQL Server with TLS.
    #[tokio::test]
    #[ignore = "requires a dedicated SQL Server test database and read-only login"]
    async fn live_sql_server_browses_runs_truncates_and_cancels() {
        use crate::{Caller, Workbench};
        use medousa_types::data::{DataCancelRequest, DataRunRequest};
        use uuid::Uuid;

        let var = |name| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let service = Workbench::default();
        let owner = Caller::Owner;
        let connection = service
            .register_sql_server(
                &owner,
                DataSqlServerRegisterRequest {
                    label: "SQL Server test".into(),
                    host: var("MEDOUSA_TEST_MSSQL_HOST"),
                    port: std::env::var("MEDOUSA_TEST_MSSQL_PORT")
                        .map_or(1433, |v| v.parse().unwrap()),
                    database: var("MEDOUSA_TEST_MSSQL_DATABASE"),
                    username: var("MEDOUSA_TEST_MSSQL_USERNAME"),
                    password: var("MEDOUSA_TEST_MSSQL_PASSWORD"),
                    trust_server_certificate: std::env::var(
                        "MEDOUSA_TEST_MSSQL_TRUST_SERVER_CERTIFICATE",
                    )
                    .as_deref()
                        == Ok("1"),
                },
            )
            .await
            .unwrap();
        let request = |operation| DataRunRequest {
            connection_id: connection.id.clone(),
            run_id: Uuid::new_v4().to_string(),
            operation,
        };
        let query = |sql: &str| DataOperation::Query { sql: sql.into() };
        let catalog = service
            .run(&owner, request(DataOperation::Objects))
            .await
            .unwrap();
        for object in ["[dbo].[orders]", "[sales].[orders]"] {
            assert!(
                catalog
                    .rows
                    .iter()
                    .any(|row| row.first() == Some(&json!(object)))
            );
            let columns = service
                .run(
                    &owner,
                    request(DataOperation::Columns {
                        object: object.into(),
                    }),
                )
                .await
                .unwrap();
            assert!(columns.rows.contains(&vec![json!("id"), json!("int")]));
            let rows = service
                .run(
                    &owner,
                    request(DataOperation::Preview {
                        object: object.into(),
                    }),
                )
                .await
                .unwrap();
            assert_eq!(rows.rows.len(), 1);
        }
        let sample = service
            .run(
                &owner,
                request(query(
                    "SELECT CAST(12345678901234567890.123456789 AS decimal(38,9)) AS exact",
                )),
            )
            .await
            .unwrap();
        assert_eq!(
            sample.rows,
            vec![vec![json!("12345678901234567890.123456789")]]
        );
        let many = service.run(&owner, request(query("SELECT TOP (201) a.object_id FROM sys.all_objects a CROSS JOIN sys.all_objects b"))).await.unwrap();
        assert!(many.truncated);
        assert_eq!(many.rows.len(), 200);
        assert_eq!(
            service
                .run(&owner, request(query("DELETE FROM dbo.orders")))
                .await
                .unwrap_err(),
            Error::SqlServerRejected
        );

        let long = request(query(
            "SELECT SUM(CONVERT(bigint, a.object_id) + b.object_id + c.object_id + d.object_id) FROM sys.all_objects a CROSS JOIN sys.all_objects b CROSS JOIN sys.all_objects c CROSS JOIN sys.all_objects d",
        ));
        let cancel = DataCancelRequest {
            connection_id: connection.id.clone(),
            run_id: long.run_id.clone(),
        };
        let run = async { service.run(&owner, long).await };
        let stop = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(service.cancel(&owner, cancel).unwrap().changed);
        };
        let (result, ()) = tokio::join!(run, stop);
        assert_eq!(result.unwrap_err(), Error::Cancelled);
        assert!(
            service
                .run(&owner, request(query("SELECT 1")))
                .await
                .is_ok()
        );
    }
}
