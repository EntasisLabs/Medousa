//! v2 storage. The small domain header is the atomic cutover from v1. An
//! older daemon rejects its schema. All subsequent publications are database
//! transactions on a file opened through the same confined directory handle.
use super::*;
use medousa_store::TransactionFaultPoint;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction};
use serde::de::DeserializeOwned;
use std::sync::{Mutex, Weak};

pub(super) const VERSION: u16 = 2;
pub(super) type DatabaseCache = Arc<Mutex<BTreeMap<String, Weak<Database>>>>;
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("domain");
const HISTORY: TableDefinition<u64, &[u8]> = TableDefinition::new("commands_by_revision");
const IDS: TableDefinition<&str, u64> = TableDefinition::new("command_ids");
const CLAIMS: TableDefinition<(&str, &str), u64> = TableDefinition::new("provider_claims");

#[derive(Serialize, Deserialize)]
pub(super) struct Header {
    pub schema_version: u16,
    pub domain: UserDomainRef,
}

#[derive(Debug)]
pub(super) struct Journal {
    read: redb::ReadTransaction,
    db: Arc<Database>,
}

pub(super) fn corrupt(message: impl ToString) -> PersistenceError {
    error(PersistenceErrorKind::Corruption, message.to_string())
}

fn db_error(e: impl Into<redb::Error>) -> PersistenceError {
    let e = e.into();
    let kind = match &e {
        redb::Error::DatabaseAlreadyOpen => PersistenceErrorKind::Overloaded,
        redb::Error::Corrupted(_) | redb::Error::TableDoesNotExist(_) => {
            PersistenceErrorKind::Corruption
        }
        redb::Error::Io(io) if io.kind() == std::io::ErrorKind::Interrupted => {
            PersistenceErrorKind::RetryableIo
        }
        _ => PersistenceErrorKind::PermanentIo,
    };
    error(kind, format!("work registry: {e}"))
}

pub(super) fn decode<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(corrupt)
}

fn encode(row: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(row).map_err(|e| error(PersistenceErrorKind::Serialization, e.to_string()))
}

// All current records have a revision. Mutations stamp every row they touch,
// including ancestors charged by a budget change. History rows are immutable.
macro_rules! current_tables {
    ($visit:ident) => {
        $visit!(resources);
        $visit!(relationships);
        $visit!(work_units);
        $visit!(reservations);
        $visit!(subscriptions);
        $visit!(provider_requests);
        $visit!(provider_dispatches);
        $visit!(coordinator_wakes);
    };
}

impl WorkGraphStore {
    /// Read current units only. Completed command history and provider payloads
    /// are irrelevant to the session list. V1 snapshots remain readable.
    pub fn session_states(
        &self,
        domain: &UserDomainRef,
        ids: &std::collections::HashSet<String>,
    ) -> Result<BTreeMap<String, WorkUnitState>> {
        let snapshot = self.read_state(domain, false)?;
        let mut latest = BTreeMap::new();
        let mut observe = |unit: &WorkUnit| {
            for session in unit.origin.iter().chain(&unit.conversations) {
                let id = session.session_id.as_str();
                if session.authority_id != domain.authority_id || !ids.contains(id) {
                    continue;
                }
                let key = (
                    !unit.state.is_terminal(),
                    unit.updated_at,
                    unit.work_unit_id.clone(),
                );
                let current = latest
                    .entry(id.to_owned())
                    .or_insert_with(|| (key.clone(), unit.state));
                if key > current.0 {
                    *current = (key, unit.state);
                }
            }
        };
        if let Some(journal) = &snapshot.journal {
            let table = journal
                .read
                .open_table(TableDefinition::<&str, &[u8]>::new("work_units"))
                .map_err(db_error)?;
            for row in table.iter().map_err(db_error)? {
                observe(&decode(row.map_err(db_error)?.1.value())?);
            }
        } else {
            for unit in snapshot.work_units.values() {
                observe(unit);
            }
        }
        Ok(latest
            .into_iter()
            .map(|(id, (_, state))| (id, state))
            .collect())
    }

