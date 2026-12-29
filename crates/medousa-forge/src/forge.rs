//! The Forge facade: the caller-driven lifecycle API. Executors are
//! replaceable callers of the lease API (`begin_attempt` / `heartbeat` /
//! `complete_attempt` / `interrupt_attempt` / `fail_attempt`); Forge owns
//! environments, evidence, review, dispositions, and recovery — it never runs
//! an executor and never resumes a provider.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use sha2::{Digest as _, Sha256};

use crate::catalog::{CatalogPage, ForgeCatalog, SlugReservationJournal};
use crate::compaction;
use crate::error::{ForgeError, Result};

use crate::events::{EventPayload, OperationKind, SideEffect, TransitionEvent};
use crate::execution::ForgeExecutionService;
use crate::git::{CheckpointAuthor, GitEngine};
use crate::model::{
    AcceptedDisposition, ActorKind, ActorRef, Attempt, AttemptId, AttemptState, CaptureRisk,
    ChangeStatus, ChangedFile, ChangesRequested, ChangesRequestedId, CompactEvidenceReceipt,
    CompactEvidenceRetention, Digest, EvidenceId, EvidenceManifest, ExecutionLease,
    ExecutorDescriptor, GitOid, GitWorkTarget, GovernedEnv, IntegrationStrategy, LeaseId,
    MODEL_SCHEMA_VERSION, OperationId, PolicyReport, PolicyViolation, PortableForgeCheckpoint,
    RawEvidenceDisposition, RecoveryDisposition, RepoId, ReviewComment, ReviewCommentId,
    ReviewDecision, ReviewDecisionId, WorkId, WorkItem, WorkPolicy, WorkState, WorkTarget,
    WorkspaceMode, anchor_digest_for, compose_revision_brief,
};
use crate::observation::{SharedWatcherFence, WorkspaceObserver};
use crate::owner::ForgeItemRegistry;
use crate::store::FsWorkStore;

const MAX_COMPACT_EVIDENCE_RECEIPTS: usize = 512;
const MAX_COMPACT_EVIDENCE_OBJECT_BYTES: u64 = 8 * 1024 * 1024;
static ATTACHED_INDEX_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Current folder context for an explicitly requested human shell. This is
/// folder access, not authority to resume an earlier Forge attempt.
#[derive(Debug, serde::Serialize)]
pub struct WorkspaceShellContext {
    pub cwd: PathBuf,
    pub current_branch: Option<String>,
    pub attached_branch: Option<String>,
}

fn compact_evidence_receipts(
    commands: &[u8],
    work_id: &WorkId,
) -> (Vec<CompactEvidenceReceipt>, u64, bool) {
    let mut receipts = Vec::new();
    let mut rejections = 0u64;
    let mut truncated = false;
    for line in String::from_utf8_lossy(commands).lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("kind").and_then(serde_json::Value::as_str)
            != Some("medousa_coder_ephemeral_evidence_receipt")
        {
            continue;
        }
        if receipts.len() >= MAX_COMPACT_EVIDENCE_RECEIPTS {
            rejections = rejections.saturating_add(1);
            truncated = true;
            continue;
        }
        match parse_compact_evidence_receipt(&value, work_id) {
            Some(receipt) => receipts.push(receipt),
            None => rejections = rejections.saturating_add(1),
        }
    }
    (receipts, rejections, truncated)
}

fn parse_compact_evidence_receipt(
    value: &serde_json::Value,
    expected_work_id: &WorkId,
) -> Option<CompactEvidenceReceipt> {
    let schema_version = value.get("schema_version")?.as_u64()?;
    if schema_version != 1 || value.get("work_id")?.as_str()? != expected_work_id.as_str() {
        return None;
    }
    let source_tool = bounded_receipt_text(value.get("source_tool")?.as_str()?, 128)?;
    let source_call_id = match value.get("source_call_id") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(bounded_receipt_text(value.as_str()?, 200)?),
    };
    let digest = value.get("digest")?.as_str()?;
    let hex = digest.strip_prefix("sha256:")?;
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    let reference = value.get("ephemeral_reference")?.as_str()?;
    if reference != format!("coder-evidence:sha256:{hex}") {
        return None;
    }
    let content_type = bounded_receipt_text(value.get("content_type")?.as_str()?, 128)?;
    let logical_bytes = value.get("logical_bytes")?.as_u64()?;
    let physical_bytes = value.get("physical_bytes")?.as_u64()?;
    if logical_bytes > MAX_COMPACT_EVIDENCE_OBJECT_BYTES
        || physical_bytes > MAX_COMPACT_EVIDENCE_OBJECT_BYTES
        || !value.get("redacted")?.as_bool()?
        || value.get("raw_promoted")?.as_bool()?
    {
        return None;
    }
    let retention = match value.get("retention")?.as_str()? {
        "successful_or_reproducible" => CompactEvidenceRetention::SuccessfulOrReproducible,
        "failed_or_non_reproducible" => CompactEvidenceRetention::FailedOrNonReproducible,
        _ => return None,
    };
    Some(CompactEvidenceReceipt {
        schema_version: 1,
        work_id: expected_work_id.as_str().to_owned(),
        source_tool,
        source_call_id,
        digest: digest.to_owned(),
        ephemeral_reference: reference.to_owned(),
        content_type,
        logical_bytes,
        physical_bytes,
        retention,
        expires_at_unix_seconds: value.get("expires_at_unix_seconds")?.as_u64()?,
        redacted: true,
        raw_evidence: RawEvidenceDisposition::EphemeralOnly,
        recorded_at: serde_json::from_value(value.get("recorded_at")?.clone()).ok()?,
    })
}

fn bounded_receipt_text(value: &str, max_chars: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value.chars().count() <= max_chars).then(|| value.to_owned())
}

/// Per-seal options: risk acknowledgment and checkpoint authorship.
#[derive(Debug, Clone, Default)]
pub struct SealOptions {
    /// Acknowledge capture risks (only honored when the item's policy sets
    /// `checkpoint_allow_risky_with_ack`).
    pub ack_risks: bool,
    /// Author attribution for the checkpoint commit (committer is always
    /// Medousa Forge).
    pub author: Option<CheckpointAuthor>,
}

fn file_facts(path: &Path) -> (bool, Option<u64>) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (false, None);
    };
    if !meta.is_file() {
        return (false, None);
    }
    let mut prefix = [0_u8; 8192];
    let is_binary = std::fs::File::open(path)
        .and_then(|mut file| file.read(&mut prefix))
        .map(|read| prefix[..read].contains(&0))
        .unwrap_or(false);
    (is_binary, Some(meta.len()))
}

fn digest_file(path: &Path) -> Result<(Digest, u64)> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes = 0_u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        bytes = bytes.saturating_add(read as u64);
    }
    Ok((Digest::from_hex(format!("{:x}", hasher.finalize())), bytes))
}

pub struct Forge {
    pub(crate) store: FsWorkStore,
    pub(crate) git: GitEngine,
    /// Boot identity stamped into every lease; reconciliation across restarts
    /// keys on this.
    pub(crate) instance_id: String,
    pub(crate) owners: ForgeItemRegistry,
    pub(crate) catalog: ForgeCatalog,
    pub(crate) slugs: SlugReservationJournal,
    pub(crate) observer: WorkspaceObserver,
    pub(crate) watcher_fence: SharedWatcherFence,
    pub(crate) execution: Option<Arc<ForgeExecutionService>>,
}

impl Forge {
    pub fn open(forge_root: impl AsRef<Path>) -> Result<Self> {
        let root = forge_root.as_ref();
        let store = FsWorkStore::open(root)?;
        let git = GitEngine::detect()?;
        let instance_id = format!("boot-{}", LeaseId::new().as_str());
        let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let store_root = Arc::new(
            medousa_store::StoreRoot::open_or_create_nofollow(&canonical)
                .map_err(|err| ForgeError::Store(err.to_string()))?,
        );
        let slugs = SlugReservationJournal::open(Arc::clone(&store_root))?;
        let catalog = ForgeCatalog::open(store_root)?;
        let forge = Self {
            store,
            git,
            instance_id,
            owners: ForgeItemRegistry::new(),
            catalog,
            slugs,
            observer: WorkspaceObserver::default(),
            watcher_fence: SharedWatcherFence::new(),
            execution: None,
        };
        // Catalog rebuild is an unbounded snapshot scan — callers (daemon boot,
        // list fallback) must admit it through ForgeExecutionService rather than
        // running it inline on a Tokio worker during open.
        Ok(forge)
    }

    pub fn attach_execution(&mut self, execution: Arc<ForgeExecutionService>) {
        self.execution = Some(execution);
    }

    pub fn attach_watcher_fence(&mut self, fence: SharedWatcherFence) {
        self.watcher_fence = fence;
    }

    pub fn execution(&self) -> Option<Arc<ForgeExecutionService>> {
        self.execution.clone()
    }

    pub fn catalog(&self) -> &ForgeCatalog {
        &self.catalog
    }

    pub fn observer(&self) -> &WorkspaceObserver {
        &self.observer
    }

    pub fn watcher_fence(&self) -> &SharedWatcherFence {
        &self.watcher_fence
    }

    /// Rebuild the listing catalog from on-disk snapshots. Must run under
    /// [`ForgeExecutionService`] admission when invoked from async contexts.
    pub fn rebuild_catalog_from_snapshots(&self) {
        let mut rebuilt = Vec::new();
        if let Ok(ids) = self.store.list_item_ids() {
            for id in ids {
                if let Ok(Some(envelope)) = self.store.read_snapshot(&id) {
                    rebuilt.push((envelope.item, envelope.applied_seq));
                }
            }
        }
        let _ = self.catalog.rebuild_from(rebuilt);
    }

    pub fn with_git(forge_root: impl AsRef<Path>, git: GitEngine) -> Result<Self> {
        let mut forge = Self::open(forge_root)?;
        forge.git = git;
        Ok(forge)
    }

    pub fn store(&self) -> &FsWorkStore {
        &self.store
    }

