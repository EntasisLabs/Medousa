//! Optional finite, read-only decision interface. Adapters propose; Stasis executes.
use super::*;
use serde::Serialize;
use serde_json::Value;

/// An allowed source, not an expected proof. All entries MUST be trusted,
/// immutable/revision-bound read operations; the SDK cannot infer side effects.
#[derive(Clone)]
pub struct DiscoveryPolicy {
    pub reads: Vec<EvidenceRead>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReadCandidate {
    pub handle: String,
    pub source_id: String,
    pub tool: String,
    pub arguments: Value,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PassageIdentity {
    pub alias: String,
    pub content_digest: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Passage {
    pub identity: PassageIdentity,
    pub source_id: String,
    pub tool: String,
    pub arguments: Value,
    pub content: Value,
    #[serde(skip)]
    observation_id: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct DecisionBudget {
    /// Includes this decision; one remaining round is reserved for synthesis.
    pub rounds_remaining: usize,
    pub estimated_tokens_remaining: u64,
    /// Input ceiling after reserving output, not actual rendered token count.
    pub input_token_limit: u32,
    pub output_token_limit: u32,
    pub argument_bytes: usize,
    pub result_bytes: usize,
    pub milliseconds_remaining: u64,
}
/// Trusted host signals, not semantic classifications inferred by the SDK.
#[derive(Clone, Copy, Debug, Serialize)]
pub enum RetrievalSignal {
    UnresolvedReference,
    EntityAmbiguity,
    Contradiction,
    MissingConfirmation,
}
#[derive(Clone, Debug)]
pub struct RetrievalNeed {
    pub signal: RetrievalSignal,
    /// Exact allowed reads, not arbitrary links or tool arguments from content.
    pub targets: Vec<EvidenceRead>,
}
pub trait RetrievalPolicy: Send + Sync {
    fn needs(&self, task: &str, observations: &[EvidenceRecord]) -> Vec<RetrievalNeed>;
}
#[derive(Clone, Debug, Serialize)]
pub struct RetrievalTrace {
    pub signal: RetrievalSignal,
    pub handles: Vec<String>,
    pub requested_targets: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct DecisionRequest {
    pub scope: String,
    pub revision: String,
    pub task: String,
    pub system: Option<String>,
    pub candidates: Vec<ReadCandidate>,
    pub passages: Vec<Passage>,
    pub budget: DecisionBudget,
    pub retrieval: Vec<RetrievalTrace>,
    pub can_finish: bool,
    pub can_ask: bool,
    pub can_abstain: bool,
}
impl DecisionRequest {
    /// Digest of the complete typed decision, not a claim about rendered tokens.
    pub fn digest(&self) -> String {
        medousa_runtime::context::prepared_messages_digest(&[ChatMessage::system(
            serde_json::to_string(self).expect("serializable decision"),
        )])
    }
}
#[derive(Clone, Debug)]
pub enum DecisionChoice {
    Select(String),
    Finish(String),
    AskUser(String),
    Abstain(String),
}
/// Trusted adapter acknowledgement of the exact projection and actual rendered
/// input digest. Full passage delivery is mandatory in this pilot. The SDK has
/// no tokenizer or independent access to adapter buffers; this is an attestation.
#[derive(Clone, Debug)]
pub struct RenderReceipt {
    pub request_digest: String,
    pub rendered_digest: String,
    pub delivered: Vec<PassageIdentity>,
}
#[derive(Clone, Debug)]
pub struct DecisionProposal {
    pub scope: String,
    pub revision: String,
    pub render: RenderReceipt,
    pub choice: DecisionChoice,
}
#[async_trait]
pub trait DecisionModel: Send + Sync {
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionProposal>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionOutcome {
    Finish,
    AskUser,
    Abstain,
}
#[derive(Clone, Debug)]
pub struct DecisionTrace {
    pub revision: String,
    pub retrieval: Vec<RetrievalTrace>,
    pub deterministic: bool,
    pub render: Option<RenderReceipt>,
}

pub(crate) struct DecisionConfig {
    pub model: Arc<dyn DecisionModel>,
    pub discovery: DiscoveryPolicy,
    pub retrieval: Option<Arc<dyn RetrievalPolicy>>,
}

#[derive(Default)]
pub(crate) struct DecisionState {
    pub enabled: bool,
    pub(crate) revision: String,
    pub(crate) pending: Option<(String, ReadCandidate)>,
    pub(crate) traces: Vec<DecisionTrace>,
    pub(crate) outcome: Option<DecisionOutcome>,
}
impl DecisionState {
    pub(crate) fn advance(&mut self, revision: String) -> Result<()> {
        if self.pending.is_some() {
            return Err(Error::Execution(
                "previous decision was not dispatched".into(),
            ));
        }
        self.revision = revision;
        self.outcome = None;
        Ok(())
    }
    pub(crate) fn admit(&mut self, call: &str, tool: &str, input: &Value) -> bool {
        if !self.enabled {
            return true;
        }
        self.pending.take().is_some_and(|(revision, candidate)| {
            revision == self.revision
                && candidate.handle == call
                && candidate.tool == tool
                && candidate.arguments == *input
        })
    }
    fn select(&mut self, request: &DecisionRequest, handle: &str) -> Result<ChatResponse> {
        let candidate = request
            .candidates
            .iter()
            .find(|c| c.handle == handle)
            .ok_or_else(|| Error::Execution("unknown or stale action handle".into()))?;
        if self.revision != request.revision || self.pending.is_some() {
            return Err(Error::Execution("stale decision revision".into()));
        }
        self.pending = Some((request.revision.clone(), candidate.clone()));
        let mut response = text_response("");
        response.content = MessageContent::from_tool_calls(vec![ToolCall {
            call_id: candidate.handle.clone(),
            fn_name: candidate.tool.clone(),
            fn_arguments: candidate.arguments.clone(),
            thought_signatures: None,
        }]);
        Ok(response)
    }
}

pub(crate) fn prepare(
    scope: &str,
    task: &str,
    system: Option<String>,
    records: &[EvidenceRecord],
    tools: &[Tool],
    budget: DecisionBudget,
    needs: Vec<RetrievalNeed>,
) -> DecisionRequest {
    let revision = uuid::Uuid::new_v4().to_string();
    let candidates: Vec<_> = records
        .iter()
        .filter(|r| {
            budget.rounds_remaining > 1
                && !matches!(
                    r.status,
                    EvidenceStatus::Observed | EvidenceStatus::Captured
                )
                && actions::preflight(
                    tools,
                    &r.read.tool,
                    &r.read.arguments,
                    Some(budget.argument_bytes),
                )
                .is_none()
        })
        .map(|r| ReadCandidate {
            handle: uuid::Uuid::new_v4().to_string(),
            source_id: r.read.source_id.clone(),
            tool: r.read.tool.clone(),
            arguments: r.read.arguments.clone(),
        })
        .collect();
    let passages: Vec<_> = records
        .iter()
        .filter(|r| r.status == EvidenceStatus::Observed)
        .enumerate()
        .filter_map(|(index, r)| {
            Some(Passage {
                identity: PassageIdentity {
                    alias: format!("p{}-{index}", &revision[..12]),
                    content_digest: r.content_digest.clone()?,
                },
                source_id: r.read.source_id.clone(),
                tool: r.read.tool.clone(),
                arguments: r.read.arguments.clone(),
                content: r.content.clone()?,
                observation_id: r.observation_id.clone()?,
            })
        })
        .collect();
    let retrieval = needs
        .into_iter()
        .map(|need| RetrievalTrace {
            requested_targets: need.targets.len(),
            signal: need.signal,
            handles: candidates
                .iter()
                .filter(|c| {
                    need.targets.iter().any(|r| {
                        r.source_id == c.source_id && r.tool == c.tool && r.arguments == c.arguments
                    })
                })
                .map(|c| c.handle.clone())
                .collect(),
        })
        .collect();
    DecisionRequest {
        scope: scope.into(),
        revision,
        task: task.into(),
        system,
        candidates,
        can_finish: !passages.is_empty(),
        passages,
        budget,
        retrieval,
        can_ask: true,
        can_abstain: true,
    }
}

pub(crate) async fn decide(
    config: &DecisionConfig,
    request: DecisionRequest,
    records: &[EvidenceRecord],
    events: &Events,
) -> Result<ChatResponse> {
    events
        .decision
        .lock()
        .unwrap()
        .advance(request.revision.clone())?;
    // Only a unique explicit reference with no other unresolved signal permits
    // deterministic retrieval. No arbitrary links are interpreted here.
    let linked = match request.retrieval.as_slice() {
        [trace]
            if matches!(trace.signal, RetrievalSignal::UnresolvedReference)
                && trace.requested_targets == 1
                && trace.handles.len() == 1 =>
        {
            Some(trace.handles[0].clone())
        }
        _ => None,
    };
    events.decision.lock().unwrap().traces.push(DecisionTrace {
        revision: request.revision.clone(),
        retrieval: request.retrieval.clone(),
        deterministic: linked.is_some(),
        render: None,
    });
    events.emit(Event::DecisionProjected {
        revision: request.revision.clone(),
        retrieval: request.retrieval.clone(),
        deterministic: linked.is_some(),
    });
    if let Some(handle) = linked {
        return events.decision.lock().unwrap().select(&request, &handle);
    }
    if events.cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let proposal = config.model.decide(request.clone()).await?;
    let expected: Vec<_> = request
        .passages
        .iter()
        .map(|p| p.identity.clone())
        .collect();
    if proposal.scope != request.scope
        || proposal.revision != request.revision
        || proposal.render.request_digest != request.digest()
        || proposal.render.rendered_digest.len() != 64
        || !proposal
            .render
            .rendered_digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
        || proposal.render.delivered != expected
    {
        return Err(Error::Execution(
            "stale decision or incomplete rendered evidence acknowledgement".into(),
        ));
    }
    if let Some(trace) = events.decision.lock().unwrap().traces.last_mut() {
        trace.render = Some(proposal.render);
    }
    let (text, outcome, prefix) = match proposal.choice {
        DecisionChoice::Select(handle) => {
            return events.decision.lock().unwrap().select(&request, &handle);
        }
        DecisionChoice::Finish(text) if request.can_finish => (text, DecisionOutcome::Finish, ""),
        DecisionChoice::AskUser(text) if request.can_ask => {
            (text, DecisionOutcome::AskUser, "Clarification needed: ")
        }
        DecisionChoice::Abstain(text) if request.can_abstain => {
            (text, DecisionOutcome::Abstain, "Insufficient evidence: ")
        }
        _ => return Err(Error::Execution("decision not available".into())),
    };
    let expanded = expand_citations(&text, outcome, &request, records)?;
    events.decision.lock().unwrap().outcome = Some(outcome);
    Ok(text_response(format!("{prefix}{expanded}")))
}

fn expand_citations(
    text: &str,
    outcome: DecisionOutcome,
    request: &DecisionRequest,
    records: &[EvidenceRecord],
) -> Result<String> {
    // Only aliases issued for this exact decision are accepted, never raw IDs.
    if text.trim().is_empty() {
        return Err(Error::Execution("empty decision text".into()));
    }
    let mut parts = text.split("[evidence:");
    let mut expanded = parts.next().unwrap_or_default().to_owned();
    let mut cited = false;
    for part in parts {
        let (alias, tail) = part
            .split_once(']')
            .ok_or_else(|| Error::Execution("malformed citation alias".into()))?;
        let passage = request
            .passages
            .iter()
            .find(|p| p.identity.alias == alias)
            .ok_or_else(|| Error::Execution("unknown or stale citation alias".into()))?;
        let id = records
            .iter()
            .find(|r| {
                r.status == EvidenceStatus::Observed
                    && r.observation_id.as_deref() == Some(passage.observation_id.as_str())
                    && r.content_digest.as_deref() == Some(passage.identity.content_digest.as_str())
            })
            .and_then(|r| r.observation_id.as_deref())
            .ok_or_else(|| Error::Execution("stale passage".into()))?;
        expanded.push_str(&format!("[evidence:{id}]{tail}"));
        cited = true;
    }
    if outcome == DecisionOutcome::Finish && !cited {
        return Err(Error::Execution(
            "grounded finish requires a delivered citation".into(),
        ));
    }
    Ok(expanded)
}

// A decision-only builder never invokes this fallback.
pub(crate) struct NoChat;
#[async_trait]
impl Model for NoChat {
    async fn complete(&self, _: ChatRequest, _: Option<&ChatOptions>) -> ModelResult<ChatResponse> {
        Err(StasisError::PortFailure("decision-only agent".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn identical_passages_at_distinct_ranges_resolve_exact_observation() {
        use genai::chat::ToolResponse;
        let reads: Vec<_> = [1, 2]
            .into_iter()
            .map(|offset| EvidenceRead {
                source_id: "file@1".into(),
                tool: "read".into(),
                arguments: json!({"offset":offset}),
            })
            .collect();
        let mut state = evidence::EvidenceState::discovery(EvidencePolicy {
            reads: reads.clone(),
            project_observed: true,
        });
        let messages = reads
            .iter()
            .enumerate()
            .map(|(i, read)| {
                let call = format!("call-{i}");
                let envelope = state.capture(evidence::EvidenceCapture {
                    scope: "scope",
                    call_id: &call,
                    tool: &read.tool,
                    input: &read.arguments,
                    output: json!("identical text"),
                    outcome: ActionOutcome::Succeeded,
                    result_bytes: None,
                });
                ChatMessage::from(ToolResponse::new(call, envelope.to_string()))
            })
            .collect();
        state.observe(&mut ChatRequest::new(messages));
        let records = state.records();
        let request = prepare(
            "scope",
            "task",
            None,
            &records,
            &[],
            DecisionBudget {
                rounds_remaining: 1,
                estimated_tokens_remaining: 8192,
                input_token_limit: 4096,
                output_token_limit: 512,
                argument_bytes: 4096,
                result_bytes: 4096,
                milliseconds_remaining: 1000,
            },
            vec![],
        );
        assert_eq!(
            request.passages[0].identity.content_digest,
            request.passages[1].identity.content_digest
        );
        let text = format!("[evidence:{}]", request.passages[1].identity.alias);
        let expanded =
            expand_citations(&text, DecisionOutcome::Finish, &request, &records).unwrap();
        assert_eq!(
            expanded,
            format!(
                "[evidence:{}]",
                records[1].observation_id.as_deref().unwrap()
            )
        );
        assert!(state.verify(&expanded).is_ok());
    }

    #[test]
    fn dispatch_admission_is_exact_and_one_use() {
        let mut state = DecisionState {
            enabled: true,
            ..Default::default()
        };
        let candidate = ReadCandidate {
            handle: "handle".into(),
            source_id: "source@1".into(),
            tool: "read".into(),
            arguments: json!({"id":1}),
        };
        state.advance("revision".into()).unwrap();
        state.pending = Some(("revision".into(), candidate.clone()));
        assert!(!state.admit("handle", "read", &json!({"id":2})));
        assert!(!state.admit("handle", "read", &candidate.arguments));
        state.pending = Some(("revision".into(), candidate.clone()));
        assert!(state.admit("handle", "read", &candidate.arguments));
        assert!(!state.admit("handle", "read", &candidate.arguments));
        state.advance("next".into()).unwrap();
        state.pending = Some(("revision".into(), candidate.clone()));
        assert!(!state.admit("handle", "read", &candidate.arguments));
    }
}
