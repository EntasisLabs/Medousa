//! Saved SSH servers. The workshop holds their keys and starts `ssh`; this
//! lists what it knows and opens a pane on one, through the terminal's own
//! client so a server always belongs to the workshop its pane runs on.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Server {
    pub id: String,
    pub name: String,
    /// `user@host`, with the port when it isn't the usual one.
    pub address: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Servers {
    #[default]
    Unknown,
    Loading,
    Ready(Vec<Server>),
    Failed(String),
}

/// A session the workshop started for a saved server.
pub(super) fn remote(v: &Value) -> bool {
    v["root_kind"].as_str() == Some("ssh")
        && v["session_id"].as_str().is_some_and(|s| !s.is_empty())
}

pub(super) async fn list(client: &MedousaClient) -> Result<Vec<Server>, String> {
    let value: Value = client
        .http()
        .get("/v1/ssh/targets")
        .await
        .map_err(|_| "Could not load saved servers")?;
    Ok(value["targets"]
        .as_array()
        .ok_or("Malformed saved server list")?
        .iter()
        .filter_map(|t| {
            let (user, host) = (t["username"].as_str()?, t["host"].as_str()?);
            let port = t["port"].as_u64().filter(|p| *p != 22);
            Some(Server {
                id: t["target_id"].as_str()?.into(),
                name: t["name"].as_str().unwrap_or(host).into(),
                address: format!(
                    "{user}@{host}{}",
                    port.map(|p| format!(":{p}")).unwrap_or_default()
                ),
            })
        })
        .collect())
}

/// Ask the workshop to start `ssh`; gives the session it started.
pub(super) async fn begin(client: &MedousaClient, server: &str) -> Result<String, String> {
    // Names this one request: the workshop never starts it twice.
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let key = format!("native-{}-{}-{}", std::process::id(), at.as_nanos(), next());
    let value: Value = client
        .http()
        .post(
            "/v1/ssh/terminal",
            &json!({"target_id": server, "request_key": key}),
        )
        .await
        .map_err(|_| "SSH terminal not confirmed. Choose the server again to retry.")?;
    if let Some(error) = value["error"].as_str().filter(|e| !e.is_empty()) {
        return Err(error.into());
    }
    value["session_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "The workshop started no SSH session".into())
}

/// What is known of the saved servers.
pub fn servers(w: &World) -> Servers {
    w.resource::<ViewState>()
        .and_then(|s| s.0.as_ref())
        .map(|d| d.servers.clone())
        .unwrap_or_default()
}
/// Fetch them again, keeping what is listed until the answer arrives.
pub fn load_servers(w: &mut World) {
    let asked = w
        .resource::<Service>()
        .and_then(|s| s.servers.as_ref())
        .is_some_and(|tx| tx.try_send(()).is_ok());
    if let Some(d) = w.resource_mut::<ViewState>().and_then(|s| s.0.as_mut()) {
        match (&d.servers, asked) {
            (Servers::Ready(_), _) => {}
            (_, true) => d.servers = Servers::Loading,
            (Servers::Loading, false) => {}
            (_, false) => {
                d.servers = Servers::Failed("Saved servers need a connected local workshop".into());
            }
        }
    }
}
/// Open a pane on `server`.
pub fn workspace_server(w: &mut World, server: &Server) -> Option<u64> {
    if !w
        .resource::<Service>()
        .is_some_and(|s| s.servers.is_some() && !s.tx.is_closed())
    {
        return None;
    }
    let mut d = w.resource_mut::<ViewState>()?.0.take()?;
    let id = (d.panes.len() < 32).then(|| {
        let id = add_tab(w, &mut d, String::new(), None);
        let p = d.panes.get_mut(&id).unwrap();
        p.name = format!("SSH · {}", server.name);
        p.server = Some(server.id.clone());
        connect(w, &mut d, id, true);
        id
    });
    w.resource_mut::<ViewState>().unwrap().0 = Some(d);
    id
}
#[cfg(test)]
pub fn set_servers(w: &mut World, servers: Servers) {
    w.resource_mut::<ViewState>()
        .and_then(|s| s.0.as_mut())
        .unwrap()
        .servers = servers;
}
