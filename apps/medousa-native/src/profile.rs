//! The person's own profile: who Medousa knows them as, the people around
//! them, what they prefer, what it remembers, and their recent memories. It
//! reads the workshop in front (the one Settings is about), like the rail's
//! status. The avatar at the rail's foot opens it.
use crate::routing::Binding;
use medousa_sdk::MedousaClient;
use medousa_types::{
    ExportUserProfileRequest, ExportUserProfileResponse, IdentityContextRequest,
    IdentityRememberRequest, IdentityRememberResponse, ImportUserProfileRequest,
    ImportUserProfileResponse, ListUserProfilesResponse, LocusNodeDetailResponse, LocusNodeSummary,
    LocusNodesListResponse, SetActiveUserProfileRequest, SetActiveUserProfileResponse,
    VaultNoteSummary, VaultNotesListResponse, VaultNotesQuery, profile::ProfileExportBundle,
};
use rndr_core::*;
use rndr_ui::controls::HostIntent;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
};
#[path = "profile_atmosphere.rs"]
mod atmosphere;
#[path = "profile_memory.rs"]
mod memory;
#[path = "profile_space.rs"]
mod space;
#[path = "profile_view.rs"]
mod view;

/// The rail avatar's command.
pub(crate) const OPEN: u64 = 0x5052_0000;
static NEXT: AtomicU64 = AtomicU64::new(0x5052_1000);
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
/// Recent memories read at once.
const RECENT: usize = 200;
/// Notes read for the space; the ones tied to a session come first.
const NOTES: usize = 100;
/// The largest profile file read for import, as the daemon allows.
const IMPORT_BYTES: usize = 8 * 1024 * 1024;
/// Recent memories listed before "Show more".
const SHOWN: usize = 12;

pub struct Command {
    serial: u64,
    kind: Kind,
}
enum Kind {
    Profiles,
    Context(Option<String>),
    Nodes,
    /// One session's own memories, past the newest the profile read.
    Session(String),
    Remember(IdentityRememberRequest),
    Activate(String),
    /// The workshop's notes, to place beside the sessions they came from.
    Notes,
    /// Save the profile with this id to a file on this device, named for
    /// the label.
    Export(String, String),
    /// Choose a profile file on this device and see what importing it does.
    Pick,
    Import(Box<ProfileExportBundle>),
    /// The workshop's Forge work, gathered into projects on the map.
    Work,
    /// One memory as it's stored, for its card.
    Stored(String),
}
pub struct Update {
    command: Command,
    result: Result<Response, String>,
}
enum Response {
    Profiles(ListUserProfilesResponse),
    Context(Value),
    Nodes(LocusNodesListResponse),
    Remembered(IdentityRememberResponse),
    Activated,
    Notes(VaultNotesListResponse),
    /// Whether a file was saved; the person may cancel.
    Exported(bool),
    /// The file chosen and what importing it would do, or nothing chosen.
    Picked(Option<(Box<ProfileExportBundle>, ImportUserProfileResponse)>),
    Imported(ImportUserProfileResponse),
    Work(Value),
    Stored(LocusNodeDetailResponse),
}

/// Where an entry sits in the profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shelf {
    Person,
    Connection,
    Fact,
    Preference,
}
impl Shelf {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Person => "Person",
            Self::Connection => "Connection",
            Self::Fact => "Fact",
            Self::Preference => "Preference",
        }
    }
    fn rank(self) -> u8 {
        match self {
            Self::Person => 0,
            Self::Connection => 1,
            Self::Fact => 2,
            Self::Preference => 3,
        }
    }
}

/// One thing Medousa knows about the person.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub id: String,
    pub shelf: Shelf,
    pub title: String,
    pub detail: String,
    pub trust: Option<f64>,
    pub confidence: Option<f64>,
    /// How a correction starts in the "Tell Medousa" field.
    pub correction: String,
}

/// How the profile shows what Medousa knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Space,
    List,
}

/// What the side card shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Selected {
    Entry(String),
    Memory(String),
    Note(String),
    Work(String),
}

#[derive(Clone)]
enum Action {
    Select(Selected),
    Close,
    Remember,
    Correct(String),
    Switch,
    Activate(String),
    More,
    Refresh,
    /// The header's menu: export and import.
    Menu,
    Export,
    Import,
    ConfirmImport,
    CancelImport,
    /// Show the space or the list.
    Mode(Mode),
    /// The space's bar: tell Medousa something, or ask what it knows.
    Asking(bool),
    /// Show only memories that felt mostly like a part, or all of them.
    Felt(Option<usize>),
    OpenNote(String),
    /// Glide the space to a level, from the breadcrumb or a card's links.
    Visit(space::Level),
    Ask,
    /// Show a memory's stored form on its card, or hide it.
    Stored(Option<String>),
}

