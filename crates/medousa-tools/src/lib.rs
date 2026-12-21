//! Portable native Stasis tool bundles. Constructing a capability bundle is a
//! trusted host decision; model input cannot change its scope.
pub mod line_grep;
use schemars::JsonSchema;
use serde::Deserialize;
use stasis::application::orchestration::{tool_registry::ToolSet, tools::FunctionTool};
use stasis::domain::errors::StasisError;

fn failure(error: impl std::fmt::Display) -> StasisError {
    StasisError::PortFailure(error.to_string())
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GrepInput {
    text: String,
    pattern: String,
    context_lines: usize,
    limit: usize,
}

/// Pure text manipulation; no ambient authority.
pub fn text_tools() -> ToolSet {
    ToolSet::new().with(FunctionTool::sync(
        "text_grep",
        "Literal case-insensitive line search",
        |input: GrepInput| {
            if input.text.len() > 32768 || input.pattern.len() > 1024 {
                return Err(failure("text input too large"));
            }
            line_grep::grep_lines(
                &input.text,
                &input.pattern,
                input.context_lines,
                input.limit,
            )
            .map_err(failure)
        },
    ))
}

#[cfg(feature = "filesystem")]
pub mod filesystem;
#[cfg(feature = "grapheme")]
pub mod grapheme;
#[cfg(feature = "shell")]
pub mod shell;

#[cfg(feature = "mcp")]
pub mod mcp;
