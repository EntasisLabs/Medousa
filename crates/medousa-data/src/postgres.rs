//! PostgreSQL operations on a dedicated encrypted connection per run.
use std::error::Error as StdError;
use std::fmt::Write;
use std::pin::pin;
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use futures_util::TryStreamExt;
use medousa_types::data::{DataOperation, DataPostgresRegisterRequest, DataResult};
use postgres_native_tls::MakeTlsConnector;
use serde_json::{Value, json};
use sqlparser::dialect::PostgreSqlDialect;
use tokio::task::JoinHandle;
use tokio_postgres::{
    Client, Config, Row,
    config::SslMode,
    error::SqlState,
    types::{FromSql, Kind, ToSql, Type},
};
use tokio_util::sync::CancellationToken;
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

use super::{BYTES, Error, PREVIEW_ROWS, ROWS, sql};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(5);
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(1);
const CELL_BYTES: usize = 64 * 1024;

const OBJECTS: &str = "
    SELECT pg_catalog.format('%I.%I', n.nspname, c.relname) AS name,
           CASE WHEN c.relkind IN ('v', 'm') THEN 'view' ELSE 'table' END AS type
    FROM pg_catalog.pg_class AS c
    JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p', 'v', 'm')
      AND n.nspname NOT IN ('pg_catalog', 'information_schema')
      AND n.nspname !~ '^pg_(toast|temp)'
      AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
      AND pg_catalog.has_table_privilege(c.oid, 'SELECT')
    ORDER BY n.nspname, c.relname";
const COLUMNS: &str = "
    SELECT a.attname AS name, pg_catalog.format_type(a.atttypid, a.atttypmod) AS declared_type
    FROM pg_catalog.pg_attribute AS a
    JOIN pg_catalog.pg_class AS c ON c.oid = a.attrelid
    JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
    WHERE n.nspname = $1::text AND c.relname = $2::text
      AND c.relkind IN ('r', 'p', 'v', 'm')
      AND a.attnum > 0 AND NOT a.attisdropped
      AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
      AND pg_catalog.has_table_privilege(c.oid, 'SELECT')
    ORDER BY a.attnum";

pub(super) struct Connection {
    config: Config,
    tls: MakeTlsConnector,
}

struct Session {
    client: Client,
    driver: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

impl Connection {
    pub(super) fn new(request: DataPostgresRegisterRequest) -> Result<Self, Error> {
        let host = request.host.trim();
        let valid_host = host.parse::<std::net::IpAddr>().is_ok()
            || (!host.is_empty()
                && host.len() <= 253
                && host.trim_end_matches('.').split('.').all(|part| {
                    !part.is_empty()
                        && part.len() <= 63
                        && !part.starts_with('-')
                        && !part.ends_with('-')
                        && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                }));
        let valid = |value: &str, max| {
            !value.trim().is_empty() && value.len() <= max && !value.contains('\0')
        };
        if !valid_host
            || request.port == 0
            || !valid(&request.database, 255)
            || !valid(&request.username, 255)
            || !valid(&request.password, 1024)
        {
            return Err(Error::InvalidRequest);
        }
        let mut config = Config::new();
        config
            .host(host)
            .port(request.port)
            .dbname(&request.database)
            .user(&request.username)
            .password(request.password.as_bytes())
            .application_name("Medousa Data")
            .ssl_mode(SslMode::Require)
            .connect_timeout(LOGIN_TIMEOUT);
        let mut tls = native_tls::TlsConnector::builder();
        tls.danger_accept_invalid_certs(request.trust_server_certificate)
            .danger_accept_invalid_hostnames(request.trust_server_certificate);
        let tls = tls.build().map_err(|_| Error::PostgresConnect)?;
        Ok(Self {
            config,
            tls: MakeTlsConnector::new(tls),
        })
    }

    async fn connect(&self) -> Result<Session, Error> {
        let (client, connection) =
            tokio::time::timeout(LOGIN_TIMEOUT, self.config.connect(self.tls.clone()))
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(|_| Error::PostgresConnect)?;
        // The driver can log server notices, which may include query data.
        let driver = tokio::spawn(
            async move {
                let _ = connection.await;
            }
            .with_subscriber(tracing::subscriber::NoSubscriber::default()),
        );
        Ok(Session { client, driver })
    }

    pub(super) async fn probe(&self) -> Result<(), Error> {
        self.connect().await.map(drop)
    }

