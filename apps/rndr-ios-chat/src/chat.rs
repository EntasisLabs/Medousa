use crate::{client::*, store::Store};
use medousa_types::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Unpaired,
    Pairing,
    Connecting,
    Online,
    Offline,
    Suspended,
    NeedsPairing,
}
impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unpaired => "Setup",
            Self::Pairing => "Pairing",
            Self::Connecting => "Connecting",
            Self::Online => "Online",
            Self::Offline => "Offline",
            Self::Suspended => "Suspended",
            Self::NeedsPairing => "Pairing required",
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Pending {
    pub intent: Intent,
    pub turn: Option<String>,
    pub seq: u64,
    segments: Vec<(String, String)>,
    #[serde(default)]
    terminal: Option<TurnCompletionOutcomeV3>,
}
impl Pending {
    pub fn preview(&self) -> String {
        self.segments.iter().map(|(_, v)| v.as_str()).collect()
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Journal {
    pin: Option<Ready>,
    #[serde(default)]
    pairing_error: Option<ChatError>,
    selected: Option<SessionRef>,
    #[serde(default)]
    display_name: Option<String>,
    draft: String,
    pending: Option<Pending>,
    #[serde(default)]
    outcome: Option<TurnCompletionOutcomeV3>,
}
/// Admission is only valid for the durable intent in this pairing's selected chat.
#[cfg(feature = "live")]
pub(crate) fn check_dispatch(store: &Store, pin: &Ready, intent: &Intent) -> Result<()> {
    let journal: Journal = store.load("phone.json")?;
    if journal.pin.as_ref() != Some(pin) {
        return Err(ChatError::IdentityChanged);
    }
    let pending = journal.pending.ok_or(ChatError::InvalidInput)?;
    if pending.intent.id != intent.id {
        return Err(ChatError::Busy);
    }
    if journal.selected.as_ref() != Some(&intent.chat)
        || pending.intent.chat != intent.chat
        || pending.intent.text != intent.text
    {
        return Err(ChatError::InvalidInput);
    }
    Ok(())
}
pub struct Chat<C> {
    pub client: C,
    store: Store,
    view: ChatView,
}
#[derive(Clone)]
pub struct ChatView {
    saved: Journal,
    pub state: State,
    pub error: Option<ChatError>,
    pub sessions: Vec<SessionHistorySummary>,
    list_cursor: Option<String>,
    // Worker snapshots and the scene share settled history across stream ticks.
    pub history: Arc<Vec<TranscriptEntry>>,
    history_cursor: Option<String>,
    pub reviewed: bool,
}
impl<C> std::ops::Deref for Chat<C> {
    type Target = ChatView;
    fn deref(&self) -> &ChatView {
        &self.view
    }
}
impl ChatView {
    /// The stream cursor and empty segment markers are protocol state, not rows.
    pub fn same_transcript(&self, next: &Self) -> bool {
        self.selected() == next.selected()
            && Arc::ptr_eq(&self.history, &next.history)
            && self.older() == next.older()
            && match (self.pending(), next.pending()) {
                (Some(a), Some(b)) => {
                    a.turn == b.turn
                        && (a.turn.is_none()
                            || (a.intent.text == b.intent.text
                                && a.segments
                                    .iter()
                                    .filter(|(_, s)| !s.is_empty())
                                    .eq(b.segments.iter().filter(|(_, s)| !s.is_empty()))))
                }
                (a, b) => a.and_then(|p| p.turn.as_ref()) == b.and_then(|p| p.turn.as_ref()),
            }
    }

    /// Inputs to RNDR chrome and rows; the UIKit draft is deliberately absent.
    pub fn same_scene(&self, next: &Self) -> bool {
        self.state == next.state
            && self.error == next.error
            && self.chat_title() == next.chat_title()
            && self.pending().is_some() == next.pending().is_some()
            && self.outcome_label() == next.outcome_label()
            && self.reviewed == next.reviewed
            && self.same_transcript(next)
            && (self.selected().is_some()
                || (self.more_chats() == next.more_chats()
                    && self
                        .sessions
                        .iter()
                        .map(title_row)
                        .eq(next.sessions.iter().map(title_row))))
    }
    pub fn selected(&self) -> Option<&SessionRef> {
        self.saved.selected.as_ref()
    }
    pub fn chat_title(&self) -> Option<&str> {
        self.selected().map(|chat| {
            self.saved
                .display_name
                .as_deref()
                .unwrap_or(chat.session_id.as_str())
        })
    }
    pub fn pending(&self) -> Option<&Pending> {
        self.saved.pending.as_ref()
    }
    pub fn outcome_label(&self) -> Option<&'static str> {
        use TurnCompletionOutcomeV3::*;
        match self.saved.outcome? {
            Completed => None,
            NeedsInput => Some("Reply needs input"),
            Checkpointed => Some("Reply paused"),
            Fatal | Failed => Some("Reply failed"),
            Cancelled => Some("Reply cancelled"),
            FuseExhausted => Some("Reply reached its limit"),
        }
    }
    pub fn draft(&self) -> &str {
        &self.saved.draft
    }
    pub fn can_send(&self) -> bool {
        self.state == State::Online && self.selected().is_some() && self.pending().is_none()
    }
    pub fn more_chats(&self) -> bool {
        self.list_cursor.is_some()
    }
    pub fn older(&self) -> bool {
        self.history_cursor.is_some()
    }
}
fn title_row(row: &SessionHistorySummary) -> (&str, &str) {
    (
        &row.session_id,
        row.display_name.as_deref().unwrap_or(&row.session_id),
    )
}

fn same_entry(a: &TranscriptEntry, b: &TranscriptEntry) -> bool {
    a.entry_seq == b.entry_seq
        && a.caused_by == b.caused_by
        && a.source == b.source
        && a.content_digest == b.content_digest
        && a.turn == b.turn
}

impl<C: ChatClient> Chat<C> {
    pub fn open(store: Store, client: C) -> Result<Self> {
        let saved: Journal = store.load("phone.json")?;
        let error = saved.pairing_error;
        let state = if error.is_some() {
            State::NeedsPairing
        } else if saved.pin.is_some() {
            State::Connecting
        } else {
            State::Unpaired
        };
        Ok(Self {
            client,
            store,
            view: ChatView {
                saved,
                state,
                error,
                sessions: vec![],
                list_cursor: None,
                history: Arc::default(),
                history_cursor: None,
                reviewed: false,
            },
        })
    }
    fn save(&self) -> Result<()> {
        self.store.save("phone.json", &self.view.saved)
    }
    pub fn set_draft(&mut self, text: String) -> Result<()> {
        self.view.saved.draft = text;
        self.save()
    }
    pub fn pair(&mut self) {
        self.view.state = State::Pairing;
        self.view.error = None;
    }
    pub fn reconnect(&mut self) {
        if self.view.saved.pairing_error.is_none() {
            self.view.state = if self.view.saved.pin.is_some() {
                State::Connecting
            } else {
                State::Pairing
            };
            self.view.error = None;
        }
    }
    pub fn fail(&mut self, e: ChatError) {
        self.view.error = Some(e);
        match e {
            ChatError::Offline | ChatError::Storage => self.view.state = State::Offline,
            ChatError::AuthRequired | ChatError::IdentityChanged => {
                self.view.state = State::NeedsPairing;
                self.view.saved.pairing_error = Some(e);
                if self.save().is_err() {
                    self.view.error = Some(ChatError::Storage);
                }
            }
            ChatError::InvalidInvite => self.view.state = State::Unpaired,
            _ if self.view.state == State::Pairing => self.view.state = State::Unpaired,
            _ if self.view.state == State::Connecting => self.view.state = State::Offline,
            _ => {}
        }
    }
    pub fn tick(&mut self) -> Result<()> {
        match self.view.state {
            State::Pairing => {
                let pin = self.client.pair()?;
                if self.view.saved.pin.as_ref().is_some_and(|old| old != &pin) {
                    self.view.saved = Journal::default();
                    self.view.history = Arc::default();
                    self.view.sessions.clear();
                }
                self.view.saved.pin = Some(pin);
                self.view.saved.pairing_error = None;
                self.save()?;
                self.view.state = State::Connecting;
            }
            State::Connecting => {
                let pin = self
                    .view
                    .saved
                    .pin
                    .as_ref()
                    .ok_or(ChatError::AuthRequired)?;
                if &self.client.connect(pin)? != pin {
                    return Err(ChatError::IdentityChanged);
                }
                self.view.state = State::Online;
                self.view.error = None;
                if self.selected().is_some() {
                    self.reconcile()?
                } else {
                    self.list(false)?
                }
            }
            State::Online
                if self.pending().is_some_and(|p| p.turn.is_some())
                    && self.view.error.is_none() =>
            {
                let p = self.view.saved.pending.as_ref().unwrap();
                let event =
                    self.client
                        .follow(&p.intent.chat, p.turn.as_deref().unwrap(), p.seq)?;
                if let Some(event) = event {
                    self.apply(event)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub fn list(&mut self, more: bool) -> Result<()> {
        if self.view.state != State::Online {
            return Err(ChatError::Offline);
        }
        let page = self.client.list(if more {
            self.view.list_cursor.as_deref()
        } else {
            None
        })?;
        if !more {
            self.view.sessions.clear()
        }
        for row in page.sessions {
            if !self
                .view
                .sessions
                .iter()
                .any(|s| s.session_id == row.session_id)
            {
                self.view.sessions.push(row)
            }
        }
        self.view.list_cursor = page.next_cursor;
        self.view.error = None;
        Ok(())
    }
    pub fn select(&mut self, id: &str) -> Result<()> {
        if self.pending().is_some() {
            return Err(ChatError::Busy);
        }
        let chat = SessionRef {
            authority_id: self
                .view
                .saved
                .pin
                .as_ref()
                .ok_or(ChatError::AuthRequired)?
                .authority_id
                .clone(),
            session_id: SessionId::parse(id).map_err(|_| ChatError::InvalidInput)?,
        };
        let page = self.client.history(&chat, None)?;
        Self::check_page(&chat, &page)?;
        self.view.history = Arc::default();
        self.merge(page);
        self.view.saved.display_name = self
            .sessions
            .iter()
            .find(|s| s.session_id == id)
            .and_then(|s| s.display_name.clone());
        self.view.saved.selected = Some(chat);
        self.view.error = None;
        self.view.saved.outcome = None;
        self.save()
    }
    pub fn back(&mut self) -> Result<()> {
        if self.pending().is_some() {
            return Err(ChatError::Busy);
        }
        self.list(false)?;
        self.view.saved.selected = None;
        self.view.saved.draft.clear();
        self.view.history = Arc::default();
        self.save()
    }
    fn check_page(chat: &SessionRef, page: &SessionHistoryResponse) -> Result<()> {
        if page.authority_id != chat.authority_id || page.session_id != chat.session_id.as_str() {
            return Err(ChatError::IdentityChanged);
        }
        Ok(())
    }
    fn merge(&mut self, page: SessionHistoryResponse) {
        let mut changed = false;
        for entry in page.turns {
            match self
                .view
                .history
                .iter()
                .position(|old| old.entry_id == entry.entry_id)
            {
                Some(i) if same_entry(&self.view.history[i], &entry) => {}
                Some(i) => {
                    Arc::make_mut(&mut self.view.history)[i] = entry;
                    changed = true;
                }
                None => {
                    Arc::make_mut(&mut self.view.history).push(entry);
                    changed = true;
                }
            }
        }
        if changed {
            Arc::make_mut(&mut self.view.history).sort_by_key(|e| e.entry_seq);
        }
        self.view.history_cursor = page.next_cursor;
    }
    pub fn load_older(&mut self) -> Result<()> {
        let Some(cursor) = &self.view.history_cursor else {
            return Ok(());
        };
        let chat = self.selected().ok_or(ChatError::Missing)?.clone();
        let page = self.client.history(&chat, Some(cursor))?;
        Self::check_page(&chat, &page)?;
        self.merge(page);
        Ok(())
    }
    pub fn send(&mut self, text: String) -> Result<()> {
        if !self.can_send() {
            return Err(ChatError::Busy);
        }
        if text.trim().is_empty() {
            return Err(ChatError::InvalidInput);
        }
        let intent = Intent {
            id: Uuid::new_v4(),
            chat: self.selected().unwrap().clone(),
            text,
        };
        self.view.saved.pending = Some(Pending {
            intent: intent.clone(),
            turn: None,
            seq: 0,
            segments: vec![],
            terminal: None,
        });
        self.view.saved.draft.clear();
        self.view.reviewed = false;
        self.view.error = None;
        self.view.saved.outcome = None;
        // Only a successful pre-dispatch journal write can create uncertainty.
        if let Err(error) = self.save() {
            self.view.saved.pending = None;
            self.view.saved.draft = intent.text;
            return Err(error);
        }
        match self.client.send(&intent) {
            Ok(accepted)
                if accepted.chat == intent.chat
                    && accepted.intent_id == intent.id
                    && !accepted.turn_id.is_empty() =>
            {
                self.view.saved.pending.as_mut().unwrap().turn = Some(accepted.turn_id);
                self.save()?;
                if !accepted.stream_ready {
                    self.reconcile()?;
                }
                Ok(())
            }
            Ok(_) => {
                self.view.error = Some(ChatError::DeliveryUnknown);
                Ok(())
            }
            Err(ChatError::DeliveryUnknown) => {
                self.view.error = Some(ChatError::DeliveryUnknown);
                Ok(())
            }
            Err(e) => {
                self.view.saved.pending = None;
                self.view.saved.draft = intent.text;
                self.save()?;
                Err(e)
            }
        }
    }
    fn apply(&mut self, envelope: TurnStreamEnvelopeV3) -> Result<()> {
        envelope.validate().map_err(|_| ChatError::Incompatible)?;
        let p = self.view.saved.pending.as_mut().ok_or(ChatError::Missing)?;
        if p.turn.as_deref() != Some(&envelope.turn_id) {
            return Err(ChatError::Incompatible);
        }
        if envelope.seq <= p.seq {
            return Ok(());
        }
        use TurnStreamEventV3::*;
        match envelope.event {
            AssistantTextStarted { segment_id, .. } => {
                if !p.segments.iter().any(|(id, _)| id == &segment_id) {
                    p.segments.push((segment_id, String::new()))
                }
            }
            ContentAppend { segment_id, text } => {
                let (_, part) = p
                    .segments
                    .iter_mut()
                    .find(|(id, _)| id == &segment_id)
                    .ok_or(ChatError::Incompatible)?;
                part.push_str(&text);
            }

            TurnCompleted {
                outcome,
                aggregate_text,
                ..
            } => {
                if p.preview().is_empty() {
                    p.segments.push((String::new(), aggregate_text))
                }
                p.seq = envelope.seq;
                p.terminal = Some(outcome);
                self.view.saved.outcome = Some(outcome);
                self.save()?;
                return self.reconcile();
            }
            _ => {}
        }
        p.seq = envelope.seq;
        self.save()
    }
    pub fn reconcile(&mut self) -> Result<()> {
        let chat = self.selected().ok_or(ChatError::Missing)?.clone();
        if let Some(p) = &mut self.view.saved.pending
            && p.turn.is_none()
            && let Some(receipt) = self.client.receipt(&p.intent)?
        {
            p.turn = Some(receipt.turn_id);
            self.save()?;
        }
        let recovery = self.client.recover(&chat)?;
        Self::check_page(&chat, &recovery.history)?;
        self.merge(recovery.history);
        self.view.error = None;
        if let Some(p) = self.pending() {
            match p.turn.as_ref() {
                None => {
                    self.view.reviewed = true;
                    self.view.error = Some(ChatError::DeliveryUnknown);
                }
                Some(id)
                    if recovery
                        .active
                        .iter()
                        .any(|t| &t.turn_id == id && t.session_id == chat.session_id.as_str()) => {}
                Some(id)
                    if self.view.history.iter().any(|e| {
                        e.turn.role == "assistant"
                            && e.caused_by.as_ref().is_some_and(|r| {
                                r.authority_id == chat.authority_id
                                    && r.session_id == chat.session_id
                                    && r.execution_id.as_str() == id
                            })
                    }) =>
                {
                    self.view.saved.pending = None;
                }
                Some(id) => {
                    let id = id.clone();
                    let outcome = match p.terminal {
                        Some(outcome) => Some(outcome),
                        None => self.client.terminal(&chat, &id)?,
                    };
                    if let Some(outcome) = outcome {
                        // A terminal ticket can outlive the stream or have no assistant row.
                        let history = self.client.history(&chat, None)?;
                        Self::check_page(&chat, &history)?;
                        self.merge(history);
                        self.view.saved.outcome = Some(outcome);
                        self.view.saved.pending = None;
                    } else {
                        self.view.error = Some(ChatError::Missing);
                    }
                }
            }
        }
        self.save()
    }
    pub fn acknowledge_review(&mut self) -> Result<()> {
        if self.view.reviewed && self.pending().is_some_and(|p| p.turn.is_none()) {
            self.view.saved.pending = None;
            self.view.error = None;
            self.view.reviewed = false;
            self.save()?;
        }
        Ok(())
    }
    pub fn suspend(&mut self) -> Result<()> {
        self.view.state = State::Suspended;
        self.save()?;
        self.client.suspend()
    }
    pub fn resume(&mut self) {
        if self.view.state == State::Suspended {
            self.view.state = if let Some(error) = self.view.saved.pairing_error {
                self.view.error = Some(error);
                State::NeedsPairing
            } else if self.view.saved.pin.is_some() {
                State::Connecting
            } else {
                State::Unpaired
            };
        }
    }
}
