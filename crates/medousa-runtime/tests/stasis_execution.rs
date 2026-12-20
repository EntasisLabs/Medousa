//! Contract test for the execution substrate without daemon resources.
use serde::{Deserialize, Serialize};
use stasis::prelude::*;

#[derive(Clone, Debug, Serialize, Deserialize, StasisJob)]
#[stasis_job(name = "fixture.echo", version = 1, output = String)]
struct Echo(String);

struct Consumer;

#[async_trait]
impl JobConsumer<Echo> for Consumer {
    async fn consume(&self, job: Echo, _: JobContext) -> JobResult<String> {
        Ok(job.0)
    }
}

#[tokio::test]
async fn typed_submission_and_incarnation() {
    let runtime = StasisRuntime::in_memory().await.unwrap();
    runtime.register_consumer(Consumer).unwrap();
    let handle = runtime
        .enqueue_job(Echo("hello".into()))
        .job_id("fixture")
        .submit()
        .await
        .unwrap();
    let retry = runtime
        .enqueue_job(Echo("hello".into()))
        .job_id("fixture")
        .submit()
        .await
        .unwrap();
    assert_eq!(handle.incarnation(), retry.incarnation());
    runtime
        .process_once("default", "fixture-worker")
        .await
        .unwrap();
    assert!(matches!(handle.result().await.unwrap(), JobOutcome::Succeeded(s) if s == "hello"));
    assert!(runtime.delete(handle.id()).await.unwrap());
    let replacement = runtime
        .enqueue_job(Echo("new".into()))
        .job_id("fixture")
        .submit()
        .await
        .unwrap();
    assert_ne!(handle.incarnation(), replacement.incarnation());
    assert!(handle.cancel().await.is_err());
    assert!(replacement.cancel().await.unwrap());
}

use stasis::application::runtime::in_memory_runtime::{JobExecutionOutcome, JobHandler};
use stasis::domain::runtime::job::{Job, JobState, NewJob};
use stasis::domain::runtime::placement::WorkerCapabilities;
use stasis::ports::outbound::runtime::job_store::JobStore;

struct RawEcho;

#[async_trait]
impl JobHandler for RawEcho {
    fn job_type(&self) -> &'static str {
        "fixture.echo"
    }

    async fn execute(&self, job: &Job) -> Result<JobExecutionOutcome> {
        let echo: Echo = serde_json::from_str(&job.payload_ref)
            .map_err(|err| StasisError::PortFailure(err.to_string()))?;
        Ok(JobExecutionOutcome::Success {
            output_provenance: None,
            execution_id: Some(job.id.clone()),
            diagnostics: Some(serde_json::json!({"echo": echo.0}).to_string()),
        })
    }
}

fn legacy_job(id: &str) -> NewJob {
    NewJob {
        id: id.into(),
        queue: "default".into(),
        job_type: "fixture.echo".into(),
        payload_ref: serde_json::to_string(&Echo("legacy".into())).unwrap(),
        priority: 0,
        max_attempts: 1,
        idempotency_key: id.into(),
        correlation_id: id.into(),
        causation_id: id.into(),
        trace_id: id.into(),
        input_provenance: None,
        placement: Default::default(),
        scheduled_at: chrono::Utc::now(),
        backoff_policy: Default::default(),
    }
}

#[tokio::test]
async fn raw_and_versioned_consumers_cannot_share_the_persisted_name() {
    let runtime = StasisRuntime::in_memory().await.unwrap();
    runtime.register_handler(RawEcho).unwrap();
    assert!(runtime.register_consumer(Consumer).is_err());
    runtime.enqueue(legacy_job("legacy")).await.unwrap();
    runtime.process_once("default", "worker").await.unwrap();
    assert_eq!(
        runtime.get_job("legacy").await.unwrap().unwrap().state,
        JobState::Succeeded
    );
    let attempts = runtime.list_job_attempts("legacy").await.unwrap();
    assert_eq!(
        attempts.last().unwrap().diagnostics.as_deref(),
        Some(r#"{"echo":"legacy"}"#)
    );

    let runtime = StasisRuntime::in_memory().await.unwrap();
    // The exact same persisted raw input, now handled by a typed-only registry.
    runtime.enqueue(legacy_job("legacy")).await.unwrap();
    runtime.register_consumer(Consumer).unwrap();
    assert!(runtime.register_handler(RawEcho).is_err());
    runtime.process_once("default", "worker").await.unwrap();
    assert_eq!(
        runtime.get_job("legacy").await.unwrap().unwrap().state,
        JobState::DeadLetter
    );
}

#[tokio::test]
async fn native_cancellation_has_no_pending_state_predicate() {
    let runtime = StasisRuntime::in_memory().await.unwrap();
    runtime.enqueue(legacy_job("race")).await.unwrap();
    #[allow(irrefutable_let_patterns)]
    let RuntimeComposition::InMemory(inner) = runtime.runtime() else {
        panic!("expected in-memory backend");
    };
    let store = &inner.job_store;
    let queued = store.get("race").await.unwrap().unwrap();
    let mut canceled = queued.clone();
    canceled.state = JobState::Canceled;
    assert!(store.save(canceled).await.is_err());
    assert_eq!(
        store.get("race").await.unwrap().unwrap().state,
        JobState::Enqueued
    );
    // Simulate the worker winning the race after the product authorized a queued job.
    let leased = store
        .lease_due(
            "default",
            "worker",
            chrono::Utc::now(),
            60,
            &WorkerCapabilities::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let mut running = leased;
    running.state = JobState::Running;
    store.save(running).await.unwrap();
    let mut obsolete = queued.clone();
    obsolete.state = JobState::Canceled;
    assert!(store.save(obsolete).await.is_err());
    assert_eq!(
        store.get("race").await.unwrap().unwrap().state,
        JobState::Running
    );
    // Even the incarnation-fenced operation permits the now-running job.
    assert!(
        store
            .cancel_execution_fenced("race", &queued.job_type, None, Some(queued.incarnation))
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store.get("race").await.unwrap().unwrap().state,
        JobState::Canceled
    );
}
