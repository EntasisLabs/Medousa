//! Data Workbench Bot adapter. No ordinary model result carries database rows.
use medousa_data::{Caller, Error, Workbench};
use medousa_types::{data::*, wake::WakeSource};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use stasis::prelude::{Result, StasisError};

use crate::agent_runtime::execution_context::{
    TurnExecutionContext, active_turn_execution_context,
};
use crate::typed_tools::{ToolId, ToolRegistration, medousa_tool};

const TOOL: ToolId = ToolId::new("cognition_data");

pub(crate) fn register(registry: &mut impl ToolRegistration) -> Result<()> {
    registry.register_typed_tool(DataTool(crate::data_handlers::workshop_service()))
}

struct DataTool(Workbench);

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Connections,
    Run { request: DataRunRequest },
    Cancel { request: DataCancelRequest },
}

// The tagged enum already describes object variants, but Schemars omits the
// root type. The first-party tool registry requires an explicit object.
#[derive(Deserialize)]
#[serde(transparent)]
struct CommandInput(Command);

impl JsonSchema for CommandInput {
    fn schema_name() -> String {
        Command::schema_name()
    }

    fn json_schema(generator: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        let mut schema = Command::json_schema(generator).into_object();
        schema.instance_type = Some(schemars::schema::InstanceType::Object.into());
        schema.into()
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Receipt {
    Connections { connection_ids: Vec<String> },
    Complete,
    Cancel { changed: bool },
}

fn admitted_bot(turn: &TurnExecutionContext) -> Option<Caller> {
    // Use the daemon-resolved Bot, not the request profile, turn/session id or
    // model parameters. Limit to owner-launched interactive Bot turns for
    // this preview; an operator turn without an admitted Bot still fails.
    if turn.wake_source() != Some(WakeSource::Human)
        || crate::data_handlers::owner(turn.principal()).is_err()
    {
        return None;
    }
    Some(Caller::Agent(turn.bot_identity()?.bot_id().clone()))
}

fn safe_error(error: Error) -> StasisError {
    StasisError::PortFailure(
        match error {
            Error::Denied => "Data Workbench access denied",
            Error::Missing => "Data connection not found",
            Error::Busy => "Data Workbench is busy",
            Error::Cancelled => "Query cancelled",
            Error::Timeout => "Query deadline exceeded",
            Error::Rejected | Error::SqlServerRejected | Error::PostgresRejected => {
                "The database rejected the statement or exceeded a limit"
            }
            Error::InvalidRequest => "Invalid Data Workbench request",
            Error::Unsupported => "This operation is unavailable for this connection type",
            Error::InvalidDatabase
            | Error::SqlServerTls
            | Error::SqlServerConnect
            | Error::PostgresConnect
            | Error::Unavailable => "Data Workbench unavailable",
        }
        .into(),
    )
}

#[medousa_tool(id = TOOL)]
impl DataTool {
    /// List the workshop data connection this Bot was granted, run a bounded read-only query on it (SQLite, SQL Server or PostgreSQL), or cancel that run. Requires an explicit workshop Bot grant. Only completion status is returned, never rows; the owner inspects results in Native.
    async fn invoke_typed(&self, input: CommandInput) -> Result<Receipt> {
        let caller = active_turn_execution_context()
            .as_deref()
            .and_then(admitted_bot)
            .ok_or_else(|| safe_error(Error::Denied))?;
        self.dispatch(&caller, input.0).await.map_err(safe_error)
    }
}

impl DataTool {
    async fn dispatch(
        &self,
        caller: &Caller,
        input: Command,
    ) -> std::result::Result<Receipt, Error> {
        let service = &self.0;
        Ok(match input {
            Command::Connections => Receipt::Connections {
                connection_ids: service
                    .list(caller)?
                    .connections
                    .into_iter()
                    .map(|c| c.id)
                    .collect(),
            },
            Command::Run { request } => {
                service.agent_run(caller, request).await?;
                Receipt::Complete
            }
            Command::Cancel { request } => Receipt::Cancel {
                changed: service.cancel(caller, request)?.changed,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_runtime::execution_context::{
        BotTurnIdentity, ProviderRoute, SurfaceCapabilities, with_turn_execution_context,
    };
    use crate::request_principal::{RequestPrincipal, TransportClass};
    use crate::session_storage::SessionId;
    use crate::turn_scope::TurnContinuationScope;
    use crate::typed_tools::TypedTool;
    use axum::Extension;
    use medousa_sdk::{MedousaClient, SdkError};
    use serde_json::json;
    use std::{sync::Arc, time::Duration};

    async fn client(service: Workbench, principal: RequestPrincipal) -> MedousaClient {
        // Exercise the declared production surface and real SDK transport on
        // loopback. Inject the resolved principal at the auth middleware seam.
        let router = crate::data_handlers::surface()
            .with_state(service)
            .into_router()
            .layer(Extension(principal));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        MedousaClient::new(format!("http://{address}"))
    }

    fn turn(
        principal: RequestPrincipal,
        bot: Option<&medousa_types::BotProfile>,
    ) -> Arc<TurnExecutionContext> {
        let context = TurnExecutionContext::new(
            "data-test",
            "data-test",
            SessionId::parse("data-test").unwrap(),
            principal,
            ProviderRoute::new("test", "test"),
            SurfaceCapabilities::default(),
            tokio_util::sync::CancellationToken::new(),
            None,
            TurnContinuationScope {
                turn_correlation_id: "data-test".into(),
                session_id: "data-test".into(),
                identity_user_id: None,
                original_prompt: String::new(),
                delivery_target: None,
                provider: "test".into(),
                model: "test".into(),
                response_depth_mode: "standard".into(),
                supports_ui_artifacts: false,
                supports_liquid_markdown: false,
                supports_browser_host: false,
                browser_driver_id: None,
                selected_worlds: Vec::new(),
                channel_surface: None,
            },
        )
        .with_wake_source(WakeSource::Human);
        Arc::new(match bot {
            Some(bot) => context.with_bot_identity(BotTurnIdentity::from_profile(bot)),
            None => context,
        })
    }

    fn http_error<T>(result: std::result::Result<T, SdkError>, code: &str) {
        assert!(matches!(result, Err(SdkError::Http(msg)) if msg.starts_with(code)));
    }

    #[test]
    fn data_tool_advertises_an_object_without_changing_its_wire_format() {
        let schema = &DataTool::contract().input_schema;
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["oneOf"].as_array().unwrap().len(), 3);
        assert!(serde_json::from_value::<CommandInput>(json!({"action": "save_weekly"})).is_err());
        assert!(
            serde_json::from_value::<CommandInput>(
                json!({"action": "save_weekly", "connection_id": "fixture", "extra": true})
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn sdk_and_admitted_bot_share_the_workbench() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("signups.sqlite");
        rusqlite::Connection::open(&path).unwrap().execute_batch(
            "CREATE TABLE signups(at TEXT); INSERT INTO signups VALUES ('2026-12-01'), ('2026-12-08');\n             CREATE VIEW signup_dates AS SELECT at FROM signups;",
        ).unwrap();
        let service = Workbench::default();
        let owner = RequestPrincipal::local_app("data-test".into(), TransportClass::Loopback);
        let member = RequestPrincipal::portal_for_test(Some("member"), false);
        let sdk = client(service.clone(), owner.clone()).await;
        let denied = client(service.clone(), member.clone()).await;
        let api = sdk.data();
        let registration = DataRegisterRequest {
            label: "Fixture".into(),
            path: path.to_str().unwrap().into(),
        };
        http_error(denied.data().register(&registration).await, "403");
        let connection_id = api.register(&registration).await.unwrap().id;
        let request = |operation| DataRunRequest {
            connection_id: connection_id.clone(),
            run_id: uuid::Uuid::new_v4().to_string(),
            operation,
        };
        let sql = |sql: &str| request(DataOperation::Query { sql: sql.into() });
        assert_eq!(api.connections().await.unwrap().connections.len(), 1);
        assert_eq!(
            api.run(&request(DataOperation::Objects))
                .await
                .unwrap()
                .rows
                .len(),
            2
        );
        assert!(
            !api.run(&request(DataOperation::Columns {
                object: "signup_dates".into()
            }))
            .await
            .unwrap()
            .rows
            .is_empty()
        );
        assert_eq!(
            api.run(&request(DataOperation::Preview {
                object: "signup_dates".into()
            }))
            .await
            .unwrap()
            .rows
            .len(),
            2
        );
        let bounded = api.run(&sql("WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1000) SELECT x FROM n")).await.unwrap();
        assert_eq!(bounded.rows.len(), 200);
        assert!(bounded.truncated);
        http_error(
            api.run(&sql("DELETE FROM signups RETURNING at")).await,
            "422",
        );
        http_error(denied.data().run(&sql("SELECT 1")).await, "403");

        let long = sql(
            "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n",
        );
        let cancel = DataCancelRequest {
            connection_id: connection_id.clone(),
            run_id: long.run_id.clone(),
        };
        let cancel_active = async {
            // A competing query has returned Busy, so execution owns the slot.
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    if matches!(api.run(&sql("SELECT 1")).await, Err(SdkError::Http(msg)) if msg.starts_with("409")) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }).await.unwrap();
            assert!(api.cancel(&cancel).await.unwrap().changed);
        };
        let (cancelled, ()) = tokio::join!(api.run(&long), cancel_active);
        assert!(matches!(cancelled, Err(SdkError::Http(msg)) if msg.contains("Query cancelled")));
        assert_eq!(api.run(&sql("SELECT 1")).await.unwrap().rows.len(), 1);

        let bot = medousa_types::BotProfile {
            schema_version: medousa_types::BOT_PROFILE_SCHEMA_VERSION,
            bot_id: medousa_types::BotId::parse("bot_0123456789abcdef0123456789abcdef").unwrap(),
            owner_profile_id: "user:test".into(),
            display_name: "Fixture bot".into(),
            role_description: None,
            avatar_ref: None,
            primary_manuscript_id: "specialist-mentor".into(),
            additional_manuscript_ids: vec![],
            memory_scope_id: "fixture-test".into(),
            default_mode: None,
            primary_session_id: Some("data-test".into()),
            world_binding: None,
            external_agent: None,
            archived: false,
            revision: 1,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let tool = DataTool(service);
        let grant = |query, result_context| DataAgentGrant {
            connection_id: connection_id.clone(),
            bot_id: bot.bot_id.clone(),
            query,
            result_context,
        };
        let run = || {
            CommandInput(Command::Run {
                request: sql("SELECT at FROM signups"),
            })
        };
        let admitted = turn(owner.clone(), Some(&bot));
        assert!(
            with_turn_execution_context(admitted.clone(), tool.invoke_typed(run()))
                .await
                .is_err()
        );
        api.set_agent_grant(&grant(true, false)).await.unwrap();
        assert!(
            with_turn_execution_context(admitted.clone(), tool.invoke_typed(run()))
                .await
                .is_err()
        );
        api.set_agent_grant(&grant(true, true)).await.unwrap();
        assert!(tool.invoke_typed(run()).await.is_err());
        for rejected in [turn(owner, None), turn(member, Some(&bot))] {
            assert!(
                with_turn_execution_context(rejected, tool.invoke_typed(run()))
                    .await
                    .is_err()
            );
        }
        let result = with_turn_execution_context(admitted.clone(), tool.invoke_typed(run()))
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            serde_json::json!({"kind": "complete"})
        );
        // Reads are live: the Bot's next run sees rows written since.
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("INSERT INTO signups VALUES ('2026-12-02')", [])
            .unwrap();
        assert_eq!(
            json!(
                api.run(&sql("SELECT count(*) FROM signups"))
                    .await
                    .unwrap()
                    .rows
            ),
            json!([[3]])
        );
        api.set_agent_grant(&grant(false, false)).await.unwrap();
        assert!(
            with_turn_execution_context(admitted.clone(), tool.invoke_typed(run()))
                .await
                .is_err()
        );
        api.revoke(&connection_id).await.unwrap();
        http_error(api.run(&sql("SELECT 1")).await, "404");
    }
}
