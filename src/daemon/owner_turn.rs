//! Server-owned origin of an Assistant turn. A terminal message identifies an
//! earlier admission. Tool authority is reloaded from that credential.
use crate::request_principal::{Capability, PrincipalKind, RequestPrincipal, TransportClass};
use anyhow::{Result, ensure};
use medousa_store::{StorePath, StoreRoot};
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct OwnerTurn {
    owner: String,
    kind: PrincipalKind,
    credential: String,
    generation: u64,
    transport: TransportClass,
    operator: bool,
    human_turn: String,
}

struct TurnBinding<'a> {
    owner: &'a str,
    session: &'a str,
    turn: &'a str,
    parent: Option<&'a str>,
    require_origin: bool,
}

fn path(session: &str, turn: &str) -> Result<StorePath> {
    Ok(crate::session_storage::session_object_path(
        b"owner-turn",
        &serde_json::to_string(&(session, turn))?,
        "json",
    ))
}

pub(super) async fn bind(
    state: &super::state::AppState,
    principal: RequestPrincipal,
    owner: String,
    session: String,
    turn: String,
    parent: Option<String>,
    require_origin: bool,
) -> Result<(RequestPrincipal, Option<String>)> {
    let credentials = state.local_credentials.clone();
    state
        .forge_execution
        .run(
            medousa_forge::execution::ExecutionClass::StoreIo,
            8192,
            move || {
                Ok((|| -> Result<_> {
                    let root = StoreRoot::open_or_create_nofollow(
                        &crate::paths::medousa_data_dir()
                            .canonicalize()?
                            .join("owner_turns"),
                    )?;
                    bind_in(
                        &root,
                        principal,
                        TurnBinding {
                            owner: &owner,
                            session: &session,
                            turn: &turn,
                            parent: parent.as_deref(),
                            require_origin,
                        },
                        &credentials,
                    )
                })())
            },
        )
        .await?
}

fn session_owner_path(session: &str, owner: &str) -> Result<StorePath> {
    Ok(crate::session_storage::session_object_path(
        b"session-owner",
        &serde_json::to_string(&(session, owner))?,
        "json",
    ))
}

fn session_principal(
    root: &StoreRoot,
    session: &str,
    origin: &OwnerTurn,
    credentials: &medousa_local_credential::LocalCredentialSet,
) -> Result<RequestPrincipal> {
    let latest: OwnerTurn = match root
        .read_limited(&session_owner_path(session, &origin.owner)?, 8192)
    {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.is_not_found() => return current_principal(origin, &origin.owner, credentials),
        Err(e) => return Err(e.into()),
    };
    ensure!(latest.owner == origin.owner, "session owner changed");
    current_principal(&latest, &origin.owner, credentials)
}

fn current_principal(
    binding: &OwnerTurn,
    owner: &str,
    credentials: &medousa_local_credential::LocalCredentialSet,
) -> Result<RequestPrincipal> {
    let current = match binding.kind {
        PrincipalKind::LocalApp => {
            ensure!(
                credentials.is_current(&binding.credential, binding.generation),
                "originating local credential expired or revoked"
            );
            RequestPrincipal::local_app_with_generation(
                binding.credential.as_str().into(),
                binding.transport,
                binding.generation,
            )
        }
        PrincipalKind::Portal | PrincipalKind::Root => {
            let identity = crate::pairing::DeviceIdentity::load_existing()?;
            let pairs = crate::pairing::store::PairingStore::new(identity.signing_key());
            ensure!(
                !pairs.is_revoked(&binding.credential)?,
                "originating pairing revoked"
            );
            let pair = pairs
                .list_paired()?
                .into_iter()
                .find(|pair| {
                    pair.pairing_id == binding.credential
                        && pair.credential_generation == binding.generation
                        && crate::pairing::service::pairing_trust_active(pair, chrono::Utc::now())
                })
                .ok_or_else(|| anyhow::anyhow!("originating pairing expired or changed"))?;
            RequestPrincipal::from_pairing_record(
                pair,
                binding.transport,
                crate::shared_mode::is_shared_mode(),
            )
        }
        _ => anyhow::bail!("invalid owner turn credential type"),
    };
    current
        .for_originating_profile(owner)
        .ok_or_else(|| anyhow::anyhow!("originating profile changed"))
}