    pub(super) async fn run_read_only(
        &self,
        operation: DataOperation,
        stop: CancellationToken,
    ) -> Result<DataResult, Error> {
        let (sql, params, limit) = statement(operation)?;
        let started = Instant::now();
        let mut session = tokio::select! {
            biased;
            _ = stop.cancelled() => return Err(Error::Cancelled),
            session = self.connect() => session?,
        };
        let cancel = session.client.cancel_token();
        let cancel_query =
            || tokio::time::timeout(CANCEL_TIMEOUT, cancel.cancel_query(self.tls.clone()));
        // tokio-postgres can include statement text in debug records.
        let run = collect(&mut session.client, &sql, &params, limit, started)
            .with_subscriber(tracing::subscriber::NoSubscriber::default());
        tokio::select! {
            biased;
            _ = stop.cancelled() => {
                let _ = cancel_query().await;
                Err(Error::Cancelled)
            }
            result = tokio::time::timeout(QUERY_TIMEOUT, run) => {
                match result {
                    Ok(Ok(result)) if result.truncated => {
                        let _ = cancel_query().await;
                        Ok(result)
                    }
                    Ok(result) => result,
                    Err(_) => {
                        let _ = cancel_query().await;
                        Err(Error::Timeout)
                    }
                }
            }
        }
    }
}

fn statement(operation: DataOperation) -> Result<(String, Vec<String>, usize), Error> {
    Ok(match operation {
        DataOperation::Objects => (OBJECTS.into(), vec![], ROWS),
        DataOperation::Columns { object } => {
            let [schema, name] = object_parts(&object)?;
            (COLUMNS.into(), vec![schema, name], ROWS)
        }
        DataOperation::Preview { object } => {
            let [schema, name] = object_parts(&object)?;
            let quote = |part: &str| format!("\"{}\"", part.replace('"', "\"\""));
            (
                format!(
                    "SELECT * FROM {}.{} LIMIT {}",
                    quote(&schema),
                    quote(&name),
                    PREVIEW_ROWS + 1
                ),
                vec![],
                PREVIEW_ROWS,
            )
        }
        DataOperation::Query { sql } => {
            super::sql::validate_select(&sql, &PostgreSqlDialect {}, Error::PostgresRejected)?;
            (sql, vec![], ROWS)
        }
    })
}

fn object_parts(input: &str) -> Result<[String; 2], Error> {
    let parts = sql::qualified_name(input, &PostgreSqlDialect {})?;
    if parts.iter().any(|part| part.value.len() > 63) {
        return Err(Error::InvalidRequest);
    }
    Ok(parts.map(|part| {
        if part.quote_style.is_none() {
            part.value.to_ascii_lowercase()
        } else {
            part.value
        }
    }))
}

async fn collect(
    client: &mut Client,
    sql: &str,
    params: &[String],
    limit: usize,
    started: Instant,
) -> Result<DataResult, Error> {
    let transaction = client
        .build_transaction()
        .read_only(true)
        .start()
        .await
        .map_err(query_error)?;
    transaction
        .batch_execute("SET LOCAL statement_timeout = '5s'")
        .await
        .map_err(query_error)?;
    let statement = transaction.prepare(sql).await.map_err(query_error)?;
    if statement.columns().is_empty()
        || statement.columns().len() > 64
        || statement.params().len() != params.len()
    {
        return Err(Error::PostgresRejected);
    }
    let columns: Vec<String> = statement
        .columns()
        .iter()
        .map(|c| c.name().into())
        .collect();
    let mut budget = (BYTES - 1024)
        .checked_sub(json_len(&columns)?)
        .ok_or(Error::PostgresRejected)?;
    let mut rows = vec![];
    let mut truncated = false;
    let params = params.iter().map(|param| param as &(dyn ToSql + Sync));
    let mut stream = pin!(
        transaction
            .query_raw(&statement, params)
            .await
            .map_err(query_error)?
    );
    while let Some(row) = stream.try_next().await.map_err(query_error)? {
        let Some(cells) = (if rows.len() == limit {
            None
        } else {
            decode_row(&row)?
        }) else {
            truncated = true;
            break;
        };
        let Some(remaining) = budget.checked_sub(json_len(&cells)? + 1) else {
            truncated = true;
            break;
        };
        budget = remaining;
        rows.push(cells);
    }
    // The session is dedicated to this run. Closing it also rolls back the read-only transaction.
    Ok(DataResult {
        columns,
        rows,
        truncated,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

fn query_error(error: tokio_postgres::Error) -> Error {
    if error.code() == Some(&SqlState::QUERY_CANCELED) {
        Error::Timeout
    } else {
        Error::PostgresRejected
    }
}

fn json_len(value: &impl serde::Serialize) -> Result<usize, Error> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| Error::PostgresRejected)
}

struct WireValue<'a>(&'a [u8]);

impl<'a> FromSql<'a> for WireValue<'a> {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(raw))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

fn decode_row(row: &Row) -> Result<Option<Vec<Value>>, Error> {
    let mut cells = Vec::with_capacity(row.len());
    for (index, column) in row.columns().iter().enumerate() {
        let Some(WireValue(raw)) = row.try_get(index).map_err(query_error)? else {
            cells.push(Value::Null);
            continue;
        };
        if raw.len() > CELL_BYTES {
            return Ok(None);
        }
        let cell = match *column.type_() {
            Type::BOOL => json!(row.try_get::<_, bool>(index).map_err(query_error)?),
            Type::INT2 => json!(row.try_get::<_, i16>(index).map_err(query_error)?),
            Type::INT4 => json!(row.try_get::<_, i32>(index).map_err(query_error)?),
            Type::INT8 => json!(row.try_get::<_, i64>(index).map_err(query_error)?),
            Type::OID => json!(row.try_get::<_, u32>(index).map_err(query_error)?),
            Type::FLOAT4 => float(f64::from(
                row.try_get::<_, f32>(index).map_err(query_error)?,
            )),
            Type::FLOAT8 => float(row.try_get::<_, f64>(index).map_err(query_error)?),
            Type::NUMERIC => json!(numeric(raw).ok_or(Error::PostgresRejected)?),
            Type::BYTEA => json!({"blob_bytes": raw.len()}),
            Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
                json!(row.try_get::<_, &str>(index).map_err(query_error)?)
            }
            Type::UUID => json!(
                row.try_get::<_, Uuid>(index)
                    .map_err(query_error)?
                    .to_string()
            ),
            Type::JSON | Type::JSONB => row.try_get::<_, Value>(index).map_err(query_error)?,
            Type::DATE => json!(
                row.try_get::<_, NaiveDate>(index)
                    .map_err(query_error)?
                    .to_string()
            ),
            Type::TIME => json!(
                row.try_get::<_, NaiveTime>(index)
                    .map_err(query_error)?
                    .to_string()
            ),
            Type::TIMESTAMP => json!(
                row.try_get::<_, NaiveDateTime>(index)
                    .map_err(query_error)?
            ),
            Type::TIMESTAMPTZ => json!(
                row.try_get::<_, DateTime<Utc>>(index)
                    .map_err(query_error)?
            ),
            _ if matches!(column.type_().kind(), Kind::Enum(_)) => {
                json!(std::str::from_utf8(raw).map_err(|_| Error::PostgresRejected)?)
            }
            _ => return Err(Error::PostgresRejected),
        };
        cells.push(cell);
    }
    Ok(Some(cells))
}

