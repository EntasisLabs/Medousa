//! Controlled wire peer. Its only listener is ephemeral loopback QUIC. All
//! invitation, signing and bearer material is generated for this process.
#![cfg(feature = "wire-tests")]
use chrono::{Duration, Utc};
use ed25519_dalek::{SigningKey, VerifyingKey};
use iroh::{Endpoint, EndpointAddr, endpoint::presets};
use iroh_tickets::endpoint::EndpointTicket;
use medousa_fixture_chat::{
    chat::{Chat, State},
    client::{ChatClient, ChatError, Result},
    live::{Live, Secrets},
    store::Store,
};
use medousa_types::{DAEMON_API_CONTRACT_REVISION, turn_stream::TURN_STREAM_V3_MEDIA_TYPE};
use rand::rngs::OsRng;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::{runtime::Runtime, sync::watch};
use url::Url;
use uuid::Uuid;

#[allow(dead_code)]
#[path = "../../../src/pairing/crypto.rs"]
mod crypto;
const SESSION: &str = "wire-chat";
fn authority() -> String {
    format!("auth_{}", "a".repeat(64))
}
fn fresh() -> String {
    Uuid::new_v4().to_string()
}

struct Peer {
    key: SigningKey,
    invite_token: String,
    bearer: String,
    nonce: String,
    phone: Option<VerifyingKey>,
    admissions: Vec<String>,
    rotations: usize,
    cursors: Vec<u64>,
    settled: bool,
    revoke: bool,
    history_authority: String,
    forbid_history: bool,
    calls: HashMap<String, usize>,
}
impl Peer {
    fn new() -> Self {
        Self {
            key: SigningKey::generate(&mut OsRng),
            invite_token: fresh(),
            bearer: fresh(),
            nonce: fresh(),
            phone: None,
            admissions: Vec::new(),
            rotations: 0,
            cursors: Vec::new(),
            settled: false,
            revoke: false,
            history_authority: authority(),
            forbid_history: false,
            calls: HashMap::new(),
        }
    }
    fn invite(&self, ticket: &str) -> String {
        let device = crypto::device_id_from_public_key(self.key.verifying_key().as_bytes());
        let message = crypto::qr_signing_message_v2(
            "unused.invalid",
            &device,
            &self.invite_token,
            ticket,
            Some("test"),
        );
        let mut url = Url::parse("medousa://pair/2.0").unwrap();
        url.query_pairs_mut().extend_pairs([
            ("a", "unused.invalid"),
            ("d", &device),
            ("k", ticket),
            ("t", &self.invite_token),
            ("p", "test"),
            ("s", &crypto::sign_message(&self.key, &message)),
            (
                "u",
                &crypto::verifying_key_to_b64(&self.key.verifying_key()),
            ),
        ]);
        url.into()
    }
    fn entry(&self, seq: u64, role: &str, text: &str) -> Value {
        json!({"entry_id": format!("ent_{seq:032x}"),"entry_seq":seq,"content_digest":"test","role":role,"content":text,
            "timestamp":Utc::now(),"tool_names":[],"caused_by":null})
    }
    fn ticket(&self) -> Value {
        json!({"turn_id":"turn-1","session_id":SESSION,"mode":"interactive","phase":if self.settled {"done"} else {"streaming"},
            "stream_url":"http://unreachable.invalid/v1/interactive/turn/turn-1/stream","stream_ready":true,"accepted_at_utc":Utc::now(),
            "prompt_preview":"","composer_handoff":false,"started_at":Utc::now(),"updated_at":Utc::now()})
    }
    // No raw request or authorization data may appear in assertion diagnostics.
    fn handle(&mut self, raw: &[u8]) -> Option<String> {
        let (headers, raw_body) = std::str::from_utf8(raw).ok()?.split_once("\r\n\r\n")?;
        let mut first = headers.lines().next()?.split_whitespace();
        let method = first.next()?;
        let path = first.next()?;
        let body = serde_json::from_str::<Value>(raw_body).unwrap_or(Value::Null);
        let uri = path.split('?').next()?;
        *self.calls.entry(uri.to_owned()).or_default() += 1;
        let phone_id = self
            .phone
            .as_ref()
            .map(|k| crypto::device_id_from_public_key(k.as_bytes()))
            .unwrap_or_default();
        let response = if !uri.starts_with("/pair/")
            && !headers
                .lines()
                .any(|l| l == format!("Authorization: Bearer {}", self.bearer))
        {
            return Some("HTTP/1.1 401 Unauthorized\r\n\r\n".into());
        } else {
            match (method, uri) {
                ("POST", "/pair/init")
                    if body["qrToken"] == self.invite_token && body["role"] == "portal" =>
                {
                    self.phone =
                        Some(crypto::parse_verifying_key(body["publicKey"].as_str()?).ok()?);
                    json!({"status":"challenge","serverNonce":self.nonce,"sessionId":"test-pair"})
                }
                ("POST", "/pair/verify") if body["sessionId"] == "test-pair" => {
                    crypto::verify_message(
                        self.phone.as_ref()?,
                        &self.nonce,
                        body["signedNonce"].as_str()?,
                    )
                    .ok()?;
                    json!({"status":"paired","serverSignedNonce":crypto::sign_message(&self.key,body["phoneNonce"].as_str()?),
                    "sessionToken":self.bearer,"pairingId":"test-grant"})
                }
                ("POST", "/pair/session/challenge")
                    if body["phoneId"] == phone_id && body["pairingId"] == "test-grant" =>
                {
                    if self.revoke {
                        return Some("HTTP/1.1 401 Unauthorized\r\n\r\n{\"status\":\"rejected\",\"reason\":\"invalid_pairing\"}".into());
                    }
                    self.nonce = fresh();
                    json!({"status":"challenge","sessionId":"test-refresh","serverNonce":self.nonce})
                }
                ("POST", "/pair/session/refresh") => {
                    let nonce = body["phoneNonce"].as_str()?;
                    let signed = format!(
                        "medousa-session-refresh-v1|test-refresh|test-grant|{phone_id}|{}|{nonce}",
                        self.nonce
                    );
                    crypto::verify_message(
                        self.phone.as_ref()?,
                        &signed,
                        body["signedNonce"].as_str()?,
                    )
                    .ok()?;
                    self.rotations += 1;
                    self.bearer = fresh();
                    let expiry = Utc::now() + Duration::hours(1);
                    let signed = format!(
                        "medousa-session-issued-v1|test-refresh|test-grant|{nonce}|{}|{}",
                        self.bearer,
                        expiry.timestamp()
                    );
                    json!({"status":"refreshed","sessionToken":self.bearer,"sessionExpiresAt":expiry,"serverSignedNonce":crypto::sign_message(&self.key,&signed)})
                }
                ("GET", "/v1/health") => {
                    json!({"status":"ok","worker_id":"test","backend":"test","now_utc":Utc::now(),"runtime":{
                "authority_id":authority(),"product_version":"test","build_revision":"test","contract_revision":DAEMON_API_CONTRACT_REVISION,
                "base_schema_revision":1,"deployment_profile":"test","deployment_target":"test","advertised_capabilities":[]}})
                }
                ("GET", "/v1/sessions") => {
                    json!({"sessions":[{"session_id":SESSION,"display_name":"Wire workshop chat","turns":1,"preview":"","verification_runs":0}]})
                }
                ("GET", "/v1/sessions/wire-chat/history") => {
                    if self.forbid_history {
                        return Some("HTTP/1.1 403 Forbidden\r\n\r\n".into());
                    }
                    let mut rows = vec![self.entry(1, "assistant", "Ready for wire test")];
                    for (i, text) in self.admissions.iter().enumerate() {
                        rows.push(self.entry((i * 2 + 2) as u64, "user", text));
                        if self.settled && i == 0 {
                            rows.push(self.entry(3, "assistant", "hello"));
                        }
                    }
                    json!({"authority_id":self.history_authority,"session_id":SESSION,"turns":rows})
                }
                ("GET", "/v1/sessions/wire-chat/turns") => {
                    let active = if !self.settled && !self.admissions.is_empty() {
                        vec![self.ticket()]
                    } else {
                        vec![]
                    };
                    json!({"session_id":SESSION,"turns":active})
                }
                ("GET", "/v1/turns/turn-1") => self.ticket(),
                ("POST", "/v1/turns")
                    if body["mode"] == "interactive"
                        && body["persist_user_turn"] == true
                        && body["session_id"] == SESSION =>
                {
                    self.admissions.push(body["prompt"].as_str()?.into());
                    if self.admissions.len() > 1 {
                        return None;
                    } // admit, then lose the acknowledgment
                    self.ticket()
                }
                ("GET", "/v1/interactive/turn/turn-1/stream") => {
                    if !headers
                        .lines()
                        .any(|l| l == format!("Accept: {TURN_STREAM_V3_MEDIA_TYPE}"))
                    {
                        return None;
                    }
                    let since: u64 = path.split_once("?since=")?.1.parse().ok()?;
                    self.cursors.push(since);
                    let mut response =
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n".to_owned();
                    let events = [
                        json!({"type":"assistant_text_started","segment_id":"a","model_round":0}),
                        json!({"type":"content_append","segment_id":"a","text":"hel"}),
                        json!({"type":"content_append","segment_id":"a","text":"lo"}),
                        json!({"type":"assistant_text_committed","segment_id":"a"}),
                        json!({"type":"turn_completed","aggregate_text":"hello","outcome":"completed","tool_names":[]}),
                    ];
                    // First stream stops at seq 2. Reopen deliberately replays the boundary.
                    for (i, event) in events.iter().enumerate() {
                        let seq = i as u64 + 1;
                        if seq < since || (since == 0 && seq > 2) {
                            continue;
                        }
                        response += &format!(
                            "data: {}\n\n",
                            json!({"schema_version":3,"turn_id":"turn-1","seq":seq,"emitted_at_utc":Utc::now(),"event":event})
                        );
                    }
                    if since > 0 {
                        self.settled = true;
                    }
                    return Some(response);
                }
                _ => return Some("HTTP/1.1 404 Not Found\r\n\r\n".into()),
            }
        };
        Some(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{response}"
        ))
    }
}

