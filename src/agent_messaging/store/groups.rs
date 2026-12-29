//! Update membership, withdraw undelivered messages and announce the new
//! roster in one transaction. A concurrent send must use the same version.
use super::*;
use crate::agent_messaging::groups::{Group, Member, Route};
use serde_json::{Value, json};

impl MessageStore {
    pub(in crate::agent_messaging) fn groups(
        &self,
        profile: &str,
        session: &str,
        execution: &str,
        manager: bool,
        id: Option<&str>,
    ) -> Result<Vec<Group>> {
        let db = self.connection()?;
        let mut q = db.prepare(
            "SELECT roster FROM agent_message_groups
            WHERE profile=?1 AND (?2 IS NULL OR group_id=?2)
            AND ((?3 AND owner=?4) OR EXISTS (SELECT 1 FROM json_each(roster,'$.members')
                WHERE json_extract(value,'$.session')=?4 AND json_extract(value,'$.execution')=?5))
            ORDER BY rowid DESC LIMIT 64",
        )?;
        q.query_map(params![profile, id, manager, session, execution], |r| {
            r.get::<_, String>(0)
        })?
        .map(|r| Ok(serde_json::from_str(&r?)?))
        .collect()
    }

    pub(in crate::agent_messaging) fn member_group(
        &self,
        profile: &str,
        session: &str,
        execution: &str,
        id: &str,
    ) -> Result<Group> {
        let mut groups = self.groups(profile, session, execution, false, Some(id))?;
        anyhow::ensure!(
            groups.len() == 1,
            "no unique group for this assignment; use groups to see your memberships"
        );
        Ok(groups.remove(0))
    }

    pub(in crate::agent_messaging) fn set_group(
        &self,
        profile: &str,
        owner: &str,
        turn: &str,
        id: &str,
        members: Vec<Member>,
    ) -> Result<Value> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let old:Option<String>=tx.query_row("SELECT roster FROM agent_message_groups WHERE profile=?1 AND owner=?2 AND group_id=?3",
            params![profile,owner,id],|r|r.get(0)).optional()?;
        if let Some(raw) = old {
            let old: Group = serde_json::from_str(&raw)?;
            if old.members == members {
                return Ok(old.view(owner, turn));
            }
            tx.execute("UPDATE agent_messages SET status='failed',payload=json_set(payload,'$.status','failed','$.error','group membership changed')
                WHERE status='queued' AND profile_id=?1 AND json_extract(payload,'$.group.version')=?2",params![profile,old.version])?;
            tx.execute(
                "INSERT INTO agent_message_group_history(version,profile,roster) VALUES (?1,?2,?3)",
                params![old.version, profile, raw],
            )?;
            tx.execute(
                "DELETE FROM agent_message_groups WHERE profile=?1 AND owner=?2 AND group_id=?3",
                params![profile, owner, id],
            )?;
        }
        if members.is_empty() {
            tx.commit()?;
            return Ok(json!({"closed":true,"group_id":id}));
        }
        let group = Group {
            owner: owner.into(),
            group_id: id.into(),
            members,
            version: tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?,
        };
        tx.execute("INSERT INTO agent_message_groups(profile,owner,group_id,version,roster) VALUES (?1,?2,?3,?4,?5)",
            params![profile,owner,id,group.version,serde_json::to_string(&group)?])?;
        for member in &group.members {
            let mut notice = Message::local(
                profile,
                owner,
                turn,
                &member.session,
                format!(
                    "You are {} (target {}) in messaging group {id}. Use cognition_agent_message action=groups group_id={id} to find teammates, then action=send with group_id and their exact target for useful direct coordination. No acknowledgement needed.",
                    member.name(),
                    member.address.target
                ),
            );
            notice.target_execution = Some(member.execution.clone());
            notice.target_name = member.name().into();
            notice.source_name = "Group membership".into();
            notice.group = Some(Route {
                group_id: id.into(),
                version: group.version.clone(),
                sender: owner.into(),
                notice: true,
            });
            // Execution-scoped notifications never create retained chat pairs.
            let key = request_key(
                None,
                &member.address.target,
                Some(&group.version),
                None,
                &notice.body,
            );
            Self::enqueue_in(&tx, notice, &key, Some(Admission::Assignment))?;
        }
        tx.commit()?;
        Ok(group.view(owner, turn))
    }
}

pub(super) fn check_version(tx: &Transaction<'_>, message: &Message) -> Result<()> {
    if let Some(route) = &message.group {
        let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM agent_message_groups WHERE profile=?1 AND group_id=?2 AND version=?3)",
            params![message.profile_id,route.group_id,route.version],|r|r.get(0))?;
        anyhow::ensure!(valid, "group membership changed; refresh groups");
    }
    Ok(())
}
