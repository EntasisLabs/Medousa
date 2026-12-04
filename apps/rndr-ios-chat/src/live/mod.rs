//! Single-workshop, ticket-only client. The UI actor serializes grant rotation,
//! admission and receipt persistence. Its Tokio runtime keeps the Iroh endpoint alive.
#[cfg(target_os = "ios")]
mod keychain;
mod pairing;
#[cfg(target_os = "ios")]
pub use keychain::Keychain;

use crate::client::*;
use futures_util::{Stream, StreamExt, stream};
use medousa_sdk::{SdkError, streaming::SseLineStream};
use medousa_sdk_iroh::{IrohHttpResponse, iroh_http_request};
use medousa_types::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{future::Future, pin::Pin};
use tokio::{runtime::Runtime, sync::watch};
use url::Url;

pub trait Secrets: Send {
    fn read(&self, account: &str) -> Result<Option<Vec<u8>>>;
    fn write(&self, account: &str, value: &[u8]) -> Result<()>;
}

#[derive(Serialize, Deserialize)]
struct Grant {
    ticket: String,
    public_key: String,
    phone_id: String,
    device: String,
    label: String,
    pairing_id: String,
    bearer: String,
    expires: Option<String>,
    authority: Option<AuthorityId>,
}
impl Grant {
    fn persist(&self, secrets: &dyn Secrets) -> Result<()> {
        secrets.write(
            "workshop",
            &serde_json::to_vec(self).map_err(|_| ChatError::Storage)?,
        )
    }
    fn ready(&self) -> Result<Ready> {
        Ok(Ready {
            workshop_id: format!("paired-{}", self.device),
            workshop_device_id: self.device.clone(),
            phone_id: self.phone_id.clone(),
            pairing_id: self.pairing_id.clone(),
            label: self.label.clone(),
            authority_id: self.authority.clone().ok_or(ChatError::Incompatible)?,
        })
    }
    fn check(&self, chat: &SessionRef) -> Result<()> {
        if Some(&chat.authority_id) != self.authority.as_ref() {
            return Err(ChatError::IdentityChanged);
        }
        Ok(())
    }
    async fn open(
        &mut self,
        secrets: &dyn Secrets,
        path: &str,
        body: Option<Value>,
        accept: &str,
    ) -> Result<IrohHttpResponse> {
        if self
            .expires
            .as_deref()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .is_some_and(|ts| ts <= chrono::Utc::now() + chrono::Duration::minutes(5))
        {
            pairing::refresh(self, secrets).await?;
        }
        let attempt = request(
            &self.ticket,
            path,
            Some(&self.bearer),
            body.as_ref(),
            accept,
        )
        .await;
        if matches!(attempt, Err(ChatError::AuthRequired)) {
            pairing::refresh(self, secrets).await?;
            return request(
                &self.ticket,
                path,
                Some(&self.bearer),
                body.as_ref(),
                accept,
            )
            .await;
        }
        attempt
    }
    async fn get<T: DeserializeOwned>(&mut self, secrets: &dyn Secrets, path: &str) -> Result<T> {
        decode(self.open(secrets, path, None, "application/json").await?).await
    }
    async fn health(&mut self, store: &dyn Secrets) -> Result<Ready> {
        let health: HealthResponse = self.get(store, "/v1/health").await?;
        let runtime = health.runtime;
        if runtime.contract_revision != DAEMON_API_CONTRACT_REVISION
            || runtime.base_schema_revision == 0
        {
            return Err(ChatError::Incompatible);
        }
        if self
            .authority
            .as_ref()
            .is_some_and(|a| *a != runtime.authority_id)
        {
            return Err(ChatError::IdentityChanged);
        }
        if self.authority.is_none() {
            self.authority = Some(runtime.authority_id);
            self.persist(store)?;
        }
        self.ready()
    }
}

