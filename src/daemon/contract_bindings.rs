//! Wire DTO and stream-transport bindings for declared operations.
//!
//! Names match `medousa-types` / types-schema titles. Unlisted operations
//! stay deferred until a DTO exists.

use medousa_api_contract::{RequestBodySpec, SchemaRef, StreamSpec, StreamTransport};

#[derive(Clone, Copy)]
pub(crate) struct WireBinding {
    pub request: Option<&'static str>,
    pub response: &'static str,
}

pub(crate) fn stream_binding(operation_id: &str) -> Option<(StreamTransport, &'static str)> {
    match operation_id {
        "code.lsp.get" | "grapheme.lsp.get" | "sessions.shell.by_id.get" => {
            Some((StreamTransport::WebSocket, "JsonRpcMessage"))
        }
        "interactive.turn.by_turn_id.stream.get"
        | "agents.sessions.by_agent_session_id.stream.get"
        | "ingest.by_stream_id.stream.get" => Some((StreamTransport::Sse, "TurnStreamEnvelopeV2")),
        "folders.by_id.stream.get" => Some((StreamTransport::Sse, "FolderChangeBatch")),
        "feeds.stream.get" => Some((StreamTransport::Sse, "FeedStreamEvent")),
        "browser.worlds.isolated.by_world_id.presentation.get" => {
            Some((StreamTransport::Sse, "BrowserPresentationFrame"))
        }
        "environment.spec.stream.get" => Some((StreamTransport::Sse, "EnvironmentStreamEvent")),
        "workspace.stream.get" => Some((StreamTransport::Sse, "WorkspaceStreamEvent")),
        "local.models.download.by_job_id.events.get" => {
            Some((StreamTransport::Sse, "ModelDownloadProgress"))
        }
        "forge.stream.get" => Some((StreamTransport::Sse, "ForgeStreamEvent")),
        "forge.items.by_work_id.project_events.get"
        | "forge.items.by_work_id.task_runs.by_run_id.events.get" => {
            Some((StreamTransport::Sse, "ForgeProjectEvent"))
        }
        _ => None,
    }
}

pub(crate) fn stream_spec(transport: StreamTransport, item_name: &str) -> StreamSpec {
    let item = SchemaRef::named(item_name);
    match transport {
        StreamTransport::Sse => StreamSpec::json_events(item),
        StreamTransport::WebSocket => StreamSpec::websocket(item),
    }
}

