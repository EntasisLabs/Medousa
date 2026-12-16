use crate::events::{EventPayload as Payload, OperationKind, SideEffect, TransitionEvent};
use crate::model::{AcceptedDisposition, GitOid, OperationId, WorkId, WorkState};
use crate::{ForgeError, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub version: u8,
    pub id: String,
    pub workshop: String,
    pub work_id: WorkId,
    pub origin: Origin,
    pub causation: OperationId,
    pub at: DateTime<Utc>,
    pub fact: Fact,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Forge,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Fact {
    #[serde(rename = "forge.project.accepted")]
    Accepted { disposition: AcceptedDisposition },
    #[serde(rename = "forge.project.merged")]
    Merged { old_oid: GitOid, new_oid: GitOid },
}

fn full_oid(oid: &GitOid) -> bool {
    let s = oid.as_str();
    matches!(s.len(), 40 | 64)
        && s.bytes().all(|b| b.is_ascii_hexdigit())
        && s.bytes().any(|b| b != b'0')
}

struct Integration<'a> {
    id: &'a OperationId,
    disposition: Option<AcceptedDisposition>,
    advance: Option<(&'a GitOid, &'a GitOid)>,
}

// DispositionApplied has no operation ID. Forge serializes mutations by item;
// never carry a disposition across operation boundaries or an abort.
pub(super) fn project(workshop: &str, events: &[TransitionEvent]) -> Result<Vec<(u64, Envelope)>> {
    let mut open: Option<Integration<'_>> = None;
    let mut facts = Vec::new();
    for event in events {
        match &event.payload {
            Payload::OperationStarted {
                operation_id, kind, ..
            } => {
                open = (*kind == OperationKind::Integrate).then_some(Integration {
                    id: operation_id,
                    disposition: None,
                    advance: None,
                });
            }
            Payload::OperationAborted { .. } => open = None,
            Payload::OperationSideEffect {
                operation_id,
                effect:
                    SideEffect::BaseRefAdvanced {
                        old_oid, new_oid, ..
                    },
            } => {
                if let Some(op) = open.as_mut()
                    && op.id == operation_id
                    && op.advance.replace((old_oid, new_oid)).is_some()
                {
                    return Err(ForgeError::Store("ambiguous base advancement".into()));
                }
            }
            Payload::DispositionApplied { disposition, .. } => {
                if let Some(op) = open.as_mut() {
                    op.disposition = Some(*disposition);
                }
            }
            Payload::OperationCommitted {
                operation_id,
                resulting_state,
            } => {
                let Some(op) = open.take() else { continue };
                if op.id != operation_id || *resulting_state != WorkState::Accepted {
                    continue;
                }
                let Some(disposition) = op.disposition else {
                    continue;
                };
                OperationId::parse_storage(operation_id.as_str()).map_err(super::invalid)?;
                let mut emit = |kind: &str, fact| {
                    facts.push((
                        event.seq,
                        Envelope {
                            version: 1,
                            id: format!("{}:{}:{kind}", event.work_id, event.seq),
                            workshop: workshop.into(),
                            work_id: event.work_id.clone(),
                            origin: Origin::Forge,
                            causation: operation_id.clone(),
                            at: event.at,
                            fact,
                        },
                    ))
                };
                emit("accepted", Fact::Accepted { disposition });
                if disposition == AcceptedDisposition::BaseFastForwarded
                    && let Some((old, new)) = op.advance
                    && full_oid(old)
                    && full_oid(new)
                    && old.as_str().len() == new.as_str().len()
                    && !old.as_str().eq_ignore_ascii_case(new.as_str())
                {
                    emit(
                        "merged",
                        Fact::Merged {
                            old_oid: old.clone(),
                            new_oid: new.clone(),
                        },
                    );
                }
            }
            _ => {}
        }
    }
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn integration() -> Vec<TransitionEvent> {
        let operation_id = OperationId::from("op-demo".to_owned());
        [
            Payload::OperationStarted {
                operation_id: operation_id.clone(),
                kind: OperationKind::Integrate,
                attempt_id: None,
            },
            Payload::OperationSideEffect {
                operation_id: operation_id.clone(),
                effect: SideEffect::BaseRefAdvanced {
                    ref_name: "private-ref".into(),
                    old_oid: GitOid::new("a".repeat(40)),
                    new_oid: GitOid::new("b".repeat(40)),
                },
            },
            Payload::DispositionApplied {
                disposition: AcceptedDisposition::BaseFastForwarded,
                detail: Some("private-detail".into()),
            },
            Payload::OperationCommitted {
                operation_id,
                resulting_state: WorkState::Accepted,
            },
        ]
        .into_iter()
        .enumerate()
        .map(|(i, payload)| TransitionEvent {
            schema_version: 1,
            seq: i as u64 + 6,
            work_id: WorkId::from("work-demo".to_owned()),
            actor: crate::forge::Forge::system_actor(),
            at: "2026-01-01T00:00:00Z".parse().unwrap(),
            payload,
        })
        .collect()
    }
    #[test]
    fn committed_facts_match_frozen_safe_envelopes() {
        let rows: Vec<_> = project("shop", &integration())
            .unwrap()
            .into_iter()
            .map(|(_, e)| e)
            .collect();
        let expected = serde_json::json!([
            {
                "version": 1,
                "id": "work-demo:9:accepted",
                "workshop": "shop",
                "work_id": "work-demo",
                "origin": "forge",
                "causation": "op-demo",
                "at": "2026-01-01T00:00:00Z",
                "fact": {
                    "type": "forge.project.accepted",
                    "disposition": "base_fast_forwarded"
                }
            },
            {
                "version": 1,
                "id": "work-demo:9:merged",
                "workshop": "shop",
                "work_id": "work-demo",
                "origin": "forge",
                "causation": "op-demo",
                "at": "2026-01-01T00:00:00Z",
                "fact": {
                    "type": "forge.project.merged",
                    "old_oid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "new_oid": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                }
            }
        ]);
        assert_eq!(serde_json::to_value(rows).unwrap(), expected);
    }
    #[test]
    fn incomplete_aborted_or_unproven_advances_never_merge() {
        let mut events = integration();
        for end in 0..events.len() {
            assert!(project("shop", &events[..end]).unwrap().is_empty());
        }
        for value in [
            "a".repeat(40),
            "A".repeat(40),
            "0".repeat(40),
            "x".repeat(40),
            "b".repeat(7),
            "b".repeat(64),
        ] {
            if let Payload::OperationSideEffect {
                effect: SideEffect::BaseRefAdvanced { new_oid, .. },
                ..
            } = &mut events[1].payload
            {
                *new_oid = GitOid::new(value);
            }
            assert_eq!(project("shop", &events).unwrap().len(), 1);
        }
        let mut events = integration();
        if let Payload::OperationSideEffect { operation_id, .. } = &mut events[1].payload {
            *operation_id = OperationId::new();
        }
        assert_eq!(project("shop", &events).unwrap().len(), 1);
        events.remove(1);
        assert_eq!(project("shop", &events).unwrap().len(), 1);
        events[2].payload = Payload::OperationAborted {
            operation_id: OperationId::from("op-demo".to_owned()),
            reason: "failed".into(),
        };
        assert!(project("shop", &events).unwrap().is_empty());
    }
}