async fn request(
    ticket: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<&Value>,
    accept: &str,
) -> Result<IrohHttpResponse> {
    // Only local path constructors reach this function. No HTTP client, LAN probe or origin resolution.
    let auth = bearer.map(|b| format!("Bearer {b}"));
    let mut headers = vec![("Accept", accept)];
    if let Some(value) = &auth {
        headers.push(("Authorization", value));
    }
    let method = if body.is_some() {
        headers.push(("Content-Type", "application/json"));
        "POST"
    } else {
        "GET"
    };
    let bytes = body
        .map(serde_json::to_vec)
        .transpose()
        .map_err(|_| ChatError::InvalidInput)?;
    let diagnostics = std::env::var("MEDOUSA_CHAT_DIAGNOSTICS").as_deref() == Ok("1");
    let operation = match path.split('?').next().unwrap_or("") {
        "/pair/status" => "pair-status",
        "/pair/init" => "pair-init",
        "/pair/verify" => "pair-verify",
        "/pair/session/challenge" => "refresh-challenge",
        "/pair/session/refresh" => "refresh",
        "/v1/health" => "health",
        "/v1/sessions" => "list",
        "/v1/turns" => "send",
        p if p.ends_with("/stream") => "stream",
        p if p.ends_with("/history") => "history",
        p if p.ends_with("/turns") => "active",
        _ => "ticket",
    };
    if diagnostics {
        eprintln!("RNDR chat attempt route=iroh operation={operation}");
    }
    let response = iroh_http_request(ticket, method, path, &headers, bytes.as_deref()).await;
    if diagnostics && let Some(last) = medousa_sdk_iroh::transport_diagnostics().last() {
        eprintln!(
            "RNDR chat route=iroh operation={operation} seq={} phase={} outcome={} path={}",
            last.sequence,
            last.phase,
            last.outcome,
            last.path.unwrap_or("unknown")
        );
    }
    let resp = response.map_err(|_| {
        if path == "/v1/turns" {
            ChatError::DeliveryUnknown
        } else {
            ChatError::Offline
        }
    })?;
    match resp.status {
        200..=299 => Ok(resp),
        401 if path.starts_with("/pair/session/") => Ok(resp), // typed ceremony rejection
        401 => Err(ChatError::AuthRequired),
        403 => Err(ChatError::Forbidden),
        404 => Err(ChatError::Missing),
        409 | 429 => Err(ChatError::Busy),
        400 if matches!(path, "/pair/init" | "/pair/verify") => Err(ChatError::InvalidInvite),
        400 | 422 => Err(ChatError::InvalidInput),
        _ if path == "/v1/turns" => Err(ChatError::DeliveryUnknown),
        s => Err(ChatError::Server(s)),
    }
}
async fn decode<T: DeserializeOwned>(mut response: IrohHttpResponse) -> Result<T> {
    let mut data = Vec::new();
    while let Some(part) = response
        .body
        .read_chunk()
        .await
        .map_err(|_| ChatError::Offline)?
    {
        if data.len() + part.len() > 16 * 1024 * 1024 {
            return Err(ChatError::Incompatible);
        }
        data.extend(part);
    }
    serde_json::from_slice(&data).map_err(|_| ChatError::Incompatible)
}
async fn json_request<T: DeserializeOwned>(
    ticket: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Result<T> {
    decode(request(ticket, path, bearer, body.as_ref(), "application/json").await?).await
}

fn page_path(base: String, limit: usize, cursor: Option<&str>) -> String {
    let mut query = vec![("limit", limit.to_string())];
    if let Some(cursor) = cursor {
        query.push(("cursor", cursor.into()));
    }
    medousa_sdk::path_with_query(&base, &query)
}
fn session_path(chat: &SessionRef, suffix: &str) -> String {
    let id = url::form_urlencoded::byte_serialize(chat.session_id.as_str().as_bytes())
        .collect::<String>();
    format!("/v1/sessions/{id}/{suffix}")
}
fn stream_path(turn: &str) -> Result<String> {
    if turn.is_empty()
        || !turn
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(ChatError::Incompatible);
    }
    Ok(format!("/v1/interactive/turn/{turn}/stream"))
}
fn check_ticket(turn: &str, locator: &str) -> Result<()> {
    let expected = stream_path(turn)?;
    if locator == expected
        || Url::parse(locator).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.path() == expected
                && url.query().is_none()
                && url.fragment().is_none()
        })
    {
        Ok(())
    } else {
        Err(ChatError::Incompatible)
    }
}

struct Execution {
    rt: &'static Runtime,
    interrupt: watch::Receiver<u64>,
}
impl Execution {
    fn wait<T>(
        &mut self,
        future: impl Future<Output = Result<T>>,
        cancelled: ChatError,
    ) -> Result<T> {
        let mut interrupt = self.interrupt.clone();
        self.rt.block_on(async {
            tokio::select! { biased;
                _ = interrupt.changed() => Err(cancelled),
                result = future => result,
            }
        })
    }
}