    pub fn git(&self) -> &GitEngine {
        &self.git
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn system_actor() -> ActorRef {
        ActorRef {
            kind: ActorKind::System,
            id: "forge".into(),
        }
    }

    /// Authoritative per-item mutation path. Production Forge/reconcile code
    /// must use this instead of `FsWorkStore::append`.
    pub(crate) fn commit_event(
        &self,
        work_id: &WorkId,
        actor: &ActorRef,
        payload: EventPayload,
    ) -> Result<TransitionEvent> {
        let (event, _receipt) =
            crate::owner::append_owned(&self.store, &self.owners, work_id, actor, payload, None)?;
        Ok(event)
    }

    pub(crate) fn commit_event_receipt(
        &self,
        work_id: &WorkId,
        actor: &ActorRef,
        payload: EventPayload,
        expected_item_generation: Option<u64>,
    ) -> Result<(TransitionEvent, crate::owner::ForgeCommitReceipt)> {
        crate::owner::append_owned(
            &self.store,
            &self.owners,
            work_id,
            actor,
            payload,
            expected_item_generation,
        )
    }

    // ------------------------------------------------------------------
    // Registration
    // ------------------------------------------------------------------

    /// Register a new work item against a git repository. Captures the base
    /// OID at registration — integration later binds to exact OIDs.
    pub fn register(
        &self,
        title: impl Into<String>,
        brief: impl Into<String>,
        repo_path: impl AsRef<Path>,
        base_ref: impl Into<String>,
        owner: impl Into<String>,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        self.register_with_policy(
            title,
            brief,
            repo_path,
            base_ref,
            owner,
            WorkPolicy::default(),
            actor,
        )
    }

    /// Register with an explicit work policy.
    #[allow(clippy::too_many_arguments)] // registration fields travel together
    pub fn register_with_policy(
        &self,
        title: impl Into<String>,
        brief: impl Into<String>,
        repo_path: impl AsRef<Path>,
        base_ref: impl Into<String>,
        owner: impl Into<String>,
        policy: WorkPolicy,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        self.register_with_policy_and_workspace_mode(
            title,
            brief,
            repo_path,
            base_ref,
            owner,
            policy,
            WorkspaceMode::Isolated,
            actor,
        )
    }

    /// Register a work item with an explicit workspace placement. Attached
    /// checkout authority is persisted before provisioning so recovery never
    /// infers ownership from a filesystem path.
    #[allow(clippy::too_many_arguments)]
    pub fn register_with_workspace_mode(
        &self,
        title: impl Into<String>,
        brief: impl Into<String>,
        repo_path: impl AsRef<Path>,
        base_ref: impl Into<String>,
        owner: impl Into<String>,
        workspace_mode: WorkspaceMode,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        self.register_with_policy_and_workspace_mode(
            title,
            brief,
            repo_path,
            base_ref,
            owner,
            WorkPolicy::default(),
            workspace_mode,
            actor,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_with_policy_and_workspace_mode(
        &self,
        title: impl Into<String>,
        brief: impl Into<String>,
        repo_path: impl AsRef<Path>,
        base_ref: impl Into<String>,
        owner: impl Into<String>,
        policy: WorkPolicy,
        workspace_mode: WorkspaceMode,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        self.register_project_inner(
            title.into(),
            brief.into(),
            repo_path.as_ref(),
            base_ref.into(),
            owner.into(),
            policy,
            workspace_mode,
            actor,
            None,
            false,
        )
    }

    /// Explicit project creation shares retry identity across UI and model entry points.
    #[allow(clippy::too_many_arguments)]
    pub fn register_project_with_request_key(
        &self,
        title: String,
        brief: String,
        repo_path: &Path,
        base_ref: String,
        owner: String,
        policy: WorkPolicy,
        workspace_mode: WorkspaceMode,
        actor: &ActorRef,
        request_key: Option<&str>,
    ) -> Result<WorkItem> {
        self.register_project_inner(
            title,
            brief,
            repo_path,
            base_ref,
            owner,
            policy,
            workspace_mode,
            actor,
            request_key,
            true,
        )
    }

    fn project_creation_id(owner: &str, key: &str) -> Result<WorkId> {
        if key.is_empty()
            || key != key.trim()
            || key.len() > 256
            || key.chars().any(char::is_control)
        {
            return Err(ForgeError::Store("request_key must be nonempty, trimmed, and at most 256 bytes without control characters".into()));
        }
        let fingerprint = serde_json::to_vec(&("medousa-project-request-v1", owner, key))?;
        Ok(WorkId::from(format!(
            "work-{}",
            &Digest::sha256_hex(&fingerprint).as_str()[..32]
        )))
    }

    /// An omitted starting branch remains pinned to the original creation on retry.
    pub fn project_creation_base_ref(&self, owner: &str, key: &str) -> Result<Option<String>> {
        let id = Self::project_creation_id(owner, key)?;
        if !self.store.item_exists(&id) {
            return Ok(None);
        }
        let item = self.load(&id)?;
        if item.owner != owner {
            return Err(ForgeError::Conflict("creation owner mismatch".into()));
        }
        let WorkTarget::Git(target) = item.target;
        Ok(Some(target.base_ref))
    }

    #[allow(clippy::too_many_arguments)]
    fn register_project_inner(
        &self,
        title: String,
        brief: String,
        repo_path: &Path,
        base_ref: String,
        owner: String,
        policy: WorkPolicy,
        workspace_mode: WorkspaceMode,
        actor: &ActorRef,
        request_key: Option<&str>,
        bootstrap: bool,
    ) -> Result<WorkItem> {
        let canonical = self.git.worktree_root(repo_path)?.canonicalize()?;
        let repo_path = canonical.as_path();
        let _repo_lock = self.store.lock_repo(&self.repo_lock_key(repo_path)?)?;
        let work_id = request_key
            .map(|key| Self::project_creation_id(&owner, key))
            .transpose()?
            .unwrap_or_default();
        let _item_lock = self.store.lock_item(&work_id)?;
        if self.store.cached_last_seq(&work_id)? > 0 {
            let existing = self.load(&work_id)?;
            let WorkTarget::Git(target) = &existing.target;
            if existing.owner != owner
                || existing.title != title
                || existing.brief != brief
                || target.repo_path != repo_path
                || target.base_ref != base_ref
                || existing.workspace_mode != workspace_mode
                || serde_json::to_value(&existing.policy)? != serde_json::to_value(&policy)?
            {
                return Err(ForgeError::Conflict(
                    "request_key was already used for different project parameters".into(),
                ));
            }
            if existing.state.is_terminal() {
                return Err(ForgeError::Conflict(
                    "request_key belongs to a closed project; use a new key for new work".into(),
                ));
            }
            return Ok(existing);
        }
        let base_oid = if bootstrap {
            self.git.bootstrap_empty_repository(repo_path, &base_ref)?
        } else {
            self.git.resolve_base_oid(repo_path, &base_ref)?
        };
        let mut item = WorkItem::new(
            title,
            brief,
            WorkTarget::Git(GitWorkTarget {
                repo_path: canonical.clone(),
                base_ref,
                base_oid,
            }),
            owner,
        );
        item.id = work_id;
        item.workspace_mode = workspace_mode;
        item.policy = policy;
        let taken = self.slugs.taken_slugs()?;
        item.slug = crate::slug::allocate_unique_slug(&item.slug, taken.iter().map(String::as_str));
        let operation_id = OperationId::new();
        self.slugs.reserve(&item.slug, operation_id.as_str())?;
        let (event, _receipt) = match self.commit_event_receipt(
            &item.id,
            actor,
            EventPayload::ItemRegistered {
                item: Box::new(item.clone()),
            },
            None,
        ) {
            Ok(result) => result,
            Err(err) => {
                let _ = self.slugs.release(&item.slug);
                return Err(err);
            }
        };
        self.persist(&item, event.seq)?;
        // Item is already durable — never release the slug on commit failure.
        self.slugs.commit(&item.slug, item.id.clone(), event.seq)?;
        Ok(item)
    }

    /// Load an item: snapshot cache when fresh, snapshot+tail when compacted,
    /// or bounded fold-from-events otherwise.
    pub fn load(&self, work_id: &WorkId) -> Result<WorkItem> {
        self.load_with_snapshot_repair(work_id, true)
    }

    /// Read an item without repairing or publishing a snapshot.
    pub fn inspect(&self, work_id: &WorkId) -> Result<WorkItem> {
        self.load_with_snapshot_repair(work_id, false)
    }

    fn load_with_snapshot_repair(&self, work_id: &WorkId, repair: bool) -> Result<WorkItem> {
        if !self.store.item_exists(work_id) {
            return Err(ForgeError::WorkNotFound(work_id.clone()));
        }
        let last_seq = self.store.cached_last_seq(work_id)?;
        if last_seq == 0 {
            return Err(ForgeError::WorkNotFound(work_id.clone()));
        }
        if let Some(envelope) = self.store.read_snapshot(work_id)? {
            compaction::validate_snapshot_log_pair(&self.store, work_id, &envelope)?;
            if envelope.item.schema_version == MODEL_SCHEMA_VERSION {
                if envelope.applied_seq == last_seq {
                    return Ok(envelope.item);
                }
                if envelope.applied_seq < last_seq
                    && (envelope.next_log_offset.is_some() || envelope.anchor_hash.is_some())
                {
                    let mut item = envelope.item;
                    let tail =
                        compaction::replay_after(&self.store, work_id, envelope.applied_seq)?;
                    for event in &tail {
                        apply_payload(&mut item, event)?;
                    }
                    return Ok(item);
                }
            }
        }
        let events = compaction::replay_bounded(&self.store, work_id)?;
        if events.is_empty() {
            return Err(ForgeError::WorkNotFound(work_id.clone()));
        }
        let item = fold(&events)?;
        if repair {
            self.persist(&item, last_seq)?;
        }
        Ok(item)
    }

    /// Capture the current governed workspace as an immutable Git bundle for
    /// reconstruction by another workshop. Portable capture is deliberately
    /// stricter than local review: excluded paths, path-policy violations,
    /// merge state, and every detected capture risk block transport.
    pub fn export_portable_checkpoint(
        &self,
        work_id: &WorkId,
        destination: &Path,
    ) -> Result<PortableForgeCheckpoint> {
        let item = self.load(work_id)?;
        let environment = item.workspace_environment().ok_or_else(|| {
            ForgeError::EnvironmentDrift("work item has no reconstructable environment".into())
        })?;
        if !item.policy.checkpoint_capture_all {
            return Err(ForgeError::CaptureBlocked(
                "portable checkpoints require checkpoint_capture_all".into(),
            ));
        }
        if !item.policy.checkpoint_secret_scan {
            return Err(ForgeError::CaptureBlocked(
                "portable checkpoints require checkpoint_secret_scan".into(),
            ));
        }
        if environment.kind == crate::model::EnvironmentKind::AttachedCheckout {
            self.verify_attached_checkout(&item, environment)?;
        }
        if self.git.merge_in_progress(&environment.worktree) {
            return Err(ForgeError::CaptureBlocked(
                "finish the active merge or rebase before moving this work".into(),
            ));
        }

        let changed_files = self.workspace_changed_files(&item, environment)?;
        if changed_files
            .iter()
            .any(|file| file.status == ChangeStatus::Unmerged)
        {
            return Err(ForgeError::CaptureBlocked(
                "resolve unmerged files before moving this work".into(),
            ));
        }
        let violations = crate::policy::evaluate_paths(&item.policy, &changed_files)?;
        if let Some(first) = violations.first() {
            return Err(ForgeError::CaptureBlocked(format!(
                "{} changed path(s) are outside the portable work policy (first: {} — {})",
                violations.len(),
                first.path,
                first.rule
            )));
        }
        let exclusions = crate::policy::capture_exclusions(&item.policy, &changed_files)?;
        if let Some(first) = exclusions.first() {
            return Err(ForgeError::CaptureBlocked(format!(
                "{} changed path(s) are excluded from portable capture (first: {first})",
                exclusions.len()
            )));
        }
        let candidates = changed_files
            .iter()
            .map(|file| crate::policy::normalize_git_path(&file.path))
            .collect::<Vec<_>>();
        let risks =
            crate::policy::assess_capture(&item.policy, &environment.worktree, &candidates)?;
        if let Some(first) = risks.first() {
            return Err(ForgeError::CaptureBlocked(format!(
                "{} unsafe portable capture risk(s) found (first: {first:?})",
                risks.len()
            )));
        }

        let parent_oid = if environment.kind == crate::model::EnvironmentKind::AttachedCheckout {
            environment.baseline_oid.clone()
        } else {
            self.git.head_oid(&environment.worktree)?
        };
        let checkpoint_oid = self.git.snapshot_worktree(
            &environment.worktree,
            &parent_oid,
            &self.attached_index_path(&item.id),
            &format!("forge: portable checkpoint {}", item.id.as_str()),
            &CheckpointAuthor::default(),
            &[],
        )?;
        self.git.export_reachable_checkpoint_bundle(
            &environment.worktree,
            &checkpoint_oid,
            destination,
        )?;

        let (bundle_digest, bundle_bytes) = digest_file(destination)?;
        let target = git_target(&item)?;
        Ok(PortableForgeCheckpoint {
            schema_version: 1,
            work_id: item.id.clone(),
            // `RepoIdentity` is intentionally host-local and its raw id may
            // contain the canonical Git common-dir path. Portable state gets
            // only the domain-separated storage identity.
            repository_id: RepoId::from(environment.repo.repo_id.storage_key()),
            base_ref: target.base_ref,
            expected_base_oid: target.base_oid,
            parent_oid,
            checkpoint_oid,
            environment_generation: environment.generation,
            changed_files,
            bundle_digest,
            bundle_bytes,
            created_at: Utc::now(),
        })
    }

    /// Load the immutable evidence manifest for one exact sealed attempt.
    ///
    /// Callers receive only the canonical manifest projection; live sibling
    /// worktrees and mutable attempt state are never inspected by this API.
    pub fn evidence_manifest_for_attempt(
        &self,
        work_id: &WorkId,
        attempt_id: &AttemptId,
    ) -> Result<EvidenceManifest> {
        let item = self.load(work_id)?;
        self.read_attempt_evidence_manifest(&item, attempt_id)
    }

    pub fn list(&self) -> Result<Vec<WorkItem>> {
        let entries = self.catalog.all_entries()?;
        if !entries.is_empty() {
            return self.load_catalog_entries(&entries);
        }
        self.rebuild_catalog_from_snapshots();
        let entries = self.catalog.all_entries()?;
        if !entries.is_empty() {
            return self.load_catalog_entries(&entries);
        }
        let mut items = Vec::new();
        for id in self.store.list_item_ids()? {
            items.push(self.load(&id)?);
        }
        Ok(items)
    }

    pub fn list_page(&self, limit: Option<usize>, cursor: Option<&str>) -> Result<CatalogPage> {
        if self.catalog.all_entries()?.is_empty() {
            self.rebuild_catalog_from_snapshots();
        }
        self.catalog.page(limit, cursor)
    }

    fn load_catalog_entries(
        &self,
        entries: &[crate::catalog::CatalogEntry],
    ) -> Result<Vec<WorkItem>> {
        let mut items = Vec::new();
        for entry in entries {
            match self.load(&entry.work_id) {
                Ok(item) => items.push(item),
                Err(err) => {
                    return Err(ForgeError::CatalogStale(format!(
                        "catalog entry {} unloadable: {err}",
                        entry.work_id.as_str()
                    )));
                }
            }
        }
        Ok(items)
    }

    pub fn find_lease(&self, lease_id: &LeaseId, generation: u64) -> Result<ExecutionLease> {
        // Complete scan — never limited to the unparameterized list cap.
        let ids = self.store.list_item_ids()?;
        for id in ids {
            let item = self.load(&id)?;
            for active_id in item.active_attempt_ids() {
                let Some(attempt) = item.attempt(active_id) else {
                    continue;
                };
                let Some(lease) = &attempt.lease else {
                    continue;
                };
                if &lease.lease_id == lease_id {
                    if lease.generation != generation {
                        return Err(ForgeError::StaleLease {
                            presented: lease_id.clone(),
                            presented_generation: generation,
                            active: lease.lease_id.clone(),
                            active_generation: lease.generation,
                        });
                    }
                    return Ok(lease.clone());
                }
            }
        }
        Err(ForgeError::Store(format!(
            "active lease not found: {}",
            lease_id.as_str()
        )))
    }

    // ------------------------------------------------------------------
    // Provisioning
    // ------------------------------------------------------------------

    /// Provision the governed environment (one per environment generation).
    /// Draft → Provisioning → Ready.
    pub fn provision(&self, work_id: &WorkId, actor: &ActorRef) -> Result<WorkItem> {
        self.provision_registered_project(work_id, actor, false)
    }

    /// Creation retries may observe the environment already prepared by another caller.
    pub fn provision_project(&self, work_id: &WorkId, actor: &ActorRef) -> Result<WorkItem> {
        self.provision_registered_project(work_id, actor, true)
    }

    fn provision_registered_project(
        &self,
        work_id: &WorkId,
        actor: &ActorRef,
        retry: bool,
    ) -> Result<WorkItem> {
        // Unlocked read to discover the repo; locks are then taken in
        // repo → item order and the item is re-read authoritatively.
        let probe = self.load(work_id)?;
        let target = git_target(&probe)?;
        let _repo_lock = self
            .store
            .lock_repo(&self.repo_lock_key(&target.repo_path)?)?;
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        if retry
            && item.workspace_environment().is_some()
            && matches!(item.state, WorkState::Ready | WorkState::Executing)
        {
            return Ok(item);
        }
        expect_state(&item, WorkState::Draft, "provision")?;

        let operation_id = OperationId::new();
        self.transition(&mut item, WorkState::Provisioning, None, actor)?;
        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationStarted {
                operation_id: operation_id.clone(),
                kind: OperationKind::Provision,
                attempt_id: None,
            },
        )?;

        match self.provision_inner(&mut item, &target, &operation_id, actor) {
            Ok(()) => {
                self.commit_event(
                    work_id,
                    actor,
                    EventPayload::OperationCommitted {
                        operation_id,
                        resulting_state: WorkState::Ready,
                    },
                )?;
                self.transition(&mut item, WorkState::Ready, None, actor)?;
                Ok(item)
            }
            Err(err) => {
                let _ = self.commit_event(
                    work_id,
                    actor,
                    EventPayload::OperationAborted {
                        operation_id,
                        reason: err.to_string(),
                    },
                );
                let _ = self.transition(
                    &mut item,
                    WorkState::Failed,
                    Some(format!("provision failed: {err}")),
                    actor,
                );
                Err(err)
            }
        }
    }

    fn provision_inner(
        &self,
        item: &mut WorkItem,
        target: &GitWorkTarget,
        operation_id: &OperationId,
        actor: &ActorRef,
    ) -> Result<()> {
        match item.workspace_mode {
            WorkspaceMode::Isolated => {
                self.provision_isolated_inner(item, target, operation_id, actor)
            }
            WorkspaceMode::AttachedCheckout => {
                self.provision_attached_inner(item, target, operation_id, actor)
            }
        }
    }

    fn provision_isolated_inner(
        &self,
        item: &mut WorkItem,
        target: &GitWorkTarget,
        operation_id: &OperationId,
        actor: &ActorRef,
    ) -> Result<()> {
        let repo = self.git.repo_identity(&target.repo_path)?;
        // Baseline binds to the *current* base OID at provision time; the
        // immutable OID is what evidence and integration compare against.
        let baseline_oid = self
            .git
            .resolve_base_oid(&target.repo_path, &target.base_ref)?;
        let generation = item
            .environment
            .as_ref()
            .map(|e| e.generation + 1)
            .unwrap_or(1);
        let slug = item_slug(item);
        let worktree = self.new_worktree_path(
            item,
            target,
            &repo.repo_id,
            &crate::slug::staging_worktree_leaf(&slug, generation),
        )?;
        let branch = crate::slug::staging_branch(&slug, generation);
        if let Err(error) =
            self.git
                .worktree_add(&target.repo_path, &worktree, &branch, &baseline_oid)
        {
            if worktree.parent() == target.repo_path.parent() {
                let _ = std::fs::remove_dir(&worktree);
            }
            return Err(error);
        }
        self.commit_event(
            &item.id,
            actor,
            EventPayload::OperationSideEffect {
                operation_id: operation_id.clone(),
                effect: SideEffect::WorktreeAdded {
                    path: worktree.clone(),
                    branch: branch.clone(),
                    baseline_oid: baseline_oid.clone(),
                },
            },
        )?;
        let env = GovernedEnv {
            kind: crate::model::EnvironmentKind::GitWorktree,
            repo,
            worktree,
            branch,
            baseline_oid,
            attached_index_oid: None,
            generation,
            derived_from: None,
        };
        item.environment = Some(env.clone());
        self.commit_event(
            &item.id,
            actor,
            EventPayload::EnvironmentProvisioned { env: Box::new(env) },
        )?;
        Ok(())
    }

    fn provision_attached_inner(
        &self,
        item: &mut WorkItem,
        target: &GitWorkTarget,
        operation_id: &OperationId,
        actor: &ActorRef,
    ) -> Result<()> {
        let worktree = std::fs::canonicalize(self.git.worktree_root(&target.repo_path)?)?;
        let branch = self.git.current_branch(&worktree)?.ok_or_else(|| {
            ForgeError::EnvironmentDrift(
                "current-checkout mode requires a checked-out local branch".into(),
            )
        })?;
        if branch != target.base_ref {
            return Err(ForgeError::EnvironmentDrift(format!(
                "current checkout is on {branch}, but the selected branch is {}",
                target.base_ref
            )));
        }
        let head = self.git.head_oid(&worktree)?;
        if head != target.base_oid {
            return Err(ForgeError::EnvironmentDrift(format!(
                "current checkout HEAD moved before Coder attached: {} != {}",
                head, target.base_oid
            )));
        }
        if self.git.merge_in_progress(&worktree)
            || self
                .git
                .status_porcelain(&worktree)?
                .iter()
                .any(|entry| entry.kind == crate::git::PorcelainKind::Unmerged)
        {
            return Err(ForgeError::EnvironmentDrift(
                "finish the active merge, rebase, or conflict before attaching Coder".into(),
            ));
        }
        self.ensure_attached_checkout_available(&item.id, &worktree)?;

        let snapshot_ref = Self::attached_snapshot_ref(&item.id);
        let attached_index_oid = self
            .git
            .index_tree_oid_via_temporary_index(&worktree, &self.attached_index_path(&item.id))?;
        let initial_env = GovernedEnv {
            kind: crate::model::EnvironmentKind::AttachedCheckout,
            repo: self.git.repo_identity(&worktree)?,
            worktree: worktree.clone(),
            branch: branch.clone(),
            baseline_oid: head.clone(),
            attached_index_oid: Some(attached_index_oid.clone()),
            generation: 1,
            derived_from: None,
        };
        let initial_changes = self.worktree_changed_files(&initial_env)?;
        let exclusions = crate::policy::capture_exclusions(&item.policy, &initial_changes)?;
        if !exclusions.is_empty() {
            return Err(ForgeError::CaptureBlocked(format!(
                "current checkout has {} pre-existing change(s) excluded from Forge capture; use an isolated copy or clean those paths first",
                exclusions.len()
            )));
        }
        let candidates = initial_changes
            .iter()
            .map(|file| crate::policy::normalize_git_path(&file.path))
            .collect::<Vec<_>>();
        let risks = crate::policy::assess_capture(&item.policy, &worktree, &candidates)?;
        if !risks.is_empty() {
            return Err(ForgeError::CaptureBlocked(format!(
                "current checkout baseline has {} unsafe capture risk(s); use an isolated copy or remove the risky files first (first: {:?})",
                risks.len(),
                risks[0]
            )));
        }
        let baseline_oid = self.git.snapshot_worktree(
            &worktree,
            &head,
            &self.attached_index_path(&item.id),
            &format!("forge: attached baseline {}", item.id.as_str()),
            &CheckpointAuthor::default(),
            &[],
        )?;
        self.git.set_ref(&worktree, &snapshot_ref, &baseline_oid)?;
        if let Err(err) = self.commit_event(
            &item.id,
            actor,
            EventPayload::OperationSideEffect {
                operation_id: operation_id.clone(),
                effect: SideEffect::CheckoutAttached {
                    path: worktree.clone(),
                    branch: branch.clone(),
                    baseline_oid: baseline_oid.clone(),
                    attached_index_oid: attached_index_oid.clone(),
                    snapshot_ref: snapshot_ref.clone(),
                },
            },
        ) {
            let _ = self.git.delete_ref(&worktree, &snapshot_ref);
            return Err(err);
        }
        let env = GovernedEnv {
            baseline_oid,
            ..initial_env
        };
        item.environment = Some(env.clone());
        self.commit_event(
            &item.id,
            actor,
            EventPayload::EnvironmentProvisioned { env: Box::new(env) },
        )?;
        Ok(())
    }

    pub(crate) fn attached_snapshot_ref(work_id: &WorkId) -> String {
        format!("refs/medousa/forge/{}/snapshot", work_id.as_str())
    }

    fn attached_index_path(&self, work_id: &WorkId) -> PathBuf {
        let sequence = ATTACHED_INDEX_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.store.item_dir(work_id).join(format!(
            "attached-snapshot-{}-{sequence}.index",
            std::process::id()
        ))
    }

    fn ensure_attached_checkout_available(&self, work_id: &WorkId, root: &Path) -> Result<()> {
        for existing in self.list()? {
            if existing.id == *work_id || existing.state.is_terminal() {
                continue;
            }
            let existing_root = match existing.environment.as_ref() {
                Some(environment)
                    if environment.kind == crate::model::EnvironmentKind::AttachedCheckout =>
                {
                    std::fs::canonicalize(&environment.worktree)
                        .unwrap_or_else(|_| environment.worktree.clone())
                }
                None if existing.workspace_mode == WorkspaceMode::AttachedCheckout
                    && existing.state == WorkState::Provisioning =>
                {
                    let target = git_target(&existing)?;
                    std::fs::canonicalize(self.git.worktree_root(&target.repo_path)?)?
                }
                _ => continue,
            };
            if existing_root == root {
                return Err(ForgeError::EnvironmentDrift(format!(
                    "current checkout is already attached to “{}” ({}). Open that undertaking to continue it, or close it to release this checkout. Closing keeps the files in place.",
                    existing.title, existing.id
                )));
            }
        }
        Ok(())
    }

    fn verify_durable_workspace(&self, item: &WorkItem, environment: &GovernedEnv) -> Result<()> {
        if environment.kind == crate::model::EnvironmentKind::AttachedCheckout {
            return self.verify_attached_checkout(item, environment);
        }
        if !environment.worktree.exists() {
            return Err(ForgeError::EnvironmentDrift(format!(
                "undertaking worktree is missing: {}",
                environment.worktree.display()
            )));
        }
        let expected_root = std::fs::canonicalize(&environment.worktree)?;
        let actual_root = std::fs::canonicalize(self.git.worktree_root(&environment.worktree)?)?;
        if actual_root != expected_root {
            return Err(ForgeError::EnvironmentDrift(format!(
                "undertaking worktree root changed: expected {}, found {}",
                expected_root.display(),
                actual_root.display()
            )));
        }
        let branch = self.git.current_branch(&environment.worktree)?;
        if branch.as_deref() != Some(environment.branch.as_str()) {
            return Err(ForgeError::EnvironmentDrift(format!(
                "undertaking branch changed: expected {}, found {}",
                environment.branch,
                branch.as_deref().unwrap_or("detached HEAD")
            )));
        }
        Ok(())
    }

    pub(crate) fn verify_attached_checkout(
        &self,
        item: &WorkItem,
        environment: &GovernedEnv,
    ) -> Result<()> {
        if environment.kind != crate::model::EnvironmentKind::AttachedCheckout {
            return Ok(());
        }
        let root = std::fs::canonicalize(self.git.worktree_root(&environment.worktree)?)?;
        let expected = std::fs::canonicalize(&environment.worktree)?;
        if root != expected {
            return Err(ForgeError::EnvironmentDrift(format!(
                "attached checkout root changed: expected {}, found {}",
                expected.display(),
                root.display()
            )));
        }
        let identity = self.git.repo_identity(&root)?;
        if identity.common_dir != environment.repo.common_dir {
            return Err(ForgeError::EnvironmentDrift(
                "attached checkout now belongs to a different repository".into(),
            ));
        }
        let branch = self.git.current_branch(&root)?.ok_or_else(|| {
            ForgeError::EnvironmentDrift("attached checkout is now detached".into())
        })?;
        if branch != environment.branch {
            return Err(ForgeError::EnvironmentDrift(format!(
                "attached checkout switched branches: expected {}, found {branch}",
                environment.branch
            )));
        }
        let target = git_target(item)?;
        let head = self.git.head_oid(&root)?;
        if head != target.base_oid {
            return Err(ForgeError::EnvironmentDrift(format!(
                "attached checkout HEAD changed: expected {}, found {}",
                target.base_oid, head
            )));
        }
        if let Some(expected_index) = environment.attached_index_oid.as_ref() {
            let actual_index = self
                .git
                .index_tree_oid_via_temporary_index(&root, &self.attached_index_path(&item.id))?;
            if &actual_index != expected_index {
                return Err(ForgeError::EnvironmentDrift(format!(
                    "attached checkout index changed: expected {}, found {}",
                    expected_index, actual_index
                )));
            }
        }
        if self.git.merge_in_progress(&root)
            || self
                .git
                .status_porcelain(&root)?
                .iter()
                .any(|entry| entry.kind == crate::git::PorcelainKind::Unmerged)
        {
            return Err(ForgeError::EnvironmentDrift(
                "attached checkout entered a merge, rebase, or conflicted state".into(),
            ));
        }
        Ok(())
    }

    /// Advance only the attached custody boundary after an explicit human commit.
    /// Evidence baselines remain unchanged, so committed changes still appear in review.
    pub fn record_review_commit(
        &self,
        work_id: &WorkId,
        expected: &GitOid,
        head: &GitOid,
        branch: &str,
        actor: &ActorRef,
    ) -> Result<()> {
        let _lock = self.store.lock_item(work_id)?;
        let item = self.load(work_id)?;
        self.record_review_commit_locked(&item, expected, head, branch, actor)
    }

    fn record_review_commit_locked(
        &self,
        item: &WorkItem,
        expected: &GitOid,
        head: &GitOid,
        branch: &str,
        actor: &ActorRef,
    ) -> Result<()> {
        let target = git_target(item)?;
        let env = item
            .workspace_environment()
            .ok_or_else(|| ForgeError::EnvironmentDrift("missing workspace".into()))?;
        let root = std::fs::canonicalize(self.git.worktree_root(&env.worktree)?)?;
        let expected_root = std::fs::canonicalize(&env.worktree)?;
        if root != expected_root {
            return Err(ForgeError::EnvironmentDrift(format!(
                "attached checkout root changed: expected {}, found {}",
                expected_root.display(),
                root.display()
            )));
        }
        if self.git.repo_identity(&root)?.common_dir != env.repo.common_dir {
            return Err(ForgeError::EnvironmentDrift(
                "attached checkout now belongs to a different repository".into(),
            ));
        }
        if self.git.merge_in_progress(&root)
            || self
                .git
                .status_porcelain(&root)?
                .iter()
                .any(|entry| entry.kind == crate::git::PorcelainKind::Unmerged)
        {
            return Err(ForgeError::EnvironmentDrift(
                "attached checkout entered a merge, rebase, or conflicted state".into(),
            ));
        }
        if !item.uses_attached_checkout()
            || &target.base_oid != expected
            || &self.git.head_oid(&env.worktree)? != head
            || self.git.current_branch(&env.worktree)?.as_deref() != Some(branch)
        {
            return Err(ForgeError::EnvironmentDrift(
                "checkout changed during review commit".into(),
            ));
        }
        let index = self.git.index_tree_oid_via_temporary_index(
            &env.worktree,
            &self.attached_index_path(&item.id),
        )?;
        self.commit_event(
            &item.id,
            actor,
            EventPayload::ReviewCommitRecorded {
                head: head.clone(),
                index,
                branch: branch.to_owned(),
            },
        )?;
        Ok(())
    }

    /// Adopt an ordinary principal commit made during or between attached-checkout
    /// executions. A same-branch fast-forward is expected user activity, not
    /// environment drift. History rewrites and branch switches still require
    /// an explicit reattachment so stale authority cannot silently move.
    fn refresh_attached_checkout_after_commit_locked(
        &self,
        item: &WorkItem,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        if !item.uses_attached_checkout() {
            return Ok(item.clone());
        }
        let target = git_target(item)?;
        let env = item
            .workspace_environment()
            .ok_or_else(|| ForgeError::EnvironmentDrift("missing workspace".into()))?;
        let head = self.git.head_oid(&env.worktree)?;
        if head == target.base_oid {
            return Ok(item.clone());
        }
        let branch = self.git.current_branch(&env.worktree)?.ok_or_else(|| {
            ForgeError::EnvironmentDrift("attached checkout is now detached".into())
        })?;
        if branch != env.branch {
            return Err(ForgeError::EnvironmentDrift(format!(
                "attached checkout switched branches: expected {}, found {branch}",
                env.branch
            )));
        }
        if !self
            .git
            .is_ancestor(&env.worktree, &target.base_oid, &head)?
        {
            return Err(ForgeError::EnvironmentDrift(format!(
                "attached checkout HEAD changed non-fast-forward: expected descendant of {}, found {}",
                target.base_oid, head
            )));
        }
        self.record_review_commit_locked(item, &target.base_oid, &head, &branch, actor)?;
        let refreshed = self.load(&item.id)?;
        let environment = refreshed
            .workspace_environment()
            .ok_or_else(|| ForgeError::EnvironmentDrift("missing workspace".into()))?;
        self.verify_attached_checkout(&refreshed, environment)?;
        Ok(refreshed)
    }

    /// Reconcile ordinary staging and same-branch commits made by an active
    /// attached-checkout executor. Only custody advances; review evidence keeps
    /// its original baseline. A fenced-out executor cannot adopt new authority.
    pub fn reconcile_attempt_workspace(
        &self,
        lease: &ExecutionLease,
        actor: &ActorRef,
    ) -> Result<()> {
        let probe = self.load(&lease.work_id)?;
        if !probe.uses_attached_checkout() {
            self.verify_execution_lease(lease)?;
            return self.verify_attempt_workspace(&probe, &lease.attempt_id);
        }
        let target = git_target(&probe)?;
        let _repo_lock = self
            .store
            .lock_repo(&self.repo_lock_key(&target.repo_path)?)?;
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let item = self.load(&lease.work_id)?;
        self.fence(&item, lease)?;
        let item = self.refresh_attached_checkout_after_commit_locked(&item, actor)?;
        let environment = item
            .environment_for_attempt(&lease.attempt_id)
            .ok_or_else(|| ForgeError::EnvironmentDrift("no governed environment".into()))?;
        // Staging is now an allowed executor action. Check every other boundary
        // before recording its new index, including conflicts and branch identity.
        let mut staged_environment = environment.clone();
        staged_environment.attached_index_oid = None;
        self.verify_attached_checkout(&item, &staged_environment)?;
        let index = self.git.index_tree_oid_via_temporary_index(
            &environment.worktree,
            &self.attached_index_path(&item.id),
        )?;
        if environment.attached_index_oid.as_ref() != Some(&index) {
            let target = git_target(&item)?;
            self.record_review_commit_locked(
                &item,
                &target.base_oid,
                &target.base_oid,
                &environment.branch,
                actor,
            )?;
        }
        let reconciled = self.load(&lease.work_id)?;
        self.verify_attempt_workspace(&reconciled, &lease.attempt_id)
    }

    /// Revalidate the durable workspace boundary before a lease-backed tool
    /// mutates files. This is a no-op for Forge-owned worktrees; attached
    /// checkouts must still be the exact branch and HEAD the user granted.
    pub fn verify_attempt_workspace(&self, item: &WorkItem, attempt_id: &AttemptId) -> Result<()> {
        let environment = item
            .environment_for_attempt(attempt_id)
            .ok_or_else(|| ForgeError::EnvironmentDrift("no governed environment".into()))?;
        self.verify_attached_checkout(item, environment)
    }

    /// Admit a human shell in this project's actual folder without adopting its
    /// current branch, HEAD, or index as a new execution/evidence baseline.
    pub fn workspace_shell_context(
        &self,
        work_id: &WorkId,
        cwd: Option<&Path>,
    ) -> Result<WorkspaceShellContext> {
        let item = self.load(work_id)?;
        if item.state.is_terminal() {
            return Err(ForgeError::EnvironmentDrift(
                "the project is closed; its folder no longer admits new project shells".into(),
            ));
        }
        let environment = item.workspace_environment().ok_or_else(|| {
            ForgeError::EnvironmentDrift("the project has no working folder yet".into())
        })?;
        let root = environment.worktree.canonicalize()?;
        let actual_root = self.git.worktree_root(&root)?.canonicalize()?;
        if root != actual_root
            || self.git.repo_identity(&root)?.common_dir != environment.repo.common_dir
        {
            return Err(ForgeError::EnvironmentDrift(
                "the project folder now belongs to a different checkout or repository".into(),
            ));
        }
        let cwd = cwd.unwrap_or(&root).canonicalize()?;
        if !cwd.is_dir() || !cwd.starts_with(&root) {
            return Err(ForgeError::EnvironmentDrift(
                "shell cwd escapes the project folder".into(),
            ));
        }
        Ok(WorkspaceShellContext {
            cwd,
            current_branch: self.git.current_branch(&root)?,
            attached_branch: item
                .uses_attached_checkout()
                .then(|| environment.branch.clone()),
        })
    }

    /// Keep relative references out of the checkout (including paths several
    /// levels up from a package) rooted in the original directory hierarchy.
    fn new_worktree_path(
        &self,
        item: &WorkItem,
        target: &GitWorkTarget,
        repo_id: &RepoId,
        leaf: &str,
    ) -> Result<PathBuf> {
        // A read-only parent can still contain a writable repository. Keep
        // that supported at the traditional managed location.
        let managed_path = || {
            let digest = Digest::sha256_hex(repo_id.as_str().as_bytes());
            self.store
                .root()
                .join("worktrees")
                .join(&digest.as_str()[..12])
                .join(leaf)
        };
        let Some(parent) = target.repo_path.parent() else {
            return Ok(managed_path());
        };
        let name = format!(
            "{}.{}",
            Self::worktree_prefix(&item.id, &target.repo_path),
            leaf
        );
        let path = parent.join(name);
        // Git permits adding a worktree into an existing empty directory. A
        // colocated directory belongs to the user unless we created it.
        let mut directory = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        match directory.create(&path) {
            Ok(()) => Ok(path),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                Ok(managed_path())
            }
            Err(error) => Err(ForgeError::Store(format!(
                "could not create worktree {}: {error}",
                path.display()
            ))),
        }
    }

    pub(crate) fn worktree_prefix(id: &WorkId, repo: &Path) -> String {
        // Exact-retry request IDs can recur in separate stores for two repos
        // that share a parent directory.
        let hash = Sha256::new()
            .chain_update(repo.as_os_str().as_encoded_bytes())
            .chain_update([0])
            .chain_update(id.as_str().as_bytes())
            .finalize();
        format!(".medousa-worktree-{}", &format!("{hash:x}")[..24])
    }

    // ------------------------------------------------------------------
    // Attempts (lease-fenced)
    // ------------------------------------------------------------------

    /// Begin an attempt: Ready → Executing. Returns the fenced lease the
    /// executor must present back to mutate the attempt.
    pub fn begin_attempt(
        &self,
        work_id: &WorkId,
        executor: ExecutorDescriptor,
        pid: Option<u32>,
        actor: &ActorRef,
    ) -> Result<(WorkItem, ExecutionLease)> {
        self.begin_attempt_inner(work_id, executor, pid, actor, false, None, false)
    }

    /// Begin an explicit candidate attempt in a private worktree. Normal
    /// execution should use [`Self::begin_workspace_attempt`], which keeps the
    /// undertaking's single durable workspace. This API exists for deliberate
    /// parallel experiments and review candidates.
    pub fn begin_isolated_attempt(
        &self,
        work_id: &WorkId,
        executor: ExecutorDescriptor,
        pid: Option<u32>,
        actor: &ActorRef,
    ) -> Result<(WorkItem, ExecutionLease)> {
        self.begin_attempt_inner(work_id, executor, pid, actor, true, None, false)
    }

    /// Resume one exact explicit candidate environment. Attempts that used the
    /// undertaking workspace should instead resume through
    /// [`Self::begin_workspace_attempt_from`].
    pub fn begin_isolated_attempt_from(
        &self,
        work_id: &WorkId,
        source_attempt_id: &crate::model::AttemptId,
        executor: ExecutorDescriptor,
        pid: Option<u32>,
        actor: &ActorRef,
    ) -> Result<(WorkItem, ExecutionLease)> {
        self.begin_attempt_inner(
            work_id,
            executor,
            pid,
            actor,
            true,
            Some(source_attempt_id),
            false,
        )
    }

    /// Begin an execution lease in the undertaking's durable workspace.
    /// Workspace placement is selected once when the item is provisioned;
    /// ordinary attempts never create another branch or worktree.
    pub fn begin_workspace_attempt(
        &self,
        work_id: &WorkId,
        executor: ExecutorDescriptor,
        pid: Option<u32>,
        actor: &ActorRef,
    ) -> Result<(WorkItem, ExecutionLease)> {
        self.begin_attempt(work_id, executor, pid, actor)
    }

    /// Begin a Medousa Coder lease while other Coders are using the undertaking
    /// workspace. Forge fences each execution record; the work-scoped Coder
    /// shared-space claim layer arbitrates overlapping mutations across chats
    /// and workers. Executors outside that protocol retain exclusive custody.
    pub fn begin_collaborative_workspace_attempt(
        &self,
        work_id: &WorkId,
        executor: ExecutorDescriptor,
        pid: Option<u32>,
        actor: &ActorRef,
    ) -> Result<(WorkItem, ExecutionLease)> {
        self.begin_attempt_inner(work_id, executor, pid, actor, false, None, true)
    }

    pub fn begin_workspace_attempt_from(
        &self,
        work_id: &WorkId,
        source_attempt_id: &crate::model::AttemptId,
        executor: ExecutorDescriptor,
        pid: Option<u32>,
        actor: &ActorRef,
    ) -> Result<(WorkItem, ExecutionLease)> {
        let item = self.load(work_id)?;
        let source = item
            .attempt(source_attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(source_attempt_id.clone()))?;
        if source.environment.is_some() {
            self.begin_isolated_attempt_from(work_id, source_attempt_id, executor, pid, actor)
        } else {
            self.begin_attempt(work_id, executor, pid, actor)
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared admission boundary keeps the caller's exact executor, revision, and collaboration policy together"
    )]
    fn begin_attempt_inner(
        &self,
        work_id: &WorkId,
        executor: ExecutorDescriptor,
        pid: Option<u32>,
        actor: &ActorRef,
        isolated: bool,
        source_attempt_id: Option<&crate::model::AttemptId>,
        allow_coder_collaboration: bool,
    ) -> Result<(WorkItem, ExecutionLease)> {
        let probe = self.load(work_id)?;
        let target = git_target(&probe)?;
        let _repo_lock = self
            .store
            .lock_repo(&self.repo_lock_key(&target.repo_path)?)?;
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        if !matches!(item.state, WorkState::Ready | WorkState::Executing) {
            return Err(ForgeError::InvalidState {
                work_id: work_id.clone(),
                state: item.state,
                action: "begin attempt",
            });
        }
        if item.uses_attached_checkout() && isolated {
            return Err(ForgeError::EnvironmentDrift(
                "attached checkouts cannot be forked into an isolated attempt".into(),
            ));
        }
        if !isolated {
            let shared_coder = allow_coder_collaboration && executor.kind == "medousa-coder";
            match self.refresh_attached_checkout_after_commit_locked(&item, actor) {
                Ok(refreshed) => item = refreshed,
                Err(ForgeError::EnvironmentDrift(_)) if shared_coder => {}
                Err(error) => return Err(error),
            }
            if item.has_active_attempts() && !shared_coder {
                return Err(ForgeError::WorkspaceBusy(
                    "the undertaking workspace is held by an executor outside Coder shared-space coordination".into(),
                ));
            }
            let environment = item.environment.as_ref().ok_or_else(|| {
                ForgeError::EnvironmentDrift("undertaking workspace is not provisioned".into())
            })?;
            if shared_coder {
                self.workspace_shell_context(work_id, Some(&environment.worktree))?;
            } else {
                self.verify_durable_workspace(&item, environment)?;
            }
        }
        let attempt_id = crate::model::AttemptId::new();
        let attempt_seq = item.next_attempt_seq();
        let attempt_environment = if isolated {
            Some(self.create_attempt_environment(
                &item,
                &target,
                &attempt_id,
                attempt_seq,
                source_attempt_id,
            )?)
        } else {
            None
        };
        let lease = ExecutionLease {
            lease_id: LeaseId::new(),
            // Fencing tokens are monotonic across the whole work item, derived
            // from the event log — a superseded adapter can never present a
            // current token.
            generation: self.next_lease_generation(work_id)?,
            work_id: work_id.clone(),
            attempt_id: attempt_id.clone(),
            owner_instance_id: self.instance_id.clone(),
            acquired_at: Utc::now(),
            heartbeat_at: Utc::now(),
            pid,
            process_start_marker: None,
        };
        let attempt = Attempt {
            id: attempt_id.clone(),
            seq: attempt_seq,
            executor,
            state: AttemptState::Running,
            environment: attempt_environment,
            lease: Some(lease.clone()),
            recovery: None,
            evidence_id: None,
            started_at: Utc::now(),
            ended_at: None,
        };
        item.activate_attempt(attempt_id.clone());
        item.attempts.push(attempt.clone());
        self.commit_event(
            work_id,
            actor,
            EventPayload::AttemptStarted {
                attempt: Box::new(attempt),
            },
        )?;
        self.commit_event(
            work_id,
            actor,
            EventPayload::LeaseAcquired {
                attempt_id,
                lease_id: lease.lease_id.clone(),
                generation: lease.generation,
                owner_instance_id: lease.owner_instance_id.clone(),
            },
        )?;
        if item.state == WorkState::Executing {
            self.persist_fresh(&mut item)?;
        } else {
            self.transition(&mut item, WorkState::Executing, None, actor)?;
        }
        Ok((item, lease))
    }

    fn create_attempt_environment(
        &self,
        item: &WorkItem,
        target: &GitWorkTarget,
        _attempt_id: &crate::model::AttemptId,
        attempt_seq: u32,
        source_attempt_id: Option<&crate::model::AttemptId>,
    ) -> Result<GovernedEnv> {
        let preserved = if item.has_active_attempts() {
            None
        } else if let Some(source_attempt_id) = source_attempt_id {
            Some(
                item.attempt(source_attempt_id)
                    .ok_or_else(|| ForgeError::AttemptNotFound(source_attempt_id.clone()))?
                    .environment
                    .as_ref()
                    .ok_or_else(|| {
                        ForgeError::EnvironmentDrift(format!(
                            "attempt {source_attempt_id} has no preserved environment"
                        ))
                    })?,
            )
        } else {
            item.latest_attempt_environment()
        };
        if let Some(environment) = preserved {
            if !environment.worktree.exists() {
                return Err(ForgeError::EnvironmentDrift(format!(
                    "preserved attempt worktree is missing: {}",
                    environment.worktree.display()
                )));
            }
            let expected_root = std::fs::canonicalize(&environment.worktree)?;
            let actual_root =
                std::fs::canonicalize(self.git.worktree_root(&environment.worktree)?)?;
            if actual_root != expected_root {
                return Err(ForgeError::EnvironmentDrift(format!(
                    "preserved attempt worktree root changed: expected {}, found {}",
                    expected_root.display(),
                    actual_root.display()
                )));
            }
            let branch = self.git.current_branch(&environment.worktree)?;
            if branch.as_deref() != Some(environment.branch.as_str()) {
                return Err(ForgeError::EnvironmentDrift(format!(
                    "preserved attempt branch changed: expected {}, found {}",
                    environment.branch,
                    branch.as_deref().unwrap_or("detached HEAD")
                )));
            }
            return Ok(environment.clone());
        }
        let staging = item
            .environment
            .as_ref()
            .ok_or_else(|| ForgeError::EnvironmentDrift("no staging environment".into()))?;
        let slug = item_slug(item);
        let worktree = self.new_worktree_path(
            item,
            target,
            &staging.repo.repo_id,
            &crate::slug::attempt_worktree_leaf(&slug, attempt_seq),
        )?;
        let branch = crate::slug::attempt_branch(&slug, attempt_seq);
        // Capture the inheritance boundary before Git starts cloning the
        // source state. Parent memory written during the fork must not leak
        // into the child's immutable snapshot.
        let forked_at = Utc::now();
        if let Err(error) = self.git.worktree_add_from_worktree(
            &target.repo_path,
            &staging.worktree,
            &worktree,
            &branch,
        ) {
            if worktree.parent() == target.repo_path.parent() {
                let _ = std::fs::remove_dir(&worktree);
            }
            return Err(error);
        }
        Ok(GovernedEnv {
            kind: crate::model::EnvironmentKind::GitWorktree,
            repo: staging.repo.clone(),
            worktree,
            branch,
            baseline_oid: staging.baseline_oid.clone(),
            attached_index_oid: None,
            generation: staging.generation,
            derived_from: Some(crate::model::EnvironmentLineage {
                branch: staging.branch.clone(),
                generation: staging.generation,
                forked_at,
            }),
        })
    }

    /// Validate an execution lease without refreshing liveness or writing metadata.
    /// Recovery controls must remain available when the snapshot cannot be written.
    pub fn verify_execution_lease(&self, lease: &ExecutionLease) -> Result<()> {
        let item = self.inspect(&lease.work_id)?;
        self.fence(&item, lease)
    }

    /// Liveness signal from the executor. Updates the lease record in the
    /// snapshot only — heartbeats are never appended to the JSONL event log.
    pub fn heartbeat(&self, lease: &ExecutionLease) -> Result<()> {
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let mut item = self.load(&lease.work_id)?;
        self.fence(&item, lease)?;
        let attempt = item
            .attempt_mut(&lease.attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(lease.attempt_id.clone()))?;
        if let Some(active) = attempt.lease.as_mut() {
            active.heartbeat_at = Utc::now();
        }
        self.persist_fresh(&mut item)?;
        Ok(())
    }

    /// Lease-fenced append of one JSONL line under
    /// `attempts/{seq}/evidence/commands.jsonl`. Holds the item lock so a
    /// concurrent seal cannot read a torn file. Adapters own the schema;
    /// Forge only guarantees the file exists and is digestable at seal.
    pub fn append_command_log(
        &self,
        lease: &ExecutionLease,
        line: &serde_json::Value,
    ) -> Result<()> {
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let item = self.load(&lease.work_id)?;
        self.fence(&item, lease)?;
        let attempt = item
            .attempt(&lease.attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(lease.attempt_id.clone()))?;
        let evidence_dir = self
            .store
            .item_dir(&lease.work_id)
            .join("attempts")
            .join(attempt.seq.to_string())
            .join("evidence");
        std::fs::create_dir_all(&evidence_dir)?;
        let path = evidence_dir.join("commands.jsonl");
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(())
    }

    /// Stage "Why this change?" provenance for one governed edit. Forge
    /// hashes the bytes, computes the changed line ranges of the resulting
    /// file, retains bounded content-addressed snapshots, and appends one
    /// lease-fenced record to the attempt's `edits.jsonl`. Blocking: callers
    /// in async code admit this through `ForgeExecutionService`.
    pub fn record_edit_provenance(
        &self,
        lease: &ExecutionLease,
        author: &crate::provenance::EditAuthor,
        path: &str,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
    ) -> Result<()> {
        use crate::provenance as prov;
        let path = crate::policy::normalize_git_path(path);
        if path.is_empty() || path.starts_with("../") || crate::policy::is_git_internal(&path) {
            return Err(ForgeError::PolicyViolation(format!(
                "edit provenance path is outside the workspace: {path}"
            )));
        }
        let author = prov::EditAuthor {
            session_id: prov::bounded_id(&author.session_id)
                .ok_or_else(|| ForgeError::Store("edit provenance needs a session id".into()))?,
            turn_id: prov::bounded_id(&author.turn_id)
                .ok_or_else(|| ForgeError::Store("edit provenance needs a turn id".into()))?,
            tool_call_id: prov::bounded_id(&author.tool_call_id)
                .ok_or_else(|| ForgeError::Store("edit provenance needs a tool call id".into()))?,
            tool: prov::bounded_id(&author.tool)
                .ok_or_else(|| ForgeError::Store("edit provenance needs a tool".into()))?,
        };
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let item = self.load(&lease.work_id)?;
        self.fence(&item, lease)?;
        let attempt = item
            .attempt(&lease.attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(lease.attempt_id.clone()))?;
        let evidence_dir = self
            .store
            .item_dir(&lease.work_id)
            .join("attempts")
            .join(attempt.seq.to_string())
            .join("evidence");
        std::fs::create_dir_all(&evidence_dir)?;
        let log_path = evidence_dir.join(prov::EDIT_PROVENANCE_LOG);
        if std::fs::metadata(&log_path)
            .map(|meta| meta.len())
            .unwrap_or(0)
            >= prov::MAX_EDIT_LOG_BYTES
        {
            return Err(ForgeError::Overloaded(
                "edit provenance log is full for this attempt".into(),
            ));
        }
        let before_sha256 = before.map(prov::sha256_label);
        let after_sha256 = after.map(prov::sha256_label);
        let text = |bytes: Option<&[u8]>| -> Option<Option<String>> {
            match bytes {
                None => Some(None),
                Some(bytes) if bytes.len() <= prov::MAX_SNAPSHOT_BYTES => {
                    std::str::from_utf8(bytes)
                        .ok()
                        .map(|text| Some(text.to_owned()))
                }
                Some(_) => None,
            }
        };
        let (changed_ranges, mut snapshots) = match (text(before), text(after)) {
            (Some(before_text), Some(after_text)) => (
                prov::changed_ranges(before_text.as_deref(), after_text.as_deref()),
                true,
            ),
            _ => (Vec::new(), false),
        };
        if snapshots {
            let objects = prov::SnapshotStore::new(&self.store.item_dir(&lease.work_id));
            for (label, bytes) in [(&before_sha256, before), (&after_sha256, after)] {
                if let (Some(label), Some(bytes)) = (label, bytes) {
                    snapshots &= objects.put(label, bytes)?;
                }
            }
        }
        let record = prov::EditProvenanceRecord {
            kind: prov::EDIT_PROVENANCE_RECORD_KIND.into(),
            schema_version: prov::EDIT_PROVENANCE_SCHEMA_VERSION,
            work_id: lease.work_id.as_str().to_owned(),
            attempt_id: lease.attempt_id.as_str().to_owned(),
            author,
            path,
            before_sha256,
            after_sha256,
            changed_ranges,
            snapshots,
            recorded_at: Utc::now(),
        };
        let mut bytes = serde_json::to_vec(&record)?;
        bytes.push(b'\n');
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(())
    }

    /// Sealed per-line provenance for an attempt's evidence, verified against
    /// the manifest digest. `Ok(None)` when the evidence predates capture.
    pub fn read_sealed_provenance(
        &self,
        item: &WorkItem,
        attempt_id: &AttemptId,
    ) -> Result<Option<crate::provenance::SealedProvenance>> {
        let manifest = self.read_attempt_evidence_manifest(item, attempt_id)?;
        let Some(expected) = manifest.edit_provenance_digest else {
            return Ok(None);
        };
        let attempt = item
            .attempt(attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(attempt_id.clone()))?;
        let raw = std::fs::read(
            self.store
                .item_dir(&item.id)
                .join("attempts")
                .join(attempt.seq.to_string())
                .join("evidence")
                .join(crate::provenance::SEALED_PROVENANCE_FILE),
        )?;
        let found = Digest::sha256_hex(&raw);
        if found != expected {
            return Err(ForgeError::EvidenceMismatch { expected, found });
        }
        Ok(Some(serde_json::from_slice(&raw)?))
    }

    /// Replay staged edit records from every attempt that wrote into `env`
    /// and attribute each changed line of the sealed diff.
    fn seal_edit_provenance(
        &self,
        item: &WorkItem,
        env: &GovernedEnv,
        sealed_head: &GitOid,
        changed_files: &[ChangedFile],
    ) -> crate::provenance::SealedProvenance {
        use crate::provenance as prov;
        const MAX_TEXT_BYTES: u64 = prov::MAX_SNAPSHOT_BYTES as u64;
        let item_dir = self.store.item_dir(&item.id);
        let mut rejected_records = 0u64;
        let per_attempt: Vec<(u32, Vec<prov::EditProvenanceRecord>)> = item
            .attempts
            .iter()
            .filter(|attempt| {
                item.environment_for_attempt(&attempt.id)
                    .is_some_and(|candidate| candidate.worktree == env.worktree)
            })
            .filter_map(|attempt| {
                let raw = std::fs::read(
                    item_dir
                        .join("attempts")
                        .join(attempt.seq.to_string())
                        .join("evidence")
                        .join(prov::EDIT_PROVENANCE_LOG),
                )
                .ok()?;
                let (records, rejected) =
                    prov::parse_records(&raw, item.id.as_str(), attempt.id.as_str());
                rejected_records = rejected_records.saturating_add(rejected);
                Some((attempt.seq, records))
            })
            .collect();
        let (sources, ordered, truncated) = prov::order_records(per_attempt);
        let snapshots = prov::SnapshotStore::new(&item_dir);
        let read_text = |oid: &GitOid, path: &str| -> (Option<String>, bool) {
            match self.git.show_size(&env.worktree, oid, path) {
                Ok(None) => (None, false),
                Ok(Some(size)) if size <= MAX_TEXT_BYTES => {
                    match self.git.show_bytes(&env.worktree, oid, path) {
                        Ok(bytes) => match String::from_utf8(bytes) {
                            Ok(text) => (Some(text), false),
                            Err(_) => (None, true),
                        },
                        Err(_) => (None, true),
                    }
                }
                _ => (None, true),
            }
        };
        let files = changed_files
            .iter()
            .map(|changed| {
                let old_path = changed.old_path.as_deref();
                let (baseline, baseline_opaque) =
                    read_text(&env.baseline_oid, old_path.unwrap_or(&changed.path));
                let (sealed, sealed_opaque) = read_text(sealed_head, &changed.path);
                let records = prov::records_for(&ordered, &changed.path, old_path);
                prov::attribute_file(
                    prov::SealFile {
                        path: &changed.path,
                        baseline,
                        sealed,
                        opaque: changed.is_binary || baseline_opaque || sealed_opaque,
                    },
                    &records,
                    &snapshots,
                )
            })
            .collect();
        let mut provenance = prov::SealedProvenance {
            schema_version: prov::EDIT_PROVENANCE_SCHEMA_VERSION,
            sources,
            files,
            rejected_records,
            truncated,
        };
        prov::prune_sources(&mut provenance);
        provenance
    }

    /// Latest `ResumeSupported` provider token on this work item (most recent
    /// interrupted attempt wins). Adapters use this to reattach; Forge never
    /// resumes providers itself.
    pub fn latest_resume_token(&self, work_id: &WorkId) -> Result<Option<String>> {
        let item = self.load(work_id)?;
        for attempt in item.attempts.iter().rev() {
            if let Some(RecoveryDisposition::ResumeSupported { provider_token }) = &attempt.recovery
                && !provider_token.trim().is_empty()
            {
                return Ok(Some(provider_token.clone()));
            }
        }
        Ok(None)
    }

    /// Interrupt a running attempt (crash, cancel, operator stop). The work
    /// environment and any uncommitted work are preserved untouched; the item
    /// returns to Ready for a future attempt. `recovery` records what a later
    /// adapter may do — Forge never resumes providers itself.
    pub fn interrupt_attempt(
        &self,
        lease: &ExecutionLease,
        recovery: RecoveryDisposition,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let mut item = self.load(&lease.work_id)?;
        self.fence(&item, lease)?;
        let attempt_id = lease.attempt_id.clone();
        self.end_attempt(
            &mut item,
            &attempt_id,
            AttemptState::Interrupted,
            recovery,
            actor,
        )?;
        self.transition_to_attempt_state(&mut item, None, actor)?;
        Ok(item)
    }

    /// Return workspace custody after a delegated executor has delivered its
    /// result. Review and sealing belong to the owner and may happen later.
    pub fn return_attempt(&self, lease: &ExecutionLease, actor: &ActorRef) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let mut item = self.load(&lease.work_id)?;
        if item
            .attempt(&lease.attempt_id)
            .is_some_and(|a| a.state == AttemptState::Completed && a.lease.is_none())
        {
            return Ok(item);
        }
        self.fence(&item, lease)?;
        self.end_attempt(
            &mut item,
            &lease.attempt_id,
            AttemptState::Completed,
            RecoveryDisposition::NotResumable,
            actor,
        )?;
        self.transition_to_attempt_state(&mut item, None, actor)?;
        Ok(item)
    }

