//! Data Workbench wire types. Connection credentials are accepted only on registration.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DataConnection {
    pub id: String,
    pub label: String,
    pub dialect: DataDialect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DataDialect {
    Sqlite,
    SqlServer,
    Postgresql,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(rename = "DataSqliteRegisterRequest")
)]
#[serde(deny_unknown_fields)]
pub struct DataRegisterRequest {
    pub path: String,
    pub label: String,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataSqlServerRegisterRequest {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    /// Skip server certificate verification for this connection. Encryption is still required.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trust_server_certificate: bool,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataPostgresRegisterRequest {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    /// Skip server certificate verification for this connection. Encryption is still required.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trust_server_certificate: bool,
}

/// Explicit dialect discriminator for newer network backends.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "dialect", rename_all = "snake_case")]
pub enum DataNetworkRegistration {
    Postgresql(DataPostgresRegisterRequest),
}

/// Request body accepted by the existing connection registration operation.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "DataRegisterRequest"))]
#[serde(untagged)]
pub enum DataRegistration {
    Sqlite(DataRegisterRequest),
    SqlServer(DataSqlServerRegisterRequest),
    Network(DataNetworkRegistration),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DataConnections {
    pub connections: Vec<DataConnection>,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataRunRequest {
    pub connection_id: String,
    pub run_id: String,
    pub operation: DataOperation,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DataOperation {
    Objects,
    Columns { object: String },
    Preview { object: String },
    Query { sql: String },
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataCancelRequest {
    pub connection_id: String,
    pub run_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DataChanged {
    pub changed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DataResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

/// Two independent opt-ins for one Bot on the named workshop connection.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataAgentGrant {
    pub connection_id: String,
    pub bot_id: crate::BotId,
    pub query: bool,
    pub result_context: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataConnectionRequest {
    pub connection_id: String,
}

/// Immutable version pinned by a chart. No rows or creator authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataSavedQuery {
    pub connection_id: String,
    pub query_id: String,
    pub version: u32,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DataSavedQueries {
    pub queries: Vec<DataSavedQuery>,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataChartRefresh {
    pub query: DataSavedQuery,
    pub run_id: String,
}

/// The private chart payload. Not a feed, artifact or tool return value.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DataChart {
    pub query: DataSavedQuery,
    pub refreshed_at_unix_ms: u64,
    pub snapshot_id: String,
    pub points: Vec<DataChartPoint>,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DataChartPoint {
    pub week: String,
    pub signups: u64,
}

/// Check an already rendered chart without re-running its query or returning rows.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataChartCheck {
    pub query: DataSavedQuery,
    pub snapshot_id: String,
}