struct State {
    root: Entity,
    /// The rail's avatar button, and the face inside it.
    avatar: Entity,
    face: Entity,
    glyph: Entity,
    /// The view's width when it was drawn.
    width: f32,
    /// The name the face was drawn for, and whether it showed as current.
    drawn: Option<(String, bool)>,
    binding: Option<Binding>,
    queue: Vec<Command>,
    profiles_read: Option<u64>,
    context_read: Option<u64>,
    nodes_read: Option<u64>,
    /// The session whose own memories are being read.
    session_read: Option<(u64, String)>,
    mutation: Option<u64>,
    profiles: Option<ListUserProfilesResponse>,
    /// Set once the identity context has loaded for this workshop.
    context: Option<Value>,
    entries: Vec<Entry>,
    nodes: Option<Vec<LocusNodeSummary>>,
    error: Option<String>,
    notice: Option<String>,
    selected: Option<Selected>,
    shown: usize,
    teach: Option<Entity>,
    teach_text: String,
    switch: Option<Entity>,
    /// Empty the field once what it said was remembered.
    clear_field: bool,
    actions: HashMap<u64, Action>,
    started: bool,
    redraw: bool,
    mode: Mode,
    space: space::Space,
    notes_read: Option<u64>,
    notes: Option<Vec<VaultNoteSummary>>,
    /// A profile file chosen for import, waiting for the person to confirm
    /// what the dry run said it would do.
    pending: Option<(Box<ProfileExportBundle>, ImportUserProfileResponse)>,
    /// The part of how memories felt the space shows; the rest fade.
    felt: Option<usize>,
    /// The anchor for the header menu.
    more: Option<Entity>,
    work_read: Option<u64>,
    work: Option<Vec<Value>>,
    /// The memory whose stored form is being read, and those read: what
    /// each holds, or nothing when it couldn't be read.
    stored_read: Option<(u64, String)>,
    stored: HashMap<String, Option<memory::Memory>>,
    /// The memory whose stored form shows on its card.
    stored_shown: Option<String>,
    /// The floating card's body, and the height the card is held to when
    /// it would otherwise run past the foot of the space.
    card: Option<Entity>,
    card_fit: Option<f32>,
    /// The space's ask field and what it says.
    ask: Option<Entity>,
    ask_text: String,
    /// The space's bar asks rather than tells.
    asking: bool,
    /// Put the caret in the space's bar when it's next drawn.
    focus_bar: bool,
}
impl State {
    fn new(root: Entity, avatar: Entity, face: Entity, glyph: Entity) -> Self {
        Self {
            root,
            avatar,
            face,
            glyph,
            width: 0.,
            drawn: None,
            binding: None,
            queue: vec![],
            profiles_read: None,
            context_read: None,
            nodes_read: None,
            session_read: None,
            mutation: None,
            profiles: None,
            context: None,
            entries: vec![],
            nodes: None,
            error: None,
            notice: None,
            selected: None,
            shown: SHOWN,
            teach: None,
            teach_text: String::new(),
            switch: None,
            clear_field: false,
            actions: HashMap::new(),
            started: false,
            redraw: true,
            mode: Mode::Space,
            space: space::Space::default(),
            notes_read: None,
            notes: None,
            pending: None,
            felt: None,
            more: None,
            work_read: None,
            work: None,
            stored_read: None,
            stored: HashMap::new(),
            stored_shown: None,
            card: None,
            card_fit: None,
            ask: None,
            ask_text: String::new(),
            asking: false,
            focus_bar: false,
        }
    }
    fn enqueue(&mut self, kind: Kind) -> u64 {
        let serial = next();
        self.queue.push(Command { serial, kind });
        serial
    }
    /// Who the person is first; what Medousa knows follows once the daemon
    /// says which user that is. Memories only once the profile has opened.
    fn refresh(&mut self) {
        if self.binding.is_none() {
            return;
        }
        if self.profiles_read.is_none() && self.context_read.is_none() {
            self.profiles_read = Some(self.enqueue(Kind::Profiles));
        }
        if self.started && self.nodes_read.is_none() {
            self.nodes_read = Some(self.enqueue(Kind::Nodes));
        }
        if self.started && self.notes_read.is_none() {
            self.notes_read = Some(self.enqueue(Kind::Notes));
        }
        if self.started && self.work_read.is_none() {
            self.work_read = Some(self.enqueue(Kind::Work));
        }
        self.redraw = true;
    }
    fn user_id(&self) -> Option<String> {
        self.profiles
            .as_ref()
            .map(|p| p.resolved_user_id.clone())
            .filter(|id| !id.trim().is_empty())
    }
    /// The name the person goes by: what they asked to be called, else the
    /// active profile's name.
    fn name(&self) -> Option<String> {
        self.person().or_else(|| self.profile_name())
    }
    /// What the person asked to be called, and nothing else: a profile's
    /// name ("Personal", "Work") is not who they are.
    fn person(&self) -> Option<String> {
        self.context
            .as_ref()
            .and_then(|c| c.pointer("/user/preferences/display_name"))
            .map(display)
            .filter(|n| !n.trim().is_empty())
    }
    /// The active profile's name.
    fn profile_name(&self) -> Option<String> {
        let p = self.profiles.as_ref()?;
        p.profiles
            .iter()
            .find(|r| r.profile_id == p.active_profile_id)
            .map(|r| r.display_name.clone())
            .filter(|n| !n.trim().is_empty())
    }
    /// Read the open memory as it's stored, unless it has been already.
    fn read_stored(&mut self) {
        let Some(Selected::Memory(key)) = &self.selected else {
            return;
        };
        let reading = self.stored_read.as_ref().is_some_and(|(_, k)| k == key);
        if self.binding.is_none() || reading || self.stored.contains_key(key) {
            return;
        }
        let key = key.clone();
        self.stored_read = Some((self.enqueue(Kind::Stored(key.clone())), key));
    }
    /// Read everything again: after a switch or an import.
    fn reload(&mut self) {
        self.stored.clear();
        self.profiles_read = None;
        self.context_read = None;
        self.nodes_read = None;
        self.notes_read = None;
        self.work_read = None;
        self.refresh();
    }
    fn loading(&self) -> bool {
        self.profiles_read.is_some() || self.context_read.is_some() || self.nodes_read.is_some()
    }
}

