//! Owner-approved file exchange. No byte payloads enter tool receipts.
use super::*;
use crate::store_root::{StorePath, StoreRoot};

use sha2::{Digest, Sha256};
use stasis::domain::runtime::{blob_descriptor::BlobDescriptor, provenance::ContentDigest};
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const LIMIT: u64 = 512 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const HELPER: &str = include_str!("transfer_remote.py");

pub use medousa_types::ssh_transfer::{Direction, FileGrant, TransferInput, TransferQuery};
use medousa_types::ssh_transfer::{PathKind, PathRule, RuleDirection, TransferFile};

fn validate_path(path: &str) -> Result<()> {
    StorePath::parse(
        path.strip_prefix('/')
            .ok_or_else(|| anyhow::anyhow!("absolute path required"))?,
    )?;
    Ok(())
}
fn validate_request(file: &TransferFile) -> Result<()> {
    validate_path(&file.local_path)?;
    validate_path(&file.remote_path)?;
    match (file.size_bytes, &file.sha256) {
        (None, None) => Ok(()),
        (Some(size), Some(hash)) => validate_metadata(size, hash),
        _ => bail!("size_bytes and sha256 must be supplied together"),
    }
}
fn validate_metadata(size: u64, hash: &str) -> Result<()> {
    if size > LIMIT
        || hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        bail!("invalid transfer size or lowercase SHA-256");
    }
    Ok(())
}
fn matches_path(rule: &PathRule, path: &str) -> bool {
    match rule.kind {
        PathKind::Exact => rule.path == path,
        PathKind::Directory => {
            rule.path == "/"
                || path
                    .strip_prefix(&rule.path)
                    .is_some_and(|rest| rest.starts_with('/'))
        }
    }
}
fn allowed(policy: &TransferPolicy, file: &TransferFile) -> bool {
    match policy {
        TransferPolicy::Off => false,
        TransferPolicy::Full => true,
        TransferPolicy::Restricted {
            rules,
            legacy_grants,
        } => {
            legacy_grants
                .iter()
                .any(|g| TransferFile::from(g.clone()) == *file)
                || rules.iter().any(|rule| {
                    ({
                        matches!(rule.direction, RuleDirection::Both)
                            || matches!(
                                (rule.direction, file.direction),
                                (RuleDirection::Upload, Direction::Upload)
                                    | (RuleDirection::Download, Direction::Download)
                            )
                    }) && matches_path(&rule.local, &file.local_path)
                        && matches_path(&rule.remote, &file.remote_path)
                })
        }
    }
}
fn validate_policy(policy: &TransferPolicy) -> Result<()> {
    if let TransferPolicy::Restricted {
        rules,
        legacy_grants,
    } = policy
    {
        if rules.len() + legacy_grants.len() > 64 {
            bail!("too many transfer rules");
        }
        for grant in legacy_grants {
            validate_file(grant)?;
        }
        for rule in rules {
            for path in [&rule.local, &rule.remote] {
                if path.kind != PathKind::Directory || path.path != "/" {
                    validate_path(&path.path)?;
                }
            }
        }
    }
    Ok(())
}

fn validate_file(file: &FileGrant) -> Result<()> {
    validate_path(&file.local_path)?;
    validate_path(&file.remote_path)?;
    validate_metadata(file.size_bytes, &file.sha256)
}

fn descriptor(file: &FileGrant) -> BlobDescriptor {
    BlobDescriptor {
        digest: ContentDigest {
            algorithm: ContentDigest::SHA256.into(),
            hex: file.sha256.clone(),
        },
        size_bytes: file.size_bytes,
        media_type: None,
        transfer_hint: None,
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Receipt {
    transfer_id: String,
    owner: String,
    input: TransferInput,
    #[serde(default)]
    verified: Option<FileGrant>,
    status: String,
    bytes_transferred: u64,
    error: Option<String>,
}
impl Receipt {
    fn summary(&self) -> serde_json::Value {
        serde_json::json!({"transfer_id": self.transfer_id, "target_id": self.input.target_id,
            "file": self.input.file, "status": self.status, "bytes_transferred": self.bytes_transferred,
            "verified_content": (self.status == "succeeded").then(|| self.verified.clone().or_else(|| expected(&self.input.file)).map(|f| descriptor(&f))).flatten(),
            "error": self.error})
    }
    fn active(&self) -> bool {
        matches!(self.status.as_str(), "starting" | "running")
    }
}

#[derive(Debug)]
pub(super) struct StaleTransferPolicy;
impl std::fmt::Display for StaleTransferPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("transfer policy revision conflict; refresh target listing")
    }
}
impl std::error::Error for StaleTransferPolicy {}

