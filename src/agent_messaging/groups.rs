//! Named rosters. Authority comes from the owning session's assignments,
//! never from knowing a group name, member ID or message ID.
use super::*;
use serde::Serialize;

#[derive(Debug, Deserialize, JsonSchema, Clone, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct MemberInput {
    /// Local work_id or native Coder execution session_id.
    pub target: String,
    /// Short role or display name, never used for routing.
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Member {
    #[serde(flatten)]
    pub address: MemberInput,
    pub session: String,
    pub execution: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Group {
    pub owner: String,
    pub group_id: String,
    pub version: String,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Route {
    pub group_id: String,
    pub version: String,
    pub sender: String,
    pub notice: bool,
}

impl Member {
    fn matches(&self, session: &str, execution: &str) -> bool {
        self.session == session && self.execution == execution
    }
    pub fn name(&self) -> &str {
        self.address.name.as_deref().unwrap_or(&self.address.target)
    }
}

impl Group {
    pub fn participant(&self, session: &str, execution: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.matches(session, execution))
    }

    pub fn view(&self, session: &str, execution: &str) -> Value {
        let members: Vec<_> = self.members.iter().map(|m| &m.address).collect();
        json!({"group_id":self.group_id,"members":members,
            "you":self.participant(session,execution).map(|m| &m.address.target)})
    }

    fn endpoints(
        &self,
        session: &str,
        execution: &str,
        target: &str,
        reply: Option<&Message>,
    ) -> Result<(&Member, &Member)> {
        let sender = self
            .participant(session, execution)
            .ok_or_else(|| anyhow::anyhow!("not a group member"))?;
        let recipient = self
            .members
            .iter()
            .find(|m| m.address.target == target && m != &sender)
            .ok_or_else(|| anyhow::anyhow!("choose another member's exact target from groups"))?;
        if let Some(previous) = reply {
            anyhow::ensure!(
                previous.group.as_ref().is_some_and(|r| !r.notice
                    && r.version == self.version
                    && r.group_id == self.group_id)
                    && previous.target_session == session
                    && previous.target_execution.as_deref() == Some(execution)
                    && recipient.matches(&previous.source_session, &previous.source_turn),
                "this group reply route is no longer available"
            );
        }
        Ok((sender, recipient))
    }
}

async fn resolve(
    host: &MessageHost,
    profile: &str,
    owner: &str,
    address: MemberInput,
) -> Result<Member> {
    let target = &address.target;
    let (session, execution) = if target.starts_with("ses_peer_") {
        (
            target.clone(),
            coder_execution(host, profile, owner, target, None).await?,
        )
    } else {
        let worker = active_worker(owner, target)
            .filter(|w| {
                w.identity_user_id.as_deref() == Some(profile)
                    && w.stop_request_id.is_none()
                    && w.external_agent_session_id.is_none()
                    && w.parent_runtime_id == w.execution_placement.resolved_runtime_id
            })
            .ok_or_else(|| {
                anyhow::anyhow!("expected an active local work_id or native Coder session_id owned by this chat: {target}")
            })?;
        (worker.session_id, worker.work_id)
    };
    Ok(Member {
        address,
        session,
        execution,
    })
}

pub(super) async fn route(
    host: &MessageHost,
    profile: &str,
    session: &str,
    execution: &str,
    group_id: String,
    target: &str,
    previous: Option<&Message>,
) -> Result<(Route, String, Member)> {
    let (p, s, e) = (profile.to_owned(), session.to_owned(), execution.to_owned());
    let group = host
        .stored(move |store| store.member_group(&p, &s, &e, &group_id))
        .await?;
    let (from, to) = group.endpoints(session, execution, target, previous)?;
    for member in [from, to] {
        anyhow::ensure!(
            &resolve(host, profile, &group.owner, member.address.clone()).await? == member,
            "group assignment changed"
        );
    }
    Ok((
        Route {
            group_id: group.group_id.clone(),
            version: group.version.clone(),
            sender: from.address.target.clone(),
            notice: false,
        },
        from.name().to_owned(),
        to.clone(),
    ))
}

pub(super) async fn manage(
    host: &MessageHost,
    profile: String,
    session: String,
    turn: String,
    manager: bool,
    input: MessageInput,
) -> Result<Value> {
    anyhow::ensure!(
        input.workshop.is_none()
            && input.target.is_none()
            && input.message.is_none()
            && input.message_id.is_none(),
        "group actions use only group_id and members"
    );
    if matches!(input.action, MessageAction::Groups) {
        anyhow::ensure!(input.members.is_none(), "groups takes no members");
        return host
            .stored(move |store| {
                let groups = store.groups(
                    &profile,
                    &session,
                    &turn,
                    manager,
                    input.group_id.as_deref(),
                )?;
                let views: Vec<_> = groups.iter().map(|g| g.view(&session, &turn)).collect();
                Ok(json!({"groups": views}))
            })
            .await;
    }
    anyhow::ensure!(
        manager,
        "only the originating orchestrator can manage groups in a user turn"
    );
    let id = input.group_id.unwrap_or_default();
    anyhow::ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        "group_id must have 1-64 letters, digits, dots, dashes or underscores"
    );
    let mut members = Vec::new();
    if matches!(input.action, MessageAction::GroupSet) {
        let mut requested = input.members.unwrap_or_default();
        requested.sort_by(|a, b| a.target.cmp(&b.target));
        anyhow::ensure!(
            (2..=64).contains(&requested.len())
                && requested.windows(2).all(|w| w[0].target != w[1].target),
            "supply the full roster of 2-64 distinct members"
        );
        for address in requested {
            anyhow::ensure!(
                address.target.len() <= 192
                    && address.name.as_ref().is_none_or(|n| !n.trim().is_empty()
                        && n.len() <= 80
                        && !n.chars().any(char::is_control)),
                "invalid member ID or name"
            );
            members.push(resolve(host, &profile, &session, address).await?);
        }
    } else {
        anyhow::ensure!(input.members.is_none(), "group_close takes no members");
    }
    let result = host
        .stored(move |store| store.set_group(&profile, &session, &turn, &id, members))
        .await?;
    host.wake.notify_one();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_messaging::channels::Admission;

    fn member(target: &str) -> Member {
        let coder = target.starts_with("ses_peer_");
        Member {
            address: MemberInput {
                target: target.into(),
                name: Some(format!("role-{target}")),
            },
            session: if coder { target } else { "chat" }.into(),
            execution: if coder {
                format!("run-{target}")
            } else {
                target.into()
            },
        }
    }

    fn direct(group: &Group, from: &str, to: &str) -> Message {
        let a = member(from);
        let (sender, target) = group.endpoints(&a.session, &a.execution, to, None).unwrap();
        let mut m = Message::local(
            "alice",
            &sender.session,
            &sender.execution,
            &target.session,
            "question".into(),
        );
        m.group = Some(Route {
            group_id: group.group_id.clone(),
            version: group.version.clone(),
            sender: from.into(),
            notice: false,
        });
        m.target_execution = Some(target.execution.clone());
        m
    }

    #[test]
    fn twenty_members_receive_private_notices_and_retry_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = MessageStore::new(dir.path().join("messages"));
        let members: Vec<_> = (0..20).map(|i| member(&format!("work-{i}"))).collect();
        for _ in 0..2 {
            store
                .set_group("alice", "chat", "turn", "studio", members.clone())
                .unwrap();
        }
        assert!(store.inbox("alice", "chat", "turn").unwrap().is_empty());
        assert!(store.inbox("alice", "chat", "outsider").unwrap().is_empty());
        assert!(
            store
                .member_group("bob", "chat", "work-1", "studio")
                .is_err()
        );
        assert!(
            store
                .member_group("alice", "other", "work-1", "studio")
                .is_err()
        );
        assert!(
            store
                .member_group("alice", "chat", "outsider", "studio")
                .is_err()
        );
        for m in members {
            let msgs = store.inbox("alice", "chat", &m.execution).unwrap();
            assert_eq!(msgs.len(), 1);
            assert!(msgs[0].group.as_ref().unwrap().notice);
        }
        let group = store
            .member_group("alice", "chat", "work-1", "studio")
            .unwrap();
        assert!(group.endpoints("chat", "work-1", "work-1", None).is_err());
        assert!(group.endpoints("chat", "work-1", "outsider", None).is_err());
        let send = direct(&group, "work-1", "work-2");
        let queued = store
            .enqueue_agent(send.clone(), "key", Admission::Assignment)
            .unwrap();
        assert_eq!(
            queued.id,
            store
                .enqueue_agent(send, "key", Admission::Assignment)
                .unwrap()
                .id
        );
        assert!(store.inbox("alice", "chat", "work-3").unwrap().is_empty());
        assert!(!queued.group_endpoint("chat", "work-3"));
        let got = store.inbox("alice", "chat", "work-2").unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].session_event("work-2").payload["sender"], "work-1");
        assert!(
            group
                .endpoints("chat", "work-3", "work-1", Some(&got[0]))
                .is_err()
        );
        assert!(
            group
                .endpoints("chat", "work-2", "work-1", Some(&got[0]))
                .is_ok()
        );
        let mut reply = direct(&group, "work-2", "work-1");
        reply.in_reply_to = Some(queued.id.clone());
        store
            .enqueue_agent(reply, "reply", Admission::Assignment)
            .unwrap();
        assert_eq!(
            store.inbox("alice", "chat", "work-1").unwrap()[0].root_id,
            queued.root_id
        );
    }

    #[test]
    fn mixed_group_replacement_close_and_reuse_revoke_old_routes() {
        let dir = tempfile::tempdir().unwrap();
        let store = MessageStore::new(dir.path().join("messages"));
        let members = vec![member("work-1"), member("ses_peer_a"), member("ses_peer_b")];
        store
            .set_group("alice", "chat", "turn", "studio", members.clone())
            .unwrap();
        let old = store
            .member_group("alice", "ses_peer_a", "run-ses_peer_a", "studio")
            .unwrap();
        assert!(
            old.endpoints("ses_peer_a", "new", "ses_peer_b", None)
                .is_err()
        );
        let queued = store
            .enqueue_agent(
                direct(&old, "ses_peer_a", "ses_peer_b"),
                "send",
                Admission::Assignment,
            )
            .unwrap();
        let send = direct(&old, "work-1", "ses_peer_a");
        store
            .enqueue_agent(send.clone(), "mixed", Admission::Assignment)
            .unwrap();
        let received = store
            .inbox("alice", "ses_peer_a", "run-ses_peer_a")
            .unwrap();
        assert_eq!(received.len(), 2);
        assert!(
            old.endpoints("ses_peer_a", "run-ses_peer_a", "work-1", Some(&received[1]))
                .is_ok()
        );
        store
            .set_group("alice", "chat", "turn", "studio", members[..2].to_vec())
            .unwrap();
        assert!(
            store
                .member_group("alice", "ses_peer_b", "run-ses_peer_b", "studio")
                .is_err()
        );
        assert_eq!(
            store.get(&queued.id).unwrap().unwrap().status,
            MessageStatus::Failed
        );
        assert!(
            store
                .inbox("alice", "ses_peer_b", "run-ses_peer_b")
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .enqueue_agent(send.clone(), "race", Admission::Assignment)
                .is_err()
        );
        let new = store
            .member_group("alice", "ses_peer_a", "run-ses_peer_a", "studio")
            .unwrap();
        assert!(
            new.endpoints("ses_peer_a", "run-ses_peer_a", "work-1", Some(&received[1]))
                .is_err()
        );
        store
            .set_group("alice", "chat", "turn", "studio", vec![])
            .unwrap();
        assert!(
            store
                .member_group("alice", "chat", "work-1", "studio")
                .is_err()
        );
        let mut ordinary = send;
        ordinary.group = None;
        assert!(
            store
                .enqueue_agent(ordinary, "unrelated", Admission::Existing)
                .is_err()
        );
    }
}
