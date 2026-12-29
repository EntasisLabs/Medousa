//! Turn-scoped reconciliation at the Stasis registry boundary. Not a durable job store.
use super::*;
use serde_json::{Value, json};

/// Registry admission and observed outcome, independent of model prose. An
/// interrupted dispatch is Unknown, not Cancelled: effects may have occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    Executing,
    Rejected,
    /// A projected read already captured or observed; no execution took place.
    Skipped,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

/// Logical identity scoped to one SDK turn. A receipt is not proof that a
/// failed or interrupted implementation had no external effects.
#[derive(Clone, Debug)]
pub struct ActionReceipt {
    pub scope: String,
    pub invocation_id: String,
    pub name: String,
    pub input: Value,
    pub outcome: ActionOutcome,
    pub output: Option<Value>,
}

pub(crate) type Journal = Arc<Mutex<Vec<ActionReceipt>>>;

pub(crate) fn classify(output: &Value) -> ActionOutcome {
    use ActionOutcome::*;
    let status = output.get("status").and_then(Value::as_str);
    if matches!(
        status,
        Some(
            "unknown"
                | "outcome_unknown"
                | "pending"
                | "queued"
                | "running"
                | "executing"
                | "admitted"
                | "proposed"
                | "validated"
        )
    ) {
        return Unknown;
    }
    if matches!(status, Some("cancelled" | "canceled")) {
        return Cancelled;
    }
    // A missing exit receipt is uncertain even if a leaf also reports an error.
    if output
        .get("exit_code")
        .is_some_and(|code| code.as_i64().is_none())
    {
        return Unknown;
    }
    // Leaf output is not evidence of pre-dispatch rejection, even when its
    // error code is invalid_arguments. Only our own preflight can establish it.
    if output.get("ok") == Some(&Value::Bool(false))
        || output.get("success") == Some(&Value::Bool(false))
        || output.get("isError") == Some(&Value::Bool(true))
        || output.get("is_error") == Some(&Value::Bool(true))
        || output
            .get("error")
            .is_some_and(|e| !e.is_null() && e != &Value::Bool(false))
        || matches!(status, Some("failed" | "error" | "rejected"))
        || output
            .get("exit_code")
            .is_some_and(|code| code.as_i64().is_some_and(|n| n != 0))
    {
        return Failed;
    }
    Succeeded
}

// The Stasis schema validator is private. Enforce the advertised catalog and
// basic schema constraints ourselves before dispatch; unsupported constraints
// remain registry-owned, and any error from that boundary fails closed.
pub(crate) fn preflight(
    tools: &[Tool],
    name: &str,
    input: &Value,
    budget: Option<usize>,
) -> Option<&'static str> {
    let Some(tool) = tools.iter().find(|t| t.name.as_str() == name) else {
        return Some("tool not exposed for this turn");
    };
    if budget.is_some_and(|max| input.to_string().len() > max) {
        return Some("arguments exceed byte budget");
    }
    fn matches_schema(schema: &Value, value: &Value) -> bool {
        let type_matches = match schema.get("type").and_then(Value::as_str) {
            Some("object") => value.is_object(),
            Some("array") => value.is_array(),
            Some("string") => value.is_string(),
            Some("number") => value.is_number(),
            Some("integer") => value.as_i64().is_some() || value.as_u64().is_some(),
            Some("boolean") => value.is_boolean(),
            Some("null") => value.is_null(),
            _ => true,
        };
        type_matches
            && schema
                .get("enum")
                .and_then(Value::as_array)
                .is_none_or(|choices| choices.contains(value))
    }
    let schema = tool.schema.as_ref()?;
    if !schema.is_object() {
        return Some("tool schema must be an object");
    }
    if !matches_schema(schema, input) {
        return Some("arguments do not match advertised schema");
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array)
        && (!input.is_object()
            || required
                .iter()
                .filter_map(Value::as_str)
                .any(|key| input.get(key).is_none()))
    {
        return Some("arguments missing required fields");
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        let Some(object) = input.as_object() else {
            return Some("arguments must be an object");
        };
        for (key, value) in object {
            if let Some(property) = properties.get(key) {
                if !matches_schema(property, value) {
                    return Some("argument field does not match advertised schema");
                }
            } else if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                return Some("argument field not allowed by advertised schema");
            }
        }
    }
    None
}

