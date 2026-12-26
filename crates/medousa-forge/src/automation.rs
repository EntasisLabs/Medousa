//! Inert, daemon-owned Forge automation projection. No executable targets or grants.
//! Call after releasing producer locks; restart and ordinary catch-up are identical.
mod facts;
use crate::{
    ForgeError, Result,
    events::TransitionEvent,
    execution::{ExecutionClass, MAX_STORE_PAYLOAD_BYTES},
    forge::Forge,
    model::{AcceptedDisposition, WorkId},
};
pub use facts::{Envelope, Fact, Origin};
use fs2::FileExt;
use medousa_store::{DurabilityLevel, StorePath};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const MAX_REVISIONS: usize = 64;
fn invalid(e: impl std::fmt::Display) -> ForgeError {
    ForgeError::Store(format!("automation: {e}"))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    Accepted {
        disposition: Option<AcceptedDisposition>,
    },
    Merged,
}
impl Predicate {
    pub fn matches(&self, fact: &Fact) -> bool {
        match (self, fact) {
            (Self::Merged, Fact::Merged { .. }) => true,
            (
                Self::Accepted { disposition },
                Fact::Accepted {
                    disposition: actual,
                },
            ) => disposition.is_none_or(|d| d == *actual),
            _ => false,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscription {
    id: String,
    revision: u64,
    after_seq: u64,
    predicate: Predicate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    DeniedNoGrant,
}

/// Identity is (event.workshop, event.id, subscription, revision), not status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dispatch {
    pub event: Envelope,
    pub subscription: String,
    pub revision: u64,
    pub status: Status,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u8,
    workshop: String,
    work_id: WorkId,
    subscriptions: Vec<Subscription>,
    dispatches: Vec<Dispatch>,
}

impl Ledger {
    fn latest(&self, id: &str, before: u64) -> Option<&Subscription> {
        self.subscriptions
            .iter()
            .rev()
            .find(|s| s.id == id && s.after_seq < before)
    }
    fn validate(&self, scope: &Projector, tail: u64) -> Result<()> {
        if self.version != 1
            || self.workshop != scope.workshop
            || self.work_id != scope.work_id
            || self.subscriptions.len() > MAX_REVISIONS
        {
            return Err(invalid("ledger scope or version mismatch"));
        }
        let mut revisions = std::collections::HashMap::new();
        let mut previous = 1;
        for s in &self.subscriptions {
            WorkId::parse_storage(&s.id).map_err(invalid)?;
            let revision = revisions.entry(&s.id).or_insert(0);
            *revision += 1;
            if s.revision != *revision || s.after_seq < previous || s.after_seq > tail {
                return Err(invalid("invalid subscription history"));
            }
            previous = s.after_seq;
        }
        Ok(())
    }
    // Deterministic order lets us verify the complete stored prefix against
    // authoritative facts before trusting any existing settlement.
    fn match_all(&mut self, facts: Vec<(u64, Envelope)>) -> Result<bool> {
        let old = self.dispatches.len();
        let mut count = 0;
        for (seq, event) in facts {
            for sub in &self.subscriptions {
                if !sub.predicate.matches(&event.fact)
                    || self
                        .latest(&sub.id, seq)
                        .is_none_or(|active| active.revision != sub.revision)
                {
                    continue;
                }
                if let Some(saved) = self.dispatches.get(count) {
                    if saved.event != event
                        || saved.subscription != sub.id
                        || saved.revision != sub.revision
                    {
                        return Err(invalid("dispatch identity mismatch"));
                    }
                } else {
                    self.dispatches.push(Dispatch {
                        event: event.clone(),
                        subscription: sub.id.clone(),
                        revision: sub.revision,
                        status: Status::Pending,
                    });
                }
                count += 1;
            }
        }
        if count < old {
            return Err(invalid("journal regressed"));
        }
        Ok(count != old)
    }
}

pub struct ScriptSource {
    pub events: Vec<TransitionEvent>,
    pub facts: Vec<(u64, Envelope)>,
}

/// Read the bounded authoritative journal and projected facts for a work item.
/// Caller must already be on the StoreIo lane.
pub fn script_source(
    forge: &Forge,
    workshop: &str,
    work_id: &WorkId,
    owner: &str,
) -> Result<ScriptSource> {
    WorkId::parse_storage(workshop).map_err(invalid)?;
    WorkId::parse_storage(work_id.as_str()).map_err(invalid)?;
    let store = forge.store();
    workshop_bound(store, workshop)?;
    if !store.item_exists(work_id) {
        return Err(ForgeError::WorkNotFound(work_id.clone()));
    }
    let events = {
        let _guard = store.lock_item(work_id)?;
        crate::compaction::replay_bounded(store, work_id)?
    };
    let item = crate::fold(&events)?;
    if item.owner != owner
        || item.id != *work_id
        || events.iter().enumerate().any(|(i, e)| {
            e.seq != i as u64 + 1
                || e.work_id != *work_id
                || e.schema_version != crate::events::EVENT_SCHEMA_VERSION
        })
    {
        return Err(invalid("source identity mismatch"));
    }
    let facts = facts::project(workshop, &events)?;
    Ok(ScriptSource { events, facts })
}

pub type ScriptProjection = (Vec<TransitionEvent>, Vec<(u64, Envelope)>);

/// Construct only from a trusted daemon Forge handle and its authenticated
/// workshop identity. First staging pins the root; no untrusted request API.
#[derive(Clone)]
pub struct Projector {
    forge: Arc<Forge>,
    workshop: String,
    work_id: WorkId,
}

impl Projector {
    pub fn new(forge: Arc<Forge>, workshop: String, work_id: WorkId) -> Result<Self> {
        WorkId::parse_storage(&workshop).map_err(invalid)?;
        WorkId::parse_storage(work_id.as_str()).map_err(invalid)?;
        Ok(Self {
            forge,
            workshop,
            work_id,
        })
    }
    /// Read the same bounded authoritative source without staging or changing
    /// inert receipts. Caller must already be on the StoreIo lane.
    pub fn script_source(&self, owner: &str) -> Result<ScriptProjection> {
        let source = script_source(&self.forge, &self.workshop, &self.work_id, owner)?;
        Ok((source.events, source.facts))
    }
    /// Stage an inert revision with compare-and-set semantics (zero for new).
    pub async fn stage(&self, id: String, expected: u64, predicate: Predicate) -> Result<u64> {
        WorkId::parse_storage(&id).map_err(invalid)?;
        self.run(Some((id, expected, predicate)))
            .await
            .map(|(revision, _)| revision)
    }
    /// Returns the full audit history, NOT a list of work to execute.
    pub async fn reconcile(&self) -> Result<Vec<Dispatch>> {
        self.run(None).await.map(|(_, rows)| rows)
    }
    async fn run(&self, change: Option<(String, u64, Predicate)>) -> Result<(u64, Vec<Dispatch>)> {
        let service = self
            .forge
            .execution()
            .ok_or_else(|| invalid("execution service required"))?;
        let this = self.clone();
        service
            .run(
                ExecutionClass::StoreIo,
                MAX_STORE_PAYLOAD_BYTES,
                move || this.update(change),
            )
            .await
    }
    fn update(&self, change: Option<(String, u64, Predicate)>) -> Result<(u64, Vec<Dispatch>)> {
        let store = self.forge.store();
        let root = store.store_root();
        let tx = store.transaction();
        let bound = workshop_bound(store, &self.workshop)?;
        if !bound && change.is_none() {
            return Ok((0, vec![]));
        }
        if !store.item_dir(&self.work_id).is_dir() {
            return Err(ForgeError::WorkNotFound(self.work_id.clone()));
        }
        let key = self.work_id.storage_key();
        let lock = root
            .open_lock_file(&StorePath::parse(&format!("automation/{key}.lock")).map_err(invalid)?)
            .map_err(invalid)?;
        lock.lock_exclusive()?;
        let path = StorePath::parse(&format!("automation/{key}.json")).map_err(invalid)?;
        let mut ledger: Ledger = match root.read_limited(&path, MAX_STORE_PAYLOAD_BYTES as u64) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.is_not_found() && change.is_some() => Ledger {
                version: 1,
                workshop: self.workshop.clone(),
                work_id: self.work_id.clone(),
                subscriptions: vec![],
                dispatches: vec![],
            },
            Err(e) if e.is_not_found() => return Ok((0, vec![])),
            Err(e) => return Err(invalid(e)),
        };
        let events = {
            let _item = store.lock_item(&self.work_id)?;
            crate::compaction::replay_bounded(store, &self.work_id)?
        };
        let tail = events
            .last()
            .ok_or_else(|| ForgeError::WorkNotFound(self.work_id.clone()))?
            .seq;
        if events.iter().enumerate().any(|(i, e)| {
            e.work_id != self.work_id
                || e.schema_version != crate::events::EVENT_SCHEMA_VERSION
                || e.seq != i as u64 + 1
        }) {
            return Err(invalid("journal scope or sequence mismatch"));
        }
        ledger.validate(self, tail)?;
        let save = |ledger: &Ledger| -> Result<()> {
            let bytes = serde_json::to_vec(ledger)?;
            if bytes.len() > MAX_STORE_PAYLOAD_BYTES {
                return Err(invalid("ledger capacity exceeded"));
            }
            tx.replace_snapshot(&path, &bytes, DurabilityLevel::Synced)
                .map_err(invalid)?;
            Ok(())
        };
        let changed = ledger.match_all(facts::project(&self.workshop, &events)?)?;
        if let Some((id, expected, predicate)) = change {
            if ledger.subscriptions.len() >= MAX_REVISIONS
                || ledger.latest(&id, u64::MAX).map_or(0, |s| s.revision) != expected
            {
                return Err(invalid("revision conflict or limit"));
            }
            if !bound {
                let binding = StorePath::parse("automation-workshop").map_err(invalid)?;
                // A racing first writer may have pinned this root. Never
                // replace the binding, even on an ambiguous publish result.
                tx.create_only(&binding, self.workshop.as_bytes(), DurabilityLevel::Synced)
                    .map_err(invalid)?;
            }
            ledger.subscriptions.push(Subscription {
                id,
                revision: expected + 1,
                after_seq: tail,
                predicate,
            });
            save(&ledger)?;
            return Ok((expected + 1, vec![]));
        }
        if changed {
            save(&ledger)?;
        }
        // No approved run authority exists in 1A. Persist each decision so a
        // crash between subscribers does not reopen a settled identity.
        for i in 0..ledger.dispatches.len() {
            if ledger.dispatches[i].status == Status::Pending {
                ledger.dispatches[i].status = Status::DeniedNoGrant;
                save(&ledger)?;
            }
        }
        Ok((0, ledger.dispatches))
    }
}

fn workshop_bound(store: &crate::store::FsWorkStore, workshop: &str) -> Result<bool> {
    let binding = StorePath::parse("automation-workshop").map_err(invalid)?;
    match store.store_root().read_limited(&binding, 128) {
        Ok(bytes) if bytes == workshop.as_bytes() => Ok(true),
        Ok(_) => Err(invalid("workshop mismatch")),
        Err(e) if e.is_not_found() => Ok(false),
        Err(e) => Err(invalid(e)),
    }
}

/// Startup catch-up for a daemon-owned root. Discover only existing ledgers;
/// do not rely on a catalog snapshot, producer wake or process-local cursor.
/// Attempt every ledger even when one is damaged, then report the first error.
pub async fn recover_workshop(forge: Arc<Forge>, workshop: String) -> Result<usize> {
    WorkId::parse_storage(&workshop).map_err(invalid)?;
    let service = forge
        .execution()
        .ok_or_else(|| invalid("execution service required"))?;
    let source = forge.clone();
    let expected = workshop.clone();
    let (ids, mut failure) = service
        .run(
            ExecutionClass::StoreIo,
            MAX_STORE_PAYLOAD_BYTES,
            move || {
                let root = source.store().store_root();
                if !workshop_bound(source.store(), &expected)? {
                    return Ok((vec![], None));
                }
                let dir = StorePath::parse("automation").map_err(invalid)?;
                if !root.is_dir(&dir).map_err(invalid)? {
                    return Ok((vec![], None));
                }
                let mut ids = Vec::new();
                let mut failure = None;
                for entry in root.list_directory_utf8(&dir).map_err(invalid)? {
                    let Some(key) = entry.name.strip_suffix(".json") else {
                        continue;
                    };
                    let load = || -> Result<WorkId> {
                        let path = StorePath::parse(&format!("automation/{}", entry.name))
                            .map_err(invalid)?;
                        let data = root
                            .read_limited(&path, MAX_STORE_PAYLOAD_BYTES as u64)
                            .map_err(invalid)?;
                        let ledger: Ledger = serde_json::from_slice(&data)?;
                        if ledger.workshop != expected || ledger.work_id.storage_key() != key {
                            return Err(invalid("ledger path mismatch"));
                        }
                        WorkId::parse_storage(ledger.work_id.as_str()).map_err(invalid)
                    };
                    match load() {
                        Ok(id) => ids.push(id),
                        Err(e) => {
                            failure.get_or_insert(e);
                        }
                    }
                }
                Ok((ids, failure))
            },
        )
        .await?;
    for id in &ids {
        let p = Projector::new(forge.clone(), workshop.clone(), id.clone())?;
        if let Err(e) = p.reconcile().await {
            failure.get_or_insert(e);
        }
    }
    failure.map_or(Ok(ids.len()), Err)
}
