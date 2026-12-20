//! Stasis job handler: prune stale HTML artifact index rows and unreferenced payloads.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::json;
use stasis::application::runtime::in_memory_runtime::{JobExecutionOutcome, JobHandler};
use stasis::domain::runtime::job::Job;
use stasis::prelude::{Result as StasisResult, RuntimeComposition, StasisError};

pub const ARTIFACT_MAINTENANCE_JOB_TYPE: &str = "workflow.medousa.artifact_maintenance";

pub const DEFAULT_MAX_AGE_DAYS: i64 = 90;
pub const DEFAULT_MAX_PER_SESSION: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactMaintenanceJobPayload {
    #[serde(default = "default_max_per_session")]
    pub max_per_session: usize,
    #[serde(default = "default_max_age_days")]
    pub max_age_days: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

fn default_max_per_session() -> usize {
    DEFAULT_MAX_PER_SESSION
}

fn default_max_age_days() -> i64 {
    DEFAULT_MAX_AGE_DAYS
}

impl ArtifactMaintenanceJobPayload {
    pub fn new(max_age_days: i64, max_per_session: usize) -> Self {
        Self {
            max_per_session,
            max_age_days,
            display_name: Some("Presentation cleanup".to_string()),
        }
    }

    pub fn to_payload_ref(&self) -> StasisResult<String> {
        serde_json::to_string(self).map_err(|err| {
            StasisError::PortFailure(format!(
                "failed to encode artifact maintenance payload: {err}"
            ))
        })
    }
}

pub async fn register_artifact_maintenance_handler(
    composition: &RuntimeComposition,
) -> anyhow::Result<()> {
    let handler = ArtifactMaintenanceJobHandler;
    stasis::prelude::RuntimeSdk::new(composition.clone()).register_handler(handler)?;
    Ok(())
}

struct ArtifactMaintenanceJobHandler;

#[async_trait]
impl JobHandler for ArtifactMaintenanceJobHandler {
    fn job_type(&self) -> &'static str {
        ARTIFACT_MAINTENANCE_JOB_TYPE
    }

    async fn execute(&self, job: &Job) -> StasisResult<JobExecutionOutcome> {
        let payload: ArtifactMaintenanceJobPayload = serde_json::from_str(&job.payload_ref)
            .map_err(|err| {
                StasisError::PortFailure(format!(
                    "invalid artifact maintenance payload for job {}: {err}",
                    job.id
                ))
            })?;

        let max_per_session = payload.max_per_session.clamp(1, 10_000);
        let max_age_days = payload.max_age_days.clamp(1, 3650);

        let report = tokio::task::spawn_blocking(move || {
            crate::artifact_store::run_artifact_maintenance(max_per_session, max_age_days)
        })
        .await
        .map_err(|err| StasisError::PortFailure(format!("artifact maintenance join error: {err}")))?
        .map_err(StasisError::PortFailure)?;

        let diagnostics = json!({
            "records_before": report.records_before,
            "records_after": report.records_after,
            "missing_payload_pruned": report.missing_payload_pruned,
            "deduped_records_pruned": report.deduped_records_pruned,
            "retention_pruned": report.retention_pruned,
            "payload_files_deleted": report.payload_files_deleted,
            "max_age_days": max_age_days,
            "max_per_session": max_per_session,
        })
        .to_string();

        Ok(JobExecutionOutcome::Success {
            output_provenance: None,
            execution_id: Some(job.id.clone()),
            diagnostics: Some(diagnostics),
        })
    }
}

#[cfg(all(test, feature = "full-daemon"))]
mod compatibility_tests {
    use super::*;
    use chrono::{Duration, Utc};
    use stasis::domain::runtime::job::JobState;
    use stasis::prelude::{JobConsumer, JobContext, JobResult, RuntimeSdk, StasisJob};

    // Model the proposed in-place typed registration with the exact production
    // payload and name. Never run maintenance against the workshop's artifacts.
    #[derive(Clone, Debug, Serialize, Deserialize, StasisJob)]
    #[serde(transparent)]
    #[stasis_job(name = "workflow.medousa.artifact_maintenance", version = 1, output = serde_json::Value)]
    struct TypedMaintenance(ArtifactMaintenanceJobPayload);

    struct TypedProbe;

    #[async_trait]
    impl JobConsumer<TypedMaintenance> for TypedProbe {
        async fn consume(
            &self,
            job: TypedMaintenance,
            _: JobContext,
        ) -> JobResult<serde_json::Value> {
            Ok(json!({"max_age_days": job.0.max_age_days}))
        }
    }

    struct RawProbe;

    #[async_trait]
    impl JobHandler for RawProbe {
        fn job_type(&self) -> &'static str {
            ARTIFACT_MAINTENANCE_JOB_TYPE
        }

