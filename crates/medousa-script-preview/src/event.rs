//! Evaluate into a value only. Publication belongs to the owner ledger, never
//! the interceptor: a failed evaluation or lost write can be retried safely.
use super::*;
pub use grapheme_artifact::{Capability, CapabilityPolicy, ExecutionOutcome};
use grapheme_runtime::{ExportedOp, PolicyGuard, ResourceLimits, host::HostCallError};
use grapheme_sdk::FuelBudget;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub fn manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "automation".into(),
        version: "1.0.0".into(),
        abi: ModuleAbi::MirV1,
        entrypoint: "automation.host".into(),
        exported_ops: ["follow_up", "notify"]
            .into_iter()
            .map(|op| ExportedOp {
                op: op.into(),
                input_schema_ref: None,
                output_schema_ref: None,
                effect: EffectKind::Control,
            })
            .collect(),
        required_capabilities: vec![],
        limits: ResourceLimits {
            max_cpu_ms: 250,
            max_memory_mb: 16,
            max_io_bytes: 1024,
            max_network_calls: 0,
        },
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Action {
    pub kind: String,
    pub message: String,
}

impl Snapshot {
    pub fn event_plan(&self, script: &Script) -> Result<Plan, Denial> {
        let plan = self.check(script, script, 1, true)?;
        if plan.operations.len() != 1 {
            return Err(Unsupported);
        }
        Ok(plan)
    }

    pub fn evaluate(
        &self,
        script: &Script,
        binding: &str,
        input: Value,
    ) -> Result<(Value, Option<Action>), Denial> {
        let plan = self.event_plan(script)?;
        if plan.binding != binding {
            return Err(BindingDrift);
        }
        execute(&self.source, &plan.operations[0], input, 16)
    }
}

fn execute(
    source: &str,
    operation: &str,
    input: Value,
    steps: u64,
) -> Result<(Value, Option<Action>), Denial> {
    let staged = Arc::new(Mutex::new(None));
    let output = staged.clone();
    let event = input.clone();
    let expected = operation.to_owned();
    let engine = GraphemeEngine::builder()
        .configure_module_registry(|registry| registry.register_host_module(manifest()))
        .with_max_steps(Some(16))
        .with_max_call_depth(Some(2))
        .with_fuel(FuelBudget {
            max_steps: Some(steps),
            timeout: Some(Duration::from_millis(250)),
        })
        .with_policy_guard(PolicyGuard::default())
        .with_capability_policy(CapabilityPolicy {
            allowed: vec![Capability(expected.clone())],
            denied: vec![],
        })
        .with_capability_interceptor(move |call| {
            let deny = || HostCallError::Fatal("event call denied".into());
            if call.capability != expected {
                return Some(Err(deny()));
            }
            match (call.module.as_deref(), call.op.as_str()) {
                (Some("core"), "echo") => None,
                (Some("automation"), "follow_up" | "notify") => Some((|| {
                    let text = call
                        .args
                        .get("message")
                        .and_then(Value::as_str)
                        .ok_or_else(deny)?;
                    let mut message = text.to_owned();
                    for field in ["id", "work_id", "kind", "causation"] {
                        if let Some(value) = event[field].as_str() {
                            message = message.replace(&format!("{{{field}}}"), value);
                        }
                    }
                    if message.trim().is_empty()
                        || message.len() > 512
                        || message.chars().any(char::is_control)
                    {
                        return Err(deny());
                    }
                    let action = Action {
                        kind: call.op.clone(),
                        message,
                    };
                    let result = json!({"action":action.kind,"event_id":event["id"]});
                    if output.lock().map_err(|_| deny())?.replace(action).is_some() {
                        return Err(deny());
                    }
                    Ok(result)
                })()),
                _ => Some(Err(deny())),
            }
        })
        .build();
    let result = engine
        .execute_source_with_initial_state(source, Some(input))
        .map_err(|_| Unsupported)?;
    if !matches!(result.execution.outcome, ExecutionOutcome::Succeeded) {
        return Err(NotAllowed);
    }
    let action = staged.lock().map_err(|_| Unavailable)?.take();
    if operation.starts_with("automation.") != action.is_some() {
        return Err(Unsupported);
    }
    let value = result
        .final_state
        .get("current")
        .cloned()
        .unwrap_or(Value::Null);
    if value.to_string().len() > 2048 {
        return Err(Limit);
    }
    Ok((value, action))
}

#[test]
fn event_evaluator() {
    let source = r#"query Review { automation.follow_up(message: "Review {work_id}") { state { current } } }"#;
    let input = json!({"work_id":"work-a","id":"event-a"});
    let (result, action) = execute(source, "automation.follow_up", input.clone(), 16).unwrap();
    assert_eq!(action.unwrap().message, "Review work-a");
    assert_eq!(result["event_id"], "event-a");
    assert!(execute(source, "automation.follow_up", input.clone(), 0).is_err());
    assert!(execute(source, "core.echo", input, 16).is_err());
}
