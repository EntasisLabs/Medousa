use std::ffi::CString;
use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Instant;

use medousa_types::data::{DataOperation, DataResult};
use rusqlite::{
    Connection, OpenFlags, PrepFlags,
    config::DbConfig,
    hooks::{AuthAction, AuthContext, Authorization},
    limits::Limit,
    types::ValueRef,
};
use serde_json::{Value, json};

use super::{Error, check_stop};

const ROWS: usize = 200;
const PREVIEW_ROWS: usize = 20;
const BYTES: usize = 256 * 1024;
const SQL_BYTES: usize = 8 * 1024;

pub(super) fn run(
    path: &Path,
    operation: DataOperation,
    stop: Arc<AtomicBool>,
    started: Instant,
) -> Result<DataResult, Error> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(reject)?;
    db.busy_timeout(std::time::Duration::ZERO).map_err(reject)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(reject)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(reject)?;
    db.pragma_update(None, "query_only", true).map_err(reject)?;
    db.pragma_update(None, "temp_store", "MEMORY")
        .map_err(reject)?;
    for (limit, ceiling) in [
        (Limit::SQLITE_LIMIT_LENGTH, 64 * 1024),
        (Limit::SQLITE_LIMIT_SQL_LENGTH, SQL_BYTES as i32),
        (Limit::SQLITE_LIMIT_COLUMN, 64),
        (Limit::SQLITE_LIMIT_EXPR_DEPTH, 64),
        (Limit::SQLITE_LIMIT_COMPOUND_SELECT, 16),
        (Limit::SQLITE_LIMIT_VDBE_OP, 25_000),
        (Limit::SQLITE_LIMIT_ATTACHED, 0),
    ] {
        db.set_limit(limit, ceiling);
    }
    let progress_stop = stop.clone();
    db.progress_handler(
        1000,
        Some(move || check_stop(&progress_stop, started).is_err()),
    );
    db.authorizer(Some(authorize));
    let describe = matches!(operation, DataOperation::Columns { .. });
    let (sql, row_limit) = match operation {
        DataOperation::Objects => ("SELECT name, type FROM main.sqlite_schema WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name".into(), ROWS),
        DataOperation::Columns { object } | DataOperation::Preview { object } => {
            if object.is_empty() || object.len() > 512 || object.contains('\0') { return Err(Error::InvalidRequest); }
            let sql = format!("SELECT * FROM main.\"{}\"", object.replace('"', "\"\""));
            (sql, PREVIEW_ROWS)
        }
        DataOperation::Query { sql } => { single_statement(&sql)?; (sql, ROWS) }
    };
    let mut stmt = db
        .prepare_with_flags(&sql, PrepFlags::SQLITE_PREPARE_NO_VTAB)
        .map_err(reject)?;
    if !stmt.readonly()
        || stmt.column_count() == 0
        || stmt.parameter_count() != 0
        || stmt.is_explain() != 0
    {
        return Err(Error::Rejected);
    }
    let mut result = DataResult {
        columns: Vec::new(),
        rows: Vec::new(),
        truncated: false,
        elapsed_ms: 0,
    };
    if describe {
        result.columns = vec!["name".into(), "declared_type".into()];
        for column in stmt.columns() {
            result
                .rows
                .push(vec![json!(column.name()), json!(column.decl_type())]);
        }
        if serde_json::to_vec(&result.rows)
            .map_err(|_| Error::Rejected)?
            .len()
            > BYTES - 1024
        {
            return Err(Error::Rejected);
        }
    } else {
        result.columns = stmt.column_names().into_iter().map(str::to_owned).collect();
        let mut budget = (BYTES - 1024)
            .checked_sub(
                serde_json::to_vec(&result.columns)
                    .map_err(|_| Error::Rejected)?
                    .len(),
            )
            .ok_or(Error::Rejected)?;
        let count = result.columns.len();
        let mut rows = stmt.query([]).map_err(reject)?;
        while let Some(row) = rows.next().map_err(reject)? {
            check_stop(&stop, started)?;
            if result.rows.len() == row_limit {
                result.truncated = true;
                break;
            }
            let mut values = Vec::with_capacity(count);
            for index in 0..count {
                values.push(match row.get_ref(index).map_err(reject)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(value) => json!(value),
                    ValueRef::Real(value) => json!(value),
                    ValueRef::Text(value) => json!(String::from_utf8_lossy(value)),
                    ValueRef::Blob(value) => json!({"blob_bytes": value.len()}),
                });
            }
            let bytes = serde_json::to_vec(&values)
                .map_err(|_| Error::Rejected)?
                .len()
                + 1;
            if bytes > budget {
                result.truncated = true;
                break;
            }
            budget -= bytes;
            result.rows.push(values);
        }
    }
    result.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(result)
}

fn reject(_: rusqlite::Error) -> Error {
    Error::Rejected
}

fn single_statement(sql: &str) -> Result<(), Error> {
    if sql.trim().is_empty() || sql.len() > SQL_BYTES || sql.contains('\0') {
        return Err(Error::InvalidRequest);
    }
    // Use SQLite's tokenizer for statement boundaries. Narrowly accept only
    // whitespace after a terminator; the authorizer separately controls what
    // the single prepared statement may do.
    for (semicolon, _) in sql.match_indices(';') {
        let prefix = CString::new(&sql[..=semicolon]).map_err(|_| Error::InvalidRequest)?;
        // sqlite3_complete only reads this valid NUL-terminated prefix.
        if unsafe { rusqlite::ffi::sqlite3_complete(prefix.as_ptr()) } != 0 {
            return if sql[semicolon + 1..].trim().is_empty() {
                Ok(())
            } else {
                Err(Error::InvalidRequest)
            };
        }
    }
    Ok(())
}

fn authorize(context: AuthContext<'_>) -> Authorization {
    match context.action {
        AuthAction::Select | AuthAction::Recursive => Authorization::Allow,
        AuthAction::Read { column_name, .. }
            if context.database_name == Some("main")
                || (context.database_name.is_none() && column_name.is_empty()) =>
        {
            Authorization::Allow
        }
        AuthAction::Function { function_name }
            if matches!(
                function_name.to_ascii_lowercase().as_str(),
                "count"
                    | "sum"
                    | "total"
                    | "avg"
                    | "min"
                    | "max"
                    | "round"
                    | "abs"
                    | "coalesce"
                    | "ifnull"
                    | "nullif"
                    | "date"
                    | "datetime"
                    | "strftime"
                    | "julianday"
                    | "unixepoch"
                    | "substr"
                    | "length"
                    | "lower"
                    | "upper"
                    | "trim"
                    | "like"
                    | "glob"
                    | "typeof"
            ) =>
        {
            Authorization::Allow
        }
        _ => Authorization::Deny,
    }
}
