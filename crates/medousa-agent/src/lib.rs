//! Embeddable agent, independent of the Medousa HTTP client and daemon.
//!
//! See [`Agent`] for a minimal offline example. A session stores successful
//! user/assistant exchanges, not a durable tool execution log. Tool effects
//! are not rolled back on failure. Models, storage and hooks are trusted host
//! code: they must not block the async executor or spawn unmanaged work.

use medousa_engine::{AgentStreamSink, SharedAgentStreamSink, receipt::ArtifactReceiptMeta};
use medousa_runtime::{
    MedousaToolLoopPipeline, RuntimePorts, ToolLoopCompletionGateConfig, TurnBudget,
    TurnCompletionProfile, TurnExecutionBoundary, TurnOrchestrationState,
    execution_policy::ParallelExecutionSettings,
    inference_window::InferenceWindowPolicy,
    turn_orchestration::{
        PreparedRoute, PreparedTurnRequest, RoutedTurnOutcome, TargetFailurePolicy,
    },
    windowed_client::WindowedChatClient,
};
use stasis::application::orchestration::{
    prompt_pipeline::{PromptExecutionContext, PromptExecutionPipeline},
    tool_loop_pipeline::{ToolCallMode, ToolLoopExecutionRequest},
};
use std::{
    collections::HashMap,
    future::ready,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

pub use async_trait::async_trait;
mod actions;
pub use actions::{ActionOutcome, ActionReceipt};
mod decision;
pub use decision::{
    DecisionBudget, DecisionChoice, DecisionModel, DecisionOutcome, DecisionProposal,
    DecisionRequest, DecisionTrace, DiscoveryPolicy, Passage, PassageIdentity, ReadCandidate,
    RenderReceipt, RetrievalNeed, RetrievalPolicy, RetrievalSignal, RetrievalTrace,
};
mod evidence;
pub use evidence::{EvidencePolicy, EvidenceRead, EvidenceRecord, EvidenceStatus};
mod harness;
pub mod hosted;
#[cfg(feature = "locus")]
pub mod memory;
pub mod prepared;
pub use genai::{
    ModelIden,
    adapter::AdapterKind,
    chat::{
        ChatMessage, ChatOptions, ChatRequest, ChatResponse, ChatRole, ContentPart, MessageContent,
        Tool, ToolCall,
    },
};
pub use harness::{Harness, Profile};
#[cfg(feature = "provider")]
pub use medousa_runtime::credentialed_ai;
pub use medousa_tools as tool_collections;
pub use stasis::application::orchestration::tool_context::{ToolCancellation, ToolContext};
pub use stasis::application::orchestration::{
    tool_loop_pipeline::ToolInvocation,
    tool_registry::{InMemoryToolRegistry, StasisTool, ToolBundle, ToolRegistry, ToolSet},
    tools,
};
pub use stasis::domain::errors::{Result as ModelResult, StasisError};
pub use stasis::ports::outbound::ai_chat_client::{AiChatClient as Model, StreamDelta};
pub use tokio_util::sync::CancellationToken;

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("invalid configuration: {0}")]
    Configuration(String),
    #[error("session already has an active turn")]
    Busy,
    #[error("turn cancelled")]
    Cancelled,
    #[error("turn deadline exceeded")]
    Deadline,
    #[error("stream queue overflow (slow consumer or oversized event)")]
    Overflow,
    #[error("turn budget exhausted: {0}")]
    Budget(String),
    #[error("turn failed: {0}")]
    Execution(String),
    #[error("session storage: {0}")]
    Storage(String),
    #[error("lifecycle hook: {0}")]
    Hook(String),
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub deadline: Duration,
    pub max_rounds: usize,
    pub input_tokens: u32,
    pub output_tokens: u32,
    /// Estimated cumulative input plus reserved output per dispatch.
    pub total_tokens: u64,
    /// Maximum queued nonterminal events; each is capped at 64 KiB.
    pub stream_capacity: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            deadline: Duration::from_secs(60),
            max_rounds: 8,
            input_tokens: 8192,
            output_tokens: 1024,
            total_tokens: 65536,
            stream_capacity: 32,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TurnResult {
    pub text: String,
    pub tools: Vec<ToolInvocation>,
    pub rounds: usize,
    /// Optional provenance records from the actual final model context.
    pub evidence: Vec<EvidenceRecord>,
    /// Only present for finite discovery mode; abstention is not a supported answer.
    pub decision_outcome: Option<DecisionOutcome>,
    pub decision_trace: Vec<DecisionTrace>,
}
#[derive(Clone, Debug)]
pub enum Event {
    Content(String),
    Reasoning(String),
    ModelCompleted {
        round: usize,
        text: Option<String>,
    },
    ToolStarted {
        id: String,
        name: String,
        round: usize,
    },
    ToolFinished {
        id: String,
        invocation: ToolInvocation,
        round: usize,
    },
    DecisionProjected {
        revision: String,
        retrieval: Vec<RetrievalTrace>,
        deterministic: bool,
    },
    Terminal(Result<TurnResult>),
}

