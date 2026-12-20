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
async fn raw_and_versioned_consumers_share_the_persisted_name_explicitly() {
    let runtime = StasisRuntime::in_memory().await.unwrap();
    runtime.register_legacy_handler(RawEcho).unwrap();
    runtime.register_consumer(Consumer).unwrap();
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

    let typed = runtime
        .enqueue_job(Echo("typed".into()))
        .job_id("typed")
        .submit()
        .await
        .unwrap();
    runtime.process_once("default", "worker").await.unwrap();
    assert!(
        matches!(typed.result().await.unwrap(), JobOutcome::Succeeded(value) if value == "typed")
    );
    assert!(runtime.register_handler(RawEcho).is_err());
}

#[tokio::test]
async fn conditional_cancellation_respects_pending_state_and_incarnation() {
    use stasis::domain::runtime::job::CancelOutcome;
    let runtime = StasisRuntime::in_memory().await.unwrap();
    let states = [JobState::Enqueued, JobState::Leased];
    for id in ["queued", "race", "leased"] {
        runtime.enqueue(legacy_job(id)).await.unwrap();
        let observed = runtime.get_job(id).await.unwrap().unwrap();
        assert!(matches!(
            runtime
                .cancel_if(id, observed.incarnation + 1, &states)
                .await
                .unwrap(),
            CancelOutcome::StaleIncarnation
        ));
        #[allow(irrefutable_let_patterns)]
        let RuntimeComposition::InMemory(inner) = runtime.runtime() else {
            panic!("expected memory")
        };
        if id != "queued" {
            let mut leased = inner
                .job_store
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
            assert_eq!(leased.id, id);
            if id == "race" {
                leased.state = JobState::Running;
                inner.job_store.save(leased).await.unwrap();
                assert!(matches!(
                    runtime
                        .cancel_if(id, observed.incarnation, &states)
                        .await
                        .unwrap(),
                    CancelOutcome::DisallowedState(JobState::Running)
                ));
                assert_eq!(
                    runtime.get_job(id).await.unwrap().unwrap().state,
                    JobState::Running
                );
                continue;
            }
        }
        assert!(matches!(
            runtime
                .cancel_if(id, observed.incarnation, &states)
                .await
                .unwrap(),
            CancelOutcome::Committed(_)
        ));
        assert!(matches!(
            runtime
                .cancel_if(id, observed.incarnation, &states)
                .await
                .unwrap(),
            CancelOutcome::AlreadyCanceled
        ));
        assert_eq!(
            runtime.get_job(id).await.unwrap().unwrap().state,
            JobState::Canceled
        );
    }
}
