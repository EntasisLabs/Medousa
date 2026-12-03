//! Workshop-owned human PTYs. The renderer is offline: never spawn a device shell.
//! Each attachment has an ordered bounded mailbox; dropping it only detaches.
use crate::native_style as visual;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use medousa_sdk::MedousaClient;
use rndr_core::*;
use rndr_ui::{
    Typography, UiId,
    controls::HostIntent,
    tabs::{
        TabId, TabSpec, TabStrip, TabStripEvent, TabStripEventKind, TabStripHandle, TabStripProps,
    },
    text,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderValue, header::AUTHORIZATION},
        protocol::WebSocketConfig,
    },
};

const REFRESH: u64 = 0x5445_0001;
const RECONNECT: u64 = 0x5445_0002;
const NEW: u64 = 0x5445_0003;
const CLOSE: u64 = 0x5445_0004;
const STRIP: u64 = 0x5445_0005;
const GENERAL: u64 = 0x5445_0006;
#[path = "terminal_panes.rs"]
mod panes;
pub use panes::{fit_headings, install};
#[path = "terminal_menus.rs"]
mod context;
pub use context::workspace_menu;
#[path = "terminal_servers.rs"]
mod servers;
#[cfg(test)]
pub use servers::set_servers;
pub use servers::{Server, Servers, load_servers, servers, workspace_server};
const FONT: f32 = 13.5;
const DRAG_RESIZE_INTERVAL: Duration = Duration::from_millis(33);
/// A shell that ended the way people end one: its pane closes with it.
const LEFT: &str = "Shell exited (0). Use New shell explicitly.";
fn next() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x5446_0000);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[derive(Clone)]
struct Wake;
impl Event for Wake {}
enum Frame {
    Input(Vec<u8>),
    Resize(u16, u16),
}
struct Open {
    replay: Option<rndr_term::TerminalReplay>,
    tab: u64,
    folder_cwd: Option<String>,
    /// The saved server a fresh session is for.
    server: Option<String>,
    // Empty means a daemon-root shell, never an implicit Forge undertaking.
    work: String,
    generation: u64,
    session: Option<String>,
    create: bool,
    fresh: bool,
    frames: mpsc::Receiver<Frame>,
    cancelled: oneshot::Receiver<()>,
}
enum Fact {
    Bound {
        session: String,
        cwd: String,
    },
    Connected {
        session: String,
        cwd: String,
    },
    Output(Vec<u8>),
    Restored(rndr_term::TerminalReplay),
    ResizeAck,
    Foreground {
        program: String,
        folder: Option<String>,
    },
    End(String),
    Catalog(Result<(Vec<Value>, Vec<Value>), String>),
    Servers(Result<Vec<Server>, String>),
    /// A shell was asked to end, and whether it did.
    Ended {
        session: String,
        done: bool,
    },
}
struct Update {
    tab: u64,
    work: String,
    generation: u64,
    fact: Fact,
}

fn drain_updates(rx: &mut mpsc::Receiver<Update>) -> Vec<Update> {
    let mut updates: Vec<Update> = Vec::new();
    for _ in 0..64 {
        let Ok(update) = rx.try_recv() else { break };
        // Each feed publishes the grid. Join consecutive reads from the same
        // attachment so partial redraws within this frame are painted once.
        if let Some(last) = updates.last_mut()
            && last.tab == update.tab
            && last.generation == update.generation
            && last.work == update.work
            && let (Fact::Output(previous), Fact::Output(bytes)) = (&mut last.fact, &update.fact)
        {
            previous.extend_from_slice(bytes);
        } else {
            updates.push(update);
        }
    }
    updates
}

struct Service {
    tx: mpsc::Sender<Open>,
    discover: Option<mpsc::Sender<u64>>,
    /// Shells to end, by session.
    end: Option<mpsc::Sender<String>>,
    /// Asks for the saved SSH servers.
    servers: Option<mpsc::Sender<()>>,
    rx: Mutex<mpsc::Receiver<Update>>,
    _wake: Feed<Wake>,
}

/// A session a pane may hold. Discovery only ever picks human shells; an SSH
/// session is reached by the exact id its own pane was given.
fn bindable(v: &Value, work: &str) -> bool {
    human(v, work) || work.is_empty() && servers::remote(v)
}
/// Matches only human workspace shells, never Forge/task/SSH sessions.
fn human(v: &Value, work: &str) -> bool {
    (if work.is_empty() {
        v["root_kind"].as_str() == Some("scripts") && v["work_id"].is_null()
    } else {
        v["root_kind"].as_str() == Some("workspace") && v["work_id"].as_str() == Some(work)
    }) && v["argv"].as_array().is_some_and(|a| a.is_empty())
        && v["session_id"].as_str().is_some_and(|s| !s.is_empty())
}
fn active_human(v: &Value) -> bool {
    human(v, v["work_id"].as_str().unwrap_or_default()) && v["exited"].as_bool() == Some(false)
}
fn open_project(v: &Value) -> bool {
    v["id"].as_str().is_some_and(|id| !id.is_empty())
        && matches!(
            v["state"].as_str(),
            Some(
                "draft"
                    | "provisioning"
                    | "ready"
                    | "executing"
                    | "sealing"
                    | "awaiting_review"
                    | "applying_decision"
            )
        )
}
fn creation(work: &str) -> (&'static str, Value) {
    if work.is_empty() {
        ("/v1/sessions/shell", json!({"cols":80,"rows":24}))
    } else {
        (
            "/v1/sessions/workspace-shell",
            json!({"work_id":work,"cols":80,"rows":24}),
        )
    }
}
fn choose(list: &Value, work: &str, bound: Option<&str>) -> Result<Option<Value>, String> {
    let sessions = list["sessions"]
        .as_array()
        .ok_or("Malformed workshop session list")?;
    if let Some(id) = bound {
        return sessions
            .iter()
            .find(|v| v["session_id"].as_str() == Some(id))
            .filter(|v| bindable(v, work))
            .cloned()
            .map(Some)
            .ok_or_else(|| {
                "Bound human shell no longer available. Use New shell explicitly.".into()
            });
    }
    let mut eligible: Vec<_> = sessions
        .iter()
        .filter(|v| human(v, work) && v["exited"].as_bool() == Some(false))
        .collect();
    // Stable selection independent of server hash-map iteration order.
    eligible.sort_by_key(|v| v["session_id"].as_str().unwrap_or_default());
    Ok(eligible.first().map(|v| (*v).clone()))
}
fn request(
    origin: &str,
    session: &str,
    token: &str,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, String> {
    let origin = medousa_desktop_host::connection::local_url(origin)?;
    let mut url = reqwest::Url::parse(origin.as_str()).map_err(|_| "Invalid workshop origin")?;
    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .map_err(|_| "Invalid workshop scheme")?;
    url.set_path(&format!(
        "/v1/sessions/shell/{}",
        urlencoding::encode(session)
    ));
    url.set_query(None);
    url.set_fragment(None);
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| "Invalid terminal route")?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| "Invalid workshop credential")?;
    auth.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, auth);
    Ok(request)
}