impl SshHost {
    async fn read_transfer(&self, id: &str) -> Result<Option<Receipt>> {
        if !id
            .strip_prefix("ssh-transfer-")
            .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            bail!("invalid transfer id");
        }
        match tokio::fs::read(self.root.join(format!("{id}.json"))).await {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    async fn write_transfer(&self, receipt: &Receipt) -> Result<()> {
        self.write_json(&format!("{}.json", receipt.transfer_id), receipt)
            .await
    }
    pub(super) async fn recover_transfer(&self, id: &str) -> Result<()> {
        if let Some(mut receipt) = self.read_transfer(id).await?
            && receipt.active()
        {
            receipt.status = "unknown".into();
            receipt.error =
                Some("daemon restarted; inspect destination before any new operation".into());
            self.write_transfer(&receipt).await?;
        }
        Ok(())
    }
    pub(super) async fn authorize_transfer(
        &self,
        owner: &str,
        input: &TransferInput,
    ) -> Result<(Target, TransferPolicy)> {
        let store = self.store.lock().await;
        let target = store
            .targets
            .get(&input.target_id)
            .filter(|t| t.owner == owner)
            .ok_or_else(|| anyhow::anyhow!("SSH target not granted"))?;
        let policy = store.transfer_policy(target);
        if !allowed(&policy, &input.file) {
            bail!("SSH transfer policy denies this file");
        }
        Ok((target.clone(), policy))
    }
    pub(super) async fn set_transfer_policy(
        &self,
        owner: &str,
        id: &str,
        expected_revision: &str,
        policy: TransferPolicy,
    ) -> Result<()> {
        let active = self.transfers.lock().await;
        let revoking = policy == TransferPolicy::Off;
        self.change(|store| {
            if !store.targets.get(id).is_some_and(|t| t.owner == owner) {
                bail!("SSH target not found for this owner");
            }
            if store.transfer_policy_revisions.get(id).map(String::as_str)
                != Some(expected_revision)
            {
                return Err(StaleTransferPolicy.into());
            }
            if !revoking && active.values().any(|(target_id, _)| target_id == id) {
                bail!("wait for active transfers before modifying policy");
            }
            validate_policy(&policy)?;
            store.transfer_grants.remove(id);
            store.transfer_policies.insert(id.into(), policy);
            store.bump_transfer_revision(id);
            Ok(())
        })
        .await?;
        if revoking {
            for (target_id, token) in active.values() {
                if target_id == id {
                    token.cancel();
                }
            }
        }
        Ok(())
    }

    pub(super) async fn set_transfer_grants(
        &self,
        owner: &str,
        id: &str,
        enabled: bool,
        grants: Option<Vec<FileGrant>>,
    ) -> Result<()> {
        // Old clients cannot change or reset transfer policy, even with an
        // empty grant array. A plain terminal toggle remains independent.
        if grants.is_some() {
            bail!("use transfer-policy endpoint to change file transfer policy");
        }
        self.change(|store| {
            let target = store
                .targets
                .get_mut(id)
                .filter(|t| t.owner == owner)
                .ok_or_else(|| anyhow::anyhow!("SSH target not found for this owner"))?;
            target.config.agent_access = enabled;
            Ok(())
        })
        .await
    }
    pub async fn transfer_status(
        &self,
        owner: &str,
        id: &str,
        cancel: bool,
    ) -> Result<serde_json::Value> {
        let receipt = self
            .read_transfer(id)
            .await?
            .filter(|r| r.owner == owner)
            .ok_or_else(|| anyhow::anyhow!("transfer not found for owner"))?;
        if cancel && let Some((_, token)) = self.transfers.lock().await.get(id) {
            token.cancel();
        }
        Ok(receipt.summary())
    }
    pub async fn transfer(
        self: &Arc<Self>,
        owner: &str,
        input: TransferInput,
    ) -> Result<serde_json::Value> {
        validate_request(&input.file)?;
        if input.request_key.trim().is_empty() || input.request_key.len() > 128 {
            bail!("invalid request_key");
        }
        let id = format!(
            "ssh-transfer-{:x}",
            Sha256::digest(format!("{}:{owner}{}", owner.len(), input.request_key))
        );
        let mut guard = self.transfers.lock().await;
        if let Some(old) = self.read_transfer(&id).await? {
            if old.owner != owner || old.input != input {
                bail!("request_key belongs to a different transfer");
            }
            return Ok(old.summary());
        }
        self.authorize_transfer(owner, &input).await?;
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| anyhow::anyhow!("SSH service busy"))?;
        let mut receipt = Receipt {
            transfer_id: id.clone(),
            owner: owner.into(),
            input,
            verified: None,
            status: "starting".into(),
            bytes_transferred: 0,
            error: None,
        };
        self.write_transfer(&receipt).await?;
        let response = receipt.summary();
        let token = CancellationToken::new();
        let host = self.clone();
        // The reservation and live token registration share one lock.
        guard.insert(id.clone(), (receipt.input.target_id.clone(), token.clone()));
        drop(guard);
        tokio::spawn(async move {
            let _permit = permit;
            let result = host.execute_transfer(&mut receipt, &token).await;
            if let Err(error) = result {
                receipt.status = if receipt.status == "starting" {
                    "failed"
                } else {
                    "unknown"
                }
                .into();
                tracing::debug!(%error, "managed transfer did not complete");
                receipt.error =
                    Some("transfer did not complete; inspect destination before retrying".into());
                if let Ok(Some(last)) = host.read_transfer(&id).await {
                    receipt.bytes_transferred =
                        last.bytes_transferred.max(receipt.bytes_transferred);
                }
            }
            if let Err(error) = host.write_transfer(&receipt).await {
                tracing::error!(%error, "failed to persist transfer receipt");
            }
            host.transfers.lock().await.remove(&id);
        });
        Ok(response)
    }

