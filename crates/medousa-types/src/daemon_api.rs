use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::message_effect::MessageReaction;
use crate::session::{
    AuthorityId, ContextManifestId, ConversationRangeSelection, ConversationTurn, PromptStashId,
    SessionDerivation, SessionHistorySummary, SessionRef, TranscriptEntry,
};
use crate::stage_routing::StageRoutingMatrix;
use crate::turn::HostTurnContext;

pub const DEFAULT_DAEMON_BIND: &str = "127.0.0.1:7419";
pub const DEFAULT_DAEMON_URL: &str = "http://127.0.0.1:7419";
pub const DEFAULT_DAEMON_PORT: u16 = 7419;
/// Wire contract implemented by the daemon and all first-party clients.
pub const DAEMON_API_CONTRACT_REVISION: u32 = 1;

pub fn parse_daemon_bind_port(bind: &str) -> u16 {
    bind.rsplit(':')
        .next()
        .and_then(|port| port.parse().ok())
        .unwrap_or(DEFAULT_DAEMON_PORT)
}

/// Best-effort LAN IPv4 for advertising a daemon bound to `0.0.0.0`.
pub fn detect_lan_ipv4() -> Option<String> {
    use std::net::{IpAddr, UdpSocket};
    let socket = UdpSocket::bind("0.0.0.0:0".to_string()).ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(addr) if !addr.is_loopback() && !addr.is_unspecified() => Some(addr.to_string()),
        _ => None,
    }
}

/// Bind address when `--public` is passed to `medousa start daemon`.
pub fn resolve_public_daemon_bind(explicit_bind: Option<&str>, fallback_port: u16) -> String {
    let port = explicit_bind
        .map(parse_daemon_bind_port)
        .unwrap_or(fallback_port);
    format!("0.0.0.0:{port}")
}

/// URL phones and other LAN clients should use (when binding publicly).
pub fn resolve_mobile_client_daemon_url(bind: &str) -> Option<String> {
    let port = parse_daemon_bind_port(bind);
    detect_lan_ipv4().map(|host| format!("http://{host}:{port}"))
}

/// Local URL for health checks when the daemon binds to all interfaces.
pub fn resolve_local_daemon_health_url(bind: &str) -> String {
    format!("http://127.0.0.1:{}", parse_daemon_bind_port(bind))
}

pub fn resolve_daemon_url(explicit: Option<&str>) -> String {
    explicit
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .or_else(|| std::env::var("MEDOUSA_DAEMON_URL").ok())
        .or_else(|| std::env::var("STASIS_DAEMON_URL").ok())
        .unwrap_or_else(|| DEFAULT_DAEMON_URL.to_string())
}

