//! Optional bounded evidence manifest for host-selected, revision-bound reads.
//! The actual model request, not the registry result, determines observation.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Host declaration: this exact tool/input reads the identified source/range.
/// The tool must return the actual content, and surface truncation explicitly.
/// Arguments should bind revision and range when the tool supports them.
#[derive(Clone, Debug)]
pub struct EvidenceRead {
    pub source_id: String,
    pub tool: String,
    pub arguments: Value,
}

/// Every declared read is required for successful completion. Only the declared
/// arguments are permitted for these tools. Other granted tools are unaffected.
#[derive(Clone, Debug)]
pub struct EvidencePolicy {
    pub reads: Vec<EvidenceRead>,
    /// Suppress repeated exact reads after observation. Enable only for reads
    /// of immutable/revision-bound sources during this turn.
    pub project_observed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceStatus {
    Discovered,
    Captured,
    Observed,
    Failed,
    Truncated,
    Stale,
}

/// Provenance of a host-declared read, not a relevance or entailment judgement.
#[derive(Clone, Debug)]
pub struct EvidenceRecord {
    pub read: EvidenceRead,
    pub status: EvidenceStatus,
    pub observation_id: Option<String>,
    pub content_digest: Option<String>,
    pub content: Option<Value>,
    call_id: Option<String>,
    envelope: Option<Value>,
}

impl EvidencePolicy {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.reads.is_empty()
            || self.reads.len() > 64
            || self.reads.iter().enumerate().any(|(i, r)| {
                r.source_id.is_empty()
                    || r.source_id.len() > 256
                    || r.tool.is_empty()
                    || r.arguments.to_string().len() > 8192
                    || self.reads[..i]
                        .iter()
                        .any(|prior| prior.tool == r.tool && prior.arguments == r.arguments)
            })
        {
            return Err(Error::Configuration(
                "invalid evidence read manifest".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Projection {
    Dispatch,
    Invalid,
    AlreadyCaptured,
}

pub(crate) struct EvidenceCapture<'a> {
    pub(crate) scope: &'a str,
    pub(crate) call_id: &'a str,
    pub(crate) tool: &'a str,
    pub(crate) input: &'a Value,
    pub(crate) output: Value,
    pub(crate) outcome: ActionOutcome,
    pub(crate) result_bytes: Option<usize>,
}

pub(crate) struct EvidenceState {
    policy: EvidencePolicy,
    records: Vec<EvidenceRecord>,
    checklist: bool,
}
impl EvidenceState {
    pub(crate) fn new(policy: EvidencePolicy) -> Self {
        let records = policy
            .reads
            .iter()
            .cloned()
            .map(|read| EvidenceRecord {
                read,
                status: EvidenceStatus::Discovered,
                observation_id: None,
                content_digest: None,
                content: None,
                call_id: None,
                envelope: None,
            })
            .collect();
        Self {
            policy,
            records,
            checklist: true,
        }
    }
    pub(crate) fn discovery(policy: EvidencePolicy) -> Self {
        let mut state = Self::new(policy);
        state.checklist = false;
        state
    }
    pub(crate) fn records(&self) -> Vec<EvidenceRecord> {
        self.records.clone()
    }
    pub(crate) fn instructions(&self) -> String {
        if !self.checklist {
            return "\nUse permitted reads as needed; cite delivered passages, report contradictions or insufficient evidence. Provenance is not entailment.".into();
        }
        let manifest: Vec<_> = self.records.iter().map(|r| json!({"source_id":r.read.source_id,"tool":r.read.tool,"arguments":r.read.arguments})).collect();
        format!(
            "\nRequired evidence reads: {manifest:?}. Cite each returned observation using [evidence:OBSERVATION_ID]. Only exact delivered observations are valid; report missing evidence rather than inventing citations."
        )
    }
    fn index(&self, tool: &str, input: &Value) -> Option<usize> {
        self.records
            .iter()
            .position(|r| r.read.tool == tool && r.read.arguments == *input)
    }
    /// Only the host-declared exact read is safe to abandon. A matching tool
    /// name, model claim or output envelope alone is not a read declaration.
    pub(crate) fn declares_read(&self, tool: &str, input: &Value) -> bool {
        self.index(tool, input).is_some()
    }
    pub(crate) fn project(&self, tool: &str, input: &Value) -> Projection {
        if !self.records.iter().any(|r| r.read.tool == tool) {
            return Projection::Dispatch;
        }
        match self.index(tool, input) {
            None => Projection::Invalid,
            Some(i)
                if self.policy.project_observed
                    && matches!(
                        self.records[i].status,
                        EvidenceStatus::Observed | EvidenceStatus::Captured
                    ) =>
            {
                Projection::AlreadyCaptured
            }
            Some(_) => Projection::Dispatch,
        }
    }
    pub(crate) fn catalog_allowed(&self, tool: &str) -> bool {
        !self.policy.project_observed
            || !self.records.iter().any(|r| r.read.tool == tool)
            || self
                .records
                .iter()
                .any(|r| r.read.tool == tool && r.status != EvidenceStatus::Observed)
    }
    pub(crate) fn capture(&mut self, capture: EvidenceCapture<'_>) -> Value {
        let EvidenceCapture {
            scope,
            call_id,
            tool,
            input,
            output,
            outcome,
            result_bytes,
        } = capture;
        let Some(i) = self.index(tool, input) else {
            return output;
        };
        let r = &mut self.records[i];
        r.observation_id = None;
        r.content_digest = None;
        r.content = None;
        r.call_id = None;
        r.envelope = None;
        if outcome != ActionOutcome::Succeeded {
            r.status = EvidenceStatus::Failed;
            return output;
        }
        if ["truncated", "output_truncated", "content_truncated"]
            .iter()
            .any(|key| output.get(*key) == Some(&Value::Bool(true)))
        {
            r.status = EvidenceStatus::Truncated;
            return output;
        }
        // Version of the exact serialized tool content, using the existing
        // runtime's SHA-256 framing over a single text message.
        let digest = medousa_runtime::context::prepared_messages_digest(&[ChatMessage::system(
            output.to_string(),
        )]);
        let id = format!("{scope}:{}", uuid::Uuid::new_v4());
        let envelope = json!({"ok":true,"observation_id":id,"source_id":r.read.source_id,"content_digest":digest,"content":output});
        if result_bytes.is_some_and(|max| envelope.to_string().len() > max) {
            r.status = EvidenceStatus::Truncated;
            return json!({"ok":false,"truncated":true,"error":"evidence envelope exceeds byte budget"});
        }
        r.status = EvidenceStatus::Captured;
        r.observation_id = Some(id);
        r.content_digest = Some(digest);
        r.content = Some(output);
        r.call_id = Some(call_id.into());
        r.envelope = Some(envelope.clone());
        envelope
    }
    /// Called on the exact compiled request handed to the injected model. A
    /// compacted result or discovery title cannot match the complete envelope.
    pub(crate) fn observe(&mut self, request: &mut ChatRequest) {
        for record in &mut self.records {
            let (Some(id), Some(expected)) = (&record.call_id, &record.envelope) else {
                continue;
            };
            let delivered = request
                .messages
                .iter()
                .flat_map(|m| m.content.parts())
                .filter_map(|p| p.as_tool_response())
                .any(|response| {
                    response.call_id == *id
                        && serde_json::from_str::<Value>(&response.content)
                            .is_ok_and(|v| &v == expected)
                });
            if delivered {
                record.status = EvidenceStatus::Observed;
            } else if record.status == EvidenceStatus::Observed
                || record.status == EvidenceStatus::Captured
            {
                record.status = EvidenceStatus::Stale;
            }
        }
        if let Some(tools) = request.tools.as_mut() {
            tools.retain(|tool| self.catalog_allowed(tool.name.as_str()));
        }
    }
    /// A failed constrained render cannot leave apparently delivered passages
    /// in the session's diagnostic ledger.
    pub(crate) fn invalidate_observed(&mut self) {
        for record in &mut self.records {
            if record.status == EvidenceStatus::Observed {
                record.status = EvidenceStatus::Stale;
            }
        }
    }
    pub(crate) fn verify(&self, text: &str) -> Result<()> {
        let mut cited = BTreeSet::new();
        for reference in text.split("[evidence:").skip(1) {
            let Some((id, _)) = reference.split_once(']') else {
                return Err(Error::Execution("malformed evidence citation".into()));
            };
            if !self.records.iter().any(|r| {
                r.status == EvidenceStatus::Observed && r.observation_id.as_deref() == Some(id)
            }) {
                return Err(Error::Execution(
                    "citation does not reference delivered evidence in this turn".into(),
                ));
            }
            cited.insert(id);
        }
        if self.checklist
            && self.records.iter().any(|r| {
                r.status != EvidenceStatus::Observed
                    || !r
                        .observation_id
                        .as_deref()
                        .is_some_and(|id| cited.contains(id))
            })
        {
            return Err(Error::Execution(
                "required evidence missing, stale, truncated or uncited".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use genai::chat::ToolResponse;

    #[test]
    fn stale_passage_is_no_longer_citable_and_read_becomes_available() {
        let read = EvidenceRead {
            source_id: "document@1".into(),
            tool: "read".into(),
            arguments: json!({"id":1}),
        };
        let mut state = EvidenceState::discovery(EvidencePolicy {
            reads: vec![read.clone()],
            project_observed: true,
        });
        let envelope = state.capture(EvidenceCapture {
            scope: "scope",
            call_id: "call",
            tool: &read.tool,
            input: &read.arguments,
            output: json!({"text":"passage"}),
            outcome: ActionOutcome::Succeeded,
            result_bytes: None,
        });
        let id = envelope["observation_id"].as_str().unwrap();
        let citation = format!("[evidence:{id}]");
        let mut request = ChatRequest::new(vec![ChatMessage::from(ToolResponse::new(
            "call",
            envelope.to_string(),
        ))]);
        state.observe(&mut request);
        assert_eq!(state.records()[0].status, EvidenceStatus::Observed);
        assert!(state.verify(&citation).is_ok());
        assert!(state.project(&read.tool, &read.arguments) == Projection::AlreadyCaptured);
        state.observe(&mut ChatRequest::new(vec![ChatMessage::user("title only")]));
        assert_eq!(state.records()[0].status, EvidenceStatus::Stale);
        assert!(state.verify(&citation).is_err());
        assert!(state.project(&read.tool, &read.arguments) == Projection::Dispatch);
    }
}
