//! Retained human/workshop conversations, separate from agent assignments.
use crate::menus::{self, Menu};
use rndr_core::*;
use rndr_ui::{ConversationHandle, controls::HostIntent};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
#[path = "peers_view.rs"]
mod view;
/// How often an open Peers looks for new messages.
const POLL: Duration = Duration::from_secs(10);
/// Wakes a parked window to look.
struct Poll;
impl Event for Poll {}
static NEXT: AtomicU64 = AtomicU64::new(0x5045_0000);
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().into()
}
#[derive(Clone, Debug, PartialEq)]
struct Peer {
    id: String,
    device: String,
    name: String,
    inbound: bool,
    ready: bool,
}
impl Peer {
    fn parse(v: &Value) -> Option<Self> {
        let id = text(v, "workshopId");
        let device = text(v, "workshopDeviceId");
        if id.is_empty() || device.is_empty() {
            return None;
        }
        Some(Self {
            id,
            device,
            name: text(v, "label"),
            inbound: v["inbound"].as_bool().unwrap_or(false),
            ready: v["hasSessionToken"].as_bool().unwrap_or(false),
        })
    }
}
fn involves(m: &Value, p: &Peer) -> bool {
    // No short-prefix identity matching: another peer must not inherit a thread.
    if m["sinkKind"].as_str() == Some("peer") {
        return m["workshopId"].as_str() == Some(&p.id);
    }
    m["fromDeviceId"].as_str() == Some(&p.device) || m["toDeviceId"].as_str() == Some(&p.device)
}
fn unread(m: &Value) -> bool {
    m["direction"].as_str() != Some("out") && m["readAt"].is_null()
}
#[derive(Clone, Debug)]
pub struct Command {
    serial: u64,
    kind: Kind,
}
#[derive(Clone, Debug)]
enum Kind {
    Refresh,
    OpenAttachment {
        peer: String,
        message: Value,
        item: String,
        artifact: bool,
    },
    Send {
        peer: String,
        body: String,
        revision: u64,
    },
    Read {
        messages: Vec<Value>,
    },
}
pub struct Update {
    command: Command,
    result: Result<Response, String>,
}
enum Response {
    Snapshot {
        peers: Vec<Value>,
        messages: Vec<Value>,
        warnings: Vec<String>,
    },
    Sent(Value),
    Attachment(Value),
    Read,
}
#[derive(Clone)]
enum Action {
    Refresh,
    Select(String),
    Back,
    Send,
    MarkRead(String),
    AllowResend,
    Manage,
    OpenAttachment(Value, String, bool),
    CloseAttachment,
}
struct State {
    root: Entity,
    managing: bool,
    list: Entity,
    header: Entity,
    thread: Entity,
    compose: Entity,
    sidebar: Entity,
    detail: Entity,
    page: Entity,
    preview: Entity,
    landing: Entity,
    notice: Entity,
    talk: Option<ConversationHandle>,
    search: Entity,
    editor: Option<Entity>,
    send: Option<Entity>,
    peers: Vec<Peer>,
    messages: Vec<Value>,
    attachment: Option<Value>,
    selected: Option<String>,
    drafts: HashMap<String, String>,
    actions: HashMap<u64, Action>,
    queue: Vec<Command>,
    read: Option<u64>,
    mutation: Option<u64>,
    uncertain: HashMap<String, String>,
    status: String,
    warnings: Vec<String>,
    query: String,
    revisions: HashMap<String, u64>,
    persistent: Vec<u64>,
    /// Messages already marked read here, whatever the daemon still says.
    seen: HashSet<String>,
    poll: Option<TimerHandle>,
    /// The day "Today" was drawn for.
    today: chrono::NaiveDate,
    redraw: bool,
    narrow: bool,
    composer_peer: Option<String>,
}
fn empty(root: Entity) -> State {
    State {
        root,
        managing: false,
        list: root,
        header: root,
        thread: root,
        compose: root,
        sidebar: root,
        detail: root,
        page: root,
        preview: root,
        landing: root,
        notice: root,
        talk: None,
        search: root,
        editor: None,
        send: None,
        peers: vec![],
        messages: vec![],
        attachment: None,
        selected: None,
        drafts: HashMap::new(),
        actions: HashMap::new(),
        queue: vec![],
        read: None,
        mutation: None,
        uncertain: HashMap::new(),
        status: String::new(),
        warnings: vec![],
        query: String::new(),
        revisions: HashMap::new(),
        persistent: vec![],
        seen: HashSet::new(),
        poll: None,
        today: chrono::NaiveDate::MIN,
        redraw: true,
        narrow: false,
        composer_peer: None,
    }
}
impl State {
    fn enqueue(&mut self, kind: Kind) -> u64 {
        let serial = next();
        self.queue.push(Command { serial, kind });
        serial
    }
    fn refresh(&mut self) {
        if self.read.is_none() && self.mutation.is_none() {
            self.read = Some(self.enqueue(Kind::Refresh));
        }
    }
    fn unread<'a>(&'a self, p: &'a Peer) -> impl Iterator<Item = &'a Value> {
        self.messages
            .iter()
            .filter(move |m| involves(m, p) && unread(m) && !self.seen.contains(&text(m, "id")))
    }
    /// Only this workshop's own record changes, so nobody is told. Each
    /// message is asked for once, whatever comes of it.
    fn mark_read(&mut self, peer: &str) {
        let Some(p) = self.peers.iter().find(|p| p.id == peer).cloned() else {
            return;
        };
        let messages: Vec<_> = self.unread(&p).cloned().collect();
        if !messages.is_empty() {
            self.seen.extend(messages.iter().map(|m| text(m, "id")));
            self.enqueue(Kind::Read { messages });
            self.redraw = true;
        }
    }
    fn peer(&self) -> Option<&Peer> {
        self.peers
            .iter()
            .find(|p| Some(&p.id) == self.selected.as_ref())
    }
    fn draft(&self) -> &str {
        self.selected
            .as_ref()
            .and_then(|id| self.drafts.get(id))
            .map(String::as_str)
            .unwrap_or("")
    }
}
pub fn mount(w: &mut World, parent: Entity) {
    view::mount(w, parent);
}
/// Re-render Peers on the next sync, as its refresh timers do in the app.
#[cfg(test)]
pub(crate) fn redraw_fixture(w: &mut World) {
    if let Some(s) = w.resource_mut::<State>() {
        s.redraw = true;
    }
}
pub fn activate(w: &mut World) {
    if let Some(s) = w.resource_mut::<State>() {
        s.refresh();
    }
}
fn capture(w: &World, s: &mut State) {
    if let (Some(id), Some(label)) = (&s.composer_peer, s.editor.and_then(|e| w.get::<Label>(e))) {
        if s.drafts.get(id) != Some(&label.text) {
            *s.revisions.entry(id.clone()).or_default() += 1;
            s.drafts.insert(id.clone(), label.text.clone());
        }
    }
}
pub fn can_deactivate(w: &World) -> bool {
    if !crate::peer_management::can_deactivate(w) {
        return false;
    }
    w.resource::<State>().is_none_or(|s| {
        [Some(s.search), s.editor]
            .into_iter()
            .flatten()
            .all(|e| !w.has::<ImePreview>(e))
    })
}
fn with_state(w: &mut World, f: impl FnOnce(&mut World, &mut State)) {
    let Some(s) = w.resource_mut::<State>() else {
        return;
    };
    let mut s = std::mem::replace(s, empty(s.root));
    f(w, &mut s);
    w.insert_resource(s);
}
/// Compact navigation and connection management own the full page.
pub(crate) fn full_page(w: &World) -> bool {
    w.resource::<State>()
        .is_some_and(|s| s.narrow || s.managing)
}

