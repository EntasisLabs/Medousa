//! Expose a host-selected Grapheme workflow through Stasis's existing engine port.
use super::*;
use serde_json::{Value, json};
pub use stasis::ports::outbound::runtime::workflow_engine::{
    WorkflowEngine, WorkflowExecutionOutput,
};
use std::sync::Arc;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WorkflowInput {
    state: Value,
}

/// The trusted host supplies the engine (including module/import policy) and
/// fixed source. Model input only supplies initial state, never executable code.
pub fn workflow(
    name: impl Into<String>,
    engine: Arc<dyn WorkflowEngine>,
    source: String,
) -> ToolSet {
    ToolSet::new().with(FunctionTool::with_context(name, "Run the granted Grapheme workflow with initial state", move |input: WorkflowInput, context| {
        let engine = engine.clone();
        let source = source.clone();
        async move {
            context.check_cancelled()?;
            if input.state.to_string().len() > 32768 { return Err(failure("workflow state too large")); }
            let output = engine.execute_grapheme_source(&source, Some(&input.state)).await?;
            Ok::<_, StasisError>(json!({"run_id":output.run_id,"execution":output.execution,"final_state":output.final_state,"lint_warnings":output.lint_warnings}))
        }
    }))
}