struct Workshop {
    _runtime: Runtime,
    state: Arc<Mutex<Peer>>,
    invite: String,
}
impl Workshop {
    fn start() -> Self {
        let runtime = Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(Peer::new()));
        let peer = state.clone();
        let invite = runtime.block_on(async {
            let endpoint = Endpoint::builder(presets::Minimal)
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")
                .unwrap()
                .alpns(vec![medousa_sdk_iroh::ALPN.to_vec()])
                .bind()
                .await
                .unwrap();
            let addr = EndpointAddr::new(endpoint.id()).with_ip_addr(endpoint.bound_sockets()[0]);
            let invite = peer
                .lock()
                .unwrap()
                .invite(&EndpointTicket::new(addr).to_string());
            tokio::spawn(async move {
                while let Some(incoming) = endpoint.accept().await {
                    let peer = peer.clone();
                    tokio::spawn(async move {
                        let Ok(connection) = incoming.await else {
                            return;
                        };
                        while let Ok((mut send, mut recv)) = connection.accept_bi().await {
                            if let Ok(bytes) = recv.read_to_end(16384).await {
                                let response = peer.lock().unwrap().handle(&bytes);
                                if let Some(response) = response {
                                    let _ = send.write_all(response.as_bytes()).await;
                                }
                                let _ = send.finish();
                            }
                        }
                    });
                }
            });
            invite
        });
        Self {
            _runtime: runtime,
            state,
            invite,
        }
    }
}
#[derive(Clone, Default)]
struct TestSecrets(Arc<Mutex<HashMap<String, Vec<u8>>>>);
impl Secrets for TestSecrets {
    fn read(&self, item: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(item).cloned())
    }
    fn write(&self, item: &str, value: &[u8]) -> Result<()> {
        self.0.lock().unwrap().insert(item.into(), value.into());
        Ok(())
    }
}