    /// Fail a running attempt (executor reported an error outcome).
    pub fn fail_attempt(
        &self,
        lease: &ExecutionLease,
        error: &str,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let mut item = self.load(&lease.work_id)?;
        self.fence(&item, lease)?;
        let attempt_id = lease.attempt_id.clone();
        self.end_attempt(
            &mut item,
            &attempt_id,
            AttemptState::Failed,
            RecoveryDisposition::RestartAllowed,
            actor,
        )?;
        self.transition_to_attempt_state(
            &mut item,
            Some(format!("attempt failed: {error}")),
            actor,
        )?;
        Ok(item)
    }

    /// Complete an attempt: seal the environment (checkpoint commit + evidence)
    /// and move to AwaitingReview. Fencing: the presented lease must be the
    /// active lease for the active attempt.
    pub fn complete_attempt(
        &self,
        lease: &ExecutionLease,
        options: &SealOptions,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(&lease.work_id)?;
        let mut item = self.load(&lease.work_id)?;
        self.fence(&item, lease)?;

        let operation_id = OperationId::new();
        self.commit_event(
            &lease.work_id,
            actor,
            EventPayload::OperationStarted {
                operation_id: operation_id.clone(),
                kind: OperationKind::Seal,
                attempt_id: Some(lease.attempt_id.clone()),
            },
        )?;

        match self.seal_inner(&mut item, lease, options, &operation_id, actor) {
            Ok(()) => {
                self.end_attempt(
                    &mut item,
                    &lease.attempt_id,
                    AttemptState::Completed,
                    RecoveryDisposition::NotResumable,
                    actor,
                )?;
                let resulting_state = item.state_after_attempts();
                self.commit_event(
                    &lease.work_id,
                    actor,
                    EventPayload::OperationCommitted {
                        operation_id,
                        resulting_state,
                    },
                )?;
                self.transition_to_attempt_state(&mut item, None, actor)?;
                Ok(item)
            }
            Err(err) => {
                let _ = self.commit_event(
                    &lease.work_id,
                    actor,
                    EventPayload::OperationAborted {
                        operation_id,
                        reason: err.to_string(),
                    },
                );
                let _ = self.persist_fresh(&mut item);
                Err(err)
            }
        }
    }

    fn seal_inner(
        &self,
        item: &mut WorkItem,
        lease: &ExecutionLease,
        options: &SealOptions,
        operation_id: &OperationId,
        actor: &ActorRef,
    ) -> Result<()> {
        let env = item
            .environment_for_attempt(&lease.attempt_id)
            .cloned()
            .ok_or_else(|| ForgeError::EnvironmentDrift("no environment".into()))?;
        let attempt = item
            .attempt(&lease.attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(lease.attempt_id.clone()))?
            .clone();
        let policy = &item.policy;
        if !policy.checkpoint_capture_all {
            return Err(ForgeError::CaptureBlocked(
                "selective capture is not implemented; set checkpoint_capture_all = true".into(),
            ));
        }

        if env.kind == crate::model::EnvironmentKind::AttachedCheckout {
            self.verify_attached_checkout(item, &env)?;
        }

        let message = format!(
            "forge: checkpoint {} attempt {}",
            item.id.as_str(),
            attempt.seq
        );
        let author = options.author.clone().unwrap_or_default();

        let pre_changed = if env.kind == crate::model::EnvironmentKind::AttachedCheckout {
            self.workspace_changed_files(item, &env)?
        } else {
            self.worktree_changed_files(&env)?
        };
        let violations = crate::policy::evaluate_paths(policy, &pre_changed)?;
        let exclusions = crate::policy::capture_exclusions(policy, &pre_changed)?;
        let candidates: Vec<String> = pre_changed
            .iter()
            .map(|f| crate::policy::normalize_git_path(&f.path))
            .filter(|p| !exclusions.contains(p))
            .collect();
        let risks = crate::policy::assess_capture(policy, &env.worktree, &candidates)?;
        if !risks.is_empty() && (!policy.checkpoint_allow_risky_with_ack || !options.ack_risks) {
            return Err(ForgeError::CaptureBlocked(format!(
                "{} capture risk(s) require acknowledgment (first: {:?})",
                risks.len(),
                risks[0]
            )));
        }

        let sealed_head = if env.kind == crate::model::EnvironmentKind::AttachedCheckout {
            let snapshot = self.git.snapshot_worktree(
                &env.worktree,
                &env.baseline_oid,
                &self.attached_index_path(&item.id),
                &message,
                &author,
                &exclusions,
            )?;
            self.git.set_ref(
                &env.worktree,
                &Self::attached_snapshot_ref(&item.id),
                &snapshot,
            )?;
            snapshot
        } else {
            self.git.commit_checkpoint_with_exclusions(
                &env.worktree,
                &message,
                &author,
                &exclusions,
            )?
        };
        self.commit_event(
            &item.id,
            actor,
            EventPayload::OperationSideEffect {
                operation_id: operation_id.clone(),
                effect: SideEffect::CheckpointCommitCreated {
                    branch: env.branch.clone(),
                    oid: sealed_head.clone(),
                },
            },
        )?;

        let evidence =
            self.capture_evidence(item, &env, &attempt, &sealed_head, violations, risks)?;
        if let Some(att) = item.attempt_mut(&lease.attempt_id) {
            att.evidence_id = Some(evidence.evidence_id.clone());
        }
        self.commit_event(
            &item.id,
            actor,
            EventPayload::EvidenceSealed {
                attempt_id: lease.attempt_id.clone(),
                evidence_id: evidence.evidence_id.clone(),
                evidence_digest: evidence.bundle_digest.clone().unwrap(),
            },
        )?;
        Ok(())
    }

    /// Changed files in the worktree right now (porcelain view), normalized
    /// and with `.git` internals filtered out.
    pub(crate) fn worktree_changed_files(&self, env: &GovernedEnv) -> Result<Vec<ChangedFile>> {
        let entries = self.git.status_porcelain(&env.worktree)?;
        Ok(self.changed_files_from_porcelain(&env.worktree, entries))
    }

    /// Bounded advisory names for Coder. Full policy, sealing and review paths
    /// must continue to use workspace_changed_files.
    pub fn workspace_changed_paths_preview(
        &self,
        item: &WorkItem,
        env: &GovernedEnv,
        limit: usize,
    ) -> Result<(Vec<String>, bool)> {
        if env.kind != crate::model::EnvironmentKind::AttachedCheckout {
            return self.git.changed_paths_preview(&env.worktree, None, limit);
        }
        if !item.uses_attached_checkout() {
            return Err(ForgeError::EnvironmentDrift(
                "attached environment is not authorized by the work item".into(),
            ));
        }
        self.git.changed_paths_preview(
            &env.worktree,
            Some((&env.baseline_oid, &self.attached_index_path(&item.id))),
            limit,
        )
    }

    /// Files changed inside this project's authority boundary. For an attached
    /// checkout, the boundary begins at the immutable filesystem snapshot made
    /// when the user attached Coder, so pre-existing dirty files stay out of
    /// the project's live Changes view.
    pub fn workspace_changed_files(
        &self,
        item: &WorkItem,
        env: &GovernedEnv,
    ) -> Result<Vec<ChangedFile>> {
        if env.kind != crate::model::EnvironmentKind::AttachedCheckout {
            return self.worktree_changed_files(env);
        }
        if !item.uses_attached_checkout() {
            return Err(ForgeError::EnvironmentDrift(
                "attached environment is not authorized by the work item".into(),
            ));
        }
        let entries = self.git.status_against_tree(
            &env.worktree,
            &env.baseline_oid,
            &self.attached_index_path(&item.id),
        )?;
        Ok(self.changed_files_from_porcelain(&env.worktree, entries))
    }