/// Called inside the execution service. Validate the delegating identity with its
/// current capabilities after the assignment has started.
pub(super) fn verify_running_delegate(
    record: &medousa_types::work_handoff::PeerHandoffRecord,
    credentials: &medousa_local_credential::LocalCredentialSet,
) -> Result<()> {
    let origin = record
        .origin_turn
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing assigning turn"))?;
    let root = StoreRoot::open_nofollow(
        &crate::paths::medousa_data_dir()
            .canonicalize()?
            .join("owner_turns"),
    )?;
    let binding: OwnerTurn = serde_json::from_slice(&root.read_limited(
        &path(record.request.owner_session.session_id.as_str(), origin)?,
        8192,
    )?)?;
    ensure!(
        binding.owner == record.request.owner_principal_id && binding.human_turn == *origin,
        "assigning identity changed"
    );
    ensure!(
        session_principal(
            &root,
            record.request.owner_session.session_id.as_str(),
            &binding,
            credentials
        )?
        .capabilities()
        .contains(Capability::AdminExecute),
        "assigning session no longer permits delegation"
    );
    Ok(())
}
fn bind_in(
    root: &StoreRoot,
    principal: RequestPrincipal,
    TurnBinding {
        owner,
        session,
        turn,
        parent,
        require_origin,
    }: TurnBinding<'_>,
    credentials: &medousa_local_credential::LocalCredentialSet,
) -> Result<(RequestPrincipal, Option<String>)> {
    let (binding, principal) = if let Some(parent) = parent {
        let bytes = match root.read_limited(&path(session, parent)?, 8192) {
            Ok(bytes) => bytes,
            // Work the Assistant owns never runs on reduced authority by accident.
            Err(error) if error.is_not_found() && require_origin => anyhow::bail!(
                "the request that started this work has no recorded owner authority in this chat"
            ),
            Err(error) if error.is_not_found() => return Ok((principal, None)),
            Err(error) => return Err(error.into()),
        };
        let binding: OwnerTurn = serde_json::from_slice(&bytes)?;
        ensure!(
            principal.kind() == PrincipalKind::Continuation
                && principal.profile_id() == Some(owner),
            "invalid return recipient"
        );
        ensure!(binding.owner == owner, "originating owner changed");
        let current = session_principal(root, session, &binding, credentials)?;
        (binding, current)
    } else {
        if !matches!(
            principal.kind(),
            PrincipalKind::LocalApp | PrincipalKind::Portal | PrincipalKind::Root
        ) {
            return Ok((principal, None));
        }
        ensure!(
            !owner.is_empty()
                && principal
                    .profile_id()
                    .is_none_or(|profile| profile == owner),
            "originating owner mismatch"
        );
        let credential = principal
            .credential_id()
            .ok_or_else(|| anyhow::anyhow!("owner credential missing"))?;
        (
            OwnerTurn {
                owner: owner.into(),
                kind: principal.kind(),
                credential: credential.as_str().into(),
                generation: principal.revocation_generation(),
                transport: principal.transport(),
                operator: principal.capabilities().contains(Capability::AdminExecute),
                human_turn: turn.into(),
            },
            principal,
        )
    };
    let destination = path(session, turn)?;
    let bytes = serde_json::to_vec(&binding)?;
    if let Err(error) = root.atomic_create(&destination, &bytes)
        && root.read_limited(&destination, 8192).ok().as_deref() != Some(bytes.as_slice())
    {
        return Err(error.into());
    }
    if parent.is_none() {
        root.atomic_write(&session_owner_path(session, owner)?, &bytes)?;
    }
    Ok((principal, Some(binding.human_turn)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use medousa_local_credential::{LocalCredentialSet, LocalCredentialVerifier};

    #[test]
    fn returns_reuse_the_same_live_owner_across_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let root = StoreRoot::open_or_create_nofollow(&dir.path().canonicalize().unwrap()).unwrap();
        let credentials =
            LocalCredentialSet::new([LocalCredentialVerifier::from_token("cli", "test-token")]);
        let owner = RequestPrincipal::local_app("cli".into(), TransportClass::Loopback);
        let admit = |turn, parent, principal| {
            bind_in(
                &root,
                principal,
                TurnBinding {
                    owner: "alice",
                    session: "chat",
                    turn,
                    parent,
                    require_origin: false,
                },
                &credentials,
            )
        };
        admit("human", None, owner).unwrap();
        for (turn, parent) in [("first", "human"), ("revision", "first")] {
            let (restored, origin) =
                admit(turn, Some(parent), RequestPrincipal::continuation("alice")).unwrap();
            assert!(restored.capabilities().contains(Capability::AdminExecute));
            assert_eq!(origin.as_deref(), Some("human"));
            assert_eq!(restored.profile_id(), Some("alice"));
        }
        assert!(admit("forged", Some("human"), RequestPrincipal::worker("alice")).is_err());
        assert!(
            admit(
                "wrong-owner",
                Some("human"),
                RequestPrincipal::continuation("other")
            )
            .is_err()
        );
        let (other, origin) = bind_in(
            &root,
            RequestPrincipal::continuation("alice"),
            TurnBinding {
                owner: "alice",
                session: "other-chat",
                turn: "return",
                parent: Some("human"),
                require_origin: false,
            },
            &credentials,
        )
        .unwrap();
        assert!(!other.capabilities().contains(Capability::AdminExecute));
        assert!(origin.is_none());
        // Assistant-owned work refuses instead of continuing as a plain member.
        assert!(
            bind_in(
                &root,
                RequestPrincipal::continuation("alice"),
                TurnBinding {
                    owner: "alice",
                    session: "other-chat",
                    turn: "work-return",
                    parent: Some("human"),
                    require_origin: true,
                },
                &credentials,
            )
            .is_err()
        );
        credentials.replace(LocalCredentialVerifier::from_token_with_generation(
            "cli", "rotated", 2,
        ));
        assert!(
            admit(
                "stale",
                Some("revision"),
                RequestPrincipal::continuation("alice")
            )
            .is_err()
        );
        admit(
            "reauthorized",
            None,
            RequestPrincipal::local_app_with_generation("cli".into(), TransportClass::Loopback, 2),
        )
        .unwrap();
        let (restored, origin) = admit(
            "recovered",
            Some("human"),
            RequestPrincipal::continuation("alice"),
        )
        .unwrap();
        assert!(restored.capabilities().contains(Capability::AdminExecute));
        assert_eq!(origin.as_deref(), Some("human"));
    }
}
