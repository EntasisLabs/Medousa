//! Bootstrap Stasis runtime Surreal tables required by the dashboard and scheduler.
//!
//! Upgrade Medousa's jobless waits before Stasis reconciles scheduler jobs.
//! Dashboard queries also need their tables before the first row exists.

use stasis::prelude::RuntimeComposition;
use surrealdb::Surreal;
use surrealdb::engine::any::Any;

/// Stasis' default factory now reconciles waits as soon as it connects. Open
/// the same backend once and use from_db so our legacy waits are upgraded first.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn open_surreal_runtime(
    backend: &stasis::prelude::RuntimeBackend,
) -> anyhow::Result<RuntimeComposition> {
    use stasis::infrastructure::memory::surreal_identity_memory_store::SurrealIdentityMemoryStore;
    use stasis::prelude::{RuntimeBackend, RuntimeFactory};
    use surrealdb::opt::auth::Root;

    let (endpoint, namespace, database, auth) = match backend {
        RuntimeBackend::SurrealMem {
            namespace,
            database,
            auth,
        } => ("mem://".to_owned(), namespace, database, auth),
        RuntimeBackend::SurrealWs {
            endpoint,
            namespace,
            database,
            auth,
        } => (endpoint.clone(), namespace, database, auth),
        RuntimeBackend::SurrealKv {
            path,
            namespace,
            database,
            auth,
        } => {
            let path = path.strip_prefix("surrealkv://").unwrap_or(path);
            (format!("surrealkv://{path}"), namespace, database, auth)
        }
        _ => anyhow::bail!("expected a Surreal runtime backend"),
    };
    let db = Surreal::<Any>::init();
    db.connect(endpoint.as_str()).await?;
    if let Some(auth) = auth {
        db.signin(Root {
            username: auth.username.clone(),
            password: auth.password.clone(),
        })
        .await?;
    }
    db.use_ns(namespace.as_str())
        .use_db(database.as_str())
        .await?;
    SurrealIdentityMemoryStore::ensure_schema_for_db(&db).await?;
    let runtime = RuntimeFactory::from_db(db);
    ensure_stasis_runtime_schema(&runtime).await?;
    Ok(runtime)
}

pub const DAEMON_PERSISTENCE_SCHEMA_REVISION: u32 = 1;

/// Schemaless table definitions for Stasis runtime stores. Matches table names in stasis-rs
/// (`surreal_recurring_store`, `surreal_workflow_definition_store`, etc.).
const STASIS_RUNTIME_TABLES: &[&str] = &[
    "DEFINE TABLE recurring_definition",
    "DEFINE TABLE workflow_definition",
    "DEFINE TABLE workflow_revision",
    "DEFINE TABLE thread",
    "DEFINE TABLE thread_event",
    "DEFINE TABLE delivery_endpoint",
    "DEFINE TABLE endpoint_delivery_status",
    "DEFINE TABLE recurring_delivery_binding",
    "DEFINE TABLE recurring_feed_binding",
    "DEFINE TABLE cluster_node",
    "DEFINE TABLE cluster_forward_outcome",
];

async fn apply_schema_statements(db: &Surreal<Any>, statements: &[&str]) -> anyhow::Result<()> {
    for statement in statements {
        let result = match db.query(*statement).await {
            Ok(response) => response.check().map(|_| ()),
            Err(error) => Err(error),
        };
        if let Err(err) = result {
            let text = err.to_string();
            if text.contains("already exists")
                || text.contains("already defined")
                || text.contains("Overwrite index")
            {
                continue;
            }
            anyhow::bail!("stasis surreal schema bootstrap failed on `{statement}`: {text}");
        }
    }
    Ok(())
}