/// Atomic replacement on success; failure must leave the previous history intact.
/// Calls are synchronous and must be short. Session IDs are generated by the SDK.
pub trait SessionStorage: Send + Sync {
    fn load(&self, id: &str) -> Result<Vec<ChatMessage>>;
    fn commit(&self, id: &str, history: Vec<ChatMessage>) -> Result<()>;
}
#[derive(Default)]
pub struct InMemoryStorage(Mutex<HashMap<String, Vec<ChatMessage>>>);
impl SessionStorage for InMemoryStorage {
    fn load(&self, id: &str) -> Result<Vec<ChatMessage>> {
        Ok(self
            .0
            .lock()
            .map_err(|e| Error::Storage(e.to_string()))?
            .get(id)
            .cloned()
            .unwrap_or_default())
    }
    fn commit(&self, id: &str, history: Vec<ChatMessage>) -> Result<()> {
        self.0
            .lock()
            .map_err(|e| Error::Storage(e.to_string()))?
            .insert(id.into(), history);
        Ok(())
    }
}
/// Start and pre-commit may reject a turn; finished observes the actual result.
/// Hooks must be short, nonblocking and nonpanicking. Busy turns do not
/// invoke hooks. Dropping an admitted direct prompt future reports cancellation.
pub trait Lifecycle: Send + Sync {
    fn started(&self, _session: &str, _prompt: &str) -> Result<()> {
        Ok(())
    }
    fn before_commit(&self, _session: &str, _result: &TurnResult) -> Result<()> {
        Ok(())
    }
    fn finished(&self, _session: &str, _result: &Result<TurnResult>) {}
}
// Keep completion coupled to the admitted future, including abandonment.
struct FinishGuard<'a> {
    hooks: &'a dyn Lifecycle,
    session: &'a str,
    cancel: CancellationToken,
    finished: bool,
}
impl FinishGuard<'_> {
    fn finish(&mut self, result: &Result<TurnResult>) {
        self.finished = true;
        self.cancel.cancel();
        self.hooks.finished(self.session, result);
    }
}
impl Drop for FinishGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(&Err(Error::Cancelled));
        }
    }
}

struct NoHooks;
impl Lifecycle for NoHooks {}

/// An agent with an injected Stasis model. No provider configuration is needed.
///
/// ```
/// use medousa_agent::*;
/// struct Local;
/// #[async_trait]
/// impl Model for Local {
///     async fn complete(&self, _: ChatRequest, _: Option<&ChatOptions>) -> ModelResult<ChatResponse> {
///         Ok(text_response("Hello!"))
///     }
/// }
/// # #[tokio::main(flavor="current_thread")]
/// # async fn main() -> Result<()> {
/// let agent = Agent::builder().model(Local).build()?;
/// assert_eq!(agent.prompt("Hello").await?.text, "Hello!");
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct Agent(Arc<Config>);
struct Config {
    model: Arc<dyn Model>,
    registry: Arc<InMemoryToolRegistry>,
    storage: Arc<dyn SessionStorage>,
    hooks: Arc<dyn Lifecycle>,
    limits: Limits,
    system: Option<String>,
    harness: Option<Harness>,
    decision: Option<Arc<decision::DecisionConfig>>,
    #[cfg(feature = "locus")]
    recall: Option<memory::RecallGrant>,
}
type BundleRegistration = Box<dyn FnOnce(&InMemoryToolRegistry) -> ModelResult<()> + Send>;

