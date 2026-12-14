//! Durable Bot profiles and their conversation bindings.

use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use chrono::Utc;
use medousa_types::{
    BOT_PROFILE_SCHEMA_VERSION, BotId, BotOpenResponse, BotProfile, BotSessionBinding,
    BotSessionKind, BotWorldBinding, BotWorldBindingKind, CreateBotRequest, DuplicateBotRequest,
    ExternalAgentExecutor, SessionBotResponse, SetBotArchivedRequest, SetSessionBotRequest,
    UpdateBotRequest,
};
use serde::{Deserialize, Serialize};

const MAX_BOTS_PER_PROFILE: usize = 100;
const MAX_DISPLAY_NAME_CHARS: usize = 80;
const MAX_ROLE_DESCRIPTION_CHARS: usize = 500;
const MAX_AVATAR_REF_CHARS: usize = 1_024;
const MAX_MANUSCRIPT_ID_CHARS: usize = 160;
const MAX_ADDITIONAL_MANUSCRIPTS: usize = 8;
const MAX_WORLD_ID_BYTES: usize = 1_024;
const MAX_RUNTIME_ID_BYTES: usize = 256;

static BOT_PROFILE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[derive(Debug, Serialize, Deserialize)]
struct BotProfileFile {
    #[serde(default = "current_schema_version")]
    schema_version: u32,
    #[serde(default)]
    bots: Vec<BotProfile>,
    #[serde(default)]
    bindings: Vec<BotSessionBinding>,
}

impl Default for BotProfileFile {
    fn default() -> Self {
        Self {
            schema_version: BOT_PROFILE_SCHEMA_VERSION,
            bots: Vec::new(),
            bindings: Vec::new(),
        }
    }
}

fn current_schema_version() -> u32 {
    BOT_PROFILE_SCHEMA_VERSION
}

#[derive(Debug, Clone)]
pub struct BotProfileStore {
    path: PathBuf,
}