    fn database(&self, domain: &UserDomainRef, create: bool) -> Result<Arc<Database>> {
        let path = Self::path(domain, "redb")?;
        let root = self.transaction.root();
        let mut cache = self
            .databases
            .lock()
            .map_err(|_| invalid("work registry cache poisoned"))?;
        if !create && !root.is_file(&path)? {
            return Err(corrupt("work registry database missing"));
        }
        if let Some(db) = cache.get(&path.to_string()).and_then(Weak::upgrade) {
            return Ok(db);
        }
        cache.retain(|_, db| db.strong_count() > 0);
        let started = std::time::Instant::now();
        let db = loop {
            let file = root.open_lock_file(&path)?;
            match Database::builder()
                .set_cache_size(1024 * 1024)
                .create_file(file)
            {
                Ok(db) => break Arc::new(db),
                Err(redb::DatabaseError::DatabaseAlreadyOpen)
                    if started.elapsed() < std::time::Duration::from_millis(500) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => return Err(db_error(e)),
            }
        };
        cache.insert(path.to_string(), Arc::downgrade(&db));
        Ok(db)
    }

    pub(super) fn unpublished_domain(&self, domain: &UserDomainRef) -> Result<Snapshot> {
        if self
            .transaction
            .root()
            .is_file(&Self::path(domain, "redb")?)?
        {
            let db = self.database(domain, false)?;
            let read = db.begin_read().map_err(db_error)?;
            match read.open_table(HISTORY) {
                Ok(table) if table.first().map_err(db_error)?.is_some() => {
                    return Err(corrupt("populated registry has lost its domain header"));
                }
                Ok(_) | Err(redb::TableError::TableDoesNotExist(_)) => {}
                Err(e) => return Err(db_error(e)),
            }
        }
        Ok(Snapshot::empty(domain))
    }

    pub(super) fn load_database(&self, domain: &UserDomainRef, all_rows: bool) -> Result<Snapshot> {
        let db = self.database(domain, false)?;
        let read = db.begin_read().map_err(db_error)?;
        let meta = read.open_table(META).map_err(db_error)?;
        let bytes = meta
            .get("head")
            .map_err(db_error)?
            .ok_or_else(|| corrupt("missing work registry head"))?;
        let (version, owner, revision): (u16, UserDomainRef, u64) = decode(bytes.value())?;
        if version != VERSION || &owner != domain {
            return Err(corrupt("work registry database identity mismatch"));
        }
        let mut snapshot = Snapshot::empty(domain);
        snapshot.revision = revision;
        macro_rules! load_rows {
            ($field:ident) => {{
                let table = read
                    .open_table(TableDefinition::<&str, &[u8]>::new(stringify!($field)))
                    .map_err(db_error)?;
                for row in table.iter().map_err(db_error)? {
                    let (key, value) = row.map_err(db_error)?;
                    snapshot
                        .$field
                        .insert(key.value().to_owned(), decode(value.value())?);
                }
            }};
        }
        if all_rows {
            current_tables!(load_rows);
        }
        snapshot.journal = Some(Journal { read, db });
        Ok(snapshot)
    }

    /// The caller holds the domain writer lock. Until the header is synced the
    /// legacy snapshot is authoritative, including after an interrupted import.
    pub(super) fn prepare_database(&self, snapshot: &mut Snapshot) -> Result<()> {
        if snapshot.journal.is_some() {
            return Ok(());
        }
        let db = self.database(&snapshot.domain, true)?;
        let tx = db.begin_write().map_err(db_error)?;
        // A failed cutover may have left a fully imported but unpublished DB.
        // Reimport from the still-authoritative file, even if a v1 writer
        // committed more work between attempts.
        snapshot.write_current(&tx, true)?;
        tx.delete_table(HISTORY).map_err(db_error)?;
        tx.delete_table(IDS).map_err(db_error)?;
        tx.delete_table(CLAIMS).map_err(db_error)?;
        let mut writer = HistoryWriter::new(&tx)?;
        for entry in snapshot.commands.values() {
            writer.insert(entry)?;
        }
        drop(writer);
        tx.commit().map_err(db_error)?;
        let root = self.transaction.root();
        root.sync_parent_of(&Self::path(&snapshot.domain, "redb")?)?;
        let path = Self::path(&snapshot.domain, "json")?;
        root.atomic_write(
            &path,
            &encode(&Header {
                schema_version: VERSION,
                domain: snapshot.domain.clone(),
            })?,
        )?;
        root.sync_parent_of(&path)?;
        snapshot.commands.clear();
        snapshot.journal = Some(Journal {
            read: db.begin_read().map_err(db_error)?,
            db,
        });
        Ok(())
    }