        async fn execute(&self, job: &Job) -> StasisResult<JobExecutionOutcome> {
            let payload: ArtifactMaintenanceJobPayload = serde_json::from_str(&job.payload_ref)
                .map_err(|err| StasisError::PortFailure(err.to_string()))?;
            Ok(JobExecutionOutcome::Success {
                output_provenance: None,
                execution_id: Some(job.id.clone()),
                diagnostics: Some(json!({"max_age_days": payload.max_age_days}).to_string()),
            })
        }
    }

    async fn seed_legacy_schedule(runtime: &RuntimeSdk) -> String {
        let settings = crate::artifact_retention::ArtifactRetentionSettings {
            enabled: true,
            max_age_days: 17,
            max_per_session: 31,
        };
        let mut definition =
            crate::artifact_retention::sync_recurring_schedule(runtime.runtime(), &settings)
                .await
                .unwrap();
        assert_eq!(definition.job_type, ARTIFACT_MAINTENANCE_JOB_TYPE);
        let raw = definition.payload_template_ref.clone();
        assert_eq!(
            crate::recurring_handlers::display_name_from_payload(&raw).as_deref(),
            Some("Presentation cleanup")
        );
        definition.next_run_at = Utc::now() - Duration::seconds(1);
        runtime.save_recurring(definition).await.unwrap();
        assert_eq!(
            runtime
                .materialize_recurring_now("fixture-scheduler")
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            runtime
                .materialize_recurring_now("fixture-scheduler")
                .await
                .unwrap(),
            0
        );
        raw
    }

    async fn verify_legacy_schedule(runtime: &RuntimeSdk, raw: &str) {
        let definitions = runtime.list_recurring().await.unwrap();
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions[0].payload_template_ref, raw);
        runtime.register_handler(RawProbe).unwrap();
        assert!(runtime.register_consumer(TypedProbe).is_err());
        let id = runtime
            .process_once("maintenance", "fixture-worker")
            .await
            .unwrap()
            .unwrap();
        let job = runtime.get_job(&id).await.unwrap().unwrap();
        assert_eq!(job.payload_ref, raw);
        assert_eq!(job.state, JobState::Succeeded);
        let attempts = runtime.list_job_attempts(&id).await.unwrap();
        assert_eq!(
            attempts.last().unwrap().diagnostics.as_deref(),
            Some(r#"{"max_age_days":17}"#)
        );
        assert!(
            runtime
                .process_once("maintenance", "fixture-worker")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn artifact_maintenance_legacy_schedule_dispatch_memory() {
        let runtime = RuntimeSdk::in_memory().await.unwrap();
        let raw = seed_legacy_schedule(&runtime).await;
        verify_legacy_schedule(&runtime, &raw).await;
    }

    #[tokio::test]
    async fn artifact_maintenance_legacy_schedule_reopens_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("jobs.sqlite")
            .to_string_lossy()
            .into_owned();
        let runtime = RuntimeSdk::sqlite_file(&path).await.unwrap();
        let raw = seed_legacy_schedule(&runtime).await;
        drop(runtime);
        let runtime = RuntimeSdk::sqlite_file(&path).await.unwrap();
        verify_legacy_schedule(&runtime, &raw).await;
    }

    #[test]
    fn artifact_maintenance_legacy_schedule_reopens_surreal() {
        // Surreal retains its embedded file lock after SDK and Tokio drop.
        // Exercise an actual process restart, not a second live connection.
        const FIXTURE_PATH: &str = "MEDOUSA_TEST_ARTIFACT_REOPEN_PATH";
        if let Some(path) = std::env::var_os(FIXTURE_PATH) {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let runtime = RuntimeSdk::surreal_kv(path.to_str().unwrap(), "fixture", "jobs")
                    .await
                    .unwrap();
                crate::runtime::stasis_surreal_schema::ensure_stasis_runtime_schema(
                    runtime.runtime(),
                )
                .await
                .unwrap();
                seed_legacy_schedule(&runtime).await;
            });
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "artifact_maintenance_job::compatibility_tests::artifact_maintenance_legacy_schedule_reopens_surreal"])
            .env(FIXTURE_PATH, &path)
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let runtime = RuntimeSdk::surreal_kv(path.to_str().unwrap(), "fixture", "jobs")
                .await
                .unwrap();
            crate::runtime::stasis_surreal_schema::ensure_stasis_runtime_schema(runtime.runtime())
                .await
                .unwrap();
            let raw = ArtifactMaintenanceJobPayload::new(17, 31)
                .to_payload_ref()
                .unwrap();
            verify_legacy_schedule(&runtime, &raw).await;
        });
    }

    #[tokio::test]
    async fn artifact_maintenance_typed_registration_would_break_legacy_jobs() {
        let runtime = RuntimeSdk::in_memory().await.unwrap();
        register_artifact_maintenance_handler(runtime.runtime())
            .await
            .unwrap();
        assert!(runtime.register_consumer(TypedProbe).is_err());
        let runtime = RuntimeSdk::in_memory().await.unwrap();
        let raw = seed_legacy_schedule(&runtime).await;
        runtime.register_consumer(TypedProbe).unwrap();
        assert!(
            register_artifact_maintenance_handler(runtime.runtime())
                .await
                .is_err()
        );
        let id = runtime
            .process_once("maintenance", "fixture-worker")
            .await
            .unwrap()
            .unwrap();
        let job = runtime.get_job(&id).await.unwrap().unwrap();
        assert_eq!(job.state, JobState::DeadLetter);
        assert_eq!(job.payload_ref, raw);
        // Even a distinct typed name would expose an envelope in the wire
        // payload and lose the top-level schedule label. Worse, all fields in
        // the legacy payload default, so a naive raw decoder silently accepts
        // the envelope and substitutes retention defaults.
        let envelope = stasis::application::runtime::typed_job::encode_typed_payload(
            &TypedMaintenance(ArtifactMaintenanceJobPayload::new(17, 31)),
        )
        .unwrap();
        assert_eq!(
            crate::recurring_handlers::display_name_from_payload(&envelope),
            None
        );
        let incorrectly_decoded: ArtifactMaintenanceJobPayload =
            serde_json::from_str(&envelope).unwrap();
        assert_eq!(incorrectly_decoded.max_age_days, DEFAULT_MAX_AGE_DAYS);
        assert_eq!(incorrectly_decoded.max_per_session, DEFAULT_MAX_PER_SESSION);
    }
}
