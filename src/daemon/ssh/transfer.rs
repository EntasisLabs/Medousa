//! Exact owner-approved file exchange. No byte payloads enter tool receipts.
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

fn validate_file(file: &FileGrant) -> Result<()> {
    for path in [&file.local_path, &file.remote_path] {
        // This initial adapter deliberately supports canonical POSIX paths only.
        StorePath::parse(
            path.strip_prefix('/')
                .ok_or_else(|| anyhow::anyhow!("absolute path required"))?,
        )?;
    }
    if file.size_bytes > LIMIT
        || file.sha256.len() != 64
        || !file
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        bail!("invalid transfer size or lowercase SHA-256");
    }
    Ok(())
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
    status: String,
    bytes_transferred: u64,
    error: Option<String>,
}
impl Receipt {
    fn summary(&self) -> serde_json::Value {
        serde_json::json!({"transfer_id": self.transfer_id, "target_id": self.input.target_id,
            "file": self.input.file, "status": self.status, "bytes_transferred": self.bytes_transferred,
            "verified_content": (self.status == "succeeded").then(|| descriptor(&self.input.file)),
            "error": self.error})
    }
    fn active(&self) -> bool {
        matches!(self.status.as_str(), "starting" | "running")
    }
}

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
    async fn authorize_transfer(&self, owner: &str, input: &TransferInput) -> Result<Target> {
        let store = self.store.lock().await;
        let target = store
            .targets
            .get(&input.target_id)
            .filter(|t| t.owner == owner && t.config.agent_access)
            .ok_or_else(|| anyhow::anyhow!("SSH target not granted"))?;
        if !store
            .transfer_grants
            .get(&target.id)
            .is_some_and(|grants| grants.contains(&input.file))
        {
            bail!("exact file transfer grant required from operator");
        }
        Ok(target.clone())
    }
    pub(super) async fn set_transfer_grants(
        &self,
        owner: &str,
        id: &str,
        enabled: bool,
        grants: Option<Vec<FileGrant>>,
    ) -> Result<()> {
        if let Some(grants) = &grants {
            if grants.len() > 64 {
                bail!("too many file grants");
            }
            for grant in grants {
                validate_file(grant)?;
            }
        }
        self.change(|store| {
            let target = store
                .targets
                .get_mut(id)
                .filter(|t| t.owner == owner)
                .ok_or_else(|| anyhow::anyhow!("SSH target not found for this owner"))?;
            target.config.agent_access = enabled;
            if let Some(grants) = grants {
                store.transfer_grants.insert(id.into(), grants);
            }
            if !enabled {
                store.transfer_grants.remove(id);
            }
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
        if cancel && let Some(token) = self.transfers.lock().await.get(id) {
            token.cancel();
        }
        Ok(receipt.summary())
    }
    pub async fn transfer(
        self: &Arc<Self>,
        owner: &str,
        input: TransferInput,
    ) -> Result<serde_json::Value> {
        validate_file(&input.file)?;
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
            status: "starting".into(),
            bytes_transferred: 0,
            error: None,
        };
        self.write_transfer(&receipt).await?;
        let response = receipt.summary();
        let token = CancellationToken::new();
        let host = self.clone();
        // The reservation and live token registration share one lock.
        guard.insert(id.clone(), token.clone());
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
        let file = receipt.input.file.clone();
        let path = Path::new(&file.local_path);
        let parent_path = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("missing local parent"))?
            .to_owned();
        let leaf = StorePath::parse(
            path.file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(|| anyhow::anyhow!("missing local leaf"))?,
        )?;
        let upload = file.direction == Direction::Upload;
        let local = self
            .execution
            .run(ExecutionClass::StoreIo, CHUNK, move || {
                Ok((|| -> Result<_> {
                    let root = StoreRoot::open_nofollow(&parent_path)?;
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
            let result = tokio::select! { _ = token.cancelled() => Err(anyhow::anyhow!("cancelled")), r = copy_verified(&mut source, &mut snapshot, &file, |_| async { Ok(()) }) => r };
            if result.is_err() {
                receipt.status = if token.is_cancelled() {
                    "cancelled"
                } else {
                    "failed"
                }
                .into();
                receipt.error = Some("local snapshot did not match granted content".into());
                return Ok(());
            }
            snapshot.rewind().await?;
        }
        // Recheck the exact grant immediately before starting network effects.
        let target = self
            .authorize_transfer(&receipt.owner, &receipt.input)
            .await?;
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
            &serde_json::json!({"direction": file.direction, "path": file.remote_path, "size_bytes": file.size_bytes, "sha256": file.sha256}),
        )?;
        let result = tokio::select! {
            _ = token.cancelled() => Err(anyhow::anyhow!("cancel requested; remote publication may have occurred")),
            r = tokio::time::timeout(std::time::Duration::from_secs(1800), async {
                input.write_all(&header).await?;
                input.write_all(b"\n").await?;
                if upload {
                    stream_progress(self, receipt, &mut snapshot, &mut input, &file).await?;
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
                if !upload { stream_progress(self, receipt, &mut output, &mut snapshot, &file).await?; }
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
            self.authorize_transfer(&receipt.owner, &receipt.input)
                .await?;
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
