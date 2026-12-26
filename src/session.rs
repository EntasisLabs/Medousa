use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use medousa_types::authority_id::ProviderId;
use medousa_types::secrets::IntegrationSecretSlot;

pub use medousa_types::session::{ConversationTurn, SessionHistorySummary, TuiDefaults};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiKeyStorageBackend {
    KeychainActive,
    KeychainReady,
    FileFallbackActive,
    FileFallbackReady,
}

pub(crate) fn medousa_data_dir() -> PathBuf {
    crate::paths::medousa_data_dir()
}

fn last_session_path() -> PathBuf {
    medousa_data_dir().join("last_session")
}

pub(crate) fn tui_defaults_path() -> PathBuf {
    medousa_data_dir().join("tui_defaults.json")
}

pub fn detect_tui_api_key_storage_backend() -> ApiKeyStorageBackend {
    if tui_api_key_configured() {
        ApiKeyStorageBackend::KeychainActive
    } else {
        ApiKeyStorageBackend::KeychainReady
    }
}

pub(crate) fn atomic_write(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_path = path.with_extension(format!("tmp-{ts}"));
    std::fs::write(&temp_path, bytes)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path
            .parent()
            .is_some_and(|parent| parent.ends_with("secrets"))
            || path.ends_with("api_key")
            || path.ends_with("discord_bot_token")
            || path.ends_with("telegram_bot_token")
            || path.ends_with("slack_bot_token")
            || path.ends_with("slack_app_token")
            || path.ends_with("surreal_password")
        {
            let _ = std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o600));
        }
    }

    std::fs::rename(temp_path, path)?;
    Ok(())
}

pub fn load_last_session_id() -> Option<String> {
    std::fs::read_to_string(last_session_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn save_last_session_id(session_id: &str) {
    let path = last_session_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, session_id);
}

pub fn load_tui_defaults() -> TuiDefaults {
    let mut defaults = read_tui_defaults(&tui_defaults_path()).unwrap_or_default();
    crate::inference_profiles::normalize_tui_defaults(&mut defaults);
    defaults
}

/// Admission distinguishes a fresh install from damaged or unreadable settings.
pub(crate) fn read_tui_defaults(path: &std::path::Path) -> std::io::Result<TuiDefaults> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(TuiDefaults::default()),
        Err(error) => Err(error),
    }
}

fn surreal_password_secret_path() -> PathBuf {
    medousa_data_dir().join("surreal_password")
}

pub fn load_surreal_password() -> Option<String> {
    crate::integration_connection::load_surreal_password_secret()
}

pub fn save_surreal_password(password: Option<&str>) {
    crate::integration_connection::save_surreal_password_secret(password);
    // Best-effort cleanup of the pre-unification file path.
    if password.map(str::trim).filter(|v| !v.is_empty()).is_none() {
        let _ = std::fs::remove_file(surreal_password_secret_path());
    }
}

pub fn save_tui_defaults(defaults: &TuiDefaults) {
    let path = tui_defaults_path();
    let mut normalized = defaults.clone();
    crate::inference_profiles::normalize_tui_defaults(&mut normalized);
    crate::inference_profiles::sync_top_level_from_main(&mut normalized);
    if let Ok(json) = serde_json::to_string_pretty(&normalized) {
        let _ = atomic_write(&path, json.as_bytes());
    }
}