    fn changed_files_from_porcelain(
        &self,
        worktree: &Path,
        entries: Vec<crate::git::PorcelainEntry>,
    ) -> Vec<ChangedFile> {
        entries
            .into_iter()
            .filter(|entry| entry.kind != crate::git::PorcelainKind::Ignored)
            .filter_map(|entry| {
                let path = crate::policy::normalize_git_path(&entry.path);
                if crate::policy::is_git_internal(&path) {
                    return None;
                }
                let status = match entry.kind {
                    crate::git::PorcelainKind::Untracked => ChangeStatus::Untracked,
                    crate::git::PorcelainKind::Unmerged => ChangeStatus::Unmerged,
                    crate::git::PorcelainKind::RenameOrCopy => {
                        if entry.xy.as_deref().unwrap_or_default().starts_with('C') {
                            ChangeStatus::Copied
                        } else {
                            ChangeStatus::Renamed
                        }
                    }
                    _ => {
                        let xy = entry.xy.as_deref().unwrap_or_default();
                        if xy.contains('A') {
                            ChangeStatus::Added
                        } else if xy.contains('D') {
                            ChangeStatus::Deleted
                        } else if xy.contains('T') {
                            ChangeStatus::TypeChanged
                        } else {
                            ChangeStatus::Modified
                        }
                    }
                };
                let (is_binary, byte_size) = file_facts(&worktree.join(&path));
                Some(ChangedFile {
                    path,
                    status,
                    old_path: entry.orig_path,
                    is_binary,
                    byte_size,
                })
            })
            .collect()
    }

    pub(crate) fn changed_files_between(
        &self,
        env: &GovernedEnv,
        from: &crate::model::GitOid,
        to: &crate::model::GitOid,
    ) -> Result<Vec<ChangedFile>> {
        Ok(self
            .git
            .diff_name_status(&env.worktree, from, to)?
            .into_iter()
            .map(|entry| {
                let path = crate::policy::normalize_git_path(&entry.path);
                let (is_binary, byte_size) = file_facts(&env.worktree.join(&path));
                ChangedFile {
                    path,
                    status: match entry.status {
                        'A' => ChangeStatus::Added,
                        'D' => ChangeStatus::Deleted,
                        'T' => ChangeStatus::TypeChanged,
                        'R' => ChangeStatus::Renamed,
                        'C' => ChangeStatus::Copied,
                        _ => ChangeStatus::Modified,
                    },
                    old_path: entry.orig_path,
                    is_binary,
                    byte_size,
                }
            })
            .collect())
    }

    pub(crate) fn capture_evidence(
        &self,
        item: &WorkItem,
        env: &GovernedEnv,
        attempt: &Attempt,
        sealed_head: &crate::model::GitOid,
        violations: Vec<PolicyViolation>,
        risks: Vec<CaptureRisk>,
    ) -> Result<EvidenceManifest> {
        let evidence_dir = self
            .store
            .item_dir(&item.id)
            .join("attempts")
            .join(attempt.seq.to_string())
            .join("evidence");
        std::fs::create_dir_all(&evidence_dir)?;

        let patch_digest = self.git.diff_binary_to_file(
            &env.worktree,
            &env.baseline_oid,
            sealed_head,
            &evidence_dir.join("patch.diff"),
        )?;

        // Adapters own command/transcript capture; Forge only guarantees the
        // files exist so digests are well-defined.
        let commands_path = evidence_dir.join("commands.jsonl");
        if !commands_path.exists() {
            std::fs::write(&commands_path, b"")?;
        }
        let commands = std::fs::read(&commands_path)?;
        let (compact_receipts, compact_receipt_rejections, receipts_truncated) =
            compact_evidence_receipts(&commands, &item.id);
        let compact_receipts_json = serde_json::to_vec_pretty(&compact_receipts)?;
        std::fs::write(evidence_dir.join("receipts.json"), &compact_receipts_json)?;

        let (symlinks, nested_repos) = crate::policy::scan_worktree(&env.worktree)?;
        let submodule_state = self
            .git
            .submodule_pins(&env.worktree, &env.baseline_oid)
            .unwrap_or_default();
        let submodules: Vec<String> = submodule_state.iter().map(|s| s.path.clone()).collect();
        let policy = PolicyReport {
            violations,
            capture_risks: risks,
            symlinks,
            submodules,
            nested_repos,
        };
        let policy_json = serde_json::to_vec_pretty(&policy)?;
        std::fs::write(evidence_dir.join("policy.json"), &policy_json)?;

        // Post-commit committed view: exact baseline → sealed head.
        let name_status =
            self.git
                .diff_name_status(&env.worktree, &env.baseline_oid, sealed_head)?;
        let changed_files: Vec<ChangedFile> = name_status
            .into_iter()
            .map(|ns| {
                let path = crate::policy::normalize_git_path(&ns.path);
                let (is_binary, byte_size) = file_facts(&env.worktree.join(&path));
                ChangedFile {
                    path,
                    status: match ns.status {
                        'A' => ChangeStatus::Added,
                        'D' => ChangeStatus::Deleted,
                        'T' => ChangeStatus::TypeChanged,
                        'R' => ChangeStatus::Renamed,
                        'C' => ChangeStatus::Copied,
                        _ => ChangeStatus::Modified,
                    },
                    old_path: ns.orig_path,
                    is_binary,
                    byte_size,
                }
            })
            .collect();

        let provenance = self.seal_edit_provenance(item, env, sealed_head, &changed_files);
        let provenance_json = serde_json::to_vec_pretty(&provenance)?;
        std::fs::write(
            evidence_dir.join(crate::provenance::SEALED_PROVENANCE_FILE),
            &provenance_json,
        )?;

        let current_base_oid = match &item.target {
            WorkTarget::Git(t) => self.git.resolve_base_oid(&t.repo_path, &t.base_ref)?,
        };
        let evidence_base_oid = if env.kind == crate::model::EnvironmentKind::AttachedCheckout {
            match &item.target {
                WorkTarget::Git(target) => &target.base_oid,
            }
        } else {
            &env.baseline_oid
        };
        let mut manifest = EvidenceManifest {
            schema_version: MODEL_SCHEMA_VERSION,
            evidence_id: EvidenceId::new(),
            attempt_id: attempt.id.clone(),
            baseline_oid: env.baseline_oid.clone(),
            sealed_head_oid: sealed_head.clone(),
            current_base_oid: current_base_oid.clone(),
            base_advanced: current_base_oid != *evidence_base_oid,
            patch_digest: Digest::from_hex(patch_digest),
            command_log_digest: Digest::sha256_hex(&commands),
            policy_report_digest: Digest::sha256_hex(&policy_json),
            compact_receipts_digest: Some(Digest::sha256_hex(&compact_receipts_json)),
            compact_receipt_count: u64::try_from(compact_receipts.len()).unwrap_or(u64::MAX),
            compact_receipt_rejections,
            changed_files,
            edit_provenance_digest: Some(Digest::sha256_hex(&provenance_json)),
            submodule_state,
            truncated: receipts_truncated,
            sealed_at: Utc::now(),
            bundle_digest: None,
        };
        // Canonical digest: fixed-order serialization with the digest field
        // absent, SHA-256.
        let canonical = serde_json::to_vec(&manifest)?;
        manifest.bundle_digest = Some(Digest::sha256_hex(&canonical));
        std::fs::write(
            evidence_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        Ok(manifest)
    }

    // ------------------------------------------------------------------
    // Review & dispositions
    // ------------------------------------------------------------------

    /// Record a review decision. The decision binds to exact evidence and
    /// exact Git state; it is re-verified at disposition time.
    pub fn decide(
        &self,
        work_id: &WorkId,
        decision: ReviewDecision,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        expect_state(&item, WorkState::AwaitingReview, "record review decision")?;
        if item.uses_attached_checkout() && decision.strategy != IntegrationStrategy::KeepCheckout {
            return Err(ForgeError::DecisionInvalid {
                reason: "attached checkout review must keep the already-present files".into(),
            });
        }
        if !item.uses_attached_checkout() && decision.strategy == IntegrationStrategy::KeepCheckout
        {
            return Err(ForgeError::DecisionInvalid {
                reason: "keep_checkout is only valid for an attached checkout".into(),
            });
        }
        if decision.strategy == IntegrationStrategy::FastForwardOnly {
            let target = git_target(&item)?;
            self.git
                .local_branch_oid(&target.repo_path, &target.base_ref)?;
        }
        item.review_decisions.push(decision.clone());
        self.commit_event(
            &item.id,
            actor,
            EventPayload::ReviewDecided {
                decision: Box::new(decision),
            },
        )?;
        self.persist_fresh(&mut item)?;
        Ok(item)
    }

    /// Apply an accepted decision. PreserveBranch touches nothing upstream —
    /// the reviewable branch is the durable outcome.
    pub fn apply_decision(
        &self,
        work_id: &WorkId,
        decision_id: &ReviewDecisionId,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        // Integration mutates the repository: repo lock before item lock.
        let probe = self.load(work_id)?;
        let repo_key = match &probe.environment {
            Some(env) => self.repo_lock_key(&env.repo.common_dir)?,
            None => self.repo_lock_key(&git_target(&probe)?.repo_path)?,
        };
        let _repo_lock = self.store.lock_repo(&repo_key)?;
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        expect_state(&item, WorkState::AwaitingReview, "apply decision")?;
        let decision = item
            .review_decisions
            .iter()
            .find(|d| &d.id == decision_id)
            .cloned()
            .ok_or_else(|| ForgeError::DecisionInvalid {
                reason: format!("no decision {decision_id}"),
            })?;

        self.verify_decision(&item, &decision)?;

        let operation_id = OperationId::new();
        self.transition(&mut item, WorkState::ApplyingDecision, None, actor)?;
        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationStarted {
                operation_id: operation_id.clone(),
                kind: OperationKind::Integrate,
                attempt_id: None,
            },
        )?;

        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationSideEffect {
                operation_id: operation_id.clone(),
                effect: SideEffect::IntegrationPrepared {
                    decision_id: decision.id.clone(),
                },
            },
        )?;

        let (disposition, detail) = match decision.strategy {
            IntegrationStrategy::PreserveBranch => (AcceptedDisposition::BranchPreserved, None),
            IntegrationStrategy::FastForwardOnly => {
                let checkout = match self.prepare_fast_forward(&item, &decision) {
                    Ok(checkout) => checkout,
                    Err(err) => {
                        let _ = self.commit_event(
                            work_id,
                            actor,
                            EventPayload::OperationAborted {
                                operation_id,
                                reason: err.to_string(),
                            },
                        );
                        // Base advanced or conflict: back to review, approval
                        // did not leak.
                        let _ = self.transition(&mut item, WorkState::AwaitingReview, None, actor);
                        return Err(err);
                    }
                };
                // From submission onward even an error can mean lost acknowledgement.
                // Leave the operation open for read-only boot reconciliation.
                let detail =
                    self.integrate_fast_forward(&item, &decision, &operation_id, actor, checkout)?;
                (AcceptedDisposition::BaseFastForwarded, Some(detail))
            }
            IntegrationStrategy::ExportPatch => {
                match self.integrate_export_patch(&item, &decision, &operation_id, actor) {
                    Ok(detail) => (AcceptedDisposition::PatchExported, Some(detail)),
                    Err(err) => {
                        let _ = self.commit_event(
                            work_id,
                            actor,
                            EventPayload::OperationAborted {
                                operation_id,
                                reason: err.to_string(),
                            },
                        );
                        let _ = self.transition(&mut item, WorkState::AwaitingReview, None, actor);
                        return Err(err);
                    }
                }
            }
            IntegrationStrategy::KeepCheckout => (
                AcceptedDisposition::CheckoutRetained,
                Some("reviewed changes already remain in the attached checkout".into()),
            ),
        };

