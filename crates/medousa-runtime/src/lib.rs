//! Portable foreground-turn runtime shared by Medousa daemon deployments.
//!
//! This crate owns Medousa's completion semantics and, as extraction proceeds,
//! the production tool loop. Host capabilities enter through explicit ports;
//! transport, process, vault, and delivery infrastructure stay outside. Stasis
//! remains authoritative for deployed-node capabilities and work admission.

pub mod budget;
pub mod checkpoint;
pub mod completion_fsm;
pub mod context;
pub mod context_hud;
#[cfg(feature = "provider")]
pub mod credentialed_ai;
pub mod execution_boundary;
pub mod execution_policy;
pub mod inference_usage;
pub mod inference_window;
pub mod loop_gate;
pub mod loop_state;
pub mod perception;
pub mod ports;
pub mod provider_stream;
pub mod request_context;
pub mod system_one;
pub mod tool_loop;
pub mod turn_context;
pub mod turn_control;
pub mod turn_orchestration;
pub mod turn_presentation;
pub mod windowed_client;
pub mod work_environment;

/// Maximum user prompt admitted to one foreground production turn.
pub const MAX_REQUEST_PROMPT_CHARS: usize = 48_000;

#[cfg(test)]
mod golden_turn;
#[cfg(test)]
mod target_chronological_contract;

pub use budget::{TurnBudget, TurnOrchestrationState};
pub use checkpoint::{
    ActiveTurnCheckpointSink, ActiveTurnCheckpointStatus, ActiveTurnCounters,
    ActiveTurnResumeState, ActiveTurnTranscript, CheckpointToolInvocation, OutstandingTurnBoundary,
    SafeCheckpointBoundary, TOOL_ROUND_BUDGET_EXHAUSTED_REASON, ToolLoopCheckpointState,
};
pub use completion_fsm::{
    AfterToolsRoundContext, ContinueReason, NoToolDebtRoundContext, TurnCompletionProfile,
    TurnRoundAction, continue_control_message, decide_after_tools_text_round,
    decide_no_tool_debt_text_round,
};
#[cfg(feature = "provider")]
pub use credentialed_ai::{
    CredentialProvider, CredentialedAiChatBuildError, CredentialedAiChatClient,
    CredentialedAiChatConfig, CredentialedAiChatConfigError, ProviderCredential,
    ProviderCredentialError, genai_model_target, resolve_genai_adapter_kind,
};
pub use execution_boundary::{
    TurnExecutionBoundary, TurnExecutionBoundaryError, active_turn_execution_boundary,
    await_turn_boundary, missing_turn_execution_boundary_invocations, wait_for_turn_deadline,
    with_turn_execution_boundary,
};
pub use loop_gate::{
    DEFAULT_FOREGROUND_MAX_TOOL_ROUNDS, TOOL_ROUND_LIMIT_ENV, ToolLoopCompletionGate,
    ToolLoopCompletionGateConfig, WakeLoopHooks, collect_tool_names, tool_round_limit_enabled,
};
pub use ports::{
    DelegationControlPort, HostHandoffPort, HydratedToolObservation, ModelResponseCompleted,
    ModelResponseEventPort, PendingTurnBudgetApproval, PerceptionEvidencePort,
    PerceptionEvidenceRequest, PersistedPerceptionEvidence, RuntimePortFuture, RuntimePorts,
    ToolObservationHydrationPort, ToolObservationHydrationRequest, ToolRunEventPort, ToolRunFinish,
    ToolRunStart, TurnBudgetApprovalPort, TurnBudgetApprovalRequest, TurnBudgetApprovalResolution,
    TurnLedgerSink, TurnPresentationPort, TurnSteerMessage,
};
pub use system_one::{
    SYSTEM_ONE_EVALUATION_SCHEMA_VERSION, SYSTEM_ONE_MODE_ENV, SYSTEM_ONE_SCHEMA_VERSION,
    SystemOneDecision, SystemOneEngine, SystemOneError, SystemOneEvaluationRecord, SystemOneInput,
    SystemOneMode, SystemOnePolicy, SystemOneRecommendation, TurnIntent,
};
pub use tool_loop::MedousaToolLoopPipeline;
pub use turn_context::{HostTurnContext, ToolLaneState, ToolRoundContextProvider};
pub use turn_presentation::append_voice_preset_hint;
pub use work_environment::{
    InMemoryWorkEnvironmentPort, MAX_WORK_ENVIRONMENT_ARTIFACT_BYTES,
    MAX_WORK_ENVIRONMENT_ARTIFACT_TOTAL_BYTES, MAX_WORK_ENVIRONMENT_ARTIFACTS,
    MAX_WORK_ENVIRONMENT_RETENTION, MAX_WORK_ENVIRONMENT_STDIN_BYTES,
    OCI_WORK_ENVIRONMENT_CAPABILITY, WORK_ENVIRONMENT_CHECKPOINT_SCHEMA_VERSION,
    WORK_ENVIRONMENT_WORKSPACE_ROOT, WorkEnvironmentArtifact, WorkEnvironmentArtifactRequest,
    WorkEnvironmentBinding, WorkEnvironmentCheckpoint, WorkEnvironmentCheckpointManifest,
    WorkEnvironmentCheckpointPolicy, WorkEnvironmentError, WorkEnvironmentExecRequest,
    WorkEnvironmentExecResult, WorkEnvironmentFence, WorkEnvironmentHandle, WorkEnvironmentId,
    WorkEnvironmentImage, WorkEnvironmentMount, WorkEnvironmentMountAccess,
    WorkEnvironmentMountKind, WorkEnvironmentNetworkPolicy, WorkEnvironmentPhase,
    WorkEnvironmentPort, WorkEnvironmentPtyHandle, WorkEnvironmentPtyRequest,
    WorkEnvironmentPublication, WorkEnvironmentPublicationResult, WorkEnvironmentRepository,
    WorkEnvironmentRequirements, WorkEnvironmentRetention, WorkEnvironmentSpec,
    WorkEnvironmentState, WorkEnvironmentStopReason, WorkspaceId,
};