pub struct AgentBuilder {
    model: Option<Arc<dyn Model>>,
    tools: Vec<Arc<dyn StasisTool>>,
    bundles: Vec<BundleRegistration>,
    storage: Arc<dyn SessionStorage>,
    hooks: Arc<dyn Lifecycle>,
    limits: Limits,
    system: Option<String>,
    harness: Option<Harness>,
    decision: Option<decision::DecisionConfig>,
    #[cfg(feature = "locus")]
    recall: Option<memory::RecallGrant>,
}
impl Agent {
    pub fn builder() -> AgentBuilder {
        AgentBuilder {
            model: None,
            tools: vec![],
            bundles: vec![],
            storage: Arc::new(InMemoryStorage::default()),
            hooks: Arc::new(NoHooks),
            limits: Limits::default(),
            system: None,
            harness: None,
            decision: None,
            #[cfg(feature = "locus")]
            recall: None,
        }
    }
    pub fn session(&self) -> Session {
        Session {
            agent: self.clone(),
            id: uuid::Uuid::new_v4().to_string(),
            active: Arc::new(tokio::sync::Mutex::new(())),
            journal: Default::default(),
            evidence: Default::default(),
        }
    }
    /// Stateless convenience; does not retain history in the configured store.
    pub async fn prompt(&self, prompt: impl Into<String>) -> Result<TurnResult> {
        self.session()
            .run(prompt.into(), CancellationToken::new(), None, false)
            .await
    }
}
impl AgentBuilder {
    pub fn model(mut self, model: impl Model + 'static) -> Self {
        self.model = Some(Arc::new(model));
        self
    }
    /// Opt into finite discovery decisions. Only explicitly declared trusted
    /// reads can dispatch; ordinary Model chat is not used in this mode.
    pub fn discovery_model(
        mut self,
        policy: DiscoveryPolicy,
        model: impl DecisionModel + 'static,
    ) -> Self {
        self.decision = Some(decision::DecisionConfig {
            model: Arc::new(model),
            discovery: policy,
            retrieval: None,
        });
        if self.harness.is_none() {
            self.harness = Some(Profile::Minimal.configuration());
        }
        self
    }
    pub fn shared_model(mut self, model: Arc<dyn Model>) -> Self {
        self.model = Some(model);
        self
    }
    /// Explicitly grants exposure and invocation of this tool to every session
    /// of this agent. Use a separate agent for a different grant set.
    pub fn expose_tool(mut self, tool: impl StasisTool + 'static) -> Self {
        self.tools.push(Arc::new(tool));
        self
    }
    pub fn expose_shared_tool(mut self, tool: Arc<dyn StasisTool>) -> Self {
        self.tools.push(tool);
        self
    }
    /// Grant every tool in a trusted native Stasis bundle.
    pub fn expose_tools(mut self, bundle: impl ToolBundle + Send + 'static) -> Self {
        self.bundles
            .push(Box::new(move |registry| bundle.register_into(registry)));
        self
    }
    pub fn storage(mut self, storage: Arc<dyn SessionStorage>) -> Self {
        self.storage = storage;
        self
    }
    pub fn lifecycle(mut self, hooks: Arc<dyn Lifecycle>) -> Self {
        self.hooks = hooks;
        self
    }
    /// Select a preset. Subsequent limits() overrides its dispatch/window limits.
    pub fn profile(self, profile: Profile) -> Self {
        self.harness(profile.configuration())
    }
    #[cfg(feature = "locus")]
    pub fn recall(mut self, grant: memory::RecallGrant) -> Self {
        self.recall = Some(grant);
        self
    }
    pub fn harness(mut self, harness: Harness) -> Self {
        self.limits = harness.limits.clone();
        self.harness = Some(harness);
        self
    }
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
    pub fn system_prompt(mut self, text: impl Into<String>) -> Self {
        self.system = Some(text.into());
        self
    }
    pub fn retrieval_policy(mut self, policy: impl RetrievalPolicy + 'static) -> Result<Self> {
        self.decision
            .as_mut()
            .ok_or_else(|| Error::Configuration("retrieval requires discovery model".into()))?
            .retrieval = Some(Arc::new(policy));
        Ok(self)
    }
    pub fn build(self) -> Result<Agent> {
        if let Some(decision) = &self.decision {
            if self.harness.as_ref().is_none_or(|h| h.evidence.is_some()) || self.model.is_some() {
                return Err(Error::Configuration(
                    "discovery requires a harness, without checklist or ordinary model".into(),
                ));
            }
            if !decision.discovery.reads.is_empty() {
                EvidencePolicy {
                    reads: decision.discovery.reads.clone(),
                    project_observed: true,
                }
                .validate()?;
            }
        }
        let decision_enabled = self.decision.is_some();
        if let Some(harness) = &self.harness {
            harness.validate()?;
            if self.limits.max_rounds > 1024
                || self.limits.output_tokens >= self.limits.input_tokens
                || self.limits.total_tokens < u64::from(self.limits.output_tokens)
            {
                return Err(Error::Configuration(
                    "invalid harness runtime limits".into(),
                ));
            }
        }
        let l = &self.limits;
        if l.max_rounds == 0
            || l.input_tokens <= 1024
            || l.output_tokens == 0
            || l.total_tokens == 0
            || l.deadline.is_zero()
            || !(1..=1024).contains(&l.stream_capacity)
            || Instant::now().checked_add(l.deadline).is_none()
        {
            return Err(Error::Configuration("invalid limits".into()));
        }
        let registry = InMemoryToolRegistry::default();
        for tool in self.tools {
            // Reserve host control names, including aliases. No host governance tools are exposed.
            let metadata = tool.metadata();
            if tool.name().starts_with("cognition_")
                || !tool
                    .name()
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                || metadata.advertised_name.starts_with("cognition_")
                || tool.name().is_empty()
            {
                return Err(Error::Configuration("reserved or empty tool name".into()));
            }
            registry
                .register_arc(tool)
                .map_err(|e| Error::Configuration(e.to_string()))?;
        }
        for bundle in self.bundles {
            bundle(&registry).map_err(|e| Error::Configuration(e.to_string()))?;
        }
        for metadata in registry
            .list_metadata()
            .map_err(|e| Error::Configuration(e.to_string()))?
        {
            if metadata.name.is_empty()
                || metadata.name.starts_with("cognition_")
                || metadata.advertised_name.starts_with("cognition_")
                || !metadata
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(Error::Configuration(
                    "reserved or invalid bundle tool name".into(),
                ));
            }
        }
        Ok(Agent(Arc::new(Config {
            model: self
                .model
                .or_else(|| decision_enabled.then(|| Arc::new(decision::NoChat) as Arc<dyn Model>))
                .ok_or_else(|| Error::Configuration("model required".into()))?,
            registry: Arc::new(registry),
            storage: self.storage,
            hooks: self.hooks,
            limits: self.limits,
            system: self.system,
            harness: self.harness,
            decision: self.decision.map(Arc::new),
            #[cfg(feature = "locus")]
            recall: self.recall,
        })))
    }
}