        item.disposition = Some(disposition);
        self.commit_event(
            work_id,
            actor,
            EventPayload::DispositionApplied {
                disposition,
                detail,
            },
        )?;
        #[cfg(test)]
        interrupt_integration("disposition")?;
        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationCommitted {
                operation_id,
                resulting_state: WorkState::Accepted,
            },
        )?;
        #[cfg(test)]
        interrupt_integration("commit")?;
        self.transition(&mut item, WorkState::Accepted, None, actor)?;
        Ok(item)
    }

    fn prepare_fast_forward(
        &self,
        item: &WorkItem,
        decision: &ReviewDecision,
    ) -> Result<Option<PathBuf>> {
        let target = git_target(item)?;
        // Expected base OID: the approval authorizes integration against
        // exactly this base state.
        let current_base = self
            .git
            .local_branch_oid(&target.repo_path, &target.base_ref)?;
        if current_base != decision.expected_base_oid {
            return Err(ForgeError::BaseAdvanced {
                expected: decision.expected_base_oid.clone(),
                found: current_base,
            });
        }
        // The reviewed head must strictly descend from the base.
        if current_base == decision.reviewed_head_oid
            || !self.git.is_ancestor(
                &target.repo_path,
                &current_base,
                &decision.reviewed_head_oid,
            )?
        {
            return Err(ForgeError::DecisionInvalid {
                reason: "reviewed head does not descend from base — not fast-forwardable".into(),
            });
        }
        // Checked-out-base safety: if the base branch is checked out anywhere,
        // that checkout must be clean before we move its ref.
        let base_checkout = self
            .git
            .worktree_list(&target.repo_path)?
            .into_iter()
            .find(|(_, branch)| branch.as_deref() == Some(target.base_ref.as_str()))
            .map(|(path, _)| path);
        if let Some(checkout) = &base_checkout
            && !self.git.is_clean(checkout)?
        {
            return Err(ForgeError::EnvironmentDrift(format!(
                "base ref {} is checked out at {} with uncommitted changes",
                target.base_ref,
                checkout.display()
            )));
        }

        Ok(base_checkout)
    }

    fn integrate_fast_forward(
        &self,
        item: &WorkItem,
        decision: &ReviewDecision,
        operation_id: &OperationId,
        actor: &ActorRef,
        base_checkout: Option<PathBuf>,
    ) -> Result<String> {
        let target = git_target(item)?;
        let ref_name = format!("refs/heads/{}", target.base_ref);
        let witness = integration_witness(item, operation_id, decision)?;
        #[cfg(test)]
        interrupt_integration("before")?;
        self.git.witnessed_cas(
            &target.repo_path,
            &ref_name,
            &decision.expected_base_oid,
            &decision.reviewed_head_oid,
            &witness,
        )?;
        #[cfg(test)]
        interrupt_integration("after")?;
        self.commit_event(
            &item.id,
            actor,
            EventPayload::OperationSideEffect {
                operation_id: operation_id.clone(),
                effect: SideEffect::BaseRefAdvanced {
                    ref_name: ref_name.clone(),
                    old_oid: decision.expected_base_oid.clone(),
                    new_oid: decision.reviewed_head_oid.clone(),
                },
            },
        )?;
        #[cfg(test)]
        interrupt_integration("journal")?;
        // Sync the checked-out working tree to the moved ref.
        if let Some(checkout) = &base_checkout {
            self.git.reset_hard(checkout, &decision.reviewed_head_oid)?;
        }

        Ok(format!(
            "{} fast-forwarded {} → {}",
            ref_name, decision.expected_base_oid, decision.reviewed_head_oid
        ))
    }

    /// Export the reviewed work as a portable patch artifact under the item's
    /// disposition directory. Touches no refs.
    fn integrate_export_patch(
        &self,
        item: &WorkItem,
        decision: &ReviewDecision,
        operation_id: &OperationId,
        actor: &ActorRef,
    ) -> Result<String> {
        let env = item
            .environment_for_attempt(&decision.attempt_id)
            .ok_or_else(|| ForgeError::EnvironmentDrift("no environment".into()))?;
        let dir = self.store.item_dir(&item.id).join("dispositions");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("patch-{}.diff", decision.id.storage_key()));
        let digest = Digest::from_hex(self.git.diff_binary_to_file(
            &env.worktree,
            &decision.baseline_oid,
            &decision.reviewed_head_oid,
            &path,
        )?);
        self.commit_event(
            &item.id,
            actor,
            EventPayload::OperationSideEffect {
                operation_id: operation_id.clone(),
                effect: SideEffect::PatchExported {
                    path: path.clone(),
                    digest: digest.clone(),
                },
            },
        )?;
        Ok(format!("patch exported to {} ({digest})", path.display()))
    }

    /// Guarded discard: release any running attempts, remove worktrees/branches,
    /// then mark Discarded. Failed setup may also be released so an unusable
    /// project does not remain stuck in the user's repository catalog.
    pub fn discard(&self, work_id: &WorkId, actor: &ActorRef) -> Result<WorkItem> {
        self.discard_inner(work_id, actor, false)
    }

    /// Close idle work without cancelling an executor that acquired custody
    /// between the caller's observation and repository admission.
    pub fn discard_if_idle(&self, work_id: &WorkId, actor: &ActorRef) -> Result<WorkItem> {
        self.discard_inner(work_id, actor, true)
    }

    fn discard_inner(
        &self,
        work_id: &WorkId,
        actor: &ActorRef,
        require_idle: bool,
    ) -> Result<WorkItem> {
        let probe = self.load(work_id)?;
        let repo_key = match &probe.environment {
            Some(env) => self.repo_lock_key(&env.repo.common_dir)?,
            None => self.repo_lock_key(&git_target(&probe)?.repo_path)?,
        };
        let _repo_lock = self.store.lock_repo(&repo_key)?;
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        match item.state {
            WorkState::Draft
            | WorkState::Ready
            | WorkState::Executing
            | WorkState::AwaitingReview
            | WorkState::Failed => {}
            state => {
                return Err(ForgeError::InvalidState {
                    work_id: work_id.clone(),
                    state,
                    action: "discard",
                });
            }
        }

        if require_idle && item.has_active_attempts() {
            return Err(ForgeError::WorkspaceBusy(
                "stop the active executor before discarding this undertaking".into(),
            ));
        }

        // A user-owned checkout is not reclaimable containment. Its executor
        // must acknowledge cancellation before Forge releases the boundary;
        // otherwise a live process could keep editing after the item closes.
        if item.uses_attached_checkout() && item.has_active_attempts() {
            return Err(ForgeError::WorkspaceBusy(
                "current checkout still has an active executor; stop it before closing the project"
                    .into(),
            ));
        }

        // Owner-initiated teardown: interrupt active attempts before deleting
        // worktrees so leases cannot keep Executing after discard.
        let active_ids: Vec<_> = item.active_attempt_ids().into_iter().cloned().collect();
        for attempt_id in &active_ids {
            if item.attempt(attempt_id).is_none() {
                continue;
            }
            self.end_attempt(
                &mut item,
                attempt_id,
                AttemptState::Interrupted,
                RecoveryDisposition::NotResumable,
                actor,
            )?;
        }
        if !active_ids.is_empty() {
            // Persist attempt endings without requiring Ready first — discard
            // continues below into Discarded.
            self.persist_fresh(&mut item)?;
        }

        let operation_id = OperationId::new();
        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationStarted {
                operation_id: operation_id.clone(),
                kind: OperationKind::Discard,
                attempt_id: None,
            },
        )?;
        let target = git_target(&item)?;
        let mut environments: Vec<GovernedEnv> = item
            .attempts
            .iter()
            .filter_map(|attempt| attempt.environment.clone())
            .collect();
        if let Some(environment) = item.environment.clone() {
            environments.push(environment);
        }
        environments.sort_by(|left, right| left.worktree.cmp(&right.worktree));
        environments.dedup_by(|left, right| left.worktree == right.worktree);
        for env in environments {
            match env.kind {
                crate::model::EnvironmentKind::GitWorktree => {
                    if env.worktree.exists() {
                        self.git.worktree_remove(&target.repo_path, &env.worktree)?;
                    }
                    self.commit_event(
                        work_id,
                        actor,
                        EventPayload::OperationSideEffect {
                            operation_id: operation_id.clone(),
                            effect: SideEffect::WorktreeRemoved {
                                path: env.worktree.clone(),
                            },
                        },
                    )?;
                    if self.git.branch_exists(&target.repo_path, &env.branch) {
                        self.git.branch_delete(&target.repo_path, &env.branch)?;
                    }
                    self.commit_event(
                        work_id,
                        actor,
                        EventPayload::OperationSideEffect {
                            operation_id: operation_id.clone(),
                            effect: SideEffect::BranchRemoved {
                                branch: env.branch.clone(),
                            },
                        },
                    )?;
                }
                crate::model::EnvironmentKind::AttachedCheckout => {
                    // Closing attached work releases only Forge metadata. The
                    // checkout, branch, index, and files are principal-owned.
                    if env.worktree.exists() {
                        let _ = self
                            .git
                            .delete_ref(&env.worktree, &Self::attached_snapshot_ref(work_id));
                    }
                }
            }
        }
        self.commit_event(
            work_id,
            actor,
            EventPayload::OperationCommitted {
                operation_id,
                resulting_state: WorkState::Discarded,
            },
        )?;
        self.transition(&mut item, WorkState::Discarded, None, actor)?;
        Ok(item)
    }

    /// Recover only legacy targets whose base_ref is the captured full OID.
    /// No refs, evidence, attempts or candidate commits are modified. A single
    /// append atomically replaces the target and revokes every old decision.
    #[allow(clippy::too_many_arguments)]
    pub fn repair_git_target(
        &self,
        work_id: &WorkId,
        expected_old_ref: &str,
        expected_baseline: &GitOid,
        branch: &str,
        reason: &str,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        if actor.kind != ActorKind::User {
            return Err(ForgeError::PolicyViolation(
                "only the work owner may repair its target".into(),
            ));
        }
        self.repair_git_target_for_owner(
            work_id,
            &actor.id,
            expected_old_ref,
            expected_baseline,
            branch,
            reason,
            actor,
        )
    }

    /// Native owner adapters supply authenticated ownership separately from
    /// session/turn actor attribution. Never expose the owner as model input.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn repair_git_target_for_owner(
        &self,
        work_id: &WorkId,
        owner: &str,
        expected_old_ref: &str,
        expected_baseline: &GitOid,
        branch: &str,
        reason: &str,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let probe = self.load(work_id)?;
        let _repo_lock = self
            .store
            .lock_repo(&self.repo_lock_key(&git_target(&probe)?.repo_path)?)?;
        let _item_lock = self.store.lock_item(work_id)?;
        let item = self.load(work_id)?;
        if owner.is_empty() || owner != item.owner {
            return Err(ForgeError::PolicyViolation(
                "only the work owner may repair its target".into(),
            ));
        }
        if item.has_active_attempts()
            || item.attempts.iter().any(|a| {
                a.state == AttemptState::Running || a.lease.is_some() || a.ended_at.is_none()
            })
        {
            return Err(ForgeError::AttemptAlreadyRunning(work_id.clone()));
        }
        expect_state(&item, WorkState::AwaitingReview, "repair git target")?;
        let target = git_target(&item)?;
        if item.uses_attached_checkout()
            || target.base_ref != expected_old_ref
            || target.base_oid != *expected_baseline
            || target.base_ref != target.base_oid.as_str()
            || reason.trim().is_empty()
        {
            return Err(ForgeError::DecisionInvalid {
                reason:
                    "repair requires the exact legacy OID target, baseline and a nonempty reason"
                        .into(),
            });
        }
        for attempt in &item.attempts {
            if let Some(env) = item.environment_for_attempt(&attempt.id)
                && env.baseline_oid != *expected_baseline
            {
                return Err(ForgeError::DecisionInvalid {
                    reason: "attempt baseline differs from repair baseline".into(),
                });
            }
        }
        let found = self.git.local_branch_oid(&target.repo_path, branch)?;
        if found != *expected_baseline {
            return Err(ForgeError::BaseAdvanced {
                expected: expected_baseline.clone(),
                found,
            });
        }
        self.commit_event(
            work_id,
            actor,
            EventPayload::GitTargetRepaired {
                old_base_ref: expected_old_ref.to_string(),
                branch: branch.to_string(),
                baseline_oid: expected_baseline.clone(),
                invalidated_decisions: item.review_decisions.iter().map(|d| d.id.clone()).collect(),
                reason: reason.to_string(),
            },
        )?;
        self.load(work_id)
    }

    /// Invalidate a recorded decision (head moved, evidence superseded, human
    /// reversal). The item stays in AwaitingReview.
    pub fn invalidate_decision(
        &self,
        work_id: &WorkId,
        decision_id: &ReviewDecisionId,
        reason: &str,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        item.review_decisions.retain(|d| &d.id != decision_id);
        self.commit_event(
            work_id,
            actor,
            EventPayload::DecisionInvalidated {
                decision_id: decision_id.clone(),
                reason: reason.to_string(),
            },
        )?;
        self.persist_fresh(&mut item)?;
        Ok(item)
    }

    /// Return reviewed work to Ready so the user can make a follow-up change.
    /// The sealed commit and evidence remain immutable and therefore provide a
    /// recovery point for anything changed during the new attempt.
    pub fn reopen_for_changes(
        &self,
        work_id: &WorkId,
        reason: &str,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        self.reopen_for_changes_locked(work_id, reason, actor)
    }

    fn reopen_for_changes_locked(
        &self,
        work_id: &WorkId,
        reason: &str,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let mut item = self.load(work_id)?;
        expect_state(&item, WorkState::AwaitingReview, "request review changes")?;
        for decision in std::mem::take(&mut item.review_decisions) {
            self.commit_event(
                work_id,
                actor,
                EventPayload::DecisionInvalidated {
                    decision_id: decision.id,
                    reason: reason.to_string(),
                },
            )?;
        }
        self.transition(&mut item, WorkState::Ready, Some(reason.to_string()), actor)?;
        Ok(item)
    }

    /// Add a line-anchored review comment while the item awaits review.
    #[allow(clippy::too_many_arguments)] // comment placement fields travel together
    pub fn add_review_comment(
        &self,
        work_id: &WorkId,
        evidence_id: EvidenceId,
        attempt_id: Option<AttemptId>,
        path: impl Into<String>,
        side: impl Into<String>,
        start_line: u32,
        end_line: u32,
        anchor_text: Option<String>,
        body: impl Into<String>,
        parent_id: Option<ReviewCommentId>,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        expect_state(&item, WorkState::AwaitingReview, "add review comment")?;

        let path = path.into();
        let side = side.into();
        let body = body.into();
        if path.trim().is_empty() {
            return Err(ForgeError::Store("review comment path is required".into()));
        }
        if side != "new" && side != "old" {
            return Err(ForgeError::Store(
                "review comment side must be \"new\" or \"old\"".into(),
            ));
        }
        if start_line == 0 || end_line == 0 || end_line < start_line {
            return Err(ForgeError::Store(
                "review comment line range is invalid".into(),
            ));
        }
        if body.trim().is_empty() {
            return Err(ForgeError::Store("review comment body is required".into()));
        }

        let attempt = match attempt_id {
            Some(id) => item.attempt(&id).ok_or(ForgeError::AttemptNotFound(id))?,
            None => item
                .attempts
                .iter()
                .rev()
                .find(|a| a.evidence_id.as_ref() == Some(&evidence_id))
                .ok_or_else(|| {
                    ForgeError::Store("evidence_id does not match a sealed attempt".into())
                })?,
        };
        if attempt.evidence_id.as_ref() != Some(&evidence_id) {
            return Err(ForgeError::Store(
                "attempt does not own the given evidence_id".into(),
            ));
        }
        let attempt_id = attempt.id.clone();

        let id = ReviewCommentId::new();
        let (thread_id, parent_id) = if let Some(parent_id) = parent_id {
            let parent = item
                .review_comments
                .iter()
                .find(|c| c.id == parent_id)
                .ok_or_else(|| {
                    ForgeError::Store(format!("parent comment {parent_id} not found"))
                })?;
            if parent.evidence_id != evidence_id {
                return Err(ForgeError::Store(
                    "parent comment belongs to different evidence".into(),
                ));
            }
            (parent.thread_id.clone(), Some(parent_id))
        } else {
            (id.clone(), None)
        };

        let anchor_digest = anchor_text
            .as_deref()
            .map(anchor_digest_for)
            .unwrap_or_default();
        let comment = ReviewComment {
            id,
            thread_id,
            parent_id,
            evidence_id,
            attempt_id,
            path,
            side,
            start_line,
            end_line,
            anchor_digest,
            anchor_text,
            body,
            actor: actor.clone(),
            created_at: Utc::now(),
            resolved_at: None,
            resolved_by: None,
        };
        item.review_comments.push(comment.clone());
        self.commit_event(
            &item.id,
            actor,
            EventPayload::ReviewCommentAdded {
                comment: Box::new(comment),
            },
        )?;
        self.persist_fresh(&mut item)?;
        Ok(item)
    }

    /// Mark a review comment resolved.
    pub fn resolve_review_comment(
        &self,
        work_id: &WorkId,
        comment_id: &ReviewCommentId,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        let comment = item
            .review_comments
            .iter_mut()
            .find(|c| &c.id == comment_id)
            .ok_or_else(|| ForgeError::Store(format!("review comment {comment_id} not found")))?;
        let resolved_at = Utc::now();
        comment.resolved_at = Some(resolved_at);
        comment.resolved_by = Some(actor.clone());
        self.commit_event(
            &item.id,
            actor,
            EventPayload::ReviewCommentResolved {
                comment_id: comment_id.clone(),
                resolved_by: actor.clone(),
                resolved_at,
            },
        )?;
        self.persist_fresh(&mut item)?;
        Ok(item)
    }

    /// Update a review comment body (re-appends as ReviewCommentAdded upsert).
    pub fn update_review_comment_body(
        &self,
        work_id: &WorkId,
        comment_id: &ReviewCommentId,
        body: impl Into<String>,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        let body = body.into();
        if body.trim().is_empty() {
            return Err(ForgeError::Store("review comment body is required".into()));
        }
        let comment = item
            .review_comments
            .iter_mut()
            .find(|c| &c.id == comment_id)
            .ok_or_else(|| ForgeError::Store(format!("review comment {comment_id} not found")))?;
        comment.body = body;
        let updated = comment.clone();
        self.commit_event(
            &item.id,
            actor,
            EventPayload::ReviewCommentAdded {
                comment: Box::new(updated),
            },
        )?;
        self.persist_fresh(&mut item)?;
        Ok(item)
    }

    /// Delete a review comment.
    pub fn delete_review_comment(
        &self,
        work_id: &WorkId,
        comment_id: &ReviewCommentId,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        let before = item.review_comments.len();
        item.review_comments.retain(|c| &c.id != comment_id);
        if item.review_comments.len() == before {
            return Err(ForgeError::Store(format!(
                "review comment {comment_id} not found"
            )));
        }
        self.commit_event(
            &item.id,
            actor,
            EventPayload::ReviewCommentDeleted {
                comment_id: comment_id.clone(),
            },
        )?;
        self.persist_fresh(&mut item)?;
        Ok(item)
    }

    /// Record that changes were requested, then reopen the item to Ready.
    pub fn request_changes(
        &self,
        work_id: &WorkId,
        evidence_id: EvidenceId,
        evidence_digest: Digest,
        summary: Option<String>,
        comment_ids: Option<Vec<ReviewCommentId>>,
        actor: &ActorRef,
    ) -> Result<WorkItem> {
        let _item_lock = self.store.lock_item(work_id)?;
        let mut item = self.load(work_id)?;
        expect_state(&item, WorkState::AwaitingReview, "request changes")?;

        let attempt = item
            .attempts
            .iter()
            .rev()
            .find(|a| a.evidence_id.as_ref() == Some(&evidence_id))
            .ok_or_else(|| {
                ForgeError::Store("evidence_id does not match a sealed attempt".into())
            })?;
        let attempt_id = attempt.id.clone();

        if let Some(ids) = comment_ids.as_ref() {
            for id in ids {
                let found = item
                    .review_comments
                    .iter()
                    .any(|c| &c.id == id && c.evidence_id == evidence_id);
                if !found {
                    return Err(ForgeError::Store(format!(
                        "review comment {id} not found for evidence"
                    )));
                }
            }
        }

        let unresolved: Vec<&ReviewComment> = item
            .review_comments
            .iter()
            .filter(|c| c.evidence_id == evidence_id && c.resolved_at.is_none())
            .collect();
        let revision_brief = compose_revision_brief(unresolved, summary.as_deref());
        let selected_ids = comment_ids.unwrap_or_else(|| {
            item.review_comments
                .iter()
                .filter(|c| c.evidence_id == evidence_id && c.resolved_at.is_none())
                .map(|c| c.id.clone())
                .collect()
        });

        let request = ChangesRequested {
            id: ChangesRequestedId::new(),
            actor: actor.clone(),
            attempt_id,
            evidence_id,
            evidence_digest,
            comment_ids: selected_ids,
            summary,
            revision_brief: revision_brief.clone(),
            decided_at: Utc::now(),
        };
        item.changes_requested.push(request.clone());
        self.commit_event(
            &item.id,
            actor,
            EventPayload::ChangesRequested {
                request: Box::new(request),
            },
        )?;
        self.persist_fresh(&mut item)?;

        let reason = if revision_brief.trim().is_empty() {
            "Changes requested".to_owned()
        } else {
            revision_brief
        };
        self.reopen_for_changes_locked(work_id, &reason, actor)
    }

    /// Evidence-bound re-verification — the authorization boundary. Approval
    /// authorizes exactly one sealed state, never "whatever is there now".
    pub(crate) fn verify_decision(&self, item: &WorkItem, decision: &ReviewDecision) -> Result<()> {
        if item.has_active_attempts() {
            return Err(ForgeError::DecisionInvalid {
                reason: "an attempt is still active".into(),
            });
        }
        let env = item
            .environment_for_attempt(&decision.attempt_id)
            .ok_or_else(|| ForgeError::DecisionInvalid {
                reason: "no environment".into(),
            })?;
        if env.generation != decision.environment_generation {
            return Err(ForgeError::DecisionInvalid {
                reason: "environment generation changed since decision".into(),
            });
        }
        let manifest = self.read_evidence_manifest(item, decision)?;
        if manifest.evidence_id != decision.evidence_id
            || manifest.baseline_oid != decision.baseline_oid
            || manifest.sealed_head_oid != decision.reviewed_head_oid
        {
            return Err(ForgeError::DecisionInvalid {
                reason: "review coordinates do not match the sealed evidence".into(),
            });
        }
        let stored = manifest
            .bundle_digest
            .clone()
            .ok_or_else(|| ForgeError::DecisionInvalid {
                reason: "evidence manifest has no digest".into(),
            })?;
        if stored != decision.evidence_digest {
            return Err(ForgeError::EvidenceMismatch {
                expected: decision.evidence_digest.clone(),
                found: stored,
            });
        }
        let attempt = item
            .attempt(&decision.attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(decision.attempt_id.clone()))?;
        let policy_path = self
            .store
            .item_dir(&item.id)
            .join("attempts")
            .join(attempt.seq.to_string())
            .join("evidence")
            .join("policy.json");
        let policy_bytes = std::fs::read(&policy_path)?;
        if Digest::sha256_hex(&policy_bytes) != manifest.policy_report_digest {
            return Err(ForgeError::DecisionInvalid {
                reason: "sealed policy evidence changed since capture".into(),
            });
        }
        let report: PolicyReport = serde_json::from_slice(&policy_bytes)?;
        if env.kind == crate::model::EnvironmentKind::AttachedCheckout {
            self.verify_attached_checkout(item, env)?;
            let current_changes = self.workspace_changed_files(item, env)?;
            let exclusions = crate::policy::capture_exclusions(&item.policy, &current_changes)?;
            let candidates = current_changes
                .iter()
                .map(|file| crate::policy::normalize_git_path(&file.path))
                .filter(|path| !exclusions.contains(path))
                .collect::<Vec<_>>();
            let risks = crate::policy::assess_capture(&item.policy, &env.worktree, &candidates)?;
            if risks != report.capture_risks {
                return Err(ForgeError::EnvironmentDrift(
                    "attached checkout capture risks changed after review; review the latest files again"
                        .into(),
                ));
            }
            let current_tree = self.git.write_worktree_tree(
                &env.worktree,
                &env.baseline_oid,
                &self.attached_index_path(&item.id),
                &exclusions,
            )?;
            let reviewed_tree = self
                .git
                .tree_oid(&env.worktree, &decision.reviewed_head_oid)?;
            if current_tree != reviewed_tree {
                return Err(ForgeError::EnvironmentDrift(
                    "attached checkout changed after review; review the latest files again".into(),
                ));
            }
        } else {
            let head = self.git.head_oid(&env.worktree)?;
            if head != decision.reviewed_head_oid {
                return Err(ForgeError::EnvironmentDrift(format!(
                    "head moved since review: {} != {}",
                    head.as_str(),
                    decision.reviewed_head_oid.as_str()
                )));
            }
            if !self.git.is_clean(&env.worktree)? {
                return Err(ForgeError::EnvironmentDrift(
                    "worktree dirty after seal".into(),
                ));
            }
        }
        // Every policy violation in the sealed evidence must be explicitly
        // acknowledged by the decision.
        for violation in &report.violations {
            if !decision.acknowledged_violations.contains(&violation.id) {
                return Err(ForgeError::PolicyViolation(format!(
                    "violation {} ({}) is not acknowledged by the decision",
                    violation.id, violation.rule
                )));
            }
        }
        Ok(())
    }

    fn read_evidence_manifest(
        &self,
        item: &WorkItem,
        decision: &ReviewDecision,
    ) -> Result<EvidenceManifest> {
        self.read_attempt_evidence_manifest(item, &decision.attempt_id)
    }

    fn read_attempt_evidence_manifest(
        &self,
        item: &WorkItem,
        attempt_id: &AttemptId,
    ) -> Result<EvidenceManifest> {
        let attempt = item
            .attempt(attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(attempt_id.clone()))?;
        let evidence_id = attempt.evidence_id.as_ref().ok_or_else(|| {
            ForgeError::Store(format!("attempt {attempt_id} has no sealed evidence"))
        })?;
        let path = self
            .store
            .item_dir(&item.id)
            .join("attempts")
            .join(attempt.seq.to_string())
            .join("evidence")
            .join("manifest.json");
        let raw = std::fs::read_to_string(&path)?;
        let manifest: EvidenceManifest = serde_json::from_str(&raw)?;
        if &manifest.attempt_id != attempt_id || &manifest.evidence_id != evidence_id {
            return Err(ForgeError::Store(format!(
                "sealed evidence identity does not match attempt {attempt_id}"
            )));
        }
        if manifest.bundle_digest.is_none() {
            return Err(ForgeError::Store(format!(
                "sealed evidence for attempt {attempt_id} has no bundle digest"
            )));
        }
        Ok(manifest)
    }

    // ------------------------------------------------------------------
    // Internals
    // ------------------------------------------------------------------

    /// Stable lock key for a repository path: hash the canonical Git common
    /// directory so a repository, its subdirectories, and all of its worktrees
    /// share one lock.
    fn repo_lock_key(&self, repo_path: &Path) -> Result<String> {
        let lock_path = self
            .git
            .repo_identity(repo_path)
            .map(|identity| identity.common_dir)
            .unwrap_or_else(|_| {
                std::fs::canonicalize(repo_path).unwrap_or_else(|_| repo_path.to_path_buf())
            });
        let digest = Digest::sha256_hex(lock_path.to_string_lossy().as_bytes());
        Ok(digest.as_str()[..16].to_string())
    }

    /// Next fencing generation for a work item: one more than the number of
    /// leases ever acquired (the event log is the source of truth, so this
    /// survives restarts).
    fn next_lease_generation(&self, work_id: &WorkId) -> Result<u64> {
        Ok(self.store.cached_tail(work_id)?.lease_acquisitions + 1)
    }

    /// Fencing: the presented lease must be the active lease of its addressed
    /// attempt. A stale adapter cannot write into a newer lease or a peer.
    fn fence(&self, item: &WorkItem, presented: &ExecutionLease) -> Result<()> {
        if !item.active_attempt_ids().contains(&&presented.attempt_id) {
            return Err(ForgeError::AttemptNotFound(presented.attempt_id.clone()));
        }
        let attempt = item
            .attempt(&presented.attempt_id)
            .ok_or_else(|| ForgeError::AttemptNotFound(presented.attempt_id.clone()))?;
        let active = attempt
            .lease
            .as_ref()
            .ok_or_else(|| ForgeError::InvalidState {
                work_id: item.id.clone(),
                state: item.state,
                action: "mutate attempt (no active lease)",
            })?;
        if active.lease_id != presented.lease_id || active.generation != presented.generation {
            return Err(ForgeError::StaleLease {
                presented: presented.lease_id.clone(),
                presented_generation: presented.generation,
                active: active.lease_id.clone(),
                active_generation: active.generation,
            });
        }
        Ok(())
    }

    pub(crate) fn end_attempt(
        &self,
        item: &mut WorkItem,
        attempt_id: &crate::model::AttemptId,
        state: AttemptState,
        recovery: RecoveryDisposition,
        actor: &ActorRef,
    ) -> Result<()> {
        {
            let attempt = item
                .attempt_mut(attempt_id)
                .ok_or_else(|| ForgeError::AttemptNotFound(attempt_id.clone()))?;
            attempt.state = state;
            attempt.recovery = Some(recovery.clone());
            attempt.ended_at = Some(Utc::now());
            attempt.lease = None;
        }
        item.deactivate_attempt(attempt_id);
        self.commit_event(
            &item.id,
            actor,
            EventPayload::AttemptEnded {
                attempt_id: attempt_id.clone(),
                state,
                recovery,
            },
        )?;
        Ok(())
    }

    pub(crate) fn transition(
        &self,
        item: &mut WorkItem,
        to: WorkState,
        reason: Option<String>,
        actor: &ActorRef,
    ) -> Result<()> {
        let from = item.state;
        item.state = to;
        item.updated_at = Utc::now();
        let event = self.commit_event(
            &item.id,
            actor,
            EventPayload::StateChanged { from, to, reason },
        )?;
        self.persist(item, event.seq)?;
        Ok(())
    }

    pub(crate) fn transition_to_attempt_state(
        &self,
        item: &mut WorkItem,
        reason: Option<String>,
        actor: &ActorRef,
    ) -> Result<()> {
        let next = item.state_after_attempts();
        if item.state == next {
            self.persist_fresh(item)
        } else {
            self.transition(item, next, reason, actor)
        }
    }

    fn persist_fresh(&self, item: &mut WorkItem) -> Result<()> {
        item.updated_at = Utc::now();
        let seq = self.store.cached_last_seq(&item.id)?;
        self.persist(item, seq)
    }

    fn persist(&self, item: &WorkItem, applied_seq: u64) -> Result<()> {
        self.store.write_snapshot(item, applied_seq)?;
        if let Ok(handle) = self.owners.get_or_open(&self.store, &item.id)
            && let Ok(mut owner) = handle.lock()
        {
            crate::owner::mark_projection_clean(&mut owner, applied_seq);
            let _ = owner.sync_projection(item.clone());
            owner.dirty = false;
        }
        let receipt = crate::owner::ForgeCommitReceipt {
            work_id: item.id.clone(),
            item_generation: applied_seq,
            first_seq: applied_seq,
            last_seq: applied_seq,
            log_offset: self
                .store
                .remembered_tail(&item.id)
                .map(|tail| tail.last_offset)
                .unwrap_or(0),
            durability: medousa_store::DurabilityLevel::Synced,
            operation_generation: None,
            persistence: medousa_store::CommitReceipt::new(
                medousa_store::StoreKind::Forge,
                item.id.as_str(),
                applied_seq,
                medousa_store::DurabilityLevel::Synced,
                0,
            ),
        };
        if self.catalog.publish(item, &receipt).is_err() {
            self.catalog.invalidate();
        }
        Ok(())
    }
}

pub(crate) fn integration_witness(
    item: &WorkItem,
    op: &OperationId,
    d: &ReviewDecision,
) -> Result<String> {
    let target = git_target(item)?;
    let binding = serde_json::to_vec(&(
        &item.id,
        op,
        &target.base_ref,
        &d.id,
        &d.evidence_digest,
        &d.expected_base_oid,
        &d.reviewed_head_oid,
    ))?;
    Ok(format!(
        "refs/medousa/forge/integration/v1/{}",
        Digest::sha256_hex(&binding)
    ))
}

