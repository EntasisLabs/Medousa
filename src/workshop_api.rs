//! Public workshop primitives: one query tool and one mutate tool.
//!
//! The model-facing entry is a tagged action enum. Parameter schemas live on
//! each variant type — `cognition_schema` reads those types, not a parallel catalog.

use std::sync::Arc;

use async_trait::async_trait;
use schemars::JsonSchema;
use schemars::schema::Schema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(feature = "full-daemon")]
use crate::agent_runtime::turn_worker::TurnWorkerScheduler;
#[cfg(feature = "full-daemon")]
use crate::agent_runtime::turn_worker_tools::{
    CognitionSpawnTurnWorkerTool, CognitionTurnWorkerCancelTool, CognitionTurnWorkerStatusTool,
    CognitionWorkshopSteerTool, SpawnTurnWorkerInput, TurnWorkerCancelInput, TurnWorkerStatusInput,
    WorkshopSteerInput,
};
use crate::public_api::{COGNITION_WORKSHOP_MUTATE, COGNITION_WORKSHOP_QUERY};
use crate::schema_api::{
    TypedActionSchema, advertised_object_schema, string_enum_schema, typed_action_schema,
};
#[cfg(feature = "full-daemon")]
use crate::typed_tools::{CompatOption, TypedTool, serialize_output};
use crate::typed_tools::{ExternalJson, ToolId, medousa_tool};
use crate::workshop_contract::{
    EXECUTION_TARGET_INVENTORY_SCHEMA_VERSION, ExecutionPlacementResolution,
    ExecutionResolutionReason, ExecutionTargetCandidate, ExecutionTargetInventory,
    ExecutionTargetResolutionError, ExecutionTargetSelection, WorkshopSpawn,
    resolve_execution_target, workshop_spawn_type_schema,
};

const WORKSHOP_QUERY_ID: ToolId = ToolId::new(COGNITION_WORKSHOP_QUERY);
const WORKSHOP_MUTATE_ID: ToolId = ToolId::new(COGNITION_WORKSHOP_MUTATE);