pub fn load_tui_defaults_value() -> serde_json::Value {
    let path = tui_defaults_path();
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Merge incoming JSON (may include client-only keys) with normalized `TuiDefaults` fields.
pub fn save_tui_defaults_merged(incoming: serde_json::Value) -> Result<TuiDefaults, String> {
    if let Some(preferences) = incoming
        .get("codingRuntime")
        .filter(|value| !value.is_null())
    {
        serde_json::from_value::<medousa_types::coordination::CodingRuntimePreferences>(
            preferences.clone(),
        )
        .map_err(|err| format!("invalid coding runtime preferences: {err}"))?
        .validate()?;
    }
    if !incoming.is_object() {
        return Err("workshop settings must be a JSON object".into());
    }
    let mut typed: TuiDefaults = serde_json::from_value(incoming.clone()).map_err(|_| {
        "invalid workshop settings; the existing settings were preserved".to_owned()
    })?;
    crate::inference_profiles::normalize_tui_defaults(&mut typed);
    crate::inference_profiles::sync_top_level_from_main(&mut typed);

    let mut merged = incoming;
    if let serde_json::Value::Object(ref mut obj) = merged {
        let normalized =
            serde_json::to_value(&typed).map_err(|err| format!("encode defaults: {err}"))?;
        if let serde_json::Value::Object(norm_obj) = normalized {
            for (key, value) in norm_obj {
                obj.insert(key, value);
            }
        }
    }

    let path = tui_defaults_path();
    let json = serde_json::to_string_pretty(&merged)
        .map_err(|err| format!("serialize defaults: {err}"))?;
    atomic_write(&path, json.as_bytes()).map_err(|err| err.to_string())?;
    Ok(typed)
}

pub fn load_tui_api_key() -> Option<String> {
    crate::integration_connection::load_kind_secret("openai", IntegrationSecretSlot::ApiKey)
}

pub fn tui_api_key_configured() -> bool {
    crate::integration_connection::kind_secret_configured(
        "openai",
        IntegrationSecretSlot::ApiKey,
    )
}

// ChatGPT sign-in and local inference never use the legacy workshop API key.
// Avoid opening Keychain for it during startup, catalog refresh or a scheduled run.
fn api_key_provider(provider: &str) -> Option<ProviderId> {
    let provider = ProviderId::parse(&provider.to_ascii_lowercase()).ok()?;
    matches!(
        crate::inference_router::provider_credential_requirement(provider.as_str()),
        crate::inference_router::ProviderCredentialRequirement::ApiKey
    )
    .then_some(provider)
}

/// Per-provider API key (Phase 3). Falls back to legacy workshop key when provider matches main.
pub fn load_provider_api_key(provider: &str) -> Option<String> {
    let provider = api_key_provider(provider)?;

    if let Some(value) = crate::integration_connection::load_provider_secret(provider.as_str()) {
        return Some(value);
    }

    let defaults = load_tui_defaults();
    let main_provider = crate::resolve_llm_provider(defaults.provider.as_deref())
        .trim()
        .to_ascii_lowercase();
    if provider.as_str() == main_provider {
        return load_tui_api_key();
    }

    provider_api_key_from_env(provider.as_str())
}

pub fn provider_api_key_configured(provider: &str) -> bool {
    let Some(provider) = api_key_provider(provider.trim()) else {
        return false;
    };
    if crate::integration_connection::kind_secret_configured(
        provider.as_str(),
        IntegrationSecretSlot::ApiKey,
    ) {
        return true;
    }

    let defaults = load_tui_defaults();
    let main_provider = crate::resolve_llm_provider(defaults.provider.as_deref())
        .trim()
        .to_ascii_lowercase();
    (provider.as_str() == main_provider && tui_api_key_configured())
        || provider_api_key_from_env(provider.as_str()).is_some()
}

pub fn chatgpt_oauth_configured() -> bool {
    crate::integration_connection::kind_secret_configured(
        "chatgpt",
        IntegrationSecretSlot::OauthBundle,
    )
}

pub fn save_provider_api_key(provider: &str, api_key: Option<&str>) {
    let provider = provider.to_ascii_lowercase();
    let Ok(provider) = ProviderId::parse(&provider) else {
        return;
    };
    crate::integration_connection::save_provider_secret(provider.as_str(), api_key);
}

fn provider_api_key_from_env(provider: &str) -> Option<String> {
    let normalized = provider.trim().to_ascii_uppercase().replace('-', "_");
    for key in [
        format!("MEDOUSA_{normalized}_API_KEY"),
        format!("STASIS_{normalized}_API_KEY"),
    ] {
        if let Ok(value) = std::env::var(&key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    let canonical = match provider {
        "openai" => "OPENAI_API_KEY",
        "anthropic" => "ANTHROPIC_API_KEY",
        "google" | "gemini" | "google-gemini" => "GEMINI_API_KEY",
        "groq" => "GROQ_API_KEY",
        "xai" => "XAI_API_KEY",
        "mistral" => "MISTRAL_API_KEY",
        "cohere" => "COHERE_API_KEY",
        "perplexity" => "PERPLEXITY_API_KEY",
        "together" => "TOGETHER_API_KEY",
        "fireworks" => "FIREWORKS_API_KEY",
        "openrouter" => "OPENROUTER_API_KEY",
        "deepseek" => "DEEPSEEK_API_KEY",
        _ => return None,
    };
    std::env::var(canonical)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn save_tui_api_key(api_key: Option<&str>) {
    crate::integration_connection::save_kind_secret(
        "openai",
        IntegrationSecretSlot::ApiKey,
        api_key,
    );
}

pub fn load_discord_bot_token() -> Option<String> {
    crate::integration_connection::load_kind_secret("discord", IntegrationSecretSlot::BotToken)
}

pub fn discord_bot_token_configured() -> bool {
    crate::integration_connection::kind_secret_configured(
        "discord",
        IntegrationSecretSlot::BotToken,
    )
}

pub fn save_discord_bot_token(token: Option<&str>) {
    crate::integration_connection::save_kind_secret(
        "discord",
        IntegrationSecretSlot::BotToken,
        token,
    );
}

pub fn load_telegram_bot_token() -> Option<String> {
    telegram_bot_token_from_env().or_else(|| {
        crate::integration_connection::load_kind_secret(
            "telegram",
            IntegrationSecretSlot::BotToken,
        )
    })
}

fn telegram_bot_token_from_env() -> Option<String> {
    for key in [
        "MEDOUSA_TELEGRAM_BOT_TOKEN",
        "MEDOUSA_TELEGRAM_TOKEN",
        "TELOXIDE_TOKEN",
    ] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn telegram_bot_token_configured() -> bool {
    telegram_bot_token_from_env().is_some()
        || crate::integration_connection::kind_secret_configured(
            "telegram",
            IntegrationSecretSlot::BotToken,
        )
}

pub fn save_telegram_bot_token(token: Option<&str>) {
    crate::integration_connection::save_kind_secret(
        "telegram",
        IntegrationSecretSlot::BotToken,
        token,
    );
}

pub fn load_slack_bot_token() -> Option<String> {
    crate::integration_connection::load_kind_secret("slack", IntegrationSecretSlot::BotToken)
}

pub fn slack_bot_token_configured() -> bool {
    crate::integration_connection::kind_secret_configured(
        "slack",
        IntegrationSecretSlot::BotToken,
    )
}

pub fn save_slack_bot_token(token: Option<&str>) {
    crate::integration_connection::save_kind_secret(
        "slack",
        IntegrationSecretSlot::BotToken,
        token,
    );
}

pub fn load_slack_app_token() -> Option<String> {
    crate::integration_connection::load_kind_secret("slack", IntegrationSecretSlot::AppToken)
}

pub fn slack_app_token_configured() -> bool {
    crate::integration_connection::kind_secret_configured(
        "slack",
        IntegrationSecretSlot::AppToken,
    )
}

pub fn save_slack_app_token(token: Option<&str>) {
    crate::integration_connection::save_kind_secret(
        "slack",
        IntegrationSecretSlot::AppToken,
        token,
    );
}

pub(crate) fn file_load_history(
    files: &crate::session_storage::SessionFileStore,
    session_id: &crate::session_storage::SessionId,
) -> Vec<ConversationTurn> {
    let Ok(bytes) = files.read(session_id) else {
        return Vec::new();
    };
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

/// One-time backfill helper — loads full history per session. Not for list API hot path.
pub(crate) fn file_build_history_summaries_from_files(
    files: &crate::session_storage::SessionFileStore,
    limit: usize,
) -> Vec<SessionHistorySummary> {
    let Ok(entries) = files.list() else {
        return Vec::new();
    };

    let mut sessions = entries
        .into_iter()
        .filter_map(|entry| {
            let session_id = entry.file_stem();
            if crate::session_storage::StorageKey::is_encoded(session_id) {
                return None;
            }
            let session_id = crate::session_storage::SessionId::parse(session_id).ok()?;
            Some((session_id, entry.modified))
        })
        .collect::<Vec<_>>();

    sessions.sort_by_key(|b| std::cmp::Reverse(b.1));

    sessions
        .into_iter()
        .take(limit)
        .map(|(session_id, _)| {
            let turns = file_load_history(files, &session_id);
            let verifications =
                crate::verification_store::list_verifications(session_id.as_str(), usize::MAX);
            let last_timestamp = turns.last().map(|t| t.timestamp);
            let last_verification_timestamp = verifications.first().map(|v| v.created_at_utc);
            let latest_verification =
                crate::verification_store::find_verification(session_id.as_str(), None);
            let last_verification_confidence = latest_verification
                .as_ref()
                .map(|run| run.record.confidence_score);
            let last_verification_coverage = latest_verification
                .as_ref()
                .map(|run| run.report.citation_coverage);
            let last_verification_verified = latest_verification
                .as_ref()
                .map(|run| run.record.is_verified);
            let preview = turns
                .iter()
                .rev()
                .find(|t| !t.content.trim().is_empty())
                .and_then(|t| t.content.lines().next())
                .unwrap_or("(empty session)")
                .chars()
                .take(72)
                .collect::<String>();

            SessionHistorySummary {
                sidebar: None,
                session_id: session_id.to_string(),
                display_name: None,
                turns: turns.len(),
                verification_runs: verifications.len(),
                last_timestamp,
                last_verification_timestamp,
                last_verification_confidence,
                last_verification_coverage,
                last_verification_verified,
                preview,
                catalog: None,
                origin_surface: turns.iter().find_map(|turn| {
                    crate::agent_runtime::host_context::host_context_from_turn(turn)
                        .and_then(|ctx| crate::session_catalog::sticky_origin_surface(&ctx.source))
                }),
                has_code_work: false,
            }
        })
        .collect()
}

// Public API delegating to the configured session store.
pub fn load_history(session_id: &str) -> Vec<ConversationTurn> {
    let Ok(session_id) = crate::session_storage::SessionId::parse(session_id) else {
        return Vec::new();
    };
    crate::session_store::get_session_store().load_history(&session_id)
}

pub fn load_transcript_entries(session_id: &str) -> Vec<medousa_types::session::TranscriptEntry> {
    let Ok(session_id) = crate::session_storage::SessionId::parse(session_id) else {
        return Vec::new();
    };
    crate::session_store::get_session_store().load_transcript_entries(&session_id)
}

pub fn load_transcript_entries_page(
    session_id: &str,
    limit: usize,
    before_entry_seq: Option<u64>,
) -> crate::session_store::TranscriptPage {
    let Ok(session_id) = crate::session_storage::SessionId::parse(session_id) else {
        return crate::session_store::TranscriptPage {
            entries: Vec::new(),
            next_cursor: None,
        };
    };
    crate::session_store::get_session_store().load_transcript_entries_page(
        &session_id,
        limit,
        before_entry_seq,
    )
}

pub async fn append_turn(
    session_id: &str,
    turn: &ConversationTurn,
) -> Result<crate::session_store::CommitReceipt, crate::session_store::StoreError> {
    append_turn_with_scratch(session_id, turn, None).await
}

pub async fn append_turn_with_scratch(
    session_id: &str,
    turn: &ConversationTurn,
    scratch: Option<&medousa_engine::TurnScratchpad>,
) -> Result<crate::session_store::CommitReceipt, crate::session_store::StoreError> {
    try_append_turn_with_scratch(session_id, turn, scratch).await
}

pub async fn try_append_turn_with_scratch(
    session_id: &str,
    turn: &ConversationTurn,
    scratch: Option<&medousa_engine::TurnScratchpad>,
) -> Result<crate::session_store::CommitReceipt, crate::session_store::StoreError> {
    try_append_turn_batch_with_scratch(session_id, &[(turn.clone(), scratch.cloned())]).await
}

pub async fn try_append_turn_batch_with_scratch(
    session_id: &str,
    turns: &[(
        ConversationTurn,
        Option<medousa_engine::TurnScratchpad>,
    )],
) -> Result<crate::session_store::CommitReceipt, crate::session_store::StoreError> {
    let entries = turns
        .iter()
        .map(|(turn, scratch)| (turn.clone(), scratch.clone(), None))
        .collect::<Vec<_>>();
    try_append_transcript_batch_with_scratch(session_id, &entries).await
}

pub async fn try_append_transcript_batch_with_scratch(
    session_id: &str,
    turns: &[(
        ConversationTurn,
        Option<medousa_engine::TurnScratchpad>,
        Option<medousa_types::session::ExecutionRef>,
    )],
) -> Result<crate::session_store::CommitReceipt, crate::session_store::StoreError> {
    let session_id = crate::session_storage::SessionId::parse(session_id)
        .map_err(|error| crate::session_store::StoreError::InvalidInput(error.to_string()))?;
    let _mutation = crate::session_deletion::acquire_mutation(&session_id)
        .map_err(crate::session_store::StoreError::InvalidInput)?;
    let enriched = turns
        .iter()
        .map(|(turn, scratch, caused_by)| {
            crate::session_store::TranscriptAppend::native(
                crate::turn_slice::ensure_turn_slice_summary(turn, scratch.as_ref()),
                caused_by.clone(),
            )
        })
        .collect::<Vec<_>>();
    crate::session_store::get_session_store()
        .append_transcript_batch(&session_id, &enriched)
        .await
}

pub fn list_history_sessions(limit: usize) -> Vec<SessionHistorySummary> {
    list_history_sessions_page(limit, None, None).sessions
}

pub fn list_history_sessions_page(
    limit: usize,
    query: Option<&str>,
    cursor: Option<&str>,
) -> crate::session_catalog::SessionListPage {
    list_history_sessions_page_for_profile(None, limit, query, cursor)
}

/// List sessions for a seat. When `profile_id` is `None`, uses the active workshop profile.
/// In Shared mode, merges single + shared catalogs for that seat.
pub fn list_history_sessions_page_for_profile(
    profile_id: Option<&str>,
    limit: usize,
    query: Option<&str>,
    cursor: Option<&str>,
) -> crate::session_catalog::SessionListPage {
    let limit = limit.max(1);
    let searching = query.is_some() || cursor.is_some();
    let active_profile = profile_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(crate::user_profiles::resolve_workshop_identity_user_id);

    crate::session_catalog::ensure_catalog_populated(limit.max(500));
    crate::session_catalog::ensure_rail_metadata_repaired();

    let mut page = if crate::shared_mode::is_shared_mode() {
        crate::shared_session_catalog::list_merged_sessions_for_profile(
            &active_profile,
            limit,
            query,
            cursor,
        )
    } else {
        crate::session_catalog::list_sessions_page(limit, query, cursor, Some(&active_profile))
    };

    if searching {
        enrich_session_summaries(&mut page.sessions);
        return page;
    }

    if page.sessions.is_empty() && !crate::shared_mode::is_shared_mode() {
        page.sessions = crate::session_catalog::list_sessions(limit);
    }

    if page.sessions.is_empty() && crate::session_store::has_persisted_sessions() {
        page.sessions = crate::session_store::build_backfill_summaries(limit);
    }

    let mut seen: std::collections::HashSet<String> = page
        .sessions
        .iter()
        .map(|item| item.session_id.clone())
        .collect();

    for (session_id, display_name) in crate::session_meta_store::list_session_display_names(limit) {
        if !seen.insert(session_id.clone()) {
            continue;
        }
        if crate::session_catalog::get_summary(&session_id).is_some() {
            continue;
        }
        if crate::shared_session_catalog::get_shared_row(&session_id).is_some() {
            continue;
        }
        crate::session_catalog::ensure_named_session(&session_id, Some(display_name.clone()));
        page.sessions.push(SessionHistorySummary {
            sidebar: None,
            session_id,
            display_name: Some(display_name),
            turns: 0,
            verification_runs: 0,
            last_timestamp: None,
            last_verification_timestamp: None,
            last_verification_confidence: None,
            last_verification_coverage: None,
            last_verification_verified: None,
            preview: "(named session)".to_string(),
            catalog: None,
            origin_surface: None,
            has_code_work: false,
        });
    }

    enrich_session_summaries(&mut page.sessions);
    page.sessions
        .sort_by_key(|b| std::cmp::Reverse(b.last_timestamp));
    page.sessions.truncate(limit);
    page
}

pub fn set_session_display_name(session_id: &str, display_name: &str) -> Result<(), String> {
    let result = crate::session_meta_store::set_session_display_name(session_id, display_name);
    if result.is_ok() {
        if crate::shared_session_catalog::get_shared_row(session_id).is_some() {
            let _ =
                crate::shared_session_catalog::set_shared_display_name(session_id, display_name);
        } else {
            crate::session_catalog::set_display_name(session_id, display_name);
        }
    }
    result
}

pub fn get_session_display_name(session_id: &str) -> Option<String> {
    crate::session_meta_store::get_session_display_name(session_id)
}

pub fn enrich_session_summaries(sessions: &mut [SessionHistorySummary]) {
    let ids: Vec<String> = sessions.iter().map(|s| s.session_id.clone()).collect();
    let names = crate::session_meta_store::load_session_display_names(&ids);
    for session in sessions.iter_mut() {
        if session.display_name.is_none() {
            session.display_name = names.get(&session.session_id).cloned();
        }
    }
}

pub fn session_turn_count(session_id: &str) -> usize {
    crate::session_catalog::turn_count(session_id).unwrap_or_else(|| load_history(session_id).len())
}

/// Resolve `/history <target>`: full id, id prefix, or global display name (unique).
pub fn resolve_history_resume_target(target: &str) -> Option<String> {
    let target = target.trim();
    if target.is_empty() {
        return None;
    }

    if let Some(session_id) = crate::session_meta_store::find_session_id_by_display_name(target) {
        return Some(session_id);
    }

    if crate::session_catalog::get_summary(target).is_some() {
        return Some(target.to_string());
    }
    if !load_history(target).is_empty() {
        return Some(target.to_string());
    }

    if let Some(session_id) = crate::session_catalog::find_unique_session_id_by_prefix(target) {
        return Some(session_id);
    }

    if let Some(session_id) =
        crate::session_catalog::find_unique_session_id_by_display_name_case_insensitive(target)
    {
        return Some(session_id);
    }

    None
}

pub fn format_session_history_label(session_id: &str, display_name: Option<&str>) -> String {
    let id_short: String = session_id.chars().take(8).collect();
    match display_name.filter(|name| !name.trim().is_empty()) {
        Some(name) => format!("{name} ({id_short})"),
        None => format!("{id_short}…"),
    }
}

#[cfg(test)]
mod provider_authority_tests {
    use medousa_types::secrets::DaemonSecretPath;
    use medousa_types::secrets::{ConnectionId, InstallationId, IntegrationSecretSlot};

    use super::*;

    #[test]
    fn oauth_and_local_inference_never_request_legacy_api_keys() {
        for name in ["openai-codex", "OpenAI-Codex", "medousa-local", "ollama"] {
            assert!(api_key_provider(name).is_none());
            assert!(load_provider_api_key(name).is_none());
            assert!(!provider_api_key_configured(name));
        }
        assert_eq!(api_key_provider("OpenAI").unwrap().as_str(), "openai");
    }

    #[test]
    fn provider_secret_paths_are_opaque_and_reject_traversal() {
        let installation = InstallationId::parse("550e8400-e29b-41d4-a716-446655440000").unwrap();
        let connection = ConnectionId::parse("6ba7b810-9dad-11d1-80b4-00c04fd430c8").unwrap();
        let path = DaemonSecretPath::Integration {
            installation_id: installation,
            connection_id: connection,
            slot: IntegrationSecretSlot::ApiKey,
        };
        let key = path.storage_key();
        assert!(key.as_str().starts_with("sk1-"));
        assert!(!key.as_str().contains("openai"));
        assert!(ProviderId::parse("../../outside").is_err());
    }
}
