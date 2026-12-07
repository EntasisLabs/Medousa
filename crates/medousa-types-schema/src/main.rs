//! Export JSON Schema for `medousa-types` wire DTOs used by the daemon contract.
//!
//! This is the schemars implementation for names bound in
//! `src/daemon/contract_bindings.rs`, not a second route inventory. Adding a
//! named non-opaque SchemaRef requires an `export_type!` here (or an explicit
//! allowlist in `schema_catalog_covers_named_contract_bindings`).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use medousa_types::{data::*, folders::*};
use medousa_types::*;
use schemars::schema::RootSchema;
use schemars::schema_for;

macro_rules! export_type {
    ($map:expr, $ty:ty, $name:expr) => {
        $map.insert($name.to_string(), schema_for!($ty));
    };
}

fn main() {
    let mut schemas: BTreeMap<String, RootSchema> = BTreeMap::new();
    export_type!(
        schemas,
        ReviewProviderListResponse,
        "ReviewProviderListResponse"
    );
    export_type!(schemas, ReviewProviderMutation, "ReviewProviderMutation");
    export_type!(
        schemas,
        CreativeCodeContextRequest,
        "CreativeCodeContextRequest"
    );
    export_type!(schemas, CreativeCodeContext, "CreativeCodeContext");
    export_type!(schemas, BrowserDesignCapture, "BrowserDesignCapture");
    export_type!(
        schemas,
        BrowserDesignPageCapture,
        "BrowserDesignPageCapture"
    );
    export_type!(schemas, CreativeJobRequest, "CreativeJobRequest");
    export_type!(schemas, CreativeJob, "CreativeJob");
    export_type!(schemas, CreativeJobListResponse, "CreativeJobListResponse");
    export_type!(schemas, CreativeCreateRequest, "CreativeCreateRequest");
    export_type!(schemas, CreativeDocument, "CreativeDocument");
    export_type!(
        schemas,
        CreativeMutationResponse,
        "CreativeMutationResponse"
    );
    export_type!(schemas, CreativeTransaction, "CreativeTransaction");
    export_type!(schemas, CreativeHistoryRequest, "CreativeHistoryRequest");
    export_type!(schemas, CreativeListQuery, "CreativeListQuery");
    export_type!(schemas, CreativeListResponse, "CreativeListResponse");
    export_type!(
        schemas,
        CreativeAssetImportRequest,
        "CreativeAssetImportRequest"
    );
    export_type!(schemas, CreativeAsset, "CreativeAsset");
    export_type!(schemas, CreativeAssetData, "CreativeAssetData");
    export_type!(
        schemas,
        CreativePromoteMediaRequest,
        "CreativePromoteMediaRequest"
    );
    export_type!(schemas, CreativeProposalRequest, "CreativeProposalRequest");
    export_type!(schemas, CreativeProposal, "CreativeProposal");
    export_type!(
        schemas,
        CreativeProposalDecision,
        "CreativeProposalDecision"
    );
    export_type!(
        schemas,
        CreativeProposalListResponse,
        "CreativeProposalListResponse"
    );
    export_type!(schemas, CreativeDeleteRequest, "CreativeDeleteRequest");
    export_type!(schemas, CreativeDeleteResponse, "CreativeDeleteResponse");
    export_type!(schemas, CreativeDocumentRef, "CreativeDocumentRef");
    export_type!(schemas, CreativeContextRequest, "CreativeContextRequest");
    export_type!(
        schemas,
        CreativeVisualContextRequest,
        "CreativeVisualContextRequest"
    );
    export_type!(
        schemas,
        CreativeSelectionContext,
        "CreativeSelectionContext"
    );

    export_type!(
        schemas,
        ReviewProviderAuthRequest,
        "ReviewProviderAuthRequest"
    );
    export_type!(
        schemas,
        ReviewProviderAuthResponse,
        "ReviewProviderAuthResponse"
    );
    export_type!(schemas, ReviewProviderQuery, "ReviewProviderQuery");
    export_type!(schemas, ReviewProviderResponse, "ReviewProviderResponse");
    export_type!(schemas, ChatGptAccountProfile, "ChatGptAccountProfile");
    export_type!(
        schemas,
        ChatGptOAuthStatusResponse,
        "ChatGptOAuthStatusResponse"
    );
    export_type!(
        schemas,
        BeginChatGptOAuthRequest,
        "BeginChatGptOAuthRequest"
    );
    export_type!(
        schemas,
        BeginChatGptOAuthResponse,
        "BeginChatGptOAuthResponse"
    );
    export_type!(
        schemas,
        CompleteChatGptOAuthRequest,
        "CompleteChatGptOAuthRequest"
    );
    export_type!(
        schemas,
        CompleteChatGptOAuthResponse,
        "CompleteChatGptOAuthResponse"
    );
    export_type!(
        schemas,
        SelectChatGptAccountRequest,
        "SelectChatGptAccountRequest"
    );
    export_type!(
        schemas,
        DisconnectChatGptOAuthResponse,
        "DisconnectChatGptOAuthResponse"
    );
    export_type!(
        schemas,
        ChatGptModelListResponse,
        "ChatGptModelListResponse"
    );
    export_type!(
        schemas,
        medousa_types::coordination::CodingRuntimePreferences,
        "CodingRuntimePreferences"
    );

    export_type!(
        schemas,
        medousa_types::work_participant::WorkParticipantQuery,
        "WorkParticipantQuery"
    );
    export_type!(
        schemas,
        medousa_types::work_participant::WorkParticipantMutation,
        "WorkParticipantMutation"
    );
    export_type!(
        schemas,
        medousa_types::work_participant::WorkParticipantResponse,
        "WorkParticipantResponse"
    );

    export_type!(
        schemas,
        medousa_types::work_handoff::PeerHandoffIntent,
        "PeerHandoffIntent"
    );
    export_type!(
        schemas,
        medousa_types::work_handoff::PeerHandoffReviewInput,
        "PeerHandoffReviewInput"
    );
    export_type!(
        schemas,
        medousa_types::work_handoff::PeerHandoffView,
        "PeerHandoffView"
    );

    // Health & jobs
    export_type!(schemas, DaemonRuntimeDescriptor, "DaemonRuntimeDescriptor");
    export_type!(schemas, HealthResponse, "HealthResponse");
    export_type!(schemas, ApiErrorEnvelope, "ApiErrorEnvelope");
    export_type!(schemas, EnqueueAskRequest, "EnqueueAskRequest");
    export_type!(schemas, EnqueueReportRequest, "EnqueueReportRequest");
    export_type!(schemas, EnqueuePromptRequest, "EnqueuePromptRequest");
    export_type!(schemas, EnqueueResponse, "EnqueueResponse");
    export_type!(schemas, JobResultResponse, "JobResultResponse");
    export_type!(schemas, JobReportResponse, "JobReportResponse");
    export_type!(
        schemas,
        AskJobCompleteActionsRequest,
        "AskJobCompleteActionsRequest"
    );
    export_type!(
        schemas,
        AskJobCompleteActionsResponse,
        "AskJobCompleteActionsResponse"
    );
    export_type!(schemas, ArchiveAskJobRequest, "ArchiveAskJobRequest");
    export_type!(schemas, ArchiveAskJobResponse, "ArchiveAskJobResponse");

    // Provider-hosted agent conversations
    export_type!(schemas, ExternalProvider, "ExternalProvider");
    export_type!(schemas, ExternalAgentScope, "ExternalAgentScope");
    export_type!(
        schemas,
        ExternalAgentAccessStatus,
        "ExternalAgentAccessStatus"
    );
    export_type!(
        schemas,
        CreateExternalAgentTokenRequest,
        "CreateExternalAgentTokenRequest"
    );
    export_type!(
        schemas,
        CreateExternalAgentTokenResponse,
        "CreateExternalAgentTokenResponse"
    );

    export_type!(schemas, ExternalEventKind, "ExternalEventKind");
    export_type!(
        schemas,
        ExternalConversationEvent,
        "ExternalConversationEvent"
    );
    export_type!(
        schemas,
        ExternalConversationView,
        "ExternalConversationView"
    );
    export_type!(
        schemas,
        CreateExternalConversationRequest,
        "CreateExternalConversationRequest"
    );
    export_type!(
        schemas,
        CreateExternalConversationResponse,
        "CreateExternalConversationResponse"
    );
    export_type!(
        schemas,
        ExternalConversationListResponse,
        "ExternalConversationListResponse"
    );
    export_type!(
        schemas,
        ExternalConversationSendRequest,
        "ExternalConversationSendRequest"
    );
    export_type!(
        schemas,
        ExternalProviderEventRequest,
        "ExternalProviderEventRequest"
    );
    export_type!(
        schemas,
        ExternalWhatsAppInboundRequest,
        "ExternalWhatsAppInboundRequest"
    );
    export_type!(
        schemas,
        ExternalSlackInboundRequest,
        "ExternalSlackInboundRequest"
    );
    export_type!(
        schemas,
        ExternalInboundClaimResponse,
        "ExternalInboundClaimResponse"
    );
    export_type!(
        schemas,
        ExternalMuseDiscoveryStatus,
        "ExternalMuseDiscoveryStatus"
    );
    export_type!(
        schemas,
        ExternalWhatsAppPairingUpdateRequest,
        "ExternalWhatsAppPairingUpdateRequest"
    );
    export_type!(
        schemas,
        ExternalWhatsAppPairingStatus,
        "ExternalWhatsAppPairingStatus"
    );
    export_type!(
        schemas,
        RotateExternalCallbackResponse,
        "RotateExternalCallbackResponse"
    );
    export_type!(
        schemas,
        DeleteExternalConversationResponse,
        "DeleteExternalConversationResponse"
    );

    // Sessions
    export_type!(
        schemas,
        medousa_types::coordination::PeerProposalInboxResponse,
        "PeerProposalInboxResponse"
    );
    export_type!(
        schemas,
        medousa_types::coordination::PeerProposalActionRequest,
        "PeerProposalActionRequest"
    );
    export_type!(
        schemas,
        medousa_types::coordination::PeerProposalActionResponse,
        "PeerProposalActionResponse"
    );
    export_type!(schemas, AuthorityId, "AuthorityId");
    export_type!(schemas, CreateSessionRequest, "CreateSessionRequest");
    export_type!(schemas, CreateSessionResponse, "CreateSessionResponse");
    export_type!(schemas, TranscriptEntryId, "TranscriptEntryId");
    export_type!(schemas, ContextManifestId, "ContextManifestId");
    export_type!(schemas, DerivationId, "DerivationId");
    export_type!(schemas, ExecutionId, "ExecutionId");
    export_type!(schemas, SessionRef, "SessionRef");
    export_type!(schemas, TranscriptEntryRef, "TranscriptEntryRef");
    export_type!(schemas, TranscriptEntry, "TranscriptEntry");
    export_type!(schemas, ExecutionRef, "ExecutionRef");
    export_type!(
        schemas,
        ConversationRangeSelection,
        "ConversationRangeSelection"
    );
    export_type!(
        schemas,
        ResolvedConversationRange,
        "ResolvedConversationRange"
    );
    export_type!(schemas, ContextManifest, "ContextManifest");
    export_type!(schemas, SessionDerivation, "SessionDerivation");
    export_type!(schemas, DeriveSessionTarget, "DeriveSessionTarget");
    export_type!(schemas, DeriveSessionRequest, "DeriveSessionRequest");
    export_type!(schemas, DeriveSessionResponse, "DeriveSessionResponse");
    export_type!(schemas, PromptStashId, "PromptStashId");
    export_type!(schemas, PromptStashDraft, "PromptStashDraft");
    export_type!(schemas, PromptStash, "PromptStash");
    export_type!(
        schemas,
        CreatePromptStashRequest,
        "CreatePromptStashRequest"
    );
    export_type!(schemas, PromptStashListResponse, "PromptStashListResponse");
    export_type!(
        schemas,
        DeletePromptStashResponse,
        "DeletePromptStashResponse"
    );
    export_type!(
        schemas,
        SessionHistoryListResponse,
        "SessionHistoryListResponse"
    );
    export_type!(schemas, SessionHistoryRequest, "SessionHistoryRequest");
    export_type!(schemas, SessionHistoryResponse, "SessionHistoryResponse");
    export_type!(
        schemas,
        SessionTranscriptSearchResponse,
        "SessionTranscriptSearchResponse"
    );
    export_type!(
        schemas,
        SessionAppendTurnRequest,
        "SessionAppendTurnRequest"
    );
    export_type!(
        schemas,
        SessionAppendTurnResponse,
        "SessionAppendTurnResponse"
    );
    export_type!(
        schemas,
        SessionSetDisplayNameRequest,
        "SessionSetDisplayNameRequest"
    );
    export_type!(
        schemas,
        SessionSetDisplayNameResponse,
        "SessionSetDisplayNameResponse"
    );
    export_type!(schemas, AgentModeId, "AgentModeId");
    export_type!(schemas, AgentModeScope, "AgentModeScope");
    export_type!(schemas, AgentModeSource, "AgentModeSource");
    export_type!(schemas, AgentModeAutoAccept, "AgentModeAutoAccept");
    export_type!(
        schemas,
        AgentModeTransitionPolicy,
        "AgentModeTransitionPolicy"
    );
    export_type!(schemas, AgentModeProposalStatus, "AgentModeProposalStatus");
    export_type!(
        schemas,
        AgentModeProposalResolution,
        "AgentModeProposalResolution"
    );
    export_type!(
        schemas,
        AgentModeProposalResponse,
        "AgentModeProposalResponse"
    );
    export_type!(
        schemas,
        AgentModeProposalListResponse,
        "AgentModeProposalListResponse"
    );
    export_type!(
        schemas,
        DecideAgentModeProposalRequest,
        "DecideAgentModeProposalRequest"
    );
    export_type!(
        schemas,
        SessionCodeBindingResponse,
        "SessionCodeBindingResponse"
    );
    export_type!(
        schemas,
        SetSessionCodeBindingRequest,
        "SetSessionCodeBindingRequest"
    );
    export_type!(schemas, CodeProjectSource, "CodeProjectSource");
    export_type!(
        schemas,
        StartSessionCodeProjectRequest,
        "StartSessionCodeProjectRequest"
    );
    export_type!(
        schemas,
        SessionCodeProjectResponse,
        "SessionCodeProjectResponse"
    );
    export_type!(
        schemas,
        SetSessionAgentModeRequest,
        "SetSessionAgentModeRequest"
    );
    export_type!(
        schemas,
        SessionAgentModeResponse,
        "SessionAgentModeResponse"
    );
    export_type!(schemas, AgentModeListResponse, "AgentModeListResponse");
    export_type!(schemas, SessionDeleteResponse, "SessionDeleteResponse");

    // Bots
    export_type!(schemas, BotId, "BotId");
    export_type!(schemas, BotSessionKind, "BotSessionKind");
    export_type!(schemas, BotWorldBindingKind, "BotWorldBindingKind");
    export_type!(schemas, BotWorldBinding, "BotWorldBinding");

    // Governed browser presentation
    export_type!(
        schemas,
        BrowserPresentationViewport,
        "BrowserPresentationViewport"
    );
    export_type!(
        schemas,
        BrowserPresentationObservation,
        "BrowserPresentationObservation"
    );
    export_type!(
        schemas,
        BrowserPresentationScreenshot,
        "BrowserPresentationScreenshot"
    );
    export_type!(
        schemas,
        BrowserPresentationFrame,
        "BrowserPresentationFrame"
    );
    export_type!(schemas, BotProfile, "BotProfile");
    export_type!(schemas, BotSessionBinding, "BotSessionBinding");
    export_type!(schemas, CreateBotRequest, "CreateBotRequest");
    export_type!(schemas, UpdateBotRequest, "UpdateBotRequest");
    export_type!(schemas, DuplicateBotRequest, "DuplicateBotRequest");
    export_type!(schemas, SetBotArchivedRequest, "SetBotArchivedRequest");
    export_type!(schemas, SetSessionBotRequest, "SetSessionBotRequest");
    export_type!(schemas, BotListResponse, "BotListResponse");
    export_type!(schemas, BotOpenResponse, "BotOpenResponse");
    export_type!(schemas, SessionBotResponse, "SessionBotResponse");

    // Ingest & interactive
    export_type!(schemas, IngestRequest, "IngestRequest");
    export_type!(schemas, IngestResponse, "IngestResponse");
    export_type!(schemas, InteractiveTurnRequest, "InteractiveTurnRequest");
    export_type!(schemas, CreateTurnTicketRequest, "CreateTurnTicketRequest");
    export_type!(schemas, TurnTicketResponse, "TurnTicketResponse");
    export_type!(schemas, LiquidEventDisposition, "LiquidEventDisposition");
    export_type!(
        schemas,
        LiquidInteractionEnvelope,
        "LiquidInteractionEnvelope"
    );
    export_type!(
        schemas,
        LiquidComponentStateRecord,
        "LiquidComponentStateRecord"
    );
    export_type!(
        schemas,
        LiquidComponentStateResponse,
        "LiquidComponentStateResponse"
    );
    export_type!(
        schemas,
        PutLiquidComponentStateRequest,
        "PutLiquidComponentStateRequest"
    );
    export_type!(schemas, TurnTicketRecord, "TurnTicketRecord");
    export_type!(schemas, InteractiveTurnResponse, "InteractiveTurnResponse");
    export_type!(
        schemas,
        InteractiveTurnStreamEvent,
        "InteractiveTurnStreamEvent"
    );
    export_type!(schemas, TurnStreamEnvelopeV2, "TurnStreamEnvelopeV2");
    export_type!(schemas, TurnStreamEventV2, "TurnStreamEventV2");
    export_type!(schemas, TurnStreamEnvelopeV3, "TurnStreamEnvelopeV3");
    export_type!(schemas, TurnStreamEventV3, "TurnStreamEventV3");
    export_type!(schemas, TurnCompletionOutcomeV3, "TurnCompletionOutcomeV3");

    // Recurring
    export_type!(
        schemas,
        RegisterRecurringPromptRequest,
        "RegisterRecurringPromptRequest"
    );
    export_type!(
        schemas,
        RegisterRecurringResponse,
        "RegisterRecurringResponse"
    );
    export_type!(schemas, RecurringListResponse, "RecurringListResponse");
    export_type!(schemas, UpdateRecurringRequest, "UpdateRecurringRequest");
    export_type!(schemas, UpdateRecurringResponse, "UpdateRecurringResponse");
    export_type!(schemas, DeleteRecurringResponse, "DeleteRecurringResponse");
    export_type!(schemas, RecurringRunsResponse, "RecurringRunsResponse");
    export_type!(
        schemas,
        RecurringDeliveryResponse,
        "RecurringDeliveryResponse"
    );

    // Runtime artifacts
    export_type!(schemas, ArtifactCommandRequest, "ArtifactCommandRequest");
    export_type!(schemas, ArtifactCommandResponse, "ArtifactCommandResponse");
    export_type!(schemas, ArtifactFetchRequest, "ArtifactFetchRequest");
    export_type!(schemas, ArtifactFetchResponse, "ArtifactFetchResponse");
    export_type!(schemas, ArtifactWriteRequest, "ArtifactWriteRequest");
    export_type!(schemas, ArtifactWriteResponse, "ArtifactWriteResponse");
    export_type!(schemas, ArtifactDeleteRequest, "ArtifactDeleteRequest");
    export_type!(schemas, ArtifactDeleteResponse, "ArtifactDeleteResponse");
    export_type!(schemas, ArtifactListUiRequest, "ArtifactListUiRequest");
    export_type!(schemas, ArtifactListUiResponse, "ArtifactListUiResponse");
    export_type!(
        schemas,
        RuntimeConfigCommandRequest,
        "RuntimeConfigCommandRequest"
    );
    export_type!(
        schemas,
        RuntimeConfigCommandResponse,
        "RuntimeConfigCommandResponse"
    );
    export_type!(
        schemas,
        StageRouteCommandRequest,
        "StageRouteCommandRequest"
    );
    export_type!(
        schemas,
        StageRouteCommandResponse,
        "StageRouteCommandResponse"
    );

    // Budget
    export_type!(
        schemas,
        TurnBudgetApproveRequest,
        "TurnBudgetApproveRequest"
    );
    export_type!(schemas, TurnBudgetDenyRequest, "TurnBudgetDenyRequest");
    export_type!(
        schemas,
        TurnBudgetRequestListResponse,
        "TurnBudgetRequestListResponse"
    );
    export_type!(
        schemas,
        TurnBudgetRequestResponse,
        "TurnBudgetRequestResponse"
    );

    // Local
    export_type!(schemas, LocalHardwareResponse, "LocalHardwareResponse");
    export_type!(schemas, LocalCatalogResponse, "LocalCatalogResponse");
    export_type!(schemas, LocalModelsResponse, "LocalModelsResponse");
    export_type!(schemas, LocalRuntimePhase, "LocalRuntimePhase");
    export_type!(schemas, LocalEngineStatus, "LocalEngineStatus");
    export_type!(schemas, LocalResourceAdmission, "LocalResourceAdmission");
    export_type!(schemas, LocalBenchmarkManifest, "LocalBenchmarkManifest");
    export_type!(
        schemas,
        LocalDeviceTelemetrySnapshot,
        "LocalDeviceTelemetrySnapshot"
    );
    export_type!(
        schemas,
        LocalModelDownloadRequest,
        "LocalModelDownloadRequest"
    );
    export_type!(
        schemas,
        LocalModelDownloadResponse,
        "LocalModelDownloadResponse"
    );
    export_type!(schemas, ModelDownloadProgress, "ModelDownloadProgress");

    // Capabilities & MCP
    export_type!(schemas, CapabilityListResponse, "CapabilityListResponse");
    export_type!(
        schemas,
        CapabilityResolveResponse,
        "CapabilityResolveResponse"
    );
    export_type!(
        schemas,
        McpGatewayStatusResponse,
        "McpGatewayStatusResponse"
    );
    export_type!(schemas, McpOAuthStatusResponse, "McpOAuthStatusResponse");
    export_type!(schemas, BeginMcpOAuthRequest, "BeginMcpOAuthRequest");
    export_type!(schemas, BeginMcpOAuthResponse, "BeginMcpOAuthResponse");
    export_type!(schemas, CompleteMcpOAuthRequest, "CompleteMcpOAuthRequest");
    export_type!(
        schemas,
        CompleteMcpOAuthResponse,
        "CompleteMcpOAuthResponse"
    );
    export_type!(schemas, RefreshMcpOAuthRequest, "RefreshMcpOAuthRequest");
    export_type!(
        schemas,
        DisconnectMcpOAuthResponse,
        "DisconnectMcpOAuthResponse"
    );

    // Plain folders
    export_type!(schemas, FolderRoot, "FolderRoot");
    export_type!(schemas, FolderRootsResponse, "FolderRootsResponse");
    export_type!(schemas, FolderRegisterRequest, "FolderRegisterRequest");
    export_type!(schemas, DataConnection, "DataConnection");
    export_type!(schemas, DataConnections, "DataConnections");
    export_type!(schemas, DataRegisterRequest, "DataRegisterRequest");
    export_type!(schemas, DataAgentGrant, "DataAgentGrant");
    export_type!(schemas, DataConnectionRequest, "DataConnectionRequest");
    export_type!(schemas, DataSavedQuery, "DataSavedQuery");
    export_type!(schemas, DataSavedQueries, "DataSavedQueries");
    export_type!(schemas, DataChartRefresh, "DataChartRefresh");
    export_type!(schemas, DataChartCheck, "DataChartCheck");
    export_type!(schemas, DataChart, "DataChart");
    export_type!(schemas, DataChartPoint, "DataChartPoint");
    export_type!(schemas, DataRunRequest, "DataRunRequest");
    export_type!(schemas, DataCancelRequest, "DataCancelRequest");
    export_type!(schemas, DataResult, "DataResult");
    export_type!(schemas, DataChanged, "DataChanged");
    export_type!(schemas, FolderBrowseResponse, "FolderBrowseResponse");
    export_type!(schemas, FolderIndexResponse, "FolderIndexResponse");
    export_type!(schemas, FolderSearchResponse, "FolderSearchResponse");
    export_type!(schemas, FolderChangeBatch, "FolderChangeBatch");
    export_type!(schemas, FolderTreeResponse, "FolderTreeResponse");
    export_type!(schemas, FolderFileResponse, "FolderFileResponse");
    export_type!(schemas, FolderWriteRequest, "FolderWriteRequest");
    export_type!(schemas, FolderWriteResponse, "FolderWriteResponse");
    export_type!(schemas, FolderCreateRequest, "FolderCreateRequest");
    export_type!(schemas, FolderMoveRequest, "FolderMoveRequest");
    export_type!(schemas, FolderPathResponse, "FolderPathResponse");

    // Vault
    export_type!(schemas, VaultRootsResponse, "VaultRootsResponse");
    export_type!(schemas, VaultAddRootRequest, "VaultAddRootRequest");
    export_type!(
        schemas,
        VaultSetActiveRootRequest,
        "VaultSetActiveRootRequest"
    );
    export_type!(schemas, VaultNotesListResponse, "VaultNotesListResponse");
    export_type!(schemas, VaultWriteRequest, "VaultWriteRequest");
    export_type!(schemas, VaultMoveRequest, "VaultMoveRequest");
    export_type!(schemas, VaultWriteResponse, "VaultWriteResponse");
    export_type!(
        schemas,
        VaultNoteContentResponse,
        "VaultNoteContentResponse"
    );
    export_type!(schemas, VaultDeleteResponse, "VaultDeleteResponse");
    export_type!(schemas, VaultTagsListResponse, "VaultTagsListResponse");
    export_type!(schemas, VaultSearchResponse, "VaultSearchResponse");
    export_type!(schemas, VaultBacklinksResponse, "VaultBacklinksResponse");

    // Calendar
    export_type!(schemas, CalendarEvent, "CalendarEvent");
    export_type!(schemas, CalendarListResponse, "CalendarListResponse");
    export_type!(schemas, CalendarWriteRequest, "CalendarWriteRequest");
    export_type!(schemas, CalendarWriteResponse, "CalendarWriteResponse");
    export_type!(schemas, CalendarDeleteResponse, "CalendarDeleteResponse");
    export_type!(schemas, CalendarImportRequest, "CalendarImportRequest");
    export_type!(schemas, CalendarImportResponse, "CalendarImportResponse");
    export_type!(schemas, CalendarExportResponse, "CalendarExportResponse");

    // Integrations / secrets (status + metadata only — never secret values)
    export_type!(schemas, InstallationId, "InstallationId");
    export_type!(schemas, ConnectionId, "ConnectionId");
    export_type!(schemas, LocalClientKind, "LocalClientKind");
    export_type!(schemas, IntegrationSecretSlot, "IntegrationSecretSlot");
    export_type!(schemas, IntegrationSecretStatus, "IntegrationSecretStatus");
    export_type!(schemas, IntegrationConnection, "IntegrationConnection");
    export_type!(
        schemas,
        IntegrationConnectionListResponse,
        "IntegrationConnectionListResponse"
    );
    export_type!(
        schemas,
        CreateIntegrationConnectionRequest,
        "CreateIntegrationConnectionRequest"
    );
    export_type!(
        schemas,
        PatchIntegrationConnectionRequest,
        "PatchIntegrationConnectionRequest"
    );
    export_type!(
        schemas,
        UpsertIntegrationSecretRequest,
        "UpsertIntegrationSecretRequest"
    );
    export_type!(
        schemas,
        DeleteIntegrationConnectionResponse,
        "DeleteIntegrationConnectionResponse"
    );
    export_type!(
        schemas,
        IntegrationSecretWriteResponse,
        "IntegrationSecretWriteResponse"
    );

    // Agents (hot-swappable runtimes)
    export_type!(schemas, AgentRuntimeInfo, "AgentRuntimeInfo");
    export_type!(
        schemas,
        AgentRuntimeListResponse,
        "AgentRuntimeListResponse"
    );
    export_type!(
        schemas,
        CreateAgentSessionRequest,
        "CreateAgentSessionRequest"
    );
    export_type!(
        schemas,
        CreateAgentSessionResponse,
        "CreateAgentSessionResponse"
    );
    export_type!(
        schemas,
        AgentSessionConfigChoice,
        "AgentSessionConfigChoice"
    );
    export_type!(
        schemas,
        AgentSessionConfigOption,
        "AgentSessionConfigOption"
    );
    export_type!(
        schemas,
        SetAgentSessionConfigOptionRequest,
        "SetAgentSessionConfigOptionRequest"
    );
    export_type!(
        schemas,
        SetAgentSessionConfigOptionResponse,
        "SetAgentSessionConfigOptionResponse"
    );
    export_type!(
        schemas,
        AgentSessionPromptRequest,
        "AgentSessionPromptRequest"
    );
    export_type!(
        schemas,
        AgentSessionPromptResponse,
        "AgentSessionPromptResponse"
    );
    export_type!(
        schemas,
        CancelAgentSessionResponse,
        "CancelAgentSessionResponse"
    );
    export_type!(
        schemas,
        AgentPermissionRequestRecord,
        "AgentPermissionRequestRecord"
    );
    export_type!(
        schemas,
        AgentPermissionRequestListResponse,
        "AgentPermissionRequestListResponse"
    );
    export_type!(
        schemas,
        AgentPermissionResolveRequest,
        "AgentPermissionResolveRequest"
    );
    export_type!(
        schemas,
        AgentPermissionResolveResponse,
        "AgentPermissionResolveResponse"
    );
    export_type!(
        schemas,
        AgentSecretRequestRecord,
        "AgentSecretRequestRecord"
    );
    export_type!(
        schemas,
        AgentSecretRequestListResponse,
        "AgentSecretRequestListResponse"
    );
    export_type!(
        schemas,
        AgentSecretFulfillRequest,
        "AgentSecretFulfillRequest"
    );
    export_type!(schemas, AgentSecretDenyRequest, "AgentSecretDenyRequest");
    export_type!(
        schemas,
        AgentSecretResolveResponse,
        "AgentSecretResolveResponse"
    );

    // Workspace
    export_type!(
        schemas,
        WorkspaceCardActionResponse,
        "WorkspaceCardActionResponse"
    );
    export_type!(schemas, WorkspaceCardsResponse, "WorkspaceCardsResponse");
    export_type!(
        schemas,
        WorkspaceLinkVaultRequest,
        "WorkspaceLinkVaultRequest"
    );
    export_type!(schemas, WorkspaceStreamEvent, "WorkspaceStreamEvent");

    // Environment (canvas)
    export_type!(schemas, EnvironmentSpec, "EnvironmentSpec");
    export_type!(schemas, EnvironmentSpecResponse, "EnvironmentSpecResponse");
    export_type!(
        schemas,
        EnvironmentSpecPutRequest,
        "EnvironmentSpecPutRequest"
    );
    export_type!(
        schemas,
        EnvironmentStatusResponse,
        "EnvironmentStatusResponse"
    );
    export_type!(
        schemas,
        EnvironmentValidateRequest,
        "EnvironmentValidateRequest"
    );
    export_type!(
        schemas,
        EnvironmentValidateResponse,
        "EnvironmentValidateResponse"
    );
    export_type!(
        schemas,
        EnvironmentProposeResponse,
        "EnvironmentProposeResponse"
    );
    export_type!(
        schemas,
        EnvironmentPendingResponse,
        "EnvironmentPendingResponse"
    );
    export_type!(schemas, EnvironmentStreamEvent, "EnvironmentStreamEvent");
    export_type!(schemas, EnvironmentStreamQuery, "EnvironmentStreamQuery");

    // Component store & runtime
    export_type!(schemas, ComponentStoreQuery, "ComponentStoreQuery");
    export_type!(
        schemas,
        ComponentStoreGetResponse,
        "ComponentStoreGetResponse"
    );
    export_type!(
        schemas,
        ComponentStoreSetRequest,
        "ComponentStoreSetRequest"
    );
    export_type!(
        schemas,
        ComponentStoreSetResponse,
        "ComponentStoreSetResponse"
    );
    export_type!(
        schemas,
        ComponentStoreListResponse,
        "ComponentStoreListResponse"
    );
    export_type!(
        schemas,
        ComponentStoreDeleteResponse,
        "ComponentStoreDeleteResponse"
    );
    export_type!(
        schemas,
        ComponentRuntimeEventsRequest,
        "ComponentRuntimeEventsRequest"
    );
    export_type!(
        schemas,
        ComponentRuntimeEventsResponse,
        "ComponentRuntimeEventsResponse"
    );
    export_type!(
        schemas,
        ComponentRuntimeEventsQuery,
        "ComponentRuntimeEventsQuery"
    );
    export_type!(
        schemas,
        ComponentRuntimeEventsTailResponse,
        "ComponentRuntimeEventsTailResponse"
    );
    export_type!(
        schemas,
        ComponentRuntimeProbeResult,
        "ComponentRuntimeProbeResult"
    );

    // Feeds
    export_type!(schemas, FeedListResponse, "FeedListResponse");
    export_type!(schemas, FeedTailQuery, "FeedTailQuery");
    export_type!(schemas, FeedTailResponse, "FeedTailResponse");
    export_type!(schemas, FeedReadRequest, "FeedReadRequest");
    export_type!(schemas, FeedStreamQuery, "FeedStreamQuery");
    export_type!(schemas, FeedStreamEvent, "FeedStreamEvent");

    // Governed world causal timeline
    export_type!(schemas, WorldTimelineCheckpoint, "WorldTimelineCheckpoint");
    export_type!(
        schemas,
        WorldTimelineCompensation,
        "WorldTimelineCompensation"
    );
    export_type!(schemas, WorldTimelineRecovery, "WorldTimelineRecovery");
    export_type!(schemas, WorldTimelineEvent, "WorldTimelineEvent");
    export_type!(schemas, WorldTimelineResponse, "WorldTimelineResponse");
    export_type!(schemas, WorldEvidenceRecord, "WorldEvidenceRecord");
    export_type!(schemas, WorldEvidenceResponse, "WorldEvidenceResponse");
    export_type!(schemas, WorldRecipeInputKind, "WorldRecipeInputKind");
    export_type!(schemas, WorldRecipeOperation, "WorldRecipeOperation");
    export_type!(schemas, WorldRecipeStep, "WorldRecipeStep");
    export_type!(schemas, WorldRecipe, "WorldRecipe");
    export_type!(
        schemas,
        WorldRecipeDeriveResponse,
        "WorldRecipeDeriveResponse"
    );
    export_type!(schemas, WorldRecipeRunTarget, "WorldRecipeRunTarget");
    export_type!(
        schemas,
        WorldRecipeRunInputValue,
        "WorldRecipeRunInputValue"
    );
    export_type!(schemas, WorldRecipeRunInput, "WorldRecipeRunInput");
    export_type!(
        schemas,
        WorldRecipeRunConfirmation,
        "WorldRecipeRunConfirmation"
    );
    export_type!(schemas, WorldRecipeRunRequest, "WorldRecipeRunRequest");
    export_type!(schemas, WorldRecipeRunStatus, "WorldRecipeRunStatus");
    export_type!(
        schemas,
        WorldRecipeRunStepResult,
        "WorldRecipeRunStepResult"
    );
    export_type!(schemas, WorldRecipeRunStop, "WorldRecipeRunStop");
    export_type!(schemas, WorldRecipeRunResponse, "WorldRecipeRunResponse");

    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../sdk-contract");
    fs::create_dir_all(&out_dir).expect("create sdk-contract dir");
    let path = out_dir.join("medousa-types.schema.json");
    let json = serde_json::to_string_pretty(&schemas).expect("serialize schemas");
    fs::write(&path, json).expect("write schema file");
    eprintln!("Wrote {} ({} types)", path.display(), schemas.len());
}