    async fn execute_transfer(
        &self,
        receipt: &mut Receipt,
        token: &CancellationToken,
    ) -> Result<()> {
        let request = receipt.input.file.clone();
        let (_, policy) = self
            .authorize_transfer(&receipt.owner, &receipt.input)
            .await?;
        let restricted = matches!(&policy, TransferPolicy::Restricted { legacy_grants, .. } if !legacy_grants.iter().any(|g| TransferFile::from(g.clone()) == request));
        let mut file = expected(&request);
        let path = Path::new(&request.local_path);
        let parent_path = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("missing local parent"))?
            .to_owned();
        let leaf = StorePath::parse(
            path.file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(|| anyhow::anyhow!("missing local leaf"))?,
        )?;
        let upload = request.direction == Direction::Upload;
        let local = self
            .execution
            .run(ExecutionClass::StoreIo, CHUNK, move || {
                Ok((|| -> Result<_> {
                    let root = if restricted {
                        StoreRoot::open_transfer_parent(&parent_path)?
                    } else {
                        StoreRoot::open_nofollow(&parent_path)?
                    };
                    let source = if upload {
                        let source = root.open_regular_read_file(&leaf)?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::MetadataExt;
                            if source.metadata()?.nlink() != 1 {
                                bail!("hard-linked source not supported");
                            }
                        }
                        Some(source)
                    } else {
                        None
                    };
                    let snapshot = tempfile::tempfile()?;
                    Ok((root, leaf, source, snapshot))
                })())
            })
            .await?;
        let (root, leaf, source, snapshot) = match local {
            Ok(v) => v,
            Err(_) => {
                receipt.status = "failed".into();
                receipt.error = Some("local file or parent unavailable or unsafe".into());
                return Ok(());
            }
        };
        let mut snapshot = tokio::fs::File::from_std(snapshot);
        if let Some(source) = source {
            let mut source = tokio::fs::File::from_std(source);
            let result = tokio::select! { _ = token.cancelled() => Err(anyhow::anyhow!("cancelled")), r = snapshot_content(&mut source, &mut snapshot, &request) => r };
            match result {
                Ok(actual) => file = Some(actual),
                Err(_) => {
                    receipt.status = if token.is_cancelled() {
                        "cancelled"
                    } else {
                        "failed"
                    }
                    .into();
                    receipt.error = Some(
                        "local snapshot did not match expected content or exceeded limit".into(),
                    );
                    return Ok(());
                }
            }
            snapshot.rewind().await?;
        }
        // Recheck policy immediately before starting network effects.
        let (target, current_policy) = self
            .authorize_transfer(&receipt.owner, &receipt.input)
            .await?;
        if current_policy != policy {
            bail!("transfer policy changed");
        }
        if token.is_cancelled() {
            receipt.status = "cancelled".into();
            return Ok(());
        }
        let known_hosts = process::prepare_known_hosts(&self.root, &target).await?;
        let command = remote_command();
        let args = process::argv(&target, &known_hosts, Some(&command));
        let mut child = process::ssh_command_for(&self.ssh_program, &args)
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().expect("piped stdin");
        let mut output = child.stdout.take().expect("piped stdout");
        receipt.status = "running".into();
        self.write_transfer(receipt).await?;
        let header = serde_json::to_vec(
            &serde_json::json!({"direction": request.direction, "path": request.remote_path, "size_bytes": file.as_ref().map(|f| f.size_bytes), "sha256": file.as_ref().map(|f| &f.sha256), "restricted": restricted}),
        )?;
        let result = tokio::select! {
            _ = token.cancelled() => Err(anyhow::anyhow!("cancel requested; remote publication may have occurred")),
            r = tokio::time::timeout(std::time::Duration::from_secs(1800), async {
                input.write_all(&header).await?;
                input.write_all(b"\n").await?;
                if upload {
                    stream_progress(self, receipt, &mut snapshot, &mut input, file.as_ref().expect("upload metadata")).await?;
                }
                input.shutdown().await?;
                drop(input);
                let mut ack = [0; 3];
                output.read_exact(&mut ack).await?;
                if &ack == b"NO\n" {
                    let mut trailing = [0];
                    if output.read(&mut trailing).await? == 0 && child.wait().await?.code() == Some(1) {
                        receipt.status = "failed".into();
                        receipt.error = Some("remote rejected transfer before publication".into());
                        return Ok(());
                    }
                    bail!("invalid rejection acknowledgement");
                }
                if &ack != b"OK\n" { bail!("invalid acknowledgement"); }
                if !upload {
                    let mut size = [0; 8];
                    let mut hash = [0; 64];
                    output.read_exact(&mut size).await?;
                    output.read_exact(&mut hash).await?;
                    let actual = content(&request, u64::from_be_bytes(size), String::from_utf8(hash.to_vec())?)?;
                    stream_progress(self, receipt, &mut output, &mut snapshot, &actual).await?;
                    file = Some(actual);
                }
                let mut trailing = [0];
                if output.read(&mut trailing).await? != 0 || !child.wait().await?.success() { bail!("remote transfer did not finish cleanly"); }
                Ok::<_, anyhow::Error>(())
            }) => r.unwrap_or_else(|_| Err(anyhow::anyhow!("transfer timed out"))),
        };
        if result.is_err() {
            let _ = child.kill().await;
            return result;
        }
        if receipt.status == "failed" {
            return Ok(());
        }
        if !upload {
            if token.is_cancelled() {
                receipt.status = "cancelled".into();
                return Ok(());
            }
            let (_, current_policy) = self
                .authorize_transfer(&receipt.owner, &receipt.input)
                .await?;
            if current_policy != policy {
                bail!("transfer policy changed");
            }
            snapshot.rewind().await?;
            let mut snapshot = snapshot.into_std().await;
            // Once publication starts, cancellation is best-effort; await the exact result.
            self.execution
                .run(ExecutionClass::StoreIo, CHUNK, move || {
                    Ok(root.atomic_create_private_with(&leaf, |out| {
                        std::io::copy(&mut snapshot, out)?;
                        Ok(())
                    }))
                })
                .await??;
        }
        receipt.verified = file;
        receipt.status = "succeeded".into();
        Ok(())
    }
}