#[derive(Debug, Deserialize)]
#[serde(tag = "action")]
pub enum WorkshopQueryAction {
    #[serde(rename = "workshop.status")]
    Status(WorkshopStatus),
    #[serde(rename = "workshop.targets")]
    Targets(WorkshopTargets),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action")]
pub enum WorkshopMutateAction {
    #[serde(rename = "workshop.spawn")]
    Spawn(Box<WorkshopSpawn>),
    #[serde(rename = "workshop.cancel")]
    Cancel(WorkshopCancel),
    #[serde(rename = "workshop.steer")]
    Steer(WorkshopSteer),
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct WorkshopStatus {
    /// Character offset into a worker result; use result_next_offset to read more. Requires work_id when nonzero.
    #[serde(default)]
    pub(crate) result_offset: usize,
    #[serde(default)]
    pub(crate) work_id: Option<String>,
    #[serde(default)]
    pub(crate) session_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct WorkshopTargets {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WorkshopCancel {
    pub(crate) work_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WorkshopSteer {
    /// Exact bound-workshop generation returned by begin-work
    pub(crate) work_id: String,
    /// Steer text for the bound workshop
    pub(crate) message: String,
}

impl JsonSchema for WorkshopQueryAction {
    fn schema_name() -> String {
        "WorkshopQueryAction".to_string()
    }

    fn json_schema(_: &mut schemars::r#gen::SchemaGenerator) -> Schema {
        advertised_object_schema(&[(
            "action",
            string_enum_schema(&["workshop.status", "workshop.targets"]),
            true,
        )])
    }
}

impl JsonSchema for WorkshopMutateAction {
    fn schema_name() -> String {
        "WorkshopMutateAction".to_string()
    }

    fn json_schema(_: &mut schemars::r#gen::SchemaGenerator) -> Schema {
        advertised_object_schema(&[(
            "action",
            string_enum_schema(&["workshop.spawn", "workshop.cancel", "workshop.steer"]),
            true,
        )])
    }
}

pub fn workshop_type_schemas() -> Vec<TypedActionSchema> {
    vec![
        typed_action_schema::<WorkshopStatus>(
            WORKSHOP_QUERY_ID,
            "workshop.status",
            "List or fetch status of background turn workers / bound workshop",
        ),
        typed_action_schema::<WorkshopTargets>(
            WORKSHOP_QUERY_ID,
            "workshop.targets",
            "List execution targets authorized for agent-selected worker placement",
        ),
        workshop_spawn_type_schema(),
        typed_action_schema::<WorkshopCancel>(
            WORKSHOP_MUTATE_ID,
            "workshop.cancel",
            "Cancel a worker generation owned by the active host session",
        ),
        typed_action_schema::<WorkshopSteer>(
            WORKSHOP_MUTATE_ID,
            "workshop.steer",
            "Forward principal guidance into the active bound workshop",
        ),
    ]
}

#[async_trait]
pub trait WorkshopExecution: Send + Sync {
    async fn inventory(
        &self,
        agent_only: bool,
    ) -> stasis::prelude::Result<ExecutionTargetInventory>;
    async fn status(&self, input: WorkshopStatus) -> stasis::prelude::Result<Value>;
    async fn spawn(&self, input: WorkshopSpawn) -> stasis::prelude::Result<Value>;
    async fn cancel(&self, input: WorkshopCancel) -> stasis::prelude::Result<Value>;
    async fn steer(&self, input: WorkshopSteer) -> stasis::prelude::Result<Value>;
}

/// One concrete execution authority beneath the location-neutral workshop
/// tool. The router captures placement intent before offering durable admission
/// and resolves candidates only when an adapter declines that path.
#[async_trait]
pub trait WorkshopExecutionTarget: Send + Sync {
    async fn candidates(&self) -> stasis::prelude::Result<Vec<ExecutionTargetCandidate>>;
    async fn ingress_default_runtime_id(&self) -> stasis::prelude::Result<Option<String>> {
        Ok(None)
    }
    /// Optionally durably admit a request whose placement will be resolved by
    /// the target's background worker. This is the fast path for remote targets
    /// that must not make a foreground tool turn wait on network discovery.
    async fn enqueue_spawn(
        &self,
        _input: WorkshopSpawn,
        _placement: WorkshopPlacementRequest,
    ) -> stasis::prelude::Result<Option<Value>> {
        Ok(None)
    }
    async fn spawn_resolved(
        &self,
        input: WorkshopSpawn,
        parent_runtime_id: &str,
        resolution: ExecutionPlacementResolution,
    ) -> stasis::prelude::Result<Value>;
    async fn status(&self, input: WorkshopStatus) -> stasis::prelude::Result<Value>;
    async fn cancel(&self, input: WorkshopCancel) -> stasis::prelude::Result<Value>;
    async fn steer(&self, input: WorkshopSteer) -> stasis::prelude::Result<Value>;
}

/// Supplies the runtime identity of the host turn at spawn time. Full daemons
/// bind this to the scheduler so it always matches the Stasis worker host.
pub trait WorkshopParentRuntime: Send + Sync {
    fn runtime_id(&self) -> String;
}

struct FixedWorkshopParentRuntime(String);

impl WorkshopParentRuntime for FixedWorkshopParentRuntime {
    fn runtime_id(&self) -> String {
        self.0.clone()
    }
}

#[cfg(feature = "full-daemon")]
impl WorkshopParentRuntime for TurnWorkerScheduler {
    fn runtime_id(&self) -> String {
        self.execution_runtime_id()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkshopIngressDefault {
    SameAsParent,
    /// Compatibility bridge for Personal/mobile deployments that historically
    /// exposed one explicitly bound remote daemon as their only worker.
    BoundRemote,
}

/// Placement intent captured from the admitted parent turn before remote
/// target discovery. A background admission may resolve this against a fresh,
/// authenticated candidate inventory after it has durably accepted the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkshopPlacementRequest {
    pub(crate) parent_runtime_id: String,
    pub(crate) requested: ExecutionTargetSelection,
    pub(crate) agent_selected: bool,
    pub(crate) ingress_default: bool,
}

impl WorkshopPlacementRequest {
    pub(crate) fn resolve(
        &self,
        candidates: &[ExecutionTargetCandidate],
    ) -> stasis::prelude::Result<ExecutionPlacementResolution> {
        let candidates = candidates
            .iter()
            .filter(|candidate| {
                if self.agent_selected {
                    candidate.agent_selectable
                } else {
                    candidate.user_selectable
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut resolution =
            resolve_execution_target(self.requested.clone(), &self.parent_runtime_id, &candidates)
                .map_err(target_resolution_error)?;
        if self.ingress_default {
            resolution.resolution_reason = ExecutionResolutionReason::IngressDefault;
        }
        Ok(resolution)
    }
}

pub struct WorkshopExecutionRouter {
    parent_runtime: Arc<dyn WorkshopParentRuntime>,
    ingress_default: WorkshopIngressDefault,
    targets: Vec<Arc<dyn WorkshopExecutionTarget>>,
}

impl WorkshopExecutionRouter {
    pub fn new(
        parent_runtime_id: impl Into<String>,
        ingress_default: WorkshopIngressDefault,
        targets: Vec<Arc<dyn WorkshopExecutionTarget>>,
    ) -> Self {
        Self::with_parent_runtime(
            Arc::new(FixedWorkshopParentRuntime(parent_runtime_id.into())),
            ingress_default,
            targets,
        )
    }

    pub fn with_parent_runtime(
        parent_runtime: Arc<dyn WorkshopParentRuntime>,
        ingress_default: WorkshopIngressDefault,
        targets: Vec<Arc<dyn WorkshopExecutionTarget>>,
    ) -> Self {
        Self {
            parent_runtime,
            ingress_default,
            targets,
        }
    }

    async fn candidates(
        &self,
    ) -> stasis::prelude::Result<Vec<(Arc<dyn WorkshopExecutionTarget>, ExecutionTargetCandidate)>>
    {
        let mut candidates = Vec::new();
        for target in &self.targets {
            for candidate in target.candidates().await? {
                candidates.push((target.clone(), candidate));
            }
        }
        candidates.sort_by(|left, right| left.1.runtime_id.cmp(&right.1.runtime_id));
        candidates.dedup_by(|left, right| left.1.runtime_id == right.1.runtime_id);
        Ok(candidates)
    }

    async fn capture_placement(
        &self,
        input: &WorkshopSpawn,
    ) -> stasis::prelude::Result<WorkshopPlacementRequest> {
        let parent_runtime_id = self.parent_runtime.runtime_id();
        let active_execution =
            crate::agent_runtime::execution_context::active_turn_execution_context();
        let user_default = active_execution
            .as_ref()
            .and_then(|context| context.worker_execution_target().cloned());
        let world_runtime_id = active_execution
            .as_ref()
            .map(|context| {
                crate::turn_scope::execution_runtime_for_requested_worlds(
                    &input.world_ids,
                    &context.legacy_scope().selected_worlds,
                )
            })
            .transpose()
            .map_err(|error| {
                target_resolution_error(ExecutionTargetResolutionError::UnsupportedTarget {
                    detail: error,
                })
            })?
            .flatten();
        if !input.world_ids.is_empty() && active_execution.is_none() {
            return Err(target_resolution_error(
                ExecutionTargetResolutionError::UnsupportedTarget {
                    detail: "world execution requires an admitted parent turn".to_string(),
                },
            ));
        }
        let bound_coder_runtime_id = input
            .intent
            .as_deref()
            .is_some_and(|intent| intent.eq_ignore_ascii_case("coder"))
            .then(|| {
                crate::agent_runtime::execution_context::active_turn_execution_context()
                    .and_then(|context| {
                        crate::agent_mode_state::get_session_code_binding(
                            context.session_id().as_str(),
                        )
                        .ok()
                    })
                    .and_then(|binding| binding.execution_runtime_id)
            })
            .flatten();
        let (requested, agent_selected) = if let Some(world_runtime_id) = world_runtime_id {
            let conflicting_target = user_default
                .as_ref()
                .or(input.execution_target.as_ref())
                .is_some_and(|selection| match selection {
                    ExecutionTargetSelection::SameAsParent => world_runtime_id != parent_runtime_id,
                    ExecutionTargetSelection::Exact { runtime_id } => {
                        runtime_id.trim() != world_runtime_id
                    }
                    ExecutionTargetSelection::Auto { .. } => false,
                });
            if conflicting_target {
                return Err(target_resolution_error(
                    ExecutionTargetResolutionError::UnsupportedTarget {
                        detail: "selected world belongs to a different execution workshop"
                            .to_string(),
                    },
                ));
            }
            (
                ExecutionTargetSelection::Exact {
                    runtime_id: world_runtime_id,
                },
                false,
            )
        } else {
            match user_default {
                Some(
                    requested @ (ExecutionTargetSelection::SameAsParent
                    | ExecutionTargetSelection::Exact { .. }),
                ) => (requested, false),
                Some(requested @ ExecutionTargetSelection::Auto { .. }) => input
                    .execution_target
                    .clone()
                    .map(|agent_request| (agent_request, true))
                    .unwrap_or((requested, true)),
                None if input.execution_target.is_some() => {
                    let requested = input
                        .execution_target
                        .clone()
                        .expect("checked execution target");
                    let is_bound_coder_target = matches!(
                        &requested,
                        ExecutionTargetSelection::Exact { runtime_id }
                            if bound_coder_runtime_id.as_deref() == Some(runtime_id.as_str())
                    );
                    (requested, !is_bound_coder_target)
                }
                None if self.ingress_default == WorkshopIngressDefault::SameAsParent => {
                    (ExecutionTargetSelection::SameAsParent, false)
                }
                None => {
                    let mut bound_runtime_id = None;
                    for target in &self.targets {
                        if let Some(runtime_id) = target.ingress_default_runtime_id().await? {
                            bound_runtime_id = Some(runtime_id);
                            break;
                        }
                    }
                    let runtime_id = bound_runtime_id.ok_or_else(|| {
                        target_resolution_error(ExecutionTargetResolutionError::UnsupportedTarget {
                            detail: "the legacy bound remote workshop is not configured"
                                .to_string(),
                        })
                    })?;
                    (ExecutionTargetSelection::Exact { runtime_id }, false)
                }
            }
        };
        Ok(WorkshopPlacementRequest {
            parent_runtime_id,
            requested,
            agent_selected,
            ingress_default: input.execution_target.is_none()
                && self.ingress_default == WorkshopIngressDefault::BoundRemote,
        })
    }

    async fn resolve_spawn(
        &self,
        placement: &WorkshopPlacementRequest,
    ) -> stasis::prelude::Result<(
        Arc<dyn WorkshopExecutionTarget>,
        ExecutionPlacementResolution,
    )> {
        let candidates = self.candidates().await?;
        let candidate_values = candidates
            .iter()
            .map(|(_, candidate)| candidate.clone())
            .collect::<Vec<_>>();
        let resolution = placement.resolve(&candidate_values)?;
        let target = candidates
            .into_iter()
            .find(|(_, candidate)| candidate.runtime_id == resolution.resolved_runtime_id)
            .map(|(target, _)| target)
            .ok_or_else(|| {
                target_resolution_error(ExecutionTargetResolutionError::ExactUnavailable {
                    runtime_id: resolution.resolved_runtime_id.clone(),
                })
            })?;
        Ok((target, resolution))
    }

    fn control_target(&self) -> stasis::prelude::Result<Arc<dyn WorkshopExecutionTarget>> {
        self.targets.first().cloned().ok_or_else(|| {
            target_resolution_error(ExecutionTargetResolutionError::UnsupportedTarget {
                detail: "this deployment has no workshop execution target".to_string(),
            })
        })
    }
}

fn target_resolution_error(
    error: ExecutionTargetResolutionError,
) -> stasis::domain::errors::StasisError {
    stasis::domain::errors::StasisError::PortFailure(error.to_string())
}

#[async_trait]
impl WorkshopExecution for WorkshopExecutionRouter {
    async fn inventory(
        &self,
        agent_only: bool,
    ) -> stasis::prelude::Result<ExecutionTargetInventory> {
        let parent_runtime_id = self.parent_runtime.runtime_id();
        let mut targets = self
            .candidates()
            .await?
            .into_iter()
            .map(|(_, candidate)| candidate)
            .filter(|candidate| {
                if agent_only {
                    candidate.agent_selectable
                } else {
                    candidate.user_selectable
                }
            })
            .map(|candidate| candidate.inventory_entry())
            .collect::<Vec<_>>();
        targets.dedup_by(|left, right| left.runtime_id == right.runtime_id);
        let requested_default = match self.ingress_default {
            WorkshopIngressDefault::SameAsParent => Some(parent_runtime_id.clone()),
            WorkshopIngressDefault::BoundRemote => {
                let mut runtime_id = None;
                for target in &self.targets {
                    if let Some(candidate) = target.ingress_default_runtime_id().await? {
                        runtime_id = Some(candidate);
                        break;
                    }
                }
                runtime_id
            }
        };
        let default_runtime_id = requested_default.filter(|runtime_id| {
            targets
                .iter()
                .any(|candidate| candidate.runtime_id == *runtime_id)
        });
        Ok(ExecutionTargetInventory {
            schema_version: EXECUTION_TARGET_INVENTORY_SCHEMA_VERSION,
            parent_runtime_id,
            default_runtime_id,
            targets,
        })
    }

    async fn status(&self, input: WorkshopStatus) -> stasis::prelude::Result<Value> {
        self.control_target()?.status(input).await
    }

    async fn spawn(&self, input: WorkshopSpawn) -> stasis::prelude::Result<Value> {
        let placement = self.capture_placement(&input).await.map_err(|error| {
            medousa_runtime::tool_loop::reject_tool_input(
                COGNITION_WORKSHOP_MUTATE,
                error.to_string(),
            )
        })?;
        for target in &self.targets {
            if let Some(result) = target
                .enqueue_spawn(input.clone(), placement.clone())
                .await?
            {
                return Ok(result);
            }
        }
        let (target, resolution) = self.resolve_spawn(&placement).await.map_err(|error| {
            medousa_runtime::tool_loop::reject_tool_input(
                COGNITION_WORKSHOP_MUTATE,
                error.to_string(),
            )
        })?;
        target
            .spawn_resolved(input, &placement.parent_runtime_id, resolution)
            .await
    }

    async fn cancel(&self, input: WorkshopCancel) -> stasis::prelude::Result<Value> {
        self.control_target()?.cancel(input).await
    }

    async fn steer(&self, input: WorkshopSteer) -> stasis::prelude::Result<Value> {
        self.control_target()?.steer(input).await
    }
}

pub struct CognitionWorkshopQueryTool {
    execution: Arc<dyn WorkshopExecution>,
}

pub struct CognitionWorkshopMutateTool {
    execution: Arc<dyn WorkshopExecution>,
}

pub fn register_workshop_execution_tools(
    registry: &mut impl crate::typed_tools::ToolRegistration,
    execution: Arc<dyn WorkshopExecution>,
) -> stasis::prelude::Result<()> {
    registry.register_typed_tool(CognitionWorkshopQueryTool {
        execution: execution.clone(),
    })?;
    registry.register_typed_tool(CognitionWorkshopMutateTool { execution })?;
    Ok(())
}

#[cfg(feature = "full-daemon")]
struct LocalWorkshopExecution {
    scheduler: Arc<TurnWorkerScheduler>,
}

#[cfg(feature = "full-daemon")]
#[async_trait]
impl WorkshopExecutionTarget for LocalWorkshopExecution {
    async fn candidates(&self) -> stasis::prelude::Result<Vec<ExecutionTargetCandidate>> {
        let runtime_id = self.scheduler.execution_runtime_id();
        let computer_drivers = match crate::daemon::computer_driver_host::global_computer_broker() {
            Some(broker) => broker.registrations().await,
            None => Vec::new(),
        };
        let mut capabilities = stasis::domain::runtime::placement::WorkerCapabilities::any()
            .node_id(&runtime_id)
            .platform(std::env::consts::OS)
            .architecture(std::env::consts::ARCH)
            .with_capability("assistant.work")
            .with_capability("coder.work");
        capabilities.capabilities.extend(
            crate::workshop_contract::world_driver_execution_capabilities(
                &computer_drivers,
                crate::daemon::isolated_browser_host::global_host().is_some(),
            ),
        );
        Ok(vec![ExecutionTargetCandidate::local(
            runtime_id.clone(),
            capabilities,
        )])
    }

    async fn status(&self, input: WorkshopStatus) -> stasis::prelude::Result<Value> {
        let output = CognitionTurnWorkerStatusTool::new(self.scheduler.clone())
            .invoke_typed(TurnWorkerStatusInput {
                work_id: CompatOption::from(input.work_id),
                session_id: CompatOption::from(input.session_id),
                result_offset: input.result_offset,
            })
            .await?;
        serialize_output(CognitionTurnWorkerStatusTool::tool_id(), output)
    }

    async fn spawn_resolved(
        &self,
        mut input: WorkshopSpawn,
        parent_runtime_id: &str,
        resolution: ExecutionPlacementResolution,
    ) -> stasis::prelude::Result<Value> {
        let runtime_id = self.scheduler.execution_runtime_id();
        if resolution.resolved_runtime_id != runtime_id || parent_runtime_id != runtime_id {
            return Err(target_resolution_error(
                ExecutionTargetResolutionError::ExactUnavailable {
                    runtime_id: resolution.resolved_runtime_id,
                },
            ));
        }
        input.execution_target = Some(resolution.requested);
        let output = medousa_runtime::tool_loop::delegate_tool_input(
            COGNITION_WORKSHOP_MUTATE,
            CognitionSpawnTurnWorkerTool::tool_id().as_str(),
            CognitionSpawnTurnWorkerTool::new(self.scheduler.clone()).invoke_typed(
                SpawnTurnWorkerInput {
                    intent: CompatOption::from(input.intent),
                    task: CompatOption::from(Some(input.task)),
                    user_ack: CompatOption::from(Some(input.user_ack)),
                    manuscript_id: CompatOption::from(input.manuscript_id),
                    stage_role: CompatOption::from(input.stage_role),
                    model_hint: CompatOption::from(input.model_hint),
                    reasoning_effort: CompatOption::from(input.reasoning_effort),
                    execution_target: CompatOption::from(input.execution_target),
                    world_ids: input.world_ids,
                },
            ),
        )
        .await?;
        serialize_output(CognitionSpawnTurnWorkerTool::tool_id(), output)
    }

    async fn cancel(&self, input: WorkshopCancel) -> stasis::prelude::Result<Value> {
        let output = medousa_runtime::tool_loop::delegate_tool_input(
            COGNITION_WORKSHOP_MUTATE,
            CognitionTurnWorkerCancelTool::tool_id().as_str(),
            CognitionTurnWorkerCancelTool::new(self.scheduler.clone()).invoke_typed(
                TurnWorkerCancelInput {
                    work_id: input.work_id,
                },
            ),
        )
        .await?;
        serialize_output(CognitionTurnWorkerCancelTool::tool_id(), output)
    }

    async fn steer(&self, input: WorkshopSteer) -> stasis::prelude::Result<Value> {
        let output = medousa_runtime::tool_loop::delegate_tool_input(
            COGNITION_WORKSHOP_MUTATE,
            CognitionWorkshopSteerTool::tool_id().as_str(),
            CognitionWorkshopSteerTool::new(self.scheduler.clone()).invoke_typed(
                WorkshopSteerInput {
                    work_id: input.work_id,
                    message: input.message,
                },
            ),
        )
        .await?;
        serialize_output(CognitionWorkshopSteerTool::tool_id(), output)
    }
}

#[cfg(feature = "full-daemon")]
pub fn register_workshop_tools(
    registry: &mut impl crate::typed_tools::ToolRegistration,
    scheduler: Arc<TurnWorkerScheduler>,
) -> stasis::prelude::Result<()> {
    let target: Arc<dyn WorkshopExecutionTarget> = Arc::new(LocalWorkshopExecution {
        scheduler: scheduler.clone(),
    });
    register_workshop_execution_tools(
        registry,
        Arc::new(WorkshopExecutionRouter::with_parent_runtime(
            scheduler,
            WorkshopIngressDefault::SameAsParent,
            vec![target],
        )),
    )
}

#[medousa_tool(id = WORKSHOP_QUERY_ID)]
impl CognitionWorkshopQueryTool {
    /// Read workshop/worker status and authorized targets. action is a typed name (workshop.status, workshop.targets). Fetch fields with cognition_schema types=[...].
    async fn invoke_typed(
        &self,
        action: WorkshopQueryAction,
    ) -> stasis::prelude::Result<ExternalJson> {
        Ok(ExternalJson::new(dispatch_query(self, action).await?))
    }
}

#[medousa_tool(id = WORKSHOP_MUTATE_ID)]
impl CognitionWorkshopMutateTool {
    /// Write workshop/worker control: spawn, cancel, or steer. action is a typed name (workshop.spawn, workshop.cancel, workshop.steer). For workshop.spawn supply task, user_ack and intent (e.g. general or research) unless a manuscript supplies intent. Fetch fields with cognition_schema types=[...].
    async fn invoke_typed(
        &self,
        action: WorkshopMutateAction,
    ) -> stasis::prelude::Result<ExternalJson> {
        Ok(ExternalJson::new(dispatch_mutate(self, action).await?))
    }
}

async fn dispatch_query(
    tool: &CognitionWorkshopQueryTool,
    action: WorkshopQueryAction,
) -> stasis::prelude::Result<Value> {
    match action {
        WorkshopQueryAction::Status(params) => params.execute(tool).await,
        WorkshopQueryAction::Targets(params) => params.execute(tool).await,
    }
}

async fn dispatch_mutate(
    tool: &CognitionWorkshopMutateTool,
    action: WorkshopMutateAction,
) -> stasis::prelude::Result<Value> {
    match action {
        WorkshopMutateAction::Spawn(params) => params.execute(tool).await,
        WorkshopMutateAction::Cancel(params) => params.execute(tool).await,
        WorkshopMutateAction::Steer(params) => params.execute(tool).await,
    }
}

impl WorkshopStatus {
    async fn execute(self, tool: &CognitionWorkshopQueryTool) -> stasis::prelude::Result<Value> {
        tool.execution.status(self).await
    }
}

impl WorkshopTargets {
    async fn execute(self, tool: &CognitionWorkshopQueryTool) -> stasis::prelude::Result<Value> {
        serde_json::to_value(tool.execution.inventory(true).await?)
            .map_err(|error| stasis::domain::errors::StasisError::PortFailure(error.to_string()))
    }
}

/// Review approval context lives on the full daemon. Embedded builds have no ledger.
fn review_note_for_spawn(session_id: &str) -> Option<String> {
    #[cfg(feature = "full-daemon")]
    {
        crate::wake_runtime::review_note(session_id)
    }
    #[cfg(not(feature = "full-daemon"))]
    {
        let _ = session_id;
        None
    }
}

fn worker_model_hint(model: String, provider: Option<&str>) -> String {
    match provider {
        Some(provider) if !model.contains(':') => format!("{provider}:{model}"),
        _ => model,
    }
}

impl WorkshopSpawn {
    async fn execute(
        mut self,
        tool: &CognitionWorkshopMutateTool,
    ) -> stasis::prelude::Result<Value> {
        if let Some(model) = self.model.take() {
            if self.model_hint.is_some()
                || model.trim().is_empty()
                || model.len() > 512
                || model.chars().any(char::is_control)
            {
                return Err(medousa_runtime::tool_loop::reject_tool_input(
                    COGNITION_WORKSHOP_MUTATE,
                    "Use one non-empty model or model_hint".to_string(),
                ));
            }
            // Preserve the current account for bare model IDs (in particular
            // openai-codex vs openai). Legacy model_hint keeps its inference rules.
            let turn = crate::execution_context::active_turn_execution_context();
            self.model_hint = Some(worker_model_hint(
                model,
                turn.as_ref().map(|t| t.route().provider()),
            ));
        }
        if self
            .reasoning_effort
            .as_ref()
            .is_some_and(|v| v.trim().is_empty() || v.len() > 64 || v.chars().any(char::is_control))
        {
            return Err(medousa_runtime::tool_loop::reject_tool_input(
                COGNITION_WORKSHOP_MUTATE,
                "Use a supported reasoning_effort or omit it".to_string(),
            ));
        }
        // The local wake ledger exists only in the full daemon; spawning is shared.
        #[cfg(feature = "full-daemon")]
        let mentions_review = format!(
            "{} {} {}",
            self.intent.as_deref().unwrap_or(""),
            self.task,
            self.user_ack
        )
        .to_ascii_lowercase()
        .contains("review");
        let value = tool.execution.spawn(self).await?;
        #[cfg(feature = "full-daemon")]
        let mut value = value;
        #[cfg(feature = "full-daemon")]
        if mentions_review
            && let Some(turn) =
                crate::agent_runtime::execution_context::active_turn_execution_context()
            && let Some(note) = review_note_for_spawn(turn.session_id().as_str())
            && let Some(map) = value.as_object_mut()
        {
            map.insert("review_context".to_string(), Value::String(note));
        }
        Ok(value)
    }
}

impl WorkshopCancel {
    async fn execute(self, tool: &CognitionWorkshopMutateTool) -> stasis::prelude::Result<Value> {
        tool.execution.cancel(self).await
    }
}

impl WorkshopSteer {
    async fn execute(self, tool: &CognitionWorkshopMutateTool) -> stasis::prelude::Result<Value> {
        tool.execution.steer(self).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop_contract::ExecutionTargetRequirements;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeExecutionTarget {
        runtime_id: String,
        spawn_count: Arc<AtomicUsize>,
        user_selectable: bool,
        agent_selectable: bool,
    }

    #[async_trait]
    impl WorkshopExecutionTarget for FakeExecutionTarget {
        async fn candidates(&self) -> stasis::prelude::Result<Vec<ExecutionTargetCandidate>> {
            Ok(vec![ExecutionTargetCandidate {
                runtime_id: self.runtime_id.clone(),
                label: self.runtime_id.clone(),
                capabilities: stasis::domain::runtime::placement::WorkerCapabilities::any()
                    .node_id(&self.runtime_id)
                    .with_capability("assistant.work"),
                user_selectable: self.user_selectable,
                agent_selectable: self.agent_selectable,
            }])
        }

        async fn spawn_resolved(
            &self,
            _input: WorkshopSpawn,
            parent_runtime_id: &str,
            resolution: ExecutionPlacementResolution,
        ) -> stasis::prelude::Result<Value> {
            self.spawn_count.fetch_add(1, Ordering::SeqCst);
            Ok(json!({
                "parent_runtime_id": parent_runtime_id,
                "execution_placement": resolution,
            }))
        }

        async fn status(&self, _input: WorkshopStatus) -> stasis::prelude::Result<Value> {
            Ok(json!({ "ok": true }))
        }

        async fn cancel(&self, _input: WorkshopCancel) -> stasis::prelude::Result<Value> {
            Ok(json!({ "ok": true }))
        }

        async fn steer(&self, _input: WorkshopSteer) -> stasis::prelude::Result<Value> {
            Ok(json!({ "ok": true }))
        }
    }

    struct AsyncAdmissionTarget {
        candidate_calls: Arc<AtomicUsize>,
        placement: Arc<std::sync::Mutex<Option<WorkshopPlacementRequest>>>,
    }

    #[async_trait]
    impl WorkshopExecutionTarget for AsyncAdmissionTarget {
        async fn candidates(&self) -> stasis::prelude::Result<Vec<ExecutionTargetCandidate>> {
            self.candidate_calls.fetch_add(1, Ordering::SeqCst);
            std::future::pending().await
        }

        async fn ingress_default_runtime_id(&self) -> stasis::prelude::Result<Option<String>> {
            Ok(Some("runtime-remote".to_string()))
        }

        async fn enqueue_spawn(
            &self,
            input: WorkshopSpawn,
            placement: WorkshopPlacementRequest,
        ) -> stasis::prelude::Result<Option<Value>> {
            assert_eq!(input.task, "look this up");
            *self.placement.lock().expect("placement lock") = Some(placement);
            Ok(Some(json!({ "ok": true, "status": "pending" })))
        }

        async fn spawn_resolved(
            &self,
            _input: WorkshopSpawn,
            _parent_runtime_id: &str,
            _resolution: ExecutionPlacementResolution,
        ) -> stasis::prelude::Result<Value> {
            panic!("async admission should not resolve candidates in the foreground")
        }

        async fn status(&self, _input: WorkshopStatus) -> stasis::prelude::Result<Value> {
            Ok(json!({ "ok": true }))
        }

        async fn cancel(&self, _input: WorkshopCancel) -> stasis::prelude::Result<Value> {
            Ok(json!({ "ok": true }))
        }

        async fn steer(&self, _input: WorkshopSteer) -> stasis::prelude::Result<Value> {
            Ok(json!({ "ok": true }))
        }
    }

    #[test]
    fn explicit_worker_model_respects_the_parent_account_and_qualified_routes() {
        let parent = Some("openai-codex");
        assert_eq!(
            worker_model_hint("gpt-6.2-sol".into(), parent),
            "openai-codex:gpt-6.2-sol"
        );
        assert_eq!(
            worker_model_hint("openai:gpt-6.2-sol".into(), parent),
            "openai:gpt-6.2-sol"
        );
        let spawn: WorkshopSpawn = serde_json::from_value(serde_json::json!({
            "task":"review", "user_ack":"starting", "model":"worker", "reasoning_effort":"low"
        }))
        .unwrap();
        assert_eq!(spawn.model.as_deref(), Some("worker"));
        assert_eq!(spawn.reasoning_effort.as_deref(), Some("low"));
        assert!(spawn.model_hint.is_none());
    }

    fn spawn_for(target: Option<ExecutionTargetSelection>) -> WorkshopSpawn {
        WorkshopSpawn {
            intent: Some("research".to_string()),
            task: "look this up".to_string(),
            user_ack: "On it".to_string(),
            manuscript_id: None,
            stage_role: None,
            model_hint: None,
            model: None,
            reasoning_effort: None,
            execution_target: target,
            world_ids: Vec::new(),
            code_project_setup: None,
        }
    }

    #[test]
    fn workshop_actions_carry_their_params() {
        let query: WorkshopQueryAction = serde_json::from_value(json!({
            "action": "workshop.status",
            "work_id": "work-1"
        }))
        .expect("status");
        match query {
            WorkshopQueryAction::Status(WorkshopStatus { work_id, .. }) => {
                assert_eq!(work_id.as_deref(), Some("work-1"));
            }
            WorkshopQueryAction::Targets(_) => panic!("expected workshop.status"),
        }
        let mutate: WorkshopMutateAction = serde_json::from_value(json!({
            "action": "workshop.spawn",
            "intent": "research",
            "task": "look this up",
            "user_ack": "On it."
        }))
        .expect("spawn");
        match mutate {
            WorkshopMutateAction::Spawn(params) => {
                let WorkshopSpawn { intent, task, .. } = *params;
                assert_eq!(intent.as_deref(), Some("research"));
                assert_eq!(task, "look this up");
            }
            other => panic!("expected workshop.spawn, got {other:?}"),
        }
    }

    #[test]
    fn advertised_schemas_are_action_enums_only() {
        let query =
            serde_json::to_value(schemars::schema_for!(WorkshopQueryAction)).expect("query");
        let mutate =
            serde_json::to_value(schemars::schema_for!(WorkshopMutateAction)).expect("mutate");
        for schema in [&query, &mutate] {
            let props = schema["properties"].as_object().expect("properties");
            assert_eq!(props.len(), 1);
            assert!(
                props["action"]["enum"]
                    .as_array()
                    .is_some_and(|values| !values.is_empty())
            );
            assert_eq!(schema["additionalProperties"], true);
        }
    }

    #[tokio::test]
    async fn exact_unavailable_target_fails_before_execution() {
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let router = WorkshopExecutionRouter::new(
            "runtime-local",
            WorkshopIngressDefault::SameAsParent,
            vec![Arc::new(FakeExecutionTarget {
                runtime_id: "runtime-local".to_string(),
                spawn_count: spawn_count.clone(),
                user_selectable: true,
                agent_selectable: true,
            })],
        );
        let error = router
            .spawn(spawn_for(Some(ExecutionTargetSelection::Exact {
                runtime_id: "runtime-offline".to_string(),
            })))
            .await
            .expect_err("unavailable target");
        assert!(error.to_string().contains("execution_target_unavailable"));
        assert_eq!(spawn_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn review_spawn_routes_without_local_review_state() {
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let tool = CognitionWorkshopMutateTool {
            execution: Arc::new(WorkshopExecutionRouter::new(
                "runtime-parent",
                WorkshopIngressDefault::SameAsParent,
                vec![Arc::new(FakeExecutionTarget {
                    runtime_id: "runtime-remote".to_string(),
                    spawn_count: spawn_count.clone(),
                    user_selectable: true,
                    agent_selectable: true,
                })],
            )),
        };
        let mut input = spawn_for(Some(ExecutionTargetSelection::Exact {
            runtime_id: "runtime-remote".to_string(),
        }));
        input.intent = Some("review".to_string());
        let output = input.execute(&tool).await.expect("review spawn");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            output["execution_placement"]["resolved_runtime_id"],
            "runtime-remote"
        );
        assert!(output.get("review_context").is_none());
    }

    #[tokio::test]
    async fn exact_target_routes_once_with_matching_provenance() {
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::SameAsParent,
            vec![Arc::new(FakeExecutionTarget {
                runtime_id: "runtime-remote".to_string(),
                spawn_count: spawn_count.clone(),
                user_selectable: true,
                agent_selectable: true,
            })],
        );
        let output = router
            .spawn(spawn_for(Some(ExecutionTargetSelection::Exact {
                runtime_id: "runtime-remote".to_string(),
            })))
            .await
            .expect("route exact target");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            output["execution_placement"]["resolved_runtime_id"],
            "runtime-remote"
        );
        assert_eq!(output["parent_runtime_id"], "runtime-parent");
    }

    #[tokio::test]
    async fn durable_remote_admission_precedes_candidate_discovery() {
        let candidate_calls = Arc::new(AtomicUsize::new(0));
        let placement = Arc::new(std::sync::Mutex::new(None));
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::BoundRemote,
            vec![Arc::new(AsyncAdmissionTarget {
                candidate_calls: candidate_calls.clone(),
                placement: placement.clone(),
            })],
        );

        let output = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            router.spawn(spawn_for(None)),
        )
        .await
        .expect("remote admission should return without discovery")
        .expect("remote admission");

        assert_eq!(output["status"], "pending");
        assert_eq!(candidate_calls.load(Ordering::SeqCst), 0);
        let placement = placement
            .lock()
            .expect("placement lock")
            .clone()
            .expect("captured placement");
        assert_eq!(placement.parent_runtime_id, "runtime-parent");
        assert_eq!(
            placement.requested,
            ExecutionTargetSelection::Exact {
                runtime_id: "runtime-remote".to_string(),
            }
        );
        assert!(!placement.agent_selected);
        assert!(placement.ingress_default);
    }

    #[tokio::test]
    async fn admitted_world_pins_its_user_authorized_runtime() {
        use crate::agent_runtime::execution_context::{
            ProviderRoute, SurfaceCapabilities, TurnExecutionContext, with_turn_execution_context,
        };
        use crate::request_principal::{RequestPrincipal, TransportClass};
        use crate::session_storage::SessionId;
        use crate::turn_continuation::TurnContinuationScope;
        use medousa_types::TurnWorldSelection;
        use std::time::{Duration, Instant};
        use tokio_util::sync::CancellationToken;

        let spawn_count = Arc::new(AtomicUsize::new(0));
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::SameAsParent,
            vec![Arc::new(FakeExecutionTarget {
                runtime_id: "runtime-world".to_string(),
                spawn_count: spawn_count.clone(),
                user_selectable: true,
                agent_selectable: false,
            })],
        );
        let scope = TurnContinuationScope {
            turn_correlation_id: "turn-world-placement".to_string(),
            session_id: "session-world-placement".to_string(),
            identity_user_id: None,
            original_prompt: "use this browser".to_string(),
            delivery_target: None,
            provider: "test".to_string(),
            model: "test".to_string(),
            response_depth_mode: "standard".to_string(),
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: true,
            browser_driver_id: None,
            selected_worlds: vec![TurnWorldSelection {
                world_id: "world:browser:selected".to_string(),
                execution_runtime_id: "runtime-world".to_string(),
            }],
            channel_surface: None,
        };
        let context = Arc::new(TurnExecutionContext::new(
            "turn-world-placement",
            "turn-world-placement",
            SessionId::parse("session-world-placement").expect("session"),
            RequestPrincipal::local_app(Arc::from("test"), TransportClass::Loopback),
            ProviderRoute::new("test", "test"),
            SurfaceCapabilities::default(),
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(60),
            scope,
        ));
        let mut spawn = spawn_for(None);
        spawn.world_ids = vec!["world:browser:selected".to_string()];

        let output = with_turn_execution_context(context, router.spawn(spawn))
            .await
            .expect("operator-selected world should pin its owning runtime");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            output["execution_placement"]["resolved_runtime_id"],
            "runtime-world"
        );
    }

    #[tokio::test]
    async fn admitted_world_rejects_a_conflicting_user_target() {
        use crate::agent_runtime::execution_context::{
            ProviderRoute, SurfaceCapabilities, TurnExecutionContext, with_turn_execution_context,
        };
        use crate::request_principal::{RequestPrincipal, TransportClass};
        use crate::session_storage::SessionId;
        use crate::turn_continuation::TurnContinuationScope;
        use medousa_types::TurnWorldSelection;
        use std::time::{Duration, Instant};
        use tokio_util::sync::CancellationToken;

        let spawn_count = Arc::new(AtomicUsize::new(0));
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::SameAsParent,
            vec![Arc::new(FakeExecutionTarget {
                runtime_id: "runtime-world".to_string(),
                spawn_count: spawn_count.clone(),
                user_selectable: true,
                agent_selectable: true,
            })],
        );
        let scope = TurnContinuationScope {
            turn_correlation_id: "turn-world-conflict".to_string(),
            session_id: "session-world-conflict".to_string(),
            identity_user_id: None,
            original_prompt: "use this browser".to_string(),
            delivery_target: None,
            provider: "test".to_string(),
            model: "test".to_string(),
            response_depth_mode: "standard".to_string(),
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: true,
            browser_driver_id: None,
            selected_worlds: vec![TurnWorldSelection {
                world_id: "world:browser:selected".to_string(),
                execution_runtime_id: "runtime-world".to_string(),
            }],
            channel_surface: None,
        };
        let context = Arc::new(
            TurnExecutionContext::new(
                "turn-world-conflict",
                "turn-world-conflict",
                SessionId::parse("session-world-conflict").expect("session"),
                RequestPrincipal::local_app(Arc::from("test"), TransportClass::Loopback),
                ProviderRoute::new("test", "test"),
                SurfaceCapabilities::default(),
                CancellationToken::new(),
                Instant::now() + Duration::from_secs(60),
                scope,
            )
            .with_worker_execution_target(ExecutionTargetSelection::SameAsParent),
        );
        let mut spawn = spawn_for(None);
        spawn.world_ids = vec!["world:browser:selected".to_string()];

        let error = with_turn_execution_context(context, router.spawn(spawn))
            .await
            .expect_err("conflicting user placement must fail closed");
        assert!(error.to_string().contains("different execution workshop"));
        assert_eq!(spawn_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn agent_cannot_select_a_user_only_target() {
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::SameAsParent,
            vec![Arc::new(FakeExecutionTarget {
                runtime_id: "runtime-user-only".to_string(),
                spawn_count: spawn_count.clone(),
                user_selectable: true,
                agent_selectable: false,
            })],
        );
        let error = router
            .spawn(spawn_for(Some(ExecutionTargetSelection::Exact {
                runtime_id: "runtime-user-only".to_string(),
            })))
            .await
            .expect_err("model-selected target must require agent targeting");
        assert!(error.to_string().contains("execution_target_unavailable"));
        assert_eq!(spawn_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn user_default_can_select_a_user_only_target() {
        use crate::agent_runtime::execution_context::{
            ProviderRoute, SurfaceCapabilities, TurnExecutionContext, with_turn_execution_context,
        };
        use crate::request_principal::{RequestPrincipal, TransportClass};
        use crate::session_storage::SessionId;
        use crate::turn_continuation::TurnContinuationScope;
        use std::time::{Duration, Instant};
        use tokio_util::sync::CancellationToken;

        let spawn_count = Arc::new(AtomicUsize::new(0));
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::SameAsParent,
            vec![Arc::new(FakeExecutionTarget {
                runtime_id: "runtime-user-only".to_string(),
                spawn_count: spawn_count.clone(),
                user_selectable: true,
                agent_selectable: false,
            })],
        );
        let scope = TurnContinuationScope {
            turn_correlation_id: "turn-user-placement".to_string(),
            session_id: "session-user-placement".to_string(),
            identity_user_id: None,
            original_prompt: "help me".to_string(),
            delivery_target: None,
            provider: "test".to_string(),
            model: "test".to_string(),
            response_depth_mode: "standard".to_string(),
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: false,
            browser_driver_id: None,
            selected_worlds: Vec::new(),
            channel_surface: None,
        };
        let context = TurnExecutionContext::new(
            "turn-user-placement",
            "turn-user-placement",
            SessionId::parse("session-user-placement").expect("session"),
            RequestPrincipal::local_app(Arc::from("test"), TransportClass::Loopback),
            ProviderRoute::new("test", "test"),
            SurfaceCapabilities::default(),
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(60),
            scope,
        )
        .with_worker_execution_target(ExecutionTargetSelection::Exact {
            runtime_id: "runtime-user-only".to_string(),
        });

        let output = with_turn_execution_context(
            Arc::new(context),
            router.spawn(spawn_for(Some(ExecutionTargetSelection::Exact {
                runtime_id: "runtime-agent-invented".to_string(),
            }))),
        )
        .await
        .expect("explicit user placement overrides model placement");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            output["execution_placement"]["resolved_runtime_id"],
            "runtime-user-only"
        );
    }

    #[tokio::test]
    async fn agent_inventory_omits_user_only_targets() {
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::SameAsParent,
            vec![
                Arc::new(FakeExecutionTarget {
                    runtime_id: "runtime-agent".to_string(),
                    spawn_count: Arc::new(AtomicUsize::new(0)),
                    user_selectable: true,
                    agent_selectable: true,
                }),
                Arc::new(FakeExecutionTarget {
                    runtime_id: "runtime-user-only".to_string(),
                    spawn_count: Arc::new(AtomicUsize::new(0)),
                    user_selectable: true,
                    agent_selectable: false,
                }),
            ],
        );
        let inventory = router.inventory(true).await.expect("agent inventory");
        assert_eq!(inventory.targets.len(), 1);
        assert_eq!(inventory.targets[0].runtime_id, "runtime-agent");
    }

    #[tokio::test]
    async fn agent_auto_uses_only_agent_selectable_targets() {
        let user_only_spawns = Arc::new(AtomicUsize::new(0));
        let agent_spawns = Arc::new(AtomicUsize::new(0));
        let router = WorkshopExecutionRouter::new(
            "runtime-parent",
            WorkshopIngressDefault::SameAsParent,
            vec![
                Arc::new(FakeExecutionTarget {
                    runtime_id: "runtime-a-user-only".to_string(),
                    spawn_count: user_only_spawns.clone(),
                    user_selectable: true,
                    agent_selectable: false,
                }),
                Arc::new(FakeExecutionTarget {
                    runtime_id: "runtime-z-agent".to_string(),
                    spawn_count: agent_spawns.clone(),
                    user_selectable: true,
                    agent_selectable: true,
                }),
            ],
        );
        let output = router
            .spawn(spawn_for(Some(ExecutionTargetSelection::Auto {
                requirements: ExecutionTargetRequirements::default(),
            })))
            .await
            .expect("authorized auto target");
        assert_eq!(user_only_spawns.load(Ordering::SeqCst), 0);
        assert_eq!(agent_spawns.load(Ordering::SeqCst), 1);
        assert_eq!(
            output["execution_placement"]["resolved_runtime_id"],
            "runtime-z-agent"
        );
    }
}
