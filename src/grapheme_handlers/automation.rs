//! Local owner event scripts. Commit dispatch intent before running host calls.
pub(super) mod signals;
use super::{GraphemeApiState, preview};
use crate::grapheme_agent_tools::{self as agent_tools, ToolCall};
use crate::grapheme_daemon as code;
use crate::{
    grapheme_script::store::GraphemeScriptStore,
    request_principal::{Capability, PrincipalKind, RequestPrincipal, TransportClass},
};
use anyhow::{Context, Result, ensure};
use axum::{Extension, Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use medousa_forge::{
    automation::{Fact, Projector},
    events::EventPayload,
    execution::{ExecutionClass, MAX_STORE_PAYLOAD_BYTES},
    forge::Forge,
    model::{AttemptState, WorkId},
};
use medousa_local_credential::LocalCredentialSet;
use medousa_script_preview::{Script, Snapshot, event::Action};
use medousa_store::{DurabilityLevel, StorePath};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use stasis::application::orchestration::tool_registry::ToolRegistry;
use std::{path::PathBuf, sync::Arc, time::Duration};

const DIR: &str = "event-scripts-v1";
const MAX_RUNS: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    workshop: String,
    work_id: WorkId,
    command: Command,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    List,
    Events,
    History,
    Inbox,
    Acknowledge {
        run_id: usize,
    },
    Discover,
    ProposeSource {
        kind: Kind,
        subject: String,
    },
    ApproveSource {
        id: String,
        revision: u64,
        expires_at: DateTime<Utc>,
        reusable: bool,
    },
    RevokeSource {
        id: String,
        revision: u64,
    },
    Register {
        #[serde(default)]
        source: Option<String>,
        id: String,
        script: Script,
        kind: Kind,
    },
    Enable {
        id: String,
        revision: u64,
        expires_at: DateTime<Utc>,
        #[serde(default)]
        approved_calls: Vec<ToolCall>,
        #[serde(default)]
        approved_bots: code::BotApproval,
    },
    Disable {
        id: String,
        revision: u64,
    },
    Remove {
        id: String,
        revision: u64,
    },
    Replay {
        id: String,
        revision: u64,
        event_id: String,
        request_id: String,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    AttemptCompleted,
    AttemptFailed,
    Accepted,
    Merged,
    AfterToolLoop,
    TurnEnded,
    GithubCi,
    Webhook,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Event {
    id: String,
    seq: u64,
    kind: Kind,
    at: DateTime<Utc>,
    causation: String,
    fact: Value,
}
#[derive(Clone, Serialize, Deserialize)]
struct Credential {
    id: String,
    generation: u64,
}
impl Credential {
    fn from(p: &RequestPrincipal) -> Result<Self> {
        ensure!(
            p.kind() == PrincipalKind::LocalApp
                && p.transport() == TransportClass::Loopback
                && [
                    Capability::AdminExecute,
                    Capability::ContentRead,
                    Capability::WorkspaceWrite
                ]
                .iter()
                .all(|c| p.capabilities().contains(*c)),
            "local operator required"
        );
        Ok(Self {
            id: p
                .credential_id()
                .context("missing credential")?
                .as_str()
                .into(),
            generation: p.revocation_generation(),
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Subscription {
    #[serde(default)]
    source: Option<String>,
    id: String,
    revision: u64,
    kind: Kind,
    script: Script,
    binding: String,
    #[serde(default)]
    approved_calls: Vec<ToolCall>,
    #[serde(default)]
    approved_bots: code::BotApproval,
    after_seq: u64,
    enabled: bool,
    expires_at: Option<DateTime<Utc>>,
    credential: Credential,
}
#[derive(Serialize, Deserialize)]
struct Run {
    run_id: usize,
    subscriber: String,
    revision: u64,
    script: Script,
    event: Event,
    request_id: Option<String>,
    queued_at: DateTime<Utc>,
    status: Status,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
enum Status {
    Pending,
    Running,
    Failed { error: String },
    Succeeded { result: Value },
}
#[derive(Serialize, Deserialize)]
struct Notice {
    run_id: usize,
    action: Action,
    acknowledged: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    #[serde(default)]
    signals: Vec<Event>,
    #[serde(default)]
    sources: Vec<signals::Source>,
    next: u64,
    workshop: String,
    owner: String,
    work_id: WorkId,
    subscriptions: Vec<Subscription>,
    runs: Vec<Run>,
    inbox: Vec<Notice>,
}
impl Subscription {
    fn matches(&self, event: &Event) -> bool {
        self.kind == event.kind
            && (!self.kind.signal() || event.fact["source"].as_str() == self.source.as_deref())
    }
}
impl Ledger {
    fn check_source(&self, host: &Automation, s: &Subscription) -> Result<()> {
        if matches!(s.kind, Kind::GithubCi | Kind::Webhook) {
            self.sources
                .iter()
                .find(|a| Some(&a.id) == s.source.as_ref() && a.kind == s.kind)
                .context("unknown source")?
                .active(host)?;
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        use std::collections::HashSet;
        let mut ids = HashSet::new();
        ensure!(
            self.next > 0
                && self.subscriptions.len() <= 16
                && self
                    .subscriptions
                    .iter()
                    .all(|s| s.revision > 0 && s.revision < self.next && ids.insert(&s.id)),
            "invalid subscriptions"
        );
        let mut automatic = HashSet::new();
        let mut replays = HashSet::new();
        ensure!(self.runs.len() <= MAX_RUNS, "invalid history");
        for (i, r) in self.runs.iter().enumerate() {
            ensure!(
                r.run_id == i + 1
                    && r.revision < self.next
                    && match &r.request_id {
                        Some(key) => replays.insert(key),
                        None => automatic.insert((&r.subscriber, r.revision, &r.event.id)),
                    },
                "invalid dispatch"
            );
        }
        let mut receipts = HashSet::new();
        for n in &self.inbox {
            ensure!(n.run_id>0 && receipts.insert(n.run_id) && self.runs.get(n.run_id-1).is_some_and(|r|matches!(&r.status,Status::Succeeded{result} if result["action"]==n.action.kind && result["event_id"]==r.event.id)),"inconsistent action receipt");
        }
        Ok(())
    }

    fn find(&self, id: &str, revision: u64) -> Result<usize> {
        self.subscriptions
            .iter()
            .position(|s| s.id == id && s.revision == revision)
            .context("subscription or revision mismatch")
    }
    fn queue(&mut self, i: usize, e: &Event, request_id: Option<String>) -> Result<usize> {
        ensure!(self.runs.len() < MAX_RUNS, "history full");
        let s = &self.subscriptions[i];
        let run_id = self.runs.len() + 1;
        self.runs.push(Run {
            run_id,
            subscriber: s.id.clone(),
            revision: s.revision,
            script: s.script.clone(),
            event: e.clone(),
            request_id,
            queued_at: Utc::now(),
            status: Status::Pending,
        });
        Ok(run_id)
    }
    fn cancel(&mut self, id: &str) {
        for r in &mut self.runs {
            if r.subscriber == id && matches!(r.status, Status::Pending | Status::Running) {
                r.status = Status::Failed {
                    error: "subscription revoked".into(),
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct Automation {
    tools: Option<Arc<dyn ToolRegistry>>,
    #[cfg(test)]
    fixture: Option<Arc<code::Host>>,
    forge: Arc<Forge>,
    credentials: Arc<LocalCredentialSet>,
    lifecycle: crate::credential_lifecycle::CredentialLifecycle,
    scripts: PathBuf,
    policy: PathBuf,
    owner: fn() -> String,
}
impl Automation {
    pub fn start(
        forge: Arc<Forge>,
        credentials: Arc<LocalCredentialSet>,
        lifecycle: crate::credential_lifecycle::CredentialLifecycle,
        tools: Arc<dyn ToolRegistry>,
    ) -> Self {
        let host = Self {
            tools: Some(Arc::new(crate::tools::PolicyAwareToolRegistry::new(
                tools,
                vec![],
                crate::engine_context::EngineExecutionLane::Scheduled,
            ))),
            #[cfg(test)]
            fixture: None,
            forge,
            credentials,
            lifecycle,
            scripts: GraphemeScriptStore::root_dir(),
            policy: crate::capability_catalog::capabilities_manifest_path(),
            owner: crate::user_profiles::resolve_workshop_identity_user_id,
        };
        let _ = signals::BUS.set(host.clone());
        host.spawn();
        host
    }
    fn router(&self) -> Result<Arc<code::Host>> {
        #[cfg(test)]
        if let Some(host) = &self.fixture {
            return Ok(host.clone());
        }
        code::host()
    }
    fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let host = self.clone();
        tokio::spawn(async move {
            loop {
                if host.router().is_ok()
                    && let Err(e) = host.sweep().await
                {
                    tracing::warn!(error=%e,"event script recovery failed");
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        })
    }
    async fn io<T: Send + 'static>(
        &self,
        f: impl FnOnce(Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let host = self.clone();
        self.forge
            .execution()
            .context("execution unavailable")?
            .run(
                ExecutionClass::StoreIo,
                MAX_STORE_PAYLOAD_BYTES,
                move || Ok(f(host)),
            )
            .await?
    }
    async fn sweep(&self) -> Result<()> {
        let names = self
            .io(|h| {
                let root = h.forge.store().store_root();
                let dir = StorePath::parse(DIR)?;
                if !root.is_dir(&dir)? {
                    return Ok(Vec::new());
                }
                Ok(root
                    .list_directory_utf8(&dir)?
                    .into_iter()
                    .filter_map(|e| e.name.strip_suffix(".json").map(str::to_owned))
                    .collect())
            })
            .await?;
        for key in names {
            if let Err(e) = self.io(move |h| h.access(&key, None)).await {
                tracing::warn!(error=%e,"event script ledger unavailable");
            }
        }
        Ok(())
    }
    pub(super) fn manual_scope(
        &self,
        p: &RequestPrincipal,
        source: &str,
    ) -> Result<Arc<dyn Fn() -> Result<()> + Send + Sync>> {
        let this = self.clone();
        let lease = self.lifecycle.lease(p).context("credential required")?;
        let source = source.to_owned();
        Ok(Arc::new(move || {
            ensure!(
                !this
                    .lifecycle
                    .is_revoked(lease.credential_id(), lease.generation()),
                "credential revoked"
            );
            crate::grapheme_workshop::enforce_grapheme_allowlist(&source)
                .map_err(anyhow::Error::msg)
        }))
    }
    fn current(&self, c: &Credential) -> Result<()> {
        ensure!(
            self.credentials.is_current(&c.id, c.generation)
                && !self.lifecycle.is_revoked(&c.id, c.generation),
            "credential revoked"
        );
        Credential::from(&RequestPrincipal::local_app_with_generation(
            c.id.as_str().into(),
            TransportClass::Loopback,
            c.generation,
        ))?;
        Ok(())
    }
    fn snapshot(&self, script: &Script) -> Result<Snapshot> {
        let allowed =
            preview::allowed_at(&self.policy).map_err(|_| anyhow::anyhow!("policy unavailable"))?;
        let (entry, source) = GraphemeScriptStore::snapshot_at(&self.scripts, &script.id)
            .map_err(|_| anyhow::anyhow!("saved script unavailable"))?;
        ensure!(
            entry.body_hash == crate::grapheme_script::store::content_hash(&source),
            "script bytes changed"
        );
        let catalog = crate::grapheme_host_catalog::discover_modules_with_host();
        Ok(Snapshot {
            authority: authority()?,
            allowed,
            catalog,
            source,
            declared_modules: entry.modules,
            saved: Script {
                id: entry.id,
                version: entry.version,
                body_hash: entry.body_hash,
            },
        })
    }
    fn check(&self, s: &Subscription) -> Result<Snapshot> {
        self.current(&s.credential)?;
        ensure!(
            s.enabled && s.expires_at.is_some_and(|t| t > Utc::now()),
            "disabled or expired"
        );
        let snapshot = self.snapshot(&s.script)?;
        ensure!(
            binding(&snapshot, &s.script)? == s.binding,
            "policy or script changed"
        );
        Ok(snapshot)
    }
    fn source(&self, l: &Ledger) -> Result<(u64, Vec<Event>)> {
        ensure!(
            l.owner == (self.owner)() && l.workshop == authority()?,
            "scope changed"
        );
        let (journal, facts) =
            Projector::new(self.forge.clone(), l.workshop.clone(), l.work_id.clone())?
                .script_source(&l.owner)?;
        let tail = journal.last().context("missing journal")?.seq;
        let mut events = Vec::new();
        // Recovery can repeat AttemptEnded after a torn seal. Only publish
        // completion at commit of its addressed, evidenced seal, once per attempt.
        use medousa_forge::events::OperationKind;
        let mut seals = std::collections::HashMap::new();
        let mut evidence = std::collections::HashSet::new();
        let mut completed = std::collections::HashSet::new();
        let mut seen = std::collections::HashSet::new();
        for e in journal {
            let (attempt_id, kind, label) = match e.payload {
                EventPayload::OperationStarted {
                    kind: OperationKind::Seal,
                    operation_id,
                    attempt_id: Some(id),
                } => {
                    seals.insert(operation_id, id);
                    continue;
                }
                EventPayload::OperationAborted { operation_id, .. } => {
                    seals.remove(&operation_id);
                    continue;
                }
                EventPayload::EvidenceSealed { attempt_id, .. } => {
                    evidence.insert(attempt_id);
                    continue;
                }
                EventPayload::AttemptEnded {
                    attempt_id,
                    state: AttemptState::Completed,
                    ..
                } => {
                    completed.insert(attempt_id);
                    continue;
                }
                EventPayload::OperationCommitted { operation_id, .. } => {
                    let Some(id) = seals.remove(&operation_id) else {
                        continue;
                    };
                    if !completed.contains(&id) || !evidence.contains(&id) {
                        continue;
                    }
                    (id, Kind::AttemptCompleted, "completed")
                }
                EventPayload::AttemptEnded {
                    attempt_id,
                    state: AttemptState::Failed,
                    ..
                } => (attempt_id, Kind::AttemptFailed, "failed"),
                _ => continue,
            };
            if seen.insert(attempt_id.clone()) {
                events.push(Event {
                    id: format!("{}:{}:{label}", e.work_id, e.seq),
                    seq: e.seq,
                    kind,
                    at: e.at,
                    causation: attempt_id.to_string(),
                    fact: json!({"type":format!("forge.attempt.{label}"),"attempt_id":attempt_id}),
                });
            }
        }
        for (seq, e) in facts {
            events.push(Event {
                id: e.id,
                seq,
                kind: match e.fact {
                    Fact::Accepted { .. } => Kind::Accepted,
                    Fact::Merged { .. } => Kind::Merged,
                },
                at: e.at,
                causation: e.causation.to_string(),
                fact: json!(e.fact),
            })
        }
        events.sort_by_key(|e| e.seq);
        events.extend(l.signals.iter().cloned());
        ensure!(
            l.subscriptions.iter().all(|s| s.after_seq
                <= if s.kind.signal() {
                    l.signals.len() as u64
                } else {
                    tail
                })
                && l.runs.iter().all(|r| events.contains(&r.event)),
            "journal changed"
        );

        Ok((tail, events))
    }
    fn access(&self, key: &str, request: Option<(Credential, Request)>) -> Result<Value> {
        self.transact(key, request, self.forge.store().transaction())
    }
    fn transact(
        &self,
        key: &str,
        request: Option<(Credential, Request)>,
        transaction: &medousa_store::FileTransaction,
    ) -> Result<Value> {
        WorkId::parse_storage(key).map_err(anyhow::Error::msg)?;
        let store = self.forge.store();
        let root = store.store_root();
        let path = StorePath::parse(&format!("{DIR}/{key}.json"))?;
        let lock = root.open_lock_file(&StorePath::parse(&format!("{DIR}/{key}.lock"))?)?;
        fs2::FileExt::lock_exclusive(&lock)?;
        let mut l: Ledger = match root.read_limited(&path, MAX_STORE_PAYLOAD_BYTES as u64) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.is_not_found() => {
                let (_, r) = request.as_ref().context("missing ledger")?;
                Ledger {
                    next: 1,
                    signals: vec![],
                    sources: vec![],
                    work_id: r.work_id.clone(),
                    owner: (self.owner)(),
                    workshop: authority()?,
                    subscriptions: vec![],
                    runs: vec![],
                    inbox: vec![],
                }
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            l.work_id.storage_key() == key && !l.owner.is_empty(),
            "ledger scope mismatch"
        );
        l.validate()?;
        if request.is_none()
            && !l.subscriptions.iter().any(|s| s.enabled)
            && !l.runs.iter().any(|r| matches!(r.status, Status::Pending))
        {
            return Ok(Value::Null);
        }
        let save = |l: &Ledger| -> Result<()> {
            l.validate()?;
            let bytes = serde_json::to_vec(l)?;
            ensure!(bytes.len() <= MAX_STORE_PAYLOAD_BYTES, "ledger full");
            transaction.replace_snapshot(&path, &bytes, DurabilityLevel::Synced)?;
            Ok(())
        };
        let (tail, events) = self.source(&l)?;
        if let Some((credential, r)) = request {
            self.current(&credential)?;
            ensure!(
                l.workshop == r.workshop && l.work_id == r.work_id,
                "scope mismatch"
            );
            let response = self.control(&mut l, credential, r.command, tail, &events)?;
            if response.0 {
                save(&l)?
            }
            return Ok(response.1);
        }
        for run in &mut l.runs {
            if matches!(run.status, Status::Running) {
                run.status = Status::Failed {
                    error: "outcome unknown after interruption; reconcile before replay".into(),
                };
                save(&l)?;
                return Ok(Value::Null);
            }
        }
        // One dispatch per pass per work. Read the durable reservation before
        // deriving more. The source is append-only; no volatile cursor or wake.
        let index = if let Some(i) = l
            .runs
            .iter()
            .position(|r| matches!(r.status, Status::Pending))
        {
            i
        } else {
            let next = events.iter().find_map(|e| {
                l.subscriptions
                    .iter()
                    .position(|s| {
                        s.enabled
                            && e.seq > s.after_seq
                            && s.matches(e)
                            && !l.runs.iter().any(|r| {
                                r.subscriber == s.id
                                    && r.revision == s.revision
                                    && r.event.id == e.id
                                    && r.request_id.is_none()
                            })
                    })
                    .map(|i| (i, e))
            });
            let Some((i, e)) = next else {
                return Ok(Value::Null);
            };
            let id = l.queue(i, e, None)?;
            save(&l)?;
            id - 1
        };
        // Persist intent before leaving the transaction. A crash during a
        // non-idempotent call is indeterminate; never retry it on restart.
        l.runs[index].status = Status::Running;
        save(&l)?;
        drop(lock);
        let outcome = self.evaluate(&l, &l.runs[index]);
        let claimed = l.runs[index].run_id;
        let lock = root.open_lock_file(&StorePath::parse(&format!("{DIR}/{key}.lock"))?)?;
        fs2::FileExt::lock_exclusive(&lock)?;
        let mut l: Ledger =
            serde_json::from_slice(&root.read_limited(&path, MAX_STORE_PAYLOAD_BYTES as u64)?)?;
        let index = l
            .runs
            .iter()
            .position(|r| r.run_id == claimed)
            .context("missing claim")?;
        let run = &l.runs[index];
        if !matches!(run.status, Status::Running) {
            return Ok(Value::Null);
        }
        l.runs[index].status = match outcome {
            Ok((result, action)) => {
                if let Some(action) = action {
                    l.inbox.push(Notice {
                        run_id: run.run_id,
                        action,
                        acknowledged: false,
                    })
                }
                Status::Succeeded { result }
            }
            Err(e) => Status::Failed {
                error: e.to_string().chars().take(192).collect(),
            },
        };
        save(&l)?;
        Ok(Value::Null)
    }
    fn evaluate(&self, l: &Ledger, r: &Run) -> Result<(Value, Option<Action>)> {
        let s = &l.subscriptions[l.find(&r.subscriber, r.revision)?];
        ensure!(
            s.script == r.script
                && s.kind == r.event.kind
                && (r.request_id.is_some() || r.event.seq > s.after_seq),
            "dispatch mismatch"
        );
        l.check_source(self, s)?;
        let snapshot = self.check(s)?;
        let mut input = json!(r.event);
        input["work_id"] = json!(l.work_id);
        input["workshop"] = json!(l.workshop);
        input["run_id"] = json!(r.run_id);

        let scope_self = self.clone();
        let sub = s.clone();
        let key = l.work_id.storage_key();
        let check = Arc::new(move || {
            let root = scope_self.forge.store().store_root();
            let path = StorePath::parse(&format!("{DIR}/{key}.json"))?;
            let live: Ledger =
                serde_json::from_slice(&root.read_limited(&path, MAX_STORE_PAYLOAD_BYTES as u64)?)?;
            let i = live.find(&sub.id, sub.revision)?;
            ensure!(
                live.owner == (scope_self.owner)() && live.workshop == authority()?,
                "owner changed"
            );
            live.check_source(&scope_self, &live.subscriptions[i])?;
            scope_self.check(&live.subscriptions[i])?;
            Ok(())
        });
        let allowed = code::capabilities(&snapshot.source, &snapshot.allowed)?;
        let runtime = tokio::runtime::Handle::try_current()?;
        let principal = RequestPrincipal::worker(l.owner.clone());
        let agent = if agent_tools::uses(&snapshot.source)? {
            let registry = self
                .tools
                .clone()
                .context("event agent tools are unavailable")?;
            let id = format!("event-script-{}-{}", l.work_id.storage_key(), r.run_id);
            let turn = agent_tools::event_turn(&id, &l.owner, principal.clone())?;
            Some(agent_tools::Scope::event(
                registry,
                turn,
                runtime.clone(),
                check.clone(),
                s.approved_calls.clone(),
            ))
        } else {
            None
        };
        let scope = code::Scope {
            host: self.router()?,
            principal,
            input,
            check,
            runtime,
        };
        let (state, mut action) = agent_tools::with_scope(agent, || {
            code::execute_event(scope, &snapshot.source, &allowed, s.approved_bots.clone())
        })?;
        ensure!(
            serde_json::to_vec(&state)?.len() <= 32768,
            "output exceeds history limit"
        );
        if let Some(a) = &mut action {
            a.message = a
                .message
                .replace("{work_id}", &l.work_id.to_string())
                .replace("{kind}", json!(r.event.kind).as_str().unwrap_or_default())
                .replace("{event_id}", &r.event.id);
        }
        // The notice receipt is independent of any later call's return value.
        let result = match &action {
            Some(a) => json!({"action":a.kind,"event_id":r.event.id,"output":state}),
            None => state,
        };
        let outcome = (result, action);
        self.check(s)?;
        ensure!(
            l.owner == (self.owner)() && l.workshop == authority()?,
            "scope changed"
        );
        Ok(outcome)
    }
    fn control(
        &self,
        l: &mut Ledger,
        c: Credential,
        cmd: Command,
        tail: u64,
        events: &[Event],
    ) -> Result<(bool, Value)> {
        use Command::*;
        match cmd {
            Events => return Ok((false, json!({"events":events}))),
            List => return Ok((false, json!({"subscriptions":l.subscriptions}))),
            History => return Ok((false, json!({"runs":l.runs}))),
            Inbox => return Ok((false, json!({"inbox":l.inbox}))),
            Acknowledge { run_id } => {
                l.inbox
                    .iter_mut()
                    .find(|n| n.run_id == run_id)
                    .context("notice not found")?
                    .acknowledged = true;
            }
            Discover => {
                return Ok((
                    false,
                    json!({"kinds":[Kind::AttemptCompleted,Kind::AttemptFailed,Kind::Merged,Kind::Accepted,Kind::AfterToolLoop,Kind::TurnEnded,Kind::GithubCi,Kind::Webhook],"sources":l.sources}),
                ));
            }
            ProposeSource { kind, subject } => {
                ensure!(
                    matches!(kind, Kind::GithubCi | Kind::Webhook)
                        && !subject.trim().is_empty()
                        && subject.len() <= 200
                        && l.sources.len() < 32,
                    "invalid source"
                );
                if let Some(source) = l.sources.iter().find(|s| {
                    s.kind == kind && s.subject == subject && s.reusable && s.active(self).is_ok()
                }) {
                    return Ok((false, json!({"source":source})));
                }
                let source = signals::Source {
                    id: uuid::Uuid::new_v4().simple().to_string(),
                    revision: l.next,
                    kind,
                    subject,
                    approved_until: None,
                    reusable: false,
                    credential: c,
                };
                l.next = l.next.checked_add(1).context("revision exhausted")?;
                l.sources.push(source.clone());
                return Ok((true, json!({"source":source})));
            }
            ApproveSource {
                id,
                revision,
                expires_at,
                reusable,
            } => {
                let source = l
                    .sources
                    .iter_mut()
                    .find(|s| s.id == id && s.revision == revision)
                    .context("source revision changed")?;
                ensure!(
                    source.approved_until.is_none()
                        && expires_at > Utc::now()
                        && expires_at <= Utc::now() + chrono::Duration::days(30),
                    "invalid approval"
                );
                source.revision = l.next;
                source.credential = c;
                source.reusable = reusable;
                source.approved_until = Some(expires_at);
            }
            RevokeSource { id, revision } => {
                let i = l
                    .sources
                    .iter()
                    .position(|s| s.id == id && s.revision == revision)
                    .context("source revision changed")?;
                l.sources.remove(i);
                let mut cancelled = vec![];
                for s in &mut l.subscriptions {
                    if s.source.as_ref() == Some(&id) {
                        s.enabled = false;
                        s.revision = l.next;
                        cancelled.push(s.id.clone())
                    }
                }
                for sub in cancelled {
                    l.cancel(&sub)
                }
            }
            Register {
                id,
                kind,
                script,
                source,
            } => {
                ensure!(
                    if kind.signal() {
                        source
                            .as_ref()
                            .is_some_and(|x| !x.trim().is_empty() && x.len() <= 256)
                    } else {
                        source.is_none()
                    },
                    "session or approved source required for signals only"
                );
                if matches!(kind, Kind::GithubCi | Kind::Webhook) {
                    let provider = l
                        .sources
                        .iter()
                        .find(|s| Some(&s.id) == source.as_ref() && s.kind == kind)
                        .context("source not found")?;
                    provider.active(self)?;
                    ensure!(
                        provider.reusable || !l.subscriptions.iter().any(|s| s.source == source),
                        "source not reusable"
                    );
                }

                WorkId::parse_storage(&id).map_err(anyhow::Error::msg)?;
                ensure!(
                    script.version > 0
                        && script.id.len() <= 128
                        && l.subscriptions.len() < 16
                        && !l.subscriptions.iter().any(|s| s.id == id),
                    "invalid or duplicate registration"
                );
                let binding = binding(&self.snapshot(&script)?, &script)?;
                l.subscriptions.push(Subscription {
                    source,
                    id,
                    kind,
                    script,
                    binding,
                    approved_calls: Vec::new(),
                    approved_bots: code::BotApproval::default(),
                    revision: l.next,
                    enabled: false,
                    after_seq: if kind.signal() {
                        l.signals.len() as u64
                    } else {
                        tail
                    },
                    expires_at: None,
                    credential: c,
                });
            }
            Enable {
                id,
                revision,
                expires_at,
                approved_calls,
                approved_bots,
            } => {
                let i = l.find(&id, revision)?;
                let s = &mut l.subscriptions[i];
                ensure!(
                    !s.enabled && expires_at <= Utc::now() + chrono::Duration::days(30),
                    "disable first or shorten expiry"
                );
                ensure!(
                    approved_calls.len() <= 16
                        && serde_json::to_vec(&approved_calls)?.len() <= 16_384
                        && approved_calls
                            .iter()
                            .all(|call| !call.tool.is_empty() && call.input.is_object()),
                    "invalid approved tool calls"
                );
                approved_bots.validate()?;
                s.approved_bots = approved_bots;
                s.approved_calls = approved_calls;
                s.expires_at = Some(expires_at);
                s.enabled = true;
                s.after_seq = if s.kind.signal() {
                    l.signals.len() as u64
                } else {
                    tail
                };
                s.credential = c;
                s.revision = l.next;
                self.check(s)?;
                l.check_source(self, &l.subscriptions[i])?;
            }
            Disable { id, revision } => {
                let i = l.find(&id, revision)?;
                l.cancel(&id);
                l.subscriptions[i].enabled = false;
                l.subscriptions[i].revision = l.next;
            }
            Remove { id, revision } => {
                let i = l.find(&id, revision)?;
                l.cancel(&id);
                l.subscriptions.remove(i);
            }
            Replay {
                id,
                revision,
                event_id,
                request_id,
            } => {
                WorkId::parse_storage(&request_id).map_err(anyhow::Error::msg)?;
                let i = l.find(&id, revision)?;
                let s = &l.subscriptions[i];
                ensure!(
                    s.credential.id == c.id && s.credential.generation == c.generation,
                    "different credential"
                );
                self.check(s)?;
                l.check_source(self, &l.subscriptions[i])?;
                let event = events
                    .iter()
                    .find(|e| e.id == event_id && s.matches(e))
                    .context("no matching event")?;
                let (changed, run_id) = if let Some(r) = l
                    .runs
                    .iter()
                    .find(|r| r.request_id.as_ref() == Some(&request_id))
                {
                    ensure!(
                        r.subscriber == id && r.revision == revision && r.event == *event,
                        "replay key conflict"
                    );
                    (false, r.run_id)
                } else {
                    (true, l.queue(i, event, Some(request_id))?)
                };
                return Ok((changed, json!({"run_id":run_id})));
            }
        }
        l.next = l.next.checked_add(1).context("revision exhausted")?;
        Ok((true, json!({"subscriptions":l.subscriptions})))
    }
}
fn authority() -> Result<String> {
    Ok(crate::workshop_authority::current()
        .map_err(anyhow::Error::msg)?
        .to_string())
}
fn binding(snapshot: &Snapshot, script: &Script) -> Result<String> {
    use sha2::{Digest, Sha256};
    ensure!(&snapshot.saved == script, "script changed");
    let caps = code::capabilities(&snapshot.source, &snapshot.allowed)?;
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            script,
            caps,
            &snapshot.allowed,
            &snapshot.authority
        ))?)
    ))
}
impl Automation {
    async fn request(
        &self,
        p: RequestPrincipal,
        r: Request,
    ) -> Result<Json<Value>, (StatusCode, String)> {
        let denied = || {
            (
                StatusCode::FORBIDDEN,
                "local workshop owner required".into(),
            )
        };
        let c = Credential::from(&p).map_err(|_| denied())?;
        self.current(&c).map_err(|_| denied())?;
        if authority().ok().as_ref() != Some(&r.workshop)
            || WorkId::parse_storage(r.work_id.as_str()).is_err()
        {
            return Err(denied());
        }
        self.io(move |h| h.access(&r.work_id.storage_key(), Some((c, r))))
            .await
            .map(Json)
            .map_err(|e| {
                (
                    StatusCode::CONFLICT,
                    e.to_string().chars().take(192).collect(),
                )
            })
    }
}
pub(super) async fn handle(
    State(state): State<GraphemeApiState>,
    Extension(p): Extension<RequestPrincipal>,
    nested: Option<Extension<code::ScriptCall>>,
    Json(r): Json<Request>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if nested.is_some()
        && matches!(
            r.command,
            Command::ApproveSource { .. } | Command::Enable { .. }
        )
    {
        return Err((
            StatusCode::FORBIDDEN,
            "direct owner approval required".into(),
        ));
    }
    state.automation.request(p, r).await
}

#[cfg(test)]
mod tests;
