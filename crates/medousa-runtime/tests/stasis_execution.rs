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