// The only command sent to the server is a constant script. Request paths are
// framed on stdin, never interpolated into the remote command or SSH options.
fn remote_command() -> String {
    format!("python3 -I -c '{}'", HELPER.replace('\'', "'\\''"))
}

async fn copy_verified<R, W, F, Fut>(
    source: &mut R,
    destination: &mut W,
    file: &FileGrant,
    mut progress: F,
) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let mut hash = Sha256::new();
    let mut remaining = file.size_bytes;
    let mut buffer = vec![0; CHUNK];
    while remaining > 0 {
        let limit = remaining.min(CHUNK as u64) as usize;
        let count = source.read(&mut buffer[..limit]).await?;
        if count == 0 {
            bail!("truncated transfer");
        }
        hash.update(&buffer[..count]);
        destination.write_all(&buffer[..count]).await?;
        remaining -= count as u64;
        progress(file.size_bytes - remaining).await?;
    }
    if source.read(&mut buffer[..1]).await? != 0 || format!("{:x}", hash.finalize()) != file.sha256
    {
        bail!("transfer checksum or length mismatch");
    }
    destination.flush().await?;
    Ok(())
}

async fn stream_progress(
    host: &SshHost,
    receipt: &mut Receipt,
    source: &mut (impl AsyncRead + Unpin),
    destination: &mut (impl AsyncWrite + Unpin),
    file: &FileGrant,
) -> Result<()> {
    // Persist progress at bounded intervals, not one durable write per packet.
    let mut saved = receipt.bytes_transferred;
    let record = receipt.clone();
    let mut progress = saved;
    copy_verified(source, destination, file, |count| {
        let mut record = record.clone();
        let persist = count == file.size_bytes || count.saturating_sub(saved) >= 4 * 1024 * 1024;
        if persist {
            saved = count;
            progress = count;
        }
        async move {
            if persist {
                record.bytes_transferred = count;
                host.write_transfer(&record).await?;
            }
            Ok(())
        }
    })
    .await?;
    receipt.bytes_transferred = progress;
    Ok(())
}