// If the awaiting future is dropped (deadline, cancellation, panic), do not
// leave an apparently retryable or successful record behind.
struct InFlight {
    journal: Journal,
    index: usize,
}
impl Drop for InFlight {
    fn drop(&mut self) {
        let mut records = self.journal.lock().unwrap();
        if records[self.index].outcome == ActionOutcome::Executing {
            records[self.index].outcome = ActionOutcome::Unknown;
        }
    }
}

pub(crate) struct ScopedRegistry {
    pub inner: Arc<dyn ToolRegistry>,
    pub scope: String,
    pub deadline: Instant,
    pub events: Arc<Events>,
    pub argument_bytes: Option<usize>,
    pub result_bytes: Option<usize>,
}
impl ScopedRegistry {
    fn stop(&self, message: &str) -> StasisError {
        self.events.stop(Error::Execution(message.into()));
        StasisError::PortFailure(message.into())
    }
}
#[async_trait]
impl ToolRegistry for ScopedRegistry {
    async fn list_tools(&self) -> ModelResult<Vec<Tool>> {
        self.inner.list_tools().await
    }
    async fn invoke_tool(&self, _: &str, _: Value) -> ModelResult<Value> {
        Err(self.stop("unscoped embedded tool dispatch"))
    }
    async fn invoke_tool_with_context(
        &self,
        name: &str,
        input: Value,
        mut context: ToolContext,
    ) -> ModelResult<Value> {
        if context.execution_scope.as_deref() != Some(self.scope.as_str())
            || context.invocation_id.is_empty()
        {
            return Err(self.stop("embedded tool action identity mismatch"));
        }
        if self.events.cancel.is_cancelled() {
            return Err(self.stop("cancelled before action dispatch"));
        }
        if Instant::now() >= self.deadline {
            self.events.stop(Error::Deadline);
            return Err(StasisError::PortFailure(
                "deadline before action dispatch".into(),
            ));
        }
        if !self
            .events
            .decision
            .lock()
            .unwrap()
            .admit(&context.invocation_id, name, &input)
        {
            return Err(self.stop("decision dispatch does not match current one-use admission"));
        }
        if self.events.decision.lock().unwrap().enabled
            && self
                .events
                .evidence
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|e| e.project(name, &input) != evidence::Projection::Dispatch)
        {
            return Err(self.stop("decision read no longer available"));
        }
        let journal = self.events.journal.clone();
        let index = {
            let mut records = journal.lock().unwrap();
            if let Some(prior) = records
                .iter()
                .find(|r| r.invocation_id == context.invocation_id)
            {
                if prior.name != name || prior.input != input {
                    return Err(
                        self.stop("action identity reused with different tool or arguments")
                    );
                }
                if matches!(
                    prior.outcome,
                    ActionOutcome::Unknown | ActionOutcome::Executing | ActionOutcome::Cancelled
                ) {
                    return Err(
                        self.stop("action outcome uncertain; reconciliation required before retry")
                    );
                }
                // Reconcile a known outcome without executing the tool again.
                return Ok(prior.output.clone().expect("settled receipt"));
            }
            if records.iter().any(|r| {
                matches!(
                    r.outcome,
                    ActionOutcome::Unknown | ActionOutcome::Executing | ActionOutcome::Cancelled
                )
            }) {
                return Err(self.stop("unreconciled action outcome; refusing further dispatch"));
            }
            let index = records.len();
            records.push(ActionReceipt {
                scope: self.scope.clone(),
                invocation_id: context.invocation_id.clone(),
                name: name.into(),
                input: input.clone(),
                outcome: ActionOutcome::Executing,
                output: None,
            });
            index
        };
        let _in_flight = InFlight {
            journal: journal.clone(),
            index,
        };
        let projection = self
            .events
            .evidence
            .lock()
            .unwrap()
            .as_ref()
            .map_or(evidence::Projection::Dispatch, |e| e.project(name, &input));
        let invocation_id = context.invocation_id.clone();
        let evidence_input = input.clone();
        let (cancellation, receiver) = ToolCancellation::new();
        context = context.with_cancellation(receiver);
        // Signal context-aware leaves when the caller drops the dispatch.
        struct CancelOnDrop(
            stasis::application::orchestration::tool_context::ToolCancellationHandle,
        );
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                self.0.cancel();
            }
        }
        let _cancel_on_drop = CancelOnDrop(cancellation);
        let rejection = if projection == evidence::Projection::Invalid {
            Some("action outside current evidence projection")
        } else if projection == evidence::Projection::Dispatch {
            let tools = self.inner.list_tools().await?;
            preflight(&tools, name, &input, self.argument_bytes)
        } else {
            None
        };
        let (outcome, output) = if let Some(message) = rejection {
            (
                ActionOutcome::Rejected,
                json!({"ok":false,"error":{"code":"invalid_arguments","message":message}}),
            )
        } else if projection == evidence::Projection::AlreadyCaptured {
            (
                ActionOutcome::Skipped,
                json!({"ok":true,"status":"already_captured","message":"Read already captured; cite the original delivered observation."}),
            )
        } else {
            use medousa_runtime::tool_loop::{CheckedToolOutput, checked_tool_call};
            let dispatch = self.inner.invoke_tool_with_context(name, input, context);
            match checked_tool_call(name, dispatch).await {
                Ok(CheckedToolOutput::Rejected(receipt)) => (ActionOutcome::Rejected, receipt),
                Ok(CheckedToolOutput::Returned(output)) => (classify(&output), output),
                Err(error) => (
                    ActionOutcome::Unknown,
                    json!({"ok":false,"status":"unknown","error":error.to_string()}),
                ),
            }
        };
        let mut output =
            if projection == evidence::Projection::Dispatch && outcome != ActionOutcome::Rejected {
                let mut state = self.events.evidence.lock().unwrap();
                match state.as_mut() {
                    Some(state) => state.capture(evidence::EvidenceCapture {
                        scope: &self.scope,
                        call_id: &invocation_id,
                        tool: name,
                        input: &evidence_input,
                        output,
                        outcome,
                        result_bytes: self.result_bytes,
                    }),
                    None => output,
                }
            } else {
                output
            };
        if matches!(outcome, ActionOutcome::Failed | ActionOutcome::Rejected) && output.is_object()
        {
            output["ok"] = Value::Bool(false);
        }
        {
            let mut records = journal.lock().unwrap();
            records[index].outcome = outcome;
            records[index].output = Some(output.clone());
        }
        if matches!(outcome, ActionOutcome::Unknown | ActionOutcome::Cancelled) {
            return Err(self.stop("action outcome uncertain or cancelled; reconciliation required"));
        }
        Ok(output)
    }
}

