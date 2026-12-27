//! Retained permission for an already admitted pair of chats. Transport and
//! session visibility are still checked on every send and delivery.
use super::store::Message;
use anyhow::{Result, bail};
use rusqlite::{Connection, Transaction, params};

/// Only a user-initiated chat can create a retained pair. A local Coder's
/// live assignment is itself authority for this send, in either direction.
pub(super) enum Admission {
    Open,
    Existing,
    Assignment,
}

/// Resolve the actual endpoints before checking the assignment. Always ask
/// the dispatcher about (origin, Coder), even when the Coder speaks first.
/// Only mail addressed to the Coder is pinned to its execution. The parent
/// may have moved to another turn or be idle by the time it gets the reply.
pub(super) async fn local_route(
    source: &str,
    source_turn: &str,
    target: &str,
    previous: Option<&Message>,
    ordinary: Admission,
    verify: impl AsyncFnOnce(&str, &str) -> Result<String>,
) -> Result<(Admission, Option<String>)> {
    let from_coder = source.starts_with("ses_peer_");
    let to_coder = target.starts_with("ses_peer_");
    if !from_coder && !to_coder {
        return Ok((ordinary, None));
    }
    if from_coder && to_coder {
        bail!("a Coder can only message its originating chat");
    }
    let (origin, coder) = if from_coder {
        (target, source)
    } else {
        (source, target)
    };
    if origin.starts_with("session_peer_") {
        bail!("remote assignments require their paired workshop route");
    }
    let execution = verify(origin, coder).await?;
    if from_coder && source_turn != execution {
        bail!("message is not from the active Coder execution");
    }
    if let Some(prior) = previous {
        let addressed = if from_coder {
            prior.target_execution.as_deref()
        } else {
            Some(prior.source_turn.as_str())
        };
        if addressed != Some(execution.as_str()) {
            bail!("reply belongs to a different Coder execution");
        }
    }
    Ok((Admission::Assignment, to_coder.then_some(execution)))
}

pub(super) fn initialize(connection: &mut Connection) -> Result<()> {
    if connection.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? >= 1 {
        return Ok(());
    }
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute_batch("CREATE TABLE IF NOT EXISTS agent_message_channels (
        profile_id TEXT NOT NULL, source_session TEXT NOT NULL, target_session TEXT NOT NULL,
        source_workshop TEXT NOT NULL, target_workshop TEXT NOT NULL, admitted_turn TEXT NOT NULL,
        PRIMARY KEY(profile_id,source_session,target_session,source_workshop,target_workshop));
        INSERT OR IGNORE INTO agent_message_channels
        SELECT profile_id, source_session, target_session,
            coalesce(json_extract(payload,'$.source_workshop'),''),
            coalesce(json_extract(payload,'$.target_workshop'),''), source_turn
        FROM agent_messages WHERE json_extract(payload,'$.wake_source') IS NULL AND source_turn!='process_supervisor';
        PRAGMA user_version=1;")?;
    transaction.commit()?;
    Ok(())
}

pub(super) fn remember(transaction: &Transaction<'_>, message: &Message) -> Result<()> {
    transaction.execute(
        "INSERT OR IGNORE INTO agent_message_channels VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            message.profile_id,
            message.source_session,
            message.target_session,
            message.source_workshop.as_deref().unwrap_or_default(),
            message.target_workshop.as_deref().unwrap_or_default(),
            message.source_turn
        ],
    )?;
    Ok(())
}

pub(super) fn require(transaction: &Transaction<'_>, message: &Message) -> Result<()> {
    let allowed: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM agent_message_channels
        WHERE profile_id=?1 AND ((source_session=?2 AND target_session=?3 AND source_workshop=?4 AND target_workshop=?5)
        OR (source_session=?3 AND target_session=?2 AND source_workshop=?5 AND target_workshop=?4)))",
        params![message.profile_id, message.source_session, message.target_session,
            message.source_workshop.as_deref().unwrap_or_default(),
            message.target_workshop.as_deref().unwrap_or_default()], |row| row.get(0))?;
    if !allowed {
        bail!("these chats have not been authorized to communicate; ask the user to connect them");
    }
    Ok(())
}
