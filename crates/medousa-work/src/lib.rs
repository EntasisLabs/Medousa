//! A capability-confined registry of scope and intent. Native content,
//! execution, grants, scheduling, and delivery remain owned by their adapters.
//!
//! Call synchronous methods through the daemon's ForgeExecutionService. Each
//! mutation uses a cross-process writer lock, revision check, and atomic synced
//! database transaction. A command receipt and its effects commit together.

use std::{collections::BTreeMap, path::Path, sync::Arc};

use chrono::Utc;
use fs2::FileExt;
use medousa_store::{
    FileTransaction, PersistenceError, PersistenceErrorKind, StorePath, StoreRoot, StoreRootError,
    TransactionFaults,
};
use medousa_types::work_unit::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn lock_exclusive_briefly(file: &std::fs::File) -> std::io::Result<()> {
    let started = std::time::Instant::now();
    loop {
        match file.try_lock_exclusive() {
            Ok(()) => return Ok(()),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && started.elapsed() < std::time::Duration::from_millis(500) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}

mod budget;
mod coordinator;
mod coordinator_wakes;
mod events;
mod provider_chains;
mod provider_dispatch;
mod providers;
mod storage;
pub use coordinator::{COORDINATOR_ACTOR, CoordinatorInbox, CoordinatorInboxPage};
pub use coordinator_wakes::{coordinator_session, coordinator_turn_id};
use medousa_types::work_coordinator::WorkCoordinatorWakeRecord;
use medousa_types::work_provider::{WorkProviderDispatchRecord, WorkProviderRecord};
pub use provider_chains::MAX_PROVIDER_CHAIN_STAGES;
pub use provider_dispatch::PROVIDER_DISPATCH_ACTOR;

#[cfg(test)]
mod tests;

// Compatibility bound for the v1 import and small v2 discovery header.
const LEGACY_SNAPSHOT_BYTES: u64 = 1024 * 1024;
/// Byte budget for adapter snapshots and transport. Independent of registry storage.
pub const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;
pub const MAX_COMMAND_BYTES: usize = 32 * 1024;
const MAX_CHARGED_UNITS: usize = 4096;
const MAX_SCOPE_MEMBERS: usize = 128;
const SCHEMA_VERSION: u16 = 1;

type Result<T> = std::result::Result<T, PersistenceError>;

#[derive(Clone)]
pub struct WorkGraphStore {
    transaction: FileTransaction,
    databases: storage::DatabaseCache,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema_version: u16,
    domain: UserDomainRef,
    revision: u64,
    resources: BTreeMap<String, ResourceRecord>,
    relationships: BTreeMap<String, RelationshipRecord>,
    work_units: BTreeMap<String, WorkUnit>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    reservations: BTreeMap<String, WorkBudgetReservation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    subscriptions: BTreeMap<String, WorkEventSubscription>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    provider_requests: BTreeMap<String, WorkProviderRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    provider_dispatches: BTreeMap<String, WorkProviderDispatchRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    coordinator_wakes: BTreeMap<String, WorkCoordinatorWakeRecord>,
    // Filled only while importing or reading a v1 snapshot.
    commands: BTreeMap<String, CommittedCommand>,
    #[serde(skip)]
    journal: Option<storage::Journal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommittedCommand {
    /// Actual parent revision when an owner decision spanned unrelated commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    admitted_revision: Option<u64>,
    digest: String,
    receipt: WorkGraphReceipt,
    command: WorkGraphCommand,
    provenance: RecordProvenance,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    revision: u64,
    query_digest: String,
    after: String,
}

fn error(kind: PersistenceErrorKind, message: impl Into<String>) -> PersistenceError {
    PersistenceError::new(kind, message)
}

fn invalid(message: impl Into<String>) -> PersistenceError {
    error(PersistenceErrorKind::InvalidInput, message)
}

// Only use for command validation and staging a new mutation. Staging can
// also read journal rows, so propagate storage failures unchanged.
fn reject_invalid_command(error: PersistenceError) -> PersistenceError {
    match error.kind {
        PersistenceErrorKind::InvalidInput | PersistenceErrorKind::Conflict => {
            error.into_precondition_failure()
        }
        _ => error,
    }
}

fn digest(value: &impl Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|e| error(PersistenceErrorKind::Serialization, e.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn identifier(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 256
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return Err(invalid(
            "identity must be 1–256 bytes, without surrounding whitespace or control characters",
        ));
    }
    Ok(())
}

fn text(value: &str, max: usize) -> Result<()> {
    if value.trim().is_empty() || value.len() > max || value.contains('\0') {
        return Err(invalid(format!(
            "text must be nonempty and at most {max} bytes"
        )));
    }
    Ok(())
}

/// Blocker wording drifts between turns. Compare content words, ignoring
/// identifiers, counts and filler, so a rephrased blocker keeps its audit.
fn same_blocker(prior: &str, next: &str) -> bool {
    const FILLER: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "still", "again", "can", "cannot", "not",
        "from", "into", "are", "was", "has", "have", "been", "because", "until", "while",
    ];
    let words = |text: &str| -> std::collections::BTreeSet<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .map(str::to_lowercase)
            .filter(|w| w.len() >= 3 && !w.chars().any(|c| c.is_ascii_digit()))
            .filter(|w| !FILLER.contains(&w.as_str()))
            .collect()
    };
    let (a, b) = (words(prior), words(next));
    if a.is_empty() || b.is_empty() {
        return prior.trim().eq_ignore_ascii_case(next.trim());
    }
    let shared = a.intersection(&b).count();
    let smaller = a.len().min(b.len());
    // Similar overall, or one reason fully restates the other with more detail.
    shared * 2 >= a.union(&b).count() || (smaller >= 2 && shared == smaller)
}

fn reference_key(reference: &ResourceRef) -> Result<String> {
    identifier(&reference.id)?;
    digest(&("medousa-resource-v1", reference))
}

fn work_reference(domain: &UserDomainRef, id: &str) -> ResourceRef {
    ResourceRef {
        authority_id: domain.authority_id.clone(),
        kind: ResourceKind::WorkUnit,
        id: id.to_string(),
    }
}

impl WorkGraphStore {
    pub fn open(root: &Path) -> Result<Self> {
        Ok(Self {
            databases: Default::default(),
            transaction: FileTransaction::new(Arc::new(StoreRoot::open_or_create_nofollow(root)?)),
        })
    }

    /// Fault injection shares the same publication boundaries as production.
    pub fn with_faults(root: &Path, faults: Arc<dyn TransactionFaults>) -> Result<Self> {
        Ok(Self {
            databases: Default::default(),
            transaction: FileTransaction::with_faults(
                Arc::new(StoreRoot::open_or_create_nofollow(root)?),
                faults,
            ),
        })
    }

    fn path(domain: &UserDomainRef, extension: &str) -> Result<StorePath> {
        identifier(&domain.user_id)?;
        StorePath::parse(&format!(
            "{}.{}",
            digest(&("medousa-work-domain-v1", domain))?,
            extension
        ))
        .map_err(PersistenceError::from)
    }

    fn load(&self, domain: &UserDomainRef) -> Result<Snapshot> {
        self.read_state(domain, true)
    }

    /// Header-only v2 reads keep the MVCC transaction for indexed lookups.
    fn read_state(&self, domain: &UserDomainRef, all_rows: bool) -> Result<Snapshot> {
        let bytes = match self
            .transaction
            .root()
            .read_limited(&Self::path(domain, "json")?, LEGACY_SNAPSHOT_BYTES)
        {
            Ok(bytes) => bytes,
            Err(StoreRootError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                return self.unpublished_domain(domain);
            }
            Err(e) => return Err(e.into()),
        };
        let header: storage::Header = storage::decode(&bytes)?;
        if header.domain != *domain {
            return Err(storage::corrupt("work graph domain mismatch"));
        }
        if header.schema_version == storage::VERSION {
            return self.load_database(domain, all_rows);
        }
        let mut snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(|e| {
            error(
                PersistenceErrorKind::Corruption,
                format!("work graph cannot be decoded: {e}"),
            )
        })?;
        if snapshot.schema_version != SCHEMA_VERSION || &snapshot.domain != domain {
            return Err(error(
                PersistenceErrorKind::Corruption,
                "work graph schema or domain mismatch",
            ));
        }
        // Additive metadata does not rewrite old commands or their digests.
        // Freeze legacy scope identity at its last stored unit revision.
        for unit in snapshot.work_units.values_mut() {
            if unit.scope_revision == 0 {
                unit.scope_revision = unit.revision;
                if let Some(origin) = &unit.origin
                    && !unit.conversations.contains(origin)
                {
                    unit.conversations.push(origin.clone());
                }
            }
        }
        snapshot
            .validate()
            .map_err(|e| error(PersistenceErrorKind::Corruption, e.to_string()))?;
        Ok(snapshot)
    }

    pub fn apply(
        &self,
        domain: &UserDomainRef,
        command: WorkGraphCommand,
        provenance: RecordProvenance,
    ) -> Result<WorkGraphReceipt> {
        self.apply_checked(domain, command, provenance, |_| Ok(()))
    }

    /// Check current adapter visibility only for a new effect. An exact replay
    /// remains a read of accepted intent even if its originating session has
    /// since been removed; the caller must still authorize domain access.
    pub fn apply_checked(
        &self,
        domain: &UserDomainRef,
        command: WorkGraphCommand,
        provenance: RecordProvenance,
        check: impl FnOnce(&WorkGraphMutation) -> Result<()>,
    ) -> Result<WorkGraphReceipt> {
        self.apply_checked_from_turn(domain, command, provenance, None, check)
    }

    /// Only the host supplies the admitted execution identity used to count blocker audits.
    pub fn apply_checked_from_turn(
        &self,
        domain: &UserDomainRef,
        command: WorkGraphCommand,
        provenance: RecordProvenance,
        turn: Option<&str>,
        check: impl FnOnce(&WorkGraphMutation) -> Result<()>,
    ) -> Result<WorkGraphReceipt> {
        identifier(&command.command_id).map_err(reject_invalid_command)?;
        identifier(&provenance.actor_id).map_err(reject_invalid_command)?;
        if provenance.evidence.len() > MAX_SCOPE_MEMBERS {
            return Err(invalid("too many provenance references").into_precondition_failure());
        }
        for reference in &provenance.evidence {
            reference_key(reference).map_err(reject_invalid_command)?;
        }
        let command_bytes = serde_json::to_vec(&(&command, &provenance))
            .map_err(|e| error(PersistenceErrorKind::Serialization, e.to_string()))?;
        if command_bytes.len() > MAX_COMMAND_BYTES {
            return Err(error(
                PersistenceErrorKind::Overloaded,
                "work graph command exceeds byte budget",
            )
            .into_precondition_failure());
        }
        let request_digest = format!("{:x}", Sha256::digest(&command_bytes));
        let lock = self
            .transaction
            .root()
            .open_lock_file(&Self::path(domain, "lock")?)?;
        lock_exclusive_briefly(&lock).map_err(|e| {
            error(
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    PersistenceErrorKind::Overloaded
                } else {
                    PersistenceErrorKind::PermanentIo
                },
                format!("work graph writer unavailable: {e}"),
            )
        })?;
        // A resource observation only depends on the previous value of that
        // identity. Full graph mutations use a consistent view of current rows.
        let observation = match &command.mutation {
            WorkGraphMutation::RecordResource { reference, .. } => {
                Some(reference_key(reference).map_err(reject_invalid_command)?)
            }
            _ => None,
        };
        let mut snapshot = self.read_state(domain, observation.is_none())?;
        if let Some(committed) = snapshot.committed_command(&command.command_id)? {
            if committed.digest != request_digest {
                return Err(error(
                    PersistenceErrorKind::Conflict,
                    "command identity already describes different intent",
                ));
            }
            let mut receipt = committed.receipt.clone();
            // A previous attempt may have published the synced file but lost
            // the parent-sync/receipt boundary. Complete that fence on replay.
            self.transaction
                .root()
                .sync_parent_of(&Self::path(domain, "json")?)?;
            receipt.replayed = true;
            return Ok(receipt);
        }
        // An owner deciding its own unit can commit across unrelated graph updates.
        // Preserve the exact fence on the unit and every piece of cited evidence.
        let unchanged_owner_decision = if let WorkGraphMutation::SetState {
            work_unit_id,
            evidence,
            ..
        } = &command.mutation
            && turn.is_some()
            && provenance.source == RecordSource::ModelInferred
            && command.expected_revision < snapshot.revision
            && snapshot
                .work_units
                .get(work_unit_id)
                .is_some_and(|u| u.owner_turn.is_some() && u.revision <= command.expected_revision)
        {
            evidence.iter().all(|reference| {
                reference_key(reference)
                    .ok()
                    .and_then(|key| snapshot.resources.get(&key))
                    .is_some_and(|resource| resource.revision <= command.expected_revision)
            })
        } else {
            false
        };
        if snapshot.revision != command.expected_revision && !unchanged_owner_decision {
            return Err(PersistenceError::precondition_failed(format!(
                "expected revision {}, current revision {}",
                command.expected_revision, snapshot.revision
            )));
        }
        check(&command.mutation)?;
        self.prepare_database(&mut snapshot)?;
        if let Some(key) = observation
            && let Some(row) = snapshot.indexed_row("resources", &key)?
        {
            snapshot.resources.insert(key, row);
        }
        snapshot.revision = snapshot.revision.checked_add(1).ok_or_else(|| {
            error(
                PersistenceErrorKind::Overloaded,
                "work graph revision exhausted",
            )
        })?;
        // Replay and command identity checks are complete. Only this staged
        // mutation is correctable. Never extend the mapping over commit_record.
        snapshot
            .mutate(command.mutation.clone(), provenance.clone(), turn)
            .map_err(reject_invalid_command)?;
        let receipt = WorkGraphReceipt {
            command_id: command.command_id.clone(),
            revision: snapshot.revision,
            committed_at: Utc::now(),
            replayed: false,
        };
        let entry = CommittedCommand {
            admitted_revision: unchanged_owner_decision.then_some(receipt.revision - 1),
            digest: request_digest,
            receipt: receipt.clone(),
            command,
            provenance,
        };
        snapshot.validate()?;
        self.commit_record(&snapshot, &entry)?;
        Ok(receipt)
    }

    pub fn assistant_members_ready(&self, domain: &UserDomainRef, id: &str) -> Result<bool> {
        let snapshot = self.load(domain)?;
        let unit = snapshot
            .work_units
            .get(id)
            .ok_or_else(|| invalid("unknown work unit"))?;
        let mut ready = true;
        for member in unit.scope.children.iter().chain(&unit.scope.depends_on) {
            let child = snapshot
                .work_units
                .get(member)
                .ok_or_else(|| invalid("missing work member"))?;
            if matches!(
                child.state,
                WorkUnitState::Failed | WorkUnitState::Cancelled | WorkUnitState::NeedsAttention
            ) {
                return Ok(true); // the owning Assistant must reconcile the dependency
            }
            if !snapshot.member_ready(&unit.scope, member, Utc::now())? {
                ready = false;
            }
        }
        Ok(ready)
    }
    /// Active responsibilities owned by the exact chat, most recently updated first.
    pub fn active_assistant_units(
        &self,
        domain: &UserDomainRef,
        session: &medousa_types::SessionId,
        limit: usize,
    ) -> Result<Vec<WorkUnit>> {
        let mut units: Vec<_> = self
            .load(domain)?
            .work_units
            .into_values()
            .filter(|unit| {
                unit.owner_turn.is_some()
                    && unit.origin.as_ref().is_some_and(|s| {
                        s.authority_id == domain.authority_id && &s.session_id == session
                    })
                    && matches!(
                        unit.state,
                        WorkUnitState::Active | WorkUnitState::Waiting | WorkUnitState::Accepted
                    )
            })
            .collect();
        units.sort_by_key(|u| std::cmp::Reverse(u.updated_at));
        units.truncate(limit);
        Ok(units)
    }

    /// Match the exact accepted human request, never an unrelated active chat goal.
    pub fn assistant_unit_for_turn(
        &self,
        domain: &UserDomainRef,
        origin: &medousa_types::SessionRef,
        turn: &str,
    ) -> Result<Option<String>> {
        let snapshot = self.load(domain)?;
        let mut matching = snapshot.work_units.values().filter(|unit| {
            unit.origin.as_ref() == Some(origin)
                && unit.owner_turn.as_deref() == Some(turn)
                && !unit.state.is_terminal()
        });
        let id = matching.next().map(|unit| unit.work_unit_id.clone());
        if matching.next().is_some() {
            return Err(invalid(
                "multiple outcomes for this request; select the intended work_unit_id",
            ));
        }
        Ok(id)
    }
    pub fn work_unit(&self, domain: &UserDomainRef, id: &str) -> Result<WorkUnit> {
        identifier(id)?;
        let state = self.read_state(domain, false)?;
        let row = if state.journal.is_some() {
            state.indexed_row("work_units", id)?
        } else {
            state.work_units.get(id).cloned()
        };
        row.ok_or_else(|| invalid("work unit is not recorded in this domain"))
    }

    pub fn peer_coordination_scope_digest(
        &self,
        domain: &UserDomainRef,
        id: &str,
    ) -> Result<String> {
        let snapshot = self.load(domain)?;
        let unit = snapshot
            .work_units
            .get(id)
            .ok_or_else(|| invalid("unknown work unit"))?;
        let resources = unit
            .scope
            .resources
            .iter()
            .map(|reference| {
                let record = snapshot
                    .resources
                    .get(&reference_key(reference)?)
                    .ok_or_else(|| invalid("scope resource missing"))?;
                Ok((
                    reference,
                    record.revision,
                    record.resolution,
                    &record.native_revision,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        digest(&(unit.scope_revision, &unit.scope, resources))
    }

    /// Registration holds this nonblocking writer fence through native index
    /// publication, so a model state commit cannot race controller ownership.
    pub fn peer_coordination_custody(
        &self,
        domain: &UserDomainRef,
        id: &str,
        scope_revision: u64,
        _observed_scope_digest: &str,
    ) -> Result<std::fs::File> {
        let lock = self
            .transaction
            .root()
            .open_lock_file(&Self::path(domain, "lock")?)?;
        lock.try_lock_exclusive().map_err(|e| {
            error(
                PersistenceErrorKind::Overloaded,
                format!("work registration custody unavailable: {e}"),
            )
        })?;
        self.admit_peer_coordination(domain, id, scope_revision)?;
        // The registration still owns this scope. Resource versions are observations
        // for the stage context and may have advanced since the plan was prepared.
        Ok(lock)
    }

    /// Native peer execution currently supports standalone finite work. Unknown
    /// provider costs cannot be booked as zero or bypass a parent's budget.
    /// Called again at every native provider effect boundary.
    pub fn admit_peer_coordination(
        &self,
        domain: &UserDomainRef,
        id: &str,
        scope_revision: u64,
    ) -> Result<WorkUnit> {
        let snapshot = self.load(domain)?;
        let unit = snapshot
            .work_units
            .get(id)
            .ok_or_else(|| invalid("unknown work unit"))?;
        if unit.scope_revision != scope_revision
            || unit.kind != WorkUnitKind::Finite
            || !matches!(
                unit.state,
                WorkUnitState::Accepted | WorkUnitState::Active | WorkUnitState::Waiting
            )
            || !unit.scope.children.is_empty()
            || !unit.scope.depends_on.is_empty()
            || snapshot.budget_usage(id).concurrent_executions != 0
        {
            return Err(invalid(
                "work coordination scope or execution custody is not admissible",
            ));
        }
        let mut visited = std::collections::BTreeSet::new();
        let mut pending = vec![id.to_string()];
        while let Some(child) = pending.pop() {
            if !visited.insert(child.clone()) {
                continue;
            }
            if snapshot.work_units[&child].budget.is_some() {
                return Err(invalid(
                    "peer provider cost is unmetered; budgeted work requires a metered native adapter",
                ));
            }
            pending.extend(
                snapshot
                    .work_units
                    .iter()
                    .filter(|(_, parent)| parent.scope.children.contains(&child))
                    .map(|(id, _)| id.clone()),
            );
        }
        Ok(unit.clone())
    }

    /// Freshness and the saved record are read from one snapshot. This is a
    /// projection of recorded native facts, not an implicit native refresh.
    pub fn inspect_work_unit(
        &self,
        domain: &UserDomainRef,
        id: &str,
    ) -> Result<(WorkUnit, bool, WorkBudgetUsage)> {
        identifier(id)?;
        let snapshot = self.load(domain)?;
        let unit = snapshot
            .work_units
            .get(id)
            .ok_or_else(|| invalid("work unit is not recorded in this domain"))?;
        Ok((
            unit.clone(),
            snapshot.readiness_current(unit, Utc::now())?,
            snapshot.budget_usage(id),
        ))
    }

    pub fn query(&self, domain: &UserDomainRef, query: WorkGraphQuery) -> Result<WorkGraphPage> {
        let limit = query.limit.unwrap_or(20);
        if !(1..=100).contains(&limit) {
            return Err(invalid("page size must be between 1 and 100"));
        }
        if let Some(anchor) = &query.anchor {
            reference_key(anchor)?;
        }
        let snapshot = self.read_state(domain, false)?;
        let mut cursor_query = query.clone();
        cursor_query.cursor = None;
        let query_digest = digest(&(domain, cursor_query))?;
        let after = match &query.cursor {
            Some(value) => {
                if value.len() > 1024 {
                    return Err(invalid("cursor exceeds byte budget"));
                }
                let cursor: Cursor =
                    serde_json::from_str(value).map_err(|_| invalid("invalid graph cursor"))?;
                if cursor.revision != snapshot.revision || cursor.query_digest != query_digest {
                    return Err(error(
                        PersistenceErrorKind::Conflict,
                        "graph or query changed; restart pagination",
                    ));
                }
                Some(cursor.after)
            }
            None => None,
        };
        let mut rows = snapshot.query_page(&query, after.as_deref(), limit + 1)?;
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next_cursor = if has_more {
            rows.last()
                .map(|(k, _)| {
                    serde_json::to_string(&Cursor {
                        revision: snapshot.revision,
                        query_digest,
                        after: k.clone(),
                    })
                })
                .transpose()
                .map_err(|e| error(PersistenceErrorKind::Serialization, e.to_string()))?
        } else {
            None
        };
        Ok(WorkGraphPage {
            domain: domain.clone(),
            revision: snapshot.revision,
            items: rows.into_iter().map(|(_, r)| r).collect(),
            next_cursor,
            coverage: "current_workshop_domain_registry".into(),
        })
    }
}

impl Snapshot {
    fn empty(domain: &UserDomainRef) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            domain: domain.clone(),
            revision: 0,
            resources: BTreeMap::new(),
            relationships: BTreeMap::new(),
            work_units: BTreeMap::new(),
            reservations: BTreeMap::new(),
            subscriptions: BTreeMap::new(),
            provider_requests: BTreeMap::new(),
            provider_dispatches: BTreeMap::new(),
            coordinator_wakes: BTreeMap::new(),
            commands: BTreeMap::new(),
            journal: None,
        }
    }

    fn require_resource(&self, reference: &ResourceRef, live: bool) -> Result<()> {
        let record = self
            .resources
            .get(&reference_key(reference)?)
            .ok_or_else(|| match reference.kind {
                ResourceKind::ForgeWork => invalid(
                    r#"Forge work reference is not recorded in this domain. Call work.resolve_project with the owned work_id and target {"kind":"forge_work"}. Copy resource.reference unchanged into the scope and use graph_revision as expected_revision. Do not construct a reference from the raw work_id."#,
                ),
                _ => invalid("resource reference is not recorded in this domain"),
            })?;
        if &record.reference != reference
            || (live && record.resolution == ResourceResolution::Tombstoned)
        {
            return Err(invalid("resource identity is unavailable or tombstoned"));
        }
        Ok(())
    }

    fn validate_scope(&self, id: &str, scope: &WorkScope, live: bool) -> Result<()> {
        if scope.resources.len()
            + scope.children.len()
            + scope.depends_on.len()
            + scope.readiness.len()
            > MAX_SCOPE_MEMBERS
        {
            return Err(invalid("work scope exceeds 128 explicit members"));
        }
        for (i, reference) in scope.resources.iter().enumerate() {
            if reference.kind == ResourceKind::WorkUnit || scope.resources[..i].contains(reference)
            {
                return Err(invalid(
                    "use children or depends_on for work units; scope members must be unique",
                ));
            }
            self.require_resource(reference, live)?;
        }
        for members in [&scope.children, &scope.depends_on] {
            for (i, member) in members.iter().enumerate() {
                identifier(member)?;
                if member == id
                    || members[..i].contains(member)
                    || !self.work_units.contains_key(member)
                {
                    return Err(invalid(
                        "work scope requires distinct, existing units and cannot include itself",
                    ));
                }
            }
        }
        for (i, requirement) in scope.readiness.iter().enumerate() {
            text(&requirement.condition, 4096)?;
            if !scope.children.contains(&requirement.work_unit_id)
                && !scope.depends_on.contains(&requirement.work_unit_id)
                || scope.readiness[..i]
                    .iter()
                    .any(|r| r.work_unit_id == requirement.work_unit_id)
                || self
                    .work_units
                    .get(&requirement.work_unit_id)
                    .is_none_or(|u| u.kind != WorkUnitKind::Maintenance)
            {
                return Err(invalid(
                    "readiness requires a unique explicit maintenance member",
                ));
            }
        }
        Ok(())
    }

    fn validate_session(&self, session: &medousa_types::SessionRef) -> Result<()> {
        if session.authority_id != self.domain.authority_id {
            return Err(invalid("conversation attachment requires local authority"));
        }
        Ok(())
    }

    fn readiness_current(&self, unit: &WorkUnit, now: chrono::DateTime<Utc>) -> Result<bool> {
        let Some(checkpoint) = &unit.readiness else {
            return Ok(false);
        };
        if unit.state != WorkUnitState::Active
            || checkpoint.scope_revision != unit.scope_revision
            || checkpoint.expires_at <= now
        {
            return Ok(false);
        }
        for (evidence, revision) in checkpoint
            .evidence
            .iter()
            .zip(&checkpoint.resource_revisions)
        {
            if self
                .resources
                .get(&reference_key(&evidence.reference)?)
                .is_none_or(|resource| {
                    resource.resolution != ResourceResolution::Available
                        || resource.revision != *revision
                        || resource.native_revision.as_ref() != Some(&evidence.native_revision)
                })
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn member_ready(
        &self,
        scope: &WorkScope,
        id: &str,
        now: chrono::DateTime<Utc>,
    ) -> Result<bool> {
        let unit = self
            .work_units
            .get(id)
            .ok_or_else(|| invalid("unknown component"))?;
        if unit.kind == WorkUnitKind::Finite {
            return Ok(unit.state == WorkUnitState::Satisfied);
        }
        let Some(requirement) = scope.readiness.iter().find(|r| r.work_unit_id == id) else {
            return Ok(false);
        };
        Ok(unit
            .readiness
            .as_ref()
            .is_some_and(|r| r.condition == requirement.condition)
            && self.readiness_current(unit, now)?)
    }

    fn validate_contact(&self, contact: &WorkContactPreference) -> Result<()> {
        match contact {
            WorkContactPreference::Participant { participant } => {
                self.require_resource(participant, false)
            }
            WorkContactPreference::Channel { channel } => self.require_resource(channel, false),
            _ => Ok(()),
        }
    }

    fn mutate(
        &mut self,
        mutation: WorkGraphMutation,
        provenance: RecordProvenance,
        turn: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now();
        match mutation {
            WorkGraphMutation::RegisterCoordinatorWake { wake } => {
                self.register_coordinator_wake(*wake, &provenance)?
            }
            WorkGraphMutation::ClaimCoordinatorWake {
                conversation_id,
                request_id,
                attempt,
            } => {
                self.claim_coordinator_wake(&conversation_id, &request_id, attempt, &provenance)?
            }
            WorkGraphMutation::CompleteCoordinatorWake {
                conversation_id,
                request_id,
                decision,
            } => self.complete_coordinator_wake(
                &conversation_id,
                &request_id,
                decision,
                &provenance,
            )?,
            WorkGraphMutation::BlockCoordinatorWake {
                conversation_id,
                request_id,
                reason,
            } => {
                self.block_coordinator_wake(&conversation_id, &request_id, &reason, &provenance)?
            }
            WorkGraphMutation::RegisterProviderDispatch { dispatch } => {
                self.register_provider_dispatch(*dispatch, &provenance)?;
            }
            WorkGraphMutation::CloseProviderDispatch {
                conversation_id,
                request_id,
                reason,
            } => {
                self.close_provider_dispatch(&conversation_id, &request_id, &reason, &provenance)?;
            }
            WorkGraphMutation::RegisterProviderRequest { request } => {
                self.register_provider_request(*request, &provenance)?
            }
            WorkGraphMutation::ClaimProviderRequest {
                conversation_id,
                request_id,
            } => self.claim_provider_request(&conversation_id, &request_id, &provenance)?,
            WorkGraphMutation::RecordProviderEvent { event } => {
                self.record_provider_event(*event, &provenance)?
            }
            WorkGraphMutation::Subscribe { input } => self.subscribe(input, &provenance)?,
            WorkGraphMutation::AcknowledgeEvent {
                subscription_id,
                event_revision,
                decision,
            } => {
                self.acknowledge_event(&subscription_id, event_revision, &decision, &provenance)?;
            }
            WorkGraphMutation::AdvanceProviderStage {
                subscription_id,
                event_revision,
                state,
                reason,
            } => {
                self.advance_provider_stage(
                    &subscription_id,
                    event_revision,
                    state,
                    &reason,
                    &provenance,
                )?;
            }
            WorkGraphMutation::StopSubscription { subscription_id } => {
                let revision = self.revision;
                let subscription =
                    self.subscription_for_actor(&subscription_id, &provenance.actor_id)?;
                subscription.stopped_at_revision.get_or_insert(revision);
                subscription.revision = revision;
            }
            WorkGraphMutation::RecordResource {
                reference,
                locator,
                native_revision,
                resolution,
            } => {
                if reference.kind == ResourceKind::WorkUnit {
                    return Err(invalid("work unit resources are owned by work admission"));
                }
                if provenance.source != RecordSource::SystemEvent
                    && (resolution != ResourceResolution::Unresolved || native_revision.is_some())
                {
                    return Err(invalid(
                        "native resolution and revision require system provenance",
                    ));
                }
                if let Some(locator) = &locator {
                    text(locator, 4096)?;
                }
                if let Some(revision) = &native_revision {
                    text(revision, 1024)?;
                }
                let key = reference_key(&reference)?;
                if provenance.source != RecordSource::SystemEvent
                    && self
                        .resources
                        .get(&key)
                        .is_some_and(|r| r.provenance.source == RecordSource::SystemEvent)
                {
                    return Err(error(
                        PersistenceErrorKind::Conflict,
                        "model or user claims cannot overwrite adapter-owned resource facts",
                    ));
                }
                if self
                    .resources
                    .get(&key)
                    .is_some_and(|r| r.resolution == ResourceResolution::Tombstoned)
                {
                    return Err(error(
                        PersistenceErrorKind::Conflict,
                        "tombstoned identity cannot be reused",
                    ));
                }
                self.resources.insert(
                    key,
                    ResourceRecord {
                        reference,
                        locator,
                        native_revision,
                        resolution,
                        revision: self.revision,
                        provenance,
                        updated_at: now,
                    },
                );
            }
            WorkGraphMutation::PutRelationship {
                relationship_id,
                from,
                to,
                kind,
            } => {
                identifier(&relationship_id)?;
                self.require_resource(&from, true)?;
                self.require_resource(&to, true)?;
                self.relationships.insert(
                    relationship_id.clone(),
                    RelationshipRecord {
                        relationship_id,
                        from,
                        to,
                        kind,
                        revision: self.revision,
                        provenance,
                        updated_at: now,
                    },
                );
            }
            WorkGraphMutation::AcceptWork {
                owner_turn,
                work_unit_id,
                intent,
                kind,
                scope,
                completion_condition,
                contact,
                origin,
                budget,
            } => {
                identifier(&work_unit_id)?;
                text(&intent, 8192)?;
                text(&completion_condition, 4096)?;
                if self.work_units.contains_key(&work_unit_id) {
                    return Err(error(
                        PersistenceErrorKind::Conflict,
                        "work unit identity is already accepted",
                    ));
                }
                self.validate_scope(&work_unit_id, &scope, true)?;
                self.validate_contact(&contact)?;
                if let Some(origin) = &origin {
                    self.validate_session(origin)?;
                }
                let reference = work_reference(&self.domain, &work_unit_id);
                self.resources.insert(
                    reference_key(&reference)?,
                    ResourceRecord {
                        reference,
                        locator: None,
                        native_revision: None,
                        resolution: ResourceResolution::Available,
                        revision: self.revision,
                        provenance: provenance.clone(),
                        updated_at: now,
                    },
                );
                self.work_units.insert(
                    work_unit_id.clone(),
                    WorkUnit {
                        work_unit_id: work_unit_id.clone(),
                        owner_turn,
                        assignments: vec![],
                        intent,
                        kind,
                        scope,
                        scope_revision: self.revision,
                        readiness: None,
                        completion_condition,
                        state: WorkUnitState::Accepted,
                        state_reason: None,
                        blocker_audit: None,
                        state_evidence: vec![],
                        contact,
                        conversations: origin.iter().cloned().collect(),
                        budget,
                        origin,
                        revision: self.revision,
                        provenance,
                        created_at: now,
                        updated_at: now,
                    },
                );
                self.extend_budget_charges(&work_unit_id)?;
            }
            WorkGraphMutation::BindAssignment {
                work_unit_id,
                origin,
                owner_turn,
                assignment,
                intent,
            } => {
                if provenance.source != RecordSource::SystemEvent
                    || assignment.channel.authority_id != self.domain.authority_id
                {
                    return Err(invalid(
                        "handoff requires a native assignment in this workshop",
                    ));
                }
                identifier(&owner_turn)?;
                identifier(&assignment.assignment_id)?;
                self.validate_session(&origin)?;
                if !self.work_units.contains_key(&work_unit_id) {
                    self.mutate(WorkGraphMutation::AcceptWork {
                        owner_turn: None,
                        work_unit_id: work_unit_id.clone(),
                        intent: intent.ok_or_else(|| invalid("requested work unit does not exist"))?,
                        completion_condition: "The assigning Assistant has verified the full requested outcome against the original request and reconciled the assignments.".into(),
                        kind: WorkUnitKind::Finite, scope: WorkScope::default(), budget: None,
                        contact: WorkContactPreference::ReturnToOrigin, origin: Some(origin.clone()),
                    }, provenance.clone(), turn)?;
                }
                if self
                    .charged_ancestors(&work_unit_id)
                    .iter()
                    .any(|id| self.work_units[id].budget.is_some())
                {
                    return Err(invalid(
                        "peer execution is unmetered; this work unit has an explicit budget",
                    ));
                }
                let revision = self.revision;
                let unit = self.active_unit(&work_unit_id)?;
                if unit.origin.as_ref() != Some(&origin)
                    || unit.kind != WorkUnitKind::Finite
                    || unit.state == WorkUnitState::Paused
                {
                    return Err(invalid(
                        "handoff requires this Assistant's open finite work unit",
                    ));
                }
                if !unit.assignments.contains(&assignment) {
                    if unit.assignments.len() >= MAX_SCOPE_MEMBERS {
                        return Err(invalid("work unit assignment limit reached"));
                    }
                    unit.assignments.push(assignment);
                }
                unit.owner_turn.get_or_insert(owner_turn);
                unit.state = WorkUnitState::Active;
                unit.state_reason = None;
                unit.blocker_audit = None;
                unit.revision = revision;
                unit.updated_at = now;
            }
            WorkGraphMutation::SetScope {
                work_unit_id,
                scope,
            } => {
                self.validate_scope(&work_unit_id, &scope, true)?;
                let revision = self.revision;
                let unit = self.active_unit(&work_unit_id)?;
                unit.scope = scope;
                unit.blocker_audit = None;
                unit.scope_revision = revision;
                unit.readiness = None;
                unit.revision = revision;
                unit.updated_at = now;
                unit.provenance = provenance;
                self.extend_budget_charges(&work_unit_id)?;
            }
            WorkGraphMutation::SetState {
                work_unit_id,
                state,
                reason,
                evidence,
            } => {
                text(&reason, 4096)?;
                if evidence.len() > MAX_SCOPE_MEMBERS {
                    return Err(invalid("too many state evidence references"));
                }
                for reference in &evidence {
                    self.require_resource(reference, true)?;
                }
                let current = self
                    .work_units
                    .get(&work_unit_id)
                    .ok_or_else(|| invalid("unknown work unit"))?;
                if state == WorkUnitState::Accepted {
                    return Err(invalid("accepted state is established by admission"));
                }
                if state == WorkUnitState::Satisfied {
                    if provenance.source != RecordSource::SystemEvent {
                        self.provider_completion_review(&work_unit_id, &evidence)?;
                    }
                    if self.budget_usage(&work_unit_id).concurrent_executions != 0 {
                        return Err(invalid("satisfaction requires settled execution custody"));
                    }
                    if current.kind == WorkUnitKind::Maintenance {
                        return Err(invalid(
                            "maintenance responsibility cannot terminate as satisfied",
                        ));
                    }
                    if evidence.is_empty() {
                        return Err(PersistenceError::precondition_failed(
                            "satisfaction requires evidence. Cite an available ResourceRef from work.get or a native adapter",
                        ));
                    }
                    for id in current
                        .scope
                        .children
                        .iter()
                        .chain(&current.scope.depends_on)
                    {
                        if !self.member_ready(&current.scope, id, now)? {
                            return Err(invalid(
                                "satisfaction requires satisfied finite members or current explicit maintenance checkpoints",
                            ));
                        }
                    }
                    for reference in &evidence {
                        if self.resources[&reference_key(reference)?].resolution
                            != ResourceResolution::Available
                        {
                            return Err(PersistenceError::precondition_failed(
                                "satisfaction evidence must be resolved by a native adapter. Check work.get for worker evidence",
                            ));
                        }
                        if reference.kind == ResourceKind::WorkUnit
                            && (reference.authority_id != self.domain.authority_id
                                || reference.id == work_unit_id
                                || self
                                    .work_units
                                    .get(&reference.id)
                                    .is_none_or(|u| u.state != WorkUnitState::Satisfied))
                        {
                            return Err(invalid(
                                "work unit evidence must identify a satisfied component",
                            ));
                        }
                    }
                }
                let revision = self.revision;
                let unit = self.active_unit(&work_unit_id)?;
                unit.state = if unit.owner_turn.is_some()
                    && state == WorkUnitState::NeedsAttention
                    && provenance.source == RecordSource::ModelInferred
                {
                    let turn = turn.ok_or_else(|| {
                        invalid("a blocker audit requires the assigning Assistant turn")
                    })?;
                    let prior = unit
                        .blocker_audit
                        .as_ref()
                        .filter(|_| {
                            unit.state_reason
                                .as_deref()
                                .is_some_and(|prior| same_blocker(prior, &reason))
                        });
                    let attempts =
                        prior.map_or(1, |p| (p.attempts + u8::from(p.last_turn != turn)).min(3));
                    unit.blocker_audit = Some(WorkBlockerAudit {
                        attempts,
                        last_turn: turn.to_owned(),
                    });
                    if attempts < 3 {
                        WorkUnitState::Active
                    } else {
                        WorkUnitState::NeedsAttention
                    }
                } else {
                    unit.blocker_audit = None;
                    state
                };
                unit.readiness = None;
                unit.state_reason = Some(reason);
                unit.state_evidence = evidence;
                unit.revision = revision;
                unit.updated_at = now;
                unit.provenance = provenance;
            }
            WorkGraphMutation::SetContact {
                work_unit_id,
                contact,
            } => {
                self.validate_contact(&contact)?;
                let unit = self
                    .work_units
                    .get_mut(&work_unit_id)
                    .ok_or_else(|| invalid("unknown work unit"))?;
                unit.contact = contact;
                unit.revision = self.revision;
                unit.updated_at = now;
                unit.provenance = provenance;
            }
            WorkGraphMutation::AttachConversation {
                work_unit_id,
                session,
            } => {
                self.validate_session(&session)?;
                let unit = self
                    .work_units
                    .get_mut(&work_unit_id)
                    .ok_or_else(|| invalid("unknown work unit"))?;
                if !unit.conversations.contains(&session) {
                    if unit.conversations.len() >= MAX_SCOPE_MEMBERS {
                        return Err(invalid("too many attached conversations"));
                    }
                    unit.conversations.push(session);
                }
                unit.revision = self.revision;
                unit.updated_at = now;
                unit.provenance = provenance;
            }
            WorkGraphMutation::RecordReadiness {
                work_unit_id,
                expected_scope_revision,
                condition,
                evidence,
                valid_for_seconds,
            } => {
                text(&condition, 4096)?;
                if !(1..=86400).contains(&valid_for_seconds)
                    || evidence.is_empty()
                    || evidence.len() > MAX_SCOPE_MEMBERS
                {
                    return Err(invalid(
                        "readiness requires evidence and a lifetime of 1–86400 seconds",
                    ));
                }
                let unit = self
                    .work_units
                    .get(&work_unit_id)
                    .ok_or_else(|| invalid("unknown work unit"))?;
                if unit.kind != WorkUnitKind::Maintenance
                    || unit.state != WorkUnitState::Active
                    || unit.scope_revision != expected_scope_revision
                {
                    return Err(error(
                        PersistenceErrorKind::Conflict,
                        "readiness requires an active maintenance unit at the exact scope revision",
                    ));
                }
                let mut resource_revisions = Vec::with_capacity(evidence.len());
                for (i, proof) in evidence.iter().enumerate() {
                    text(&proof.native_revision, 1024)?;
                    if !unit.scope.resources.contains(&proof.reference)
                        || proof.reference.authority_id != self.domain.authority_id
                        || evidence[..i].iter().any(|e| e.reference == proof.reference)
                    {
                        return Err(invalid(
                            "readiness evidence must be distinct local resources in the saved scope",
                        ));
                    }
                    let resource = self
                        .resources
                        .get(&reference_key(&proof.reference)?)
                        .ok_or_else(|| invalid("unrecorded readiness resource"))?;
                    if resource.resolution != ResourceResolution::Available
                        || resource.provenance.source != RecordSource::SystemEvent
                        || resource.native_revision.as_ref() != Some(&proof.native_revision)
                    {
                        return Err(invalid(
                            "readiness evidence requires the current adapter-owned native revision",
                        ));
                    }
                    resource_revisions.push(resource.revision);
                }
                let revision = self.revision;
                let unit = self.active_unit(&work_unit_id)?;
                unit.readiness = Some(WorkReadiness {
                    condition,
                    scope_revision: expected_scope_revision,
                    evidence,
                    resource_revisions,
                    observed_at: now,
                    expires_at: now + chrono::Duration::seconds(i64::from(valid_for_seconds)),
                });
                unit.revision = revision;
                unit.updated_at = now;
                unit.provenance = provenance;
            }
            WorkGraphMutation::SetBudget {
                work_unit_id,
                limits,
            } => {
                self.check_budget_limits(&limits, &self.budget_usage(&work_unit_id))?;
                let revision = self.revision;
                let unit = self.active_unit(&work_unit_id)?;
                unit.budget = Some(limits);
                unit.revision = revision;
                unit.updated_at = now;
                unit.provenance = provenance;
            }
            WorkGraphMutation::ReserveBudget {
                reservation_id,
                work_unit_id,
                execution,
                reserved_cost_microusd,
            } => {
                self.reserve_budget(
                    reservation_id,
                    work_unit_id,
                    execution,
                    reserved_cost_microusd,
                    provenance,
                    now,
                )?;
            }
            WorkGraphMutation::SettleBudget {
                reservation_id,
                disposition,
                actual_cost_microusd,
            } => {
                self.settle_budget(
                    &reservation_id,
                    disposition,
                    actual_cost_microusd,
                    provenance,
                )?;
            }
        }
        Ok(())
    }

    fn active_unit(&mut self, id: &str) -> Result<&mut WorkUnit> {
        let unit = self
            .work_units
            .get_mut(id)
            .ok_or_else(|| invalid("unknown work unit"))?;
        if unit.state.is_terminal() {
            return Err(error(
                PersistenceErrorKind::Conflict,
                "terminal work unit cannot be changed or implicitly reopened",
            ));
        }
        Ok(unit)
    }

    fn validate(&self) -> Result<()> {
        if self.journal.is_none() && self.commands.len() as u64 != self.revision {
            return Err(invalid(
                "work graph revision does not match committed history",
            ));
        }
        for (key, resource) in &self.resources {
            if key != &reference_key(&resource.reference)?
                || resource.revision == 0
                || resource.revision > self.revision
            {
                return Err(invalid("resource index or revision mismatch"));
            }
        }
        for (key, relationship) in &self.relationships {
            if key != &relationship.relationship_id
                || relationship.revision == 0
                || relationship.revision > self.revision
            {
                return Err(invalid("relationship index or revision mismatch"));
            }
            self.require_resource(&relationship.from, false)?;
            self.require_resource(&relationship.to, false)?;
        }
        for (id, unit) in &self.work_units {
            if id != &unit.work_unit_id
                || unit.revision == 0
                || unit.revision > self.revision
                || unit.scope_revision == 0
                || unit.scope_revision > unit.revision
            {
                return Err(invalid("work unit index or revision mismatch"));
            }
            self.require_resource(&work_reference(&self.domain, id), true)?;
            self.validate_scope(id, &unit.scope, false)?;
            self.validate_contact(&unit.contact)?;
            if unit.conversations.len() > MAX_SCOPE_MEMBERS {
                return Err(invalid("too many attached conversations"));
            }
            for (i, session) in unit.conversations.iter().enumerate() {
                self.validate_session(session)?;
                if unit.conversations[..i].contains(session) {
                    return Err(invalid("duplicate conversation attachment"));
                }
            }
            if let Some(origin) = &unit.origin
                && !unit.conversations.contains(origin)
            {
                return Err(invalid(
                    "work origin is missing its conversation attachment",
                ));
            }
            if let Some(checkpoint) = &unit.readiness {
                text(&checkpoint.condition, 4096)?;
                if unit.kind != WorkUnitKind::Maintenance
                    || unit.state != WorkUnitState::Active
                    || checkpoint.scope_revision != unit.scope_revision
                    || checkpoint.evidence.is_empty()
                    || checkpoint.evidence.len() > MAX_SCOPE_MEMBERS
                    || checkpoint.evidence.len() != checkpoint.resource_revisions.len()
                    || checkpoint.expires_at <= checkpoint.observed_at
                    || checkpoint.expires_at - checkpoint.observed_at > chrono::Duration::days(1)
                {
                    return Err(invalid("invalid saved readiness checkpoint"));
                }
                for (i, (proof, revision)) in checkpoint
                    .evidence
                    .iter()
                    .zip(&checkpoint.resource_revisions)
                    .enumerate()
                {
                    text(&proof.native_revision, 1024)?;
                    self.require_resource(&proof.reference, false)?;
                    if !unit.scope.resources.contains(&proof.reference)
                        || proof.reference.authority_id != self.domain.authority_id
                        || checkpoint.evidence[..i]
                            .iter()
                            .any(|e| e.reference == proof.reference)
                        || *revision == 0
                        || *revision > unit.revision
                    {
                        return Err(invalid("invalid saved readiness evidence"));
                    }
                }
            }
        }
        // Kahn's algorithm bounds work composition/dependency evaluation. The
        // ordinary semantic graph may contain cycles without this restriction.
        let mut incoming: BTreeMap<&str, usize> =
            self.work_units.keys().map(|id| (id.as_str(), 0)).collect();
        for unit in self.work_units.values() {
            for id in unit.scope.children.iter().chain(&unit.scope.depends_on) {
                *incoming
                    .get_mut(id.as_str())
                    .ok_or_else(|| invalid("missing dependency"))? += 1;
            }
        }
        let mut ready: Vec<&str> = incoming
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(id, _)| *id)
            .collect();
        let mut visited = 0;
        while let Some(id) = ready.pop() {
            visited += 1;
            let unit = &self.work_units[id];
            for child in unit.scope.children.iter().chain(&unit.scope.depends_on) {
                let count = incoming
                    .get_mut(child.as_str())
                    .ok_or_else(|| invalid("missing dependency"))?;
                *count -= 1;
                if *count == 0 {
                    ready.push(child);
                }
            }
        }
        if visited != self.work_units.len() {
            return Err(PersistenceError::precondition_failed(
                "work composition or dependency cycle",
            ));
        }
        for (id, command) in &self.commands {
            let expected = command.command.expected_revision;
            if let Some(admitted) = command.admitted_revision
                && (admitted <= expected
                    || command.provenance.source != RecordSource::ModelInferred
                    || !matches!(&command.command.mutation, WorkGraphMutation::SetState { work_unit_id, .. }
                        if self.work_units.get(work_unit_id).is_some_and(|u| u.owner_turn.is_some())))
            {
                return Err(invalid("invalid owner decision revision"));
            }
            if id != &command.receipt.command_id
                || id != &command.command.command_id
                || command.receipt.revision == 0
                || command.receipt.revision > self.revision
                || command.admitted_revision.unwrap_or(expected).checked_add(1)
                    != Some(command.receipt.revision)
                || command.receipt.replayed
                || command.digest != digest(&(&command.command, &command.provenance))?
            {
                return Err(invalid("invalid durable command receipt"));
            }
        }
        self.validate_reservations()?;
        self.validate_subscriptions()?;
        self.validate_provider_records()?;
        self.validate_provider_dispatches()?;
        self.validate_coordinator_wakes()?;
        Ok(())
    }
}
