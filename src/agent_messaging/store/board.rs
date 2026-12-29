//! Read an owner's group conversations without consuming the agent inbox.
use super::*;
use crate::agent_messaging::{HOST, groups::Group};
use crate::request_principal::{PrincipalKind, RequestPrincipal};
use axum::{Extension, Json, extract::Query, http::StatusCode};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BoardQuery {
    channel: Option<String>,
    before: Option<i64>,
}

pub(crate) async fn read(
    Extension(principal): Extension<RequestPrincipal>,
    Query(q): Query<BoardQuery>,
) -> Result<Json<Value>, StatusCode> {
    if !matches!(
        principal.kind(),
        PrincipalKind::LocalApp | PrincipalKind::Root | PrincipalKind::Portal
    ) {
        return Err(StatusCode::FORBIDDEN);
    }
    if q.channel
        .as_ref()
        .is_some_and(|v| v.len() != 32 || !v.bytes().all(|c| c.is_ascii_hexdigit()))
        || q.before.is_some_and(|b| b <= 0 || q.channel.is_none())
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let host = HOST.get().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let owner = host.state.workshop_identity_user_id();
    host.stored(move |store| {
        let profile = match principal.profile_id() {
            Some(profile) => Some(profile.to_owned()),
            None if principal.kind() == PrincipalKind::Portal => {
                crate::request_principal::personal_portal_workshop_owner(
                    &principal,
                    crate::shared_mode::is_shared_mode(),
                )
            }
            None => Some(owner),
        };
        let Some(profile) = profile else {
            return Ok(None);
        };
        let mut visible = std::collections::HashMap::new();
        store
            .board(
                &profile,
                q,
                |id| {
                    *visible.entry(id.to_string()).or_insert_with(|| {
                        crate::session_history::session_visible_to_profile(id, &profile)
                    })
                },
                crate::session_history::display_name,
            )
            .map(Some)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map(Json)
    .ok_or(StatusCode::FORBIDDEN)
}

impl MessageStore {
    fn board(
        &self,
        profile: &str,
        q: BoardQuery,
        mut visible: impl FnMut(&str) -> bool,
        title: impl Fn(&str) -> Option<String>,
    ) -> Result<Value> {
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        let mut rosters = tx.prepare(
            "SELECT roster,closed FROM (
               SELECT roster,0 AS closed,rowid AS seq FROM agent_message_groups WHERE profile=?1
               UNION ALL
               SELECT roster,1,rowid FROM agent_message_group_history WHERE profile=?1
             ) ORDER BY closed,seq DESC LIMIT 128",
        )?;
        let mut channels = Vec::new();
        let mut selected = None;
        for row in rosters.query_map([profile], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
        })? {
            let (raw, closed) = row?;
            let g: Group = serde_json::from_str(&raw)?;
            if !visible(&g.owner) || !g.members.iter().all(|m| visible(&m.session)) {
                continue;
            }
            let count:i64=tx.query_row("SELECT count(*) FROM agent_messages WHERE profile_id=?1 AND json_extract(payload,'$.group.version')=?2 AND json_extract(payload,'$.group.notice')=0",params![profile,g.version],|r|r.get(0))?;
            channels.push(json!({"id":g.version,"name":g.group_id,"chat":title(&g.owner),"closed":closed,"count":count,"members":g.members.len()}));
            if selected.is_none() && q.channel.as_ref().is_none_or(|v| v == &g.version) {
                selected = Some(g);
            }
        }
        let mut posts = Vec::new();
        let mut older = None;
        let mut members = vec![];
        if let Some(g) = &selected {
            members = g.members.iter().map(|m| m.name()).collect();
            let mut messages=tx.prepare("SELECT rowid,payload FROM agent_messages WHERE profile_id=?1 AND json_extract(payload,'$.group.version')=?2 AND json_extract(payload,'$.group.notice')=0 AND rowid<?3 ORDER BY rowid DESC LIMIT 101")?;
            let mut cursor = None;
            for row in messages.query_map(
                params![profile, g.version, q.before.unwrap_or(i64::MAX)],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )? {
                let (seq, raw) = row?;
                if posts.len() == 100 {
                    older = cursor;
                    break;
                }
                let m = decode(&raw)?;
                cursor = Some(seq);
                posts.push(json!({"id":m.id,"parent":m.in_reply_to,"from":m.source_name,"to":m.target_name,"body":m.body,"at":m.created_at,"status":m.status}));
            }
            posts.reverse();
        }
        Ok(
            json!({"channels":channels,"selected":selected.as_ref().map(|g|&g.version),"members":members,"messages":posts,"older":older}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_messaging::groups::{Member, MemberInput, Route};
    #[test]
    fn board_is_profile_scoped_non_consuming_and_keeps_closed_threads() {
        let dir = tempfile::tempdir().unwrap();
        let store = MessageStore::new(dir.path().join("inbox"));
        let members = ["one", "two"].map(|n| Member {
            address: MemberInput {
                target: n.into(),
                name: None,
            },
            session: "parent".into(),
            execution: n.into(),
        });
        store
            .set_group("alice", "parent", "owner", "lighting", members.to_vec())
            .unwrap();
        let group = store
            .member_group("alice", "parent", "one", "lighting")
            .unwrap();
        let board = |profile: &str, allowed: bool, before: Option<i64>| {
            store
                .board(
                    profile,
                    BoardQuery {
                        channel: Some(group.version.clone()),
                        before,
                    },
                    |_| allowed,
                    |_| Some("Scene".into()),
                )
                .unwrap()
        };
        assert_eq!(board("alice", true, None)["messages"], json!([]));
        let mut prev = None;
        for index in 0..101 {
            let (from, to) = if index % 2 == 0 {
                ("one", "two")
            } else {
                ("two", "one")
            };
            let mut m = Message::local("alice", "parent", from, "parent", format!("body {index}"));
            m.target_execution = Some(to.into());
            m.in_reply_to = prev;
            m.group = Some(Route {
                group_id: "lighting".into(),
                version: group.version.clone(),
                sender: from.into(),
                notice: false,
            });
            let msg = store
                .enqueue_agent(m, &index.to_string(), Admission::Assignment)
                .unwrap();
            prev = Some(msg.id);
            if index < 100 {
                store.inbox("alice", "parent", to).unwrap();
            }
        }
        let page = board("alice", true, None);
        assert_eq!(page["messages"].as_array().unwrap().len(), 100);
        let older = board("alice", true, Some(page["older"].as_i64().unwrap()));
        assert_eq!(older["messages"][0]["id"], page["messages"][0]["parent"]);
        assert_eq!(older["messages"][0]["body"], "body 0");
        assert_eq!(board("bob", true, None)["channels"], json!([]));
        assert_eq!(board("alice", false, None)["messages"], json!([]));
        assert_eq!(store.inbox("alice", "parent", "two").unwrap().len(), 1);
        store
            .set_group("alice", "parent", "owner", "lighting", vec![])
            .unwrap();
        let archived = board("alice", true, None);
        assert_eq!(archived["channels"][0]["closed"], true);
        assert_eq!(archived["channels"][0]["count"], 101);
    }
}
