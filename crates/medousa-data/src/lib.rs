//! Workshop-owned connections and bounded read-only database operations.
mod analytics;
mod postgres;
mod sql;
mod sql_server;
mod sqlite;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use medousa_types::data::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEADLINE: Duration = Duration::from_secs(2);
const MAX_CONNECTIONS: usize = 8;
const ROWS: usize = 200;
const PREVIEW_ROWS: usize = 20;
const BYTES: usize = 256 * 1024;
const SQL_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Denied,
    Missing,
    Busy,
    InvalidFixture,
    FixtureChanged,
    InvalidRequest,
    Cancelled,
    Timeout,
    Rejected,
    SqlServerConnect,
    SqlServerTls,
    SqlServerRejected,
    PostgresConnect,
    PostgresRejected,
    Unsupported,
    Unavailable,
}

/// Identity is constructed at the host boundary, never deserialized from tool inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    Owner,
    Agent(medousa_types::BotId),
}

#[derive(Clone, Default)]
pub struct Workbench(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    profiles: Vec<Arc<Profile>>,
    active: Option<Active>,
    grant: Option<DataAgentGrant>,
    saved: Option<DataSavedQuery>,
    registering: bool,
}

struct Profile {
    public: DataConnection,
    backend: Backend,
}

/// Only the workbench sees connection ownership, grants, and run reservations.
/// Each backend implements the operations it can perform with read-only access.
enum Backend {
    Sqlite(sqlite::Fixture),
    SqlServer(sql_server::Connection),
    Postgres(postgres::Connection),
}

struct Active {
    caller: Caller,
    id: Uuid,
    connection_id: String,
    stopped: CancellationToken,
}

impl State {
    fn authorize_result(&self, caller: &Caller, id: &str) -> Result<Arc<Profile>, Error> {
        let profile = self.authorize(caller, id)?;
        if matches!(caller, Caller::Agent(_))
            && !self.grant.as_ref().is_some_and(|g| g.result_context)
        {
            return Err(Error::Denied);
        }
        Ok(profile)
    }

    fn allowed(&self, caller: &Caller, id: &str) -> bool {
        match caller {
            Caller::Owner => true,
            Caller::Agent(bot) => self.grant.as_ref().is_some_and(|grant| {
                &grant.bot_id == bot && grant.query && grant.connection_id == id
            }),
        }
    }

    fn authorize(&self, caller: &Caller, id: &str) -> Result<Arc<Profile>, Error> {
        if !self.allowed(caller, id) {
            return Err(Error::Denied);
        }
        self.profiles
            .iter()
            .find(|p| p.public.id == id)
            .cloned()
            .ok_or(Error::Missing)
    }
}

impl Workbench {
    pub fn list(&self, caller: &Caller) -> Result<DataConnections, Error> {
        let state = self.0.lock().map_err(|_| Error::Unavailable)?;
        let connections: Vec<_> = state
            .profiles
            .iter()
            .filter(|profile| state.allowed(caller, &profile.public.id))
            .map(|profile| profile.public.clone())
            .collect();
        if matches!(caller, Caller::Agent(_)) && connections.is_empty() {
            return Err(Error::Denied);
        }
        Ok(DataConnections { connections })
    }

    pub async fn register(
        &self,
        caller: &Caller,
        request: DataRegisterRequest,
    ) -> Result<DataConnection, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let label = validate_label(&request.label)?;
        if request.path.len() > 4096 {
            return Err(Error::InvalidRequest);
        }
        let reservation = self.reserve_registration(Some(DataDialect::Sqlite))?;
        let workbench = self.clone();
        tokio::task::spawn_blocking(move || {
            let _reservation = reservation;
            let fixture = sqlite::Fixture::new(PathBuf::from(request.path))?;
            workbench.add_profile(label, Backend::Sqlite(fixture))
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }

    pub async fn register_sql_server(
        &self,
        caller: &Caller,
        request: DataSqlServerRegisterRequest,
    ) -> Result<DataConnection, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let label = validate_label(&request.label)?;
        let connection = sql_server::Connection::new(request)?;
        let _reservation = self.reserve_registration(None)?;
        connection.probe().await?;
        self.add_profile(label, Backend::SqlServer(connection))
    }