pub fn start(
    w: &mut World,
    client: Arc<MedousaClient>,
    origin: String,
    data_dir: std::path::PathBuf,
) {
    let (tx, mut opens) = mpsc::channel::<Open>(8);
    let (discover, mut discoveries) = mpsc::channel::<u64>(1);
    let (end, mut ends) = mpsc::channel::<String>(8);
    let (servers, mut server_asks) = mpsc::channel::<()>(1);
    let (updates, rx) = mpsc::channel::<Update>(64);
    let (wake, sender) = feed::open(w, FeedConfig::latest());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("terminal runtime");
        runtime.block_on(async move {
            let catalog_client = client.clone();
            let catalog_updates = updates.clone();
            let catalog_sender = sender.clone();
            tokio::spawn(async move {
                while let Some(generation) = discoveries.recv().await {
                    let fact = Fact::Catalog(discover_catalog(&catalog_client).await);
                    let _ = publish(
                        &catalog_updates,
                        &catalog_sender,
                        Update {
                            tab: 0,
                            work: String::new(),
                            generation,
                            fact,
                        },
                    )
                    .await;
                }
            });
            let end_client = client.clone();
            let end_updates = updates.clone();
            let end_sender = sender.clone();
            tokio::spawn(async move {
                while let Some(session) = ends.recv().await {
                    let route = format!(
                        "/v1/sessions/shell/{}/signal",
                        urlencoding::encode(&session)
                    );
                    let done = end_client
                        .http()
                        .post::<Value, _>(&route, &json!({"signal": "destroy"}))
                        .await
                        .is_ok();
                    let _ = publish(
                        &end_updates,
                        &end_sender,
                        Update {
                            tab: 0,
                            work: String::new(),
                            generation: 0,
                            fact: Fact::Ended { session, done },
                        },
                    )
                    .await;
                }
            });
            let server_client = client.clone();
            let server_updates = updates.clone();
            let server_sender = sender.clone();
            tokio::spawn(async move {
                while server_asks.recv().await.is_some() {
                    let fact = Fact::Servers(servers::list(&server_client).await);
                    let _ = publish(
                        &server_updates,
                        &server_sender,
                        Update {
                            tab: 0,
                            work: String::new(),
                            generation: 0,
                            fact,
                        },
                    )
                    .await;
                }
            });
            while let Some(open) = opens.recv().await {
                let client = client.clone();
                let origin = origin.clone();
                let data_dir = data_dir.clone();
                let updates = updates.clone();
                let sender = sender.clone();
                tokio::spawn(async move {
                    let work = open.work.clone();
                    let tab = open.tab;
                    let generation = open.generation;
                    let result = attach(&client, &origin, &data_dir, open, &updates, &sender).await;
                    let _ = publish(
                        &updates,
                        &sender,
                        Update {
                            tab,
                            work,
                            generation,
                            fact: Fact::End(result.err().unwrap_or_else(|| {
                                "Disconnected — reconnect explicitly. Input is not replayed.".into()
                            })),
                        },
                    )
                    .await;
                });
            }
        });
    });
    w.insert_resource(Service {
        discover: Some(discover),
        end: Some(end),
        servers: Some(servers),
        tx,
        rx: Mutex::new(rx),
        _wake: wake,
    });
    activate(w);
}
async fn publish(
    tx: &mpsc::Sender<Update>,
    wake: &feed::Sender<Wake>,
    update: Update,
) -> Result<(), String> {
    tx.send(update)
        .await
        .map_err(|_| "Terminal window closed")?;
    let _ = wake.try_send(Wake);
    Ok(())
}
async fn attach(
    client: &MedousaClient,
    origin: &str,
    data_dir: &std::path::Path,
    mut open: Open,
    tx: &mpsc::Sender<Update>,
    wake: &feed::Sender<Wake>,
) -> Result<(), String> {
    medousa_desktop_host::connection::local_url(origin)?;
    if !matches!(
        open.cancelled.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ) {
        return Ok(());
    }
    let started = match &open.server {
        Some(server) if open.fresh => Some(servers::begin(client, server).await?),
        _ => None,
    };
    let list: Value = client.http().get("/v1/sessions/shell").await.map_err(
        |_| "Could not discover workshop shells. Check Connection and session host availability.",
    )?;
    let session = match if started.is_some() {
        choose(&list, &open.work, started.as_deref())?
    } else if open.fresh {
        None
    } else {
        choose(&list, &open.work, open.session.as_deref())?
    } {
        Some(v) => v,
        None if open.create => {
            let (route, mut body) = creation(&open.work);
            if let Some(cwd) = &open.folder_cwd {
                body["cwd"] = json!(cwd);
            }
            client.http().post::<_,Value>(route,&body).await.map_err(|_|"Shell creation not confirmed. Refresh sessions to discover it; creation is never automatically retried.")?
        }
        None => return Err("No running human shell found. Use New shell explicitly.".into()),
    };
    if !matches!(
        open.cancelled.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ) {
        return Ok(());
    }
    if !bindable(&session, &open.work) {
        return Err("Workshop returned a different shell authority".into());
    }
    if session["exited"].as_bool() == Some(true) {
        return Err(format!(
            "Shell exited ({}). Use New shell explicitly.",
            session["exit_code"]
        ));
    }
    let id = session["session_id"]
        .as_str()
        .ok_or("Missing shell identity")?;
    // Retain exact identity even if authentication/attachment subsequently fails.
    publish(
        tx,
        wake,
        Update {
            tab: open.tab,
            work: open.work.clone(),
            generation: open.generation,
            fact: Fact::Bound {
                session: id.to_owned(),
                cwd: session["cwd"].as_str().unwrap_or_default().into(),
            },
        },
    )
    .await?;
    let secret = medousa_local_credential::load_home_local_secret(data_dir)
        .map_err(|_| "Workshop credential unavailable")?;
    let req = request(origin, id, secret.token())?;
    let (ws, _) = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        connect_async_with_config(
            req,
            Some(
                WebSocketConfig::default()
                    .max_message_size(Some(1024 * 1024))
                    .max_frame_size(Some(1024 * 1024)),
            ),
            false,
        ),
    )
    .await
    .map_err(|_| "Terminal connection timed out")?
    .map_err(|_| "Terminal connection failed. Check workshop authentication and session host.")?;
    publish(
        tx,
        wake,
        Update {
            tab: open.tab,
            work: open.work.clone(),
            generation: open.generation,
            fact: Fact::Connected {
                session: id.to_owned(),
                cwd: session["cwd"].as_str().unwrap_or_default().into(),
            },
        },
    )
    .await?;
    bridge(ws, &mut open, tx, wake).await
}
async fn bridge<S>(
    mut ws: tokio_tungstenite::WebSocketStream<S>,
    open: &mut Open,
    tx: &mpsc::Sender<Update>,
    wake: &feed::Sender<Wake>,
) -> Result<(), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    loop {
        tokio::select! {
            biased;
            _ = &mut open.cancelled => return Ok(()),
            frame=open.frames.recv()=>{
                let Some(frame)=frame else {let _=ws.close(None).await;return Ok(());};
                if let Frame::Resize(cols, rows) = &frame
                    && let Some(replay) = &mut open.replay
                {
                    replay.resize(*cols, *rows);
                }
                let value=match frame {Frame::Input(bytes)=>json!({"type":"stdin","data":STANDARD.encode(bytes)}), Frame::Resize(cols,rows)=>json!({"type":"resize","cols":cols.max(2),"rows":rows.max(1)})};
                tokio::time::timeout(std::time::Duration::from_secs(10), ws.send(Message::Text(value.to_string().into()))).await.map_err(|_|"Terminal write timed out. Input will not be replayed.")?.map_err(|_|"Disconnected. Input delivery unconfirmed; it will not be replayed.")?;
            }
            message=ws.next()=>{
                let message = match message {
                    Some(Ok(Message::Text(text))) => match decode_text(&text)? {
                        Some(message) => message,
                        None => continue,
                    },
                    Some(Ok(Message::Binary(bytes))) => ShellMessage::Live(Fact::Output(bytes.to_vec())),
                    Some(Ok(Message::Ping(bytes))) => { ws.send(Message::Pong(bytes)).await.map_err(|_| "Terminal disconnected")?; continue; }
                    Some(Ok(Message::Pong(_))) => continue,
                    _ => return Err("Disconnected — reconnect explicitly. Input is not replayed.".into()),
                };
                open.receive(message, tx, wake).await?;
            }
        }
    }
}
impl Open {
    fn update(&self, fact: Fact) -> Update {
        Update {
            tab: self.tab,
            work: self.work.clone(),
            generation: self.generation,
            fact,
        }
    }