struct Slot(Option<State>);
fn with<R>(w: &mut World, f: impl FnOnce(&mut World, &mut State) -> R) -> Option<R> {
    // Taken out so the view can build with the World.
    let mut s = w.resource_mut::<Slot>().and_then(|slot| slot.0.take())?;
    let r = f(w, &mut s);
    w.resource_mut::<Slot>().unwrap().0 = Some(s);
    Some(r)
}

/// The view, and the avatar above Settings at the rail's foot.
pub fn mount(w: &mut World) {
    let (Some(parent), Some(rail)) = (
        crate::surfaces::root(w, crate::surfaces::SurfaceId::Profile),
        crate::surfaces::rail(w),
    ) else {
        return;
    };
    let (avatar, face, glyph) = view::avatar(w, rail);
    crate::surfaces::settings_to_foot(w);
    let root = view::mount(w, parent);
    space::install(w);
    w.insert_resource(Slot(Some(State::new(root, avatar, face, glyph))));
}

pub fn activate(w: &mut World) {
    with(w, |_, s| {
        if !s.started {
            s.started = true;
        }
        s.refresh();
    });
}

pub fn can_deactivate(w: &World) -> bool {
    w.resource::<Slot>()
        .and_then(|s| s.0.as_ref())
        .and_then(|s| s.teach)
        .is_none_or(|e| !w.has::<ImePreview>(e))
}

/// Each frame: follow the workshop in front, take the field's text, redraw
/// when something changed, and keep the rail's avatar current.
pub fn sync(w: &mut World) {
    let binding = crate::workshops::binding(w, crate::surfaces::SurfaceId::Settings);
    let active = crate::surfaces::active(w) == crate::surfaces::SurfaceId::Profile;
    let submitted = with(w, |w, s| {
        s.teach
            .is_some_and(|field| events::<Submitted>(w).iter().any(|e| e.entity == field))
    })
    .unwrap_or(false);
    if submitted {
        run(w, Action::Remember);
    }
    let asked = with(w, |w, s| {
        s.ask
            .is_some_and(|field| events::<Submitted>(w).iter().any(|e| e.entity == field))
    })
    .unwrap_or(false);
    if asked {
        run(w, Action::Ask);
    }
    let can_render = can_deactivate(w) && !crate::menus::is_open(w);
    with(w, |w, s| {
        if s.binding != binding {
            // Another workshop: what came from the last one goes, and its
            // answers still on their way won't be delivered.
            let (started, mode) = (s.started, s.mode);
            *s = State {
                binding,
                started,
                mode,
                teach_text: std::mem::take(&mut s.teach_text),
                ..State::new(s.root, s.avatar, s.face, s.glyph)
            };
            s.refresh();
        }
        if std::mem::take(&mut s.clear_field)
            && let Some(label) = s.teach.and_then(|e| w.get_mut::<Label>(e))
        {
            label.text.clear();
        }
        if let Some(text) = s.teach.and_then(|e| w.get::<Label>(e)) {
            s.teach_text = text.text.clone();
        }
        if let Some(text) = s.ask.and_then(|e| w.get::<Label>(e)) {
            s.ask_text = text.text.clone();
        }
        let width = w.get::<Rect>(s.root).map_or(0., |r| r.w);
        if active && (width - s.width).abs() > 1. {
            s.width = width;
            s.redraw = true;
        }
        if active && s.mode == Mode::Space {
            fit_card(w, s);
            space::update(w, s);
            if let Some(text) = s.space.prefill.take() {
                prefill(w, s, text);
                s.redraw = true;
            }
        }
        if active {
            s.read_stored();
        }
        if s.redraw && can_render && active {
            view::render(w, s);
            s.redraw = false;
        }
        view::avatar_sync(w, s, active);
        space::avatar(w, s, view::RAIL_AVATAR);
    });
}

