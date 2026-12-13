//! Session-scoped signals and approved, signed provider deliveries. All writes
//! share the subscription ledger lock; no webhook body can become a Forge fact.
use super::*;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

pub(super) static BUS: OnceLock<Automation> = OnceLock::new();
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Source {
    pub id: String,
    pub kind: Kind,
    pub subject: String,
    pub revision: u64,
    pub approved_until: Option<DateTime<Utc>>,
    pub reusable: bool,
    pub credential: Credential,
}
impl Source {
    pub fn active(&self, host: &Automation) -> Result<()> {
        ensure!(
            self.approved_until.is_some_and(|t| t > Utc::now()),
            "source not approved"
        );
        host.current(&self.credential)
    }
    fn verify(&self, key: &[u8], raw: &[u8], signature: &str) -> Result<(String, Value)> {
        ensure!(
            key.len() >= 32 && raw.len() <= 256 * 1024,
            "invalid delivery"
        );
        let mut mac = Hmac::<Sha256>::new_from_slice(key)?;
        mac.update(raw);
        let hex = signature
            .strip_prefix("sha256=")
            .context("missing signature")?;
        ensure!(hex.len() == 64 && hex.is_ascii(), "invalid signature");
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)?;
        }
        mac.verify_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("signature mismatch"))?;
        let body: Value = serde_json::from_slice(raw)?;
        let (delivery, fact) = match self.kind {
            Kind::GithubCi => {
                let run = &body["workflow_run"];
                ensure!(
                    body["repository"]["full_name"] == self.subject
                        && body["action"] == "completed"
                        && run["status"] == "completed"
                        && run["conclusion"].is_string(),
                    "unexpected workflow"
                );
                let id = run["id"].as_u64().context("missing run id")?;
                let attempt = run["run_attempt"].as_u64().context("missing attempt")?;
                (
                    format!("{id}:{attempt}"),
                    json!({"repository":self.subject,"run_id":id,"attempt":attempt,"conclusion":run["conclusion"],"head_sha":run["head_sha"],"workflow":run["name"]}),
                )
            }
            Kind::Webhook => {
                ensure!(
                    body["topic"] == self.subject && body["data"].is_object(),
                    "unexpected topic"
                );
                let id = body["id"].as_str().context("missing delivery id")?;
                ensure!(!id.is_empty() && id.len() <= 128, "invalid delivery id");
                (id.to_string(), body)
            }
            _ => anyhow::bail!("not an external source"),
        };
        ensure!(serde_json::to_vec(&fact)?.len() <= 8192, "fact too large");
        Ok((delivery, fact))
    }
}
impl Kind {
    pub(super) fn signal(self) -> bool {
        matches!(
            self,
            Self::TurnEnded | Self::AfterToolLoop | Self::GithubCi | Self::Webhook
        )
    }
}
impl Ledger {
    fn record(&mut self, kind: Kind, subject: &str, key: &str, payload: Value) -> Result<String> {
        let id = format!(
            "signal:{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &self.workshop,
                &self.work_id,
                kind,
                subject,
                key
            ))?)
        );
        let fact = json!({"source":subject,"payload":payload});
        if let Some(prior) = self.signals.iter().find(|e| e.id == id) {
            ensure!(prior.fact == fact, "conflicting delivery");
            return Ok(id);
        }
        ensure!(self.signals.len() < 256, "signal journal full");
        self.signals.push(Event {
            id: id.clone(),
            seq: self.signals.len() as u64 + 1,
            kind,
            at: Utc::now(),
            causation: key.into(),
            fact,
        });
        Ok(id)
    }
    pub(super) fn deliver(
        &mut self,
        host: &Automation,
        id: &str,
        key: &[u8],
        raw: &[u8],
        signature: &str,
    ) -> Result<String> {
        let source = self
            .sources
            .iter()
            .find(|s| s.id == id)
            .context("unknown source")?;
        source.active(host)?;
        let (delivery, payload) = source.verify(key, raw, signature)?;
        self.record(source.kind, id, &delivery, payload)
    }
}
impl Automation {
    pub(super) fn signal(
        &self,
        key: &str,
        action: impl FnOnce(&mut Ledger) -> Result<()>,
    ) -> Result<()> {
        WorkId::parse_storage(key).map_err(anyhow::Error::msg)?;
        let root = self.forge.store().store_root();
        let path = StorePath::parse(&format!("{DIR}/{key}.json"))?;
        let lock = root.open_lock_file(&StorePath::parse(&format!("{DIR}/{key}.lock"))?)?;
        fs2::FileExt::lock_exclusive(&lock)?;
        let mut l: Ledger =
            serde_json::from_slice(&root.read_limited(&path, MAX_STORE_PAYLOAD_BYTES as u64)?)?;
        l.validate()?;
        ensure!(
            l.owner == (self.owner)()
                && l.workshop == authority()?
                && l.work_id.storage_key() == key,
            "scope changed"
        );
        let n = l.signals.len();
        action(&mut l)?;
        if n != l.signals.len() {
            let bytes = serde_json::to_vec(&l)?;
            ensure!(bytes.len() < MAX_STORE_PAYLOAD_BYTES - 65536, "ledger full");
            self.forge.store().transaction().replace_snapshot(
                &path,
                &bytes,
                DurabilityLevel::Synced,
            )?;
        }
        Ok(())
    }
    pub(super) async fn emit(
        &self,
        kind: Kind,
        session: String,
        turn: String,
        ok: bool,
    ) -> Result<()> {
        self.io(move |host| {
            let root = host.forge.store().store_root();
            let dir = StorePath::parse(DIR)?;
            if !root.is_dir(&dir)? {
                return Ok(());
            }
            for file in root.list_directory_utf8(&dir)? {
                let Some(key) = file.name.strip_suffix(".json") else {
                    continue;
                };
                if let Err(e) = host.signal(key, |l| {
                    if l.subscriptions.iter().any(|s| {
                        s.kind == kind
                            && s.source.as_deref() == Some(&session)
                            && s.enabled
                            && s.expires_at.is_some_and(|t| t > Utc::now())
                            && host.current(&s.credential).is_ok()
                    }) {
                        l.record(
                            kind,
                            &session,
                            &turn,
                            json!({"session_id":session,"turn_id":turn,"ok":ok}),
                        )?;
                    }
                    Ok(())
                }) {
                    tracing::warn!(error=%e,"event ledger rejected turn signal")
                }
            }
            Ok(())
        })
        .await
    }
}
pub(crate) async fn publish_turn(session: &str, turn: &str, after_loop: bool, ok: bool) {
    if let Some(host) = BUS.get()
        && let Err(e) = host
            .emit(
                if after_loop {
                    Kind::AfterToolLoop
                } else {
                    Kind::TurnEnded
                },
                session.into(),
                turn.into(),
                ok,
            )
            .await
    {
        tracing::warn!(error=%e,"turn automation unavailable")
    }
}
// Native relay forwards the unmodified provider bytes and signature. The
// provider never receives a daemon credential. Keys are distinct per source.
pub(crate) async fn ingress(
    State(state): State<GraphemeApiState>,
    axum::extract::Path((work, id)): axum::extract::Path<(String, String)>,
    headers: axum::http::HeaderMap,
    raw: axum::body::Bytes,
) -> StatusCode {
    let Some(signature) = headers
        .get("x-hub-signature-256")
        .and_then(|s| s.to_str().ok())
        .map(str::to_owned)
    else {
        return StatusCode::UNAUTHORIZED;
    };
    let result = state
        .automation
        .io(move |host| {
            ensure!(
                id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid source"
            );
            let key = zeroize::Zeroizing::new(std::env::var(format!("MEDOUSA_HOOK_{id}"))?);
            let key_path = WorkId::parse_storage(&work)
                .map_err(anyhow::Error::msg)?
                .storage_key();
            host.signal(&key_path, |l| {
                l.deliver(&host, &id, key.as_bytes(), &raw, &signature)
                    .map(|_| ())
            })
        })
        .await;
    if result.is_ok() {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::FORBIDDEN
    }
}
