use crate::{client::*, store::Store};
use chrono::Utc;
use medousa_types::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    #[default]
    Normal,
    Replay,
    Away,
    LostAck,
    Pages,
    LongTranscript,
    TallMessage,
    TallDelayed,
    TallTransient,
    TitleList,
    Expired,
    Revoked,
    Denied,
    WrongAuthority,
    Dial,
    MissingTicket,
    Invalid,
}
impl Scenario {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "normal" => Self::Normal,
            "replay" => Self::Replay,
            "away" => Self::Away,
            "lost-ack" => Self::LostAck,
            "pages" => Self::Pages,
            "long-transcript" => Self::LongTranscript,
            "tall-message" => Self::TallMessage,
            "tall-delayed" => Self::TallDelayed,
            "tall-transient" => Self::TallTransient,
            "title-list" => Self::TitleList,
            "expired" => Self::Expired,
            "revoked" => Self::Revoked,
            "denied" => Self::Denied,
            "wrong-authority" => Self::WrongAuthority,
            "missing-ticket" => Self::MissingTicket,
            "dial" => Self::Dial,
            "invalid" => Self::Invalid,
            _ => return None,
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Admission {
    chat: SessionRef,
    prompt: String,
    turn: String,

    done: bool,
}
#[derive(Serialize, Deserialize)]
struct Dispatch {
    intent: Intent,
    receipt: Option<Accepted>,
}
#[derive(Default, Serialize, Deserialize)]
struct WorkshopData {
    #[serde(default)]
    grants_issued: u64,
    admissions: Vec<Admission>,
    // The other phone contributes history, never a recoverable local receipt.
    entries: Vec<(SessionRef, TranscriptEntry)>,
}
pub struct Fixture {
    store: Store,
    db: WorkshopData,
    dispatches: Vec<Dispatch>,
    scenario: Scenario,
    first_list: bool,
    disconnected: bool,
    replay: bool,
    follow_polls: u32,
    fault_used: bool,
    generation: AtomicU64,
}
fn identity() -> Ready {
    Ready {
        workshop_id: "fixture-workshop".into(),
        workshop_device_id: "fixture-host".into(),
        phone_id: "fixture-phone".into(),
        pairing_id: "fixture-grant".into(),
        label: "Demo workshop".into(),
        authority_id: AuthorityId::parse(format!("auth_{}", "a".repeat(64))).unwrap(),
    }
}
fn entry(seq: u64, role: &str, text: &str) -> TranscriptEntry {
    TranscriptEntry {
        entry_id: TranscriptEntryId::parse(format!("ent_{seq:032x}")).unwrap(),
        entry_seq: seq,
        caused_by: None,
        source: None,
        content_digest: format!("fixture-{seq}"),
        turn: ConversationTurn::plain(
            role,
            text.into(),
            chrono::DateTime::from_timestamp(1_700_000_000 + seq as i64, 0).unwrap(),
            vec![],
            None,
        ),
    }
}
const SEED: &[(&str, &str)] = &[
    ("user", "What are we testing today?"),
    ("assistant", "A chat on your phone."),
    ("user", "Where does the chat run?"),
    ("assistant", "In the demo workshop."),
    ("user", "Can I read older messages?"),
    ("assistant", "Scroll up to read them."),
    ("user", "How does a reply arrive?"),
    ("assistant", "Watch the words appear."),
    ("user", "Can I switch away?"),
    ("assistant", "Yes. Open the chat again."),
    ("user", "What if the signal drops?"),
    ("assistant", "Reconnect to read history."),
    ("user", "Ready for a test message."),
    ("assistant", "Send a message below."),
];
const LONG_ROWS: usize = 256;
// The chat currently displays markdown literally. Exercise mixed scripts,
// emoji/color atlas, links as text, line breaks and wrapping in one body.
const TALL_ROW: usize = 250;
fn tall_message() -> String {
    let mut text = String::from("Tall message start\n\n");
    for i in 1..=72 {
        text.push_str(&format!(
            "Section {i:02} • **notes** — café Ελληνικά العربية 👩‍💻\n[Reference](https://example.org/chat/{i}) and a line that wraps on an iPhone.\n\n"
        ));
    }
    text.push_str("Tall message end");
    text
}

impl Scenario {
    fn has_long_history(self) -> bool {
        self.has_tall_body() || self == Self::LongTranscript
    }
    fn has_tall_body(self) -> bool {
        matches!(
            self,
            Self::TallMessage | Self::TallDelayed | Self::TallTransient
        )
    }
}

impl Fixture {
    pub fn open(store: Store, scenario: Scenario) -> Result<Self> {
        Ok(Self {
            db: store.load("workshop.json")?,
            dispatches: store.load("dispatches.json")?,
            store,
            scenario,
            first_list: true,
            disconnected: false,
            replay: false,
            follow_polls: 0,
            fault_used: false,
            generation: AtomicU64::new(0),
        })
    }
    fn save(&self) -> Result<()> {
        self.store.save("workshop.json", &self.db)
    }
    fn grant(&self) -> Ready {
        let mut ready = identity();
        ready.pairing_id = format!("fixture-grant-{}", self.db.grants_issued);
        if self.scenario == Scenario::WrongAuthority && self.db.grants_issued > 1 {
            ready.authority_id = AuthorityId::parse(format!("auth_{}", "b".repeat(64))).unwrap();
        }
        ready
    }
    fn check(&self, chat: &SessionRef) -> Result<()> {
        if chat.authority_id != self.grant().authority_id {
            return Err(ChatError::IdentityChanged);
        }
        if !matches!(chat.session_id.as_str(), "workshop-chat" | "archive") {
            return Err(ChatError::Missing);
        }
        Ok(())
    }
    fn seed_len(&self) -> usize {
        SEED.len()
            + if self.scenario.has_long_history() {
                LONG_ROWS
            } else {
                0
            }
    }
    fn append(&mut self, chat: &SessionRef, role: &str, text: &str, turn: Option<&str>) {
        let seq = (self.seed_len() + self.db.entries.len() + 1) as u64;
        let mut row = entry(seq, role, text);
        row.caused_by = turn.map(|id| ExecutionRef {
            authority_id: chat.authority_id.clone(),
            session_id: chat.session_id.clone(),
            execution_id: ExecutionId::parse(id).unwrap(),
        });
        self.db.entries.push((chat.clone(), row));
    }
    fn finish(&mut self, index: usize) -> Result<()> {
        if !self.db.admissions[index].done {
            self.db.admissions[index].done = true;
            let a = self.db.admissions[index].clone();
            self.append(&a.chat, "assistant", "hello", Some(&a.turn));
        }
        self.save()
    }
    // Concurrent 401 observations carry the credential generation they used.
    // A later observer joins the refresh already performed for that generation.
    fn refresh(&self, observed: u64) -> Result<()> {
        if self.scenario == Scenario::Revoked && self.db.grants_issued == 1 {
            return Err(ChatError::AuthRequired);
        }
        let _ = self.generation.compare_exchange(
            observed,
            observed + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        Ok(())
    }
    pub fn post_count(&self) -> usize {
        self.db.admissions.len()
    }
    pub fn rotations(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
}
impl ChatClient for Fixture {
    fn pair(&mut self) -> Result<Ready> {
        if self.scenario == Scenario::Invalid {
            return Err(ChatError::InvalidInvite);
        }
        self.db.grants_issued += 1;
        self.save()?;
        Ok(self.grant())
    }
    fn connect(&mut self, pin: &Ready) -> Result<Ready> {
        if pin != &self.grant() {
            return Err(ChatError::IdentityChanged);
        }
        if !self.fault_used {
            self.fault_used = true;
            match self.scenario {
                Scenario::Revoked => self.refresh(self.rotations())?,
                Scenario::WrongAuthority if self.db.grants_issued == 1 => {
                    let mut changed = self.grant();
                    changed.authority_id =
                        AuthorityId::parse(format!("auth_{}", "b".repeat(64))).unwrap();
                    return Ok(changed);
                }
                Scenario::Dial => return Err(ChatError::Offline),
                Scenario::Expired => {
                    let observed = self.rotations();
                    self.refresh(observed)?;
                    self.refresh(observed)?;
                }
                _ => {}
            }
        }
        Ok(self.grant())
    }
    fn list(&mut self, cursor: Option<&str>) -> Result<SessionHistoryListResponse> {
        if self.scenario == Scenario::Pages && std::mem::take(&mut self.first_list) {
            return Ok(SessionHistoryListResponse {
                sessions: vec![],
                next_cursor: None,
            });
        }
        let (id, name, next) = match cursor {
            None => (
                "workshop-chat",
                Some("Workshop chat"),
                Some("archive-page".into()),
            ),
            Some("archive-page") => ("archive", None, None),
            _ => return Err(ChatError::InvalidInput),
        };
        let first = SessionHistorySummary {
            session_id: id.into(),
            display_name: name.map(String::from),
            turns: SEED.len(),
            preview: "".into(),
            verification_runs: 0,
            last_timestamp: None,
            last_verification_timestamp: None,
            last_verification_confidence: None,
            last_verification_coverage: None,
            last_verification_verified: None,
            catalog: None,
            origin_surface: None,
            has_code_work: false,
            sidebar: Default::default(),
        };
        let mut sessions = vec![first.clone()];
        if self.scenario == Scenario::TitleList && cursor.is_none() {
            sessions.extend((1..40).map(|n| SessionHistorySummary {
                session_id: format!("fixture-title-{n}"),
                display_name: Some(format!("Workshop chat {n}")),
                ..first.clone()
            }));
        }
        Ok(SessionHistoryListResponse {
            sessions,
            next_cursor: next,
        })
    }
    fn history(
        &mut self,
        chat: &SessionRef,
        cursor: Option<&str>,
    ) -> Result<SessionHistoryResponse> {
        self.check(chat)?;
        if self.scenario == Scenario::Denied && chat.session_id.as_str() == "workshop-chat" {
            return Err(ChatError::Forbidden);
        }
        let extra = self.seed_len() - SEED.len();
        let mut rows: Vec<_> = (0..extra)
            .map(|i| {
                let text = if self.scenario.has_tall_body() && i == TALL_ROW {
                    tall_message()
                } else {
                    format!(
                        "Fixture message {}\n{}",
                        i + 1,
                        "A line of history that wraps on a phone. ".repeat(i % 9)
                    )
                };
                entry(
                    i as u64 + 1,
                    if i % 2 == 0 { "assistant" } else { "user" },
                    &text,
                )
            })
            .collect();
        rows.extend(
            SEED.iter()
                .enumerate()
                .map(|(i, (r, t))| entry((extra + i) as u64 + 1, r, t)),
        );
        rows.extend(
            self.db
                .entries
                .iter()
                .filter(|(s, _)| s == chat)
                .map(|(_, e)| e.clone()),
        );
        let end = match cursor {
            None => rows.len(),
            Some(c) => c.parse::<usize>().map_err(|_| ChatError::InvalidInput)?,
        };
        if end == 0 || end > rows.len() {
            return Err(ChatError::InvalidInput);
        }
        let start = if self.scenario.has_long_history() {
            0
        } else {
            end.saturating_sub(12)
        };
        Ok(SessionHistoryResponse {
            authority_id: chat.authority_id.clone(),
            session_id: chat.session_id.to_string(),
            turns: rows[start..end].to_vec(),
            next_cursor: (start > 0).then(|| (start + 1).to_string()),
        })
    }
    fn send(&mut self, intent: &Intent) -> Result<Accepted> {
        self.check(&intent.chat)?;
        if intent.text.trim().is_empty() {
            return Err(ChatError::InvalidInput);
        }
        if let Some(a) = self.dispatches.iter().find(|a| a.intent.id == intent.id) {
            if a.intent.chat != intent.chat || a.intent.text != intent.text {
                return Err(ChatError::InvalidInput);
            }
            return a.receipt.clone().ok_or(ChatError::DeliveryUnknown);
        }
        if self
            .db
            .admissions
            .iter()
            .any(|a| a.chat == intent.chat && !a.done)
        {
            return Err(ChatError::Busy);
        }
        // The phone can recognize an old intent. The fixture workshop receives
        // only chat and text and allocates a fresh turn for every admission.
        self.dispatches.push(Dispatch {
            intent: intent.clone(),
            receipt: None,
        });
        if let Err(error) = self.store.save("dispatches.json", &self.dispatches) {
            self.dispatches.pop();
            return Err(error);
        }
        let turn = Uuid::new_v4().to_string();
        self.append(&intent.chat, "user", &intent.text, Some(&turn));
        let unknown = self.scenario == Scenario::LostAck;
        self.db.admissions.push(Admission {
            chat: intent.chat.clone(),
            prompt: intent.text.clone(),
            turn: turn.clone(),
            done: false,
        });
        if unknown {
            self.append(&intent.chat, "user", &intent.text, None);
            self.finish(self.db.admissions.len() - 1)
                .map_err(|_| ChatError::DeliveryUnknown)?;
            return Err(ChatError::DeliveryUnknown);
        }
        self.save().map_err(|_| ChatError::DeliveryUnknown)?;
        let receipt = Accepted {
            chat: intent.chat.clone(),
            intent_id: intent.id,
            turn_id: turn,
            stream_ready: true,
        };
        self.dispatches.last_mut().unwrap().receipt = Some(receipt.clone());
        if self
            .store
            .save("dispatches.json", &self.dispatches)
            .is_err()
        {
            self.dispatches.last_mut().unwrap().receipt = None;
            return Err(ChatError::DeliveryUnknown);
        }
        Ok(receipt)
    }
    fn follow(
        &mut self,
        chat: &SessionRef,
        turn: &str,
        after: u64,
    ) -> Result<Option<TurnStreamEnvelopeV3>> {
        self.check(chat)?;
        let index = self
            .db
            .admissions
            .iter()
            .position(|a| a.turn == turn && &a.chat == chat)
            .ok_or(ChatError::Missing)?;
        if matches!(
            self.scenario,
            Scenario::TallDelayed | Scenario::TallTransient
        ) {
            self.follow_polls += 1;
            // A quiet, still-open stream during generation. Empty polls are not
            // disconnects; neither they nor a reconnect can submit a message.
            if self.scenario == Scenario::TallTransient && matches!(self.follow_polls, 9 | 25) {
                return Err(ChatError::Offline);
            }
            if !self.follow_polls.is_multiple_of(8) {
                return Ok(None);
            }
        }
        if self.scenario == Scenario::MissingTicket && after == 2 && !self.disconnected {
            self.disconnected = true;
            return Err(ChatError::Missing);
        }
        if self.scenario == Scenario::Replay && after == 2 && !self.disconnected {
            self.disconnected = true;
            self.replay = true;
            return Err(ChatError::Offline);
        }
        let seq = if after == 2 && std::mem::take(&mut self.replay) {
            2
        } else {
            after + 1
        };
        let segment_id = "answer".into();
        use TurnStreamEventV3::*;
        let event = match seq {
            1 => AssistantTextStarted {
                segment_id,
                model_round: 0,
            },
            2 | 3 => ContentAppend {
                segment_id,
                text: if seq == 2 { "hel" } else { "lo" }.into(),
            },
            4 => AssistantTextCommitted { segment_id },
            5 => {
                self.finish(index)?;
                TurnCompleted {
                    outcome: TurnCompletionOutcomeV3::Completed,
                    aggregate_text: "hello".into(),
                    tool_names: vec![],
                    operator_message: None,
                    debug_message: None,
                }
            }
            _ => return Err(ChatError::Missing),
        };
        TurnStreamEnvelopeV3::new(turn, seq, Utc::now(), event)
            .map(Some)
            .map_err(|_| ChatError::Incompatible)
    }
    fn suspend(&mut self) -> Result<()> {
        if self.scenario == Scenario::Away {
            for i in 0..self.db.admissions.len() {
                self.finish(i)?
            }
        }
        Ok(())
    }
    fn recover(&mut self, chat: &SessionRef) -> Result<Recovery> {
        // One serialized fake workshop snapshot. No mutations can race these reads.
        let history = self.history(chat, None)?;
        let active = self
            .db
            .admissions
            .iter()
            .filter(|a| !a.done && &a.chat == chat)
            .map(|a| TurnTicketRecord {
                turn_id: a.turn.clone(),
                session_id: chat.session_id.to_string(),
                mode: TurnTicketMode::Interactive,
                phase: TurnTicketPhase::Streaming,
                stream_url: format!("/v1/interactive/turn/{}/stream", a.turn),
                prompt_preview: a.prompt.clone(),
                workspace_card_id: None,
                composer_handoff: false,
                started_at: Utc::now(),
                updated_at: Utc::now(),
            })
            .collect();
        Ok(Recovery { history, active })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn simultaneous_expired_reads_rotate_one_fixture_grant() {
        let store = Store(std::env::temp_dir().join(Uuid::new_v4().to_string()));
        let client = Fixture::open(store, Scenario::Expired).unwrap();
        let barrier = Barrier::new(2);
        std::thread::scope(|threads| {
            for _ in 0..2 {
                threads.spawn(|| {
                    let used = client.rotations();
                    barrier.wait();
                    client.refresh(used).unwrap();
                });
            }
        });
        assert_eq!(client.rotations(), 1);
    }
}