/// Hold the floating card to the room below its top once it would run
/// past the foot of the space, and let it go once what it shows fits.
fn fit_card(w: &World, s: &mut State) {
    let Some(body) = s.card.filter(|e| w.is_alive(*e)) else {
        s.card_fit = None;
        return;
    };
    let room = s.space.size[1] - space::BAR - 3. * space::GLASS;
    let Some(card) = w.get::<Parent>(body).map(|p| p.entity) else {
        return;
    };
    let Some(tall) = w.get::<Rect>(card).map(|r| r.h) else {
        return;
    };
    let fits = match (s.card_fit, w.get::<Scroll>(body), w.get::<Rect>(body)) {
        (Some(_), Some(scroll), Some(shown)) => scroll.content[1] <= shown.h + 0.5,
        _ => tall <= room + 0.5,
    };
    let next = match s.card_fit {
        // The room changed: measure it again.
        Some(h) if (h - room).abs() > 0.5 => None,
        _ if fits => None,
        _ => Some(room.max(160.)),
    };
    if next != s.card_fit {
        s.card_fit = next;
        s.redraw = true;
    }
}

/// Claims the wheel over the space before layout's scroll pass takes it.
pub fn take_wheel(w: &mut World) {
    if crate::surfaces::effective(w) != crate::surfaces::SurfaceId::Profile {
        return;
    }
    with(w, |w, s| match s.mode {
        Mode::Space => space::take_wheel(w, s),
        Mode::List => {}
    });
}

pub fn action(w: &mut World, host: &HostIntent) -> bool {
    let HostIntent::Command(id) = host else {
        return false;
    };
    let Some(a) = w
        .resource::<Slot>()
        .and_then(|s| s.0.as_ref())
        .and_then(|s| s.actions.get(id).cloned())
    else {
        return false;
    };
    run(w, a);
    true
}

/// Start Tell with `text`, ready to finish: in the field if it's there, or
/// once the bar switches back from asking.
fn prefill(w: &mut World, s: &mut State, text: String) {
    if s.asking {
        s.asking = false;
        s.focus_bar = true;
    } else if let Some(field) = s.teach {
        if let Some(label) = w.get_mut::<Label>(field) {
            label.text = text.clone();
        }
        request_focus(w, field);
    }
    s.teach_text = text;
}

fn run(w: &mut World, a: Action) {
    with(w, |w, s| {
        match a {
            Action::Select(sel) => {
                s.selected = (s.selected.as_ref() != Some(&sel)).then_some(sel);
            }
            // In the space the card is where you are: closing it goes out
            // a level.
            Action::Close if s.mode == Mode::Space => {
                if !space::up(s) {
                    s.selected = None;
                }
            }
            Action::Close => s.selected = None,
            Action::More => s.shown += SHOWN * 2,
            Action::Refresh => {
                s.error = None;
                s.refresh();
            }
            Action::Remember => {
                if s.mutation.is_some() {
                    return;
                }
                let Some(mut request) = teach(&s.teach_text) else {
                    return;
                };
                request.user_id = s.user_id();
                s.notice = Some("Remembering…".into());
                s.mutation = Some(s.enqueue(Kind::Remember(request)));
            }
            Action::Correct(text) => prefill(w, s, text),
            Action::Switch => {
                if let Some(anchor) = s.switch {
                    let menu = view::switch_menu(s);
                    crate::menus::open_below(w, anchor, menu);
                }
                return;
            }
            Action::Activate(id) => {
                if s.mutation.is_none() {
                    s.mutation = Some(s.enqueue(Kind::Activate(id)));
                }
            }
            Action::Menu => {
                if let Some(anchor) = s.more {
                    let busy = s.mutation.is_some();
                    let (loading, known) = (s.loading(), s.profiles.is_some());
                    let menu = crate::menus::Menu::default()
                        .item("Refresh", move |w| {
                            if !loading {
                                run(w, Action::Refresh);
                            }
                        })
                        .enabled(!loading)
                        .separator()
                        .item("Export profile…", move |w| {
                            if !busy {
                                run(w, Action::Export);
                            }
                        })
                        .enabled(known && !busy)
                        .item("Import profile…", move |w| {
                            if !busy {
                                run(w, Action::Import);
                            }
                        })
                        .enabled(known && !busy);
                    crate::menus::open_below(w, anchor, menu);
                }
                return;
            }
            Action::Export => {
                let Some(p) = s.profiles.as_ref() else {
                    return;
                };
                if s.mutation.is_some() {
                    return;
                }
                let id = p.active_profile_id.clone();
                let name = p
                    .profiles
                    .iter()
                    .find(|r| r.profile_id == id)
                    .map(|r| r.display_name.clone())
                    .unwrap_or_default();
                s.notice = Some("Exporting your profile…".into());
                s.mutation = Some(s.enqueue(Kind::Export(id.clone(), file_label(&name, &id))));
            }
            Action::Import => {
                if s.mutation.is_some() {
                    return;
                }
                s.pending = None;
                s.mutation = Some(s.enqueue(Kind::Pick));
            }
            Action::ConfirmImport => {
                if s.mutation.is_some() {
                    return;
                }
                let Some((bundle, _)) = s.pending.take() else {
                    return;
                };
                s.notice = Some("Importing…".into());
                s.mutation = Some(s.enqueue(Kind::Import(bundle)));
            }
            Action::CancelImport => s.pending = None,
            Action::Mode(mode) => s.mode = mode,
            Action::Asking(asking) => {
                s.asking = asking;
                s.focus_bar = true;
            }
            Action::Felt(part) => s.felt = part,
            Action::Stored(key) => s.stored_shown = key,
            Action::OpenNote(path) => {
                crate::notes::open_path(w, path, None);
                return;
            }
            Action::Visit(level) => space::go(s, level),
            Action::Ask => {
                let q = s.ask_text.clone();
                space::ask(s, &q);
            }
        }
        s.redraw = true;
    });
}