impl BotProfileStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn daemon_default() -> Self {
        Self::at(crate::paths::medousa_data_dir().join("bot_profiles.json"))
    }

    fn load(&self) -> Result<BotProfileFile, String> {
        let mut file = match fs::read(&self.path) {
            Ok(raw) => serde_json::from_slice::<BotProfileFile>(&raw)
                .map_err(|error| format!("decode Bot profiles: {error}"))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BotProfileFile::default());
            }
            Err(error) => return Err(format!("read Bot profiles: {error}")),
        };
        if file.schema_version == 1 || file.schema_version == 2 {
            file.schema_version = BOT_PROFILE_SCHEMA_VERSION;
            for bot in &mut file.bots {
                bot.schema_version = BOT_PROFILE_SCHEMA_VERSION;
            }
        } else if file.schema_version != BOT_PROFILE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported Bot profile schema version {}",
                file.schema_version
            ));
        }
        Ok(file)
    }

    fn save(&self, file: &BotProfileFile) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create Bot profile directory: {error}"))?;
        }
        let raw = serde_json::to_vec_pretty(file)
            .map_err(|error| format!("encode Bot profiles: {error}"))?;
        crate::session::atomic_write(&self.path, &raw)
            .map_err(|error| format!("write Bot profiles: {error}"))
    }

    pub fn list(&self, owner_profile_id: &str) -> Result<Vec<BotProfile>, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        let _guard = lock_store()?;
        let mut bots = self
            .load()?
            .bots
            .into_iter()
            .filter(|bot| bot.owner_profile_id == owner_profile_id)
            .collect::<Vec<_>>();
        bots.sort_by(|left, right| {
            left.archived
                .cmp(&right.archived)
                .then_with(|| right.updated_at.cmp(&left.updated_at))
                .then_with(|| left.display_name.cmp(&right.display_name))
        });
        Ok(bots)
    }

    pub fn get(&self, owner_profile_id: &str, bot_id: &BotId) -> Result<BotProfile, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        let _guard = lock_store()?;
        let file = self.load()?;
        owned_bot(&file, owner_profile_id, bot_id).cloned()
    }

    /// Resolve an operator's explicit Bot target. IDs and exact names share
    /// one owner-scoped registry; runtime/workshop filters never create Bots.
    pub fn resolve_external(
        &self,
        owner_profile_id: &str,
        bot_name_or_id: Option<&str>,
        runtime: Option<medousa_types::coordination::ExternalPeerRuntime>,
        workshop_id: Option<&str>,
    ) -> Result<BotProfile, String> {
        let selector = bot_name_or_id
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if selector.is_none() && runtime.is_none() {
            return Err("Bot name or external-agent runtime is required".to_string());
        }
        let exact_id = selector.and_then(|value| BotId::parse(value).ok());
        let mut matches = self
            .list(owner_profile_id)?
            .into_iter()
            .filter(|bot| !bot.archived)
            .filter(|bot| {
                bot.external_agent.as_ref().is_some_and(|executor| {
                    runtime.is_none_or(|runtime| executor.runtime == runtime)
                        && workshop_id.is_none_or(|id| executor.home_workshop_id == id)
                })
            })
            .filter(|bot| {
                selector.is_none_or(|value| {
                    if let Some(id) = &exact_id {
                        &bot.bot_id == id
                    } else {
                        bot.display_name.eq_ignore_ascii_case(value)
                    }
                })
            })
            .collect::<Vec<_>>();
        matches.sort_by(|left, right| left.bot_id.as_str().cmp(right.bot_id.as_str()));
        match matches.len() {
            1 => Ok(matches.remove(0)),
            0 => Err("external-agent Bot not found".to_string()),
            _ => Err(format!(
                "ambiguous external-agent Bot; candidates: {}",
                matches
                    .iter()
                    .map(|bot| format!("{} ({})", bot.display_name, bot.bot_id))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    pub fn create(
        &self,
        owner_profile_id: &str,
        primary_session_id: &str,
        mut request: CreateBotRequest,
    ) -> Result<BotOpenResponse, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?.to_string();
        validate_create_request(&mut request)?;
        let primary_session_id = validate_session(primary_session_id)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        ensure_capacity(&file, &owner_profile_id)?;

        let bot_id = new_bot_id()?;
        let now = Utc::now();
        let bot = BotProfile {
            schema_version: BOT_PROFILE_SCHEMA_VERSION,
            memory_scope_id: bot_id.to_string(),
            bot_id: bot_id.clone(),
            owner_profile_id,
            display_name: request.display_name,
            role_description: request.role_description,
            avatar_ref: request.avatar_ref,
            primary_manuscript_id: request.primary_manuscript_id,
            additional_manuscript_ids: request.additional_manuscript_ids,
            default_mode: request.default_mode,
            primary_session_id: Some(primary_session_id.clone()),
            world_binding: request.world_binding,
            external_agent: request.external_agent,
            archived: false,
            revision: 1,
            created_at: now,
            updated_at: now,
        };
        let binding = BotSessionBinding {
            bot_id,
            session_id: primary_session_id,
            kind: BotSessionKind::Primary,
            bot_revision_at_bind: bot.revision,
            created_at: now,
        };
        file.bots.push(bot.clone());
        file.bindings.push(binding.clone());
        self.save(&file)?;
        Ok(BotOpenResponse { bot, binding })
    }

    pub fn update(
        &self,
        owner_profile_id: &str,
        bot_id: &BotId,
        mut request: UpdateBotRequest,
    ) -> Result<BotProfile, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        validate_update_request(&mut request)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        let bot = owned_bot_mut(&mut file, owner_profile_id, bot_id)?;
        require_revision(bot, request.expected_revision)?;
        bot.display_name = request.display_name;
        bot.role_description = request.role_description;
        bot.avatar_ref = request.avatar_ref;
        bot.primary_manuscript_id = request.primary_manuscript_id;
        bot.additional_manuscript_ids = request.additional_manuscript_ids;
        bot.default_mode = request.default_mode;
        if request.clear_world_binding {
            bot.world_binding = None;
        } else if request.world_binding.is_some() {
            bot.world_binding = request.world_binding;
        }
        if request.clear_external_agent {
            bot.external_agent = None;
        } else if request.external_agent.is_some() {
            bot.external_agent = request.external_agent;
        }
        bot.revision = bot.revision.saturating_add(1);
        bot.updated_at = Utc::now();
        let updated = bot.clone();
        self.save(&file)?;
        Ok(updated)
    }

    pub fn set_archived(
        &self,
        owner_profile_id: &str,
        bot_id: &BotId,
        request: SetBotArchivedRequest,
    ) -> Result<BotProfile, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        let bot = owned_bot_mut(&mut file, owner_profile_id, bot_id)?;
        require_revision(bot, request.expected_revision)?;
        if bot.archived != request.archived {
            bot.archived = request.archived;
            bot.revision = bot.revision.saturating_add(1);
            bot.updated_at = Utc::now();
        }
        let updated = bot.clone();
        self.save(&file)?;
        Ok(updated)
    }

    pub fn duplicate(
        &self,
        owner_profile_id: &str,
        source_bot_id: &BotId,
        primary_session_id: &str,
        mut request: DuplicateBotRequest,
    ) -> Result<BotOpenResponse, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?.to_string();
        request.display_name =
            normalize_optional(request.display_name, MAX_DISPLAY_NAME_CHARS, "display_name")?;
        let primary_session_id = validate_session(primary_session_id)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        ensure_capacity(&file, &owner_profile_id)?;
        let source = owned_bot(&file, &owner_profile_id, source_bot_id)?.clone();
        let bot_id = new_bot_id()?;
        let now = Utc::now();
        let bot = BotProfile {
            schema_version: BOT_PROFILE_SCHEMA_VERSION,
            bot_id: bot_id.clone(),
            owner_profile_id,
            display_name: request
                .display_name
                .unwrap_or_else(|| format!("{} copy", source.display_name)),
            role_description: source.role_description,
            avatar_ref: source.avatar_ref,
            primary_manuscript_id: source.primary_manuscript_id,
            additional_manuscript_ids: source.additional_manuscript_ids,
            memory_scope_id: bot_id.to_string(),
            default_mode: source.default_mode,
            primary_session_id: Some(primary_session_id.clone()),
            // A duplicate gets a fresh identity and never silently inherits a
            // durable world authority decision from the source Bot.
            world_binding: None,
            // Duplicating a Bot never duplicates authority to run an external
            // process on another workshop.
            external_agent: None,
            archived: false,
            revision: 1,
            created_at: now,
            updated_at: now,
        };
        let binding = BotSessionBinding {
            bot_id,
            session_id: primary_session_id,
            kind: BotSessionKind::Primary,
            bot_revision_at_bind: bot.revision,
            created_at: now,
        };
        file.bots.push(bot.clone());
        file.bindings.push(binding.clone());
        self.save(&file)?;
        Ok(BotOpenResponse { bot, binding })
    }

    /// Return the primary conversation, creating a replacement when a previous
    /// primary conversation was explicitly unbound or deleted.
    pub fn open(
        &self,
        owner_profile_id: &str,
        bot_id: &BotId,
        replacement_session_id: &str,
    ) -> Result<BotOpenResponse, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        let replacement_session_id = validate_session(replacement_session_id)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        let bot_index = owned_bot_index(&file, owner_profile_id, bot_id)?;
        if file.bots[bot_index].archived {
            return Err("archived Bot must be restored before opening it".to_string());
        }

        if let Some(binding) = file
            .bindings
            .iter()
            .find(|binding| binding.bot_id == *bot_id && binding.kind == BotSessionKind::Primary)
        {
            return Ok(BotOpenResponse {
                bot: file.bots[bot_index].clone(),
                binding: binding.clone(),
            });
        }

        let now = Utc::now();
        let bot = &mut file.bots[bot_index];
        bot.primary_session_id = Some(replacement_session_id.clone());
        bot.revision = bot.revision.saturating_add(1);
        bot.updated_at = now;
        let binding = BotSessionBinding {
            bot_id: bot_id.clone(),
            session_id: replacement_session_id,
            kind: BotSessionKind::Primary,
            bot_revision_at_bind: bot.revision,
            created_at: now,
        };
        let bot = bot.clone();
        file.bindings.push(binding.clone());
        self.save(&file)?;
        Ok(BotOpenResponse { bot, binding })
    }

    pub fn resolve_session(
        &self,
        owner_profile_id: &str,
        session_id: &str,
    ) -> Result<SessionBotResponse, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        let session_id = validate_session(session_id)?;
        let _guard = lock_store()?;
        let file = self.load()?;
        let Some(binding) = file
            .bindings
            .iter()
            .find(|binding| binding.session_id == session_id)
            .cloned()
        else {
            return Ok(SessionBotResponse {
                session_id,
                binding: None,
                bot: None,
            });
        };
        let bot = owned_bot(&file, owner_profile_id, &binding.bot_id)?.clone();
        Ok(SessionBotResponse {
            session_id,
            binding: Some(binding),
            bot: Some(bot),
        })
    }

    pub fn bind_session(
        &self,
        owner_profile_id: &str,
        session_id: &str,
        request: SetSessionBotRequest,
    ) -> Result<SessionBotResponse, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        let session_id = validate_session(session_id)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        let bot_index = owned_bot_index(&file, owner_profile_id, &request.bot_id)?;
        if file.bots[bot_index].archived {
            return Err("cannot bind a conversation to an archived Bot".to_string());
        }
        if let Some(existing) = file
            .bindings
            .iter()
            .find(|binding| binding.session_id == session_id)
        {
            if existing.bot_id == request.bot_id && existing.kind == request.kind {
                return Ok(SessionBotResponse {
                    session_id,
                    binding: Some(existing.clone()),
                    bot: Some(file.bots[bot_index].clone()),
                });
            }
            return Err("conversation is already bound to another Bot".to_string());
        }
        if request.kind == BotSessionKind::Primary
            && file.bindings.iter().any(|binding| {
                binding.bot_id == request.bot_id && binding.kind == BotSessionKind::Primary
            })
        {
            return Err("Bot already has a primary conversation".to_string());
        }

        let now = Utc::now();
        let bot = &mut file.bots[bot_index];
        if request.kind == BotSessionKind::Primary {
            bot.primary_session_id = Some(session_id.clone());
            bot.revision = bot.revision.saturating_add(1);
            bot.updated_at = now;
        }
        let binding = BotSessionBinding {
            bot_id: request.bot_id,
            session_id: session_id.clone(),
            kind: request.kind,
            bot_revision_at_bind: bot.revision,
            created_at: now,
        };
        let bot = bot.clone();
        file.bindings.push(binding.clone());
        self.save(&file)?;
        Ok(SessionBotResponse {
            session_id,
            binding: Some(binding),
            bot: Some(bot),
        })
    }

    pub fn unbind_session(
        &self,
        owner_profile_id: &str,
        session_id: &str,
    ) -> Result<SessionBotResponse, String> {
        let owner_profile_id = validate_owner(owner_profile_id)?;
        let session_id = validate_session(session_id)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        let Some(binding_index) = file
            .bindings
            .iter()
            .position(|binding| binding.session_id == session_id)
        else {
            return Ok(SessionBotResponse {
                session_id,
                binding: None,
                bot: None,
            });
        };
        let binding = file.bindings[binding_index].clone();
        let bot_index = owned_bot_index(&file, owner_profile_id, &binding.bot_id)?;
        file.bindings.remove(binding_index);
        let bot = &mut file.bots[bot_index];
        if binding.kind == BotSessionKind::Primary {
            bot.primary_session_id = None;
            bot.revision = bot.revision.saturating_add(1);
            bot.updated_at = Utc::now();
        }
        let bot = bot.clone();
        self.save(&file)?;
        Ok(SessionBotResponse {
            session_id,
            binding: None,
            bot: Some(bot),
        })
    }

    /// Deletion-surface hook. The session is already authorized by the caller.
    pub fn remove_session_binding(&self, session_id: &str) -> Result<(), String> {
        let session_id = validate_session(session_id)?;
        let _guard = lock_store()?;
        let mut file = self.load()?;
        let Some(binding_index) = file
            .bindings
            .iter()
            .position(|binding| binding.session_id == session_id)
        else {
            return Ok(());
        };
        let binding = file.bindings.remove(binding_index);
        if binding.kind == BotSessionKind::Primary
            && let Some(bot) = file
                .bots
                .iter_mut()
                .find(|bot| bot.bot_id == binding.bot_id)
        {
            bot.primary_session_id = None;
            bot.revision = bot.revision.saturating_add(1);
            bot.updated_at = Utc::now();
        }
        self.save(&file)
    }
}