    pub(super) fn commit_record(
        &self,
        snapshot: &Snapshot,
        entry: &CommittedCommand,
    ) -> Result<()> {
        let journal = snapshot
            .journal
            .as_ref()
            .ok_or_else(|| invalid("missing work registry transaction"))?;
        self.transaction.check(TransactionFaultPoint::BeforeWrite)?;
        self.transaction
            .check(TransactionFaultPoint::BeforePublish)?;
        self.transaction
            .check(TransactionFaultPoint::BeforeSnapshotPublish)?;
        let tx = journal.db.begin_write().map_err(db_error)?;
        snapshot.write_current(&tx, false)?;
        HistoryWriter::new(&tx)?.insert(entry)?;
        self.transaction
            .check(TransactionFaultPoint::BeforeRenamePublish)?;
        tx.commit().map_err(db_error)?;
        self.transaction
            .check(TransactionFaultPoint::AfterRenamePublish)?;
        self.transaction
            .check(TransactionFaultPoint::AfterPublish)?;
        self.transaction
            .check(TransactionFaultPoint::AfterSnapshotPublish)
    }
}

struct HistoryWriter<'a> {
    history: redb::Table<'a, u64, &'static [u8]>,
    ids: redb::Table<'a, &'static str, u64>,
    claims: redb::Table<'a, (&'static str, &'static str), u64>,
}

impl<'a> HistoryWriter<'a> {
    fn new(tx: &'a WriteTransaction) -> Result<Self> {
        Ok(Self {
            history: tx.open_table(HISTORY).map_err(db_error)?,
            ids: tx.open_table(IDS).map_err(db_error)?,
            claims: tx.open_table(CLAIMS).map_err(db_error)?,
        })
    }

    fn insert(&mut self, entry: &CommittedCommand) -> Result<()> {
        let revision = entry.receipt.revision;
        if self
            .history
            .insert(revision, encode(entry)?.as_slice())
            .map_err(db_error)?
            .is_some()
            || self
                .ids
                .insert(entry.command.command_id.as_str(), revision)
                .map_err(db_error)?
                .is_some()
        {
            return Err(corrupt("duplicate work command revision or identity"));
        }
        if let WorkGraphMutation::ClaimProviderRequest {
            conversation_id,
            request_id,
        } = &entry.command.mutation
        {
            self.claims
                .insert((conversation_id.as_str(), request_id.as_str()), revision)
                .map_err(db_error)?;
        }
        Ok(())
    }
}

impl Snapshot {
    pub(super) fn indexed_row<T: DeserializeOwned>(
        &self,
        table: &'static str,
        key: &str,
    ) -> Result<Option<T>> {
        let journal = self
            .journal
            .as_ref()
            .ok_or_else(|| invalid("missing registry index"))?;
        let table = journal
            .read
            .open_table(TableDefinition::<&str, &[u8]>::new(table))
            .map_err(db_error)?;
        table
            .get(key)
            .map_err(db_error)?
            .map(|v| decode(v.value()))
            .transpose()
    }

