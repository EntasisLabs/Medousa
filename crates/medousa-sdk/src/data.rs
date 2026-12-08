use medousa_types::data::*;
use serde::{Serialize, de::DeserializeOwned};

use crate::{MedousaClient, SdkError, generated::ops, op::op_path, transport::decode};

/// Owner-facing Data Workbench operations using the daemon's typed contract.
pub struct DataApi<'a>(pub(crate) &'a MedousaClient);

impl DataApi<'_> {
    pub async fn connections(&self) -> Result<DataConnections, SdkError> {
        decode(
            self.0
                .transport()
                .get_json(self.0.base_url(), ops::DATA_CONNECTIONS_GET.path)
                .await?,
        )
        .await
    }
    pub async fn register(
        &self,
        request: &DataRegisterRequest,
    ) -> Result<DataConnection, SdkError> {
        self.post(ops::DATA_CONNECTIONS_POST.path, request).await
    }
    pub async fn register_sql_server(
        &self,
        request: &DataSqlServerRegisterRequest,
    ) -> Result<DataConnection, SdkError> {
        self.register_network("SQL Server", request).await
    }

    pub async fn register_postgres(
        &self,
        request: DataPostgresRegisterRequest,
    ) -> Result<DataConnection, SdkError> {
        self.register_network("PostgreSQL", &DataNetworkRegistration::Postgresql(request))
            .await
    }

    async fn register_network(
        &self,
        name: &str,
        request: &impl Serialize,
    ) -> Result<DataConnection, SdkError> {
        let base = reqwest::Url::parse(self.0.base_url())
            .map_err(|_| SdkError::Transport("Invalid workshop address".into()))?;
        let local = match base.host_str() {
            Some("localhost" | "[::1]") => true,
            Some(host) => host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback()),
            None => false,
        };
        if !local {
            return Err(SdkError::Transport(format!(
                "Add {name} from a local workshop connection"
            )));
        }
        self.post(ops::DATA_CONNECTIONS_POST.path, request).await
    }
    pub async fn revoke(&self, id: &str) -> Result<DataChanged, SdkError> {
        let path = op_path(&ops::DATA_CONNECTIONS_BY_ID_DELETE, &[("id", id)])?;
        decode(
            self.0
                .transport()
                .delete_json(self.0.base_url(), &path)
                .await?,
        )
        .await
    }
    pub async fn run(&self, request: &DataRunRequest) -> Result<DataResult, SdkError> {
        self.post(ops::DATA_RUN_POST.path, request).await
    }
    pub async fn cancel(&self, request: &DataCancelRequest) -> Result<DataChanged, SdkError> {
        self.post(ops::DATA_CANCEL_POST.path, request).await
    }
    pub async fn set_agent_grant(&self, req: &DataAgentGrant) -> Result<DataChanged, SdkError> {
        self.post(ops::DATA_AGENT_GRANT_POST.path, req).await
    }
    pub async fn saved_queries(
        &self,
        req: &DataConnectionRequest,
    ) -> Result<DataSavedQueries, SdkError> {
        self.post(ops::DATA_SAVED_QUERIES_POST.path, req).await
    }
    pub async fn save_weekly(
        &self,
        req: &DataConnectionRequest,
    ) -> Result<DataSavedQuery, SdkError> {
        let body = serde_json::to_value(req).map_err(|e| SdkError::Serde(e.to_string()))?;
        decode(
            self.0
                .transport()
                .put_json(self.0.base_url(), ops::DATA_SAVED_QUERIES_PUT.path, body)
                .await?,
        )
        .await
    }
    pub async fn reload_fixture(
        &self,
        req: &DataConnectionRequest,
    ) -> Result<DataChanged, SdkError> {
        self.post(ops::DATA_RELOAD_FIXTURE_POST.path, req).await
    }
    pub async fn refresh_chart(&self, req: &DataChartRefresh) -> Result<DataChart, SdkError> {
        self.post(ops::DATA_CHART_REFRESH_POST.path, req).await
    }
    pub async fn check_chart(&self, req: &DataChartCheck) -> Result<DataChanged, SdkError> {
        self.post(ops::DATA_CHART_CHECK_POST.path, req).await
    }
    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, SdkError> {
        let body = serde_json::to_value(body).map_err(|e| SdkError::Serde(e.to_string()))?;
        decode(
            self.0
                .transport()
                .post_json(self.0.base_url(), path, body)
                .await?,
        )
        .await
    }
}
