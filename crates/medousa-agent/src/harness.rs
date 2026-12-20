//! Opt-in policies for the existing embedded runtime, not additional engines.
use super::*;
use serde_json::Value;
use std::collections::BTreeSet;

/// Presets do not grant any capabilities. Omitting a preset retains the
/// original SDK configuration and completion semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Minimal,
    Compact,
    Full,
}

/// Composable policy. The window and dispatch limits are the same `Limits`
/// used by the original SDK. Tool budgets count serialized UTF-8 bytes.
#[derive(Clone, Debug)]
pub struct Harness {
    pub limits: Limits,
    pub concise_prompt: bool,
    pub rank_tools: bool,
    pub max_tools: usize,
    pub tool_schema_bytes: usize,
    pub tool_catalog_bytes: usize,
    pub tool_argument_bytes: usize,
    pub tool_result_bytes: usize,
    /// Refuse final prose while a tool failure or pending result is unresolved.
    pub require_resolved_tools: bool,
}
impl Profile {
    pub fn configuration(self) -> Harness {
        let mut config = Harness {
            limits: Limits::default(),
            concise_prompt: false,
            rank_tools: false,
            max_tools: 64,
            tool_schema_bytes: 8192,
            tool_catalog_bytes: 32768,
            tool_argument_bytes: 8192,
            tool_result_bytes: 16384,
            require_resolved_tools: true,
        };
        if self == Self::Compact {
            config.limits.input_tokens = 4096;
            config.limits.output_tokens = 512;
            config.limits.total_tokens = 32768;
            config.concise_prompt = true;
            config.rank_tools = true;
            config.max_tools = 4;
            config.tool_schema_bytes = 1024;
            config.tool_catalog_bytes = 1800;
            config.tool_argument_bytes = 2048;
            config.tool_result_bytes = 4096;
        } else if self == Self::Full {
            config.limits.input_tokens = 32768;
            config.limits.output_tokens = 2048;
            config.limits.total_tokens = 262144;
            config.limits.max_rounds = 16;
        }
        config
    }
}
impl Harness {
    pub(crate) fn validate(&self) -> Result<()> {
        if !(1..=1024).contains(&self.max_tools)
            || [
                self.tool_schema_bytes,
                self.tool_catalog_bytes,
                self.tool_argument_bytes,
                self.tool_result_bytes,
            ]
            .iter()
            .any(|n| !(128..=65536).contains(n))
            || self.tool_schema_bytes > self.tool_catalog_bytes
        {
            return Err(Error::Configuration("invalid harness tool budgets".into()));
        }
        Ok(())
    }
}

fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() > 1)
        .map(str::to_lowercase)
        .collect()
}

