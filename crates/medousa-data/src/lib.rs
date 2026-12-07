//! A single workshop-owned profile for a closed, disposable SQLite fixture.
//! Source paths never enter SQL or go to a caller other than registration.
mod analytics;
mod sqlite;

use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime};

use medousa_store::store_root::{StorePath, StoreRoot};
use medousa_types::data::*;
use tempfile::{NamedTempFile, TempDir};
use uuid::Uuid;

const MAX_FIXTURE: u64 = 8 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(2);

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
    profile: Option<Arc<Profile>>,
    active: Option<Active>,
    grant: Option<DataAgentGrant>,
    saved: Option<DataSavedQuery>,
    registering: bool,
}

struct Profile {
    public: DataConnection,
    source: PathBuf,
    stamp: Stamp,
    snapshot: NamedTempFile,
    snapshot_id: String,
    _directory: TempDir,
}

struct Active {
    caller: Caller,
    id: Uuid,
    stopped: Arc<AtomicBool>,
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

    fn authorized(&self, caller: &Caller) -> bool {
        match caller {
            Caller::Owner => true,
            Caller::Agent(bot) => self.grant.as_ref().is_some_and(|grant| {
                &grant.bot_id == bot
                    && grant.query
                    && self
                        .profile
                        .as_ref()
                        .is_some_and(|p| p.public.id == grant.connection_id)
            }),
        }
    }

    fn authorize(&self, caller: &Caller, id: &str) -> Result<Arc<Profile>, Error> {
        if !self.authorized(caller) {
            return Err(Error::Denied);
        }
        self.profile
            .as_ref()
            .filter(|p| p.public.id == id)
            .cloned()
            .ok_or(Error::Missing)
    }
}

impl Workbench {
    pub fn list(&self, caller: &Caller) -> Result<DataConnections, Error> {
        let state = self.0.lock().map_err(|_| Error::Unavailable)?;
        if !state.authorized(caller) {
            return Err(Error::Denied);
        }
        Ok(DataConnections {
            connections: state.profile.iter().map(|p| p.public.clone()).collect(),
        })
    }

    pub async fn register(
        &self,
        caller: &Caller,
        request: DataRegisterRequest,
    ) -> Result<DataConnection, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let label = request.label.trim().to_owned();
        if label.is_empty()
            || label.len() > 100
            || label.chars().any(char::is_control)
            || request.path.len() > 4096
        {
            return Err(Error::InvalidRequest);
        }
        {
            let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
            if state.registering || state.active.is_some() || state.profile.is_some() {
                return Err(Error::Busy);
            }
            state.registering = true;
        }
        let workbench = self.clone();
        tokio::task::spawn_blocking(move || {
            let _reservation = Registration(workbench.clone());
            let profile = Profile::new(label, PathBuf::from(request.path))?;
            let public = profile.public.clone();
            workbench.0.lock().map_err(|_| Error::Unavailable)?.profile = Some(Arc::new(profile));
            Ok(public)
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }

    pub fn revoke(&self, caller: &Caller, id: &str) -> Result<DataChanged, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        state.authorize(caller, id)?;
        state.grant = None;
        state.saved = None;
        if let Some(active) = &state.active {
            active.stopped.store(true, Ordering::Relaxed);
        }
        state.profile = None;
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
        state.authorize(caller, &grant.connection_id)?;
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
            active.stopped.store(true, Ordering::Relaxed);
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
    ) -> Result<(DataResult, String), Error> {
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
            let stopped = Arc::new(AtomicBool::new(false));
            state.active = Some(Active {
                caller: caller.clone(),
                id: run_id,
                stopped: stopped.clone(),
            });
            (profile, stopped)
        };
        let started = Instant::now();
        let workbench = self.clone();
        let caller = caller.clone();
        // If the HTTP request/agent future goes away, signal cancellation, but
        // only the worker releases the slot, after SQLite and the profile drop.
        let _cancel_on_drop = CancelOnDrop(stopped.clone());
        tokio::task::spawn_blocking(move || {
            let _reservation = Execution(workbench.clone());
            let profile = profile;
            let result = (|| {
                check_stop(&stopped, started)?;
                profile.revalidate()?;
                sqlite::run(
                    profile.snapshot.path(),
                    request.operation,
                    stopped.clone(),
                    started,
                )
            })();
            let state = workbench.0.lock().map_err(|_| Error::Unavailable)?;
            state.authorize_result(&caller, &request.connection_id)?;
            check_stop(&stopped, started)?;
            result.map(|result| (result, profile.snapshot_id.clone()))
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
        let active = state
            .active
            .as_ref()
            .filter(|a| &a.caller == caller && a.id == run_id);
        if let Some(active) = active {
            active.stopped.store(true, Ordering::Relaxed);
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
struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn parse_id(input: &str) -> Result<Uuid, Error> {
    Uuid::parse_str(input).map_err(|_| Error::InvalidRequest)
}

fn check_stop(stopped: &AtomicBool, started: Instant) -> Result<(), Error> {
    if stopped.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else if started.elapsed() >= DEADLINE {
        Err(Error::Timeout)
    } else {
        Ok(())
    }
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

impl Profile {
    fn new(label: String, source: PathBuf) -> Result<Self, Error> {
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
            public: DataConnection {
                id: Uuid::new_v4().to_string(),
                label,
                dialect: DataDialect::Sqlite,
            },
            source,
            stamp,
            snapshot,
            snapshot_id: Uuid::new_v4().to_string(),
            _directory: directory,
        };
        profile.revalidate()?;
        sqlite::run(
            profile.snapshot.path(),
            DataOperation::Objects,
            Arc::new(AtomicBool::new(false)),
            Instant::now(),
        )
        .map_err(|_| Error::InvalidFixture)?;
        Ok(profile)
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

#[cfg(all(test, unix))]
mod tests;