/// Client-reachable base URL embedded in stream links (distinct from `--bind`).
pub fn resolve_daemon_public_base_url(bind: &str) -> String {
    if let Ok(public) = std::env::var("MEDOUSA_DAEMON_PUBLIC_URL") {
        let trimmed = public.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let bind = bind.trim();
    if bind.starts_with("0.0.0.0:") || bind.starts_with("[::]:") {
        if let Some(host) = detect_lan_ipv4() {
            let port = parse_daemon_bind_port(bind);
            return format!("http://{host}:{port}");
        }
        if let Ok(host) = std::env::var("MEDOUSA_DEV_HOST") {
            let host = host.trim();
            if !host.is_empty() {
                let port = parse_daemon_bind_port(bind);
                return format!("http://{host}:{port}");
            }
        }
    }

    format!("http://{bind}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DaemonRuntimeDescriptor {
    pub authority_id: AuthorityId,
    pub product_version: String,
    pub build_revision: String,
    pub contract_revision: u32,
    pub base_schema_revision: u32,
    pub deployment_profile: String,
    pub deployment_target: String,
    pub advertised_capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct HealthResponse {
    pub runtime: DaemonRuntimeDescriptor,
    pub status: String,
    pub backend: String,
    pub worker_id: String,
    pub now_utc: DateTime<Utc>,
    #[serde(default = "default_agent_runtime_version")]
    pub agent_runtime_version: String,
    #[serde(default)]
    pub tool_registry_count: usize,
    #[serde(default)]
    pub last_agent_turn_latency_ms: Option<u64>,
    #[serde(default)]
    pub last_agent_turn_at_utc: Option<DateTime<Utc>>,
    /// Active workshop identity profile (`user:{slug}`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_profile_id: String,
    /// Human label for `active_profile_id`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_profile_display_name: String,
}

fn default_agent_runtime_version() -> String {
    "centralized-v1".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct EnqueueAskRequest {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_context: Option<HostTurnContext>,
    /// Reuse this key when retrying the same admission after an uncertain response.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    pub policy_profile: Option<String>,
    pub model_hint: Option<String>,
    pub max_turns: Option<u32>,
    pub identity_user_id: Option<String>,
    pub identity_persona_id: Option<String>,
    pub identity_channel_id: Option<String>,
    /// Primary YAML manuscript specialty for the ask turn.
    #[serde(default)]
    pub manuscript_id: Option<String>,
    /// Extra manuscript specialties beyond `manuscript_id`.
    #[serde(default)]
    pub additional_manuscript_ids: Option<Vec<String>>,
    /// Capability catalog ids the operator suggests for this ask.
    #[serde(default)]
    pub suggested_capability_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct EnqueueReportRequest {
    pub query: String,
    pub policy_profile: Option<String>,
    pub model_hint: Option<String>,
    pub max_turns: Option<u32>,
    pub identity_user_id: Option<String>,
    pub identity_persona_id: Option<String>,
    pub identity_channel_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct EnqueuePromptRequest {
    pub prompt: String,
    pub system_prompt: Option<String>,
    pub policy_profile: Option<String>,
    pub model_hint: Option<String>,
    pub identity_user_id: Option<String>,
    pub identity_persona_id: Option<String>,
    pub identity_channel_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IdentityContextRequest {
    pub user_id: Option<String>,
    pub persona_id: Option<String>,
    pub channel_id: Option<String>,
    pub policy_profile: Option<String>,
    pub relationship_limit: Option<usize>,
    /// `full` | `policy` | `cognitive` (default: full for operator inspect)
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct UserProfileRecordDto {
    pub profile_id: String,
    pub display_name: String,
    pub created_at: DateTime<Utc>,
    pub is_default: bool,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ListUserProfilesResponse {
    pub profiles: Vec<UserProfileRecordDto>,
    pub active_profile_id: String,
    pub resolved_user_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateUserProfileRequest {
    /// Short slug (`work`, `home`) — stored as `user:{slug}`.
    pub slug: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateUserProfileResponse {
    pub profile: UserProfileRecordDto,
    pub active_profile_id: String,
    pub resolved_user_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SetActiveUserProfileRequest {
    pub profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SetActiveUserProfileResponse {
    pub active_profile_id: String,
    pub resolved_user_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IdentityRememberRequest {
    pub user_id: Option<String>,
    /// `preference` | `person` | `note`
    pub fact_kind: String,
    pub subject: String,
    pub statement: String,
    #[serde(default)]
    pub attributes: Vec<String>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IdentityRememberResponse {
    pub committed: bool,
    pub requires_confirmation: bool,
    pub proposal_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest_preview: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IdentityDigestPreviewResponse {
    pub digest_text: String,
    pub preference_count: usize,
    pub contact_count: usize,
    pub relationship_count: usize,
    pub claim_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IdentityExportMarkdownRequest {
    pub user_id: Option<String>,
    pub dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IdentityExportMarkdownResponse {
    pub export_dir: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ExportUserProfileRequest {
    pub profile_id: String,
    #[serde(default = "default_profile_export_session_limit")]
    pub session_limit: usize,
    #[serde(default = "default_profile_export_node_limit")]
    pub node_limit_per_session: usize,
}

fn default_profile_export_session_limit() -> usize {
    500
}

fn default_profile_export_node_limit() -> usize {
    500
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ExportUserProfileResponse {
    pub bundle: crate::profile::ProfileExportBundle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ImportUserProfileRequest {
    pub bundle: crate::profile::ProfileExportBundle,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ImportUserProfileResponse {
    pub dry_run: bool,
    pub profile_id: String,
    pub created_profile: bool,
    pub identity_user_imported: bool,
    pub contacts_imported: usize,
    pub relationships_imported: usize,
    pub locus_nodes_imported: usize,
    pub locus_sessions_touched: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct EnqueueResponse {
    pub job_id: String,
    pub queue: String,
    pub accepted_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionHistoryListRequest {
    /// Include operator-scoped session context and live activity.
    pub include_sidebar: Option<bool>,
    pub limit: Option<usize>,
    /// When `false`, omit verification trust fields from each session row (smaller payloads).
    pub include_verification: Option<bool>,
    /// Case-insensitive substring match on display name, preview, or session id.
    pub q: Option<String>,
    /// Opaque pagination cursor from a prior response (`next_cursor`).
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateSessionRequest {
    /// Deprecated compatibility field. New sessions are always daemon-generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// `single` (default) or `shared`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// Required for `catalog: shared` — member seat profile ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_profile_ids: Option<Vec<String>>,
    /// Agent persona for shared rooms (defaults to `user:general` in Shared mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateSessionResponse {
    pub authority_id: AuthorityId,
    pub session_id: String,
    pub catalog: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_profile_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_profile_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DeriveSessionTarget {
    /// Phase 1 accepts `single` only. The field is explicit so shared/export
    /// policy can evolve without changing the derivation primitive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DeriveSessionRequest {
    pub sources: Vec<ConversationRangeSelection>,
    /// Descriptive audit metadata such as `fork`, `work_context`, or
    /// `worker_context`; it does not select a different persistence path.
    pub intent: String,
    pub target: DeriveSessionTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DeriveSessionResponse {
    pub authority_id: AuthorityId,
    pub session_id: String,
    pub catalog: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub derivation: SessionDerivation,
    /// True when this idempotency key had already committed the same request.
    pub reused: bool,
}

/// User-created composer state. Unlike automatic Home draft recovery, this is
/// explicit, daemon-owned, and portable across clients of the same authority.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct PromptStashDraft {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media_refs: Vec<MediaRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct PromptStash {
    pub stash_id: PromptStashId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub draft: PromptStashDraft,
    /// Optional durable context selection resolved by an earlier derivation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_manifest_id: Option<ContextManifestId>,
    /// Session in which the explicit stash was created. Navigation hint only;
    /// it does not grant access or imply a context selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session: Option<SessionRef>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreatePromptStashRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub draft: PromptStashDraft,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_manifest_id: Option<ContextManifestId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session: Option<SessionRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct PromptStashListResponse {
    pub stashes: Vec<PromptStash>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DeletePromptStashResponse {
    pub stash_id: PromptStashId,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SharedModeStatusResponse {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_at: Option<DateTime<Utc>>,
    pub root_profile_id: String,
    pub general_profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SetSharedModeRequest {
    /// `shared` or `personal`.
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionHistoryListResponse {
    pub sessions: Vec<SessionHistorySummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionHistoryRequest {
    /// Maximum transcript entries to return. Omit for the complete transcript.
    pub limit: Option<usize>,
    /// Opaque pagination cursor from a prior response (`next_cursor`).
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionTranscriptSearchRequest {
    /// Text to search across user- and assistant-visible transcript prose.
    pub q: String,
    /// Maximum matching turns to return (default 20, maximum 100).
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionTranscriptSearchHit {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub role: String,
    pub timestamp: DateTime<Utc>,
    pub excerpt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionTranscriptSearchResponse {
    pub query: String,
    pub hits: Vec<SessionTranscriptSearchHit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionHistoryResponse {
    pub authority_id: AuthorityId,
    pub session_id: String,
    pub turns: Vec<TranscriptEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionAppendTurnRequest {
    pub turn: ConversationTurn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionAppendTurnResponse {
    pub session_id: String,
    pub stored: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionSetDisplayNameRequest {
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionSetDisplayNameResponse {
    pub session_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionDeleteQuery {
    /// When false, keep Locus nodes for this session (transcript/catalog only).
    #[serde(default = "default_purge_memory")]
    pub purge_memory: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SessionDeletionStatus {
    Deleting,
    #[default]
    Complete,
    RetryablePartial,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionDeletionSurfaceResult {
    pub surface: String,
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_class: Option<String>,
}

fn default_purge_memory() -> bool {
    true
}

impl Default for SessionDeleteQuery {
    fn default() -> Self {
        Self {
            purge_memory: default_purge_memory(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionDeleteResponse {
    pub session_id: String,
    #[serde(default)]
    pub deletion_id: String,
    #[serde(default)]
    pub status: SessionDeletionStatus,
    pub deleted: bool,
    pub locus_purged: bool,
    pub locus_nodes_deleted: usize,
    pub cancelled_active_turn: bool,
    #[serde(default)]
    pub surfaces: Vec<SessionDeletionSurfaceResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct JobResultResponse {
    pub job_id: String,
    pub status: String,
    pub is_terminal: bool,
    pub attempt_count: usize,
    pub latest_outcome: Option<String>,
    pub latest_execution_id: Option<String>,
    pub output_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interim_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AskJobCompleteActionsRequest {
    #[serde(default)]
    pub write_journal_path: Option<String>,
    #[serde(default)]
    pub notify_channel: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AskJobCompleteActionsResponse {
    pub job_id: String,
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notified_channel: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArchiveAskJobRequest {
    #[serde(default)]
    pub purge_output: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArchiveAskJobResponse {
    pub job_id: String,
    pub archived: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct JobCitationResponse {
    pub source: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct JobEvidenceReportResponse {
    pub session_id: String,
    pub artifact_id: String,
    pub extraction_id: Option<String>,
    pub pack_id: String,
    pub verification_id: Option<String>,
    pub verification_state: String,
    pub confidence_score: f32,
    pub citation_coverage: f32,
    pub supported_claim_ratio: f32,
    pub total_claims: usize,
    pub supported_claims: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct JobReportResponse {
    pub job_id: String,
    pub status: String,
    pub is_terminal: bool,
    pub attempt_count: usize,
    pub latest_outcome: Option<String>,
    pub latest_execution_id: Option<String>,
    pub output_text: Option<String>,
    pub citations: Vec<JobCitationResponse>,
    pub evidence_report: Option<JobEvidenceReportResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RegisterRecurringPromptRequest {
    pub id: Option<String>,
    pub queue: Option<String>,
    pub prompt: String,
    pub system_prompt: Option<String>,
    pub cron_expr: String,
    pub timezone: Option<String>,
    pub jitter_seconds: Option<i64>,
    pub enabled: Option<bool>,
    pub max_attempts: Option<u32>,
    pub policy_profile: Option<String>,
    pub model_hint: Option<String>,
    /// Optional channel push target for each successful materialized run.
    pub delivery: Option<serde_json::Value>,
    /// Optional environment feed ids to publish on each materialized run terminal.
    pub feeds: Option<serde_json::Value>,
    /// Medousa session id for `delivery.mode=linked_channel` (defaults to `recurring-{id}`).
    pub session_id: Option<String>,
    /// `agent_turn` (default) or `prompt` (single LLM, no tools).
    pub execution_mode: Option<String>,
    /// Optional YAML identity manuscript (loads task template, tool allowlist, pins).
    #[serde(default)]
    pub manuscript_id: Option<String>,
    /// Human-readable title for Automations list rows.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Whether a successful in-app delivery should raise a notification.
    /// Absent preserves the legacy in-app behavior.
    #[serde(default)]
    pub notify_on_delivery: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RegisterRecurringResponse {
    pub recurring_id: String,
    pub queue: String,
    pub next_run_at_utc: DateTime<Utc>,
    pub cron_expr: String,
    pub timezone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RecurringListQuery {
    #[serde(default)]
    pub enabled_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RecurringDefinitionEntry {
    pub recurring_id: String,
    pub queue: String,
    pub job_type: String,
    pub cron_expr: String,
    pub timezone: String,
    pub enabled: bool,
    pub next_run_at_utc: DateTime<Utc>,
    pub last_run_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manuscript_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RecurringListResponse {
    pub count: usize,
    pub recurring: Vec<RecurringDefinitionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct UpdateRecurringRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub cron_expr: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub notify_on_delivery: Option<bool>,
    /// Replace delivery binding; pass `{ "delivery": null }` to clear channel push.
    #[serde(default)]
    pub delivery: Option<serde_json::Value>,
    /// Replace feed binding; pass `{ "feeds": null }` to clear feed publish.
    #[serde(default)]
    pub feeds: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RecurringRunsQuery {
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RecurringRunEntry {
    pub job_id: String,
    pub status: String,
    pub is_terminal: bool,
    pub attempt_count: usize,
    pub latest_outcome: Option<String>,
    pub output_text: Option<String>,
    pub scheduled_at_utc: DateTime<Utc>,
    pub updated_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RecurringRunsResponse {
    pub recurring_id: String,
    pub count: usize,
    pub runs: Vec<RecurringRunEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RecurringDeliveryResponse {
    pub recurring_id: String,
    pub delivery_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct UpdateRecurringResponse {
    pub recurring_id: String,
    pub enabled: bool,
    pub cron_expr: String,
    pub timezone: String,
    pub next_run_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DeleteRecurringResponse {
    pub recurring_id: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeModuleSummary {
    pub module_id: String,
    pub version: String,
    pub abi: String,
    pub entrypoint: String,
    pub op_count: usize,
    pub effects: Vec<String>,
    pub required_capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeModulesListResponse {
    pub count: usize,
    pub modules: Vec<GraphemeModuleSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeModuleDetailResponse {
    pub info: serde_json::Value,
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeModuleOpsResponse {
    pub module_id: String,
    pub query: String,
    pub matches: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct GraphemeScriptsListQuery {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub module: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeScriptEntryDto {
    pub id: String,
    pub name: String,
    pub modules: Vec<String>,
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeScriptsListResponse {
    pub count: usize,
    pub scripts: Vec<GraphemeScriptEntryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeScriptDetailResponse {
    pub script: GraphemeScriptEntryDto,
    pub body_preview: String,
    pub body_truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeRunRequest {
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct GraphemeRunResponse {
    pub result: serde_json::Value,
}

pub use crate::workflow::{WorkflowRunRequest, WorkflowStepSpec};
pub use crate::workflow_plan::{WorkflowPlanRequest, WorkflowPlanResponse};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowsListQuery {
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowListEntry {
    pub workflow_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub status: String,
    pub strategy: String,
    pub mode: String,
    pub root_job_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_job_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_recurring_id: Option<String>,
    pub created_at_utc: DateTime<Utc>,
    pub step_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowsListResponse {
    pub count: usize,
    pub workflows: Vec<WorkflowListEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowStepResultDto {
    pub id: String,
    pub kind: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowDetailResponse {
    pub workflow_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub status: String,
    pub strategy: String,
    pub mode: String,
    pub on_failure: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub root_job_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_job_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_recurring_id: Option<String>,
    pub created_at_utc: DateTime<Utc>,
    pub steps: Vec<WorkflowStepSpec>,
    pub step_results: Vec<WorkflowStepResultDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowRunResponse {
    pub workflow_id: String,
    pub status: String,
    pub strategy: String,
    pub root_job_id: String,
    pub job_type: String,
    pub lane: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowScheduleRequest {
    #[serde(flatten)]
    pub workflow: WorkflowRunRequest,
    pub cron_expr: String,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub recurring_id: Option<String>,
    #[serde(default)]
    pub delivery: Option<serde_json::Value>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowScheduleResponse {
    pub workflow_id: String,
    pub status: String,
    pub recurring_id: String,
    pub cron_expr: String,
    pub timezone: String,
    pub next_run_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialized_job_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowRunsQuery {
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkflowRunsResponse {
    pub workflow_id: String,
    pub count: usize,
    pub runs: Vec<RecurringRunEntry>,
}

pub use crate::tool_history::{
    ToolHistoryListQuery, ToolHistoryListResponse, ToolHistoryRunEntry, ToolHistorySliceRef,
    WorkflowFromSliceRequest, WorkflowFromSliceResponse,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DaemonStatsResponse {
    pub enqueued_jobs: usize,
    pub running_jobs: usize,
    pub succeeded_jobs: usize,
    pub failed_jobs: usize,
    pub dead_letter_jobs: usize,
    pub pending_outbox_events: usize,
    pub recurring_definitions: usize,
    pub last_tick_at_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    pub active_turn_executions: usize,
    #[serde(default)]
    pub active_turn_executions_high_water: usize,
    #[serde(default)]
    pub missing_turn_context_invocations: u64,
}

/// Live workshop runtime defaults from the daemon host (`tui_defaults.json` + env).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RuntimeDefaultsResponse {
    pub backend: String,
    pub provider: String,
    pub model: String,
    pub response_depth_mode: String,
    pub reasoning_effort: String,
    pub base_url: Option<String>,
    pub stage_routing: StageRoutingMatrix,
    pub work_card_hide_after_hours: u32,
    pub work_card_wipe_after_days: u32,
    /// Active workshop identity profile (`user:{slug}`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_profile_id: String,
    /// Human label for `active_profile_id`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_profile_display_name: String,
    /// Model capability catalog freshness (registry TTL + per-provider snapshots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_freshness: Option<crate::model_catalog::CatalogFreshnessResponse>,
    /// Explicit main / vision / STT inference profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_profiles: Option<crate::inference::InferenceProfilesConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct HeartbeatPolicyResponse {
    pub min_significance: f32,
    pub dead_letter_weight: f32,
    pub failed_weight: f32,
    pub outbox_weight: f32,
    pub activity_weight: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct HeartbeatDeliveryPolicyResponse {
    pub min_notify_interval_secs: u64,
    pub quiet_hours_start_utc: Option<u8>,
    pub quiet_hours_end_utc: Option<u8>,
    pub in_quiet_hours: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct HeartbeatDeliveryMetricsResponse {
    pub tick_evaluations: u64,
    pub notify_decisions: u64,
    pub dispatched_notifications: u64,
    pub suppressed_quiet_hours: u64,
    pub suppressed_min_interval: u64,
    pub last_notify_decision_at_utc: Option<DateTime<Utc>>,
    pub last_dispatched_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct HeartbeatStatusResponse {
    pub lane: String,
    pub lane_policy_profile: String,
    pub action: String,
    pub significance: f32,
    pub reason: String,
    pub policy: HeartbeatPolicyResponse,
    pub delivery_policy: HeartbeatDeliveryPolicyResponse,
    pub delivery_metrics: HeartbeatDeliveryMetricsResponse,
    pub materialized_jobs: usize,
    pub processed_job: bool,
    pub published_events: usize,
    pub failed_jobs: usize,
    pub dead_letter_jobs: usize,
    pub pending_outbox_events: usize,
    pub last_tick_at_utc: Option<DateTime<Utc>>,
    pub now_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactVerificationPolicyInput {
    pub min_citation_coverage: f32,
    pub min_avg_support_strength: f32,
    pub min_supported_claim_ratio: f32,
    pub min_claim_support_strength: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum ArtifactCommandSpec {
    Lookup {
        query: Option<String>,
    },
    Chunks {
        query: Option<String>,
    },
    List {
        limit: usize,
    },
    Maintain {
        max_per_session: usize,
        max_age_days: i64,
    },
    Extract {
        query: Option<String>,
    },
    Extractions {
        limit: usize,
    },
    Pack {
        artifact_query: String,
        max_tokens: usize,
        max_claims: usize,
        max_chunks: usize,
    },
    Packs {
        limit: usize,
    },
    PackUse {
        query: Option<String>,
    },
    PackAuto,
    Verify {
        query: Option<String>,
    },
    Verifications {
        limit: usize,
    },
    Verification {
        query: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactCommandRequest {
    pub session_id: String,
    pub selected_context_pack_query: Option<String>,
    pub command: ArtifactCommandSpec,
    pub verification_policy: Option<ArtifactVerificationPolicyInput>,
    pub verifier_route_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VerificationRunRecord {
    pub verification_id: String,
    pub session_id: String,
    pub pack_id: String,
    pub artifact_id: String,
    pub selector: String,
    pub source: String,
    pub is_verified: bool,
    pub confidence_score: f32,
    pub created_at_utc: DateTime<Utc>,
    pub output_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactCommandResponse {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verifications: Vec<VerificationRunRecord>,
    pub selected_context_pack_query: Option<String>,
    pub rendered_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum StageRouteCommandSpec {
    Routes {
        role: Option<String>,
    },
    Set {
        role: String,
        target: String,
        policy_profile: Option<String>,
        fallback_chain: Option<Vec<String>>,
    },
    Reset,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StageRouteCommandRequest {
    pub stage_routing: StageRoutingMatrix,
    pub provider: String,
    pub model: String,
    pub command: StageRouteCommandSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StageRouteCommandResponse {
    pub stage_routing: StageRoutingMatrix,
    pub rendered_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RuntimeVerifyPolicyState {
    pub min_citation_coverage: String,
    pub min_avg_support_strength: String,
    pub min_supported_claim_ratio: String,
    pub min_claim_support_strength: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum RuntimeConfigCommandSpec {
    Model {
        args: Vec<String>,
    },
    Depth {
        mode: Option<String>,
    },
    Reasoning {
        mode: Option<String>,
    },
    VerifyPolicy {
        args: Vec<String>,
        current: RuntimeVerifyPolicyState,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RuntimeConfigCommandRequest {
    pub current_provider: String,
    pub current_model: String,
    pub draft_provider: String,
    pub draft_model: String,
    pub current_response_depth_mode: String,
    #[serde(default)]
    pub current_reasoning_effort: String,
    pub command: RuntimeConfigCommandSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct RuntimeConfigCommandResponse {
    pub rendered_output: Option<String>,
    pub next_draft_provider: String,
    pub next_draft_model: String,
    pub next_response_depth_mode: String,
    pub next_reasoning_effort: String,
    pub next_verify_policy_draft: Option<RuntimeVerifyPolicyState>,
    pub should_apply_settings: bool,
    pub should_persist_depth_defaults: bool,
    pub should_persist_reasoning_defaults: bool,
}

/// One user-selected world and the workshop that currently owns it.
///
/// Clients carry placement only to the daemon admission boundary. Agent and
/// worker prompts receive the opaque `world_id` alone; driver and transport
/// details never enter model-authored requests.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnWorldSelection {
    pub world_id: String,
    pub execution_runtime_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnSurfaceContext {
    /// Adapter surface: telegram, discord, slack, home-desktop, home-ios, tui, api, …
    #[serde(default)]
    pub channel_surface: Option<String>,
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    /// Provider message identifier for effects targeting the current inbound message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<String>,
    /// When true, the connected client can render sandboxed HTML UI artifacts (`cognition_ui_present`).
    /// Channel adapters and clients set this — the daemon does not infer it from channel name.
    #[serde(default)]
    pub supports_ui_artifacts: bool,
    /// When true, the connected client can parse and hydrate Medousa Liquid Markdown embeds.
    /// This does not imply support for HTML artifacts, scenes, canvas, or UI authoring tools.
    #[serde(default)]
    pub supports_liquid_markdown: bool,
    /// When true, the connected client can run Agent Browser (local BrowserHost or client WebView).
    /// Telegram/TUI/ingest leave this false; Home desktop/iOS set true when browser is available.
    #[serde(default)]
    pub supports_browser_host: bool,
    /// Exact registered browser driver instance selected for this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_driver_id: Option<String>,
    /// Exact worlds selected by the user for this turn. The daemon validates,
    /// bounds, and freezes these bindings before any model or worker runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_worlds: Vec<TurnWorldSelection>,
}

impl TurnSurfaceContext {
    pub fn from_ingest(channel: &str, channel_id: &str, user_id: &str) -> Self {
        Self {
            channel_surface: Some(channel.trim().to_string()),
            channel_id: Some(channel_id.trim().to_string()),
            user_id: Some(user_id.trim().to_string()),
            source_message_id: None,
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: false,
            browser_driver_id: None,
            selected_worlds: Vec::new(),
        }
    }

    pub fn tui() -> Self {
        Self {
            channel_surface: Some("tui".to_string()),
            channel_id: None,
            user_id: None,
            source_message_id: None,
            supports_ui_artifacts: false,
            supports_liquid_markdown: false,
            supports_browser_host: false,
            browser_driver_id: None,
            selected_worlds: Vec::new(),
        }
    }

    pub fn with_ui_artifacts(mut self, enabled: bool) -> Self {
        self.supports_ui_artifacts = enabled;
        self
    }

    pub fn with_liquid_markdown(mut self, enabled: bool) -> Self {
        self.supports_liquid_markdown = enabled;
        self
    }

    pub fn with_browser_host(mut self, enabled: bool) -> Self {
        self.supports_browser_host = enabled;
        self
    }

    pub fn with_browser_driver(mut self, driver_id: impl Into<String>) -> Self {
        self.supports_browser_host = true;
        self.browser_driver_id = Some(driver_id.into());
        self
    }
}

/// Behavioral runtime profile for an agent turn.
///
/// This is distinct from [`TurnTicketMode`], which selects interactive versus
/// background delivery. Agent modes preserve one Medousa identity while
/// changing context, tools, lane policy, and completion behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentModeId {
    #[default]
    General,
    Assistant,
    Teacher,
    Instant,
    Coder,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentModeScope {
    #[default]
    Session,
    Task,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentModeSource {
    #[default]
    Default,
    Bot,
    Session,
    Task,
    Turn,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentModeAutoAccept {
    #[default]
    Never,
    Task,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentModeTransitionPolicy {
    pub proposal_ttl_seconds: u64,
    #[serde(default)]
    pub auto_accept: AgentModeAutoAccept,
}

impl Default for AgentModeTransitionPolicy {
    fn default() -> Self {
        Self {
            proposal_ttl_seconds: 30,
            auto_accept: AgentModeAutoAccept::Never,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentModeProposalStatus {
    #[default]
    Pending,
    Accepted,
    Denied,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentModeProposalResolution {
    UserAccepted,
    UserDenied,
    AutoAccepted,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentModeProposalResponse {
    pub proposal_id: String,
    pub session_id: String,
    pub from_mode: AgentModeId,
    pub to_mode: AgentModeId,
    pub scope: AgentModeScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub reason: String,
    pub status: AgentModeProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<AgentModeProposalResolution>,
    pub created_at_utc: DateTime<Utc>,
    pub expires_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentModeProposalListResponse {
    pub proposals: Vec<AgentModeProposalResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionCodeBindingResponse {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    /// Stable daemon identity that owns this Forge undertaking. Missing means
    /// the session's current workshop for records written before remote Coder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_runtime_id: Option<String>,
    /// Destination-authored repository identity. This is provenance and a
    /// policy selector; it is never interpreted as a client filesystem path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SetSessionCodeBindingRequest {
    pub work_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_runtime_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub enum CodeProjectSource {
    #[default]
    Blank,
    Repository,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StartSessionCodeProjectRequest {
    pub title: String,
    pub brief: String,
    #[serde(default)]
    pub source: CodeProjectSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionCodeProjectResponse {
    pub session_id: String,
    pub work_id: String,
    pub title: String,
    pub brief: String,
    pub state: String,
    pub human_phase: String,
    pub repo_path: String,
    pub worktree: String,
    pub base_ref: String,
    pub created_repository: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DecideAgentModeProposalRequest {
    pub accept: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SetSessionAgentModeRequest {
    pub mode: AgentModeId,
    #[serde(default)]
    pub scope: AgentModeScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentModeLeaseResponse {
    pub lease_id: String,
    pub task_id: String,
    pub mode: AgentModeId,
    pub acquired_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionAgentModeResponse {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_mode: Option<AgentModeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_lease: Option<AgentModeLeaseResponse>,
    pub effective_mode: AgentModeId,
    pub effective_source: AgentModeSource,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentModeAvailability {
    pub mode: AgentModeId,
    pub label: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentModeListResponse {
    pub modes: Vec<AgentModeAvailability>,
}

impl AgentModeId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Assistant => "assistant",
            Self::Teacher => "teacher",
            Self::Instant => "instant",
            Self::Coder => "coder",
        }
    }
}

/// Location-neutral requirements used when a turn asks Medousa to choose a
/// worker workshop. `selection_key` makes Auto placement stable for the same
/// eligible target set without exposing transport details to the client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ExecutionTargetRequirements {
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub required_capabilities: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_key: Option<String>,
}

/// User-facing placement preference for workers spawned during a turn.
/// Agent-authored worker requests use the same wire shape, but are admitted
/// against the stricter agent-selectable inventory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionTargetSelection {
    #[default]
    SameAsParent,
    Exact {
        runtime_id: String,
    },
    Auto {
        #[serde(default)]
        requirements: ExecutionTargetRequirements,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct InteractiveTurnRequest {
    pub session_id: String,
    pub prompt: String,
    /// Per-turn behavioral mode override. Omitted requests inherit task/session state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_mode: Option<AgentModeId>,
    /// Advisory editor/undertaking intent. Coder entry re-resolves Forge authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_context: Option<CodeIntentContext>,
    /// The principal explicitly selected the surface action allowing unbound Coder
    /// to choose, bind, or create a project for this turn.
    #[serde(default)]
    pub code_project_setup_authorized: bool,
    /// User-selected default workshop for workers created during this turn.
    /// This does not grant the model permission to select the same target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_execution_target: Option<ExecutionTargetSelection>,
    pub persist_user_turn: bool,
    pub response_depth_mode: String,
    #[serde(default)]
    pub reasoning_effort: String,
    pub provider: String,
    pub model: String,
    pub stage_routing: StageRoutingMatrix,
    /// Channel adapter context for ambient prompting (ingest/TUI surfaces).
    #[serde(default)]
    pub surface: Option<TurnSurfaceContext>,
    /// Advisory editor, note, or page snapshot. The daemon bounds and formats it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_context: Option<HostTurnContext>,
    /// When set, overrides `tui_defaults.json` for this turn (TUI live settings).
    #[serde(default)]
    pub max_tool_rounds: Option<usize>,
    #[serde(default)]
    pub retry_runtime_max_rounds: Option<usize>,
    /// YAML manuscript specialty for ranked digest + scheduled tool allowlist.
    #[serde(default)]
    pub manuscript_id: Option<String>,
    #[serde(default)]
    pub additional_manuscript_ids: Option<Vec<String>>,
    #[serde(default)]
    pub suggested_capability_ids: Option<Vec<String>>,
    /// Composer voice stance — short appendix block (not a manuscript specialty).
    #[serde(default)]
    pub voice_preset_id: Option<String>,
    #[serde(default)]
    pub voice_appendix: Option<String>,
    #[serde(default)]
    pub scheduled_tool_allowlist: Option<Vec<String>>,
    /// User media uploaded to local medousa/media/ before this turn (P5a).
    #[serde(default)]
    pub media_refs: Vec<MediaRef>,
    /// Message-associated Liquid events that should become advisory context for this turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub liquid_interactions: Vec<crate::liquid::LiquidInteractionEnvelope>,
    /// Optional identity principal override (debug/internal). Default: active workshop profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_user_id: Option<String>,
    /// Authority for a runtime-injected wake. Absent on a human turn, which
    /// executes under the ordinary grant. Present on callbacks, inbox, peer,
    /// resume, and process wakes; the runtime refuses tools outside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<crate::wake::WakeGrant>,
}

/// Reference to a user file stored locally under medousa/media/ (not inline bytes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct MediaRef {
    pub media_id: String,
    /// image | drawing | document | spreadsheet | audio
    pub kind: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Editable vector source paired with a raster drawing preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_media_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_generation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct MediaUploadResponse {
    pub media_id: String,
    pub mime: String,
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// True when local text extraction succeeded at upload (P5a-text).
    #[serde(default)]
    pub text_extracted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct InteractiveTurnResponse {
    pub turn_id: String,
    pub accepted_at_utc: DateTime<Utc>,
    pub stream_url: String,
    pub stream_ready: bool,
    pub fallback_to_local: bool,
    pub fallback_reason: Option<String>,
    pub daemon_notice: Option<String>,
}

/// Unified turn ticket — interactive chat or background `/ask` on the same SSE contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateTurnTicketRequest {
    pub session_id: String,
    pub prompt: String,
    /// Per-turn behavioral mode override; independent of delivery mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_mode: Option<AgentModeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_context: Option<CodeIntentContext>,
    /// Structured principal authorization from a project-setup surface action.
    #[serde(default)]
    pub code_project_setup_authorized: bool,
    /// User-selected default workshop for workers created during this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_execution_target: Option<ExecutionTargetSelection>,
    #[serde(default)]
    pub mode: TurnTicketMode,
    #[serde(default = "default_persist_user_turn")]
    pub persist_user_turn: bool,
    #[serde(default = "default_response_depth_mode")]
    pub response_depth_mode: String,
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub stage_routing: Option<StageRoutingMatrix>,
    #[serde(default)]
    pub surface: Option<TurnSurfaceContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_context: Option<HostTurnContext>,
    #[serde(default)]
    pub model_hint: Option<String>,
    #[serde(default)]
    pub manuscript_id: Option<String>,
    #[serde(default)]
    pub additional_manuscript_ids: Option<Vec<String>>,
    #[serde(default)]
    pub suggested_capability_ids: Option<Vec<String>>,
    /// Composer voice stance — short appendix block (not a manuscript specialty).
    #[serde(default)]
    pub voice_preset_id: Option<String>,
    #[serde(default)]
    pub voice_appendix: Option<String>,
    /// User media uploaded to local medousa/media/ before this turn (P5a).
    #[serde(default)]
    pub media_refs: Vec<MediaRef>,
    /// Message-associated Liquid events accumulated since the previous accepted turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub liquid_interactions: Vec<crate::liquid::LiquidInteractionEnvelope>,
    /// Optional identity principal override (debug/internal). Default: active workshop profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_user_id: Option<String>,
}

fn default_persist_user_turn() -> bool {
    true
}

fn default_response_depth_mode() -> String {
    "standard".to_string()
}

pub use crate::turn_ticket::{TurnTicketMode, TurnTicketPhase};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnTicketResponse {
    pub turn_id: String,
    pub session_id: String,
    pub mode: TurnTicketMode,
    pub phase: TurnTicketPhase,
    pub accepted_at_utc: DateTime<Utc>,
    pub stream_url: String,
    pub stream_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_card_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_notice: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ActiveSessionTurn {
    pub turn_id: String,
    pub session_id: String,
    pub stream_url: String,
    pub phase: String,
    pub composer_handoff: bool,
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ActiveSessionTurnResponse {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<ActiveSessionTurn>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CancelActiveSessionTurnResponse {
    pub cancelled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SessionActiveTurnsResponse {
    pub session_id: String,
    pub turns: Vec<TurnTicketRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnTicketRecord {
    pub turn_id: String,
    pub session_id: String,
    pub mode: TurnTicketMode,
    pub phase: TurnTicketPhase,
    pub stream_url: String,
    pub prompt_preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_card_id: Option<String>,
    pub composer_handoff: bool,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct InteractiveTurnStreamEvent {
    pub turn_id: String,
    /// Monotonic per-turn sequence number, stamped server-side by
    /// `TurnEventChannel::publish`. Enables exactly-once replay/dedup on
    /// reconnect. `#[serde(default)]` keeps the Python SDK and any older
    /// payloads (which never carried `seq`) wire-compatible.
    #[serde(default)]
    pub seq: u64,
    pub event_type: String,
    pub phase: String,
    pub message: String,
    pub content_delta: Option<String>,
    pub reasoning_delta: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction: Option<MessageReaction>,
    pub final_text: Option<String>,
    pub tool_names: Option<Vec<String>>,
    /// Successful inference route after provider fallback resolution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_model: Option<String>,
    pub terminal: bool,
    pub emitted_at_utc: DateTime<Utc>,
    /// Turn budget approval pause — card id for Home deep link / notifications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_rounds: Option<usize>,
    /// Turn worker handoff — workspace card id (`work-…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    /// Structured tool bus (P1) — correlates started/finished pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_input_summary: Option<String>,
    /// Redacted key/value arguments so chat can show `query: "…"`, not just the tool name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_input_params: Option<Vec<ToolInputParam>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_output_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_round: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_artifact_refs: Option<Vec<StreamToolArtifactRef>>,
    /// Rich UI artifact presented inline in chat (cognition_ui_present).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_artifact: Option<StreamUiArtifact>,
    /// Previous artifact id when cognition_artifact_write supersedes a revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_artifact_id: Option<String>,
    /// Root artifact lineage id for revision chains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_artifact_id: Option<String>,
    /// Liquid UI scene operations (cognition_ui_scene) — model-authored
    /// structure-then-fill turns. Ops are opaque JSON validated client-side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_scene: Option<StreamUiScene>,
    /// Human-facing status whisper for rich surfaces (Home default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_message: Option<String>,
    /// Engine/TUI telemetry — shown only when the operator opts into engine details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug_message: Option<String>,
    /// Agent Browser CAPTCHA / verification handoff session id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_session_id: Option<String>,
    /// URL the client should load in Agent Browser WebView.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_challenge_url: Option<String>,
    /// Per-layer context budget estimate (chars/4 heuristic) for operator telemetry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<ContextUsageReport>,
    /// External ACP agent permission pause — resolve via `/v1/agents/permission-requests/{id}/approve|deny`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_options: Option<Vec<AgentPermissionOption>>,
    /// Bound Medousa chat session for agent-runtime streams (`turn_id` holds agent_session_id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    /// External runtime kind when streaming an ACP session (`cursor` / `codex` / `hermes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_runtime: Option<String>,
    /// Trusted secret-entry handoff. Metadata only; the value never enters a
    /// stream frame or transcript payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_provider_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_credential_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_allowed_hosts: Option<Vec<String>>,
}

/// One slice of the prompt/context budget (Cursor-style context usage UI).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ContextUsageLayer {
    /// Stable machine id, e.g. `system_prompt`, `tool_definitions`.
    pub id: String,
    /// Human label for UI.
    pub label: String,
    pub chars: u32,
    pub tokens_estimate: u32,
}

/// Turn-start context composition sent once per interactive turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ContextUsageReport {
    /// Derived from the same compiled request and authoritative work state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hud: Option<crate::context_hud::UserContextProjection>,
    pub layers: Vec<ContextUsageLayer>,
    pub total_tokens_estimate: u32,
    pub total_chars: u32,
    /// Model context window when known from capability registry / route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_limit_tokens: Option<u32>,
    pub tool_count: u32,
    /// `chars / 4` — documented estimator; not tokenizer-exact.
    pub estimator: String,
}

/// One redacted key/value from a tool's arguments, for chat-adjacent tool evidence.
/// Values are truncated at the emit site; `truncated` tells the UI to say so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ToolInputParam {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StreamToolArtifactRef {
    pub role: String,
    pub content_type: String,
    pub byte_size: usize,
    pub hash64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Liquid UI scene channel payload — a batch of model-authored scene ops for
/// one turn. `ops` are forwarded verbatim as opaque JSON (the client decodes and
/// validates them into typed `SceneOp`s); the daemon never inspects their shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StreamUiScene {
    /// Owning turn id (stamped by the stream event builder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Scene surface id; the client defaults to `chat:{turn_id}` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<String>,
    /// Owning `plan_layout` revision for ordering (informational).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<i64>,
    /// Ordered scene operations, opaque JSON validated client-side.
    #[cfg_attr(feature = "json-schema", schemars(with = "Vec<serde_json::Value>"))]
    pub ops: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StreamUiArtifact {
    pub artifact_id: String,
    pub mime: String,
    pub label: String,
    pub presentation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactFetchRequest {
    pub session_id: String,
    pub artifact_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactFetchResponse {
    pub artifact_id: String,
    pub mime: String,
    pub label: String,
    pub body: String,
    pub byte_size: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactListUiRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default = "default_artifact_list_limit")]
    pub limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

fn default_artifact_list_limit() -> usize {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactSummary {
    pub artifact_id: String,
    pub session_id: String,
    pub label: String,
    pub presentation: Option<String>,
    pub byte_size: usize,
    pub stored_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes_artifact_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactListUiResponse {
    pub artifacts: Vec<ArtifactSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactWriteRequest {
    pub session_id: String,
    pub artifact_id: String,
    pub title: String,
    pub html: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_match_hash64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactWriteResponse {
    pub artifact_id: String,
    pub supersedes_artifact_id: String,
    pub hash64: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactDeleteRequest {
    pub session_id: String,
    pub artifact_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactDeleteResponse {
    pub deleted_artifact_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactRetentionSettingsResponse {
    pub enabled: bool,
    pub max_age_days: i64,
    pub max_per_session: usize,
    pub recurring_id: String,
    pub cron_expr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ArtifactRetentionStatusResponse {
    pub settings: ArtifactRetentionSettingsResponse,
    pub scheduled: bool,
    pub enabled: bool,
    pub next_run_at_utc: Option<DateTime<Utc>>,
    pub last_run_at_utc: Option<DateTime<Utc>>,
    pub last_run_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct UpdateArtifactRetentionRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub max_age_days: Option<i64>,
    #[serde(default)]
    pub max_per_session: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct UpdateArtifactRetentionResponse {
    pub settings: ArtifactRetentionSettingsResponse,
    pub next_run_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StorageGovernorSettingsResponse {
    pub enabled: bool,
    pub repository_cache_max_bytes: u64,
    pub global_cache_max_bytes: u64,
    pub free_disk_floor_bytes: u64,
    pub min_inactive_age_hours: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StorageCategoryUsageResponse {
    pub physical_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ForgeCacheUsageResponse {
    pub repository_key: String,
    pub physical_bytes: u64,
    pub file_count: u64,
    pub last_used_unix_seconds: u64,
    pub protected: bool,
    pub protection_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StorageUsageReportResponse {
    pub settings: StorageGovernorSettingsResponse,
    pub data_root: String,
    pub available_disk_bytes: Option<u64>,
    pub total_managed_bytes: u64,
    pub forge_metadata: StorageCategoryUsageResponse,
    pub forge_worktrees: StorageCategoryUsageResponse,
    pub build_caches: StorageCategoryUsageResponse,
    pub detamu: StorageCategoryUsageResponse,
    pub artifacts: StorageCategoryUsageResponse,
    pub coder_evidence: StorageCategoryUsageResponse,
    pub forge_caches: Vec<ForgeCacheUsageResponse>,
    pub scan_warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StorageEvictionActionResponse {
    pub repository_key: String,
    pub physical_bytes: u64,
    pub reason: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StorageMaintenanceReportResponse {
    pub enabled: bool,
    pub dry_run: bool,
    pub before: StorageUsageReportResponse,
    pub after: StorageUsageReportResponse,
    pub selected_bytes: u64,
    pub reclaimed_bytes: u64,
    pub actions: Vec<StorageEvictionActionResponse>,
    pub pressure_remaining: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct StorageMaintenanceRequest {
    #[serde(default = "default_storage_maintenance_dry_run")]
    pub dry_run: bool,
}

fn default_storage_maintenance_dry_run() -> bool {
    true
}

// ── Ingester types ────────────────────────────────────────────────────────────

/// Optional attachment forwarded by a channel adapter.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IngestAttachment {
    pub kind: String,
    pub content: String,
}

/// Request from any channel adapter to the centralized ingester.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IngestRequest {
    /// Channel type identifier, e.g. "telegram", "discord", "cli"
    pub channel: String,
    /// User identifier within the channel, e.g. "telegram:user:12345"
    pub user_id: String,
    /// Channel/chat/conversation identifier, e.g. "telegram:chat:67890"
    pub channel_id: String,
    /// The text content of the message (command or prompt)
    pub text: String,
    /// Stable provider message identifier for this inbound message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<String>,
    /// Optional attachment payloads merged into ask prompts
    #[serde(default)]
    pub attachments: Vec<IngestAttachment>,
}

/// Response from the centralized ingester.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct IngestResponse {
    /// The resolved or created session_id for this channel+user pair
    pub session_id: String,
    /// If a job was enqueued, its id (for polling/streaming)
    pub job_id: Option<String>,
    /// Immediate text reply (help text, confirmation, error message)
    pub reply: String,
    /// Whether this is a brand-new session (first message or after /new)
    pub is_new_session: bool,
    /// SSE stream id when a job-backed ask is processing
    #[serde(default)]
    pub stream_id: Option<String>,
    /// Absolute URL for SSE stream consumption by adapters
    #[serde(default)]
    pub stream_url: Option<String>,
    /// Whether the stream endpoint is ready for subscription
    #[serde(default)]
    pub stream_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DeliverPollResponse {
    pub job_id: String,
    /// pending | delivered | failed | not_registered
    pub status: String,
    pub delivered_at_utc: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DeliveryHealthResponse {
    pub endpoint_id: String,
    pub endpoint_seeded: bool,
    pub endpoint_target: String,
    pub deliver_webhook_auth_configured: bool,
    pub pending_job_deliveries: usize,
    pub last_delivery_at_utc: Option<DateTime<Utc>>,
    pub last_delivery_latency_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ContinuationStatusResponse {
    pub pending_count: usize,
    pub consumed_count: usize,
    pub resumed_count: usize,
    pub dead_letter_pending_count: usize,
    pub total_count: usize,
    pub last_resume_at_utc: Option<DateTime<Utc>>,
    pub last_resume_child_job_id: Option<String>,
    pub last_resume_turn_correlation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnContinuationLineageEntry {
    pub child_job_id: String,
    pub turn_correlation_id: String,
    pub session_id: String,
    pub tool_name: String,
    pub job_type: String,
    pub await_mode: String,
    pub status: String,
    pub turn_finished: bool,
    pub turn_outcome: Option<String>,
    pub child_was_dead_letter: bool,
    pub created_at_utc: DateTime<Utc>,
    pub updated_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnContinuationLineageResponse {
    pub turn_correlation_id: String,
    pub records: Vec<TurnContinuationLineageEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ReplayAndResumeResponse {
    pub job_id: String,
    pub replayed: bool,
    pub job_succeeded: bool,
    pub agent_turn_resumed: bool,
    pub message: String,
}

// ── Turn budget requests (tool-round extensions) ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnBudgetRequestListQuery {
    pub limit: Option<usize>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnBudgetRequestRecord {
    pub request_id: String,
    pub turn_correlation_id: Option<String>,
    pub stream_turn_id: u64,
    pub session_id: String,
    pub channel: Option<String>,
    pub rounds_executed: usize,
    pub max_tool_rounds: usize,
    pub requested_rounds: usize,
    pub granted_rounds: Option<usize>,
    pub reason: String,
    pub progress_summary: Option<String>,
    pub status: String,
    pub resolved_by: Option<String>,
    pub created_at_utc: DateTime<Utc>,
    pub updated_at_utc: DateTime<Utc>,
    pub resolved_at_utc: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnBudgetRequestListResponse {
    pub requests: Vec<TurnBudgetRequestRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnBudgetApproveRequest {
    pub extra_rounds: Option<usize>,
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnBudgetDenyRequest {
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct TurnBudgetRequestResponse {
    pub request: TurnBudgetRequestRecord,
    pub message: String,
}

// ── Workspace (Medousa Home — Phase W1) ─────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkBoardColumn {
    Backlog,
    InFlight,
    WrappingUp,
    Done,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkCardId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkCard {
    pub id: WorkCardId,
    pub column: WorkBoardColumn,
    pub title: String,
    pub status_label: String,
    pub created_at_utc: DateTime<Utc>,
    pub updated_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkCardKind {
    StasisJob,
    TurnWorker,
    InteractiveTurn,
    AskJob,
    RecurringTick,
    TurnBudgetRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkCardAssociations {
    #[serde(default)]
    pub vault_paths: Vec<String>,
    #[serde(default)]
    pub artifact_ids: Vec<String>,
    #[serde(default)]
    pub locus_node_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkCardDetail {
    /// Full persisted worker text, attached only on explicit detail reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_transcript: Option<WorkerTranscriptDetail>,
    pub card: WorkCard,
    pub kind: WorkCardKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manuscript_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_ack: Option<String>,
    #[serde(default)]
    pub wrapping_up_reasons: Vec<String>,
    pub terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_line: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_names: Option<Vec<String>>,
    #[serde(default)]
    pub associations: WorkCardAssociations,
    /// Live worker tool runs, correlated start-to-finish by `run_id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_tool_activity: Vec<WorkerToolActivityDto>,
    /// Rolling worker reasoning transcript (joined chunks, capped tail).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub live_thinking: String,
    /// Rolling worker assistant output preview (joined chunks, capped tail).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub live_output: String,
    /// First/last reasoning chunk, so chat can render "Thought for Ns".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_finished_at: Option<DateTime<Utc>>,
    /// Live status line (e.g. "Running tool X", "Thinking…", "Synthesizing…").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_status_line: Option<String>,
    /// Worker model/provider whisper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Stable runtime identity that actually executed this worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_runtime_id: Option<String>,
}

/// Persisted worker reading view. Tool/reasoning fields on the enclosing detail
/// are retained rolling evidence, not a claim of an exhaustive transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkerTranscriptDetail {
    pub work_id: String,
    pub session_id: String,
    pub parent_runtime_id: String,
    pub execution_runtime_id: String,
    pub task_prompt: String,
    pub result_text: Option<String>,
    pub steer_messages: Vec<WorkerTranscriptSteerMessage>,
    pub retention_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkerTranscriptSteerMessage {
    pub text: String,
    pub at: DateTime<Utc>,
}

/// One worker tool run, shaped to match the host's `ToolRun` turn part so both
/// render through the same chat evidence component.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkerToolActivityDto {
    #[serde(default)]
    pub run_id: String,
    pub name: String,
    #[serde(default)]
    pub round: usize,
    /// running | succeeded | failed
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_params: Vec<ToolInputParam>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_summary: Option<String>,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceEventKind {
    JobEnqueued,
    JobStarted,
    JobSucceeded,
    JobFailed,
    WorkDelegated,
    WorkCompleted,
    WorkWrappingUp,
    WorkUnblocked,
    TurnAccepted,
    TurnCompleted,
    AgentReplied,
    VaultNoteCreated,
    VaultNoteUpdated,
    IdentityRemembered,
    LocusBridgeWritten,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceEventActor {
    System,
    Agent,
    Operator,
    Scheduler,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceEventRef {
    pub ref_type: String,
    pub ref_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceEvent {
    pub id: String,
    pub timestamp_utc: DateTime<Utc>,
    pub kind: WorkspaceEventKind,
    pub actor: WorkspaceEventActor,
    pub summary: String,
    #[serde(default)]
    pub refs: Vec<WorkspaceEventRef>,
    /// Operator-facing task label (full prompt when user_ack is a slug).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_line: Option<String>,
    /// Secondary context: intent, tools, wrapping-up reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_line: Option<String>,
    /// Worker intent or job family at emit time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    /// Tools invoked on the work card when the event was emitted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceSnapshot {
    pub workspace_revision: u64,
    pub server_time_utc: DateTime<Utc>,
    pub cards: Vec<WorkCard>,
    pub counts_by_column: std::collections::HashMap<String, u32>,
    pub feed_tail: Vec<WorkspaceEvent>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceCardsQuery {
    pub session_id: Option<String>,
    pub column: Option<String>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub include_terminal: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceCardsResponse {
    pub workspace_revision: u64,
    pub cards: Vec<WorkCard>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceFeedQuery {
    pub since_id: Option<String>,
    pub since_revision: Option<u64>,
    pub limit: Option<usize>,
    pub card_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceFeedResponse {
    pub workspace_revision: u64,
    pub events: Vec<WorkspaceEvent>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceSnapshotQuery {
    pub since_revision: Option<u64>,
    pub feed_tail_limit: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceStreamQuery {
    pub since_revision: Option<u64>,
    pub session_id: Option<String>,
    pub feed_tail_limit: Option<usize>,
}

/// User-visible notification categories emitted by the daemon. Delivery
/// transports must not infer policy from workspace columns or raw tool events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HomeNotificationKind {
    FatalTurn,
    TurnUpdate,
    NeedsInput,
    ScheduledDelivery,
}

/// One logical alert shared by the local-notification and APNs transports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct HomeNotificationIntent {
    pub notification_id: String,
    pub kind: HomeNotificationKind,
    pub subject_id: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub emitted_at_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceStreamEvent {
    pub workspace_revision: u64,
    pub stream_event_type: String,
    pub emitted_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<WorkCard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_event: Option<WorkspaceEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<std::collections::HashMap<String, u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<WorkspaceSnapshot>,
    /// Live subagent progress rides along with `card_upserted` for turn-worker
    /// cards so chat can tick without a detail round trip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_progress: Option<WorkerProgressDto>,
    /// Canonical daemon-authored notification intent. Clients present this
    /// fact; they do not re-classify cards or turn events themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<HomeNotificationIntent>,
}

/// Streaming slice of a worker's live transcript — the `live_*` fields of
/// `WorkCardDetail`, pushed instead of polled.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkerProgressDto {
    pub work_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Stable runtime identity that actually executes this worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_runtime_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_tool_activity: Vec<WorkerToolActivityDto>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub live_thinking: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub live_output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_status_line: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_excerpt: Option<String>,
    pub terminal: bool,
    pub column: WorkBoardColumn,
}

/// Frozen workspace HTTP contract version (Phase W3 gate).
pub const WORKSPACE_API_VERSION: &str = "workspace-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceLinkVaultRequest {
    pub vault_path: String,
}

// ── Vault (Medousa Home — Phase V0) ───────────────────────────────────────────

/// Frozen vault HTTP contract version (Phase V0 gate).
pub const VAULT_API_VERSION: &str = "vault-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultNote {
    pub path: String,
    pub title: String,
    pub byte_size: usize,
    pub content_hash: String,
    pub modified_at_utc: DateTime<Utc>,
    pub created_at_utc: DateTime<Utc>,
    pub tags: Vec<String>,
    pub wikilinks_out: Vec<String>,
    pub backlinks: Vec<String>,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultNoteSummary {
    pub path: String,
    pub title: String,
    pub modified_at_utc: DateTime<Utc>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultNotesListResponse {
    pub notes: Vec<VaultNoteSummary>,
    /// Opaque vault generation for this page (H07.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_generation: Option<u64>,
    /// Opaque cursor for the next page; absent when complete or v1 adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// When true, this page is a bounded adapter and must not be treated as complete.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Client must drop its cache and restart listing from the head.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset_required: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultNotesQuery {
    pub prefix: Option<String>,
    pub limit: Option<usize>,
    /// Comma-separated semantic tags (match-all).
    pub tags: Option<String>,
    /// Tag prefix filter (e.g. `profile:`).
    pub tag_prefix: Option<String>,
    /// Opaque pagination cursor bound to root/filter/generation.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Minimum acceptable vault generation; stale cursors return reset_required.
    #[serde(default)]
    pub generation: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultNoteContentResponse {
    pub note: VaultNote,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultWriteRequest {
    #[serde(default)]
    pub path: Option<String>,
    pub content: String,
    /// Chat session id for workshop linking tags (`chat:…`, `session`, `profile:…`).
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub semantic_tags: Option<Vec<String>>,
    /// Merge default workshop + vault tags on write (default true).
    #[serde(default = "default_auto_workshop_tags")]
    pub auto_workshop_tags: bool,
}

fn default_auto_workshop_tags() -> bool {
    true
}

impl Default for VaultWriteRequest {
    fn default() -> Self {
        Self {
            path: None,
            content: String::new(),
            session_id: None,
            semantic_tags: None,
            auto_workshop_tags: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultMoveRequest {
    /// Stable daemon vault identity, not the mutable active-root selection.
    pub root_id: String,
    pub from_path: String,
    pub to_path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultPutQuery {
    pub session_id: Option<String>,
    #[serde(default)]
    pub auto_workshop_tags: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultWriteResponse {
    pub note: VaultNote,
    pub created: bool,
    /// Body actually persisted (after semantic-tag rewrite). Clients use this
    /// to stay aligned with disk instead of assuming the request body was stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_version: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultChangesQuery {
    pub since_generation: Option<u64>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultChangeEntry {
    pub path: String,
    pub kind: String,
    pub note_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultChangesResponse {
    pub vault_generation: u64,
    pub changes: Vec<VaultChangeEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Client must refetch a full snapshot when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultDeleteResponse {
    pub path: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultTrashEntry {
    pub path: String,
    pub trashed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultTrashListResponse {
    pub entries: Vec<VaultTrashEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultTrashRestoreRequest {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultTrashRestoreResponse {
    pub path: String,
    pub restored: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultSearchHit {
    pub note: VaultNoteSummary,
    pub score: f32,
    pub matched_terms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultSearchResponse {
    /// Explicit catalog root; absent for the active-root full-text search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    pub query: String,
    pub hits: Vec<VaultSearchHit>,
    /// True when the search index is rebuilding / not yet warm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indexing: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultSearchQuery {
    /// Search a configured root without changing the active editing vault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    pub q: Option<String>,
    pub limit: Option<usize>,
    /// Comma-separated semantic tags (match-all).
    pub tags: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultTagsQuery {
    pub prefix: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultTagsListResponse {
    pub tags: Vec<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultRootView {
    pub id: String,
    pub label: String,
    pub path: String,
    pub is_default: bool,
    pub active: bool,
    /// True when `{path}/.obsidian` exists (co-located Obsidian vault).
    #[serde(default)]
    pub is_obsidian: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultRootsResponse {
    pub active_root_id: String,
    pub roots: Vec<VaultRootView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultSetActiveRootRequest {
    pub root_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultAddRootRequest {
    pub label: String,
    pub path: String,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultBacklinksQuery {
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct VaultBacklinksResponse {
    pub path: String,
    pub backlinks: Vec<String>,
}

/// Binary vault asset for remote preview (base64 over JSON transport).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VaultFileContentResponse {
    pub path: String,
    pub content_type: String,
    pub base64: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceCardActionResponse {
    pub workspace_revision: u64,
    pub card_id: String,
    pub action: String,
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replayed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_succeeded: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub associations: Option<WorkCardAssociations>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct WorkspaceRebuildResponse {
    pub workspace_revision: u64,
    pub card_count: usize,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptCatalogQuery {
    pub prefix: Option<String>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub skills_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptScriptEntry {
    pub relative_path: String,
    pub risk_class: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptCatalogEntry {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub scope: String,
    pub path: String,
    pub has_scripts: bool,
    #[serde(default)]
    pub scripts: Vec<ManuscriptScriptEntry>,
    pub openshell_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptCatalogResponse {
    pub count: usize,
    pub manuscripts: Vec<ManuscriptCatalogEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptScheduledToolEntry {
    pub tool: String,
    pub allowed_on_schedule: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptOpenshellSummary {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_from: Option<String>,
    pub allow_scheduled: bool,
    pub default_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptDetailResponse {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub scope: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_appendix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_template: Option<String>,
    pub tools_allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_execution_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_on_complete: Option<String>,
    pub openshell: ManuscriptOpenshellSummary,
    pub has_scripts: bool,
    #[serde(default)]
    pub scripts: Vec<ManuscriptScriptEntry>,
    pub scheduled_tools: Vec<ManuscriptScheduledToolEntry>,
    pub schedule_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_validation_error: Option<String>,
    pub palette_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateManuscriptRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    /// Optional seed for `spec.prompts.task_template`.
    #[serde(default)]
    pub template: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct UpdateManuscriptRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub clear_description: Option<bool>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub clear_display_name: Option<bool>,
    #[serde(default)]
    pub voice_appendix: Option<String>,
    #[serde(default)]
    pub clear_voice_appendix: Option<bool>,
    #[serde(default)]
    pub task_template: Option<String>,
    #[serde(default)]
    pub clear_task_template: Option<bool>,
    #[serde(default)]
    pub tools_allow: Option<Vec<String>>,
    #[serde(default)]
    pub schedule_cron: Option<String>,
    #[serde(default)]
    pub clear_schedule_cron: Option<bool>,
    #[serde(default)]
    pub schedule_execution_mode: Option<String>,
    #[serde(default)]
    pub delivery_mode: Option<String>,
    #[serde(default)]
    pub delivery_on_complete: Option<String>,
    #[serde(default)]
    pub openshell_allow_scheduled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptImportRequest {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptImportResultEntry {
    pub id: String,
    pub name: String,
    pub yaml_path: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ManuscriptImportResponse {
    pub count: usize,
    pub imported: Vec<ManuscriptImportResultEntry>,
}

// ── Locus / STTP (read-only context view) ─────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct LocusNodeSummary {
    pub sync_key: String,
    pub session_id: String,
    pub tier: String,
    pub timestamp: DateTime<Utc>,
    pub context_summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_tags: Option<Vec<String>>,
    pub psi: f64,
    pub rho: f64,
    pub kappa: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_avec: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_avec: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct LocusNodesListResponse {
    pub retrieved: usize,
    pub nodes: Vec<LocusNodeSummary>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct LocusNodesQuery {
    pub session_id: Option<String>,
    pub limit: Option<usize>,
    pub q: Option<String>,
    /// Comma-separated or single indexed tag(s) — match-all when multiple.
    pub tags: Option<String>,
    /// Prefix filter on indexed tag vocabulary (e.g. `profile:`).
    pub tag_prefix: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct LocusTagsQuery {
    pub session_id: Option<String>,
    pub prefix: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct LocusTagsListResponse {
    pub tenant_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    pub tags: Vec<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct LocusNodeDetailResponse {
    pub node: LocusNodeSummary,
    pub raw: String,
}

/// Display alarm relative to event start (VALARM projection).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarAlarm {
    /// Minutes before `dtstart` when the alert should fire (e.g. 30, 1440).
    pub trigger_minutes_before: i32,
    /// RFC 5545 ACTION — currently always `display`.
    #[serde(default = "default_calendar_alarm_action")]
    pub action: String,
}

fn default_calendar_alarm_action() -> String {
    "display".to_string()
}

/// Personal calendar event (RFC 5545 VEVENT projection).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarEvent {
    pub uid: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub dtstart: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dtend: Option<DateTime<Utc>>,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rrule: Option<String>,
    pub calendar_path: String,
    /// For expanded recurrence instances: original master UID (same as uid when not expanded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_id: Option<DateTime<Utc>>,
    /// Optional vault-relative markdown note linked to this event (`X-MEDOUSA-NOTE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_path: Option<String>,
    /// VALARM display triggers before start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alarms: Vec<CalendarAlarm>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarListQuery {
    /// Inclusive range start (RFC3339).
    pub from: Option<DateTime<Utc>>,
    /// Exclusive range end (RFC3339).
    pub to: Option<DateTime<Utc>>,
    /// Vault-relative `.ics` path (default: `calendar/personal.ics`).
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarListResponse {
    pub calendar_path: String,
    pub events: Vec<CalendarEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarWriteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub dtstart: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dtend: Option<DateTime<Utc>>,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rrule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar_path: Option<String>,
    /// Optional vault-relative markdown note (`X-MEDOUSA-NOTE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_path: Option<String>,
    /// Replace VALARM set on write (omit/empty clears).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alarms: Vec<CalendarAlarm>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarWriteResponse {
    pub event: CalendarEvent,
    pub created: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarDeleteResponse {
    pub uid: String,
    pub deleted: bool,
    pub calendar_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarImportRequest {
    /// Raw RFC 5545 text.
    pub ics: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarImportResponse {
    pub calendar_path: String,
    pub imported: usize,
    pub updated: usize,
    /// Non-event components (and other non-fatal skips) that were not imported.
    #[serde(default)]
    pub skipped: usize,
    /// Human-readable skip / fallback notes for the import run.
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarExportQuery {
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CalendarExportResponse {
    pub calendar_path: String,
    pub content_type: String,
    pub ics: String,
}

// --- Hot-swappable agent runtimes (`/v1/agents`) ---

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum AgentRuntimeId {
    Medousa,
    Cursor,
    Codex,
    Hermes,
    Claude,
    Devin,
    Pi,
    #[serde(rename = "muse_code")]
    MuseCode,
    Hades,
}

impl AgentRuntimeId {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Medousa => "medousa",
            Self::Cursor => "cursor",
            Self::Codex => "codex",
            Self::Hermes => "hermes",
            Self::Claude => "claude",
            Self::Devin => "devin",
            Self::Pi => "pi",
            Self::MuseCode => "muse_code",
            Self::Hades => "hades",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "medousa" | "native" => Some(Self::Medousa),
            "cursor" => Some(Self::Cursor),
            "codex" => Some(Self::Codex),
            "hermes" => Some(Self::Hermes),
            "claude" => Some(Self::Claude),
            "devin" => Some(Self::Devin),
            "pi" => Some(Self::Pi),
            "muse_code" => Some(Self::MuseCode),
            "hades" => Some(Self::Hades),
            _ => None,
        }
    }
}

/// Capabilities negotiated with a live external agent. Defaults never claim support.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct AgentRuntimeCapabilities {
    pub resume: bool,
    pub fork: bool,
    pub images: bool,
    pub audio: bool,
    pub terminal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentRuntimeInfo {
    pub runtime: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Native Medousa turns use `/v1/turns` — not `/v1/agents/sessions`.
    #[serde(default)]
    pub uses_native_turns: bool,
    /// Vendor account sign-in: `signed_in` | `signed_out` | `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_status: Option<String>,
    /// Vendor CLI binary present on PATH.
    #[serde(default)]
    pub binary_present: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentRuntimeListResponse {
    pub runtimes: Vec<AgentRuntimeInfo>,
}

// --- Native ChatGPT account connection (`/v1/auth/chatgpt`) ---

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChatGptAuthMethod {
    CodexLegacy,
    // Connections saved before this field existed used registered OAuth.
    #[default]
    Registered,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ChatGptAccountProfile {
    /// Opaque saved connection identifier, also used by the select endpoint.
    pub client_id: String,
    #[serde(default)]
    pub auth_method: ChatGptAuthMethod,
    pub account_id: Option<String>,
    pub email: Option<String>,
    pub connected: bool,
    pub plan_usage_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ChatGptOAuthStatusResponse {
    /// signed_out, connected, refresh_required, reauth_required, or plan_usage_disabled.
    pub status: String,
    pub connected: bool,
    pub account_id: Option<String>,
    pub expires_at_utc: Option<DateTime<Utc>>,
    pub client_id: Option<String>,
    #[serde(default)]
    pub auth_method: Option<ChatGptAuthMethod>,
    pub email: Option<String>,
    pub plan_usage_enabled: bool,
    pub profiles: Vec<ChatGptAccountProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct BeginChatGptOAuthRequest {
    /// Native host's already-bound HTTP loopback listener.
    pub redirect_uri: String,
    #[serde(default)]
    pub client_id: Option<String>,
    /// Native apps recommend codex_legacy. Omission retains the saved method,
    /// or registered for compatibility with existing HTTP clients.
    #[serde(default)]
    pub auth_method: Option<ChatGptAuthMethod>,
    #[serde(default)]
    pub enable_plan_usage: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct BeginChatGptOAuthResponse {
    pub login_id: String,
    /// Native-only: may contain an ID-token hint. Never log or forward to browser JS.
    pub authorization_url: String,
    pub expires_at_utc: DateTime<Utc>,
}

impl std::fmt::Debug for BeginChatGptOAuthResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BeginChatGptOAuthResponse")
            .field("login_id", &self.login_id)
            .field("authorization_url", &"<redacted>")
            .field("expires_at_utc", &self.expires_at_utc)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CompleteChatGptOAuthRequest {
    pub login_id: String,
    /// Native-only callback, containing the one-time code and state.
    pub callback_url: String,
}

impl std::fmt::Debug for CompleteChatGptOAuthRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompleteChatGptOAuthRequest")
            .field("login_id", &self.login_id)
            .field("callback_url", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SelectChatGptAccountRequest {
    pub client_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CompleteChatGptOAuthResponse {
    pub status: String,
    pub first_connection: bool,
    pub connection: ChatGptOAuthStatusResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct DisconnectChatGptOAuthResponse {
    pub disconnected: bool,
    /// Local tokens are cleared even when remote revocation cannot be confirmed.
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct ChatGptModelListResponse {
    /// Account-entitled model slugs, in server order.
    pub models: Vec<String>,
    pub display_names: std::collections::BTreeMap<String, String>,
}

/// Bounded, user-intent-oriented context carried from the permanent Code
/// workspace into an external coding-agent prompt. Paths are relative to the
/// governed Forge worktree; the daemon remains authoritative for the cwd.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CodeIntentContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub containing_symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verification: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateAgentSessionRequest {
    pub session_id: String,
    /// External coding runtime ID (not the native `medousa` runtime).
    pub runtime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<TurnSurfaceContext>,
    /// Optional Forge undertaking binding (`/v1/forge/items/{id}`). When set,
    /// the ACP session runs inside the governed worktree and reports leases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    /// Optional ACP wire `sessionId` to resume (from a prior
    /// `RecoveryDisposition::ResumeSupported`). When omitted but `work_id` is
    /// set, the daemon looks up the latest resume token on that work item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_provider_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_context: Option<CodeIntentContext>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CreateAgentSessionResponse {
    pub agent_session_id: String,
    pub session_id: String,
    pub runtime: String,
    pub phase: String,
    pub stream_url: String,
    pub stream_ready: bool,
    pub accepted_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    /// True when the session was attached via ACP `session/resume` (or load).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed: Option<bool>,
    /// Runtime-advertised ACP session controls. Clients must render these
    /// capability-first rather than assuming every agent supports model or
    /// reasoning selection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_options: Vec<AgentSessionConfigOption>,
    #[serde(default)]
    pub capabilities: AgentRuntimeCapabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSessionConfigChoice {
    pub value: Value,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSessionConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "currentValue")]
    pub current_value: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AgentSessionConfigChoice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SetAgentSessionConfigOptionRequest {
    pub config_id: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SetAgentSessionConfigOptionResponse {
    pub agent_session_id: String,
    pub config_options: Vec<AgentSessionConfigOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSessionPromptRequest {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_context: Option<CodeIntentContext>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSessionPromptResponse {
    pub accepted: bool,
    pub agent_session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct CancelAgentSessionResponse {
    pub cancelled: bool,
    pub agent_session_id: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentPermissionRequestStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

/// An agent's exact permission or selection option; IDs are opaque to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentPermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentPermissionRequestRecord {
    pub request_id: String,
    pub agent_session_id: String,
    pub session_id: String,
    pub runtime: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AgentPermissionOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_option_id: Option<String>,
    pub status: AgentPermissionRequestStatus,
    pub created_at_utc: DateTime<Utc>,
    pub updated_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentPermissionRequestListQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentPermissionRequestListResponse {
    pub requests: Vec<AgentPermissionRequestRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentPermissionResolveRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentPermissionResolveResponse {
    pub request: AgentPermissionRequestRecord,
}

/// Lifecycle for an out-of-transcript secret request. The secret value is
/// deliberately absent from every record and response type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentSecretRequestStatus {
    Pending,
    Provisioning,
    Fulfilled,
    Denied,
    Expired,
}

/// Runtime boundary that receives an approved credential. OpenShell providers
/// persist at the workshop gateway; Grapheme grants stay ephemeral and are
/// exposed to one run only through opaque host capability handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentSecretRequestBackend {
    OpenshellProvider,
    GraphemeRuntime,
}

/// Public metadata for one agent-initiated credential request.
/// Credential material is accepted only by the fulfill endpoint and is never
/// copied into this record, turn events, tool output, or transcript storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSecretRequestRecord {
    pub request_id: String,
    pub turn_id: String,
    pub session_id: String,
    pub provider_type: String,
    pub credential_key: String,
    pub backend: AgentSecretRequestBackend,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
    pub label: String,
    pub reason: String,
    pub status: AgentSecretRequestStatus,
    pub created_at_utc: DateTime<Utc>,
    pub updated_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSecretRequestListQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSecretRequestListResponse {
    pub requests: Vec<AgentSecretRequestRecord>,
}

/// Write-only credential material. Avoid `Debug` and `Clone`: callers should
/// move the value directly into a zeroizing provision operation.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSecretFulfillRequest {
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSecretDenyRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct AgentSecretResolveResponse {
    pub request: AgentSecretRequestRecord,
}

#[cfg(test)]
mod tests {
    use super::SessionDeleteQuery;

    #[test]
    fn session_delete_default_matches_the_wire_default() {
        assert!(SessionDeleteQuery::default().purge_memory);
        let decoded: SessionDeleteQuery = serde_json::from_str("{}").unwrap();
        assert!(decoded.purge_memory);
    }
}