    pub(super) fn query_page(
        &self,
        query: &WorkGraphQuery,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, WorkGraphItem)>> {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut rows = Vec::new();
        let domain = &self.domain;
        let matches = |item: &WorkGraphItem| {
            query.anchor.as_ref().is_none_or(|anchor| match item {
                WorkGraphItem::Resource(row) => row.reference == *anchor,
                WorkGraphItem::Relationship(row) => match query.direction {
                    RelationshipDirection::Incoming => row.to == *anchor,
                    RelationshipDirection::Outgoing => row.from == *anchor,
                    RelationshipDirection::Both => row.to == *anchor || row.from == *anchor,
                },
                WorkGraphItem::WorkUnit(unit) => {
                    unit.scope.resources.contains(anchor)
                        || *anchor == work_reference(domain, &unit.work_unit_id)
                        || (anchor.authority_id == domain.authority_id
                            && anchor.kind == ResourceKind::Session
                            && unit.conversations.iter().any(|s| {
                                s.authority_id == anchor.authority_id
                                    && s.session_id.as_str() == anchor.id
                            }))
                        || (anchor.authority_id == domain.authority_id
                            && anchor.kind == ResourceKind::WorkUnit
                            && (unit.scope.children.contains(&anchor.id)
                                || unit.scope.depends_on.contains(&anchor.id)))
                }
                WorkGraphItem::BudgetReservation(row) => {
                    row.execution == *anchor
                        || (anchor.authority_id == domain.authority_id
                            && anchor.kind == ResourceKind::WorkUnit
                            && row.charged_units.contains(&anchor.id))
                }
                WorkGraphItem::ProviderRequest(row) => {
                    *anchor == work_reference(domain, &row.request.input.work_unit_id)
                }
                WorkGraphItem::ProviderDispatch(row) => {
                    *anchor == work_reference(domain, &row.dispatch.input.work_unit_id)
                }
                WorkGraphItem::CoordinatorWake(row) => {
                    *anchor == work_reference(domain, &row.wake.input.work_unit_id)
                }
                WorkGraphItem::Subscription(row) => {
                    *anchor == work_reference(domain, &row.input.work_unit_id)
                        || row.input.resources.contains(anchor)
                }
                WorkGraphItem::Event(_) => false,
            })
        };
        macro_rules! page {
            ($field:ident, $variant:ident) => {{
                if let Some(journal) = &self.journal {
                    let table = journal
                        .read
                        .open_table(TableDefinition::<&str, &[u8]>::new(stringify!($field)))
                        .map_err(db_error)?;
                    for row in table
                        .range::<&str>((after.map_or(Unbounded, Excluded), Unbounded))
                        .map_err(db_error)?
                    {
                        let (key, value) = row.map_err(db_error)?;
                        let item = WorkGraphItem::$variant(decode(value.value())?);
                        if matches(&item) {
                            rows.push((key.value().to_owned(), item));
                            if rows.len() == limit {
                                break;
                            }
                        }
                    }
                } else {
                    for (key, value) in self
                        .$field
                        .range::<str, _>((after.map_or(Unbounded, Excluded), Unbounded))
                    {
                        let item = WorkGraphItem::$variant(value.clone());
                        if matches(&item) {
                            rows.push((key.clone(), item));
                            if rows.len() == limit {
                                break;
                            }
                        }
                    }
                }
            }};
        }
        match query.collection {
            WorkGraphCollection::Resources if query.anchor.is_some() && self.journal.is_some() => {
                let key = reference_key(query.anchor.as_ref().unwrap())?;
                if after.is_none_or(|a| key.as_str() > a)
                    && let Some(row) = self.indexed_row("resources", &key)?
                {
                    rows.push((key, WorkGraphItem::Resource(row)));
                }
            }
            WorkGraphCollection::Resources => page!(resources, Resource),
            WorkGraphCollection::Relationships => page!(relationships, Relationship),
            WorkGraphCollection::WorkUnits => page!(work_units, WorkUnit),
            WorkGraphCollection::BudgetReservations => page!(reservations, BudgetReservation),
            WorkGraphCollection::ProviderRequests => page!(provider_requests, ProviderRequest),
            WorkGraphCollection::ProviderDispatches => page!(provider_dispatches, ProviderDispatch),
            WorkGraphCollection::CoordinatorWakes => page!(coordinator_wakes, CoordinatorWake),
            WorkGraphCollection::Subscriptions => page!(subscriptions, Subscription),
            WorkGraphCollection::Events => {
                if query.anchor.is_some() {
                    return Err(invalid(
                        "event history is domain-scoped; anchor is not supported",
                    ));
                }
                let start = after
                    .unwrap_or("0")
                    .parse::<u64>()
                    .map_err(|_| invalid("invalid event cursor"))?;
                for c in self.select_events(start, limit, |_| true)? {
                    rows.push((
                        format!("{:020}", c.receipt.revision),
                        WorkGraphItem::Event(WorkGraphEvent {
                            command: c.command,
                            provenance: c.provenance,
                            receipt: c.receipt,
                        }),
                    ));
                }
            }
        }
        Ok(rows)
    }