fn lock_store() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    BOT_PROFILE_LOCK
        .lock()
        .map_err(|_| "Bot profile store lock poisoned".to_string())
}

fn ensure_capacity(file: &BotProfileFile, owner_profile_id: &str) -> Result<(), String> {
    if file
        .bots
        .iter()
        .filter(|bot| bot.owner_profile_id == owner_profile_id)
        .count()
        >= MAX_BOTS_PER_PROFILE
    {
        return Err(format!(
            "Bot profile limit reached ({MAX_BOTS_PER_PROFILE})"
        ));
    }
    Ok(())
}

fn owned_bot<'a>(
    file: &'a BotProfileFile,
    owner_profile_id: &str,
    bot_id: &BotId,
) -> Result<&'a BotProfile, String> {
    file.bots
        .iter()
        .find(|bot| bot.bot_id == *bot_id && bot.owner_profile_id == owner_profile_id)
        .ok_or_else(|| "Bot not found".to_string())
}

fn owned_bot_mut<'a>(
    file: &'a mut BotProfileFile,
    owner_profile_id: &str,
    bot_id: &BotId,
) -> Result<&'a mut BotProfile, String> {
    file.bots
        .iter_mut()
        .find(|bot| bot.bot_id == *bot_id && bot.owner_profile_id == owner_profile_id)
        .ok_or_else(|| "Bot not found".to_string())
}

