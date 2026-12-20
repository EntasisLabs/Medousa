//! Select exact MCP tools from an injected native Stasis provider. The host
//! owns transport, authentication, and remote policy; no automatic discovery
//! is performed at agent construction unless explicitly requested here.
use super::*;
use serde_json::Value;
use stasis::application::orchestration::{
    mcp_bridged_tool_registry::McpBridgedToolRegistry,
    tool_registry::{InMemoryToolRegistry, ToolRegistry},
};
pub use stasis::domain::agent::mcp::{McpInvocationContext, McpToolDescriptor};
pub use stasis::ports::outbound::agent::mcp_tool_provider::McpToolProvider;
use std::{collections::BTreeSet, sync::Arc};

/// Snapshot a provider and grant only the exact selected names. Native Stasis
/// bridge retains its recursion budget; the local registry validates schemas.
pub async fn selected(
    provider: Arc<dyn McpToolProvider>,
    names: BTreeSet<String>,
) -> Result<ToolSet, StasisError> {
    if names.is_empty() {
        return Err(failure("explicit MCP tool names required"));
    }
    let bridge = Arc::new(
        McpBridgedToolRegistry::connect(InMemoryToolRegistry::default(), vec![provider]).await?,
    );
    let mut set = ToolSet::new();
    let mut remaining = names;
    for descriptor in bridge.list_tools().await? {
        let name = descriptor.name.to_string();
        if !remaining.remove(&name) {
            continue;
        }
        if name.is_empty()
            || name.starts_with("cognition_")
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(failure("invalid MCP tool name"));
        }
        let schema = descriptor
            .schema
            .ok_or_else(|| failure("MCP tool requires input schema"))?;
        let bridge = bridge.clone();
        let remote_name = name.clone();
        let tool = FunctionTool::with_context(
            name,
            descriptor
                .description
                .as_deref()
                .unwrap_or("Granted MCP tool"),
            move |input: Value, context| {
                let bridge = bridge.clone();
                let name = remote_name.clone();
                async move { bridge.invoke_tool_with_context(&name, input, context).await }
            },
        )
        .with_input_schema(schema);
        set = set.with(tool);
    }
    if !remaining.is_empty() {
        return Err(failure("granted MCP tool not found"));
    }
    Ok(set)
}