pub fn take_commands(w: &mut World) -> Vec<Command> {
    with(w, |_, s| std::mem::take(&mut s.queue)).unwrap_or_default()
}

pub async fn execute(client: &MedousaClient, command: Command) -> Update {
    let result = match &command.kind {
        Kind::Notes => client
            .vault()
            .list_notes(&VaultNotesQuery {
                limit: Some(NOTES),
                ..Default::default()
            })
            .await
            .map(Response::Notes)
            .map_err(|e| e.to_string()),
        Kind::Work => crate::code::list_projects(client)
            .await
            .map(Response::Work)
            .map_err(|e| e.to_string()),
        Kind::Export(id, label) => export(client, id, label).await,
        Kind::Pick => pick(client).await,
        Kind::Import(bundle) => client
            .http()
            .post::<ImportUserProfileResponse, _>(
                "/v1/identity/profiles/import",
                &ImportUserProfileRequest {
                    bundle: (**bundle).clone(),
                    dry_run: false,
                },
            )
            .await
            .map(Response::Imported)
            .map_err(|e| e.to_string()),
        kind => read(client, kind).await,
    };
    Update { command, result }
}

/// Save the profile to a file the person chooses on this device.
async fn export(client: &MedousaClient, id: &str, label: &str) -> Result<Response, String> {
    let bundle = client
        .http()
        .post::<ExportUserProfileResponse, _>(
            "/v1/identity/profiles/export",
            &ExportUserProfileRequest {
                profile_id: id.to_string(),
                session_limit: 500,
                node_limit_per_session: 500,
            },
        )
        .await
        .map_err(|e| e.to_string())?
        .bundle;
    let text = serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())?;
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Export your profile to this device")
        .set_file_name(format!("medousa-profile-{label}.json"))
        .add_filter("Medousa profile", &["json"])
        .save_file()
        .await
    else {
        return Ok(Response::Exported(false));
    };
    let path = file.path().to_path_buf();
    tokio::task::spawn_blocking(move || std::fs::write(path, text))
        .await
        .map_err(|_| "The device save task failed".to_owned())?
        .map_err(|_| "The file couldn't be written. Choose a writable place.".to_owned())?;
    Ok(Response::Exported(true))
}

/// Choose a profile file on this device and ask the workshop what
/// importing it would do, changing nothing yet.
async fn pick(client: &MedousaClient) -> Result<Response, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Import a profile")
        .add_filter("Medousa profile", &["json"])
        .pick_file()
        .await
    else {
        return Ok(Response::Picked(None));
    };
    let bytes = file.read().await;
    let bundle = bundle(&bytes)?;
    let preview = client
        .http()
        .post::<ImportUserProfileResponse, _>(
            "/v1/identity/profiles/import",
            &ImportUserProfileRequest {
                bundle: bundle.clone(),
                dry_run: true,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(Response::Picked(Some((Box::new(bundle), preview))))
}

/// A profile file's bundle: as Medousa exports it, or wrapped in the
/// export response.
pub(crate) fn bundle(bytes: &[u8]) -> Result<ProfileExportBundle, String> {
    if bytes.len() > IMPORT_BYTES {
        return Err("That file is too large to import.".into());
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| "That file isn't a Medousa profile.".to_string())?;
    let inner = match value.get("bundle") {
        Some(b) if b.is_object() => b.clone(),
        _ => value,
    };
    serde_json::from_value(inner).map_err(|_| "That file isn't a Medousa profile.".to_string())
}

/// A file name part for a profile: its name in lowercase words.
fn file_label(name: &str, id: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        id.chars().filter(|c| c.is_alphanumeric()).take(8).collect()
    } else {
        words.join("-")
    }
}

