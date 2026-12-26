use std::sync::Arc;

use anyhow::{Context, Result};
use stasis::application::use_cases::identity_memory_service::IdentityMemoryService;
use stasis::prelude::RuntimeBackend;
use tokio::sync::mpsc;

use crate::agent_runtime::MedousaAgentRuntime;
use crate::artifact_store;
use crate::channel_session_store;
use crate::client_tools::ClientRegistry;
use crate::events::RuntimeEvent;
use crate::recurring_agent_turn;
use crate::recurring_delivery;
use crate::recurring_feed;
use crate::runtime::agent_services::assemble_agent_runtime_with_delegation;
use crate::runtime::event_delivery::HeadlessEventDrain;
use crate::runtime::stasis_wire::{DaemonStasisWireConfig, build_daemon_stasis_composition};
use crate::runtime::vault_surreal_schema::ensure_vault_surreal_schema;
use crate::session_meta_store;
use crate::session_store;
use crate::turn_continuation;
use crate::verification_store;

/// Single root handle for daemon and offline runtimes: Stasis composition + agent tooling.
pub struct MedousaPlatformRuntime {
    // Owns headless observations independently of the shared agent Arc graph.
    _event_drain: Option<HeadlessEventDrain>,
    agent: Arc<MedousaAgentRuntime>,
    client_registry: ClientRegistry,
    delegation_service: Option<Arc<crate::delegation::DelegationService>>,
}

impl MedousaPlatformRuntime {
    pub fn agent(&self) -> &MedousaAgentRuntime {
        &self.agent
    }

    pub fn agent_handle(&self) -> Arc<MedousaAgentRuntime> {
        self.agent.clone()
    }

    pub fn client_registry(&self) -> ClientRegistry {
        self.client_registry.clone()
    }

    pub fn delegation_service(&self) -> Option<Arc<crate::delegation::DelegationService>> {
        self.delegation_service.clone()
    }

    pub fn composition(&self) -> &stasis::prelude::RuntimeComposition {
        self.agent.runtime.as_ref()
    }

    pub fn identity_store(
        &self,
    ) -> Arc<dyn stasis::ports::outbound::memory::identity_memory_store::IdentityMemoryStore> {
        self.agent.identity_memory_store.clone()
    }

    pub fn medousa_identity_store(
        &self,
    ) -> Arc<crate::identity_store_ext::MedousaIdentityMemoryStore> {
        self.agent.medousa_identity_store.clone()
    }

    pub fn identity_service(&self) -> Arc<IdentityMemoryService> {
        Arc::new(IdentityMemoryService::new(self.identity_store()))
    }

    pub fn memory_operations(
        &self,
    ) -> Arc<dyn stasis::ports::outbound::memory::memory_operations::MemoryOperations> {
        self.agent.memory_operations.clone()
    }
}

#[derive(Clone, Debug)]
pub struct PlatformBuildConfig {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub deliver_webhook_url: String,
    pub allowed_grapheme_modules: Vec<String>,
    pub session_id: String,
    pub backend_label: String,
}

impl PlatformBuildConfig {
    pub fn daemon_defaults(deliver_webhook_url: impl Into<String>) -> Self {
        Self {
            provider: None,
            model: None,
            base_url: None,
            deliver_webhook_url: deliver_webhook_url.into(),
            allowed_grapheme_modules: Vec::new(),
            session_id: crate::runtime_session::runtime_bootstrap_session_id().to_string(),
            backend_label: "in-memory".to_string(),
        }
    }
}

/// Build the full platform for offline/TUI-local use.
pub async fn build_medousa_platform(
    backend: RuntimeBackend,
    config: PlatformBuildConfig,
    event_tx: mpsc::Sender<RuntimeEvent>,
) -> Result<Arc<MedousaPlatformRuntime>> {
    build_platform_inner(backend, config, event_tx, None, None).await
}

/// Build the daemon platform: one DB connection, shared memory, agent tools registered once.
pub async fn build_daemon_platform(
    backend: RuntimeBackend,
    config: PlatformBuildConfig,
    delegated_task_transport: Arc<dyn crate::delegated_task::DelegatedTaskTransport>,
) -> Result<Arc<MedousaPlatformRuntime>> {
    let (event_tx, event_drain) = HeadlessEventDrain::start();
    build_platform_inner(
        backend,
        config,
        event_tx,
        Some(delegated_task_transport),
        Some(event_drain),
    )
    .await
}