#[test]
fn authorized_iroh_chat_and_uncertain_relaunch() {
    let secrets = TestSecrets::default();
    exercise(|| Box::new(secrets.clone()));
}

#[cfg(target_os = "ios")]
#[test]
fn authorized_iroh_chat_with_keychain() {
    exercise(|| Box::new(medousa_fixture_chat::live::Keychain));
}

fn exercise(vault: impl Fn() -> Box<dyn Secrets>) {
    let workshop = Workshop::start();
    let dir = tempfile::tempdir().unwrap();
    let (_tx, rx) = watch::channel(0);
    let launch = || {
        Chat::open(
            Store(dir.path().into()),
            Live::new(vault(), Store(dir.path().into()), rx.clone()).unwrap(),
        )
        .unwrap()
    };
    let mut chat = launch();
    chat.client
        .set_invite(workshop.invite.replace("p=test", "p=changed"));
    chat.pair();
    assert_eq!(chat.tick(), Err(ChatError::InvalidInvite));
    assert!(workshop.state.lock().unwrap().calls.is_empty());
    chat.client.set_invite(workshop.invite.clone());
    chat.tick().unwrap();
    // Force a definite 401, requiring possession of the paired key for rotation.
    workshop.state.lock().unwrap().bearer = fresh();
    chat.tick().unwrap();
    assert_eq!(chat.state, State::Online);
    workshop.state.lock().unwrap().forbid_history = true;
    assert_eq!(chat.select(SESSION), Err(ChatError::Forbidden));
    assert!(chat.selected().is_none());
    workshop.state.lock().unwrap().forbid_history = false;
    workshop.state.lock().unwrap().history_authority = format!("auth_{}", "b".repeat(64));
    assert_eq!(chat.select(SESSION), Err(ChatError::IdentityChanged));
    assert!(chat.selected().is_none());
    workshop.state.lock().unwrap().history_authority = authority();
    chat.select(SESSION).unwrap();
    chat.send("one accepted send".into()).unwrap();
    let mut intent = chat.pending().unwrap().intent.clone();
    assert_eq!(chat.client.send(&intent).unwrap().turn_id, "turn-1");
    intent.text.push('?');
    assert_eq!(chat.client.send(&intent), Err(ChatError::InvalidInput));
    intent.id = Uuid::new_v4();
    assert_eq!(chat.client.send(&intent), Err(ChatError::Busy));
    chat.tick().unwrap();
    chat.tick().unwrap();
    assert_eq!(chat.pending().unwrap().preview(), "hel");
    chat.suspend().unwrap();
    chat.resume();
    chat.tick().unwrap();
    for _ in 0..4 {
        chat.tick().unwrap();
    }
    assert!(chat.pending().is_none());
    assert_eq!(
        chat.history
            .iter()
            .filter(|e| e.turn.content == "hello")
            .count(),
        1
    );
    chat.send("lose the acknowledgment".into()).unwrap();
    assert_eq!(chat.error, Some(ChatError::DeliveryUnknown));
    drop(chat);
    let mut chat = launch();
    chat.tick().unwrap();
    assert_eq!(chat.error, Some(ChatError::DeliveryUnknown));
    assert!(!chat.can_send());
    assert!(chat.reviewed);
    let intent = chat.pending().unwrap().intent.clone();
    assert_eq!(chat.client.send(&intent), Err(ChatError::DeliveryUnknown));
    let mut state = workshop.state.lock().unwrap();
    assert_eq!(state.rotations, 1);
    assert_eq!(state.admissions.len(), 2);
    assert_eq!(state.cursors, [0, 2]);
    state.revoke = true;
    state.bearer = fresh();
    drop(state);
    chat.reconnect();
    assert_eq!(chat.tick(), Err(ChatError::AuthRequired));
    // Remove the only listening workshop, including its pooled QUIC connection.
    // No alternative origin is available.
    drop(workshop);
    chat.reconnect();
    let error = chat.tick().unwrap_err();
    assert_eq!(error, ChatError::Offline);
    chat.fail(error);
    assert_eq!(chat.state, State::Offline);
}