async fn read(client: &MedousaClient, kind: &Kind) -> Result<Response, String> {
    let http = client.http();
    match kind {
        Kind::Profiles => http
            .get::<ListUserProfilesResponse>("/v1/identity/profiles")
            .await
            .map(Response::Profiles),
        Kind::Context(user_id) => http
            .post::<Value, _>(
                "/v1/identity/context",
                &IdentityContextRequest {
                    user_id: user_id.clone(),
                    persona_id: None,
                    channel_id: None,
                    policy_profile: None,
                    relationship_limit: Some(64),
                    mode: Some("cognitive".into()),
                },
            )
            .await
            .map(Response::Context),
        Kind::Nodes => http
            .get_query::<LocusNodesListResponse>(
                "/v1/locus/nodes",
                &[("limit", RECENT.to_string())],
            )
            .await
            .map(Response::Nodes),
        Kind::Session(id) => http
            .get_query::<LocusNodesListResponse>(
                "/v1/locus/nodes",
                &[("session_id", id.clone()), ("limit", RECENT.to_string())],
            )
            .await
            .map(Response::Nodes),
        Kind::Remember(r) => http
            .post::<IdentityRememberResponse, _>("/v1/identity/remember", r)
            .await
            .map(Response::Remembered),
        Kind::Stored(key) => http
            .get::<LocusNodeDetailResponse>(&format!(
                "/v1/locus/nodes/{}",
                urlencoding::encode(key)
            ))
            .await
            .map(Response::Stored),
        Kind::Activate(id) => http
            .put::<SetActiveUserProfileResponse, _>(
                "/v1/identity/profiles/active",
                &SetActiveUserProfileRequest {
                    profile_id: id.clone(),
                },
            )
            .await
            .map(|_| Response::Activated),
        Kind::Notes | Kind::Export(..) | Kind::Pick | Kind::Import(_) | Kind::Work => {
            unreachable!("answered in execute")
        }
    }
    .map_err(|e| e.to_string())
}

pub fn apply(w: &mut World, u: Update) {
    with(w, |_, s| apply_state(s, u));
}

fn apply_state(s: &mut State, u: Update) {
    let serial = Some(u.command.serial);
    let current = match u.command.kind {
        Kind::Profiles => s.profiles_read == serial,
        Kind::Context(_) => s.context_read == serial,
        Kind::Nodes => s.nodes_read == serial,
        Kind::Session(_) => s.session_read.as_ref().map(|(n, _)| *n) == serial,
        Kind::Notes => s.notes_read == serial,
        Kind::Work => s.work_read == serial,
        Kind::Stored(_) => s.stored_read.as_ref().map(|(n, _)| *n) == serial,
        Kind::Remember(_) | Kind::Activate(_) | Kind::Export(..) | Kind::Pick | Kind::Import(_) => {
            s.mutation == serial
        }
    };
    if !current {
        return;
    }
    s.redraw = true;
    s.space.stale = true;
    match (u.command.kind, u.result) {
        (Kind::Profiles, result) => {
            s.profiles_read = None;
            match result {
                Ok(Response::Profiles(p)) => s.profiles = Some(p),
                Err(e) => s.error = Some(e),
                _ => {}
            }
            // The context follows either way: without a resolved user the
            // daemon reads its default one.
            s.context_read = Some(s.enqueue(Kind::Context(s.user_id())));
        }
        (Kind::Context(_), result) => {
            s.context_read = None;
            match result {
                Ok(Response::Context(c)) => {
                    s.entries = entries(&c);
                    s.space.stale = true;
                    s.context = Some(c);
                    s.error = None;
                }
                // A failed refresh keeps what was known.
                Err(e) => s.error = Some(e),
                _ => {}
            }
        }
        (Kind::Nodes, result) => {
            s.nodes_read = None;
            match result {
                Ok(Response::Nodes(mut n)) => {
                    n.nodes.sort_by_key(|n| std::cmp::Reverse(n.timestamp));
                    s.nodes = Some(n.nodes);
                    s.space.read.clear();
                    s.space.stale = true;
                }
                Err(e) => s.error = Some(e),
                _ => {}
            }
        }
        (Kind::Session(id), result) => {
            s.session_read = None;
            match result {
                Ok(Response::Nodes(n)) => space::merge(s, id, n.nodes),
                Err(e) => s.error = Some(e),
                _ => {}
            }
        }
        (Kind::Remember(_), result) => {
            s.mutation = None;
            match result {
                Ok(Response::Remembered(r)) => {
                    s.notice = Some(remembered(&r));
                    s.teach_text.clear();
                    s.clear_field = true;
                    s.context_read = None;
                    s.profiles_read = None;
                    s.refresh();
                }
                Err(e) => s.notice = Some(format!("Couldn't remember that: {e}")),
                _ => {}
            }
        }
        (Kind::Activate(_), result) => {
            s.mutation = None;
            match result {
                Ok(_) => {
                    s.selected = None;
                    s.reload();
                }
                Err(e) => s.notice = Some(format!("Couldn't switch profiles: {e}")),
            }
        }
        (Kind::Notes, result) => {
            s.notes_read = None;
            match result {
                Ok(Response::Notes(n)) => {
                    s.notes = Some(n.notes);
                    s.space.stale = true;
                }
                Err(e) => s.error = Some(e),
                _ => {}
            }
        }
        (Kind::Stored(key), result) => {
            s.stored_read = None;
            // An engine too old to look it up, or a memory gone since, is
            // left as the card already shows it.
            let read = match result {
                Ok(Response::Stored(d)) => Some(memory::read(&d.raw, &d.node.context_summary)),
                _ => None,
            };
            s.stored.insert(key, read);
        }
        (Kind::Work, result) => {
            s.work_read = None;
            // Without Forge the map has no projects; nothing else changes.
            s.work = Some(match result {
                Ok(Response::Work(Value::Array(items))) => items,
                _ => vec![],
            });
        }
        (Kind::Export(..), result) => {
            s.mutation = None;
            s.notice = match result {
                Ok(Response::Exported(true)) => Some("Exported your profile.".into()),
                Ok(_) => None,
                Err(e) => Some(format!("Couldn't export your profile: {e}")),
            };
        }
        (Kind::Pick, result) => {
            s.mutation = None;
            match result {
                Ok(Response::Picked(picked)) => {
                    s.pending = picked;
                    s.notice = None;
                }
                Err(e) => s.notice = Some(format!("Couldn't import that file: {e}")),
                _ => {}
            }
        }
        (Kind::Import(_), result) => {
            s.mutation = None;
            match result {
                Ok(Response::Imported(r)) => {
                    let message = r.message.trim();
                    s.notice = Some(if message.is_empty() {
                        "Imported the profile.".into()
                    } else {
                        message.to_string()
                    });
                    s.selected = None;
                    s.reload();
                }
                Err(e) => s.notice = Some(format!("Couldn't import the profile: {e}")),
                _ => {}
            }
        }
    }
}