fn owned_bot_index(
    file: &BotProfileFile,
    owner_profile_id: &str,
    bot_id: &BotId,
) -> Result<usize, String> {
    file.bots
        .iter()
        .position(|bot| bot.bot_id == *bot_id && bot.owner_profile_id == owner_profile_id)
        .ok_or_else(|| "Bot not found".to_string())
}

fn require_revision(bot: &BotProfile, expected_revision: u64) -> Result<(), String> {
    if bot.revision != expected_revision {
        return Err(format!(
            "Bot revision conflict: expected {expected_revision}, current {}",
            bot.revision
        ));
    }
    Ok(())
}

fn validate_owner(owner_profile_id: &str) -> Result<&str, String> {
    let owner_profile_id = owner_profile_id.trim();
    if owner_profile_id.is_empty() {
        return Err("owner profile is required".to_string());
    }
    Ok(owner_profile_id)
}

fn validate_session(session_id: &str) -> Result<String, String> {
    medousa_types::SessionId::parse(session_id)
        .map(|value| value.to_string())
        .map_err(|error| error.to_string())
}

fn validate_create_request(request: &mut CreateBotRequest) -> Result<(), String> {
    request.display_name = normalize_required(
        std::mem::take(&mut request.display_name),
        MAX_DISPLAY_NAME_CHARS,
        "display_name",
    )?;
    request.role_description = normalize_optional(
        request.role_description.take(),
        MAX_ROLE_DESCRIPTION_CHARS,
        "role_description",
    )?;
    request.avatar_ref = normalize_optional(
        request.avatar_ref.take(),
        MAX_AVATAR_REF_CHARS,
        "avatar_ref",
    )?;
    normalize_manuscripts(
        &mut request.primary_manuscript_id,
        &mut request.additional_manuscript_ids,
    )?;
    normalize_world_binding(&mut request.world_binding)?;
    normalize_external_agent(&mut request.external_agent)
}

