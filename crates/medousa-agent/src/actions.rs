//! Turn-scoped reconciliation at the Stasis registry boundary. Not a durable job store.
use super::*;
use serde_json::{Value, json};

/// Registry admission and observed outcome, independent of model prose. An
/// interrupted dispatch is Unknown, not Cancelled: effects may have occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    Executing,
    Rejected,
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
    if output
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        == Some("invalid_arguments")
    {
        return Rejected;
    }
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
    if output
        .get("exit_code")
        .is_some_and(|code| code.as_i64().is_none())
    {
        return Unknown;
    }
    Succeeded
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
    pub events: Arc<Events>,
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
        let allowed = self
            .events
            .evidence
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|e| e.allowed(name, &input));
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
        let output = if !allowed {
            json!({"ok":false,"error":{"code":"invalid_arguments","message":"action outside current evidence projection"}})
        } else {
            match self
                .inner
                .invoke_tool_with_context(name, input, context)
                .await
            {
                Ok(value) => value,
                Err(error) => {
                    // The pinned Stasis registry uses this reserved prefix for
                    // input schema validation, before calling the implementation.
                    // SDK host tools must not use it for post-dispatch errors.
                    let message = error.to_string();
                    if message.starts_with("port failure: policy violation: tool ")
                        || message.starts_with("port failure: invalid input for tool ")
                        || message.starts_with("port failure: arguments exceed byte budget")
                        || message.starts_with("port failure: tool not exposed for this turn")
                        || message.starts_with("port failure: tool not registered:")
                    {
                        json!({"ok":false,"error":{"code":"invalid_arguments","message":message}})
                    } else {
                        // A transport error can be a lost acknowledgement. No
                        // generic registry-level retry or durable reconciliation.
                        json!({"ok":false,"status":"unknown","error":message})
                    }
                }
            }
        };
        let outcome = classify(&output);
        let mut output = if allowed {
            let mut state = self.events.evidence.lock().unwrap();
            match state.as_mut() {
                Some(state) => state.capture(
                    &self.scope,
                    &invocation_id,
                    name,
                    &evidence_input,
                    output,
                    outcome,
                ),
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
