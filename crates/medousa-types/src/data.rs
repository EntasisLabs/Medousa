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
    /// Absolute path to the SQLite database file on the workshop. It is read
    /// in place, read-only.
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
    /// The workshop's one Bot grant, if any. Reported to the owner only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_grant: Option<DataAgentGrant>,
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

/// Two independent opt-ins for one Bot on the named workshop connection, of
/// any dialect. One Bot grant at a time: a new grant replaces it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DataAgentGrant {
    pub connection_id: String,
    pub bot_id: crate::BotId,
    pub query: bool,
    pub result_context: bool,
}