fn validate_update_request(request: &mut UpdateBotRequest) -> Result<(), String> {
    if request.world_binding.is_some() && request.clear_world_binding {
        return Err("world_binding cannot be set and cleared together".to_string());
    }
    if request.external_agent.is_some() && request.clear_external_agent {
        return Err("external_agent cannot be set and cleared together".to_string());
    }
    request.display_name = normalize_required(
        std::mem::take(&mut request.display_name),
        MAX_DISPLAY_NAME_CHARS,
        "display_name",
    )?;
    request.role_description = normalize_optional(
        request.role_description.take(),
        MAX_ROLE_DESCRIPTION_CHARS,
        "role_description",
    )?;
    request.avatar_ref = normalize_optional(
        request.avatar_ref.take(),
        MAX_AVATAR_REF_CHARS,
        "avatar_ref",
    )?;
    normalize_manuscripts(
        &mut request.primary_manuscript_id,
        &mut request.additional_manuscript_ids,
    )?;
    normalize_world_binding(&mut request.world_binding)?;
    normalize_external_agent(&mut request.external_agent)
}

fn normalize_external_agent(executor: &mut Option<ExternalAgentExecutor>) -> Result<(), String> {
    if executor.as_ref().is_some_and(|executor| {
        executor.runtime == medousa_types::coordination::ExternalPeerRuntime::Medousa
    }) {
        return Err(
            "Medousa Bots use native runtime settings, not an external-agent executor".into(),
        );
    }
    let Some(executor) = executor.as_mut() else {
        return Ok(());
    };
    executor.home_workshop_id = normalize_opaque(
        std::mem::take(&mut executor.home_workshop_id),
        MAX_RUNTIME_ID_BYTES,
        "home_workshop_id",
    )?;
    executor.forge_work_id = normalize_opaque(
        std::mem::take(&mut executor.forge_work_id),
        128,
        "forge_work_id",
    )?;
    medousa_forge::model::WorkId::parse_storage(&executor.forge_work_id)
        .map_err(|_| "forge_work_id is invalid".to_string())?;
    executor.forge_repo_id = normalize_opaque(
        std::mem::take(&mut executor.forge_repo_id),
        128,
        "forge_repo_id",
    )?;
    medousa_forge::model::RepoId::parse_storage(&executor.forge_repo_id)
        .map_err(|_| "forge_repo_id is invalid".to_string())?;
    for (field, values) in [
        ("allowed_tools", &mut executor.allowed_tools),
        ("allowed_capabilities", &mut executor.allowed_capabilities),
    ] {
        if values.len() > 64 {
            return Err(format!("{field} exceeds 64 entries"));
        }
        let mut normalized = Vec::with_capacity(64);
        for value in std::mem::take(values) {
            let value = normalize_opaque(value, 160, field)?;
            if !value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':')
            }) {
                return Err(format!("{field} contains an invalid pin"));
            }
            if normalized.contains(&value) {
                return Err(format!("{field} contains a duplicate"));
            }
            normalized.push(value);
        }
        *values = normalized;
    }
    Ok(())
}