#[derive(Clone)]
pub struct Session {
    agent: Agent,
    id: String,
    active: Arc<tokio::sync::Mutex<()>>,
    journal: actions::Journal,
    evidence: Arc<Mutex<Option<evidence::EvidenceState>>>,
}
impl Session {
    /// Most recent turn-local evidence records.
    pub fn evidence_records(&self) -> Vec<EvidenceRecord> {
        self.evidence
            .lock()
            .unwrap()
            .as_ref()
            .map_or_else(Vec::new, |state| state.records())
    }
    /// Most recent turn-local action receipts, including interrupted dispatches.
    /// Not persisted by session storage; inspect before explicitly starting new work.
    pub fn action_receipts(&self) -> Vec<ActionReceipt> {
        self.journal.lock().unwrap().clone()
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub async fn prompt(&self, prompt: impl Into<String>) -> Result<TurnResult> {
        self.prompt_with_cancel(prompt, CancellationToken::new())
            .await
    }
    pub async fn prompt_with_cancel(
        &self,
        prompt: impl Into<String>,
        cancel: CancellationToken,
    ) -> Result<TurnResult> {
        self.run(prompt.into(), cancel.child_token(), None, true)
            .await
    }
    /// Starts a turn on the current Tokio runtime. Same-session overlap fails Busy.
    /// Overflow cancels the turn rather than blocking producer tasks. Terminal
    /// result is out-of-band and delivered after accepted events. Dropping this
    /// handle requests cancellation, including when no events are consumed.
    pub fn stream(&self, prompt: impl Into<String>) -> TurnStream {
        let (tx, rx) = mpsc::channel(self.agent.0.limits.stream_capacity);
        let cancel = CancellationToken::new();
        let session = self.clone();
        let token = cancel.clone();
        let prompt = prompt.into();
        let task = tokio::spawn(async move { session.run(prompt, token, Some(tx), true).await });
        TurnStream {
            rx,
            task: Some(task),
            cancel,
        }
    }
    async fn run(
        &self,
        prompt: String,
        cancel: CancellationToken,
        tx: Option<mpsc::Sender<Event>>,
        persist: bool,
    ) -> Result<TurnResult> {
        let _guard = self.active.try_lock().map_err(|_| Error::Busy)?;
        // Do not silently discard ambiguous effects on a subsequent prompt.
        // The previous turn's host manifest can establish that an exact read
        // had no effects to reconcile; it cannot establish a successful read.
        {
            let mut journal = self.journal.lock().unwrap();
            let evidence = self.evidence.lock().unwrap();
            if journal.iter().any(|r| match r.outcome {
                ActionOutcome::Executing => true,
                ActionOutcome::Unknown | ActionOutcome::Cancelled => !evidence
                    .as_ref()
                    .is_some_and(|state| state.declares_read(&r.name, &r.input)),
                _ => false,
            }) {
                return Err(Error::Execution("previous action outcome unresolved; inspect receipts and reconcile externally before starting a new session".into()));
            }
            journal.clear();
        }
        let _cancel_on_drop = cancel.clone().drop_guard();
        let c = &self.agent.0;
        let mut completion = FinishGuard {
            hooks: c.hooks.as_ref(),
            session: &self.id,
            cancel: cancel.clone(),
            finished: false,
        };
        let deadline = Instant::now() + c.limits.deadline;
        *self.evidence.lock().unwrap() = c
            .harness
            .as_ref()
            .and_then(|h| h.evidence.clone())
            .map(evidence::EvidenceState::new)
            .or_else(|| {
                c.decision.as_ref().map(|d| {
                    evidence::EvidenceState::discovery(EvidencePolicy {
                        reads: d.discovery.reads.clone(),
                        project_observed: true,
                    })
                })
            });
        let events = Arc::new(Events {
            tx,
            cancel: cancel.clone(),
            failure: Mutex::new(None),
            journal: self.journal.clone(),
            evidence: self.evidence.clone(),
            decision: Mutex::new(decision::DecisionState {
                enabled: c.decision.is_some(),
                ..Default::default()
            }),
        });
        let result = async {
            check_stop(&cancel, deadline, &events)?;
            c.hooks.started(&self.id, &prompt)?;
            if prompt.chars().count() > medousa_runtime::MAX_REQUEST_PROMPT_CHARS { return Err(Error::Budget("prompt length".into())); }
            let mut history = if persist { c.storage.load(&self.id)? } else { vec![] };
            let execution = execute(c, &prompt, history.clone(), events.clone(), deadline);
            let result = tokio::select! { biased;
                _ = tokio::time::sleep_until(deadline.into()) => Err(Error::Deadline),
                _ = cancel.cancelled() => Err(events.failure.lock().unwrap().clone().unwrap_or(Error::Cancelled)),
                result = execution => result,
            }?;
            check_stop(&cancel, deadline, &events)?;
            c.hooks.before_commit(&self.id, &result)?;
            check_stop(&cancel, deadline, &events)?;
            if persist { history.push(ChatMessage::user(prompt)); history.push(ChatMessage::assistant(result.text.clone())); c.storage.commit(&self.id, history)?; }
            Ok(result)
        }.await;
        completion.finish(&result);
        result
    }
}
fn check_stop(cancel: &CancellationToken, deadline: Instant, events: &Events) -> Result<()> {
    if let Some(e) = events.failure.lock().unwrap().clone() {
        return Err(e);
    }
    if Instant::now() >= deadline {
        return Err(Error::Deadline);
    }
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(())
}
pub struct TurnStream {
    rx: mpsc::Receiver<Event>,
    task: Option<tokio::task::JoinHandle<Result<TurnResult>>>,
    cancel: CancellationToken,
}
impl TurnStream {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
    pub async fn next(&mut self) -> Option<Event> {
        if let Some(event) = self.rx.recv().await {
            return Some(event);
        }
        let task = self.task.as_mut()?;
        let result = task
            .await
            .unwrap_or_else(|e| Err(Error::Execution(e.to_string())));
        self.task.take();
        Some(Event::Terminal(result))
    }
}
impl Drop for TurnStream {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Events {
    tx: Option<mpsc::Sender<Event>>,
    cancel: CancellationToken,
    failure: Mutex<Option<Error>>,
    decision: Mutex<decision::DecisionState>,
    journal: actions::Journal,
    evidence: Arc<Mutex<Option<evidence::EvidenceState>>>,
}
impl Events {
    fn stop(&self, error: Error) {
        let mut failure = self.failure.lock().unwrap();
        if failure.is_none() {
            *failure = Some(error);
        }
        self.cancel.cancel();
    }
    fn emit(&self, event: Event) {
        if self.cancel.is_cancelled() {
            return;
        }
        if let Some(tx) = &self.tx {
            // Debug representation is a conservative byte bound for the owned event.
            if format!("{event:?}").len() > 65536 || tx.try_send(event).is_err() {
                self.stop(Error::Overflow);
            }
        }
    }
}

/// Convenience response for injected text models.
pub fn text_response(text: impl Into<String>) -> ChatResponse {
    let id = ModelIden::from_static(AdapterKind::OpenAI, "injected-local");
    ChatResponse {
        content: MessageContent::from(text.into()),
        reasoning_content: None,
        model_iden: id.clone(),
        provider_model_iden: id,
        stop_reason: None,
        usage: Default::default(),
        captured_raw_body: None,
        response_id: None,
    }
}

mod execution;
use execution::execute;
