//! Non-executable automation admission. No inbound trigger, queue worker or
//! registration path. Retain both tables for the entire replay horizon.
use medousa_forge::{automation::Envelope, model::WorkId};
use sha2::{Digest, Sha256};
use stasis::{
    domain::{
        errors::StasisError,
        runtime::job::{Job, NewJob},
    },
    infrastructure::runtime::surreal_job_store::SurrealJobStore,
    ports::outbound::runtime::job_store::JobStore,
};
use surrealdb::{Surreal, engine::any::Any};

const JOBS: &str = "medousa_inert_job_v1";
const KIND: &str = "medousa.automation.inert.v1";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid admission scope")]
    Scope,
    #[error("dispatch identity already bound to different input")]
    Conflict,
    #[error("admission not confirmed; reconcile the same key")]
    Unknown,
    #[error(transparent)]
    Store(#[from] StasisError),
    #[error(transparent)]
    Database(#[from] surrealdb::Error),
    #[error(transparent)]
    Encoding(#[from] serde_json::Error),
}

/// Scope comes from the trusted owner, not the event. This adapter writes
/// inert jobs; use a dedicated database because Stasis also initializes
/// shared execution tables and reconciles legacy records.
#[derive(Clone)]
pub struct InertAdmission {
    jobs: SurrealJobStore,
    workshop: String,
    work: WorkId,
}

impl InertAdmission {
    pub async fn open(db: Surreal<Any>, workshop: String, work: WorkId) -> Result<Self, Error> {
        WorkId::parse_storage(&workshop).map_err(|_| Error::Scope)?;
        WorkId::parse_storage(work.as_str()).map_err(|_| Error::Scope)?;
        db.query("DEFINE TABLE IF NOT EXISTS medousa_inert_receipt_v1 SCHEMALESS")
            .await?
            .check()?;
        let jobs = SurrealJobStore::with_table(db, JOBS);
        jobs.initialize_execution_schema().await?;
        Ok(Self {
            jobs,
            workshop,
            work,
        })
    }

    /// The receipt is a reservation, never an acknowledgement. Even on an
    /// ambiguous CREATE result, only matching durable readback can proceed.
    async fn reserve(
        &self,
        event: &Envelope,
        subscriber: &str,
        revision: u64,
    ) -> Result<Job, Error> {
        WorkId::parse_storage(subscriber).map_err(|_| Error::Scope)?;
        if revision == 0
            || event.version != 1
            || event.workshop != self.workshop
            || event.work_id != self.work
            || !event.id.starts_with(&format!("{}:", self.work))
        {
            return Err(Error::Scope);
        }
        let key = serde_json::to_vec(&(KIND, &self.workshop, &event.id, subscriber, revision))?;
        let id = format!("automation-v1-{:x}", Sha256::digest(key));
        let input = serde_json::to_string(&(KIND, event, subscriber, revision))?;
        let db = self.jobs.db();
        let create = db
            .query("CREATE type::record('medousa_inert_receipt_v1',$key) SET binding = $input")
            .bind(("key", id.clone()))
            .bind(("input", input.clone()))
            .await
            .and_then(|r| r.check());
        let stored: Vec<String> = db
            .query("SELECT VALUE binding FROM type::record('medousa_inert_receipt_v1',$key)")
            .bind(("key", id.clone()))
            .await?
            .check()?
            .take(0)?;
        match stored.as_slice() {
            [value] if value == &input => (),
            [] => {
                create?;
                return Err(Error::Unknown);
            }
            _ => return Err(Error::Conflict),
        }
        Ok(NewJob {
            id: id.clone(),
            queue: KIND.into(),
            job_type: KIND.into(),
            payload_ref: format!("{id}:sha256:{:x}", Sha256::digest(input.as_bytes())),
            priority: 0,
            max_attempts: 1,
            idempotency_key: id.clone(),
            correlation_id: self.work.to_string(),
            causation_id: event.id.clone(),
            trace_id: id,
            input_provenance: None,
            placement: Default::default(),
            scheduled_at: event.at,
            backoff_policy: Default::default(),
        }
        .into_job())
    }

    /// Returns the existing Job including its current state. Never save/upsert
    /// on retry. A checked CREATE can race another writer or lose its reply;
    /// read back the winner, including its Stasis-assigned incarnation.
    pub async fn admit_or_get(
        &self,
        event: &Envelope,
        subscriber: &str,
        revision: u64,
    ) -> Result<Job, Error> {
        let expected = self.reserve(event, subscriber, revision).await?;
        let actual = match self.jobs.get(&expected.id).await? {
            Some(job) => job,
            None => {
                let write = self.jobs.insert(expected.clone()).await;
                match self.jobs.get(&expected.id).await? {
                    Some(job) => job,
                    None => {
                        write?;
                        return Err(Error::Unknown);
                    }
                }
            }
        };
        if actual.id != expected.id
            || actual.idempotency_key != expected.idempotency_key
            || actual.queue != expected.queue
            || actual.job_type != expected.job_type
            || actual.payload_ref != expected.payload_ref
            || actual.correlation_id != expected.correlation_id
            || actual.causation_id != expected.causation_id
            || actual.trace_id != expected.trace_id
            || actual.max_attempts != expected.max_attempts
            || actual.priority != expected.priority
            || actual.backoff_policy != expected.backoff_policy
            || actual.input_provenance.is_some()
            || !actual.placement.is_unrestricted()
        {
            return Err(Error::Conflict);
        }
        Ok(actual)
    }
}

#[cfg(test)]
mod tests;