    fn write_current(&self, tx: &WriteTransaction, import: bool) -> Result<()> {
        macro_rules! write_rows {
            ($field:ident) => {{
                let definition = TableDefinition::<&str, &[u8]>::new(stringify!($field));
                if import {
                    tx.delete_table(definition).map_err(db_error)?;
                }
                let mut table = tx.open_table(definition).map_err(db_error)?;
                for (id, row) in &self.$field {
                    if import || row.revision == self.revision {
                        table
                            .insert(id.as_str(), encode(row)?.as_slice())
                            .map_err(db_error)?;
                    }
                }
            }};
        }
        current_tables!(write_rows);
        tx.open_table(META)
            .map_err(db_error)?
            .insert(
                "head",
                encode(&(VERSION, &self.domain, self.revision))?.as_slice(),
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub(super) fn committed_command(&self, id: &str) -> Result<Option<CommittedCommand>> {
        let Some(journal) = &self.journal else {
            return Ok(self.commands.get(id).cloned());
        };
        let ids = journal.read.open_table(IDS).map_err(db_error)?;
        let Some(rev) = ids.get(id).map_err(db_error)? else {
            return Ok(None);
        };
        let history = journal.read.open_table(HISTORY).map_err(db_error)?;
        let entry = history
            .get(rev.value())
            .map_err(db_error)?
            .ok_or_else(|| corrupt("missing indexed work command"))?;
        Ok(Some(decode(entry.value())?))
    }

    pub(super) fn select_events(
        &self,
        after: u64,
        limit: usize,
        matches: impl Fn(&CommittedCommand) -> bool,
    ) -> Result<Vec<CommittedCommand>> {
        if after >= self.revision {
            return Ok(vec![]);
        }
        let Some(journal) = &self.journal else {
            let mut rows: Vec<_> = self
                .commands
                .values()
                .filter(|c| c.receipt.revision > after && matches(c))
                .collect();
            rows.sort_by_key(|c| c.receipt.revision);
            return Ok(rows.into_iter().take(limit).cloned().collect());
        };
        let table = journal.read.open_table(HISTORY).map_err(db_error)?;
        let mut found = Vec::new();
        for row in table.range(after + 1..=self.revision).map_err(db_error)? {
            let (_, bytes) = row.map_err(db_error)?;
            let entry = decode(bytes.value())?;
            if matches(&entry) {
                found.push(entry);
                if found.len() == limit {
                    break;
                }
            }
        }
        Ok(found)
    }

    pub(super) fn claim_revision(&self, conversation: &str, request: &str) -> Result<u64> {
        if let Some(journal) = &self.journal {
            let claims = journal.read.open_table(CLAIMS).map_err(db_error)?;
            return claims
                .get((conversation, request))
                .map_err(db_error)?
                .map(|r| r.value())
                .ok_or_else(|| corrupt("missing provider claim revision"));
        }
        self.commands
            .values()
            .find_map(|c| match &c.command.mutation {
                WorkGraphMutation::ClaimProviderRequest {
                    conversation_id,
                    request_id,
                } if conversation_id == conversation && request_id == request => {
                    Some(c.receipt.revision)
                }
                _ => None,
            })
            .ok_or_else(|| corrupt("missing legacy provider claim revision"))
    }
}