    async fn receive(
        &mut self,
        message: ShellMessage,
        tx: &mpsc::Sender<Update>,
        wake: &feed::Sender<Wake>,
    ) -> Result<(), String> {
        // Current hosts send ready after history. Earlier hosts acknowledge the
        // first resize after replay, and the oldest stream raw live output.
        if !matches!(message, ShellMessage::Sequenced(_))
            && let Some(replay) = self.replay.take()
        {
            publish(tx, wake, self.update(Fact::Restored(replay))).await?;
        }
        let fact = match message {
            ShellMessage::Ready => return Ok(()),
            ShellMessage::Sequenced(bytes) => {
                if let Some(replay) = &mut self.replay {
                    replay.feed(&bytes);
                    return Ok(());
                }
                Fact::Output(bytes)
            }
            ShellMessage::Live(Fact::End(message)) => return Err(message),
            ShellMessage::Live(fact) => fact,
        };
        publish(tx, wake, self.update(fact)).await
    }
}
enum ShellMessage {
    Ready,
    Sequenced(Vec<u8>),
    Live(Fact),
}
fn decode_text(text: &str) -> Result<Option<ShellMessage>, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| "Malformed terminal message")?;
    Ok(match value["type"].as_str() {
        Some("ready") => Some(ShellMessage::Ready),
        Some("resize") => Some(ShellMessage::Live(Fact::ResizeAck)),
        Some("stdout") => {
            let bytes = STANDARD
                .decode(value["data"].as_str().ok_or("Missing terminal output")?)
                .map_err(|_| "Invalid terminal output encoding")?;
            Some(if value["sequence"].as_u64().is_some() {
                ShellMessage::Sequenced(bytes)
            } else {
                ShellMessage::Live(Fact::Output(bytes))
            })
        }
        Some("foreground") => {
            let now = &value["foreground"];
            now["program"].as_str().map(|program| {
                ShellMessage::Live(Fact::Foreground {
                    program: program.into(),
                    folder: now["cwd"].as_str().map(str::to_owned),
                })
            })
        }
        Some("exit") => Some(ShellMessage::Live(Fact::End(format!(
            "Shell exited ({}). Use New shell explicitly.",
            value["exit_code"]
        )))),
        Some("error") => {
            return Err(format!(
                "Terminal protocol error: {}",
                value["message"].as_str().unwrap_or("unknown error")
            ));
        }
        _ => None,
    })
}

async fn discover_catalog(client: &MedousaClient) -> Result<(Vec<Value>, Vec<Value>), String> {
    let list: Value = client
        .http()
        .get("/v1/sessions/shell")
        .await
        .map_err(|_| "Could not discover workshop shells")?;
    let mut sessions: Vec<Value> = list["sessions"]
        .as_array()
        .ok_or("Malformed workshop session list")?
        .iter()
        .filter(|s| active_human(s))
        .cloned()
        .collect();
    sessions.sort_by_key(|s| s["session_id"].as_str().unwrap_or_default().to_owned());
    let mut projects = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    loop {
        let mut query = vec![("limit", "256".to_owned())];
        if let Some(c) = cursor.take() {
            query.push(("cursor", c));
        }
        let value: Value = client
            .http()
            .get_query("/v1/forge/items", &query)
            .await
            .map_err(|_| "Could not discover undertakings")?;
        let items = value
            .as_array()
            .or_else(|| value["items"].as_array())
            .ok_or("Malformed undertaking list")?;
        projects.extend(
            items
                .iter()
                .filter(|p| p["id"].as_str().is_some_and(|s| !s.is_empty()))
                .cloned(),
        );
        if value["truncated"].as_bool() != Some(true) {
            break;
        }
        let c = value["next_cursor"]
            .as_str()
            .ok_or("Missing undertaking cursor")?
            .to_owned();
        if !seen.insert(c.clone()) || seen.len() > 64 {
            return Err("Undertaking discovery pagination limit".into());
        }
        cursor = Some(c);
    }
    Ok((projects, sessions))
}
#[derive(Default)]
struct ResizeFlow {
    next_preview: Duration,
    outstanding: usize,
    acknowledges: bool,
    dragging: bool,
}

