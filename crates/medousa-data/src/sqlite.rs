use std::ffi::CString;
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use medousa_store::store_root::{StorePath, StoreRoot};
use medousa_types::data::{DataOperation, DataResult};
use rusqlite::{
    Connection, OpenFlags, PrepFlags,
    config::DbConfig,
    hooks::{AuthAction, AuthContext, Authorization},
    limits::Limit,
    types::ValueRef,
};
use serde_json::{Value, json};
use tempfile::{NamedTempFile, TempDir};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{BYTES, Error, PREVIEW_ROWS, ROWS, SQL_BYTES, check_stop};

const MAX_FIXTURE: u64 = 8 * 1024 * 1024;

pub(super) struct Fixture {
    source: PathBuf,
    stamp: Stamp,
    pub(super) snapshot: NamedTempFile,
    pub(super) snapshot_id: String,
    _directory: TempDir,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl Stamp {
    fn read(file: &File) -> Result<Self, Error> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta: Metadata = file.metadata().map_err(|_| Error::InvalidFixture)?;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified().map_err(|_| Error::InvalidFixture)?,
            #[cfg(unix)]
            device: meta.dev(),
            #[cfg(unix)]
            inode: meta.ino(),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

impl Fixture {
    pub(super) fn new(source: PathBuf) -> Result<Self, Error> {
        // This slice only enables source registration where file identity can
        // be checked through the open handle with stable std APIs.
        if !cfg!(unix) {
            return Err(Error::Unavailable);
        }
        let file = open_source(&source)?;
        let stamp = Stamp::read(&file)?;
        if !(100..=MAX_FIXTURE).contains(&stamp.len) {
            return Err(Error::InvalidFixture);
        }
        let mut bytes = Vec::new();
        (&file)
            .take(MAX_FIXTURE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::InvalidFixture)?;
        // Require rollback-mode header, not a WAL database missing its WAL.
        if bytes.len() as u64 != stamp.len
            || !bytes.starts_with(b"SQLite format 3\0")
            || bytes[18..20] != [1, 1]
            || Stamp::read(&file)? != stamp
        {
            return Err(Error::InvalidFixture);
        }
        let temp_root = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| Error::Unavailable)?;
        let directory = tempfile::tempdir_in(temp_root).map_err(|_| Error::Unavailable)?;
        let mut snapshot =
            NamedTempFile::new_in(directory.path()).map_err(|_| Error::Unavailable)?;
        snapshot.write_all(&bytes).map_err(|_| Error::Unavailable)?;
        let profile = Self {
            source,
            stamp,
            snapshot,
            snapshot_id: Uuid::new_v4().to_string(),
            _directory: directory,
        };
        profile.revalidate()?;
        run(
            profile.snapshot.path(),
            DataOperation::Objects,
            CancellationToken::new(),
            Instant::now(),
        )
        .map_err(|_| Error::InvalidFixture)?;
        Ok(profile)
    }

    pub(super) fn reload(&self) -> Result<Self, Error> {
        let next = Self::new(self.source.clone())?;
        #[cfg(unix)]
        if (self.stamp.device, self.stamp.inode) != (next.stamp.device, next.stamp.inode) {
            return Err(Error::FixtureChanged);
        }
        Ok(next)
    }

    pub(super) fn run_read_only(
        &self,
        operation: DataOperation,
        stop: CancellationToken,
        started: Instant,
    ) -> Result<DataResult, Error> {
        check_stop(&stop, started)?;
        self.revalidate()?;
        let result = run(self.snapshot.path(), operation, stop.clone(), started);
        check_stop(&stop, started)?;
        result
    }

    fn revalidate(&self) -> Result<(), Error> {
        let current = open_source(&self.source)
            .and_then(|f| Stamp::read(&f))
            .map_err(|_| Error::FixtureChanged)?;
        if current != self.stamp {
            return Err(Error::FixtureChanged);
        }
        Ok(())
    }
}

fn open_source(path: &Path) -> Result<File, Error> {
    let parent = path.parent().ok_or(Error::InvalidFixture)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::InvalidFixture)?;
    let root = StoreRoot::open_nofollow(parent).map_err(|_| Error::InvalidFixture)?;
    let leaf = StorePath::parse(name).map_err(|_| Error::InvalidFixture)?;
    for suffix in ["-journal", "-wal", "-shm"] {
        let sidecar =
            StorePath::parse(&format!("{name}{suffix}")).map_err(|_| Error::InvalidFixture)?;
        match root.metadata(&sidecar) {
            Err(error) if error.is_not_found() => {}
            _ => return Err(Error::InvalidFixture),
        }
    }
    root.open_regular_read_file(&leaf)
        .map_err(|_| Error::InvalidFixture)
}

fn run(
    path: &Path,
    operation: DataOperation,
    stop: CancellationToken,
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