/// Non-success discovery outcomes may report settled read failures but cannot
/// reconcile an uncertain invocation or make it safe to retry.
pub(crate) fn verify_settled(journal: &Journal) -> Result<()> {
    if journal.lock().unwrap().iter().any(|r| {
        matches!(
            r.outcome,
            ActionOutcome::Unknown | ActionOutcome::Executing | ActionOutcome::Cancelled
        )
    }) {
        return Err(Error::Execution("unreconciled action outcome".into()));
    }
    Ok(())
}

/// Only distinct logical actions can resolve earlier failure debt; a cached
/// receipt replay cannot be used as a new success. Invalid input may be
/// corrected; a failed execution requires a later exact-call success.
pub(crate) fn verify(journal: &Journal, require_resolved: bool) -> Result<()> {
    let records = journal.lock().unwrap();
    let mut unresolved: Vec<&ActionReceipt> = Vec::new();
    for record in records.iter() {
        match record.outcome {
            ActionOutcome::Unknown | ActionOutcome::Executing | ActionOutcome::Cancelled => {
                return Err(Error::Execution("unreconciled action outcome".into()));
            }
            ActionOutcome::Succeeded => unresolved.retain(|prior| {
                prior.name != record.name
                    || (prior.outcome != ActionOutcome::Rejected && prior.input != record.input)
            }),
            ActionOutcome::Rejected | ActionOutcome::Failed => unresolved.push(record),
            ActionOutcome::Skipped => {}
        }
    }
    // Execution failure cannot be disabled by a profile. The legacy toggle
    // only relaxes rejected proposals, which performed no action.
    if unresolved
        .iter()
        .any(|r| require_resolved || r.outcome == ActionOutcome::Failed)
    {
        return Err(Error::Execution("unresolved tool receipts".into()));
    }
    Ok(())
}