struct Pane {
    folder_cwd: Option<String>,
    /// The saved server it was opened on.
    server: Option<String>,
    /// Where a new shell should step to once it answers.
    start_in: Option<String>,
    /// What it runs and where, as the session host reports it.
    program: Option<String>,
    here: Option<String>,
    /// The title its program set.
    title: String,
    /// Finished something or rang while out of sight.
    unseen: bool,
    /// Its program took a mouse press this frame.
    clicked: bool,
    entity: Entity,
    name: String,
    work: String,
    generation: u64,
    session: Option<String>,
    cwd: String,
    status: String,
    connected: bool,
    frames: Option<mpsc::Sender<Frame>>,
    cancel: Option<oneshot::Sender<()>>,
    size: Option<(u16, u16)>,
    resize_flow: ResizeFlow,
}
#[derive(Default)]
struct ViewState(Option<View>);
struct View {
    sidebar: Entity,
    header: Entity,
    tabs: Entity,
    body: Entity,
    empty: Entity,
    /// Holds attached emulators that no card is showing.
    park: Entity,
    stage: panes::Stage,
    tabs_open: Vec<panes::Tab>,
    /// Where the next pane goes: beside this one, or in a tab of its own.
    place: Option<(u64, crate::multiplexer_model::Edge)>,
    /// Give the selected pane the keyboard once it can take it.
    want_focus: bool,
    strip: Option<TabStripHandle>,
    panes: HashMap<u64, Pane>,
    order: Vec<u64>,
    selected: Option<u64>,
    workspace_visible: HashSet<u64>,
    work: Option<String>,
    projects: Vec<Value>,
    sessions: Vec<Value>,
    servers: Servers,
    names: HashMap<String, String>,
    next_shell: usize,
    actions: HashMap<u64, Action>,
    discovery: Option<u64>,
    catalog_dirty: bool,
    status: String,
    redraw: bool,
}
#[derive(Clone)]
enum Action {
    NewWork(String),
    Attach(String, String),
}
fn column(w: &mut World, parent: Entity) -> Entity {
    let e = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::column()
    },));
    set_parent(w, e, parent);
    e
}
pub fn mount_view(w: &mut World, parent: Entity) {
    crate::ui::chrome::reset_terminal_tabs(w);
    let row = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::row()
    },));
    set_parent(w, row, parent);
    let sidebar = column(w, row);
    w.get_mut::<Layout>(sidebar).unwrap().width = Size::Px(250.);
    w.insert(sidebar, Scroll::default());
    visual::navigation_frame(w, sidebar);
    w.get_mut::<Layout>(sidebar).unwrap().padding = 12.;
    w.get_mut::<Layout>(sidebar).unwrap().gap = 2.;
    w.insert(sidebar, visual::SidebarPane);
    let main = column(w, row);
    crate::ui::chrome::frame_body(w, main);
    let header = column(w, main);
    w.get_mut::<Layout>(header).unwrap().padding = 12.;
    w.get_mut::<Layout>(header).unwrap().gap = 6.;
    w.get_mut::<Layout>(header).unwrap().height = Size::Hug;
    let tabs = column(w, main);
    w.get_mut::<Layout>(tabs).unwrap().height = Size::Hug;
    let body = column(w, main);
    // Landing shown while no shell is open; rebuilt with the sidebar.
    let empty = column(w, body);
    let park = column(w, body);
    w.insert(park, Hidden);
    w.insert(row, Context::new("Terminal"));
    w.insert_resource(ViewState(Some(View {
        sidebar,
        header,
        tabs,
        body,
        empty,
        park,
        stage: Default::default(),
        tabs_open: Vec::new(),
        place: None,
        want_focus: false,
        strip: None,
        panes: HashMap::new(),
        order: Vec::new(),
        selected: None,
        workspace_visible: HashSet::new(),
        work: None,
        projects: Vec::new(),
        sessions: Vec::new(),
        servers: Servers::Unknown,
        names: HashMap::new(),
        next_shell: 1,
        actions: HashMap::new(),
        discovery: None,
        catalog_dirty: false,
        status: String::new(),
        redraw: true,
    })));
}
pub fn focused(w: &World) -> bool {
    w.resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| w.has::<rndr_term::Terminal>(e))
}
fn unfocus(w: &mut World, e: Entity) {
    if let Some(f) = w.resource_mut::<Focus>()
        && f.entity == Some(e)
    {
        f.entity = None;
    }
}
fn input_enabled(w: &mut World, e: Entity, enabled: bool) {
    if enabled {
        w.insert(e, Focusable);
        w.insert(e, CapturesKeys);
    } else {
        w.remove::<Focusable>(e);
        w.remove::<CapturesKeys>(e);
        unfocus(w, e);
    }
}
fn refresh(w: &World, d: &mut View) {
    if d.discovery.is_some() {
        return;
    }
    let id = next();
    if w.resource::<Service>()
        .and_then(|s| s.discover.as_ref())
        .is_some_and(|tx| tx.try_send(id).is_ok())
    {
        d.discovery = Some(id);
    } else {
        d.status = "Terminal unavailable for this workshop. Local authenticated workshop connection required.".into();
    }
    d.redraw = true;
}
pub fn activate(w: &mut World) {
    if let Some(mut d) = w.resource_mut::<ViewState>().and_then(|s| s.0.take()) {
        refresh(w, &mut d);
        w.resource_mut::<ViewState>().unwrap().0 = Some(d);
    }
}
pub fn open_folder(w: &mut World, cwd: String) {
    let Some(mut d) = w.resource_mut::<ViewState>().and_then(|s| s.0.take()) else {
        return;
    };
    let id = add_tab(w, &mut d, String::new(), None);
    if let Some(pane) = d.panes.get_mut(&id) {
        pane.folder_cwd = Some(cwd);
    }
    connect(w, &mut d, id, true);
    d.redraw = true;
    w.resource_mut::<ViewState>().unwrap().0 = Some(d);
}
pub fn open_work(w: &mut World, work: String) {
    if let Some(d) = w.resource_mut::<ViewState>().and_then(|s| s.0.as_mut()) {
        d.work = Some(work);
        d.redraw = true;
    }
}
/// Retained shell attachments in tab order: id, friendly title, entity, work, session.
/// Entities may be reparented; the transport and terminal emulator remain owned here.
pub fn workspace_panes(w: &World) -> Vec<(u64, String, Entity, String, Option<String>)> {
    let Some(d) = w.resource::<ViewState>().and_then(|s| s.0.as_ref()) else {
        return Vec::new();
    };
    d.order
        .iter()
        .filter_map(|id| {
            d.panes.get(id).map(|p| {
                (
                    *id,
                    p.name.clone(),
                    p.entity,
                    p.work.clone(),
                    p.session.clone(),
                )
            })
        })
        .collect()
}
pub fn workspace_selected(w: &World) -> Option<u64> {
    w.resource::<ViewState>()?.0.as_ref()?.selected
}
/// All retained terminals share this binding; source changes are guarded by can_rebind.
pub fn workspace_owner(w: &World) -> Option<String> {
    crate::workshops::binding(w, crate::surfaces::SurfaceId::Terminal).map(|b| b.authority)
}
/// Declare visible Workspace panes before tick. Pass [] when leaving Workspace.
/// The caller owns placement and must keep these entities alive when rebuilding groups.
pub fn workspace_show(w: &mut World, ids: &[u64]) {
    if let Some(d) = w.resource_mut::<ViewState>().and_then(|s| s.0.as_mut()) {
        d.workspace_visible = ids
            .iter()
            .copied()
            .filter(|id| d.panes.contains_key(id))
            .collect();
    }
}
/// Restore focused Terminal ownership without detaching or clearing emulator state.
pub fn workspace_restore(w: &mut World) {
    if let Some(d) = w.resource::<ViewState>().and_then(|s| s.0.as_ref()) {
        let homes: Vec<_> = d
            .panes
            .iter()
            .map(|(id, p)| (p.entity, d.stage.cards.get(id).map_or(d.park, |c| c.well)))
            .collect();
        for (entity, home) in homes {
            set_parent(w, entity, home);
        }
    }
    workspace_show(w, &[]);
}
/// Explicitly create a daemon-root shell; never implicitly select an undertaking.
pub fn workspace_new(w: &mut World) -> Option<u64> {
    let mut d = w.resource_mut::<ViewState>()?.0.take()?;
    let before = d.order.len();
    new_shell(w, &mut d, String::new());
    let id = (d.order.len() > before).then_some(d.selected).flatten();
    w.resource_mut::<ViewState>().unwrap().0 = Some(d);
    id
}
/// Attach a known shell, reusing an existing attachment without reconnecting it.
/// The daemon's normal human-shell validation remains authoritative.
pub fn workspace_attach(w: &mut World, work: String, session: String) -> Option<u64> {
    if session.is_empty() {
        return None;
    }
    let mut d = w.resource_mut::<ViewState>()?.0.take()?;
    let existing = d
        .panes
        .iter()
        .find(|(_, p)| p.work == work && p.session.as_ref() == Some(&session))
        .map(|(id, _)| *id);
    let id = if let Some(id) = existing {
        panes::select(&mut d, id);
        Some(id)
    } else if d.panes.len() < 32 && w.resource::<Service>().is_some_and(|s| !s.tx.is_closed()) {
        let id = add_tab(w, &mut d, work, Some(session));
        connect(w, &mut d, id, false);
        Some(id)
    } else {
        None
    };
    w.resource_mut::<ViewState>().unwrap().0 = Some(d);
    id
}
// Retain names across refresh and detach; catalog order is not shell identity.
fn shell_name(d: &mut View, session: Option<&str>) -> String {
    if let Some(name) = session.and_then(|id| d.names.get(id)) {
        return name.clone();
    }
    let name = format!("Shell {}", d.next_shell);
    d.next_shell += 1;
    if let Some(id) = session {
        d.names.insert(id.into(), name.clone());
    }
    name
}
fn add_tab(w: &mut World, d: &mut View, work: String, session: Option<String>) -> u64 {
    if let Some(existing) = session.as_ref().and_then(|s| {
        d.panes
            .iter()
            .find(|(_, p)| p.work == work && p.session.as_ref() == Some(s))
            .map(|(id, _)| *id)
    }) {
        panes::select(d, existing);
        return existing;
    }
    let name = shell_name(d, session.as_deref());
    let id = next();
    let e = column(w, d.park);
    d.panes.insert(
        id,
        Pane {
            folder_cwd: None,
            server: None,
            start_in: None,
            program: None,
            here: None,
            title: String::new(),
            unseen: false,
            clicked: false,
            entity: e,
            name,
            work,
            generation: 0,
            session,
            cwd: String::new(),
            status: String::new(),
            connected: false,
            frames: None,
            cancel: None,
            size: None,
            resize_flow: ResizeFlow::default(),
        },
    );
    d.order.push(id);
    let beside = d.place.take().is_some_and(|(pane, edge)| {
        d.tabs_open
            .iter_mut()
            .any(|tab| tab.root.split(pane, id, edge))
    });
    if !beside {
        d.tabs_open.push(panes::Tab::new(id));
    }
    panes::select(d, id);
    id
}
fn connect(w: &mut World, d: &mut View, id: u64, new: bool) {
    let Some(p) = d.panes.get_mut(&id) else {
        return;
    };
    if p.frames.is_some() {
        return;
    }
    if !new && p.session.is_none() {
        p.status = "Select an active session to attach, or use New shell explicitly.".into();
        d.redraw = true;
        return;
    }
    p.generation = next();
    p.connected = false;
    p.size = None;
    p.resize_flow = ResizeFlow::default();
    let options = rndr_term::TerminalOptions {
        font: Some(TextStyle {
            family: "monospace".into(),
            size: FONT,
            ..TextStyle::default()
        }),
        ..rndr_term::TerminalOptions::offline()
    };
    if let Err(e) = rndr_term::open_terminal(w, p.entity, options) {
        p.status = e.to_string();
        return;
    }
    input_enabled(w, p.entity, false);
    let (frames, rx) = mpsc::channel(32);
    let (cancel, cancelled) = oneshot::channel();
    let open = Open {
        // A newly launched program can be waiting for a terminal reply from
        // its very first byte. Only existing sessions have historical output.
        replay: if new {
            None
        } else {
            rndr_term::TerminalReplay::begin(w, p.entity)
        },
        tab: id,
        work: p.work.clone(),
        folder_cwd: p.folder_cwd.clone(),
        server: p.server.clone(),
        generation: p.generation,
        session: p.session.clone(),
        create: new,
        fresh: new,
        frames: rx,
        cancelled,
    };
    if w.resource::<Service>()
        .is_some_and(|s| s.tx.try_send(open).is_ok())
    {
        p.frames = Some(frames);
        p.cancel = Some(cancel);
        p.status = "Connecting to workshop…".into();
    } else {
        p.status = "Terminal unavailable. Check Connection; reconnect explicitly.".into();
    }
    d.redraw = true;
}
fn close(w: &mut World, d: &mut View, id: u64) {
    panes::forget(d, id);
    if let Some(p) = d.panes.remove(&id) {
        input_enabled(w, p.entity, false);
        drop(p.cancel);
        drop(p.frames);
        despawn(w, p.entity);
    }
    d.order.retain(|i| *i != id);
    d.workspace_visible.remove(&id);
    d.redraw = true;
}
pub(crate) fn can_rebind(w: &World) -> bool {
    w.resource::<ViewState>()
        .and_then(|s| s.0.as_ref())
        .is_none_or(|d| d.panes.is_empty())
}
pub(crate) fn disable(w: &mut World) {
    let (tx, _) = mpsc::channel(1);
    let (_, rx) = mpsc::channel(1);
    let (wake, _) = feed::open(w, FeedConfig::latest());
    w.insert_resource(Service {
        tx,
        discover: None,
        end: None,
        servers: None,
        rx: Mutex::new(rx),
        _wake: wake,
    });
    if let Some(d) = w.resource_mut::<ViewState>().and_then(|s| s.0.as_mut()) {
        d.discovery = None;
        d.catalog_dirty = false;
        d.projects.clear();
        d.sessions.clear();
        d.servers = Servers::Unknown;
        d.work = None;
        d.status="Terminal unavailable for this workshop. Local authenticated workshop connection required.".into();
        d.redraw = true;
    }
}
fn new_shell(w: &mut World, d: &mut View, work: String) {
    open_shell(w, d, work, None);
}
fn open_shell(w: &mut World, d: &mut View, work: String, start_in: Option<String>) {
    if d.panes.len() >= 32 {
        d.status = "Detach a tab before opening more terminals (32 maximum).".into();
        d.redraw = true;
    } else if w.resource::<Service>().is_some_and(|s| !s.tx.is_closed()) {
        let id = add_tab(w, d, work, None);
        if let Some(p) = d.panes.get_mut(&id) {
            p.start_in = start_in;
        }
        connect(w, d, id, true);
    }
}
/// Bring up a running shell, attaching it if nothing here has.
fn show_shell(w: &mut World, d: &mut View, work: String, session: String) {
    let existing = d
        .panes
        .values()
        .any(|p| p.work == work && p.session.as_deref() == Some(&session));
    if d.panes.len() >= 32 && !existing {
        d.status = "Detach a tab before opening more terminals (32 maximum).".into();
        d.redraw = true;
    } else {
        let id = add_tab(w, d, work, Some(session));
        connect(w, d, id, false);
    }
}
/// Steps a fresh shell into `folder`, then clears the line that did it.
fn step_into(folder: &str) -> Vec<u8> {
    format!(" cd -- '{}'\r\x0c", folder.replace('\'', r"'\''")).into_bytes()
}
pub fn action(w: &mut World, host: &HostIntent) -> bool {
    let HostIntent::Command(id) = host else {
        return false;
    };
    let Some(mut d) = w.resource_mut::<ViewState>().and_then(|s| s.0.take()) else {
        return false;
    };
    let handled = match *id {
        REFRESH => {
            refresh(w, &mut d);
            true
        }
        GENERAL => {
            panes::new_tab(w, &mut d);
            true
        }
        NEW => {
            let work = d.work.clone().unwrap_or_default();
            new_shell(w, &mut d, work);
            true
        }
        RECONNECT => {
            if let Some(id) = d.selected {
                connect(w, &mut d, id, false);
            }
            true
        }
        CLOSE => {
            if let Some(id) = d.selected {
                close(w, &mut d, id);
            }
            true
        }
        _ => match d.actions.get(id).cloned() {
            Some(Action::NewWork(work)) => {
                new_shell(w, &mut d, work);
                true
            }
            Some(Action::Attach(work, session)) => {
                show_shell(w, &mut d, work, session);
                true
            }
            None => match d.stage.commands.get(id).copied() {
                Some((pane, command)) => {
                    panes::run(w, &mut d, pane, command);
                    true
                }
                None => false,
            },
        },
    };
    w.resource_mut::<ViewState>().unwrap().0 = Some(d);
    handled
}
pub fn tick(w: &mut World) {
    let Some(mut d) = w.resource_mut::<ViewState>().and_then(|s| s.0.take()) else {
        return;
    };
    let active = crate::surfaces::active(w) == crate::surfaces::SurfaceId::Terminal;
    if active {
        for event in events::<TabStripEvent>(w).to_vec() {
            if !d.strip.is_some_and(|s| s.root == event.strip) {
                continue;
            }
            match event.kind {
                TabStripEventKind::Activated(TabId(id)) => {
                    panes::select_tab(&mut d, id);
                }
                TabStripEventKind::CloseRequested(TabId(id)) => {
                    let panes = d
                        .tabs_open
                        .iter()
                        .find(|t| t.id == id)
                        .map(panes::Tab::panes);
                    for pane in panes.unwrap_or_default() {
                        close(w, &mut d, pane);
                    }
                }
                TabStripEventKind::Reordered(moved) => {
                    let at = |id| d.tabs_open.iter().position(|t| t.id == id);
                    if let Some(from) = at(moved.id.0) {
                        let tab = d.tabs_open.remove(from);
                        let to = d
                            .tabs_open
                            .iter()
                            .position(|t| t.id == moved.target.0)
                            .map_or(d.tabs_open.len(), |to| {
                                to + usize::from(moved.place == rndr_ui::drag::DropPlace::After)
                            });
                        d.tabs_open.insert(to, tab);
                        d.redraw = true;
                    }
                }
                _ => {}
            }
        }
        panes::shortcuts(w, &mut d);
        panes::resized(w, &mut d);
        // Clicking into a pane is choosing it.
        if let Some(focus) = w.resource::<Focus>().and_then(|f| f.entity)
            && let Some(id) = panes::visible(&d)
                .into_iter()
                .find(|id| d.panes.get(id).is_some_and(|p| p.entity == focus))
            && d.selected != Some(id)
            && !d.want_focus
        {
            panes::select(&mut d, id);
        }
    }
    let updates = w
        .resource::<Service>()
        .map(|s| drain_updates(&mut s.rx.lock().unwrap()))
        .unwrap_or_default();
    let mut left = Vec::new();
    let shown = if active {
        panes::visible(&d)
    } else {
        Vec::new()
    };
    for event in events::<rndr_term::TerminalTitle>(w).to_vec() {
        if let Some(p) = d.panes.values_mut().find(|p| p.entity == event.entity) {
            let title = panes::plain_title(&event.title);
            d.redraw |= p.title != title;
            p.title = title;
        }
    }
    for event in events::<rndr_term::TerminalBell>(w).to_vec() {
        if let Some((_, p)) = d
            .panes
            .iter_mut()
            .find(|(id, p)| p.entity == event.entity && !shown.contains(id))
        {
            d.redraw |= !p.unseen;
            p.unseen = true;
        }
    }
    for u in updates {
        if let Fact::Catalog(result) = u.fact {
            if d.discovery != Some(u.generation) {
                continue;
            }
            d.discovery = None;
            match result {
                Ok((projects, sessions)) => {
                    d.projects = projects;
                    d.sessions = sessions;
                    d.status.clear();
                }
                Err(e) => d.status = e,
            }
            d.redraw = true;
            continue;
        }
        if let Fact::Servers(result) = u.fact {
            d.servers = result.map_or_else(Servers::Failed, Servers::Ready);
            continue;
        }
        if let Fact::Ended { session, done } = u.fact {
            if done {
                let of = |p: &Pane| p.session.as_ref() == Some(&session);
                left.extend(d.panes.iter().filter(|(_, p)| of(p)).map(|(id, _)| *id));
                d.sessions
                    .retain(|s| s["session_id"].as_str() != Some(&session));
                d.catalog_dirty = true;
            } else {
                d.status = "That shell did not confirm it ended. Refresh to check.".into();
            }
            d.redraw = true;
            continue;
        }
        let Some(p) = d
            .panes
            .get_mut(&u.tab)
            .filter(|p| p.work == u.work && p.generation == u.generation)
        else {
            continue;
        };
        match u.fact {
            Fact::Bound { session, cwd } => {
                d.names.insert(session.clone(), p.name.clone());
                d.catalog_dirty = true;
                p.session = Some(session);
                p.cwd = cwd;
            }
            Fact::Connected { session, cwd } => {
                d.names.insert(session.clone(), p.name.clone());
                p.session = Some(session);
                p.cwd = cwd;
                p.connected = true;
                p.status = "Connected".into();
                if let Some(folder) = p.start_in.take().filter(|f| *f != p.cwd)
                    && let Some(tx) = &p.frames
                {
                    let _ = tx.try_send(Frame::Input(step_into(&folder)));
                }
            }
            Fact::Foreground { program, folder } => {
                let busy = |p: &str| !panes::shell(p);
                let done = p.program.as_deref().is_some_and(busy) && !busy(&program);
                if done {
                    p.title.clear();
                    p.unseen |= !shown.contains(&u.tab);
                }
                p.program = Some(program);
                p.here = folder.or(p.here.take());
            }
            Fact::Restored(replay) => {
                replay.present(w, p.entity);
                continue;
            }
            Fact::Output(bytes) => {
                rndr_term::feed_terminal(w, p.entity, &bytes);
                continue;
            }
            Fact::ResizeAck => {
                p.resize_flow.acknowledges = true;
                p.resize_flow.outstanding = p.resize_flow.outstanding.saturating_sub(1);
                continue;
            }
            Fact::End(message) => {
                d.catalog_dirty = true;
                p.connected = false;
                p.frames = None;
                p.cancel = None;
                if message == LEFT {
                    left.push(u.tab);
                }
                p.status = message;
            }
            Fact::Catalog(_) | Fact::Servers(_) | Fact::Ended { .. } => unreachable!(),
        }
        d.redraw = true;
    }
    for id in left {
        close(w, &mut d, id);
    }
    // An event during an in-flight discovery must trigger a subsequent read,
    // rather than letting that older snapshot mask a newly created/exited shell.
    if d.catalog_dirty && d.discovery.is_none() {
        refresh(w, &mut d);
        d.catalog_dirty = false;
    }
    if active {
        panes::arrange(w, &mut d);
    }
    let shown = panes::visible(&d);
    let dragging_split = w
        .resource::<Drag>()
        .is_some_and(|drag| drag.entity.is_some());
    let now = w.resource::<Time>().map_or(Duration::ZERO, |time| time.now);
    for (id, p) in &mut d.panes {
        let workspace = !active && d.workspace_visible.contains(id);
        let show = if active {
            shown.contains(id)
        } else {
            workspace
        };
        let interactive = show && (active || workspace);
        if show {
            w.remove::<Hidden>(p.entity);
        } else {
            w.insert(p.entity, Hidden);
        }
        input_enabled(w, p.entity, interactive && p.connected);
        let focused = w.resource::<Focus>().and_then(|f| f.entity) == Some(p.entity);
        // Hidden/off-surface input is drained and dropped, never replayed.
        let bytes = rndr_term::take_terminal_bytes(w, p.entity).unwrap_or_default();
        p.clicked = [&b"\x1b[<"[..], b"\x1b[M"]
            .iter()
            .any(|report| bytes.windows(3).any(|b| b == *report));
        if p.connected && interactive {
            let mut failed = false;
            let send_input = !bytes.is_empty() && (active || focused);
            let size = w.get::<MonoGrid>(p.entity).map(|g| (g.cols, g.rows));
            let released = p.resize_flow.dragging && !dragging_split;
            p.resize_flow.dragging = dragging_split;
            if size != p.size
                && let (Some((cols, rows)), Some(tx)) = (size, p.frames.as_ref())
            {
                // Sample the current grid. A release or input must get the current
                // size even when the previous preview is still in flight.
                // Window resizes have no captured sash. Bound those previews too,
                // or a busy remote shell can repaint a backlog of obsolete widths.
                let preview =
                    (dragging_split || workspace) && !released && p.size.is_some() && !send_input;
                let flow = &mut p.resize_flow;
                let host_ready = !flow.acknowledges || flow.outstanding == 0;
                let preview_due = preview && host_ready && now >= flow.next_preview;
                if preview_due {
                    flow.next_preview = now + DRAG_RESIZE_INTERVAL;
                    after(w, DRAG_RESIZE_INTERVAL, Wake).detach();
                }
                if !preview || (preview_due && tx.capacity() == tx.max_capacity()) {
                    match tx.try_send(Frame::Resize(cols, rows)) {
                        Ok(()) => {
                            p.size = size;
                            flow.outstanding = flow.outstanding.saturating_add(1);
                        }
                        Err(mpsc::error::TrySendError::Full(_)) if !send_input => {
                            frame_wake(w).wake();
                        }
                        Err(_) => failed = true,
                    }
                }
            }
            if send_input && !failed {
                failed = p
                    .frames
                    .as_ref()
                    .is_none_or(|tx| tx.try_send(Frame::Input(bytes)).is_err());
            }
            if failed {
                p.connected = false;
                p.frames = None;
                p.cancel = None;
                p.status =
                    "Terminal backpressure/disconnect. Input not replayed; reconnect explicitly."
                        .into();
                input_enabled(w, p.entity, false);
                d.redraw = true;
            }
        }
    }
    // An open menu keeps the keyboard, and the row it hangs from.
    let menu_open = crate::menus::is_open(w);
    if active
        && !menu_open
        && d.want_focus
        && let Some(p) = d.selected.and_then(|id| d.panes.get(&id))
        && p.connected
    {
        w.resource_mut::<Focus>().unwrap().entity = Some(p.entity);
        d.want_focus = false;
    }
    if d.panes.is_empty() {
        w.remove::<Hidden>(d.empty);
    } else {
        w.insert(d.empty, Hidden);
    }
    if d.redraw && !menu_open {
        render(w, &mut d);
        d.redraw = false;
    }
    if active {
        panes::dress(w, &d);
    }
    w.resource_mut::<ViewState>().unwrap().0 = Some(d);
}
/// One sidebar entry: what it is, then where, quieter.
fn sidebar_row(
    w: &mut World,
    parent: Entity,
    id: u64,
    icon: Icon,
    label: &str,
    meta: Option<String>,
    selected: bool,
    enabled: bool,
) -> rndr_ui::controls::ControlHandle {
    use rndr_ui::controls::{ButtonProps, NavigationMeta, NavigationRow};
    let mut props = ButtonProps::new(label, HostIntent::Command(id));
    props.name = Some(match &meta {
        Some(meta) => format!("{label}, {meta}"),
        None => label.to_owned(),
    });
    props.enabled = enabled;
    let h = NavigationRow::mount(
        w,
        parent,
        UiId(id),
        props,
        NavigationMeta {
            selected,
            secondary: meta,
            ..Default::default()
        },
    )
    .unwrap();
    w.insert(
        h.root,
        Layout {
            width: Size::Fill,
            height: Size::Px(30.),
            padding: 0.,
            ..Layout::column()
        },
    );
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    visual::trailing_meta(w, h);
    // The icon keeps one column, so titles line up whatever their glyph.
    if let Some(face) = w.get::<Parent>(h.label).map(|p| p.entity) {
        let glyph = w.spawn((
            Layout {
                width: Size::Px(14.),
                height: Size::Px(14.),
                ..Layout::row()
            },
            Label::new(icon.scalar().to_string()),
            visual::IconSize(14.),
            ResolvedColor,
        ));
        set_parent(w, glyph, face);
        w.get_mut::<Layout>(face).unwrap().gap = 8.;
        w.insert(
            face,
            Padding {
                left: 8.,
                right: 4.,
                ..Padding::default()
            },
        );
        let children = &mut w.get_mut::<Children>(face).unwrap().list;
        children.retain(|e| *e != glyph);
        children.insert(0, glyph);
    }
    h
}
fn sidebar_heading(w: &mut World, parent: Entity, title: &str) {
    let row = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(38.),
            ..Layout::row()
        },
        Padding {
            left: 8.,
            right: 8.,
            top: 14.,
            bottom: 0.,
        },
    ));
    set_parent(w, row, parent);
    let e = text(w, row, title, Typography::Secondary).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    visual::section_heading(w, e);
}
/// Start a shell, or pick up one that's still running, without the sidebar.
fn landing(w: &mut World, d: &mut View, available: bool) {
    for child in children_of(w, d.empty) {
        despawn(w, child);
    }
    let purpose = if available {
        "Shells run in your workshop and keep running when you step away."
    } else {
        "Terminal needs a local, signed-in workshop connection."
    };
    let l = visual::landing(w, d.empty, Icon::Terminal, "Terminal", purpose);
    let room = available && d.panes.len() < 32;
    visual::landing_tile(w, l.actions, GENERAL, Icon::Plus, "New shell", room);
    visual::landing_tile(
        w,
        l.actions,
        REFRESH,
        Icon::RefreshCw,
        "Refresh",
        d.discovery.is_none(),
    );
    let sessions: Vec<_> = d
        .sessions
        .iter()
        .filter(|s| active_human(s))
        .cloned()
        .collect();
    let mut shown = 0;
    for session in &sessions {
        let Some(shell) = session["session_id"].as_str() else {
            continue;
        };
        if shown == 0 {
            visual::landing_section(w, l.list, "Still running");
        }
        let work = session["work_id"].as_str().unwrap_or_default();
        let place = d
            .projects
            .iter()
            .find(|p| p["id"].as_str() == Some(work))
            .and_then(|p| p["title"].as_str())
            .unwrap_or("Workshop")
            .to_owned();
        let id = next();
        d.actions
            .insert(id, Action::Attach(work.into(), shell.into()));
        let label = shell_name(d, Some(shell));
        visual::landing_row(w, l.list, id, &label, Some(place));
        shown += 1;
        if shown == 5 {
            break;
        }
    }
    let mut shown = 0;
    for project in d.projects.iter().filter(|p| open_project(p)).take(5) {
        let work = project["id"].as_str().unwrap();
        let title = project["title"].as_str().unwrap_or(work).to_owned();
        if shown == 0 {
            visual::landing_section(w, l.list, "Open a shell in an undertaking");
        }
        let id = next();
        d.actions.insert(id, Action::NewWork(work.into()));
        let h = visual::landing_row(w, l.list, id, &title, Some("New shell".into()));
        if !room {
            w.insert(h.root, Hidden);
        }
        shown += 1;
    }
}
fn render(w: &mut World, d: &mut View) {
    for parent in [d.header, d.sidebar] {
        for child in children_of(w, parent) {
            despawn(w, child);
        }
    }
    d.actions.clear();
    let available = w.resource::<Service>().is_some_and(|s| !s.tx.is_closed());
    let room = available && d.panes.len() < 32;
    if room {
        sidebar_row(
            w,
            d.sidebar,
            GENERAL,
            Icon::Plus,
            "New terminal",
            None,
            false,
            true,
        );
    }
    sidebar_heading(w, d.sidebar, "Running");
    let sessions: Vec<_> = d
        .sessions
        .iter()
        .filter(|s| active_human(s))
        .cloned()
        .collect();
    let mut count = 0;
    for session in &sessions {
        let Some(shell) = session["session_id"].as_str() else {
            continue;
        };
        let work = session["work_id"].as_str().unwrap_or_default();
        let project = d
            .projects
            .iter()
            .find(|p| p["id"].as_str() == Some(work))
            .and_then(|p| p["title"].as_str())
            .unwrap_or(if work.is_empty() {
                "Workshop shell"
            } else {
                "Undertaking shell"
            })
            .to_owned();
        let name = shell_name(d, Some(shell));
        let attached = d
            .panes
            .iter()
            .find(|(_, p)| p.session.as_deref() == Some(shell));
        let face = match attached {
            Some((_, p)) => panes::face(p),
            None => panes::listed(session, &name),
        };
        let selected = attached.is_some_and(|(id, _)| d.selected == Some(*id));
        let meta = if attached.is_some_and(|(_, p)| p.unseen) {
            "Done".to_owned()
        } else {
            panes::last(&face.place).to_owned()
        };
        let id = next();
        d.actions
            .insert(id, Action::Attach(work.into(), shell.into()));
        let h = sidebar_row(
            w,
            d.sidebar,
            id,
            face.icon,
            &face.title,
            (!meta.is_empty()).then_some(meta),
            selected,
            true,
        );
        let hint = format!("{name} · {project}\n{}\nSession: {shell}", face.place);
        visual::action_hint(w, h.root, &hint);
        let (work, shell) = (work.to_owned(), shell.to_owned());
        crate::menus::attach(w, h.root, move |w| context::running(w, &work, &shell));
        count += 1;
    }
    if count == 0 {
        let row = w.spawn((
            Layout {
                width: Size::Fill,
                height: Size::Px(24.),
                ..Layout::row()
            },
            Padding::symmetric(0., 8.),
        ));
        set_parent(w, row, d.sidebar);
        text(w, row, "Nothing running", Typography::Caption).unwrap();
    }
    let open: Vec<_> = d
        .projects
        .iter()
        .filter(|p| open_project(p))
        .map(|p| {
            let work = p["id"].as_str().unwrap().to_owned();
            let title = p["title"].as_str().unwrap_or(&work).to_owned();
            (work, title)
        })
        .collect();
    if !open.is_empty() {
        sidebar_heading(w, d.sidebar, "Undertakings");
    }
    for (work, title) in open {
        let id = next();
        d.actions.insert(id, Action::NewWork(work.clone()));
        let h = sidebar_row(w, d.sidebar, id, Icon::Folder, &title, None, false, room);
        visual::action_hint(w, h.root, &format!("New terminal in {title}"));
        crate::menus::attach(w, h.root, move |w| context::undertaking(w, &work));
    }
    landing(w, d, available);
    // The landing already says why there is nothing to open.
    if !d.status.is_empty() && (available || !d.panes.is_empty()) {
        text(w, d.header, &d.status, Typography::Caption).unwrap();
        w.remove::<Hidden>(d.header);
    } else {
        w.insert(d.header, Hidden);
    }
    if let Some(selected) = panes::active_tab(d).map(|i| d.tabs_open[i].id) {
        w.remove::<Hidden>(d.tabs);
        let specs = panes::tab_specs(d);
        let strip = TabStrip::mount(
            w,
            d.tabs,
            UiId(STRIP),
            TabStripProps::new("Workshop terminals").translucent(true),
            &specs,
            TabId(selected),
        )
        .expect("terminal tabs");
        panes::dress_tabs(w, d, strip);
        w.insert(
            strip.root,
            Layout {
                width: Size::Fill,
                height: Size::Px(36.),
                ..Layout::column()
            },
        );
        w.insert(strip.body, Hidden);
        crate::ui::chrome::terminal_tabs(w, strip);
        panes::tab_tools(w, strip, room);
        d.strip = Some(strip);
    } else {
        crate::ui::chrome::clear_terminal_tabs(w);
        d.strip = None;
        w.insert(d.tabs, Hidden);
    }
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
pub(crate) mod tests;
