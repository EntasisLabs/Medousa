use std::sync::Arc;

#[cfg(feature = "async")]
use crate::agents::AgentsApi;
#[cfg(feature = "async")]
use crate::bots::BotsApi;
#[cfg(feature = "async")]
use crate::budget::BudgetApi;
#[cfg(feature = "async")]
use crate::calendar::CalendarApi;
#[cfg(feature = "async")]
use crate::capabilities::CapabilitiesApi;
#[cfg(feature = "async")]
use crate::components::ComponentsApi;
#[cfg(feature = "async")]
use crate::environment::EnvironmentApi;
#[cfg(feature = "async")]
use crate::feeds::FeedsApi;
#[cfg(feature = "async")]
use crate::health::{HealthApi, IngestApi};
#[cfg(feature = "async")]
use crate::http::HttpApi;
#[cfg(feature = "async")]
use crate::interactive::InteractiveApi;
#[cfg(feature = "async")]
use crate::jobs::JobsApi;
use crate::local::LocalModelsApi;
#[cfg(feature = "async")]
use crate::manuscripts::ManuscriptsApi;
#[cfg(feature = "async")]
use crate::mcp_gateway::McpGatewayApi;
#[cfg(feature = "async")]
use crate::prompt_stashes::PromptStashesApi;
#[cfg(feature = "async")]
use crate::recurring::RecurringApi;
#[cfg(feature = "async")]
use crate::runtime::RuntimeApi;
#[cfg(feature = "async")]
use crate::sessions::SessionsApi;
use crate::transport::Transport;
#[cfg(feature = "async")]
use crate::vault::VaultApi;
#[cfg(feature = "async")]
use crate::workspace::WorkspaceApi;

pub struct MedousaClient {
    transport: Arc<dyn Transport>,
    base_url: String,
}

impl MedousaClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self::with_transport(Arc::new(crate::transport::HttpTransport::new()), base_url)
    }

    pub fn with_transport(transport: Arc<dyn Transport>, base_url: impl Into<String>) -> Self {
        Self {
            transport,
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }
    }

    #[cfg(feature = "async")]
    pub fn reviews(&self) -> crate::reviews::ReviewsApi<'_> {
        crate::reviews::ReviewsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn creative(&self) -> crate::creative::CreativeApi<'_> {
        crate::creative::CreativeApi { client: self }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn transport(&self) -> &Arc<dyn Transport> {
        &self.transport
    }

    #[cfg(feature = "async")]
    pub fn health(&self) -> HealthApi<'_> {
        HealthApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn http(&self) -> HttpApi<'_> {
        HttpApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn capabilities(&self) -> CapabilitiesApi<'_> {
        CapabilitiesApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn manuscripts(&self) -> ManuscriptsApi<'_> {
        ManuscriptsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn ingest(&self) -> IngestApi<'_> {
        IngestApi { client: self }
    }

    pub fn local_models(&self) -> LocalModelsApi<'_> {
        LocalModelsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn jobs(&self) -> JobsApi<'_> {
        JobsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn recurring(&self) -> RecurringApi<'_> {
        RecurringApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn sessions(&self) -> SessionsApi<'_> {
        SessionsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn bots(&self) -> BotsApi<'_> {
        BotsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn prompt_stashes(&self) -> PromptStashesApi<'_> {
        PromptStashesApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn interactive(&self) -> InteractiveApi<'_> {
        InteractiveApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn agents(&self) -> AgentsApi<'_> {
        AgentsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn runtime(&self) -> RuntimeApi<'_> {
        RuntimeApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn mcp_gateway(&self) -> McpGatewayApi<'_> {
        McpGatewayApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn budget(&self) -> BudgetApi<'_> {
        BudgetApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn vault(&self) -> VaultApi<'_> {
        VaultApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn data(&self) -> crate::data::DataApi<'_> {
        crate::data::DataApi(self)
    }

    #[cfg(feature = "async")]
    pub fn calendar(&self) -> CalendarApi<'_> {
        CalendarApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn environment(&self) -> EnvironmentApi<'_> {
        EnvironmentApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn components(&self) -> ComponentsApi<'_> {
        ComponentsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn feeds(&self) -> FeedsApi<'_> {
        FeedsApi { client: self }
    }

    #[cfg(feature = "async")]
    pub fn workspace(&self) -> WorkspaceApi<'_> {
        WorkspaceApi { client: self }
    }
}
