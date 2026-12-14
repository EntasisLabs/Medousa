//! Daemon-owned Forge automation event projection.
//! Reads committed work journals on the StoreIo lane and projects verified
//! `Accepted` / `Merged` facts without staging side effects.
mod facts;

use crate::{ForgeError, Result, events::TransitionEvent, forge::Forge, model::WorkId};
pub use facts::{Envelope, Fact, Origin};

fn invalid(e: impl std::fmt::Display) -> ForgeError {
    ForgeError::Store(format!("automation: {e}"))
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