/// What the daemon said about a remembered fact, for the person.
fn remembered(r: &IdentityRememberResponse) -> String {
    let message = r.message.trim();
    if !message.is_empty() {
        message.to_string()
    } else if r.requires_confirmation {
        "Medousa will ask before keeping that.".into()
    } else if r.committed {
        "Remembered.".into()
    } else {
        "Nothing changed.".into()
    }
}

/// A preference's value as text.
pub(crate) fn display(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(_) | Value::Number(_) => v.to_string(),
        other => other.to_string(),
    }
}

fn words(s: &str) -> String {
    s.split(['_', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn kind_slug(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_lowercase(),
        Some(Value::Object(o)) => {
            let ty = o.get("type").and_then(Value::as_str).map(str::trim);
            let value = o.get("value").and_then(Value::as_str).map(str::trim);
            match (ty, value) {
                (Some("Legacy"), Some(v)) if !v.is_empty() => v.to_lowercase(),
                (Some(t), _) if !t.is_empty() => t.to_lowercase(),
                _ => "knows".into(),
            }
        }
        _ => "knows".into(),
    }
}

fn kind_label(v: Option<&Value>) -> String {
    let slug = kind_slug(v);
    if slug == "knows" {
        "Knows".into()
    } else {
        words(&slug)
    }
}

/// `role:lead_engineer` reads "lead engineer", `employer:Acme` "at Acme".
fn tags(tags: &[Value]) -> Option<String> {
    let parts: Vec<String> = tags
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| match t.split_once(':') {
            Some((prefix, value)) if !value.trim().is_empty() => {
                let value = value.trim();
                match prefix.trim().to_lowercase().as_str() {
                    "role" => value.replace('_', " "),
                    "employer" => format!("at {value}"),
                    _ => value.to_string(),
                }
            }
            _ => t.to_string(),
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn role(rel: &Value) -> Option<String> {
    let kind = kind_label(rel.get("relationship_kind"));
    let detail = rel
        .get("policy_tags")
        .and_then(Value::as_array)
        .and_then(|t| tags(t));
    if kind != "Knows" {
        Some(match detail {
            Some(d) => format!("{kind} · {d}"),
            None => kind,
        })
    } else {
        detail
    }
}

fn contact_of(rel: &Value) -> Option<&str> {
    let target = rel.get("target_entity_ref")?;
    (target.get("entity_type")?.as_str()? == "ContactEntity")
        .then(|| target.get("entity_id")?.as_str())
        .flatten()
}

fn str_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn prefix(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Everything the identity context knows, as profile entries: people with
/// their role, facts, preferences, and connections to no one listed.
pub(crate) fn entries(context: &Value) -> Vec<Entry> {
    let empty = vec![];
    let list = |key: &str| context.get(key).and_then(Value::as_array).unwrap_or(&empty);
    let relationships = list("relationships");
    let contacts = list("contacts");
    let by_contact: HashMap<&str, &Value> = relationships
        .iter()
        .filter_map(|r| Some((contact_of(r)?, r)))
        .collect();
    let mut out = vec![];
    for contact in contacts {
        let id = str_at(contact, "contact_id");
        let name = str_at(contact, "display_name").trim();
        if name.is_empty() {
            continue;
        }
        let rel = by_contact.get(id).copied();
        out.push(Entry {
            id: format!("contact:{id}"),
            shelf: Shelf::Person,
            title: name.into(),
            detail: rel
                .and_then(role)
                .unwrap_or_else(|| "Person in your profile".into()),
            trust: rel.and_then(|r| r.get("trust_level")?.as_f64()),
            confidence: rel.and_then(|r| r.get("confidence")?.as_f64()),
            correction: format!("{name} is my "),
        });
    }
    for claim in list("flattened_claims") {
        let summary = str_at(claim, "summary").trim();
        if summary.is_empty() {
            continue;
        }
        out.push(Entry {
            id: format!("claim:{}", str_at(claim, "claim_id")),
            shelf: Shelf::Fact,
            title: summary.into(),
            detail: String::new(),
            trust: None,
            confidence: claim.get("confidence").and_then(Value::as_f64),
            correction: summary.into(),
        });
    }
    let user = context.get("user");
    let preferences = user
        .and_then(|u| u.get("preferences"))
        .and_then(Value::as_object);
    let timezone = preferences
        .and_then(|p| p.get("timezone"))
        .map(display)
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            user.map(|u| str_at(u, "timezone").trim().to_string())
                .filter(|t| !t.is_empty())
        });
    if let Some(tz) = timezone {
        out.push(Entry {
            id: "pref:timezone".into(),
            shelf: Shelf::Preference,
            title: "Timezone".into(),
            correction: "My timezone is ".into(),
            detail: tz,
            trust: None,
            confidence: None,
        });
    }
    for (key, value) in preferences.into_iter().flatten() {
        let shown = display(value);
        if key == "timezone" || shown.trim().is_empty() {
            continue;
        }
        let note = key.starts_with("note_");
        out.push(Entry {
            id: format!("pref:{key}"),
            shelf: if note { Shelf::Fact } else { Shelf::Preference },
            title: if note {
                "Saved fact".into()
            } else {
                words(key)
            },
            correction: match key.as_str() {
                "display_name" => "Call me ".into(),
                "preference" => "I prefer ".into(),
                _ => shown.clone(),
            },
            detail: shown,
            trust: None,
            confidence: None,
        });
    }
    let listed: Vec<&str> = contacts.iter().map(|c| str_at(c, "contact_id")).collect();
    for rel in relationships {
        if contact_of(rel).is_some_and(|c| listed.contains(&c)) {
            continue;
        }
        let role = role(rel).unwrap_or_else(|| kind_label(rel.get("relationship_kind")));
        out.push(Entry {
            id: format!("relationship:{}", str_at(rel, "relationship_id")),
            shelf: Shelf::Connection,
            title: role.clone(),
            detail: String::new(),
            trust: rel.get("trust_level").and_then(Value::as_f64),
            confidence: rel.get("confidence").and_then(Value::as_f64),
            correction: role,
        });
    }
    out.sort_by(|a, b| {
        a.shelf
            .rank()
            .cmp(&b.shelf.rank())
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    out
}

static PERSON: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)^([A-Za-z][\w\s'.-]{0,40}?)\s+is\s+my\s+(.+)$").unwrap()
});
/// "My manager is Sam": a person, by the relationship named first.
static RELATION: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)^my\s+((?:\w+\s+)?(?:manager|boss|lead|mentor|colleague|coworker|co-worker|teammate|report|partner|wife|husband|sister|brother|mother|father|mom|dad|son|daughter|friend|doctor|assistant))\s+is\s+([A-Za-z][\w\s'.-]{0,40})$",
    )
    .unwrap()
});
static TIMEZONE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)(?:my\s+)?(?:timezone|time zone)\s*(?:is|:)\s*([A-Za-z0-9_/+-]+)")
        .unwrap()
});
static PREFER: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^I\s+(?:prefer|like)\s+(.+)$").unwrap());
static CALL_ME: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^call\s+me\s+(.+)$").unwrap());