#[test]
fn cold_resume_finds_terminal_ticket_when_history_has_no_execution_coordinates() {
    let workshop = Workshop::start();
    let secrets = TestSecrets::default();
    let dir = tempfile::tempdir().unwrap();
    let journal = Store(dir.path().into());
    let (_tx, rx) = watch::channel(0);
    let open = || {
        Chat::open(
            journal.clone(),
            Live::new(Box::new(secrets.clone()), journal.clone(), rx.clone()).unwrap(),
        )
        .unwrap()
    };
    let mut chat = open();
    chat.client.set_invite(workshop.invite.clone());
    chat.pair();
    chat.live_tick().unwrap();
    chat.live_tick().unwrap();
    chat.select(SESSION).unwrap();
    chat.send("Finish away".into()).unwrap();
    chat.suspend().unwrap();
    drop(chat);
    workshop.state.lock().unwrap().settled = true;
    let mut chat = open();
    chat.live_tick().unwrap();
    assert_eq!(chat.selected().unwrap().session_id.as_str(), SESSION);
    assert!(chat.pending().is_none());
    assert_eq!(
        chat.history
            .iter()
            .filter(|e| e.turn.content == "hello")
            .count(),
        1
    );
    let peer = workshop.state.lock().unwrap();
    assert_eq!(peer.admissions.len(), 1);
    assert_eq!(peer.calls.get("/v1/turns/turn-1"), Some(&1));
}