// Older NativeSessionWait records used zero for a missing scheduler job.
// Their deterministic IDs have a single lifetime. Leave actual jobs and all
// other waits to Stasis' normal reconciliation.
const UPGRADE_NATIVE_WAITS: &str = r#"
DEFINE TABLE IF NOT EXISTS durable_wait SCHEMALESS;
DEFINE TABLE IF NOT EXISTS job SCHEMALESS;
UPDATE durable_wait SET incarnation = 1
WHERE (incarnation ?? 0) = 0
  AND signal_type = 'medousa.delegated_turn'
  AND string::matches(job_id, '^delegation-job-native-[0-9a-f]{32}$')
  AND wait_id = string::replace(job_id, 'delegation-job-', 'delegation-turn-')
  AND id = type::record('durable_wait', wait_id)
  AND !record::exists(type::record('job', job_id))
RETURN NONE;
"#;

pub async fn ensure_stasis_runtime_schema(runtime: &RuntimeComposition) -> anyhow::Result<()> {
    if let RuntimeComposition::Surreal(rt) = runtime {
        rt.job_store
            .db()
            .query(UPGRADE_NATIVE_WAITS)
            .await?
            .check()?;
        // Boot recovery reads pending execution receipts even on an empty store.
        rt.ensure_initialized().await?;
        apply_schema_statements(&rt.job_store.db(), STASIS_RUNTIME_TABLES).await?;
        eprintln!("Stasis runtime Surreal tables ensured (dashboard + scheduler)");
    }
    Ok(())
}

#[cfg(all(test, not(feature = "wasm-daemon")))]
mod tests {
    use super::*;
    use stasis::prelude::{RuntimeBackend, RuntimeComposition, RuntimeFactory};

    #[tokio::test]
    async fn native_session_wait_survives_scheduler_boot_without_a_job() {
        use crate::delegation::session_results::NativeSessionWait;
        use stasis::ports::outbound::runtime::durable_wait_store::DurableWaitStore;

        let shell = open_surreal_runtime(&RuntimeBackend::surreal_mem(
            "native-wait-tests",
            uuid::Uuid::new_v4().simple().to_string(),
        ))
        .await
        .unwrap();
        let RuntimeComposition::Surreal(rt) = &shell else {
            unreachable!()
        };
        let wait = NativeSessionWait::open(&shell, "scope", "chat", "request", "worker")
            .await
            .unwrap();
        let saved = rt.wait_store.get_wait(&wait.id).await.unwrap().unwrap();
        assert_eq!(saved.incarnation, 1);
        rt.job_store
            .db()
            .query("UPDATE durable_wait SET incarnation = 0")
            .await
            .unwrap()
            .check()
            .unwrap();
        // A fresh store over the same DB must migrate the wait before its
        // first reconciliation. Reusing the warm store would skip that check.
        let reopened = RuntimeFactory::from_db(rt.job_store.db());
        ensure_stasis_runtime_schema(&reopened).await.unwrap();
        ensure_stasis_runtime_schema(&reopened).await.unwrap();
        let RuntimeComposition::Surreal(fresh) = reopened else {
            unreachable!()
        };
        let restored = fresh.wait_store.get_wait(&wait.id).await.unwrap().unwrap();
        assert_eq!(restored.incarnation, 1);
        assert_eq!(restored.signal_payload, saved.signal_payload);
    }

    #[tokio::test]
    async fn common_runtime_schema_is_fresh_and_idempotent() {
        let runtime = open_surreal_runtime(&RuntimeBackend::surreal_mem(
            "medousa-schema-tests",
            uuid::Uuid::new_v4().simple().to_string(),
        ))
        .await
        .expect("fresh schema");
        ensure_stasis_runtime_schema(&runtime)
            .await
            .expect("idempotent schema");

        let RuntimeComposition::Surreal(runtime) = runtime else {
            panic!("expected Surreal runtime");
        };
        for table in [
            "job_execution_receipt",
            "delivery_endpoint",
            "endpoint_delivery_status",
            "recurring_definition",
            "cluster_node",
        ] {
            runtime
                .job_store
                .db()
                .query(format!("SELECT * FROM {table} LIMIT 1"))
                .await
                .expect("query runtime table")
                .check()
                .expect("runtime table exists");
        }
        assert_eq!(DAEMON_PERSISTENCE_SCHEMA_REVISION, 1);
    }
}