/// What someone typed into "Tell Medousa", as something to remember: "Sam
/// is my manager" and "My manager is Sam" are a person, "My timezone is …", "I prefer …" and "Call
/// me …" are preferences, and anything else is a note. Empty is nothing.
pub(crate) fn teach(text: &str) -> Option<IdentityRememberRequest> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let make = |kind: &str, subject: &str, statement: &str| IdentityRememberRequest {
        user_id: None,
        fact_kind: kind.into(),
        subject: subject.trim().into(),
        statement: statement.trim().into(),
        attributes: vec![],
        source: Some("user_direct".into()),
    };
    Some(if let Some(c) = PERSON.captures(text) {
        make("person", &c[1], &c[2])
    } else if let Some(c) = RELATION.captures(text) {
        make("person", &c[2], &c[1])
    } else if let Some(c) = TIMEZONE.captures(text) {
        make("preference", "timezone", &c[1])
    } else if let Some(c) = PREFER.captures(text) {
        make("preference", "preference", &c[1])
    } else if let Some(c) = CALL_ME.captures(text) {
        make("preference", "display_name", &c[1])
    } else {
        make("note", &prefix(text, 48), text)
    })
}

/// A memory's posture, as the person felt it then: stability, friction,
/// logic, autonomy, and ψ.
pub(crate) fn posture(node: &LocusNodeSummary) -> Option<[(&'static str, f64); 5]> {
    let avec = node.user_avec.as_ref()?;
    let at = |key: &str| avec.get(key).and_then(Value::as_f64);
    Some([
        ("Stability", at("stability")?),
        ("Friction", at("friction")?),
        ("Logic", at("logic")?),
        ("Autonomy", at("autonomy")?),
        ("ψ", at("psi")?),
    ])
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;
