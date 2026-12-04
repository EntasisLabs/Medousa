use medousa_fixture_chat::{
    chat::{Chat, State},
    client::{ChatClient, ChatError},
    fixture::{Fixture, Scenario},
    store::Store,
};
use uuid::Uuid;

struct Run {
    store: Store,
    scenario: Scenario,
}
impl Run {
    fn new(scenario: Scenario) -> Self {
        Self {
            store: Store(std::env::temp_dir().join(format!("fixture-chat-{}", Uuid::new_v4()))),
            scenario,
        }
    }
    fn launch(&self) -> Chat<Fixture> {
        Chat::open(
            self.store.clone(),
            Fixture::open(self.store.clone(), self.scenario).unwrap(),
        )
        .unwrap()
    }
    fn pair(&self) -> Chat<Fixture> {
        let mut chat = self.launch();
        assert_eq!(chat.state, State::Unpaired);
        chat.pair();
        assert_eq!(chat.state, State::Pairing);
        chat.tick().unwrap();
        assert_eq!(chat.state, State::Connecting);
        chat.tick().unwrap();
        assert_eq!(chat.state, State::Online);
        chat
    }
    fn selected(&self) -> Chat<Fixture> {
        let mut chat = self.pair();
        let id = chat.sessions[0].session_id.clone();
        chat.select(&id).unwrap();
        chat
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.store.0);
    }
}
#[test]
fn empty_list_two_pages_and_overlapping_history() {
    let run = Run::new(Scenario::Pages);
    let mut chat = run.pair();
    assert!(chat.sessions.is_empty());
    chat.list(false).unwrap();
    assert!(chat.more_chats());
    chat.list(true).unwrap();
    assert!(!chat.more_chats());
    assert_eq!(
        chat.sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect::<Vec<_>>(),
        ["workshop-chat", "archive"]
    );
    assert!(chat.sessions[1].display_name.is_none());
    chat.select("workshop-chat").unwrap();
    let selected = chat.selected().unwrap().clone();
    chat.load_older().unwrap();
    assert!(!chat.older());
    assert_eq!(chat.history.len(), 14);
    assert!(
        chat.history
            .windows(2)
            .all(|p| p[0].entry_seq < p[1].entry_seq && p[0].entry_id != p[1].entry_id)
    );
    assert_eq!(Some(&selected), chat.selected());
}
#[test]
fn one_intent_replay_with_duplicate_sequence() {
    let run = Run::new(Scenario::Replay);
    let mut chat = run.selected();
    assert_eq!(chat.send("   ".into()), Err(ChatError::InvalidInput));
    chat.send("Test replay".into()).unwrap();
    let p = chat.pending().unwrap();
    let mut intent = p.intent.clone();
    let turn = p.turn.clone().unwrap();
    assert_eq!(chat.client.send(&intent).unwrap().turn_id, turn);
    intent.text.push('!');
    assert_eq!(chat.client.send(&intent), Err(ChatError::InvalidInput));
    intent.id = Uuid::new_v4();
    assert_eq!(chat.client.send(&intent), Err(ChatError::Busy));
    assert_eq!(chat.send("Test replay".into()), Err(ChatError::Busy));
    chat.tick().unwrap();
    chat.tick().unwrap();
    assert_eq!(chat.pending().unwrap().preview(), "hel");
    chat.set_draft("next draft".into()).unwrap();
    let error = chat.tick().unwrap_err();
    chat.fail(error);
    assert_eq!(chat.state, State::Offline);
    chat.reconnect();
    chat.tick().unwrap();
    assert_eq!(chat.draft(), "next draft");
    assert_eq!(chat.pending().unwrap().seq, 2);
    chat.tick().unwrap();
    assert_eq!(chat.pending().unwrap().seq, 2);
    assert_eq!(chat.pending().unwrap().preview(), "hel");
    chat.tick().unwrap();
    assert_eq!(chat.pending().unwrap().preview(), "hello");
    chat.tick().unwrap();
    chat.tick().unwrap();
    assert!(chat.pending().is_none());
    assert_eq!(
        chat.history
            .iter()
            .filter(|e| e.turn.content == "hello")
            .count(),
        1
    );
    assert_eq!(chat.client.post_count(), 1);
}
#[test]
fn cold_resume_after_completion_away() {
    let run = Run::new(Scenario::Away);
    let mut chat = run.selected();
    let selected = chat.selected().cloned();
    chat.send("Finish away".into()).unwrap();
    chat.tick().unwrap();
    chat.tick().unwrap();
    assert_eq!(chat.pending().unwrap().seq, 2);
    chat.set_draft("a draft".into()).unwrap();
    chat.suspend().unwrap();
    drop(chat);
    let mut chat = run.launch();
    chat.tick().unwrap();
    assert_eq!(chat.selected(), selected.as_ref());
    assert_eq!(chat.draft(), "a draft");
    assert!(chat.pending().is_none());
    assert_eq!(chat.client.post_count(), 1);
    for s in ["Finish away", "hello"] {
        assert_eq!(
            chat.history.iter().filter(|r| r.turn.content == s).count(),
            1
        );
    }
}
#[test]
fn lost_ack_relaunch_does_not_infer_delivery_from_identical_prompts() {
    let run = Run::new(Scenario::LostAck);
    let mut chat = run.selected();
    chat.send("Same words".into()).unwrap();
    let intent = chat.pending().unwrap().intent.clone();
    assert_eq!(chat.error, Some(ChatError::DeliveryUnknown));
    assert_eq!(chat.client.send(&intent), Err(ChatError::DeliveryUnknown));
    drop(chat);
    let mut chat = run.launch();
    chat.tick().unwrap();
    chat.reconcile().unwrap();
    assert_eq!(
        chat.history
            .iter()
            .filter(|r| r.turn.content == "Same words")
            .count(),
        2
    );
    assert_eq!(chat.pending().unwrap().intent.id, intent.id);
    assert!(chat.pending().unwrap().turn.is_none());
    assert_eq!(chat.error, Some(ChatError::DeliveryUnknown));
    assert!(!chat.can_send());
    for _ in 0..3 {
        chat.tick().unwrap()
    }
    chat.acknowledge_review().unwrap();
    assert!(chat.can_send());
    assert!(chat.draft().is_empty());
    assert_eq!(chat.client.post_count(), 1);
}
#[test]
fn fixture_health_failures_and_read_denial() {
    let expired = Run::new(Scenario::Expired);
    let mut chat = expired.pair();
    chat.reconnect();
    chat.tick().unwrap();
    assert_eq!(chat.client.rotations(), 1);
    for (scenario, error, state) in [
        (
            Scenario::Revoked,
            ChatError::AuthRequired,
            State::NeedsPairing,
        ),
        (
            Scenario::WrongAuthority,
            ChatError::IdentityChanged,
            State::NeedsPairing,
        ),
        (Scenario::Dial, ChatError::Offline, State::Offline),
    ] {
        let run = Run::new(scenario);
        let mut chat = run.launch();
        chat.pair();
        chat.tick().unwrap();
        assert_eq!(chat.tick(), Err(error));
        chat.fail(error);
        assert_eq!(chat.state, state);
        if state == State::NeedsPairing {
            chat.pair();
            chat.tick().unwrap();
        } else {
            chat.reconnect()
        }
        chat.tick().unwrap();
        assert_eq!(chat.state, State::Online);
    }
    let denied = Run::new(Scenario::Denied);
    let mut chat = denied.pair();
    assert_eq!(chat.select("workshop-chat"), Err(ChatError::Forbidden));
    chat.fail(ChatError::Forbidden);
    assert_eq!(chat.state, State::Online);
    assert!(chat.selected().is_none());
    chat.list(true).unwrap();
    chat.select("archive").unwrap();
    let invalid = Run::new(Scenario::Invalid);
    let mut chat = invalid.launch();
    chat.pair();
    assert_eq!(chat.tick(), Err(ChatError::InvalidInvite));
    chat.fail(ChatError::InvalidInvite);
    assert_eq!(chat.state, State::Unpaired);
}

#[test]
fn missing_stream_reconciles_a_known_ticket_without_submitting_again() {
    let run = Run::new(Scenario::MissingTicket);
    let mut chat = run.selected();
    chat.send("Ticket check".into()).unwrap();
    chat.tick().unwrap();
    chat.tick().unwrap();
    assert_eq!(chat.tick(), Err(ChatError::Missing));
    chat.fail(ChatError::Missing);
    chat.reconcile().unwrap();
    for _ in 0..3 {
        chat.tick().unwrap();
    }
    assert!(chat.pending().is_none());
    assert_eq!(chat.client.post_count(), 1);
}

#[test]
fn revoked_grant_requires_explicit_pairing_after_resume_and_relaunch() {
    let run = Run::new(Scenario::Revoked);
    let mut chat = run.launch();
    chat.pair();
    chat.tick().unwrap();
    let error = chat.tick().unwrap_err();
    chat.fail(error);
    chat.suspend().unwrap();
    chat.resume();
    chat.reconnect();
    assert_eq!(chat.state, State::NeedsPairing);
    drop(chat);
    assert_eq!(run.launch().state, State::NeedsPairing);
}