#[cfg(test)]
thread_local! { static STOP_INTEGRATION: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") }; }
#[cfg(test)]
fn interrupt_integration(point: &str) -> Result<()> {
    if STOP_INTEGRATION.get() == point {
        STOP_INTEGRATION.set("");
        return Err(ForgeError::Store("integration interrupted".into()));
    }
    Ok(())
}

pub(crate) fn git_target(item: &WorkItem) -> Result<GitWorkTarget> {
    match &item.target {
        WorkTarget::Git(t) => Ok(t.clone()),
    }
}

fn item_slug(item: &WorkItem) -> String {
    if item.slug.is_empty() {
        crate::slug::project_slug(&item.title)
    } else {
        item.slug.clone()
    }
}

fn expect_state(item: &WorkItem, expected: WorkState, action: &'static str) -> Result<()> {
    if item.state != expected {
        return Err(ForgeError::InvalidState {
            work_id: item.id.clone(),
            state: item.state,
            action,
        });
    }
    Ok(())
}

/// Fold / apply helpers live in [`crate::fold`]; re-exported for callers.
pub use crate::fold::{apply_payload, fold};

#[cfg(test)]
mod tests {
    mod automation;
    use super::*;
    use crate::git::CheckpointAuthor;
    use crate::model::{AttemptId, Digest};
    use std::fs;
    use tempfile::TempDir;

    struct Fixture {
        _repo_tmp: TempDir,
        _forge_tmp: TempDir,
        repo: PathBuf,
        forge_root: PathBuf,
        git: GitEngine,
        baseline: crate::model::GitOid,
    }

    fn fixture() -> Fixture {
        let repo_tmp = TempDir::new().unwrap();
        let repo = repo_tmp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let forge_tmp = TempDir::new().unwrap();
        let git = crate::git::isolated_git();
        git.run(&repo, &["init", "-b", "main", "--template="])
            .or_else(|_| git.run(&repo, &["init", "-b", "main"]))
            .unwrap();
        fs::write(repo.join("app.txt"), "v1\n").unwrap();
        git.run(&repo, &["add", "-A"]).unwrap();
        let baseline = git
            .commit_checkpoint(&repo, "initial", &CheckpointAuthor::default())
            .unwrap();
        Fixture {
            repo,
            forge_root: forge_tmp.path().to_path_buf(),
            git,
            baseline,
            _repo_tmp: repo_tmp,
            _forge_tmp: forge_tmp,
        }
    }

    fn actor() -> ActorRef {
        Forge::system_actor()
    }

    fn script_executor() -> ExecutorDescriptor {
        ExecutorDescriptor {
            kind: "script".into(),
            detail: serde_json::json!({"argv": ["sh", "-c", "echo done"]}),
        }
    }

    fn medousa_coder_executor(session_id: &str, turn_id: &str) -> ExecutorDescriptor {
        ExecutorDescriptor {
            kind: "medousa-coder".into(),
            detail: serde_json::json!({
                "session_id": session_id,
                "turn_id": turn_id,
            }),
        }
    }

    #[test]
    fn returned_assignment_releases_only_its_fenced_attempt_without_sealing() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("returns", "work", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (_, first) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let (_, second) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let mut stale = first.clone();
        stale.generation += 1;
        assert!(forge.return_attempt(&stale, &actor()).is_err());
        for _ in 0..2 {
            let item = forge.return_attempt(&first, &actor()).unwrap();
            assert_eq!(item.active_attempt_ids(), vec![&second.attempt_id]);
            assert_eq!(item.state, WorkState::Executing);
        }
        let item = forge.return_attempt(&second, &actor()).unwrap();
        assert_eq!(item.state, WorkState::Ready);
        assert!(
            item.attempts
                .iter()
                .all(|a| a.state == AttemptState::Completed && a.evidence_id.is_none())
        );
    }

    #[test]
    fn repository_lock_identity_is_shared_by_main_checkout_and_worktrees() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let worktree_parent = TempDir::new().unwrap();
        let worktree = worktree_parent.path().join("peer");
        fx.git
            .worktree_add(&fx.repo, &worktree, "peer", &fx.baseline)
            .unwrap();
        let nested = fx.repo.join("nested");
        fs::create_dir_all(&nested).unwrap();

        assert_eq!(
            forge.repo_lock_key(&fx.repo).unwrap(),
            forge.repo_lock_key(&worktree).unwrap()
        );
        assert_eq!(
            forge.repo_lock_key(&fx.repo).unwrap(),
            forge.repo_lock_key(&nested).unwrap()
        );
    }

    #[test]
    fn sibling_worktree_never_adopts_an_existing_directory() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("app build", "b", &fx.repo, "main", "user", &actor())
            .unwrap();
        let path = fx.repo.parent().unwrap().join(format!(
            "{}.app-build",
            Forge::worktree_prefix(&item.id, &fx.repo.canonicalize().unwrap())
        ));
        fs::create_dir(&path).unwrap();
        assert!(forge.provision(&item.id, &actor()).is_err());
        assert!(path.is_dir());
        assert!(fs::read_dir(&path).unwrap().next().is_none());
        assert_eq!(fx.git.worktree_list(&fx.repo).unwrap().len(), 1);
    }

    #[test]
    fn workspace_and_candidate_keep_cross_repository_paths_after_reopen() {
        // Same layout as Medousa/apps/medousa-native and its external RNDR crates.
        let root = TempDir::new().unwrap();
        let repo = root.path().join("projects/app");
        let package = Path::new("apps/native");
        let dependency = root.path().join("shared lib");
        fs::create_dir_all(repo.join(package)).unwrap();
        fs::create_dir(&dependency).unwrap();
        let git = crate::git::isolated_git();
        for checkout in [&repo, &dependency] {
            git.run(checkout, &["init", "-b", "main"]).unwrap();
        }
        fs::write(dependency.join("version"), "local dependency").unwrap();
        fs::write(
            repo.join(package).join("reference"),
            "../../../../shared lib/version",
        )
        .unwrap();
        for checkout in [&repo, &dependency] {
            git.run(checkout, &["add", "-A"]).unwrap();
            git.commit_checkpoint(checkout, "base", &CheckpointAuthor::default())
                .unwrap();
        }
        let store = root.path().join("data/forge");
        let forge = Forge::open(&store).unwrap();
        let item = forge
            .register("change app", "b", &repo, "main", "user", &actor())
            .unwrap();
        let project = forge.provision(&item.id, &actor()).unwrap();
        let primary = project.environment.unwrap().worktree;
        let forge = Forge::open(&store).unwrap();
        let (item, lease) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let candidate = &item
            .environment_for_attempt(&lease.attempt_id)
            .unwrap()
            .worktree;
        assert_ne!(candidate, &primary);
        fs::write(dependency.join("version"), "uncommitted dependency edit").unwrap();
        for checkout in [&primary, candidate] {
            let cwd = checkout.join(package);
            let reference = fs::read_to_string(cwd.join("reference")).unwrap();
            assert_eq!(
                fs::read_to_string(cwd.join(reference)).unwrap(),
                "uncommitted dependency edit"
            );
        }
        forge.discard(&item.id, &actor()).unwrap();
        assert!(!primary.exists());
        assert!(!candidate.exists());
        assert_eq!(
            fs::read_to_string(dependency.join("version")).unwrap(),
            "uncommitted dependency edit"
        );
    }

    /// The thin vertical slice, end to end:
    /// create → provision → attempt → complete → checkpoint → evidence →
    /// review → PreserveBranch → reopen → verify.
    #[test]
    fn vertical_slice_full_lifecycle() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();

        // Register
        let item = forge
            .register(
                "Fix app",
                "make app v2",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        assert_eq!(item.state, WorkState::Draft);
        let work_id = item.id.clone();

        // Provision
        let item = forge.provision(&work_id, &actor()).unwrap();
        assert_eq!(item.state, WorkState::Ready);
        let env = item.environment.clone().unwrap();
        assert_eq!(env.generation, 1);
        assert_eq!(env.baseline_oid, fx.baseline);
        assert!(env.worktree.join("app.txt").is_file());
        assert!(fx.git.branch_exists(&fx.repo, &env.branch));

        // Attempt
        let (item, lease) = forge
            .begin_attempt(&work_id, script_executor(), Some(1234), &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Executing);
        assert_eq!(lease.generation, 1);
        let attempt_id = lease.attempt_id.clone();

        // Executor does its work (Forge is not involved in execution).
        fs::write(env.worktree.join("app.txt"), "v2\n").unwrap();
        fs::write(env.worktree.join("notes.md"), "# notes\n").unwrap();

        // Complete → seal
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::AwaitingReview);
        assert!(item.active_attempt.is_none());
        let attempt = item.attempt(&attempt_id).unwrap();
        assert_eq!(attempt.state, AttemptState::Completed);
        let evidence_id = attempt.evidence_id.clone().unwrap();

        // Checkpoint commit sealed the work.
        let sealed_head = fx.git.head_oid(&env.worktree).unwrap();
        assert_ne!(sealed_head, fx.baseline);
        assert!(fx.git.is_clean(&env.worktree).unwrap());
        let log = fx
            .git
            .run(&env.worktree, &["log", "-1", "--format=%s"])
            .unwrap();
        assert!(log.contains("forge: checkpoint"));

        // Evidence on disk, digests defined.
        let evidence_dir = forge.store().item_dir(&work_id).join("attempts/1/evidence");
        let manifest_raw = fs::read_to_string(evidence_dir.join("manifest.json")).unwrap();
        let manifest: EvidenceManifest = serde_json::from_str(&manifest_raw).unwrap();
        assert_eq!(manifest.evidence_id, evidence_id);
        assert_eq!(manifest.baseline_oid, fx.baseline);
        assert_eq!(manifest.sealed_head_oid, sealed_head);
        assert!(!manifest.base_advanced);
        assert!(manifest.bundle_digest.is_some());
        let patch = fs::read(evidence_dir.join("patch.diff")).unwrap();
        assert!(String::from_utf8_lossy(&patch).contains("notes.md"));

        // Review: binds to exact evidence and exact head.
        let decision = ReviewDecision {
            id: ReviewDecisionId::new(),
            actor: ActorRef {
                kind: ActorKind::User,
                id: "user-1".into(),
            },
            attempt_id: attempt_id.clone(),
            environment_generation: 1,
            evidence_id: evidence_id.clone(),
            evidence_digest: manifest.bundle_digest.clone().unwrap(),
            baseline_oid: fx.baseline.clone(),
            reviewed_head_oid: sealed_head.clone(),
            expected_base_oid: fx.baseline.clone(),
            acknowledged_violations: Vec::new(),
            strategy: IntegrationStrategy::PreserveBranch,
            rationale: Some("ship it".into()),
            decided_at: Utc::now(),
        };
        let decision_id = decision.id.clone();
        let item = forge.decide(&work_id, decision, &actor()).unwrap();
        assert_eq!(item.review_decisions.len(), 1);

        // Apply → accepted, base untouched, branch preserved.
        let item = forge
            .apply_decision(&work_id, &decision_id, &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Accepted);
        assert_eq!(item.disposition, Some(AcceptedDisposition::BranchPreserved));
        assert_eq!(
            fx.git.ref_oid(&fx.repo, "main").unwrap(),
            fx.baseline,
            "PreserveBranch must not touch the base ref"
        );
        assert!(fx.git.branch_exists(&fx.repo, &env.branch));

        // Reopen and verify: state survives a restart, work is durable.
        let forge2 = Forge::open(&fx.forge_root).unwrap();
        let reopened = forge2.load(&work_id).unwrap();
        assert_eq!(reopened.state, WorkState::Accepted);
        assert_eq!(
            reopened.disposition,
            Some(AcceptedDisposition::BranchPreserved)
        );
        assert!(env.worktree.join("notes.md").is_file());
        let patch = fx
            .git
            .diff_binary(&env.worktree, &fx.baseline, &sealed_head)
            .unwrap();
        let text = String::from_utf8_lossy(&patch);
        assert!(text.contains("app.txt"));
        assert!(text.contains("notes.md"));
    }

    #[test]
    fn review_commit_advances_attached_custody_without_losing_evidence_baseline() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Review commit",
                "commit from chat",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let env = item.environment.clone().unwrap();
        let before = fx.git.head_oid(&fx.repo).unwrap();
        fs::write(fx.repo.join("app.txt"), "reviewed change\n").unwrap();
        fx.git
            .run(&fx.repo, &["switch", "-c", "review-branch"])
            .unwrap();
        fx.git.run(&fx.repo, &["add", "app.txt"]).unwrap();
        fx.git
            .commit_checkpoint(&fx.repo, "reviewed", &CheckpointAuthor::default())
            .unwrap();
        let head = fx.git.head_oid(&fx.repo).unwrap();
        assert!(forge.verify_attached_checkout(&item, &env).is_err());
        forge
            .record_review_commit(&item.id, &before, &head, "review-branch", &actor())
            .unwrap();
        let updated = forge.load(&item.id).unwrap();
        let next_env = updated.environment.as_ref().unwrap();
        assert_eq!(next_env.baseline_oid, env.baseline_oid);
        forge.verify_attached_checkout(&updated, next_env).unwrap();
        assert!(
            !forge
                .workspace_changed_files(&updated, next_env)
                .unwrap()
                .is_empty()
        );
        assert!(
            forge
                .record_review_commit(&item.id, &before, &head, "review-branch", &actor())
                .is_err()
        );
    }

    #[test]
    fn attached_checkout_follow_up_adopts_principal_fast_forward_commit() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Keep helping after a commit",
                "continue in the current checkout",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let original_baseline = item.environment.as_ref().unwrap().baseline_oid.clone();
        let (_, lease) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        fs::write(fx.repo.join("app.txt"), "first pass\n").unwrap();
        let reviewed = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        forge
            .reopen_for_changes(&reviewed.id, "follow up", &actor())
            .unwrap();

        fx.git.run(&fx.repo, &["add", "app.txt"]).unwrap();
        fx.git
            .commit_checkpoint(&fx.repo, "save first pass", &CheckpointAuthor::default())
            .unwrap();
        let committed_head = fx.git.head_oid(&fx.repo).unwrap();

        let (continued, next_lease) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .expect("a normal same-branch commit must not invalidate the next turn");
        assert_eq!(git_target(&continued).unwrap().base_oid, committed_head);
        assert_eq!(
            continued.environment.as_ref().unwrap().baseline_oid,
            original_baseline,
            "refreshing checkout custody must not rewrite the evidence baseline"
        );
        assert!(reviewed.attempts.last().unwrap().evidence_id.is_some());
        forge
            .interrupt_attempt(&next_lease, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();
    }

    #[test]
    fn attached_checkout_active_executor_can_stage_commit_and_continue() {
        let fx = fixture();
        fs::write(fx.repo.join("owner-notes.txt"), "keep staged\n").unwrap();
        fx.git
            .run(&fx.repo, &["add", "--", "owner-notes.txt"])
            .unwrap();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Save work in place",
                "stage and commit scoped work",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let baseline = item.environment.as_ref().unwrap().baseline_oid.clone();
        let (_, lease) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        fs::write(fx.repo.join("app.txt"), "committed work\n").unwrap();
        fs::write(fx.repo.join("new.txt"), "new work\n").unwrap();
        fx.git
            .run(&fx.repo, &["add", "--", "app.txt", "new.txt"])
            .unwrap();
        forge.reconcile_attempt_workspace(&lease, &actor()).unwrap();
        fx.git
            .run(
                &fx.repo,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "--only",
                    "-m",
                    "save work",
                    "--",
                    "app.txt",
                    "new.txt",
                ],
            )
            .unwrap();
        assert_eq!(
            fx.git
                .run(&fx.repo, &["diff", "--cached", "--name-only"])
                .unwrap()
                .trim(),
            "owner-notes.txt",
            "unrelated principal staging must survive"
        );
        assert_eq!(
            fs::read_to_string(fx.repo.join("owner-notes.txt")).unwrap(),
            "keep staged\n"
        );
        let head = fx.git.head_oid(&fx.repo).unwrap();
        forge.reconcile_attempt_workspace(&lease, &actor()).unwrap();
        let updated = forge.load(&item.id).unwrap();
        assert_eq!(git_target(&updated).unwrap().base_oid, head);
        assert_eq!(updated.environment.as_ref().unwrap().baseline_oid, baseline);
        assert!(
            !forge
                .workspace_changed_files(&updated, updated.environment.as_ref().unwrap(),)
                .unwrap()
                .is_empty(),
            "committing must not hide work from review"
        );
        forge
            .verify_attempt_workspace(&updated, &lease.attempt_id)
            .unwrap();
        // Sealing after the commit must still capture the committed changes.
        let sealed = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        assert!(sealed.attempts.last().unwrap().evidence_id.is_some());
        fs::write(fx.repo.join("app.txt"), "later unstaged work\n").unwrap();
        fx.git.run(&fx.repo, &["add", "--", "app.txt"]).unwrap();
        assert!(forge.reconcile_attempt_workspace(&lease, &actor()).is_err());
        let unchanged = forge.load(&item.id).unwrap();
        assert_eq!(git_target(&unchanged).unwrap().base_oid, head);
        assert_eq!(
            unchanged.environment.as_ref().unwrap().attached_index_oid,
            sealed.environment.as_ref().unwrap().attached_index_oid,
            "a stale lease cannot adopt later staging"
        );
    }

    #[test]
    fn attached_checkout_active_executor_rejects_branch_and_history_drift() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Keep custody fenced",
                "reject branch and history drift",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let (_, lease) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        fx.git.run(&fx.repo, &["switch", "-c", "other"]).unwrap();
        assert!(forge.reconcile_attempt_workspace(&lease, &actor()).is_err());
        fx.git.run(&fx.repo, &["switch", "main"]).unwrap();
        let tree = fx.git.run(&fx.repo, &["write-tree"]).unwrap();
        let rewritten = fx
            .git
            .run(&fx.repo, &["commit-tree", tree.trim(), "-m", "new root"])
            .unwrap();
        fx.git
            .run(&fx.repo, &["reset", "--hard", rewritten.trim()])
            .unwrap();
        assert!(forge.reconcile_attempt_workspace(&lease, &actor()).is_err());
        assert_eq!(
            git_target(&forge.load(&item.id).unwrap()).unwrap().base_oid,
            git_target(&item).unwrap().base_oid
        );
    }

    #[test]
    fn attached_checkout_follow_up_rejects_rewritten_history() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Do not follow rewritten history",
                "keep checkout authority fenced",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let tree = fx.git.run(&fx.repo, &["write-tree"]).unwrap();
        let tree = tree.trim().to_owned();
        let rewritten = fx
            .git
            .run(&fx.repo, &["commit-tree", &tree, "-m", "rewritten root"])
            .unwrap();
        let rewritten = rewritten.trim().to_owned();
        fx.git
            .run(&fx.repo, &["reset", "--hard", &rewritten])
            .unwrap();

        assert!(matches!(
            forge.begin_workspace_attempt(&item.id, script_executor(), None, &actor()),
            Err(ForgeError::EnvironmentDrift(message))
                if message.contains("non-fast-forward")
        ));
    }

    #[test]
    fn attached_checkout_reviews_only_changes_made_after_attachment() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();

        fs::write(fx.repo.join("app.txt"), "owner staged\n").unwrap();
        fx.git.run(&fx.repo, &["add", "--", "app.txt"]).unwrap();
        fs::write(fx.repo.join("app.txt"), "owner staged\nowner unstaged\n").unwrap();
        fs::write(fx.repo.join("owner.txt"), "owner untracked\n").unwrap();
        let index_before = fx.git.run(&fx.repo, &["write-tree"]).unwrap();
        let head_before = fx.git.head_oid(&fx.repo).unwrap();

        let item = forge
            .register_with_workspace_mode(
                "Help in place",
                "finish the active change",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let env = item.environment.clone().unwrap();
        assert_eq!(env.kind, crate::model::EnvironmentKind::AttachedCheckout);
        assert_eq!(env.worktree, std::fs::canonicalize(&fx.repo).unwrap());
        assert_eq!(forge.workspace_changed_files(&item, &env).unwrap(), vec![]);
        assert_eq!(fx.git.worktree_list(&fx.repo).unwrap().len(), 1);

        let (item, lease) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert!(
            item.attempt(&lease.attempt_id)
                .unwrap()
                .environment
                .is_none()
        );
        fs::write(
            fx.repo.join("app.txt"),
            "owner staged\nowner unstaged\ncoder edit\n",
        )
        .unwrap();
        fs::write(fx.repo.join("coder.txt"), "new from coder\n").unwrap();

        let object_count_before = fx.git.run(&fx.repo, &["count-objects", "-v"]).unwrap();
        let live = forge.workspace_changed_files(&item, &env).unwrap();
        assert_eq!(
            fx.git.run(&fx.repo, &["count-objects", "-v"]).unwrap(),
            object_count_before,
            "opening live Changes must not write working files into Git objects"
        );
        let live_paths = live
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(live_paths, vec!["app.txt", "coder.txt"]);
        assert!(!live_paths.contains(&"owner.txt"));

        let reviewed = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let manifest = forge
            .evidence_manifest_for_attempt(&reviewed.id, &lease.attempt_id)
            .unwrap();
        let reviewed_paths = manifest
            .changed_files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(reviewed_paths, vec!["app.txt", "coder.txt"]);
        assert_eq!(fx.git.head_oid(&fx.repo).unwrap(), head_before);
        assert_eq!(
            fx.git.current_branch(&fx.repo).unwrap().as_deref(),
            Some("main")
        );
        assert_eq!(fx.git.run(&fx.repo, &["write-tree"]).unwrap(), index_before);

        let decision = ReviewDecision {
            id: ReviewDecisionId::new(),
            actor: actor(),
            attempt_id: lease.attempt_id.clone(),
            environment_generation: env.generation,
            evidence_id: manifest.evidence_id.clone(),
            evidence_digest: manifest.bundle_digest.clone().unwrap(),
            baseline_oid: env.baseline_oid.clone(),
            reviewed_head_oid: manifest.sealed_head_oid.clone(),
            expected_base_oid: fx.baseline.clone(),
            acknowledged_violations: Vec::new(),
            strategy: IntegrationStrategy::KeepCheckout,
            rationale: Some("keep these files here".into()),
            decided_at: Utc::now(),
        };
        let decision_id = decision.id.clone();
        forge.decide(&reviewed.id, decision, &actor()).unwrap();
        let accepted = forge
            .apply_decision(&reviewed.id, &decision_id, &actor())
            .unwrap();
        assert_eq!(accepted.state, WorkState::Accepted);
        assert_eq!(
            accepted.disposition,
            Some(AcceptedDisposition::CheckoutRetained)
        );
        assert_eq!(fx.git.head_oid(&fx.repo).unwrap(), head_before);
        assert_eq!(fx.git.run(&fx.repo, &["write-tree"]).unwrap(), index_before);
        assert_eq!(
            fs::read_to_string(fx.repo.join("owner.txt")).unwrap(),
            "owner untracked\n"
        );
        assert_eq!(
            fs::read_to_string(fx.repo.join("coder.txt")).unwrap(),
            "new from coder\n"
        );
    }

    #[test]
    fn attached_checkout_ignores_the_principal_index_lock() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();

        fs::write(fx.repo.join("app.txt"), "owner staged\n").unwrap();
        fx.git.run(&fx.repo, &["add", "--", "app.txt"]).unwrap();
        fs::write(fx.repo.join("owner.txt"), "owner untracked\n").unwrap();
        let index_before = fx.git.index_tree_oid(&fx.repo).unwrap();
        let index_lock = fx.repo.join(".git/index.lock");
        fs::write(&index_lock, []).unwrap();

        let item = forge
            .register_with_workspace_mode(
                "Help around a stale lock",
                "continue from the principal's dirty checkout",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let env = item.environment.clone().unwrap();

        assert_eq!(env.attached_index_oid.as_ref(), Some(&index_before));
        assert_eq!(forge.workspace_changed_files(&item, &env).unwrap(), vec![]);
        let (_item, lease) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert!(
            index_lock.is_file(),
            "Forge must not remove the principal's lock"
        );

        forge
            .interrupt_attempt(&lease, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();
        fs::remove_file(index_lock).unwrap();
    }

    #[test]
    fn attached_checkout_allows_cross_session_coder_collaboration_only() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Collaborative attached work",
                "keep the chat responsive while a peer runs",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let (_, first) = forge
            .begin_collaborative_workspace_attempt(
                &item.id,
                medousa_coder_executor("session-a", "turn-a"),
                None,
                &actor(),
            )
            .unwrap();
        let (_, second) = forge
            .begin_collaborative_workspace_attempt(
                &item.id,
                medousa_coder_executor("session-a", "turn-b"),
                None,
                &actor(),
            )
            .unwrap();

        fs::write(
            fx.repo.join("owner-commit.txt"),
            "committed while Coder is active\n",
        )
        .unwrap();
        fx.git.run(&fx.repo, &["add", "-A"]).unwrap();
        let committed_head = fx
            .git
            .commit_checkpoint(&fx.repo, "principal commit", &CheckpointAuthor::default())
            .unwrap();

        let (item, third) = forge
            .begin_collaborative_workspace_attempt(
                &item.id,
                medousa_coder_executor("session-b", "turn-c"),
                None,
                &actor(),
            )
            .unwrap();
        assert_eq!(git_target(&item).unwrap().base_oid, committed_head);
        assert!(matches!(
            forge.begin_workspace_attempt(&item.id, script_executor(), None, &actor()),
            Err(ForgeError::WorkspaceBusy(message))
                if message.contains("outside Coder shared-space coordination")
        ));

        forge
            .interrupt_attempt(&first, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();
        assert!(forge.load(&item.id).unwrap().has_active_attempts());
        forge
            .interrupt_attempt(&second, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();
        assert!(forge.load(&item.id).unwrap().has_active_attempts());
        forge
            .interrupt_attempt(&third, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();
        assert!(!forge.load(&item.id).unwrap().has_active_attempts());
    }

    #[test]
    fn discarding_attached_checkout_releases_metadata_but_keeps_files() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        fs::write(fx.repo.join("owner.txt"), "already here\n").unwrap();
        let head_before = fx.git.head_oid(&fx.repo).unwrap();
        let index_before = fx.git.run(&fx.repo, &["write-tree"]).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Close in place",
                "do not remove the checkout",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let snapshot_ref = Forge::attached_snapshot_ref(&item.id);
        assert!(fx.git.ref_oid(&fx.repo, &snapshot_ref).is_ok());
        let (_item, lease) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        fs::write(fx.repo.join("coder.txt"), "leave me here\n").unwrap();

        assert!(matches!(
            forge.discard(&item.id, &actor()),
            Err(ForgeError::WorkspaceBusy(message)) if message.contains("active executor")
        ));
        assert_eq!(
            fs::read_to_string(fx.repo.join("coder.txt")).unwrap(),
            "leave me here\n"
        );
        forge
            .interrupt_attempt(&lease, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();
        let discarded = forge.discard(&item.id, &actor()).unwrap();

        assert_eq!(discarded.state, WorkState::Discarded);
        assert!(fx.repo.is_dir());
        assert_eq!(fx.git.head_oid(&fx.repo).unwrap(), head_before);
        assert_eq!(
            fx.git.current_branch(&fx.repo).unwrap().as_deref(),
            Some("main")
        );
        assert_eq!(fx.git.run(&fx.repo, &["write-tree"]).unwrap(), index_before);
        assert_eq!(
            fs::read_to_string(fx.repo.join("owner.txt")).unwrap(),
            "already here\n"
        );
        assert_eq!(
            fs::read_to_string(fx.repo.join("coder.txt")).unwrap(),
            "leave me here\n"
        );
        assert!(fx.git.ref_oid(&fx.repo, &snapshot_ref).is_err());
    }

    #[test]
    fn attached_checkout_rejects_a_risky_dirty_baseline_before_snapshotting_it() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let secret = ["ghp_", "123456789012345678901234567890123456"].concat();
        fs::write(fx.repo.join("local-token.txt"), &secret).unwrap();
        let head_before = fx.git.head_oid(&fx.repo).unwrap();
        let index_before = fx.git.index_tree_oid(&fx.repo).unwrap();
        let item = forge
            .register_with_workspace_mode(
                "Risky attached",
                "do not snapshot owner secrets",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();

        assert!(matches!(
            forge.provision(&item.id, &actor()),
            Err(ForgeError::CaptureBlocked(message)) if message.contains("unsafe capture")
        ));
        assert!(
            fx.git
                .ref_oid(&fx.repo, &Forge::attached_snapshot_ref(&item.id))
                .is_err()
        );
        assert_eq!(fx.git.head_oid(&fx.repo).unwrap(), head_before);
        assert_eq!(fx.git.index_tree_oid(&fx.repo).unwrap(), index_before);
        assert_eq!(
            fs::read_to_string(fx.repo.join("local-token.txt")).unwrap(),
            secret
        );

        let failed = forge.load(&item.id).unwrap();
        assert_eq!(failed.state, WorkState::Failed);
        let discarded = forge.discard(&item.id, &actor()).unwrap();
        assert_eq!(discarded.state, WorkState::Discarded);
        assert_eq!(fx.git.head_oid(&fx.repo).unwrap(), head_before);
        assert_eq!(fx.git.index_tree_oid(&fx.repo).unwrap(), index_before);
        assert_eq!(
            fs::read_to_string(fx.repo.join("local-token.txt")).unwrap(),
            secret
        );
    }

    #[test]
    fn portable_checkpoint_captures_dirty_governed_state_without_moving_head() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register(
                "Portable work",
                "move this work safely",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let environment = item.workspace_environment().unwrap();
        let head_before = fx.git.head_oid(&environment.worktree).unwrap();
        fs::write(environment.worktree.join("app.txt"), "portable edit\n").unwrap();
        fs::write(environment.worktree.join("new.txt"), "portable file\n").unwrap();
        let output = TempDir::new().unwrap();
        let bundle = output.path().join("portable.bundle");

        let checkpoint = forge.export_portable_checkpoint(&item.id, &bundle).unwrap();

        assert_eq!(checkpoint.work_id, item.id);
        assert_eq!(
            checkpoint.repository_id,
            RepoId::from(environment.repo.repo_id.storage_key())
        );
        assert!(!checkpoint.repository_id.as_str().contains('/'));
        assert!(!checkpoint.repository_id.as_str().contains('\\'));
        assert_eq!(checkpoint.parent_oid, head_before);
        assert_ne!(checkpoint.checkpoint_oid, head_before);
        assert_eq!(
            checkpoint.bundle_bytes,
            fs::metadata(&bundle).unwrap().len()
        );
        assert_eq!(
            checkpoint
                .changed_files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            vec!["app.txt", "new.txt"]
        );
        assert_eq!(fx.git.head_oid(&environment.worktree).unwrap(), head_before);

        let restored = TempDir::new().unwrap();
        fx.git
            .run(restored.path(), &["init", "--quiet", "--template="])
            .or_else(|_| fx.git.run(restored.path(), &["init", "--quiet"]))
            .unwrap();
        fx.git
            .import_checkpoint_bundle(restored.path(), &bundle, &checkpoint.checkpoint_oid)
            .unwrap();
        assert_eq!(
            fs::read_to_string(restored.path().join("app.txt")).unwrap(),
            "portable edit\n"
        );
        assert_eq!(
            fs::read_to_string(restored.path().join("new.txt")).unwrap(),
            "portable file\n"
        );
    }

    #[test]
    fn portable_checkpoint_blocks_secret_bearing_state_before_bundle_creation() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register(
                "Portable secret",
                "do not move credentials",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let environment = item.workspace_environment().unwrap();
        let secret = ["ghp_", "123456789012345678901234567890123456"].concat();
        fs::write(environment.worktree.join("token.txt"), secret).unwrap();
        let output = TempDir::new().unwrap();
        let bundle = output.path().join("blocked.bundle");

        assert!(matches!(
            forge.export_portable_checkpoint(&item.id, &bundle),
            Err(ForgeError::CaptureBlocked(message)) if message.contains("unsafe portable capture")
        ));
        assert!(!bundle.exists());
    }

    #[test]
    fn attached_checkout_rejects_parallel_owners_and_branch_drift() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let first = forge
            .register_with_workspace_mode(
                "First attached",
                "own the checkout",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        forge.provision(&first.id, &actor()).unwrap();
        let second = forge
            .register_with_workspace_mode(
                "Second attached",
                "must not share authority",
                &fx.repo,
                "main",
                "user-1",
                WorkspaceMode::AttachedCheckout,
                &actor(),
            )
            .unwrap();
        assert!(matches!(
            forge.provision(&second.id, &actor()),
            Err(ForgeError::EnvironmentDrift(message))
                if message.contains("already attached to “First attached”")
                    && message.contains(first.id.as_str())
        ));

        fs::write(fx.repo.join("staged-after-attach.txt"), "staged\n").unwrap();
        fx.git
            .run(&fx.repo, &["add", "--", "staged-after-attach.txt"])
            .unwrap();
        assert!(matches!(
            forge.begin_workspace_attempt(&first.id, script_executor(), None, &actor()),
            Err(ForgeError::EnvironmentDrift(message)) if message.contains("index changed")
        ));
        fx.git.run(&fx.repo, &["reset", "--mixed", "HEAD"]).unwrap();
        fs::remove_file(fx.repo.join("staged-after-attach.txt")).unwrap();

        fx.git.run(&fx.repo, &["switch", "-c", "other"]).unwrap();
        assert!(matches!(
            forge.begin_workspace_attempt(&first.id, script_executor(), None, &actor()),
            Err(ForgeError::EnvironmentDrift(message)) if message.contains("switched branches")
        ));
    }

    /// "Why this change?" across history rewrites. Sealed provenance lives
    /// with the evidence and is keyed by sealed *content*, not by commit, so
    /// this records what still lines up after squashing or rebasing the
    /// sealed branch. Findings are asserted as observed, not as desired.
    #[test]
    fn sealed_provenance_after_squash_and_rebase_of_the_sealed_branch() {
        use crate::provenance::{EditAuthor, HunkAttributionStatus};
        let fx = fixture();
        let baseline_text: String = (1..=20).map(|n| format!("l{n:02}\n")).collect();
        fs::write(fx.repo.join("app.txt"), &baseline_text).unwrap();
        fx.git.run(&fx.repo, &["add", "-A"]).unwrap();
        fx.git
            .commit_checkpoint(&fx.repo, "longer baseline", &CheckpointAuthor::default())
            .unwrap();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, medousa_coder_executor("s", "1"), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        let file = env.worktree.join("app.txt");
        let author = |turn: &str, call: &str| EditAuthor {
            session_id: "s".into(),
            turn_id: turn.into(),
            tool_call_id: call.into(),
            tool: "cognition_store_write".into(),
        };
        let edit = |from: &str, to: &str, who: Option<EditAuthor>| {
            let before = fs::read(&file).unwrap();
            let after = String::from_utf8(before.clone()).unwrap().replace(from, to);
            fs::write(&file, &after).unwrap();
            if let Some(who) = who {
                forge
                    .record_edit_provenance(
                        &lease,
                        &who,
                        "app.txt",
                        Some(&before),
                        Some(after.as_bytes()),
                    )
                    .unwrap();
            }
        };
        edit("l05\n", "l05 turn one\n", Some(author("1", "call-1")));
        edit("l10\n", "l10 human\n", None);
        edit("l15\n", "l15 turn two\n", Some(author("2", "call-2")));
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let provenance = forge
            .read_sealed_provenance(&item, &lease.attempt_id)
            .unwrap()
            .unwrap();
        let turn_at = |line: u32| {
            let attribution = provenance.attribute_lines("app.txt", &[line], &[]);
            (
                attribution.status,
                attribution
                    .source
                    .and_then(|index| provenance.source(index))
                    .map(|source| source.author.turn_id.clone()),
            )
        };
        assert_eq!(
            turn_at(5),
            (HunkAttributionStatus::Attributed, Some("1".into()))
        );
        assert_eq!(turn_at(10), (HunkAttributionStatus::Unknown, None));
        assert_eq!(
            turn_at(15),
            (HunkAttributionStatus::Attributed, Some("2".into()))
        );
        let manifest = forge
            .read_attempt_evidence_manifest(&item, &lease.attempt_id)
            .unwrap();
        let sealed = manifest.sealed_head_oid.as_str().to_owned();
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        let git = |args: &[&str]| {
            let full: Vec<&str> = identity.iter().chain(args).copied().collect();
            fx.git.run(&env.worktree, &full).unwrap().trim().to_owned()
        };

        // Squash: new commit id, identical tree. The line map still applies
        // verbatim because it is keyed by sealed content; only commit-keyed
        // lookups (blame, "which commit") lose the link.
        git(&["reset", "--soft", env.baseline_oid.as_str()]);
        git(&["commit", "-q", "-m", "squashed"]);
        let squashed = git(&["rev-parse", "HEAD"]);
        assert_ne!(squashed, sealed);
        assert_eq!(
            git(&["rev-parse", "HEAD:app.txt"]),
            git(&["rev-parse", &format!("{sealed}:app.txt")])
        );
        assert!(
            forge
                .read_sealed_provenance(&item, &lease.attempt_id)
                .is_ok()
        );
        assert_eq!(turn_at(5).1.as_deref(), Some("1"));

        // Rebase onto a base that inserted a line above the edits: content
        // shifts, so sealed line numbers no longer address the rebased file.
        fs::write(fx.repo.join("app.txt"), format!("header\n{baseline_text}")).unwrap();
        fx.git.run(&fx.repo, &["add", "-A"]).unwrap();
        fx.git
            .commit_checkpoint(&fx.repo, "base moves", &CheckpointAuthor::default())
            .unwrap();
        git(&["rebase", "-q", "main"]);
        let rebased = fs::read_to_string(&file).unwrap();
        let sealed_text = git(&["show", &format!("{sealed}:app.txt")]) + "\n";
        assert_eq!(rebased.lines().nth(5), Some("l05 turn one"));
        // Naive lookup by the rebased line number is now wrong: rebased line
        // 6 is turn one's line, but the sealed map says line 6 is untouched,
        // while rebased line 5 ("l04") is reported as turn one's.
        assert_eq!(turn_at(6), (HunkAttributionStatus::Unknown, None));
        assert_eq!(turn_at(5).1.as_deref(), Some("1"));
        // Re-anchoring by diffing sealed content against the rebased content
        // recovers every attribution, including the unknown human line.
        let old: Vec<&str> = sealed_text.split_inclusive('\n').collect();
        let new: Vec<&str> = rebased.split_inclusive('\n').collect();
        let mut to_sealed = std::collections::HashMap::new();
        for op in similar::capture_diff_slices(similar::Algorithm::Myers, &old, &new) {
            if let similar::DiffOp::Equal {
                old_index,
                new_index,
                len,
            } = op
            {
                for offset in 0..len {
                    to_sealed.insert(new_index + offset + 1, (old_index + offset + 1) as u32);
                }
            }
        }
        // Lines that did not exist at seal (the new header) have no sealed
        // counterpart and stay unknown.
        let reanchored = |line: usize| {
            to_sealed
                .get(&line)
                .map(|sealed_line| turn_at(*sealed_line))
                .unwrap_or((HunkAttributionStatus::Unknown, None))
        };
        assert_eq!(reanchored(6).1.as_deref(), Some("1"));
        assert_eq!(reanchored(11), (HunkAttributionStatus::Unknown, None));
        assert_eq!(reanchored(16).1.as_deref(), Some("2"));
        assert_eq!(reanchored(1), (HunkAttributionStatus::Unknown, None));
    }

    #[test]
    fn seal_promotes_only_valid_compact_receipt_metadata() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        fs::write(env.worktree.join("app.txt"), "v2\n").unwrap();
        let digest = format!("sha256:{}", "a".repeat(64));
        for call_id in ["agent-a-call", "agent-b-call"] {
            forge
                .append_command_log(
                    &lease,
                    &serde_json::json!({
                        "kind": "medousa_coder_ephemeral_evidence_receipt",
                        "schema_version": 1,
                        "work_id": item.id.as_str(),
                        "source_tool": "cognition_shell_session_run",
                        "source_call_id": call_id,
                        "digest": digest,
                        "ephemeral_reference": format!("coder-evidence:sha256:{}", "a".repeat(64)),
                        "content_type": "application/json",
                        "logical_bytes": 4096,
                        "physical_bytes": 1024,
                        "retention": "successful_or_reproducible",
                        "expires_at_unix_seconds": 9_999_999_999u64,
                        "redacted": true,
                        "raw_promoted": false,
                        "recorded_at": Utc::now(),
                    }),
                )
                .unwrap();
        }
        forge
            .append_command_log(
                &lease,
                &serde_json::json!({
                    "kind": "medousa_coder_ephemeral_evidence_receipt",
                    "schema_version": 1,
                    "work_id": item.id.as_str(),
                    "source_tool": "cognition_shell_session_run",
                    "digest": digest,
                    "ephemeral_reference": format!("coder-evidence:sha256:{}", "a".repeat(64)),
                    "content_type": "application/json",
                    "logical_bytes": 4096,
                    "physical_bytes": 1024,
                    "retention": "failed_or_non_reproducible",
                    "expires_at_unix_seconds": 9_999_999_999u64,
                    "redacted": true,
                    "raw_promoted": true,
                    "recorded_at": Utc::now(),
                }),
            )
            .unwrap();

        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let evidence_dir = forge.store().item_dir(&item.id).join("attempts/1/evidence");
        let receipts_bytes = fs::read(evidence_dir.join("receipts.json")).unwrap();
        let receipts: Vec<CompactEvidenceReceipt> =
            serde_json::from_slice(&receipts_bytes).unwrap();
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0].source_call_id.as_deref(), Some("agent-a-call"));
        assert_eq!(receipts[1].source_call_id.as_deref(), Some("agent-b-call"));
        assert!(
            receipts
                .iter()
                .all(|receipt| receipt.raw_evidence == RawEvidenceDisposition::EphemeralOnly)
        );
        let rendered = String::from_utf8(receipts_bytes.clone()).unwrap();
        assert!(!rendered.contains("payload"));
        assert!(!rendered.contains("coder-evidence/objects"));

        let manifest: EvidenceManifest =
            serde_json::from_slice(&fs::read(evidence_dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest.compact_receipt_count, 2);
        assert_eq!(manifest.compact_receipt_rejections, 1);
        assert_eq!(
            manifest.compact_receipts_digest,
            Some(Digest::sha256_hex(&receipts_bytes))
        );
        assert!(!manifest.truncated);
        assert!(
            fs::read_dir(&evidence_dir)
                .unwrap()
                .flatten()
                .all(|entry| entry.path().extension().and_then(|ext| ext.to_str()) != Some("gz"))
        );
    }

    #[test]
    fn workspace_attempts_reuse_the_undertaking_worktree_across_restarts() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register(
                "durable",
                "one workspace",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let workspace = item.environment.clone().unwrap();
        let worktree_count = fx.git.worktree_list(&fx.repo).unwrap().len();

        let (item, first) = forge
            .begin_workspace_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert!(
            item.attempt(&first.attempt_id)
                .unwrap()
                .environment
                .is_none()
        );
        assert_eq!(
            item.environment_for_attempt(&first.attempt_id),
            Some(&workspace)
        );
        assert_eq!(
            fx.git.worktree_list(&fx.repo).unwrap().len(),
            worktree_count
        );
        fs::write(workspace.worktree.join("unfinished.txt"), "still here\n").unwrap();

        assert!(matches!(
            forge.begin_workspace_attempt(&item.id, script_executor(), None, &actor()),
            Err(ForgeError::WorkspaceBusy(message))
                if message.contains("outside Coder shared-space coordination")
        ));
        forge
            .interrupt_attempt(&first, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();

        let (item, second) = forge
            .begin_workspace_attempt_from(
                &item.id,
                &first.attempt_id,
                script_executor(),
                None,
                &actor(),
            )
            .unwrap();
        assert!(
            item.attempt(&second.attempt_id)
                .unwrap()
                .environment
                .is_none()
        );
        assert_eq!(
            item.environment_for_attempt(&second.attempt_id),
            Some(&workspace)
        );
        assert_eq!(
            fx.git.worktree_list(&fx.repo).unwrap().len(),
            worktree_count
        );
        assert_eq!(
            fs::read_to_string(workspace.worktree.join("unfinished.txt")).unwrap(),
            "still here\n"
        );
    }

    #[test]
    fn isolated_attempt_seals_its_private_dirty_state_and_discard_reclaims_it() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let staging = item.environment.clone().unwrap();
        fs::write(staging.worktree.join("app.txt"), "staging dirty\n").unwrap();
        fs::write(staging.worktree.join("notes.txt"), "untracked input\n").unwrap();

        let (item, lease) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let attempt_environment = item
            .environment_for_attempt(&lease.attempt_id)
            .unwrap()
            .clone();
        assert_ne!(attempt_environment.worktree, staging.worktree);
        assert_ne!(attempt_environment.branch, staging.branch);
        assert_eq!(
            fs::read_to_string(attempt_environment.worktree.join("app.txt")).unwrap(),
            "staging dirty\n"
        );
        assert_eq!(
            fs::read_to_string(attempt_environment.worktree.join("notes.txt")).unwrap(),
            "untracked input\n"
        );

        fs::write(
            attempt_environment.worktree.join("app.txt"),
            "attempt-only result\n",
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(staging.worktree.join("app.txt")).unwrap(),
            "staging dirty\n"
        );

        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let sealed = fx.git.head_oid(&attempt_environment.worktree).unwrap();
        assert_ne!(sealed, fx.git.head_oid(&staging.worktree).unwrap());
        assert!(
            item.attempt(&lease.attempt_id)
                .unwrap()
                .evidence_id
                .is_some()
        );

        let attempt_branch = attempt_environment.branch.clone();
        let staging_branch = staging.branch.clone();
        forge.discard(&item.id, &actor()).unwrap();
        assert!(!attempt_environment.worktree.exists());
        assert!(!staging.worktree.exists());
        assert!(!fx.git.branch_exists(&fx.repo, &attempt_branch));
        assert!(!fx.git.branch_exists(&fx.repo, &staging_branch));
    }

    #[test]
    fn interrupted_isolated_attempt_reuses_its_workspace_with_edits_intact() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let staging = item.environment.clone().unwrap();
        let staging_contents = fs::read_to_string(staging.worktree.join("app.txt")).unwrap();
        let (item, first_lease) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let first_environment = item
            .environment_for_attempt(&first_lease.attempt_id)
            .unwrap()
            .clone();
        let lineage = first_environment
            .derived_from
            .as_ref()
            .expect("isolated environment lineage");
        assert_eq!(lineage.branch, staging.branch);
        assert_eq!(lineage.generation, staging.generation);
        assert!(
            lineage.forked_at
                <= item
                    .attempt(&first_lease.attempt_id)
                    .expect("first attempt")
                    .started_at
        );
        fs::write(
            first_environment.worktree.join("app.txt"),
            "unfinished agent edit\n",
        )
        .unwrap();

        let item = forge
            .interrupt_attempt(&first_lease, RecoveryDisposition::RestartAllowed, &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Ready);
        let (item, second_lease) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let second_environment = item
            .environment_for_attempt(&second_lease.attempt_id)
            .unwrap();

        assert_eq!(second_environment.worktree, first_environment.worktree);
        assert_eq!(second_environment.branch, first_environment.branch);
        assert_eq!(
            second_environment.derived_from,
            first_environment.derived_from
        );
        assert_eq!(
            fs::read_to_string(second_environment.worktree.join("app.txt")).unwrap(),
            "unfinished agent edit\n"
        );
        assert_eq!(
            fs::read_to_string(staging.worktree.join("app.txt")).unwrap(),
            staging_contents
        );
    }

    #[test]
    fn concurrent_attempts_seal_independently_without_interrupting_peers() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register(
                "parallel",
                "two agents",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let (item, first) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let (item, second) = forge
            .begin_isolated_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert_eq!(item.active_attempt_ids().len(), 2);
        let first_env = item
            .environment_for_attempt(&first.attempt_id)
            .unwrap()
            .clone();
        let second_env = item
            .environment_for_attempt(&second.attempt_id)
            .unwrap()
            .clone();
        assert_ne!(first_env.worktree, second_env.worktree);
        assert_ne!(first_env.branch, second_env.branch);
        assert_eq!(
            first_env
                .derived_from
                .as_ref()
                .map(|lineage| lineage.branch.as_str()),
            item.environment
                .as_ref()
                .map(|environment| environment.branch.as_str())
        );
        assert_eq!(
            second_env
                .derived_from
                .as_ref()
                .map(|lineage| (lineage.branch.as_str(), lineage.generation)),
            item.environment
                .as_ref()
                .map(|environment| (environment.branch.as_str(), environment.generation))
        );

        fs::write(first_env.worktree.join("first.txt"), "first agent\n").unwrap();
        fs::write(second_env.worktree.join("second.txt"), "second agent\n").unwrap();
        let item = forge
            .complete_attempt(&first, &SealOptions::default(), &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Executing);
        assert_eq!(item.active_attempt_ids(), vec![&second.attempt_id]);
        assert!(
            item.attempt(&first.attempt_id)
                .unwrap()
                .evidence_id
                .is_some()
        );
        assert!(forge.heartbeat(&second).is_ok());
        assert!(second_env.worktree.join("second.txt").exists());

        let item = forge
            .complete_attempt(&second, &SealOptions::default(), &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::AwaitingReview);
        assert!(item.active_attempt_ids().is_empty());
        assert_eq!(
            item.attempts
                .iter()
                .filter(|attempt| attempt.evidence_id.is_some())
                .count(),
            2
        );

        let first_manifest: EvidenceManifest = serde_json::from_slice(
            &fs::read(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let decision = ReviewDecision {
            id: ReviewDecisionId::new(),
            actor: actor(),
            attempt_id: first.attempt_id.clone(),
            environment_generation: first_env.generation,
            evidence_id: first_manifest.evidence_id.clone(),
            evidence_digest: first_manifest.bundle_digest.clone().unwrap(),
            baseline_oid: first_manifest.baseline_oid.clone(),
            reviewed_head_oid: first_manifest.sealed_head_oid.clone(),
            expected_base_oid: fx.baseline.clone(),
            acknowledged_violations: Vec::new(),
            strategy: IntegrationStrategy::PreserveBranch,
            rationale: Some("select the first candidate".into()),
            decided_at: Utc::now(),
        };
        let decision_id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();
        let item = forge
            .apply_decision(&item.id, &decision_id, &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Accepted);
        assert_eq!(item.disposition, Some(AcceptedDisposition::BranchPreserved));
    }

    #[test]
    fn reviewed_work_can_reopen_without_losing_its_checkpoint() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register(
                "Revise app",
                "make app v2",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let worktree = item.environment.as_ref().unwrap().worktree.clone();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        fs::write(worktree.join("app.txt"), "v2\n").unwrap();
        let reviewed = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let checkpoint = forge.git().head_oid(&worktree).unwrap();
        assert_eq!(reviewed.state, WorkState::AwaitingReview);
        assert!(reviewed.attempts.last().unwrap().evidence_id.is_some());

        let reopened = forge
            .reopen_for_changes(&item.id, "restore one file", &actor())
            .unwrap();
        assert_eq!(reopened.state, WorkState::Ready);
        assert_eq!(forge.git().head_oid(&worktree).unwrap(), checkpoint);
        assert!(reopened.attempts.last().unwrap().evidence_id.is_some());
    }

    #[test]
    fn review_comment_folds_onto_item() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _env, _sealed_head, manifest) = to_awaiting_review(&fx, &forge);
        let evidence_id = manifest.evidence_id.clone();

        let item = forge
            .add_review_comment(
                &item.id,
                evidence_id.clone(),
                None,
                "feature.txt",
                "new",
                1,
                1,
                Some("shipped".into()),
                "Please expand this",
                None,
                &actor(),
            )
            .unwrap();
        assert_eq!(item.review_comments.len(), 1);
        assert_eq!(item.review_comments[0].path, "feature.txt");
        assert_eq!(
            item.review_comments[0].anchor_digest,
            anchor_digest_for("shipped")
        );
        assert_eq!(
            item.review_comments[0].thread_id,
            item.review_comments[0].id
        );

        let events = forge.store().replay(&item.id).unwrap();
        let folded = fold(&events).unwrap();
        assert_eq!(folded.review_comments.len(), 1);
        assert_eq!(folded.review_comments[0].body, "Please expand this");
    }

    #[test]
    fn request_changes_records_and_reopens_to_ready() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _env, _sealed_head, manifest) = to_awaiting_review(&fx, &forge);
        let evidence_id = manifest.evidence_id.clone();
        let evidence_digest = manifest.bundle_digest.clone().unwrap();

        let item = forge
            .add_review_comment(
                &item.id,
                evidence_id.clone(),
                None,
                "feature.txt",
                "new",
                1,
                1,
                Some("shipped".into()),
                "Needs a test",
                None,
                &actor(),
            )
            .unwrap();
        let comment_id = item.review_comments[0].id.clone();

        let item = forge
            .request_changes(
                &item.id,
                evidence_id.clone(),
                evidence_digest,
                Some("Please revise".into()),
                Some(vec![comment_id.clone()]),
                &actor(),
            )
            .unwrap();

        assert_eq!(item.state, WorkState::Ready);
        assert_eq!(item.changes_requested.len(), 1);
        assert_eq!(item.changes_requested[0].comment_ids, vec![comment_id]);
        assert!(
            item.changes_requested[0]
                .revision_brief
                .contains("Please revise")
        );
        assert!(
            item.changes_requested[0]
                .revision_brief
                .contains("feature.txt:1")
        );
        assert!(item.review_decisions.is_empty());

        let events = forge.store().replay(&item.id).unwrap();
        let folded = fold(&events).unwrap();
        assert_eq!(folded.state, WorkState::Ready);
        assert_eq!(folded.changes_requested.len(), 1);
        assert_eq!(folded.review_comments.len(), 1);
    }

    #[test]
    fn stale_lease_is_fenced_out() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (_item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();

        // A forged lease with the wrong generation must be rejected.
        let mut stale = lease.clone();
        stale.generation = 99;
        let err = forge
            .complete_attempt(&stale, &SealOptions::default(), &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::StaleLease { .. }));

        // A lease pointing at a different attempt must be rejected.
        let mut alien = lease.clone();
        alien.attempt_id = AttemptId::new();
        let err = forge
            .complete_attempt(&alien, &SealOptions::default(), &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::AttemptNotFound(_)));

        // The real lease still works.
        forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
    }

    #[test]
    fn fsm_rejects_out_of_order_calls() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();

        // Cannot begin an attempt from Draft.
        let err = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::InvalidState { .. }));

        // Cannot re-provision once Ready.
        forge.provision(&item.id, &actor()).unwrap();
        let err = forge.provision(&item.id, &actor()).unwrap_err();
        assert!(matches!(err, ForgeError::InvalidState { .. }));
    }

    #[test]
    fn drift_after_review_invalidates_decision() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        fs::write(env.worktree.join("a.txt"), "a\n").unwrap();
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let attempt = item.attempt(&lease.attempt_id).unwrap();
        let sealed_head = fx.git.head_oid(&env.worktree).unwrap();
        let manifest: EvidenceManifest = serde_json::from_str(
            &fs::read_to_string(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let decision = ReviewDecision {
            id: ReviewDecisionId::new(),
            actor: ActorRef {
                kind: ActorKind::User,
                id: "user-1".into(),
            },
            attempt_id: lease.attempt_id.clone(),
            environment_generation: 1,
            evidence_id: attempt.evidence_id.clone().unwrap(),
            evidence_digest: manifest.bundle_digest.unwrap(),
            baseline_oid: fx.baseline.clone(),
            reviewed_head_oid: sealed_head,
            expected_base_oid: fx.baseline.clone(),
            acknowledged_violations: Vec::new(),
            strategy: IntegrationStrategy::PreserveBranch,
            rationale: None,
            decided_at: Utc::now(),
        };
        let decision_id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();

        // TOCTOU: something moves the branch head after the review.
        fs::write(env.worktree.join("evil.txt"), "x\n").unwrap();
        fx.git
            .commit_checkpoint(&env.worktree, "forge: sneaky", &CheckpointAuthor::default())
            .unwrap();

        let err = forge
            .apply_decision(&item.id, &decision_id, &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::EnvironmentDrift(_)));
        // The item stays in AwaitingReview — approval did not leak.
        assert_eq!(
            forge.load(&item.id).unwrap().state,
            WorkState::AwaitingReview
        );
    }

    #[test]
    fn heartbeat_updates_lease_record_without_logging_events() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (_item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let events_before = forge.store().replay(&item.id).unwrap().len();

        forge.heartbeat(&lease).unwrap();
        forge.heartbeat(&lease).unwrap();

        // Heartbeats never touch the JSONL log.
        assert_eq!(forge.store().replay(&item.id).unwrap().len(), events_before);
        // But the lease record (snapshot) reflects them.
        let loaded = forge.load(&item.id).unwrap();
        let hb = loaded
            .attempt(&lease.attempt_id)
            .unwrap()
            .lease
            .as_ref()
            .unwrap()
            .heartbeat_at;
        assert!(hb >= lease.heartbeat_at);
    }

    #[test]
    fn append_command_log_is_lease_fenced_and_digestable() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let seq = item.attempt(&lease.attempt_id).unwrap().seq;

        forge
            .append_command_log(&lease, &serde_json::json!({"kind": "prompt", "chars": 12}))
            .unwrap();
        forge
            .append_command_log(&lease, &serde_json::json!({"kind": "tool", "name": "read"}))
            .unwrap();

        let path = forge
            .store()
            .item_dir(&item.id)
            .join("attempts")
            .join(seq.to_string())
            .join("evidence/commands.jsonl");
        let raw = fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = raw.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\"prompt\""));
        assert!(lines[1].contains("\"tool\""));

        // Stale lease cannot append.
        let stale = ExecutionLease {
            generation: lease.generation + 99,
            ..lease.clone()
        };
        assert!(
            forge
                .append_command_log(&stale, &serde_json::json!({"kind": "x"}))
                .is_err()
        );
    }

    #[test]
    fn latest_resume_token_returns_most_recent_resume_supported() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        assert!(forge.latest_resume_token(&item.id).unwrap().is_none());

        let (_, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        forge
            .interrupt_attempt(
                &lease,
                RecoveryDisposition::ResumeSupported {
                    provider_token: "wire-abc".into(),
                },
                &actor(),
            )
            .unwrap();
        assert_eq!(
            forge.latest_resume_token(&item.id).unwrap().as_deref(),
            Some("wire-abc")
        );

        let (_, lease2) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        forge
            .interrupt_attempt(
                &lease2,
                RecoveryDisposition::ResumeSupported {
                    provider_token: "wire-xyz".into(),
                },
                &actor(),
            )
            .unwrap();
        assert_eq!(
            forge.latest_resume_token(&item.id).unwrap().as_deref(),
            Some("wire-xyz")
        );
    }

    #[test]
    fn interrupt_preserves_environment_and_returns_to_ready() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        // Executor leaves uncommitted work behind.
        fs::write(env.worktree.join("wip.txt"), "work in progress\n").unwrap();

        let item = forge
            .interrupt_attempt(
                &lease,
                RecoveryDisposition::ResumeSupported {
                    provider_token: "sess-abc".into(),
                },
                &actor(),
            )
            .unwrap();
        assert_eq!(item.state, WorkState::Ready);
        assert!(item.active_attempt.is_none());
        let attempt = item.attempt(&lease.attempt_id).unwrap();
        assert_eq!(attempt.state, AttemptState::Interrupted);
        assert_eq!(
            attempt.recovery,
            Some(RecoveryDisposition::ResumeSupported {
                provider_token: "sess-abc".into()
            })
        );
        // Dirty work is preserved, untouched.
        assert_eq!(
            fs::read_to_string(env.worktree.join("wip.txt")).unwrap(),
            "work in progress\n"
        );

        // A replacement executor can pick up the same environment.
        let (item, lease2) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Executing);
        assert!(
            lease2.generation > lease.generation,
            "fencing tokens must be monotonic across attempts"
        );
        // The old lease is fenced out.
        let err = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap_err();
        assert!(matches!(
            err,
            ForgeError::StaleLease { .. } | ForgeError::AttemptNotFound(_)
        ));
        forge
            .complete_attempt(&lease2, &SealOptions::default(), &actor())
            .unwrap();
    }

    #[test]
    fn fail_attempt_marks_failed_and_returns_to_ready() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (_item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let item = forge
            .fail_attempt(&lease, "adapter exploded", &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Ready);
        let attempt = item.attempt(&lease.attempt_id).unwrap();
        assert_eq!(attempt.state, AttemptState::Failed);
        assert_eq!(attempt.recovery, Some(RecoveryDisposition::RestartAllowed));
    }

    /// Helper: drive an item to Executing with a custom policy.
    fn to_executing_with_policy(
        fx: &Fixture,
        forge: &Forge,
        policy: crate::model::WorkPolicy,
    ) -> (WorkItem, ExecutionLease, crate::model::GovernedEnv) {
        let item = forge
            .register_with_policy("t", "b", &fx.repo, "main", "user-1", policy, &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        (item, lease, env)
    }

    #[test]
    fn secret_capture_is_blocked_then_allowed_with_ack() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let policy = crate::model::WorkPolicy {
            checkpoint_allow_risky_with_ack: true,
            ..Default::default()
        };
        let (item, lease, env) = to_executing_with_policy(&fx, &forge, policy);
        fs::write(
            env.worktree.join("id_rsa"),
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA00000000000000000000000000000000000000000000\n-----END RSA PRIVATE KEY-----\n",
        )
        .unwrap();

        // Without acknowledgment: blocked, item stays Executing.
        let err = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::CaptureBlocked(_)));
        assert_eq!(forge.load(&item.id).unwrap().state, WorkState::Executing);

        // With acknowledgment: sealed, risk recorded in the policy report.
        let options = SealOptions {
            ack_risks: true,
            author: None,
        };
        let item = forge.complete_attempt(&lease, &options, &actor()).unwrap();
        assert_eq!(item.state, WorkState::AwaitingReview);
        let report: crate::model::PolicyReport = serde_json::from_str(
            &fs::read_to_string(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/policy.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(report.capture_risks.iter().any(|r| matches!(
            r,
            CaptureRisk::SecretPattern { path, pattern }
                if path == "id_rsa" && pattern == "rsa_private_key"
        )));
    }

    #[test]
    fn risky_capture_without_policy_escape_hatch_is_hard_blocked() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        // Default policy: checkpoint_allow_risky_with_ack = false.
        let (item, lease, env) =
            to_executing_with_policy(&fx, &forge, crate::model::WorkPolicy::default());
        fs::write(
            env.worktree.join("key.pem"),
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA00000000000000000000000000000000000000000000\n-----END RSA PRIVATE KEY-----\n",
        )
        .unwrap();
        let options = SealOptions {
            ack_risks: true, // ack alone is not enough — policy forbids risky capture
            author: None,
        };
        let err = forge
            .complete_attempt(&lease, &options, &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::CaptureBlocked(_)));
        assert_eq!(forge.load(&item.id).unwrap().state, WorkState::Executing);
    }

    #[test]
    fn excluded_paths_stay_out_of_checkpoint_and_evidence() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let policy = crate::model::WorkPolicy {
            checkpoint_exclude_paths: vec!["logs/**".into()],
            ..Default::default()
        };
        let (_item, lease, env) = to_executing_with_policy(&fx, &forge, policy);
        fs::write(env.worktree.join("keep.txt"), "keep\n").unwrap();
        fs::create_dir_all(env.worktree.join("logs")).unwrap();
        fs::write(env.worktree.join("logs/debug.log"), "noisy\n").unwrap();

        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::AwaitingReview);
        // The excluded file is not committed: it remains untracked in the
        // worktree, and the sealed patch does not contain it.
        let manifest: EvidenceManifest = serde_json::from_str(
            &fs::read_to_string(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let paths: Vec<&str> = manifest
            .changed_files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert!(paths.contains(&"keep.txt"));
        assert!(!paths.iter().any(|p| p.starts_with("logs/")));
        let patch = fs::read(
            forge
                .store()
                .item_dir(&item.id)
                .join("attempts/1/evidence/patch.diff"),
        )
        .unwrap();
        assert!(!String::from_utf8_lossy(&patch).contains("debug.log"));
    }

    #[test]
    fn path_violations_are_recorded_as_evidence_not_blocked() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let policy = crate::model::WorkPolicy {
            allowed_paths: vec!["src/**".into()],
            ..Default::default()
        };
        let (_item, lease, env) = to_executing_with_policy(&fx, &forge, policy);
        fs::create_dir_all(env.worktree.join("src")).unwrap();
        fs::write(env.worktree.join("src/ok.rs"), "fn main() {}\n").unwrap();
        fs::write(env.worktree.join("outside.txt"), "not allowed\n").unwrap();

        // Violations are evidence — sealing proceeds and records them.
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let report: crate::model::PolicyReport = serde_json::from_str(
            &fs::read_to_string(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/policy.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!report.is_clean());
        assert_eq!(report.violations.len(), 1);
        assert_eq!(report.violations[0].path, "outside.txt");
        assert_eq!(report.violations[0].rule, "not_allowed");
        assert_eq!(item.state, WorkState::AwaitingReview);
    }

    /// Drive an item to AwaitingReview with one committed change; returns
    /// (item, env, sealed_head, manifest, decision skeleton).
    fn to_awaiting_review(
        fx: &Fixture,
        forge: &Forge,
    ) -> (
        WorkItem,
        crate::model::GovernedEnv,
        crate::model::GitOid,
        EvidenceManifest,
    ) {
        to_awaiting_review_at_base(fx, forge, "main")
    }

    fn to_awaiting_review_at_base(
        fx: &Fixture,
        forge: &Forge,
        base: &str,
    ) -> (
        WorkItem,
        crate::model::GovernedEnv,
        GitOid,
        EvidenceManifest,
    ) {
        let item = forge
            .register("t", "b", &fx.repo, base, "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        fs::write(env.worktree.join("feature.txt"), "shipped\n").unwrap();
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let sealed_head = fx.git.head_oid(&env.worktree).unwrap();
        let manifest: EvidenceManifest = serde_json::from_str(
            &fs::read_to_string(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        (item, env, sealed_head, manifest)
    }

    fn decision_for(
        item: &WorkItem,
        sealed_head: &crate::model::GitOid,
        manifest: &EvidenceManifest,
        strategy: IntegrationStrategy,
        fx: &Fixture,
    ) -> ReviewDecision {
        ReviewDecision {
            id: ReviewDecisionId::new(),
            actor: ActorRef {
                kind: ActorKind::User,
                id: "user-1".into(),
            },
            attempt_id: item.attempts[0].id.clone(),
            environment_generation: 1,
            evidence_id: manifest.evidence_id.clone(),
            evidence_digest: manifest.bundle_digest.clone().unwrap(),
            baseline_oid: fx.baseline.clone(),
            reviewed_head_oid: sealed_head.clone(),
            expected_base_oid: fx.baseline.clone(),
            acknowledged_violations: Vec::new(),
            strategy,
            rationale: None,
            decided_at: Utc::now(),
        }
    }

    #[test]
    fn legacy_oid_target_repair_revokes_decision_and_preserves_candidate() {
        let actor = || ActorRef {
            kind: ActorKind::User,
            id: "user-1".into(),
        };
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, env, head, manifest) =
            to_awaiting_review_at_base(&fx, &forge, fx.baseline.as_str());
        let decision = decision_for(
            &item,
            &head,
            &manifest,
            IntegrationStrategy::FastForwardOnly,
            &fx,
        );
        assert!(matches!(
            forge.decide(&item.id, decision.clone(), &actor()),
            Err(ForgeError::DecisionInvalid { .. })
        ));
        // Emulate a decision recorded by the old host, without rewriting any
        // manifest or snapshot. Old history must survive recovery.
        forge
            .commit_event(
                &item.id,
                &actor(),
                EventPayload::ReviewDecided {
                    decision: Box::new(decision.clone()),
                },
            )
            .unwrap();
        let err = forge
            .apply_decision(&item.id, &decision.id, &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::DecisionInvalid { .. }));
        let before = forge.load(&item.id).unwrap();
        let review_query = || medousa_types::forge::ProjectReviewQuery {
            work_id: item.id.to_string(),
            attempt_id: None,
        };
        let old_review = crate::lifecycle::review(&forge, "user-1", review_query()).unwrap();
        assert!(
            !old_review["allowed_strategies"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("fast_forward_only"))
        );
        let manifest_path = forge
            .store()
            .item_dir(&item.id)
            .join("attempts/1/evidence/manifest.json");
        let sealed_bytes = fs::read(&manifest_path).unwrap();
        let repaired = forge
            .repair_git_target(
                &item.id,
                fx.baseline.as_str(),
                &fx.baseline,
                "main",
                "legacy OID branch target",
                &actor(),
            )
            .unwrap();
        assert_eq!(fs::read(&manifest_path).unwrap(), sealed_bytes);
        assert_eq!(repaired.id, item.id);
        assert_eq!(repaired.state, WorkState::AwaitingReview);
        let events = forge.store().replay(&item.id).unwrap();
        assert!(events.iter().any(|event| matches!(&event.payload, EventPayload::ReviewDecided { decision: prior } if prior.id == decision.id)));
        let audit = events
            .iter()
            .find(|event| matches!(&event.payload, EventPayload::GitTargetRepaired { .. }))
            .unwrap();
        assert_eq!(audit.actor, actor());
        assert!(
            matches!(&audit.payload, EventPayload::GitTargetRepaired { old_base_ref, branch, baseline_oid, invalidated_decisions, reason }
            if old_base_ref == fx.baseline.as_str() && branch == "main" && baseline_oid == &fx.baseline
                && invalidated_decisions == &vec![decision.id.clone()] && reason == "legacy OID branch target")
        );
        assert!(
            forge
                .repair_git_target(
                    &item.id,
                    fx.baseline.as_str(),
                    &fx.baseline,
                    "main",
                    "retry",
                    &actor()
                )
                .is_err()
        );
        assert_eq!(repaired.attempts, before.attempts);
        assert_eq!(repaired.environment, before.environment);
        assert!(repaired.review_decisions.is_empty());
        let fresh_review = crate::lifecycle::review(&forge, "user-1", review_query()).unwrap();
        assert!(
            fresh_review["allowed_strategies"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("fast_forward_only"))
        );
        assert_eq!(fresh_review["reviewed"], old_review["reviewed"]);
        assert_eq!(git_target(&repaired).unwrap().base_ref, "main");
        assert_eq!(fx.git.head_oid(&env.worktree).unwrap(), head);
        assert_eq!(forge.load(&item.id).unwrap().review_decisions.len(), 0);
        assert!(
            forge
                .apply_decision(&item.id, &decision.id, &actor())
                .is_err()
        );
        // Reopening the store proves the repair is log-backed, not a cache edit.
        drop(forge);
        let forge = Forge::open(&fx.forge_root).unwrap();
        let repaired = forge.load(&item.id).unwrap();
        assert_eq!(git_target(&repaired).unwrap().base_ref, "main");
        let fresh = decision_for(
            &repaired,
            &head,
            &manifest,
            IntegrationStrategy::FastForwardOnly,
            &fx,
        );
        forge.decide(&item.id, fresh.clone(), &actor()).unwrap();
        forge.apply_decision(&item.id, &fresh.id, &actor()).unwrap();
        assert_eq!(fx.git.local_branch_oid(&fx.repo, "main").unwrap(), head);
    }

    #[test]
    fn legacy_target_repair_rejects_wrong_owner_revision_baseline_and_advanced_base() {
        let actor = || ActorRef {
            kind: ActorKind::User,
            id: "user-1".into(),
        };
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _, _, _) = to_awaiting_review_at_base(&fx, &forge, fx.baseline.as_str());
        let repair = |old: &str, baseline: &GitOid, branch: &str, who: &ActorRef| {
            forge.repair_git_target(&item.id, old, baseline, branch, "test", who)
        };
        let stranger = ActorRef {
            kind: ActorKind::User,
            id: "not-owner".into(),
        };
        assert!(matches!(
            repair(fx.baseline.as_str(), &fx.baseline, "main", &stranger),
            Err(ForgeError::PolicyViolation(_))
        ));
        let profile = ActorRef {
            kind: ActorKind::Profile,
            id: actor().id,
        };
        assert!(repair(fx.baseline.as_str(), &fx.baseline, "main", &profile).is_err());
        for branch in [
            "HEAD",
            "refs/heads/main",
            "main~0",
            "missing",
            "--help",
            fx.baseline.as_str(),
        ] {
            assert!(
                repair(fx.baseline.as_str(), &fx.baseline, branch, &actor()).is_err(),
                "{branch}"
            );
        }
        assert!(repair("stale", &fx.baseline, "main", &actor()).is_err());
        assert!(
            repair(
                fx.baseline.as_str(),
                &GitOid::new("0".repeat(40)),
                "main",
                &actor()
            )
            .is_err()
        );
        fs::write(fx.repo.join("advance.txt"), "new\n").unwrap();
        fx.git
            .commit_checkpoint(&fx.repo, "advance", &CheckpointAuthor::default())
            .unwrap();
        assert!(matches!(
            repair(fx.baseline.as_str(), &fx.baseline, "main", &actor()),
            Err(ForgeError::BaseAdvanced { .. })
        ));
        assert_eq!(forge.load(&item.id).unwrap().target, item.target);
    }

    #[test]
    fn target_repair_rejects_active_executor_and_already_valid_target() {
        let actor = || ActorRef {
            kind: ActorKind::User,
            id: "user-1".into(),
        };
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _, _, _) = to_awaiting_review(&fx, &forge);
        assert!(
            forge
                .repair_git_target(
                    &item.id,
                    "main",
                    &fx.baseline,
                    "main",
                    "not legacy",
                    &actor()
                )
                .is_err()
        );
        let item = forge
            .register(
                "legacy",
                "b",
                &fx.repo,
                fx.baseline.as_str(),
                "user-1",
                &actor(),
            )
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert!(matches!(
            forge.repair_git_target(
                &item.id,
                fx.baseline.as_str(),
                &fx.baseline,
                "main",
                "busy",
                &actor()
            ),
            Err(ForgeError::AttemptAlreadyRunning(_))
        ));
    }

    #[test]
    fn local_branch_validation_ignores_tag_collisions_and_revision_work_can_be_preserved() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _, head, manifest) =
            to_awaiting_review_at_base(&fx, &forge, fx.baseline.as_str());
        fx.git
            .run(&fx.repo, &["tag", "main", head.as_str()])
            .unwrap();
        fx.git
            .run(&fx.repo, &["tag", "tag-only", head.as_str()])
            .unwrap();
        assert_eq!(
            fx.git.local_branch_oid(&fx.repo, "main").unwrap(),
            fx.baseline
        );
        assert_eq!(
            fx.git.resolve_base_oid(&fx.repo, "main").unwrap(),
            fx.baseline
        );
        assert_eq!(fx.git.resolve_base_oid(&fx.repo, "tag-only").unwrap(), head);
        assert!(fx.git.local_branch_oid(&fx.repo, "tag-only").is_err());
        assert!(fx.git.local_branch_oid(&fx.repo, "refs/tags/main").is_err());
        let decision = decision_for(
            &item,
            &head,
            &manifest,
            IntegrationStrategy::PreserveBranch,
            &fx,
        );
        forge.decide(&item.id, decision.clone(), &actor()).unwrap();
        forge
            .apply_decision(&item.id, &decision.id, &actor())
            .unwrap();
        assert_eq!(
            fx.git.local_branch_oid(&fx.repo, "main").unwrap(),
            fx.baseline
        );
    }

    #[test]
    fn cas_lock_failure_keeps_git_diagnostic_not_false_base_advanced() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _, head, manifest) = to_awaiting_review(&fx, &forge);
        let decision = decision_for(
            &item,
            &head,
            &manifest,
            IntegrationStrategy::FastForwardOnly,
            &fx,
        );
        forge.decide(&item.id, decision.clone(), &actor()).unwrap();
        let lock = fx.repo.join(".git/refs/heads/main.lock");
        fs::write(&lock, "held").unwrap();
        let err = forge
            .apply_decision(&item.id, &decision.id, &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::Git(_)), "{err}");
        assert!(err.to_string().contains("lock"));
        fs::remove_file(lock).unwrap();
        assert_eq!(
            fx.git.local_branch_oid(&fx.repo, "main").unwrap(),
            fx.baseline
        );
    }

    #[test]
    fn fast_forward_advances_base_and_syncs_checked_out_worktree() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _env, sealed_head, manifest) = to_awaiting_review(&fx, &forge);
        let decision = decision_for(
            &item,
            &sealed_head,
            &manifest,
            IntegrationStrategy::FastForwardOnly,
            &fx,
        );
        let decision_id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();
        let item = forge
            .apply_decision(&item.id, &decision_id, &actor())
            .unwrap();

        assert_eq!(item.state, WorkState::Accepted);
        assert_eq!(
            item.disposition,
            Some(AcceptedDisposition::BaseFastForwarded)
        );
        assert_eq!(fx.git.ref_oid(&fx.repo, "main").unwrap(), sealed_head);
        // Checked-out-base safety: the main checkout was synced to the moved ref.
        assert_eq!(
            fs::read_to_string(fx.repo.join("feature.txt")).unwrap(),
            "shipped\n"
        );
        assert!(fx.git.is_clean(&fx.repo).unwrap());
    }

    #[test]
    fn base_advancing_between_decision_and_apply_is_a_typed_error() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _env, sealed_head, manifest) = to_awaiting_review(&fx, &forge);
        let decision = decision_for(
            &item,
            &sealed_head,
            &manifest,
            IntegrationStrategy::FastForwardOnly,
            &fx,
        );
        let decision_id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();

        // Someone else lands a commit on main after the review.
        fs::write(fx.repo.join("other.txt"), "raced\n").unwrap();
        let raced = fx
            .git
            .commit_checkpoint(&fx.repo, "racing commit", &CheckpointAuthor::default())
            .unwrap();
        assert_ne!(raced, fx.baseline);

        let err = forge
            .apply_decision(&item.id, &decision_id, &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::BaseAdvanced { .. }));
        // Approval did not leak; the item is back at review.
        assert_eq!(
            forge.load(&item.id).unwrap().state,
            WorkState::AwaitingReview
        );
        // The forge branch still points at its sealed head.
        let env = forge.load(&item.id).unwrap().environment.unwrap();
        assert_eq!(fx.git.head_oid(&env.worktree).unwrap(), sealed_head);
    }

    #[test]
    fn oversized_patch_seals_and_exports_with_exact_evidence_digest() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("large patch", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let (item, lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        let env = item.environment.clone().unwrap();
        fs::write(
            env.worktree.join("large.txt"),
            "large patch line\n".repeat(600_000),
        )
        .unwrap();
        fs::write(env.worktree.join("binary.bin"), [0, 1, 2, 255]).unwrap();
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::AwaitingReview);
        let head = fx.git.head_oid(&env.worktree).unwrap();
        let evidence = forge.store().item_dir(&item.id).join("attempts/1/evidence");
        let manifest: EvidenceManifest =
            serde_json::from_slice(&fs::read(evidence.join("manifest.json")).unwrap()).unwrap();
        let patch = fs::read(evidence.join("patch.diff")).unwrap();
        assert!(patch.len() > crate::execution::MAX_CAPTURE_BYTES);
        assert_eq!(manifest.patch_digest, Digest::sha256_hex(&patch));
        assert!(!manifest.truncated);
        assert_eq!(manifest.baseline_oid, env.baseline_oid);
        assert_eq!(manifest.sealed_head_oid, head);
        let decision = decision_for(
            &item,
            &head,
            &manifest,
            IntegrationStrategy::ExportPatch,
            &fx,
        );
        let id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();
        let item = forge.apply_decision(&item.id, &id, &actor()).unwrap();
        assert_eq!(item.disposition, Some(AcceptedDisposition::PatchExported));
        let path = forge
            .store()
            .item_dir(&item.id)
            .join("dispositions")
            .join(format!("patch-{}.diff", id.storage_key()));
        let exported = fs::read(path).unwrap();
        assert_eq!(exported, patch);
        assert_eq!(Digest::sha256_hex(&exported), manifest.patch_digest);
        assert_eq!(fx.git.ref_oid(&fx.repo, "main").unwrap(), fx.baseline);
    }

    #[test]
    fn export_patch_produces_artifact_and_touches_no_refs() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _env, sealed_head, manifest) = to_awaiting_review(&fx, &forge);
        let decision = decision_for(
            &item,
            &sealed_head,
            &manifest,
            IntegrationStrategy::ExportPatch,
            &fx,
        );
        let decision_id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();
        let item = forge
            .apply_decision(&item.id, &decision_id, &actor())
            .unwrap();

        assert_eq!(item.disposition, Some(AcceptedDisposition::PatchExported));
        let dispositions = forge.store().item_dir(&item.id).join("dispositions");
        let patch = fs::read_dir(&dispositions)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let content = fs::read_to_string(&patch).unwrap();
        assert!(content.contains("feature.txt"));
        // Base untouched.
        assert_eq!(fx.git.ref_oid(&fx.repo, "main").unwrap(), fx.baseline);
    }

    #[test]
    fn discard_removes_worktree_and_branch() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, env, _sealed_head, _manifest) = to_awaiting_review(&fx, &forge);
        let worktree = env.worktree.clone();
        let branch = env.branch.clone();

        let item = forge.discard(&item.id, &actor()).unwrap();
        assert_eq!(item.state, WorkState::Discarded);
        assert!(!worktree.exists());
        assert!(!fx.git.branch_exists(&fx.repo, &branch));
        // Base untouched, terminal state survives reopen.
        assert_eq!(fx.git.ref_oid(&fx.repo, "main").unwrap(), fx.baseline);
        let forge2 = Forge::open(&fx.forge_root).unwrap();
        assert_eq!(forge2.load(&item.id).unwrap().state, WorkState::Discarded);
    }

    #[test]
    fn discard_while_executing_interrupts_and_removes_worktree() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register(
                "Close me",
                "teardown while editing",
                &fx.repo,
                "main",
                "user-1",
                &actor(),
            )
            .unwrap();
        let item = forge.provision(&item.id, &actor()).unwrap();
        let staging = item.environment.clone().unwrap();
        let (item, _lease) = forge
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert_eq!(item.state, WorkState::Executing);
        assert!(item.has_active_attempts());

        let discarded = forge.discard(&item.id, &actor()).unwrap();
        assert_eq!(discarded.state, WorkState::Discarded);
        assert!(!discarded.has_active_attempts());
        assert!(!staging.worktree.exists());
        assert!(!fx.git.branch_exists(&fx.repo, &staging.branch));
    }

    #[test]
    fn unacknowledged_violations_block_apply_until_acknowledged() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let policy = crate::model::WorkPolicy {
            allowed_paths: vec!["src/**".into()],
            ..Default::default()
        };
        let (_item, lease, env) = to_executing_with_policy(&fx, &forge, policy);
        fs::write(env.worktree.join("rogue.txt"), "outside policy\n").unwrap();
        let item = forge
            .complete_attempt(&lease, &SealOptions::default(), &actor())
            .unwrap();
        let sealed_head = fx.git.head_oid(&env.worktree).unwrap();
        let manifest: EvidenceManifest = serde_json::from_str(
            &fs::read_to_string(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let report: crate::model::PolicyReport = serde_json::from_str(
            &fs::read_to_string(
                forge
                    .store()
                    .item_dir(&item.id)
                    .join("attempts/1/evidence/policy.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(report.violations.len(), 1);

        // Decision without acknowledgment → blocked.
        let mut decision = decision_for(
            &item,
            &sealed_head,
            &manifest,
            IntegrationStrategy::PreserveBranch,
            &fx,
        );
        decision.attempt_id = lease.attempt_id.clone();
        let unack_id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();
        let err = forge
            .apply_decision(&item.id, &unack_id, &actor())
            .unwrap_err();
        assert!(matches!(err, ForgeError::PolicyViolation(_)));

        // Decision with acknowledgment → applies.
        let mut acked = decision_for(
            &item,
            &sealed_head,
            &manifest,
            IntegrationStrategy::PreserveBranch,
            &fx,
        );
        acked.attempt_id = lease.attempt_id.clone();
        acked.acknowledged_violations = vec![report.violations[0].id.clone()];
        let acked_id = acked.id.clone();
        forge.decide(&item.id, acked, &actor()).unwrap();
        let item = forge.apply_decision(&item.id, &acked_id, &actor()).unwrap();
        assert_eq!(item.state, WorkState::Accepted);
    }

    #[test]
    fn invalidate_decision_removes_it_from_review() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let (item, _env, sealed_head, manifest) = to_awaiting_review(&fx, &forge);
        let decision = decision_for(
            &item,
            &sealed_head,
            &manifest,
            IntegrationStrategy::PreserveBranch,
            &fx,
        );
        let decision_id = decision.id.clone();
        forge.decide(&item.id, decision, &actor()).unwrap();
        let item = forge
            .invalidate_decision(&item.id, &decision_id, "superseded", &actor())
            .unwrap();
        assert!(item.review_decisions.is_empty());
        // Fold agrees after a restart.
        let forge2 = Forge::open(&fx.forge_root).unwrap();
        assert!(forge2.load(&item.id).unwrap().review_decisions.is_empty());
    }

    #[test]
    fn lease_generations_are_monotonic_across_attempts() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();
        let mut generations = Vec::new();
        for _ in 0..3 {
            let (_item, lease) = forge
                .begin_attempt(&item.id, script_executor(), None, &actor())
                .unwrap();
            generations.push(lease.generation);
            forge
                .interrupt_attempt(&lease, RecoveryDisposition::NotResumable, &actor())
                .unwrap();
        }
        assert_eq!(generations, vec![1, 2, 3]);
        // And they survive a restart (derived from the log, not memory).
        let forge2 = Forge::open(&fx.forge_root).unwrap();
        let (_item, lease) = forge2
            .begin_attempt(&item.id, script_executor(), None, &actor())
            .unwrap();
        assert_eq!(lease.generation, 4);
    }

    #[test]
    fn snapshot_cache_is_rebuilt_from_events_when_stale() {
        let fx = fixture();
        let forge = Forge::open(&fx.forge_root).unwrap();
        let item = forge
            .register("t", "b", &fx.repo, "main", "user-1", &actor())
            .unwrap();
        forge.provision(&item.id, &actor()).unwrap();

        // Delete the cache entirely — fold-from-events must rebuild it.
        fs::remove_file(forge.store().snapshot_path(&item.id)).unwrap();
        let loaded = forge.load(&item.id).unwrap();
        assert_eq!(loaded.state, WorkState::Ready);
        assert!(loaded.environment.is_some());
        // And the cache is refreshed on load.
        let envelope = forge.store().read_snapshot(&item.id).unwrap().unwrap();
        assert_eq!(envelope.item.state, WorkState::Ready);
        let _ = Digest::sha256_hex(b"unused-import-guard");
    }
}

#[cfg(test)]
#[path = "project_creation_tests.rs"]
mod project_creation_tests;