fn expected(request: &TransferFile) -> Option<FileGrant> {
    Some(FileGrant {
        direction: request.direction,
        local_path: request.local_path.clone(),
        remote_path: request.remote_path.clone(),
        size_bytes: request.size_bytes?,
        sha256: request.sha256.clone()?,
    })
}
fn content(request: &TransferFile, size_bytes: u64, sha256: String) -> Result<FileGrant> {
    validate_metadata(size_bytes, &sha256)?;
    let actual = FileGrant {
        direction: request.direction,
        local_path: request.local_path.clone(),
        remote_path: request.remote_path.clone(),
        size_bytes,
        sha256,
    };
    if expected(request).is_some_and(|expected| expected != actual) {
        bail!("content does not match expected metadata");
    }
    Ok(actual)
}
async fn snapshot_content(
    source: &mut (impl AsyncRead + Unpin),
    destination: &mut (impl AsyncWrite + Unpin),
    request: &TransferFile,
) -> Result<FileGrant> {
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; CHUNK];
    loop {
        let count = source.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        size += count as u64;
        if size > LIMIT {
            bail!("transfer exceeds limit");
        }
        hash.update(&buffer[..count]);
        destination.write_all(&buffer[..count]).await?;
    }
    destination.flush().await?;
    content(request, size, format!("{:x}", hash.finalize()))
}
