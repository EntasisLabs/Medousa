//! Rebuildable owner inbox. Marker names order candidates by the same stable
//! cursor used by the host. Only the original, validated records confer custody.
use super::{CoordinationStore, object_path, owner_inbox::owner_event_cursor_key};
use anyhow::{Result, bail};
use medousa_store::{StorePath, StoreRootError};
use medousa_types::{AuthorityId, coordination::*};

const INDEX: &str = "pending-owner-v1";

impl CoordinationStore {
    fn recovery_source(&self, path: &StorePath) -> Result<OwnerEvent> {
        if path.file_name().starts_with("r1-") {
            let receipt: ExternalPeerAssignmentReceipt = self.read(path)?;
            let b = &receipt.binding;
            if object_path(&b.channel, "receipt", &b.assignment_id)? != *path {
                bail!("recovery receipt identity mismatch");
            }
            self.peer_owner_event(&receipt)
        } else {
            let event: OwnerEvent = self.read(path)?;
            if object_path(&event.channel, "owner-event", &event.event_id)? != *path {
                bail!("recovery event identity mismatch");
            }
            super::owner_inbox::validate_event_shape(&event)?;
            Ok(event)
        }
    }

    fn recovery_settled(&self, event: &OwnerEvent) -> Result<bool> {
        if matches!(event.payload, OwnerEventPayload::AssignmentAccepted { .. }) {
            return Ok(true);
        }
        if matches!(event.source, OwnerEventSource::ExternalPeer { .. })
            && let OwnerEventPayload::AssignmentTerminal { receipt, .. } = &event.payload
            && self.owner_ack(receipt)?.is_some()
        {
            return Ok(true);
        }
        Ok(self.owner_event_blocked(event)?.is_some() || self.owner_event_ack(event)?.is_some())
    }

    // Publish the hint first. A crash may leave an empty hint, but cannot
    // leave a committed result invisible. A missing source is never dispatched.
    pub(super) fn index_owner_source(&self, event: &OwnerEvent, path: &StorePath) -> Result<()> {
        if matches!(event.payload, OwnerEventPayload::AssignmentAccepted { .. }) {
            return Ok(());
        }
        let key = owner_event_cursor_key(event);
        let digest = key.trim_start_matches("owner_event_");
        self.publish_index_marker(INDEX, &digest[..1], &format!("{key}.{}", path.file_name()))
    }

    fn backfill_owner_index(&self) -> Result<()> {
        let ready = StorePath::parse(&format!("{INDEX}/ready"))?;
        if self.root.is_file(&ready)? {
            return Ok(());
        }
        for name in self.record_names(&["oe1-", "r1-"])? {
            let path = StorePath::parse(&name?)?;
            let candidate = self.recovery_source(&path).and_then(|event| {
                let settled = self.recovery_settled(&event)?;
                Ok((event, settled))
            });
            match candidate {
                Ok((event, false)) => self.index_owner_source(&event, &path)?,
                Ok((_, true)) => {}
                Err(error) => {
                    if matches!(error.downcast_ref::<StoreRootError>(), Some(StoreRootError::Io { source, .. }) if source.kind() != std::io::ErrorKind::NotFound)
                    {
                        return Err(error);
                    }
                    tracing::warn!(%path, %error, "invalid source during owner inbox backfill");
                }
            }
        }
        self.root.atomic_write(&ready, b"1")?;
        self.root.sync_parent_of(&StorePath::parse(INDEX)?)?;
        Ok(())
    }

    pub fn pending_local_owner_events(
        &self,
        authority: &AuthorityId,
        runtime_id: &str,
        limit: usize,
        after_event_id: Option<&str>,
    ) -> Result<Vec<OwnerEvent>> {
        self.pending_owner_page(authority, Some(runtime_id), limit, after_event_id)
    }

    pub(super) fn pending_owner_page(
        &self,
        authority: &AuthorityId,
        receipt_runtime: Option<&str>,
        limit: usize,
        after_event_id: Option<&str>,
    ) -> Result<Vec<OwnerEvent>> {
        if !(1..=256).contains(&limit) {
            bail!("invalid recovery limit");
        }
        self.backfill_owner_index()?;
        let mut page = Vec::new();
        let mut used_bytes = 2;
        let mut last_key = String::new();
        for bucket in 0..16 {
            let prefix = format!("owner_event_{bucket:x}");
            if after_event_id
                .is_some_and(|after| after > prefix.as_str() && !after.starts_with(&prefix))
            {
                continue;
            }
            let dir = StorePath::parse(&format!("{INDEX}/{bucket:x}"))?;
            let root = match self.root.open_subroot(&dir) {
                Ok(root) => root,
                Err(error) if error.is_not_found() => continue,
                Err(error) => return Err(error.into()),
            };
            let mut names = root.root_names()?.collect::<Result<Vec<_>, _>>()?;
            names.sort_unstable();
            for name in names {
                let Some((key, source)) = name.split_once('.') else {
                    continue;
                };
                if !key.starts_with(&prefix)
                    || key == last_key
                    || after_event_id.is_some_and(|after| key <= after)
                {
                    continue;
                }
                let is_receipt = source.starts_with("r1-");
                if (is_receipt && receipt_runtime.is_none())
                    || (!is_receipt && !source.starts_with("oe1-"))
                {
                    continue;
                }
                let path = StorePath::parse(source)?;
                let event = match self.recovery_source(&path).and_then(|event| {
                    if key != owner_event_cursor_key(&event) {
                        bail!("owner inbox marker identity mismatch");
                    }
                    let settled = self.recovery_settled(&event)?;
                    Ok((event, settled))
                }) {
                    Ok((event, false)) => event,
                    Ok((_, true)) => {
                        root.remove_file(&StorePath::parse(&name)?)?;
                        continue;
                    }
                    Err(error) => {
                        tracing::debug!(%path, %error, "owner inbox candidate is unavailable");
                        continue;
                    }
                };
                if is_receipt
                    && let OwnerEventPayload::AssignmentTerminal { receipt, .. } = &event.payload
                {
                    let b = &receipt.binding;
                    if &b.channel.authority_id != authority
                        || &b.target.authority_id != authority
                        || &b.execution_session.authority_id != authority
                        || Some(b.target.execution_runtime_id.as_str()) != receipt_runtime
                    {
                        continue;
                    }
                } else if &event.owner_session.authority_id != authority {
                    continue;
                }
                used_bytes += serde_json::to_vec(&event)?.len() + usize::from(!page.is_empty());
                if used_bytes > 1024 * 1024 {
                    if page.is_empty() {
                        bail!("owner event exceeds recovery page byte limit");
                    }
                    return Ok(page);
                }
                last_key = key.to_owned();
                page.push(event);
                if page.len() == limit {
                    return Ok(page);
                }
            }
        }
        Ok(page)
    }
}
