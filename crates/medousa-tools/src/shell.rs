//! Explicitly bound environment execution. Never launches a local process.
use super::*;
pub use medousa_runtime::work_environment;
use std::collections::BTreeSet;
use work_environment::{WorkEnvironmentBinding, WorkEnvironmentExecRequest};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExecInput {
    program: String,
    args: Vec<String>,
}

/// The host must supply an admitted, isolated environment binding. The model
/// may only select an exact allowed program and arguments, never the binding,
/// environment variables, working directory, timeout or output budget.
pub fn scoped_exec(
    binding: WorkEnvironmentBinding,
    programs: BTreeSet<String>,
) -> Result<ToolSet, StasisError> {
    if programs.is_empty() || programs.iter().any(|p| p.is_empty() || p.contains('\0')) {
        return Err(failure("explicit executable grants required"));
    }
    Ok(ToolSet::new().with(FunctionTool::with_context(
        "shell_exec",
        "Execute an allowed program inside the admitted environment",
        move |input: ExecInput, context| {
            let binding = binding.clone();
            let programs = programs.clone();
            async move {
                context.check_cancelled()?;
                if !programs.contains(&input.program)
                    || input.args.len() > 128
                    || input
                        .args
                        .iter()
                        .any(|s| s.len() > 4096 || s.contains('\0'))
                {
                    return Err(failure("program or arguments denied"));
                }
                let request = WorkEnvironmentExecRequest {
                    idempotency_key: context
                        .execution_scope
                        .as_ref()
                        .and_then(|_| context.idempotency_key_for_tool("shell_exec"))
                        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                    program: input.program,
                    args: input.args,
                    working_directory: None,
                    environment: Default::default(),
                    stdin: None,
                    timeout_seconds: Some(30),
                    max_output_bytes: 32768,
                };
                let output = binding
                    .port
                    .exec(&binding.handle, request, &binding.fence)
                    .await
                    .map_err(failure)?;
                let exit = output.exit_code;
                let mut receipt = serde_json::to_value(output).map_err(failure)?;
                receipt["ok"] = serde_json::json!(exit == Some(0));
                receipt["status"] = serde_json::json!(match exit {
                    Some(0) => "succeeded",
                    Some(_) => "failed",
                    None => "unknown",
                });
                Ok(receipt)
            }
        },
    )))
}