fn normalize_world_binding(binding: &mut Option<BotWorldBinding>) -> Result<(), String> {
    let Some(binding) = binding.as_mut() else {
        return Ok(());
    };
    if binding.kind != BotWorldBindingKind::PersistentBrowser {
        return Err("unsupported Bot world binding kind".to_string());
    }
    binding.world_id = normalize_opaque(
        std::mem::take(&mut binding.world_id),
        MAX_WORLD_ID_BYTES,
        "world_id",
    )?;
    if !binding.world_id.starts_with("world:browser:") {
        return Err("Bot continuity currently requires an isolated browser world".to_string());
    }
    binding.execution_runtime_id = normalize_opaque(
        std::mem::take(&mut binding.execution_runtime_id),
        MAX_RUNTIME_ID_BYTES,
        "execution_runtime_id",
    )?;
    Ok(())
}

fn normalize_opaque(value: String, max_bytes: usize, field: &str) -> Result<String, String> {
    let value = value.trim().to_string();
    if value.is_empty()
        || value.len() > max_bytes
        || !value.bytes().all(|byte| matches!(byte, 0x21..=0x7e))
    {
        return Err(format!("{field} is invalid"));
    }
    Ok(value)
}

fn normalize_manuscripts(primary: &mut String, additional: &mut Vec<String>) -> Result<(), String> {
    *primary = normalize_required(
        std::mem::take(primary),
        MAX_MANUSCRIPT_ID_CHARS,
        "primary_manuscript_id",
    )?;
    if additional.len() > MAX_ADDITIONAL_MANUSCRIPTS {
        return Err(format!(
            "additional_manuscript_ids exceeds {MAX_ADDITIONAL_MANUSCRIPTS} entries"
        ));
    }
    let mut normalized = Vec::with_capacity(MAX_ADDITIONAL_MANUSCRIPTS);
    for value in std::mem::take(additional) {
        let value = normalize_required(value, MAX_MANUSCRIPT_ID_CHARS, "manuscript_id")?;
        if value == *primary {
            return Err("primary manuscript cannot also be additional".to_string());
        }
        if normalized.contains(&value) {
            return Err("additional manuscripts must be unique".to_string());
        }
        normalized.push(value);
    }
    *additional = normalized;
    Ok(())
}