/// A turn-local view of the original Stasis registry. Both exposure and
/// dispatch use exactly the frozen names; hidden grants cannot be invoked.
pub(crate) struct SelectedRegistry {
    inner: Arc<InMemoryToolRegistry>,
    selected: Vec<Tool>,
    policy: Harness,
    events: Arc<Events>,
}
impl SelectedRegistry {
    pub(crate) async fn prepare(
        c: &Config,
        policy: &Harness,
        prompt: &str,
        window: &InferenceWindowPolicy,
        events: Arc<Events>,
    ) -> Result<Self> {
        let mut tools = c
            .registry
            .list_tools()
            .await
            .map_err(|e| Error::Execution(e.to_string()))?;
        let query = words(prompt);
        let score = |t: &Tool| {
            if !policy.rank_tools {
                return 0;
            }
            let name = words(t.name.as_str());
            let description = words(t.description.as_deref().unwrap_or_default());
            2 * name.intersection(&query).count() + description.intersection(&query).count()
        };
        tools.sort_by(|a, b| {
            score(b)
                .cmp(&score(a))
                .then_with(|| a.name.as_str().cmp(b.name.as_str()))
        });
        // Reserve most of the window for the user and execution evidence.
        let budget = policy
            .tool_catalog_bytes
            .min(window.input_budget() as usize / 2);
        let mut remaining = budget;
        let mut selected = Vec::new();
        for tool in tools {
            if selected.len() >= policy.max_tools {
                break;
            }
            let size = serde_json::to_vec(&tool)
                .map_err(|e| Error::Configuration(e.to_string()))?
                .len()
                + 1;
            if size <= policy.tool_schema_bytes && size <= remaining {
                remaining -= size;
                selected.push(tool);
            }
        }
        selected.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        Ok(Self {
            inner: c.registry.clone(),
            selected,
            policy: policy.clone(),
            events,
        })
    }
    fn admit(&self, name: &str, input: &Value) -> ModelResult<()> {
        if self.events.cancel.is_cancelled() {
            return Err(StasisError::PortFailure("turn cancelled".into()));
        }
        if !self.selected.iter().any(|t| t.name.as_str() == name) {
            return Err(StasisError::PortFailure(
                "tool not exposed for this turn; choose a listed tool".into(),
            ));
        }
        if input.to_string().len() > self.policy.tool_argument_bytes {
            return Err(StasisError::PortFailure(
                "arguments exceed byte budget; reduce input".into(),
            ));
        }
        Ok(())
    }
    fn bound(&self, result: ModelResult<Value>) -> ModelResult<Value> {
        // Never truncate a successful receipt into something that looks like
        // authoritative evidence. Stop rather than invite a replay of effects.
        let bytes = match &result {
            Ok(value) => value.to_string().len(),
            Err(e) => e.to_string().len(),
        };
        if bytes > self.policy.tool_result_bytes {
            self.events.stop(Error::Budget(
                "tool result exceeds byte budget; effect may already have occurred".into(),
            ));
            return Err(StasisError::PortFailure(
                "tool result exceeds byte budget".into(),
            ));
        }
        result
    }
}
#[async_trait]
impl ToolRegistry for SelectedRegistry {
    async fn list_tools(&self) -> ModelResult<Vec<Tool>> {
        Ok(self.selected.clone())
    }
    async fn invoke_tool(&self, name: &str, input: Value) -> ModelResult<Value> {
        self.admit(name, &input)?;
        self.bound(self.inner.invoke_tool(name, input).await)
    }
    async fn invoke_tool_with_context(
        &self,
        name: &str,
        input: Value,
        context: ToolContext,
    ) -> ModelResult<Value> {
        self.admit(name, &input)?;
        self.bound(
            self.inner
                .invoke_tool_with_context(name, input, context)
                .await,
        )
    }
}

pub(crate) fn verify_receipts(tools: &[ToolInvocation]) -> Result<()> {
    let mut unresolved = Vec::<&ToolInvocation>::new();
    for call in tools {
        let output = &call.tool_output;
        let status = output.get("status").and_then(Value::as_str);
        if matches!(status, Some("pending" | "queued" | "running")) {
            return Err(Error::Execution(format!(
                "pending tool receipt: {}",
                call.tool_name
            )));
        }
        if !medousa_runtime::turn_context::tool_output_ok(output)
            || matches!(status, Some("failed" | "error" | "cancelled" | "canceled"))
        {
            unresolved.push(call);
        } else {
            // A corrected native validation error can change arguments. Other
            // failures need an exact-call success; unrelated successes are not proof.
            unresolved.retain(|prior| {
                let invalid = prior.tool_output.get("error").is_some_and(|error| {
                    error.as_str().is_some_and(|e| {
                        e.contains("policy violation: tool")
                            || e.contains("arguments exceed byte budget")
                    }) || error.get("code").and_then(Value::as_str) == Some("invalid_arguments")
                });
                prior.tool_name != call.tool_name
                    || (!invalid && prior.tool_input != call.tool_input)
            });
        }
    }
    if !unresolved.is_empty() {
        let names: BTreeSet<_> = unresolved
            .iter()
            .map(|call| call.tool_name.as_str())
            .collect();
        return Err(Error::Execution(format!(
            "unresolved tool receipts: {names:?}"
        )));
    }
    Ok(())
}