    pub async fn register_postgres(
        &self,
        caller: &Caller,
        request: DataPostgresRegisterRequest,
    ) -> Result<DataConnection, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let label = validate_label(&request.label)?;
        let connection = postgres::Connection::new(request)?;
        let _reservation = self.reserve_registration(None)?;
        connection.probe().await?;
        self.add_profile(label, Backend::Postgres(connection))
    }

    fn reserve_registration(&self, unique: Option<DataDialect>) -> Result<Registration, Error> {
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        if state.registering
            || state.active.is_some()
            || state.profiles.len() >= MAX_CONNECTIONS
            || unique
                .is_some_and(|dialect| state.profiles.iter().any(|p| p.public.dialect == dialect))
        {
            return Err(Error::Busy);
        }
        state.registering = true;
        Ok(Registration(self.clone()))
    }

    fn add_profile(&self, label: String, backend: Backend) -> Result<DataConnection, Error> {
        let dialect = match &backend {
            Backend::Sqlite(_) => DataDialect::Sqlite,
            Backend::SqlServer(_) => DataDialect::SqlServer,
            Backend::Postgres(_) => DataDialect::Postgresql,
        };
        let public = DataConnection {
            id: Uuid::new_v4().to_string(),
            label,
            dialect,
        };
        self.0
            .lock()
            .map_err(|_| Error::Unavailable)?
            .profiles
            .push(Arc::new(Profile {
                public: public.clone(),
                backend,
            }));
        Ok(public)
    }

    pub fn revoke(&self, caller: &Caller, id: &str) -> Result<DataChanged, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        state.authorize(caller, id)?;
        state.grant.take_if(|grant| grant.connection_id == id);
        state.saved.take_if(|saved| saved.connection_id == id);
        if let Some(active) = &state.active
            && active.connection_id == id
        {
            active.stopped.cancel();
        }
        state.profiles.retain(|p| p.public.id != id);
        Ok(DataChanged { changed: true })
    }

    pub fn set_agent_grant(
        &self,
        caller: &Caller,
        grant: DataAgentGrant,
    ) -> Result<DataChanged, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        state.authorize(caller, &grant.connection_id)?.fixture()?;
        let clearing = !grant.query && !grant.result_context;
        if clearing
            && !state
                .grant
                .as_ref()
                .is_some_and(|current| current.bot_id == grant.bot_id)
        {
            return Ok(DataChanged { changed: false });
        }
        if let Some(active) = &state.active
            && let Caller::Agent(bot) = &active.caller
            && (bot != &grant.bot_id || !grant.query || !grant.result_context)
        {
            active.stopped.cancel();
        }
        // One admitted Bot in this preview. Replacing it removes both prior grants.
        state.grant = (!clearing).then_some(grant);
        Ok(DataChanged { changed: true })
    }

    pub async fn run(&self, caller: &Caller, request: DataRunRequest) -> Result<DataResult, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        self.execute(caller, request, None)
            .await
            .map(|(result, _)| result)
    }

    async fn execute(
        &self,
        caller: &Caller,
        request: DataRunRequest,
        saved: Option<&DataSavedQuery>,
    ) -> Result<(DataResult, Option<String>), Error> {
        let run_id = parse_id(&request.run_id)?;
        let (profile, stopped) = {
            let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
            let profile = state.authorize_result(caller, &request.connection_id)?;
            if saved.is_some_and(|reference| state.saved.as_ref() != Some(reference)) {
                return Err(Error::Missing);
            }
            if state.active.is_some() || state.registering {
                return Err(Error::Busy);
            }
            let stopped = CancellationToken::new();
            state.active = Some(Active {
                caller: caller.clone(),
                id: run_id,
                connection_id: request.connection_id.clone(),
                stopped: stopped.clone(),
            });
            (profile, stopped)
        };
        let workbench = self.clone();
        let caller = caller.clone();
        // Keep the slot until the backend has finished cancellation and cleanup,
        // including when the requesting future is dropped.
        let _cancel_on_drop = stopped.clone().drop_guard();
        let reservation = Execution(workbench.clone());
        tokio::spawn(async move {
            let _reservation = reservation;
            let snapshot = profile.fixture().ok().map(|f| f.snapshot_id.clone());
            let result = profile
                .run_read_only(request.operation, stopped.clone())
                .await;
            let state = workbench.0.lock().map_err(|_| Error::Unavailable)?;
            state.authorize_result(&caller, &request.connection_id)?;
            if stopped.is_cancelled() {
                return Err(Error::Cancelled);
            }
            result.map(|result| (result, snapshot))
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }

    pub fn cancel(
        &self,
        caller: &Caller,
        request: DataCancelRequest,
    ) -> Result<DataChanged, Error> {
        let run_id = parse_id(&request.run_id)?;
        let state = self.0.lock().map_err(|_| Error::Unavailable)?;
        state.authorize(caller, &request.connection_id)?;
        let active = state.active.as_ref().filter(|a| {
            &a.caller == caller && a.id == run_id && a.connection_id == request.connection_id
        });
        if let Some(active) = active {
            active.stopped.cancel();
        }
        Ok(DataChanged {
            changed: active.is_some(),
        })
    }
}

struct Registration(Workbench);
impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut s) = (self.0).0.lock() {
            s.registering = false;
        }
    }
}
struct Execution(Workbench);
impl Drop for Execution {
    fn drop(&mut self) {
        if let Ok(mut s) = (self.0).0.lock() {
            s.active = None;
        }
    }
}
fn validate_label(label: &str) -> Result<String, Error> {
    let label = label.trim();
    if label.is_empty() || label.len() > 100 || label.chars().any(char::is_control) {
        return Err(Error::InvalidRequest);
    }
    Ok(label.to_owned())
}

fn parse_id(input: &str) -> Result<Uuid, Error> {
    Uuid::parse_str(input).map_err(|_| Error::InvalidRequest)
}

fn check_stop(stopped: &CancellationToken, started: Instant) -> Result<(), Error> {
    if stopped.is_cancelled() {
        Err(Error::Cancelled)
    } else if started.elapsed() >= DEADLINE {
        Err(Error::Timeout)
    } else {
        Ok(())
    }
}

impl Profile {
    fn fixture(&self) -> Result<&sqlite::Fixture, Error> {
        match &self.backend {
            Backend::Sqlite(fixture) => Ok(fixture),
            Backend::SqlServer(_) | Backend::Postgres(_) => Err(Error::Unsupported),
        }
    }

    async fn run_read_only(
        self: Arc<Self>,
        operation: DataOperation,
        stop: CancellationToken,
    ) -> Result<DataResult, Error> {
        match &self.backend {
            Backend::Sqlite(_) => {
                let started = Instant::now();
                tokio::task::spawn_blocking(move || {
                    self.fixture()?.run_read_only(operation, stop, started)
                })
                .await
                .map_err(|_| Error::Unavailable)?
            }
            Backend::SqlServer(connection) => connection.run_read_only(operation, stop).await,
            Backend::Postgres(connection) => connection.run_read_only(operation, stop).await,
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