fn normalize_required(value: String, max_chars: usize, field: &str) -> Result<String, String> {
    let value = value.trim().to_string();
    if value.is_empty() {
        return Err(format!("{field} is required"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("{field} exceeds {max_chars} characters"));
    }
    Ok(value)
}

fn normalize_optional(
    value: Option<String>,
    max_chars: usize,
    field: &str,
) -> Result<Option<String>, String> {
    value
        .map(|value| normalize_required(value, max_chars, field))
        .transpose()
}

fn new_bot_id() -> Result<BotId, String> {
    BotId::parse(format!("bot_{}", uuid::Uuid::new_v4().simple()))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(root: &std::path::Path) -> BotProfileStore {
        BotProfileStore::at(root.join("bot_profiles.json"))
    }

    fn create_request(name: &str) -> CreateBotRequest {
        CreateBotRequest {
            display_name: name.to_string(),
            role_description: Some("Explains systems clearly".to_string()),
            avatar_ref: None,
            primary_manuscript_id: "specialist-mentor".to_string(),
            additional_manuscript_ids: vec!["specialist-rust".to_string()],
            default_mode: Some(medousa_types::AgentModeId::Teacher),
            world_binding: None,
            external_agent: None,
        }
    }

    fn world_binding() -> BotWorldBinding {
        BotWorldBinding {
            kind: BotWorldBindingKind::PersistentBrowser,
            world_id: "world:browser:workshop:driver:group".to_string(),
            execution_runtime_id: "runtime-remote".to_string(),
        }
    }

    fn update_request(revision: u64) -> UpdateBotRequest {
        UpdateBotRequest {
            expected_revision: revision,
            display_name: "Ada".to_string(),
            role_description: Some("Explains systems clearly".to_string()),
            avatar_ref: None,
            primary_manuscript_id: "specialist-mentor".to_string(),
            additional_manuscript_ids: vec!["specialist-rust".to_string()],
            default_mode: Some(medousa_types::AgentModeId::Teacher),
            world_binding: None,
            clear_world_binding: false,
            external_agent: None,
            clear_external_agent: false,
        }
    }

    fn codex_executor(workshop: &str) -> ExternalAgentExecutor {
        ExternalAgentExecutor {
            runtime: medousa_types::coordination::ExternalPeerRuntime::Codex,
            home_workshop_id: workshop.to_string(),
            forge_work_id: "work-project".to_string(),
            forge_repo_id: "repo-project".to_string(),
            session_contract: medousa_types::ExternalAgentSessionContract::FreshPerJob,
            allowed_tools: vec!["code".to_string()],
            allowed_capabilities: vec!["forge".to_string()],
        }
    }

    #[test]
    fn every_acp_runtime_can_be_enrolled_without_losing_project_pins() {
        use medousa_types::coordination::ExternalPeerRuntime;
        let root = tempfile::tempdir().unwrap();
        let bots = store(root.path());
        for runtime in [
            ExternalPeerRuntime::Codex,
            ExternalPeerRuntime::Cursor,
            ExternalPeerRuntime::Hermes,
        ] {
            let mut request = create_request(runtime.as_str());
            let mut executor = codex_executor("workshop-mini");
            executor.runtime = runtime;
            request.external_agent = Some(executor.clone());
            let created = bots
                .create(
                    "user:alice",
                    &format!("session-{}", runtime.as_str()),
                    request,
                )
                .unwrap();
            let resolved = bots
                .resolve_external("user:alice", None, Some(runtime), Some("workshop-mini"))
                .unwrap();
            assert_eq!(resolved.bot_id, created.bot.bot_id);
            assert_eq!(resolved.external_agent, Some(executor));
        }
    }

    #[test]
    fn external_bot_resolution_is_scoped_exact_and_never_guesses() {
        let temp = tempfile::tempdir().unwrap();
        let bots = store(temp.path());
        let mut first = create_request("codex-mini");
        first.external_agent = Some(codex_executor("workshop-mini"));
        let first = bots.create("user:alice", "session-first", first).unwrap();
        let mut second = create_request("codex-mini");
        second.external_agent = Some(codex_executor("workshop-prox"));
        let second = bots.create("user:alice", "session-second", second).unwrap();
        assert!(
            bots.resolve_external("user:bob", Some("codex-mini"), None, None)
                .is_err()
        );
        let ambiguous = bots
            .resolve_external("user:alice", Some("codex-mini"), None, None)
            .unwrap_err();
        assert!(ambiguous.contains(first.bot.bot_id.as_str()));
        assert!(ambiguous.contains(second.bot.bot_id.as_str()));
        assert_eq!(
            bots.resolve_external(
                "user:alice",
                None,
                Some(medousa_types::coordination::ExternalPeerRuntime::Codex),
                Some("workshop-mini"),
            )
            .unwrap()
            .bot_id,
            first.bot.bot_id
        );
        assert!(
            bots.resolve_external(
                "user:alice",
                Some("codex-mini"),
                None,
                Some("unpaired-workshop"),
            )
            .is_err()
        );
        let missing_id = "bot_00000000000000000000000000000000";
        let mut alias = create_request(missing_id);
        alias.external_agent = Some(codex_executor("workshop-mini"));
        bots.create("user:alice", "session-alias", alias).unwrap();
        assert!(
            bots.resolve_external("user:alice", Some(missing_id), None, None)
                .is_err()
        );
        assert_eq!(
            bots.resolve_external("user:alice", Some(first.bot.bot_id.as_str()), None, None)
                .unwrap()
                .bot_id,
            first.bot.bot_id
        );
        let copy = bots
            .duplicate(
                "user:alice",
                &first.bot.bot_id,
                "session-copy",
                DuplicateBotRequest::default(),
            )
            .unwrap();
        assert!(copy.bot.external_agent.is_none());
    }

    #[test]
    fn external_executor_is_revisioned_and_does_not_change_on_legacy_update() {
        let temp = tempfile::tempdir().unwrap();
        let bots = store(temp.path());
        let created = bots
            .create("user:alice", "session-external", create_request("Codex"))
            .unwrap();
        let mut set = update_request(created.bot.revision);
        set.external_agent = Some(codex_executor("workshop-mini"));
        let configured = bots.update("user:alice", &created.bot.bot_id, set).unwrap();
        assert_eq!(
            configured.external_agent,
            Some(codex_executor("workshop-mini"))
        );
        let preserved = bots
            .update(
                "user:alice",
                &created.bot.bot_id,
                update_request(configured.revision),
            )
            .unwrap();
        assert_eq!(preserved.external_agent, configured.external_agent);
        let mut invalid = update_request(preserved.revision);
        invalid.external_agent = Some(codex_executor("workshop-mini"));
        invalid.clear_external_agent = true;
        assert!(
            bots.update("user:alice", &created.bot.bot_id, invalid)
                .is_err()
        );
        let mut clear = update_request(preserved.revision);
        clear.clear_external_agent = true;
        assert!(
            bots.update("user:alice", &created.bot.bot_id, clear)
                .unwrap()
                .external_agent
                .is_none()
        );
    }

    #[test]
    fn profiles_and_bindings_are_profile_scoped_and_durable() {
        let temp = tempfile::tempdir().unwrap();
        let bots = store(temp.path());
        let created = bots
            .create("user:alice", "session-alice-bot", create_request("Ada"))
            .unwrap();

        let reloaded = store(temp.path());
        assert_eq!(reloaded.list("user:alice").unwrap().len(), 1);
        assert!(reloaded.list("user:bob").unwrap().is_empty());
        assert!(reloaded.get("user:bob", &created.bot.bot_id).is_err());
        let resolved = reloaded
            .resolve_session("user:alice", "session-alice-bot")
            .unwrap();
        assert_eq!(resolved.bot.unwrap().bot_id, created.bot.bot_id);
    }

    #[test]
    fn duplicate_has_fresh_identity_memory_and_conversation() {
        let temp = tempfile::tempdir().unwrap();
        let bots = store(temp.path());
        let original = bots
            .create("user:alice", "session-original", create_request("Ada"))
            .unwrap();
        let mut request = update_request(original.bot.revision);
        request.world_binding = Some(world_binding());
        let original = bots
            .update("user:alice", &original.bot.bot_id, request)
            .unwrap();
        let duplicate = bots
            .duplicate(
                "user:alice",
                &original.bot_id,
                "session-duplicate",
                DuplicateBotRequest::default(),
            )
            .unwrap();

        assert_ne!(duplicate.bot.bot_id, original.bot_id);
        assert_ne!(duplicate.bot.memory_scope_id, original.memory_scope_id);
        assert_ne!(
            duplicate.bot.primary_session_id,
            original.primary_session_id
        );
        assert_eq!(
            duplicate.bot.primary_manuscript_id,
            original.primary_manuscript_id
        );
        assert!(original.world_binding.is_some());
        assert!(duplicate.bot.world_binding.is_none());
    }

    #[test]
    fn durable_world_binding_is_explicit_revisioned_and_clearable() {
        let temp = tempfile::tempdir().unwrap();
        let bots = store(temp.path());
        let created = bots
            .create("user:alice", "session-original", create_request("Ada"))
            .unwrap();

        let mut set = update_request(created.bot.revision);
        set.world_binding = Some(world_binding());
        let bound = bots.update("user:alice", &created.bot.bot_id, set).unwrap();
        assert_eq!(bound.world_binding, Some(world_binding()));

        let mut clear = update_request(bound.revision);
        clear.clear_world_binding = true;
        let cleared = bots
            .update("user:alice", &created.bot.bot_id, clear)
            .unwrap();
        assert!(cleared.world_binding.is_none());
        assert_eq!(cleared.revision, bound.revision + 1);
    }

    #[test]
    fn legacy_profiles_migrate_without_implicit_external_authority() {
        for version in [1, 2] {
            let temp = tempfile::tempdir().unwrap();
            let bots = store(temp.path());
            bots.create("user:alice", "session-original", create_request("Ada"))
                .unwrap();
            let mut raw: serde_json::Value =
                serde_json::from_slice(&fs::read(&bots.path).unwrap()).unwrap();
            raw["schema_version"] = serde_json::json!(version);
            raw["bots"][0]["schema_version"] = serde_json::json!(version);
            raw["bots"][0]
                .as_object_mut()
                .unwrap()
                .remove("external_agent");
            if version == 1 {
                raw["bots"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("world_binding");
            }
            fs::write(&bots.path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();

            let migrated = bots.list("user:alice").unwrap();
            assert_eq!(migrated[0].schema_version, BOT_PROFILE_SCHEMA_VERSION);
            assert!(migrated[0].world_binding.is_none());
            assert!(migrated[0].external_agent.is_none());
        }
    }

    #[test]
    fn updates_require_the_current_revision() {
        let temp = tempfile::tempdir().unwrap();
        let bots = store(temp.path());
        let created = bots
            .create("user:alice", "session-original", create_request("Ada"))
            .unwrap();
        let mut request = update_request(0);
        request.display_name = "Grace".to_string();
        assert!(
            bots.update("user:alice", &created.bot.bot_id, request)
                .unwrap_err()
                .contains("revision conflict")
        );
    }

    #[test]
    fn archiving_preserves_the_primary_binding() {
        let temp = tempfile::tempdir().unwrap();
        let bots = store(temp.path());
        let created = bots
            .create("user:alice", "session-original", create_request("Ada"))
            .unwrap();
        bots.set_archived(
            "user:alice",
            &created.bot.bot_id,
            SetBotArchivedRequest {
                archived: true,
                expected_revision: 1,
            },
        )
        .unwrap();

        let resolved = bots
            .resolve_session("user:alice", "session-original")
            .unwrap();
        assert!(resolved.bot.unwrap().archived);
        assert_eq!(resolved.binding.unwrap().kind, BotSessionKind::Primary);
    }
}