pub fn sync(w: &mut World) {
    crate::peer_management::sync(w);
    let managing = crate::peer_management::active(w);
    let can = can_deactivate(w);
    with_state(w, |w, s| {
        capture(w, s);
        if managing != s.managing {
            s.managing = managing;
            s.redraw = true;
            if !managing {
                s.refresh();
            }
        }
        let narrow = w.resource::<Viewport>().is_some_and(|v| v.width < 900.);
        if narrow != s.narrow {
            s.narrow = narrow;
            s.redraw = true;
        }
        // Filter as it is typed.
        let query = w
            .get::<Label>(s.search)
            .map(|l| l.text.trim().to_lowercase())
            .unwrap_or_default();
        if query != s.query {
            s.query = query;
            s.redraw = true;
        }
        let open = crate::surfaces::effective(w) == crate::surfaces::SurfaceId::Peers && !managing;
        if !events::<Poll>(w).is_empty() {
            s.poll = None;
            s.redraw |= s.today != chrono::Local::now().date_naive();
            if open {
                s.refresh();
            }
        }
        if !open {
            s.poll = None;
        } else if s.poll.is_none() {
            s.poll = Some(after(w, POLL, Poll));
        }
        // An open conversation is being read.
        if let Some(id) = s.selected.clone().filter(|_| open) {
            s.mark_read(&id);
        }
        if s.redraw && can && !crate::menus::is_open(w) {
            view::render(w, s);
            s.redraw = false;
        }
        if let Some(e) = s.send {
            let enabled = s.peer().is_some_and(|p| p.ready || p.inbound)
                && !s.draft().trim().is_empty()
                && s.mutation.is_none()
                && can
                && !s
                    .selected
                    .as_ref()
                    .is_some_and(|p| s.uncertain.contains_key(p));
            if enabled {
                w.remove::<ControlDisabled>(e);
            } else {
                w.insert(e, ControlDisabled);
            }
        }
    });
    let entered = w
        .resource::<State>()
        .and_then(|s| s.editor)
        .is_some_and(|e| events::<Submitted>(w).iter().any(|s| s.entity == e));
    if entered {
        run(w, Action::Send);
    }
}
pub fn action(w: &mut World, intent: &HostIntent) -> bool {
    if crate::peer_management::active(w) {
        return crate::peer_management::action(w, intent);
    }
    let HostIntent::Command(id) = intent else {
        return false;
    };
    let Some(a) = w
        .resource::<State>()
        .and_then(|s| s.actions.get(id))
        .cloned()
    else {
        return false;
    };
    if !can_deactivate(w) {
        return true;
    }
    with_state(w, |w, s| {
        capture(w, s);
        match a {
            Action::Manage if s.read.is_none() && s.mutation.is_none() => {
                crate::peer_management::open(w)
            }
            Action::Refresh => s.refresh(),
            Action::Select(id) => {
                if s.peers.iter().any(|p| p.id == id) {
                    s.selected = Some(id);
                    s.attachment = None;
                }
            }
            Action::Back => {
                s.selected = None;
                s.attachment = None;
                s.read = None;
            }
            Action::CloseAttachment => {
                s.attachment = None;
                s.read = None;
            }
            Action::OpenAttachment(message, item, artifact)
                if s.read.is_none() && s.mutation.is_none() =>
            {
                s.attachment = None;
                let Some(peer) = s
                    .peer()
                    .filter(|p| involves(&message, p))
                    .map(|p| p.id.clone())
                else {
                    return;
                };
                s.read = Some(s.enqueue(Kind::OpenAttachment {
                    peer,
                    message,
                    item,
                    artifact,
                }));
                s.status = "Loading imported attachment from its source workshop…".into();
            }
            Action::Send if s.mutation.is_none() => {
                if let Some(p) = s
                    .peer()
                    .cloned()
                    .filter(|p| (p.ready || p.inbound) && !s.uncertain.contains_key(&p.id))
                {
                    let body = s.draft().trim().to_string();
                    if !body.is_empty() {
                        // It outruns a refresh, whose reply predates it.
                        s.read = None;
                        s.mutation = Some(s.enqueue(Kind::Send {
                            revision: *s.revisions.get(&p.id).unwrap_or(&0),
                            peer: p.id,
                            body,
                        }));
                        s.status = "Sending…".into();
                    }
                }
            }
            Action::MarkRead(id) => s.mark_read(&id),
            Action::AllowResend => {
                if let Some(id) = &s.selected {
                    s.uncertain.remove(id);
                }
            }
            _ => {}
        }
        s.redraw = true;
    });
    true
}
fn run(w: &mut World, a: Action) {
    let id = next();
    w.resource_mut::<State>().unwrap().actions.insert(id, a);
    action(w, &HostIntent::Command(id));
}
fn peer_menu(w: &mut World, p: &Peer) -> Menu {
    let s = w.resource::<State>().unwrap();
    let unread = s.unread(p).next().is_some();
    let (open, read, device) = (p.id.clone(), p.id.clone(), p.device.clone());
    Menu::default()
        .item("Open", move |w| run(w, Action::Select(open)))
        .item("Mark read", move |w| run(w, Action::MarkRead(read)))
        .enabled(unread)
        .separator()
        .item("Copy device ID", move |w| menus::copy(w, device))
}
pub fn take_commands(w: &mut World) -> Vec<Command> {
    w.resource_mut::<State>()
        .map(|s| std::mem::take(&mut s.queue))
        .unwrap_or_default()
}
pub fn apply(w: &mut World, u: Update) {
    with_state(w, |w, s| {
        capture(w, s);
        let c = u.command;
        match c.kind {
            Kind::OpenAttachment { peer, .. } if s.read == Some(c.serial) => {
                s.read = None;
                if s.selected.as_ref() != Some(&peer) {
                    return;
                }
                match u.result {
                    Ok(Response::Attachment(bundle)) => {
                        s.attachment = Some(bundle);
                        s.status.clear();
                    }
                    Err(e) => s.status = format!("Could not open attachment: {e}"),
                    _ => {}
                }
            }
            Kind::Refresh if s.read == Some(c.serial) => {
                s.read = None;
                match u.result {
                    Ok(Response::Snapshot {
                        peers,
                        messages,
                        warnings,
                    }) => {
                        let peers: Vec<_> = peers.iter().filter_map(Peer::parse).collect();
                        let mut messages = messages;
                        messages.sort_by(|a, b| {
                            text(a, "sentAt")
                                .cmp(&text(b, "sentAt"))
                                .then_with(|| text(a, "id").cmp(&text(b, "id")))
                        });
                        // Nothing new leaves what is under the pointer alone.
                        if s.peers == peers
                            && s.messages == messages
                            && s.warnings == warnings
                            && s.status.is_empty()
                        {
                            return;
                        }
                        (s.peers, s.messages, s.warnings) = (peers, messages, warnings);
                        if s.selected
                            .as_ref()
                            .is_some_and(|id| !s.peers.iter().any(|p| &p.id == id))
                        {
                            s.selected = None;
                            s.attachment = None;
                        }
                        s.status.clear();
                    }
                    Err(e) => s.status = format!("Couldn't check for new messages. {e}"),
                    _ => {}
                }
            }
            Kind::Send {
                peer,
                body,
                revision,
            } if s.mutation == Some(c.serial) => {
                s.mutation = None;
                match u.result {
                    Ok(Response::Sent(m)) => {
                        if s.revisions.get(&peer).copied().unwrap_or(0) == revision
                            && s.drafts.get(&peer).is_some_and(|d| d.trim() == body)
                            && !s.editor.is_some_and(|e| w.has::<ImePreview>(e))
                        {
                            s.drafts.insert(peer.clone(), String::new());
                            if s.composer_peer.as_ref() == Some(&peer) {
                                if let Some(e) = s.editor {
                                    replace_field_text(w, e, "");
                                }
                            }
                        }
                        s.messages.push(m);
                        s.status.clear();
                        s.refresh();
                    }
                    Err(e) => {
                        s.uncertain.insert(peer, e);
                        s.status.clear();
                    }
                    _ => {}
                }
            }
            Kind::Read { .. } => match u.result {
                Err(e) => s.status = format!("Couldn't mark messages read. {e}"),
                _ => return,
            },
            _ => return,
        }
        s.redraw = true;
    });
}
pub async fn execute(
    client: &std::sync::Arc<medousa_sdk::MedousaClient>,
    command: Command,
) -> Update {
    let service = medousa_desktop_host::peers::PeerService::new(client.clone());
    let result = match &command.kind {
        Kind::Refresh => service.snapshot().await.and_then(|s| {
            Ok(Response::Snapshot {
                peers: s
                    .peers
                    .into_iter()
                    .map(serde_json::to_value)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?,
                messages: s.messages,
                warnings: s.errors,
            })
        }),
        Kind::Send { peer, body, .. } => service.send(peer, body).await.map(Response::Sent),
        Kind::OpenAttachment {
            message,
            item,
            artifact,
            ..
        } => service
            .open_attachment(message, item, *artifact)
            .await
            .map(Response::Attachment),
        Kind::Read { messages } => {
            let mut failure = None;
            for message in messages {
                if let Err(e) = service.mark_read(message).await {
                    failure = Some(e);
                    break;
                }
            }
            match failure {
                Some(e) => Err(e),
                None => Ok(Response::Read),
            }
        }
    };
    Update { command, result }
}
#[cfg(test)]
#[path = "peers_tests.rs"]
mod tests;
