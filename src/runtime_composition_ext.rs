//! Mechanical dispatch shared by Stasis runtime
//! compositions. Domain policy stays at the call site.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use stasis::domain::runtime::job::{Job, JobState, NewJob};
use stasis::domain::runtime::job_attempt::JobAttempt;
use stasis::domain::runtime::outbox::OutboxEvent;
use stasis::domain::runtime::recurring::RecurringDefinition;
use stasis::ports::outbound::runtime::job_attempt_store::JobAttemptStore;
use stasis::ports::outbound::runtime::job_store::JobStore;
use stasis::ports::outbound::runtime::outbox_store::OutboxStore;
use stasis::ports::outbound::runtime::recurring_store::RecurringStore;
use stasis::prelude::{Result, RuntimeComposition};

/// Process one default-queue job through either supported runtime backend.
pub async fn process_once(
    runtime: &RuntimeComposition,
    worker_id: &str,
) -> anyhow::Result<Option<String>> {
    let now = Utc::now();
    let result = match runtime {
        #[cfg(feature = "full-daemon")]
        RuntimeComposition::Sqlite(runtime) => {
            runtime.process_once("default", worker_id, now).await?
        }
        RuntimeComposition::InMemory(runtime) => {
            runtime.process_once("default", worker_id, now).await?
        }
        RuntimeComposition::Surreal(runtime) => {
            runtime.process_once("default", worker_id, now).await?
        }
    };
    Ok(result)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeRecoveryReport {
    pub materialized: usize,
    pub processed_job_ids: Vec<String>,
    /// The bounded wake pass consumed its full allowance. Any remaining work
    /// stays durable in Stasis for the next foreground recovery pass.
    pub job_limit_reached: bool,
}

/// Reconcile durable work after a deployment was unavailable.
///
/// Stasis owns due-definition leasing, missed-run coalescing, idempotency, and
/// retry state. Mobile hosts only trigger that existing policy on boot/wake and
/// perform a bounded number of canonical worker passes.
pub async fn reconcile_after_unavailability(
    runtime: &RuntimeComposition,
    scheduler_id: &str,
    worker_id: &str,
    max_jobs: usize,
) -> anyhow::Result<RuntimeRecoveryReport> {
    let materialized = runtime
        .materialize_recurring_now(scheduler_id)
        .await
        .map_err(anyhow::Error::new)?;
    let mut processed_job_ids = Vec::with_capacity(max_jobs.min(materialized));
    while processed_job_ids.len() < max_jobs {
        let Some(job_id) = process_once(runtime, worker_id).await? else {
            break;
        };
        processed_job_ids.push(job_id);
    }
    Ok(RuntimeRecoveryReport {
        materialized,
        job_limit_reached: max_jobs > 0 && processed_job_ids.len() == max_jobs,
        processed_job_ids,
    })
}

#[async_trait]
pub trait RuntimeCompositionExt {
    async fn get_job(&self, job_id: &str) -> Result<Option<Job>>;
    async fn save_job(&self, job: Job) -> Result<()>;
    async fn list_jobs_by_state(&self, state: JobState) -> Result<Vec<Job>>;
    async fn list_job_attempts(&self, job_id: &str) -> Result<Vec<JobAttempt>>;
    async fn replay_dead_letter_now(&self, job_id: &str) -> Result<bool>;
    async fn materialize_recurring_now(&self, scheduler_id: &str) -> Result<usize>;
    async fn enqueue_job(&self, job: NewJob) -> Result<()>;
    async fn list_recurring(&self) -> Result<Vec<RecurringDefinition>>;
    async fn save_recurring(&self, definition: RecurringDefinition) -> Result<()>;
    async fn register_recurring(&self, definition: RecurringDefinition) -> Result<()>;
    async fn list_pending_outbox_events(&self, limit: usize) -> Result<Vec<OutboxEvent>>;
    async fn lease_due_recurring(
        &self,
        now: DateTime<Utc>,
        scheduler_id: &str,
        lease_seconds: i64,
    ) -> Result<Vec<RecurringDefinition>>;
}

#[async_trait]
impl RuntimeCompositionExt for RuntimeComposition {
    async fn get_job(&self, job_id: &str) -> Result<Option<Job>> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.job_store.get(job_id).await,
            Self::InMemory(runtime) => runtime.job_store.get(job_id).await,
            Self::Surreal(runtime) => runtime.job_store.get(job_id).await,
        }
    }

    async fn save_job(&self, job: Job) -> Result<()> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.job_store.save(job).await,
            Self::InMemory(runtime) => runtime.job_store.save(job).await,
            Self::Surreal(runtime) => runtime.job_store.save(job).await,
        }
    }

    async fn list_jobs_by_state(&self, state: JobState) -> Result<Vec<Job>> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.job_store.list_by_state(state).await,
            Self::InMemory(runtime) => runtime.job_store.list_by_state(state).await,
            Self::Surreal(runtime) => runtime.job_store.list_by_state(state).await,
        }
    }

    async fn list_job_attempts(&self, job_id: &str) -> Result<Vec<JobAttempt>> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.job_attempt_store.list_by_job_id(job_id).await,
            Self::InMemory(runtime) => runtime.job_attempt_store.list_by_job_id(job_id).await,
            Self::Surreal(runtime) => runtime.job_attempt_store.list_by_job_id(job_id).await,
        }
    }

    async fn replay_dead_letter_now(&self, job_id: &str) -> Result<bool> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.replay_dead_letter_now(job_id).await,
            Self::InMemory(runtime) => runtime.replay_dead_letter_now(job_id).await,
            Self::Surreal(runtime) => runtime.replay_dead_letter_now(job_id).await,
        }
    }

    async fn materialize_recurring_now(&self, scheduler_id: &str) -> Result<usize> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.materialize_recurring_now(scheduler_id).await,
            Self::InMemory(runtime) => runtime.materialize_recurring_now(scheduler_id).await,
            Self::Surreal(runtime) => runtime.materialize_recurring_now(scheduler_id).await,
        }
    }

    async fn enqueue_job(&self, job: NewJob) -> Result<()> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.enqueue(job).await,
            Self::InMemory(runtime) => runtime.enqueue(job).await,
            Self::Surreal(runtime) => runtime.enqueue(job).await,
        }
    }

    async fn list_recurring(&self) -> Result<Vec<RecurringDefinition>> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.recurring_store.list().await,
            Self::InMemory(runtime) => runtime.recurring_store.list().await,
            Self::Surreal(runtime) => runtime.recurring_store.list().await,
        }
    }

    async fn save_recurring(&self, definition: RecurringDefinition) -> Result<()> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.recurring_store.save(definition).await,
            Self::InMemory(runtime) => runtime.recurring_store.save(definition).await,
            Self::Surreal(runtime) => runtime.recurring_store.save(definition).await,
        }
    }

    async fn register_recurring(&self, definition: RecurringDefinition) -> Result<()> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.register_recurring(definition).await,
            Self::InMemory(runtime) => runtime.register_recurring(definition).await,
            Self::Surreal(runtime) => runtime.register_recurring(definition).await,
        }
    }

    async fn list_pending_outbox_events(&self, limit: usize) -> Result<Vec<OutboxEvent>> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => runtime.outbox_store.list_pending(limit).await,
            Self::InMemory(runtime) => runtime.outbox_store.list_pending(limit).await,
            Self::Surreal(runtime) => runtime.outbox_store.list_pending(limit).await,
        }
    }

    async fn lease_due_recurring(
        &self,
        now: DateTime<Utc>,
        scheduler_id: &str,
        lease_seconds: i64,
    ) -> Result<Vec<RecurringDefinition>> {
        match self {
            #[cfg(feature = "full-daemon")]
            Self::Sqlite(runtime) => {
                runtime
                    .recurring_store
                    .lease_due(now, scheduler_id, lease_seconds)
                    .await
            }
            Self::InMemory(runtime) => {
                runtime
                    .recurring_store
                    .lease_due(now, scheduler_id, lease_seconds)
                    .await
            }
            Self::Surreal(runtime) => {
                runtime
                    .recurring_store
                    .lease_due(now, scheduler_id, lease_seconds)
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use stasis::application::runtime::in_memory_runtime::InMemoryRuntime;
    use stasis::domain::runtime::job::{BackoffPolicy, NewJob};
    use stasis::prelude::RuntimeComposition;

    use super::RuntimeCompositionExt;

    #[tokio::test]
    async fn common_job_operations_dispatch_through_in_memory_runtime() {
        let runtime = RuntimeComposition::InMemory(InMemoryRuntime::new());
        let job = NewJob {
            id: "job-ext-test".to_string(),
            queue: "default".to_string(),
            job_type: "test.job".to_string(),
            payload_ref: "payload".to_string(),
            priority: 1,
            max_attempts: 1,
            idempotency_key: "idem-job-ext-test".to_string(),
            correlation_id: "corr-job-ext-test".to_string(),
            causation_id: "test".to_string(),
            trace_id: "trace-job-ext-test".to_string(),
            input_provenance: None,
            placement: stasis::domain::runtime::placement::PlacementConstraints::unrestricted(),
            scheduled_at: Utc::now(),
            backoff_policy: BackoffPolicy::default(),
        };

        runtime.enqueue_job(job).await.expect("enqueue");
        let stored = runtime
            .get_job("job-ext-test")
            .await
            .expect("get")
            .expect("stored job");
        assert_eq!(stored.job_type, "test.job");
    }
}