type Lines = Pin<Box<dyn Stream<Item = std::result::Result<String, SdkError>> + Send>>;
pub struct Live {
    io: Execution,
    store: Box<dyn Secrets>,
    journal: crate::store::Store,
    grant: Option<Grant>,
    invite: Option<String>,
    lines: Option<(String, Lines)>,
    recovered_cursor: Option<(String, u64)>,
}
impl Live {
    pub fn new(
        store: Box<dyn Secrets>,
        journal: crate::store::Store,
        interrupt: watch::Receiver<u64>,
    ) -> Result<Self> {
        // The SDK pools endpoints process-wide. Their owning reactor must have
        // the same lifetime, including when the app recreates its controller.
        static RUNTIME: std::sync::OnceLock<std::io::Result<Runtime>> = std::sync::OnceLock::new();
        let rt = RUNTIME
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
            })
            .as_ref()
            .map_err(|_| ChatError::Offline)?;
        Ok(Self {
            io: Execution { rt, interrupt },
            store,
            journal,
            grant: None,
            invite: None,
            lines: None,
            recovered_cursor: None,
        })
    }
    pub fn set_invite(&mut self, invite: String) {
        self.invite = Some(invite);
    }
    pub fn load_grant(&mut self) -> Result<bool> {
        if self.grant.is_none() {
            self.grant = self
                .store
                .read("workshop")?
                .map(|v| serde_json::from_slice(&v))
                .transpose()
                .map_err(|_| ChatError::Storage)?;
        }
        Ok(self.grant.is_some())
    }
    fn history_page(
        &mut self,
        chat: &SessionRef,
        cursor: Option<&str>,
    ) -> Result<SessionHistoryResponse> {
        let grant = self.grant.as_mut().ok_or(ChatError::AuthRequired)?;
        grant.check(chat)?;
        let path = page_path(session_path(chat, "history"), 24, cursor);
        let history: SessionHistoryResponse = self
            .io
            .wait(grant.get(&*self.store, &path), ChatError::Offline)?;
        if history.authority_id != chat.authority_id
            || history.session_id != chat.session_id.as_str()
        {
            return Err(ChatError::IdentityChanged);
        }
        Ok(history)
    }
    fn active(&mut self, chat: &SessionRef) -> Result<Vec<TurnTicketRecord>> {
        let grant = self.grant.as_mut().ok_or(ChatError::AuthRequired)?;
        grant.check(chat)?;
        let path = session_path(chat, "turns?active=true");
        let list: SessionActiveTurnsResponse = self
            .io
            .wait(grant.get(&*self.store, &path), ChatError::Offline)?;
        if list.session_id != chat.session_id.as_str()
            || list.turns.iter().any(|t| t.session_id != list.session_id)
        {
            return Err(ChatError::IdentityChanged);
        }
        for t in &list.turns {
            check_ticket(&t.turn_id, &t.stream_url)?;
        }
        Ok(list.turns)
    }
}
#[derive(Serialize, Deserialize)]
struct Dispatch {
    digest: String,
    result: Result<Accepted>,
}
impl Dispatch {
    fn result(&self, digest: &str) -> Result<Accepted> {
        if self.digest != digest {
            return Err(ChatError::InvalidInput);
        }
        self.result.clone()
    }
}
impl Live {
    fn intent_key(&self, intent: &Intent) -> Result<(String, String)> {
        use sha2::{Digest, Sha256};
        let grant = self.grant.as_ref().ok_or(ChatError::AuthRequired)?;
        grant.check(&intent.chat)?;
        let scope = Sha256::digest(
            serde_json::to_vec(&(&grant.device, &grant.pairing_id, &intent.chat.authority_id))
                .map_err(|_| ChatError::Storage)?,
        );
        let digest = Sha256::digest(
            serde_json::to_vec(&(&intent.chat, &intent.text)).map_err(|_| ChatError::Storage)?,
        );
        Ok((
            format!("intent-{scope:x}-{}.json", intent.id),
            format!("{digest:x}"),
        ))
    }
    fn admit(&mut self, intent: &Intent) -> Result<Accepted> {
        let grant = self.grant.as_mut().ok_or(ChatError::AuthRequired)?;
        grant.check(&intent.chat)?;
        if intent.text.trim().is_empty() {
            return Err(ChatError::InvalidInput);
        }
        let body = json!({"session_id": intent.chat.session_id,"mode":"interactive","prompt":intent.text,"persist_user_turn":true});
        let ticket: TurnTicketResponse = self.io.wait(
            async {
                let response = grant
                    .open(&*self.store, "/v1/turns", Some(body), "application/json")
                    .await?;
                decode(response)
                    .await
                    .map_err(|_| ChatError::DeliveryUnknown)
            },
            ChatError::DeliveryUnknown,
        )?;
        if ticket.session_id != intent.chat.session_id.as_str()
            || ticket.mode != TurnTicketMode::Interactive
            || check_ticket(&ticket.turn_id, &ticket.stream_url).is_err()
        {
            return Err(ChatError::DeliveryUnknown);
        }
        Ok(Accepted {
            chat: intent.chat.clone(),
            intent_id: intent.id,
            turn_id: ticket.turn_id,
            stream_ready: ticket.stream_ready,
        })
    }
}
impl ChatClient for Live {
    fn pair(&mut self) -> Result<Ready> {
        if let Some(link) = self.invite.take() {
            let grant = self
                .io
                .wait(pairing::pair(&link, &*self.store), ChatError::Offline)?;
            grant.persist(&*self.store)?;
            self.grant = Some(grant);
        }
        self.load_grant()?;
        let grant = self.grant.as_mut().ok_or(ChatError::InvalidInvite)?;
        self.io.wait(grant.health(&*self.store), ChatError::Offline)
    }
    fn connect(&mut self, pin: &Ready) -> Result<Ready> {
        self.lines = None;
        self.load_grant()?;
        let grant = self.grant.as_mut().ok_or(ChatError::AuthRequired)?;
        if &grant.ready()? != pin {
            return Err(ChatError::IdentityChanged);
        }
        self.io.wait(
            async {
                medousa_sdk_iroh::notify_network_change().await;
                grant.health(&*self.store).await
            },
            ChatError::Offline,
        )
    }
    fn list(&mut self, cursor: Option<&str>) -> Result<SessionHistoryListResponse> {
        let grant = self.grant.as_mut().ok_or(ChatError::AuthRequired)?;
        self.io.wait(
            grant.get(&*self.store, &page_path("/v1/sessions".into(), 50, cursor)),
            ChatError::Offline,
        )
    }
    fn history(
        &mut self,
        chat: &SessionRef,
        cursor: Option<&str>,
    ) -> Result<SessionHistoryResponse> {
        self.history_page(chat, cursor)
    }
    fn send(&mut self, intent: &Intent) -> Result<Accepted> {
        let (name, digest) = self.intent_key(intent)?;
        if let Some(record) = self.journal.load::<Option<Dispatch>>(&name)? {
            return record.result(&digest);
        }
        let pin = self
            .grant
            .as_ref()
            .ok_or(ChatError::AuthRequired)?
            .ready()?;
        crate::chat::check_dispatch(&self.journal, &pin, intent)?;
        self.journal.save(
            &name,
            &Dispatch {
                digest: digest.clone(),
                result: Err(ChatError::DeliveryUnknown),
            },
        )?;
        let result = self.admit(intent);
        self.journal
            .save(
                &name,
                &Dispatch {
                    digest,
                    result: result.clone(),
                },
            )
            .map_err(|_| ChatError::DeliveryUnknown)?;
        result
    }
    fn receipt(&self, intent: &Intent) -> Result<Option<Accepted>> {
        let (name, digest) = self.intent_key(intent)?;
        match self.journal.load::<Option<Dispatch>>(&name)? {
            Some(record) => match record.result(&digest) {
                Ok(receipt) => Ok(Some(receipt)),
                Err(ChatError::InvalidInput) => Err(ChatError::InvalidInput),
                Err(_) => Ok(None),
            },
            None => Ok(None),
        }
    }
    fn follow(
        &mut self,
        chat: &SessionRef,
        turn: &str,
        after: u64,
    ) -> Result<Option<TurnStreamEnvelopeV3>> {
        let grant = self.grant.as_mut().ok_or(ChatError::AuthRequired)?;
        grant.check(chat)?;
        if self.lines.as_ref().is_none_or(|(id, _)| id != turn) {
            let path = format!("{}?since={after}", stream_path(turn)?);
            let response = self.io.wait(
                grant.open(
                    &*self.store,
                    &path,
                    None,
                    turn_stream::TURN_STREAM_V3_MEDIA_TYPE,
                ),
                ChatError::Offline,
            )?;
            if !response.headers.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("content-type") && v.starts_with("text/event-stream")
            }) {
                return Err(ChatError::Incompatible);
            }
            let chunks = stream::try_unfold(response.body, |mut body| async move {
                Ok(body
                    .read_chunk()
                    .await
                    .map_err(|_| SdkError::Transport("stream closed".into()))?
                    .map(|bytes| (bytes::Bytes::from(bytes), body)))
            });
            self.lines = Some((turn.into(), Box::pin(SseLineStream::new(Box::pin(chunks)))));
        }
        let (_, lines) = self.lines.as_mut().unwrap();
        let result = self.io.wait(
            async {
                // Keep the same byte stream and parser between polls. Yield to queued
                // edits and lifecycle commands while the workshop is thinking.
                let Ok(next) =
                    tokio::time::timeout(std::time::Duration::from_millis(100), lines.next()).await
                else {
                    return Ok(None);
                };
                let line = next
                    .ok_or(ChatError::Missing)?
                    .map_err(|_| ChatError::Offline)?;
                let event: TurnStreamEnvelopeV3 = medousa_sdk::streaming::decode_sse_json(&line)
                    .map_err(|_| ChatError::Incompatible)?;
                event.validate().map_err(|_| ChatError::Incompatible)?;
                if event.turn_id != turn {
                    return Err(ChatError::Incompatible);
                }
                Ok(Some(event))
            },
            ChatError::Offline,
        );
        if result.is_err()
            || result.as_ref().is_ok_and(|v| {
                v.as_ref()
                    .is_some_and(|e| matches!(e.event, TurnStreamEventV3::TurnCompleted { .. }))
            })
        {
            self.lines = None;
        }
        result
    }
    fn terminal(
        &mut self,
        chat: &SessionRef,
        turn: &str,
    ) -> Result<Option<TurnCompletionOutcomeV3>> {
        stream_path(turn)?;
        let grant = self.grant.as_mut().ok_or(ChatError::AuthRequired)?;
        grant.check(chat)?;
        let path = format!("/v1/turns/{turn}");
        let ticket: TurnTicketRecord = match self
            .io
            .wait(grant.get(&*self.store, &path), ChatError::Offline)
        {
            Err(ChatError::Missing) => return Ok(None),
            result => result?,
        };
        if ticket.session_id != chat.session_id.as_str()
            || ticket.turn_id != turn
            || ticket.mode != TurnTicketMode::Interactive
        {
            return Err(ChatError::IdentityChanged);
        }
        Ok(match ticket.phase {
            TurnTicketPhase::Done => Some(TurnCompletionOutcomeV3::Completed),
            TurnTicketPhase::Error => Some(TurnCompletionOutcomeV3::Failed),
            TurnTicketPhase::Cancelled => Some(TurnCompletionOutcomeV3::Cancelled),
            _ => None,
        })
    }
    fn suspend(&mut self) -> Result<()> {
        self.lines = None;
        self.io.interrupt.borrow_and_update();
        Ok(())
    }
    fn recover(&mut self, chat: &SessionRef) -> Result<Recovery> {
        let mut before = self.active(chat)?;
        let ids = |turns: &[TurnTicketRecord]| {
            turns
                .iter()
                .map(|t| (t.turn_id.clone(), t.phase))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        for _ in 0..3 {
            let history = self.history_page(chat, None)?;
            let active = self.active(chat)?;
            if ids(&before) == ids(&active) {
                return Ok(Recovery { history, active });
            }
            before = active;
        }
        Err(ChatError::Busy)
    }
}

impl crate::chat::Chat<Live> {
    /// At most one automatic reconnect at a given stream checkpoint.
    pub fn live_tick(&mut self) -> Result<()> {
        let following = self.state == crate::chat::State::Online && self.error.is_none();
        match self.tick() {
            Err(err @ (ChatError::Offline | ChatError::Missing)) if following => {
                let Some((id, seq)) = self.pending().and_then(|p| Some((p.turn.clone()?, p.seq)))
                else {
                    return Err(err);
                };
                let checkpoint = (id, seq);
                if self.client.recovered_cursor.as_ref() == Some(&checkpoint) {
                    return Err(err);
                }
                self.client.recovered_cursor = Some(checkpoint);
                self.reconnect();
                self.tick()
            }
            result => result,
        }
    }
}