async fn build_platform_inner(
    backend: RuntimeBackend,
    config: PlatformBuildConfig,
    event_tx: mpsc::Sender<RuntimeEvent>,
    delegated_task_transport: Option<Arc<dyn crate::delegated_task::DelegatedTaskTransport>>,
    event_drain: Option<HeadlessEventDrain>,
) -> Result<Arc<MedousaPlatformRuntime>> {
    // Test-only observation of the very sender installed into real tool bindings.
    #[cfg(test)]
    let observation_sender = event_tx.clone();
    crate::runtime::stasis_otel::prepare_stasis_otel_from_tui_defaults();
    crate::ensure_runtime_backend_prerequisites(&backend)?;

    let wire_config = DaemonStasisWireConfig {
        backend: backend.clone(),
        provider: config.provider.as_deref(),
        model: config.model.as_deref(),
        base_url: config.base_url.as_deref(),
        deliver_webhook_url: &config.deliver_webhook_url,
    };

    let (composition, memory) = build_daemon_stasis_composition(wire_config)
        .await
        .context("failed to build stasis daemon composition")?;

    ensure_vault_surreal_schema(&composition)
        .await
        .context("failed to ensure vault SurrealDB tables")?;

    eprintln!("medousa-daemon: initializing session and delivery stores…");
    // Existing file-backed workshops can move the scheduler to disk without
    // hiding their transcripts, catalog, integrations or artifacts. These
    // stores use their file adapters when initialized without a Surreal DB.
    let file_stores;
    let stores = if matches!(backend, RuntimeBackend::SurrealKv { .. })
        && std::env::var("MEDOUSA_KEEP_FILE_STORES").as_deref() == Ok("1")
    {
        file_stores = stasis::prelude::RuntimeFactory::build(RuntimeBackend::InMemory).await?;
        &file_stores
    } else {
        &composition
    };
    session_store::init_session_store_with_runtime(stores)
        .await
        .context("failed to initialize session store")?;
    session_meta_store::init_session_meta_store_with_runtime(stores).await;
    verification_store::init_verification_store_with_runtime(stores).await;
    crate::session_catalog::init_session_catalog_with_runtime(stores).await;
    channel_session_store::init_channel_session_store_with_runtime(stores).await;
    artifact_store::init_artifact_store_with_runtime(stores).await;
    crate::component_store::init_component_store_with_runtime(stores).await;
    crate::integration_connection::init_integration_connection_from_runtime(stores).await;
    crate::component_runtime_store::init_component_runtime_with_runtime(stores).await;
    turn_continuation::init_turn_continuation_store_with_runtime(&composition).await;
    recurring_delivery::init_recurring_delivery_store_with_runtime(&composition).await;
    recurring_feed::init_recurring_feed_store_with_runtime(&composition).await;

    let composition = Arc::new(composition);
    let delegation_service = delegated_task_transport
        .map(|transport| {
            crate::delegation::install_delegation_runtime_with_memory(
                composition.clone(),
                crate::workshop_authority::current()
                    .map_err(anyhow::Error::msg)?
                    .clone(),
                crate::session_store::get_session_store(),
                transport,
                Some(memory.memory_reader.clone()),
            )
        })
        .transpose()
        .context("install daemon delegation runtime")?;

    eprintln!("medousa-daemon: assembling agent runtime…");
    let client_registry = ClientRegistry::new();
    let agent = assemble_agent_runtime_with_delegation(
        composition,
        memory.identity_store.clone(),
        memory.memory_reader.clone(),
        memory.memory_writer.clone(),
        memory.locus_memory.node_store.clone(),
        memory.locus_memory.semantic_index.clone(),
        memory.memory_operations.clone(),
        config.provider.as_deref(),
        config.model.as_deref(),
        config.base_url.as_deref(),
        config.allowed_grapheme_modules,
        &config.session_id,
        true,
        client_registry.clone(),
        delegation_service.clone(),
        event_tx,
    )
    .await
    .context("failed to assemble agent runtime on platform composition")?;

    sync_mcp_catalog(&agent).await;

    let agent = Arc::new(agent);
    agent.worker_scheduler.attach_runtime(agent.clone()).await;
    recurring_agent_turn::register_recurring_agent_turn_handler(
        agent.runtime.as_ref(),
        agent.clone(),
        config.backend_label.clone(),
    )
    .await
    .context("failed to register recurring agent-turn job handler")?;
    // The Stasis composition already registers openshell.sandbox.run.
    crate::artifact_maintenance_job::register_artifact_maintenance_handler(agent.runtime.as_ref())
        .await
        .context("failed to register artifact maintenance job handler")?;
    if let Err(err) =
        crate::artifact_retention::ensure_schedule_on_startup(agent.runtime.as_ref()).await
    {
        eprintln!("medousa artifact retention schedule: {err}");
    }
    crate::agent_runtime::turn_worker_job::register_turn_worker_job_handler(
        agent.runtime.as_ref(),
        agent.clone(),
    )
    .await
    .context("failed to register durable turn worker job handler")?;
    // This checkpoint is after actual handler registration (which retains agent Arcs),
    // not a synthetic future standing in for construction. No production hook exists.
    #[cfg(test)]
    lifetime_tests::after_handler_registration(&agent, observation_sender).await?;

    crate::agent_runtime::turn_worker_job::reconcile_durable_turn_workers(agent.runtime.as_ref())
        .await;

    if let Some(service) = delegation_service.as_ref() {
        service
            .resume_pending()
            .await
            .context("resume daemon delegation drivers")?;
    }

    Ok(Arc::new(MedousaPlatformRuntime {
        _event_drain: event_drain,
        agent,
        client_registry,
        delegation_service,
    }))
}

#[cfg(test)]
mod lifetime_tests;

async fn sync_mcp_catalog(agent: &MedousaAgentRuntime) {
    if let Ok(catalog) = agent.mcp_gateway_client.fetch_catalog().await {
        agent
            .capability_registry
            .write()
            .await
            .apply_mcp_catalog_sync(&catalog);
    }
}