pub(crate) fn wire_binding(operation_id: &str) -> Option<WireBinding> {
    Some(match operation_id {
        "browser.worlds.isolated.by_world_id.design_capture.page.post" => WireBinding {
            request: None,
            response: "BrowserDesignPageCapture",
        },
        "browser.worlds.isolated.by_world_id.design_capture.post" => WireBinding {
            request: None,
            response: "BrowserDesignCapture",
        },
        "create.projects.by_id.code_context.post" => WireBinding {
            request: Some("CreativeCodeContextRequest"),
            response: "CreativeCodeContext",
        },
        "create.projects.by_id.jobs.get" => WireBinding {
            request: None,
            response: "CreativeJobListResponse",
        },
        "create.projects.by_id.jobs.post" => WireBinding {
            request: Some("CreativeJobRequest"),
            response: "CreativeJob",
        },
        "create.projects.by_id.jobs.by_job_id.get" => WireBinding {
            request: None,
            response: "CreativeJob",
        },
        "create.projects.by_id.jobs.by_job_id.decision.post" => WireBinding {
            request: Some("CreativeProposalDecision"),
            response: "CreativeJob",
        },
        "create.projects.by_id.context.post" => WireBinding {
            request: Some("CreativeContextRequest"),
            response: "CreativeSelectionContext",
        },
        "create.projects.get" => WireBinding {
            request: None,
            response: "CreativeListResponse",
        },
        "create.projects.post" => WireBinding {
            request: Some("CreativeCreateRequest"),
            response: "CreativeDocument",
        },
        "create.projects.by_id.get" => WireBinding {
            request: None,
            response: "CreativeMutationResponse",
        },
        "create.projects.by_id.transactions.post" => WireBinding {
            request: Some("CreativeTransaction"),
            response: "CreativeMutationResponse",
        },
        "create.projects.by_id.history.post" => WireBinding {
            request: Some("CreativeHistoryRequest"),
            response: "CreativeMutationResponse",
        },
        "create.projects.by_id.delete.post" => WireBinding {
            request: Some("CreativeDeleteRequest"),
            response: "CreativeDeleteResponse",
        },
        "create.projects.by_id.assets.post" => WireBinding {
            request: Some("CreativeAssetImportRequest"),
            response: "CreativeAsset",
        },
        "create.projects.by_id.assets.by_asset_id.get" => WireBinding {
            request: None,
            response: "CreativeAssetData",
        },
        "create.projects.by_id.promote_media.post" => WireBinding {
            request: Some("CreativePromoteMediaRequest"),
            response: "CreativeAsset",
        },
        "create.projects.by_id.proposals.get" => WireBinding {
            request: None,
            response: "CreativeProposalListResponse",
        },
        "create.projects.by_id.proposals.post" => WireBinding {
            request: Some("CreativeProposalRequest"),
            response: "CreativeProposal",
        },
        "create.projects.by_id.proposals.by_proposal_id.decision.post" => WireBinding {
            request: Some("CreativeProposalDecision"),
            response: "CreativeMutationResponse",
        },
        "reviews.providers.get" => WireBinding {
            request: None,
            response: "ReviewProviderListResponse",
        },
        "reviews.auth.post" => WireBinding {
            request: Some("ReviewProviderAuthRequest"),
            response: "ReviewProviderAuthResponse",
        },
        "reviews.mutate.post" => WireBinding {
            request: Some("ReviewProviderMutation"),
            response: "ReviewProviderResponse",
        },
        "reviews.query.post" => WireBinding {
            request: Some("ReviewProviderQuery"),
            response: "ReviewProviderResponse",
        },
        "auth.chatgpt.get" => WireBinding {
            request: None,
            response: "ChatGptOAuthStatusResponse",
        },
        "auth.chatgpt.delete" => WireBinding {
            request: None,
            response: "DisconnectChatGptOAuthResponse",
        },
        "auth.chatgpt.begin.post" => WireBinding {
            request: Some("BeginChatGptOAuthRequest"),
            response: "BeginChatGptOAuthResponse",
        },
        "auth.chatgpt.complete.post" => WireBinding {
            request: Some("CompleteChatGptOAuthRequest"),
            response: "CompleteChatGptOAuthResponse",
        },
        "auth.chatgpt.select.post" => WireBinding {
            request: Some("SelectChatGptAccountRequest"),
            response: "ChatGptOAuthStatusResponse",
        },
        "auth.chatgpt.refresh.post" => WireBinding {
            request: None,
            response: "ChatGptOAuthStatusResponse",
        },
        "auth.chatgpt.models.get" => WireBinding {
            request: None,
            response: "ChatGptModelListResponse",
        },

        "work.query.post" => WireBinding {
            request: Some("WorkParticipantQuery"),
            response: "WorkParticipantResponse",
        },
        "work.mutate.post" => WireBinding {
            request: Some("WorkParticipantMutation"),
            response: "WorkParticipantResponse",
        },
        "external_conversations.get" => WireBinding {
            request: None,
            response: "ExternalConversationListResponse",
        },
        "external_conversations.post" => WireBinding {
            request: Some("CreateExternalConversationRequest"),
            response: "CreateExternalConversationResponse",
        },
        "external_conversations.muse.discovery.get"
        | "external_conversations.muse.discovery.post" => WireBinding {
            request: None,
            response: "ExternalMuseDiscoveryStatus",
        },
        "external_conversations.whatsapp.pairing.get" => WireBinding {
            request: None,
            response: "ExternalWhatsAppPairingStatus",
        },
        "external_conversations.whatsapp.pairing.post" => WireBinding {
            request: Some("ExternalWhatsAppPairingUpdateRequest"),
            response: "ExternalWhatsAppPairingStatus",
        },
        "external_conversations.by_id.get" => WireBinding {
            request: None,
            response: "ExternalConversationView",
        },
        "external_conversations.by_id.delete" => WireBinding {
            request: None,
            response: "DeleteExternalConversationResponse",
        },
        "external_conversations.by_id.api_token.post" => WireBinding {
            request: Some("CreateExternalAgentTokenRequest"),
            response: "CreateExternalAgentTokenResponse",
        },
        "external_conversations.by_id.api_token.delete" => WireBinding {
            request: None,
            response: "ExternalConversationView",
        },
        "external_conversations.by_id.callback_key.rotate.post" => WireBinding {
            request: None,
            response: "RotateExternalCallbackResponse",
        },
        "external_conversations.by_id.messages.post" => WireBinding {
            request: Some("ExternalConversationSendRequest"),
            response: "ExternalConversationView",
        },
        "external_conversations.by_id.events.post"
        | "external_conversations.by_id.work_events.post" => WireBinding {
            request: Some("ExternalProviderEventRequest"),
            response: "ExternalConversationView",
        },
        "external_conversations.whatsapp.inbound.post" => WireBinding {
            request: Some("ExternalWhatsAppInboundRequest"),
            response: "ExternalInboundClaimResponse",
        },
        "external_conversations.slack.inbound.post" => WireBinding {
            request: Some("ExternalSlackInboundRequest"),
            response: "ExternalInboundClaimResponse",
        },
        "coordination.proposals.get" => WireBinding {
            request: None,
            response: "PeerProposalInboxResponse",
        },
        "coordination.channels.by_channel_id.proposals.by_proposal_id.approve.post"
        | "coordination.channels.by_channel_id.proposals.by_proposal_id.deny.post"
        | "coordination.channels.by_channel_id.proposals.by_proposal_id.dispatch.post" => {
            WireBinding {
                request: Some("PeerProposalActionRequest"),
                response: "PeerProposalActionResponse",
            }
        }
        "liveness.get" => WireBinding {
            request: None,
            response: "HealthLiveness",
        },
        "health.get" => WireBinding {
            request: None,
            response: "HealthResponse",
        },
        "worlds.timeline.get" => WireBinding {
            request: None,
            response: "WorldTimelineResponse",
        },
        "worlds.evidence.get" => WireBinding {
            request: None,
            response: "WorldEvidenceResponse",
        },
        "worlds.recipes.derive.get" => WireBinding {
            request: None,
            response: "WorldRecipeDeriveResponse",
        },
        "worlds.recipes.run.post" => WireBinding {
            request: Some("WorldRecipeRunRequest"),
            response: "WorldRecipeRunResponse",
        },
        "ingest.post" => WireBinding {
            request: Some("IngestRequest"),
            response: "IngestResponse",
        },
        "interactive.turn.post" => WireBinding {
            request: Some("InteractiveTurnRequest"),
            response: "InteractiveTurnResponse",
        },
        "turns.post" => WireBinding {
            request: Some("CreateTurnTicketRequest"),
            response: "TurnTicketResponse",
        },
        "data.connections.get" => WireBinding {
            request: None,
            response: "DataConnections",
        },
        "data.connections.post" => WireBinding {
            request: Some("DataRegisterRequest"),
            response: "DataConnection",
        },
        "data.connections.by_id.delete" => WireBinding {
            request: None,
            response: "DataChanged",
        },
        "data.run.post" => WireBinding {
            request: Some("DataRunRequest"),
            response: "DataResult",
        },
        "data.agent_grant.post" => WireBinding {
            request: Some("DataAgentGrant"),
            response: "DataChanged",
        },
        "data.saved_queries.post" => WireBinding {
            request: Some("DataConnectionRequest"),
            response: "DataSavedQueries",
        },
        "data.saved_queries.put" => WireBinding {
            request: Some("DataConnectionRequest"),
            response: "DataSavedQuery",
        },
        "data.reload_fixture.post" => WireBinding {
            request: Some("DataConnectionRequest"),
            response: "DataChanged",
        },
        "data.chart.refresh.post" => WireBinding {
            request: Some("DataChartRefresh"),
            response: "DataChart",
        },
        "data.chart.check.post" => WireBinding {
            request: Some("DataChartCheck"),
            response: "DataChanged",
        },
        "data.cancel.post" => WireBinding {
            request: Some("DataCancelRequest"),
            response: "DataChanged",
        },
        "folders.get" => WireBinding {
            request: None,
            response: "FolderRootsResponse",
        },
        "folders.post" => WireBinding {
            request: Some("FolderRegisterRequest"),
            response: "FolderRoot",
        },
        "folders.browse.get" => WireBinding {
            request: None,
            response: "FolderBrowseResponse",
        },
        "folders.by_id.index.get" => WireBinding {
            request: None,
            response: "FolderIndexResponse",
        },
        "folders.by_id.search.get" => WireBinding {
            request: None,
            response: "FolderSearchResponse",
        },
        "folders.by_id.tree.get" => WireBinding {
            request: None,
            response: "FolderTreeResponse",
        },
        "folders.by_id.file.get" => WireBinding {
            request: None,
            response: "FolderFileResponse",
        },
        "folders.by_id.file.put" => WireBinding {
            request: Some("FolderWriteRequest"),
            response: "FolderWriteResponse",
        },
        "folders.by_id.file.post" => WireBinding {
            request: Some("FolderCreateRequest"),
            response: "FolderPathResponse",
        },
        "folders.by_id.file.patch" => WireBinding {
            request: Some("FolderMoveRequest"),
            response: "FolderPathResponse",
        },
        "vault.roots.get" => WireBinding {
            request: None,
            response: "VaultRootsResponse",
        },
        "vault.roots.post" => WireBinding {
            request: Some("VaultAddRootRequest"),
            response: "VaultRootsResponse",
        },
        "vault.active.put" => WireBinding {
            request: Some("VaultSetActiveRootRequest"),
            response: "VaultRootsResponse",
        },
        "vault.notes.get" => WireBinding {
            request: None,
            response: "VaultNotesListResponse",
        },
        "vault.move.post" => WireBinding {
            request: Some("VaultMoveRequest"),
            response: "VaultWriteResponse",
        },
        "vault.notes.post" => WireBinding {
            request: Some("VaultWriteRequest"),
            response: "VaultWriteResponse",
        },
        "vault.notes.by_note_path.get" => WireBinding {
            request: None,
            response: "VaultNoteContentResponse",
        },
        "vault.notes.by_note_path.put" => WireBinding {
            request: Some("VaultWriteRequest"),
            response: "VaultWriteResponse",
        },
        "vault.notes.by_note_path.delete" => WireBinding {
            request: None,
            response: "VaultDeleteResponse",
        },
        "vault.tags.get" => WireBinding {
            request: None,
            response: "VaultTagsListResponse",
        },
        "vault.search.get" => WireBinding {
            request: None,
            response: "VaultSearchResponse",
        },
        "vault.backlinks.get" => WireBinding {
            request: None,
            response: "VaultBacklinksResponse",
        },
        "sessions.get" => WireBinding {
            request: None,
            response: "SessionHistoryListResponse",
        },
        "sessions.post" => WireBinding {
            request: Some("CreateSessionRequest"),
            response: "CreateSessionResponse",
        },
        "bots.get" => WireBinding {
            request: None,
            response: "BotListResponse",
        },
        "bots.post" => WireBinding {
            request: Some("CreateBotRequest"),
            response: "BotOpenResponse",
        },
        "bots.by_bot_id.get" => WireBinding {
            request: None,
            response: "BotProfile",
        },
        "bots.by_bot_id.put" => WireBinding {
            request: Some("UpdateBotRequest"),
            response: "BotProfile",
        },
        "bots.by_bot_id.archive.put" => WireBinding {
            request: Some("SetBotArchivedRequest"),
            response: "BotProfile",
        },
        "bots.by_bot_id.duplicate.post" => WireBinding {
            request: Some("DuplicateBotRequest"),
            response: "BotOpenResponse",
        },
        "bots.by_bot_id.open.post" => WireBinding {
            request: None,
            response: "BotOpenResponse",
        },
        "sessions.by_session_id.bot.get" => WireBinding {
            request: None,
            response: "SessionBotResponse",
        },
        "sessions.by_session_id.bot.put" => WireBinding {
            request: Some("SetSessionBotRequest"),
            response: "SessionBotResponse",
        },
        "sessions.by_session_id.bot.delete" => WireBinding {
            request: None,
            response: "SessionBotResponse",
        },
        "sessions.search.get" => WireBinding {
            request: None,
            response: "SessionTranscriptSearchResponse",
        },
        "sessions.derive.post" => WireBinding {
            request: Some("DeriveSessionRequest"),
            response: "DeriveSessionResponse",
        },
        "prompt_stashes.get" => WireBinding {
            request: None,
            response: "PromptStashListResponse",
        },
        "prompt_stashes.post" => WireBinding {
            request: Some("CreatePromptStashRequest"),
            response: "PromptStash",
        },
        "prompt_stashes.by_stash_id.delete" => WireBinding {
            request: None,
            response: "DeletePromptStashResponse",
        },
        "sessions.by_session_id.history.get" => WireBinding {
            request: None,
            response: "SessionHistoryResponse",
        },
        "sessions.by_session_id.liquid_state.by_message_id.by_node_id.by_instance_id.get" => {
            WireBinding {
                request: None,
                response: "LiquidComponentStateResponse",
            }
        }
        "sessions.by_session_id.liquid_state.by_message_id.by_node_id.by_instance_id.put" => {
            WireBinding {
                request: Some("PutLiquidComponentStateRequest"),
                response: "LiquidComponentStateResponse",
            }
        }
        "sessions.by_session_id.turns.post" => WireBinding {
            request: Some("SessionAppendTurnRequest"),
            response: "SessionAppendTurnResponse",
        },
        "sessions.by_session_id.name.put" => WireBinding {
            request: Some("SessionSetDisplayNameRequest"),
            response: "SessionSetDisplayNameResponse",
        },
        "sessions.by_session_id.delete" => WireBinding {
            request: None,
            response: "SessionDeleteResponse",
        },
        "sessions.by_session_id.agent_mode.get" => WireBinding {
            request: None,
            response: "SessionAgentModeResponse",
        },
        "sessions.by_session_id.agent_mode.put" => WireBinding {
            request: Some("SetSessionAgentModeRequest"),
            response: "SessionAgentModeResponse",
        },
        "sessions.by_session_id.code_binding.get" => WireBinding {
            request: None,
            response: "SessionCodeBindingResponse",
        },
        "sessions.by_session_id.code_binding.put" => WireBinding {
            request: Some("SetSessionCodeBindingRequest"),
            response: "SessionCodeBindingResponse",
        },
        "sessions.by_session_id.code_project.post" => WireBinding {
            request: Some("StartSessionCodeProjectRequest"),
            response: "SessionCodeProjectResponse",
        },
        "calendar.events.get" => WireBinding {
            request: None,
            response: "CalendarListResponse",
        },
        "calendar.events.post" => WireBinding {
            request: Some("CalendarWriteRequest"),
            response: "CalendarWriteResponse",
        },
        "jobs.ask.post" => WireBinding {
            request: Some("EnqueueAskRequest"),
            response: "EnqueueResponse",
        },
        "jobs.report.post" => WireBinding {
            request: Some("EnqueueReportRequest"),
            response: "EnqueueResponse",
        },
        "jobs.prompt.post" => WireBinding {
            request: Some("EnqueuePromptRequest"),
            response: "EnqueueResponse",
        },
        "environment.spec.get" => WireBinding {
            request: None,
            response: "EnvironmentSpecResponse",
        },
        "environment.spec.put" => WireBinding {
            request: Some("EnvironmentSpecPutRequest"),
            response: "EnvironmentSpecResponse",
        },
        "environment.status.get" => WireBinding {
            request: None,
            response: "EnvironmentStatusResponse",
        },
        "environment.spec.validate.post" => WireBinding {
            request: Some("EnvironmentValidateRequest"),
            response: "EnvironmentValidateResponse",
        },
        "feeds.get" => WireBinding {
            request: None,
            response: "FeedListResponse",
        },
        "workspace.cards.get" => WireBinding {
            request: None,
            response: "WorkspaceCardsResponse",
        },
        "local.hardware.get" => WireBinding {
            request: None,
            response: "LocalHardwareResponse",
        },
        "local.catalog.get" => WireBinding {
            request: None,
            response: "LocalCatalogResponse",
        },
        "local.models.get" => WireBinding {
            request: None,
            response: "LocalModelsResponse",
        },
        "capabilities.get" => WireBinding {
            request: None,
            response: "CapabilityListResponse",
        },
        "mcp.gateway.status.get" => WireBinding {
            request: None,
            response: "McpGatewayStatusResponse",
        },
        "mcp.oauth.by_server_id.get" => WireBinding {
            request: None,
            response: "McpOAuthStatusResponse",
        },
        "mcp.oauth.by_server_id.delete" => WireBinding {
            request: None,
            response: "DisconnectMcpOAuthResponse",
        },
        "mcp.oauth.begin.post" => WireBinding {
            request: Some("BeginMcpOAuthRequest"),
            response: "BeginMcpOAuthResponse",
        },
        "mcp.oauth.complete.post" => WireBinding {
            request: Some("CompleteMcpOAuthRequest"),
            response: "CompleteMcpOAuthResponse",
        },
        "mcp.oauth.refresh.post" => WireBinding {
            request: Some("RefreshMcpOAuthRequest"),
            response: "McpOAuthStatusResponse",
        },
        "turns.budget_requests.get" => WireBinding {
            request: None,
            response: "TurnBudgetRequestListResponse",
        },
        "agents.runtimes.get" => WireBinding {
            request: None,
            response: "AgentRuntimeListResponse",
        },
        "agents.sessions.post" => WireBinding {
            request: Some("CreateAgentSessionRequest"),
            response: "CreateAgentSessionResponse",
        },
        "agents.secret_requests.get" => WireBinding {
            request: None,
            response: "AgentSecretRequestListResponse",
        },
        "agents.secret_requests.by_request_id.fulfill.post" => WireBinding {
            request: Some("AgentSecretFulfillRequest"),
            response: "AgentSecretResolveResponse",
        },
        "agents.secret_requests.by_request_id.deny.post" => WireBinding {
            request: Some("AgentSecretDenyRequest"),
            response: "AgentSecretResolveResponse",
        },
        other => {
            if let Some((_, name)) = stream_binding(other) {
                return Some(WireBinding {
                    request: None,
                    response: name,
                });
            }
            return None;
        }
    })
}

pub(crate) fn json_body(schema_name: &str) -> RequestBodySpec {
    RequestBodySpec {
        media_type: "application/json".into(),
        schema: SchemaRef::named(schema_name),
        required: true,
    }
}