fn float(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or_else(|| Value::String(value.to_string()))
}

/// PostgreSQL's binary numeric stores groups of four decimal digits. Preserve
/// the declared scale and precision instead of routing through a float.
fn numeric(raw: &[u8]) -> Option<String> {
    let (words, remainder) = raw.as_chunks::<2>();
    let mut words = words.iter().copied().map(u16::from_be_bytes);
    let count = usize::from(words.next()?);
    let weight = i32::from(words.next()? as i16);
    let sign = match words.next()? {
        0x0000 => "",
        0x4000 => "-",
        0xc000 => return Some("NaN".into()),
        0xd000 => return Some("Infinity".into()),
        0xf000 => return Some("-Infinity".into()),
        _ => return None,
    };
    let scale = usize::from(words.next()?);
    if !remainder.is_empty() || words.len() != count || scale > 0x3fff {
        return None;
    }
    let digits: Vec<u16> = words.collect();
    if digits.iter().any(|&digit| digit >= 10_000) {
        return None;
    }
    let digit = |exponent| {
        usize::try_from(weight - exponent)
            .ok()
            .and_then(|i| digits.get(i))
            .copied()
            .unwrap_or(0)
    };
    let mut text = String::from(sign);
    write!(text, "{}", digit(weight.max(0))).ok()?;
    for exponent in (0..weight).rev() {
        write!(text, "{:04}", digit(exponent)).ok()?;
    }
    if scale > 0 {
        text.push('.');
        let end = text.len() + scale;
        for group in 1..=scale.div_ceil(4) {
            write!(text, "{:04}", digit(-(group as i32))).ok()?;
        }
        text.truncate(end);
    }
    Some(text)
}

#[cfg(test)]
#[path = "postgres_tests.rs"]
mod tests;
