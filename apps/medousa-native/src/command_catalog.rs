//! What ⌘K can offer: entries gathered from the shell's own state, grouped
//! into lenses while the field is empty and ranked once something is typed.
//! The order and weights follow medousa-home's command registry. Some rows
//! lead to a second page: a prompt, the vault's search or saved servers.
use super::{
    activity_tree::{Node, State, Tidy},
    command_memory as memory, *,
};
use crate::{
    multiplexer_model::Resource,
    surfaces::SurfaceId,
    terminal::{Server, Servers},
};
use rndr_ui::palette::PaletteCommand;
use std::hash::{Hash, Hasher};

/// Most results a typed query shows.
const LIMIT: usize = 48;
/// Avatar size on a two-line row.
const AVATAR: f32 = 24.;

const DESTINATIONS: [(SurfaceId, Icon, &str, &str); 9] = {
    use SurfaceId::*;
    [
        (Chat, Icon::MessageCircle, "Chat", "Conversations"),
        (
            Workspace,
            Icon::Layers,
            "Workspace",
            "Desktops, panes and tabs",
        ),
        (Notes, Icon::Book, "Notes", "Your vault"),
        (Code, Icon::Code, "Code", "Projects and files"),
        (Create, Icon::PenLine, "Create", "Canvas and sketches"),
        (Reviews, Icon::Check, "Reviews", "Changes waiting on you"),
        (Calendar, Icon::Calendar, "Calendar", "Events and schedules"),
        (Peers, Icon::Users, "Peers", "Connected workshops"),
        (
            Settings,
            Icon::Settings,
            "Settings",
            "Appearance, models and connection",
        ),
    ]
};

/// What an entry opens or does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Target {
    Go(SurfaceId),
    NewChat,
    NewShell,
    /// Needs a name or address first.
    Ask(Prompt),
    /// Run the prompt on show with what is typed.
    Submit,
    SearchNotes,
    Servers,
    Server(Server),
    LoadServers,
    /// Pin what is on screen.
    PinCurrent,
    ClearPins,
    SearchChats,
    ToggleSidebar,
    ReloadChat,
    Connection,
    Activity,
    /// A row of the activity page.
    Event(String),
    LoadActivity,
    Tidy(Tidy),
    Chat(String),
    Note(String),
    Bot(String),
    Work(String, Option<String>),
    Desktop(u64),
    Tab {
        desktop: u64,
        tab: u64,
    },
}

/// An action that asks for one line of text before it runs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Prompt {
    Note,
    Desktop,
    RenameDesktop(u64),
    RenameChat(String),
    Web,
}
impl Prompt {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Note => "New note",
            Self::Desktop => "New desktop",
            Self::RenameDesktop(_) => "Rename desktop",
            Self::RenameChat(_) => "Rename conversation",
            Self::Web => "Open in browser",
        }
    }
    fn wants(&self) -> &'static str {
        match self {
            Self::Note => "Note title",
            Self::Desktop => "Desktop name",
            Self::RenameDesktop(_) | Self::RenameChat(_) => "New name",
            Self::Web => "Address or search",
        }
    }
    fn kind(&self) -> Kind {
        match self {
            Self::Note | Self::Desktop => Kind::Create,
            _ => Kind::Action,
        }
    }
    /// Where the result ends up.
    fn place(&self) -> &'static str {
        match self {
            Self::Note => "In your vault",
            Self::Desktop | Self::RenameDesktop(_) => "In the Workspace",
            Self::RenameChat(_) => "This conversation",
            Self::Web => "In a browser tab",
        }
    }
    fn verb(&self) -> &'static str {
        match self {
            Self::Note | Self::Desktop => "Create",
            Self::RenameDesktop(_) | Self::RenameChat(_) => "Rename",
            Self::Web => "Open",
        }
    }
    fn icon(&self) -> Icon {
        match self {
            Self::Note => Icon::Book,
            Self::Desktop => Icon::Layers,
            Self::RenameDesktop(_) | Self::RenameChat(_) => Icon::PenLine,
            Self::Web => Icon::Globe,
        }
    }
    /// The text it would run with: what is typed, or a name of its own.
    pub fn value(&self, world: &World, typed: &str) -> Option<String> {
        let typed = typed.trim();
        if typed.is_empty() {
            return matches!(self, Self::Desktop)
                .then(|| crate::multiplexer::desktops(world).map(|m| m.free_name()))
                .flatten();
        }
        (*self != Self::Note || crate::notes::valid_title(typed)).then(|| typed.to_owned())
    }
}

/// A second page of the palette. Escape returns to the results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Prompt(Prompt),
    Notes,
    Servers,
    /// A question about the tasks activity is holding.
    Tidy,
}
impl Step {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Prompt(p) => p.title(),
            Self::Notes => "Search notes",
            Self::Servers => "SSH terminal",
            Self::Tidy => "Tidy up",
        }
    }
    pub fn placeholder(&self) -> &'static str {
        match self {
            Self::Prompt(p) => p.wants(),
            Self::Notes => "Search notes",
            Self::Servers => "Search saved SSH servers",
            Self::Tidy => "Return to go ahead, Escape to keep them",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Go,
    Action,
    Create,
    Chat,
    Note,
    Bot,
    Work,
    Desktop,
    Tab,
    Server,
    Event(&'static str),
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Go => "Go to",
            Self::Action => "Action",
            Self::Create => "Create",
            Self::Chat => "Conversation",
            Self::Note => "Note",
            Self::Bot => "Bot",
            Self::Work => "Work",
            Self::Desktop => "Desktop",
            Self::Tab => "Tab",
            Self::Server => "SSH server",
            Self::Event(kind) => kind,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    pub target: Target,
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub icon: Icon,
    pub image: Option<u64>,
    pub badge: Option<(String, BadgeTone)>,
    pub verb: &'static str,
    /// Other words that find it.
    pub keywords: &'static str,
    pub enabled: bool,
    /// The pinned slot it holds.
    pub pin: Option<usize>,
    /// How deep it sits under the rows above.
    pub indent: u8,
    /// How much habit lifts it in a search.
    habit: f32,
}
impl Entry {
    fn new(target: Target, kind: Kind, icon: Icon, title: &str, subtitle: &str) -> Self {
        Self {
            target,
            kind,
            title: title.into(),
            subtitle: subtitle.into(),
            icon,
            image: None,
            badge: None,
            verb: match kind {
                Kind::Action => "Run",
                Kind::Create => "Create",
                _ => "Open",
            },
            keywords: "",
            enabled: true,
            pin: None,
            indent: 0,
            habit: 0.,
        }
    }
    /// An action that asks for text before it runs.
    fn asks(prompt: Prompt, kind: Kind, subtitle: &str) -> Self {
        let mut e = Self::new(
            Target::Ask(prompt.clone()),
            kind,
            prompt.icon(),
            prompt.title(),
            subtitle,
        );
        e.verb = "Continue";
        e
    }
    /// A row that only says something.
    fn says(icon: Icon, title: &str, subtitle: &str) -> Self {
        let mut e = Self::new(Target::Submit, Kind::Action, icon, title, subtitle);
        e.enabled = false;
        e
    }
    fn server(server: Server) -> Self {
        let mut e = Self::new(
            Target::Server(server.clone()),
            Kind::Server,
            Icon::Globe,
            &format!("SSH · {}", server.name),
            &server.address,
        );
        e.verb = "Connect";
        e
    }
    fn keywords(mut self, words: &'static str) -> Self {
        self.keywords = words;
        self
    }
    /// The same thing keeps its id between queries. Section rows own the
    /// high bit.
    pub fn id(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.target.hash(&mut hasher);
        hasher.finish() & !(1 << 63)
    }
    pub fn command(&self, group: &str, platform: Platform) -> PaletteCommand {
        let mut c = PaletteCommand::new(self.id(), &self.title);
        c.group = Some(group.into());
        c.icon = Some(self.icon);
        c.image = self.image;
        c.subtitle = self.subtitle.clone();
        c.verb = self.verb.into();
        c.enabled = self.enabled;
        c.indent = self.indent;
        if let Some(slot) = self.pin {
            c.shortcut = pin_key(slot).display(platform);
        }
        if let Some((text, tone)) = &self.badge {
            c.badge = text.clone();
            c.badge_tone = *tone;
        }
        c
    }
}

/// The chord that opens a pinned slot while the palette is up.
pub(super) fn pin_key(slot: usize) -> Keystroke {
    Keystroke::character(char::from(b'1' + slot as u8)).primary()
}
/// The destination remembered by its `Debug` name.
pub(super) fn destination(name: &str) -> Option<SurfaceId> {
    DESTINATIONS
        .iter()
        .map(|d| d.0)
        .find(|s| format!("{s:?}") == name)
}

/// Views of Home while nothing is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lens {
    Overview,
    Recent,
    Create,
    Actions,
    /// What the workshop is doing. Typing filters it.
    Activity,
}
impl Lens {
    pub const ALL: [(Self, &str); 5] = [
        (Self::Overview, "Overview"),
        (Self::Recent, "Recent"),
        (Self::Create, "Create"),
        (Self::Actions, "Actions"),
        (Self::Activity, "Activity"),
    ];
}

/// Typed prefixes: `>` runs an action, `+` creates something.
pub(super) const ACTIONS: char = '>';
pub(super) const CREATE: char = '+';

pub(super) fn resource_icon(resource: &Resource) -> Icon {
    match resource {
        Resource::Chat { .. } => Icon::MessageCircle,
        Resource::Terminal { .. } => Icon::Terminal,
        Resource::Note { .. } => Icon::Book,
        Resource::Code { .. } | Resource::FolderCode { .. } | Resource::UntitledCode { .. } => {
            Icon::FileCode
        }
        Resource::Create { .. } => Icon::PenTool,
        Resource::Review { .. } => Icon::CheckCheck,
        Resource::Browser => Icon::Globe,
    }
}

fn resource_name(resource: &Resource) -> &'static str {
    match resource {
        Resource::Chat { .. } => "Conversation",
        Resource::Terminal { .. } => "Shell",
        Resource::Note { .. } => "Note",
        Resource::Code { .. } | Resource::FolderCode { .. } | Resource::UntitledCode { .. } => {
            "Code"
        }
        Resource::Create { .. } => "Create",
        Resource::Review { .. } => "Review",
        Resource::Browser => "Browser",
    }
}

/// Everything reachable from Home.
fn gather(world: &mut World) -> Vec<Entry> {
    use {Entry as E, Kind as K, Target as T};
    let mut out = vec![];
    let online = world
        .resource::<Model>()
        .is_some_and(|m| m.commands.is_some());
    out.push(
        E::new(
            T::NewChat,
            K::Create,
            Icon::Plus,
            "New chat",
            "Start a conversation",
        )
        .keywords("conversation session message"),
    );
    out.push(
        E::new(
            T::NewShell,
            K::Create,
            Icon::Terminal,
            "New shell",
            "Open a terminal in the Workspace",
        )
        .keywords("terminal console command line"),
    );
    out.push(
        E::asks(Prompt::Note, K::Create, "Start a note in your vault")
            .keywords("write markdown document"),
    );
    out.push(
        E::asks(
            Prompt::Desktop,
            K::Create,
            "An empty arrangement in the Workspace",
        )
        .keywords("workspace layout panes"),
    );
    let mut search = E::new(
        T::SearchNotes,
        K::Action,
        Icon::Search,
        "Search notes",
        "Titles and everything written in your vault",
    )
    .keywords("find vault");
    search.verb = "Continue";
    out.push(search);
    let mut ssh = E::new(
        T::Servers,
        K::Action,
        Icon::Globe,
        "Open SSH terminal",
        "Choose a saved server",
    )
    .keywords("remote shell server connect");
    ssh.verb = "Continue";
    out.push(ssh);
    out.push(
        E::asks(Prompt::Web, K::Action, "An address, or a web search")
            .keywords("url web internet page"),
    );
    if let Some(m) = crate::multiplexer::desktops(world) {
        let d = m.active();
        out.push(
            E::asks(Prompt::RenameDesktop(d.id), K::Action, &d.name).keywords("workspace name"),
        );
    }
    out.push(
        E::new(
            T::SearchChats,
            K::Action,
            Icon::Search,
            "Search conversations",
            "Search the conversation sidebar",
        )
        .keywords("find chats history"),
    );
    out.push(
        E::new(
            T::ToggleSidebar,
            K::Action,
            Icon::PanelLeft,
            "Toggle conversation sidebar",
            "Show or hide the list beside Chat",
        )
        .keywords("hide show panel"),
    );
    let mut reload = E::new(
        T::ReloadChat,
        K::Action,
        Icon::RefreshCw,
        "Reload conversation",
        "Fetch the current conversation again",
    )
    .keywords("refresh");
    reload.enabled = online;
    out.push(reload);
    let mut connection = E::new(
        T::Connection,
        K::Action,
        Icon::Info,
        if online {
            "Connection settings"
        } else {
            "Reconnect"
        },
        if online {
            "Workshop address and pairing"
        } else {
            "The workshop is offline"
        },
    )
    .keywords("workshop daemon server network reconnect");
    if !online {
        connection.badge = Some(("Offline".into(), BadgeTone::Warning));
    }
    out.push(connection);
    let work = workshop_status::active_work(world);
    let mut activity = E::new(
        T::Activity,
        K::Action,
        Icon::Layers,
        "Workshop activity",
        &match work.len() {
            0 => "What ran and what needs you".into(),
            n => format!("{n} in motion"),
        },
    )
    .keywords("work jobs tasks running schedules");
    activity.verb = "Continue";
    out.push(activity);
    // Only places you can go: the current destination isn't offered.
    let current = crate::surfaces::active(world);
    if let Some((target, title)) = showing(world) {
        if let Target::Chat(session) = &target {
            let rename = Prompt::RenameChat(session.clone());
            let mut e = E::asks(rename, K::Action, &title);
            e.enabled = online;
            out.push(e.keywords("chat title name"));
        }
        let verb = match memory::slot(world, &target) {
            Some(_) => "Unpin",
            None => "Pin",
        };
        out.push(
            E::new(
                T::PinCurrent,
                K::Action,
                Icon::Pin,
                &format!("{verb} current"),
                &title,
            )
            .keywords("keep favorite favourite slot"),
        );
    }
    if memory::pins(world).iter().any(Option::is_some) {
        out.push(E::new(
            T::ClearPins,
            K::Action,
            Icon::X,
            "Clear all pins",
            "Empty the pinned slots",
        ));
    }
    for (surface, icon, title, about) in DESTINATIONS {
        if surface != current {
            out.push(E::new(T::Go(surface), K::Go, icon, title, about).keywords("go open"));
        }
    }
    for bot in crate::bots::roster(world) {
        let about = bot.role_description.as_deref().unwrap_or("").trim();
        let mut e = E::new(
            T::Bot(bot.bot_id.to_string()),
            K::Bot,
            Icon::Sparkles,
            &bot.display_name,
            if about.is_empty() { "Bot" } else { about },
        );
        e.verb = "Chat";
        e.image = Some(crate::bot_assets::texture(
            world,
            bot.avatar_ref.as_deref().unwrap_or_default(),
            AVATAR,
        ));
        out.push(e);
    }
    let open = conversations::workspace_items(world);
    let active = active_chat_session(world).filter(|_| current == SurfaceId::Chat);
    for (session, title) in conversations::workspace_catalog(world) {
        // Bots offer their own conversations; the one on screen isn't offered.
        if active.as_ref() == Some(&session) || crate::bots::is_bot_session(world, &session) {
            continue;
        }
        let title = Some(title.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("Untitled chat");
        let subtitle = if open.iter().any(|o| o.session.as_ref() == Some(&session)) {
            "Conversation · open"
        } else {
            "Conversation"
        };
        out.push(E::new(
            T::Chat(session),
            K::Chat,
            Icon::MessageCircle,
            title,
            subtitle,
        ));
    }
    for note in crate::notes::recent_notes(world) {
        let name = note.path.rsplit('/').next().unwrap_or(&note.path);
        let title = Some(note.title.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or(name);
        let subtitle = format!(
            "{} · {}",
            note.path,
            visual::relative_day(note.modified_at_utc)
        );
        out.push(E::new(
            T::Note(note.path.clone()),
            K::Note,
            Icon::Book,
            title,
            &subtitle,
        ));
    }
    let sessions = conversations::workspace_catalog(world);
    for w in work {
        let conversation = sessions
            .iter()
            .find(|s| Some(&s.0) == w.session.as_ref() && !s.1.trim().is_empty());
        let mut e = E::new(
            T::Work(w.title.clone(), w.session.clone()),
            K::Work,
            Icon::Layers,
            &w.title,
            &conversation.map_or("Work".into(), |s| format!("In {}", s.1.trim())),
        );
        let tone = if w.attention() {
            BadgeTone::Warning
        } else {
            BadgeTone::Info
        };
        e.badge = Some((w.status.clone(), tone));
        e.enabled = w.session.is_some();
        out.push(e);
    }
    if let Servers::Ready(servers) = crate::terminal::servers(world) {
        out.extend(servers.into_iter().map(E::server));
    }
    let desktops = crate::multiplexer::desktops(world).map(|m| m.desktops.clone());
    for d in desktops.unwrap_or_default() {
        let tabs = d.groups.iter().map(|g| g.tabs.len()).sum::<usize>();
        out.push(
            E::new(
                T::Desktop(d.id),
                K::Desktop,
                Icon::Layers,
                &d.name,
                &format!("Desktop · {}", count(tabs, "tab")),
            )
            .keywords("workspace"),
        );
    }
    // A pin keeps its slot even when its thing isn't otherwise listed.
    for pin in memory::pins(world).into_iter().flatten() {
        if let Some(target) = pin.target()
            && !out.iter().any(|e| e.target == target)
        {
            let (kind, icon) = match target {
                T::Chat(_) => (K::Chat, Icon::MessageCircle),
                T::Note(_) => (K::Note, Icon::Book),
                T::Bot(_) => (K::Bot, Icon::Sparkles),
                T::Desktop(_) => (K::Desktop, Icon::Layers),
                _ => (K::Go, Icon::PanelLeft),
            };
            out.push(E::new(target, kind, icon, &pin.title, kind.label()));
        }
    }
    let habit = memory::habit(world);
    for e in &mut out {
        e.pin = memory::slot(world, &e.target);
        e.habit = habit(&e.target);
    }
    out
}

/// What is on screen, and its name.
pub(super) fn showing(world: &World) -> Option<(Target, String)> {
    let surface = crate::surfaces::active(world);
    if surface == SurfaceId::Chat
        && let Some(session) = active_chat_session(world)
    {
        let title = conversations::workspace_catalog(world)
            .into_iter()
            .find(|s| s.0 == session)
            .map(|s| s.1.trim().to_owned())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Untitled chat".into());
        return Some((Target::Chat(session), title));
    }
    if surface == SurfaceId::Notes
        && let Some(path) = crate::notes::selected_path(world)
    {
        let title = path.rsplit('/').next().unwrap_or(&path);
        let title = title.trim_end_matches(".md").to_owned();
        return Some((Target::Note(path), title));
    }
    DESTINATIONS
        .iter()
        .find(|d| d.0 == surface)
        .map(|d| (Target::Go(surface), d.2.to_owned()))
}

pub(super) fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A desktop's own tabs, after the desktop itself.
fn desktop(world: &World, id: u64) -> Vec<(String, Entry)> {
    let Some(d) =
        crate::multiplexer::desktops(world).and_then(|m| m.desktops.iter().find(|d| d.id == id))
    else {
        return vec![];
    };
    let panes = d.root.group_ids();
    let mut whole = Entry::new(
        Target::Desktop(id),
        Kind::Desktop,
        Icon::Layers,
        &d.name,
        &format!("Desktop · {}", count(panes.len(), "pane")),
    );
    whole.verb = "Switch";
    let mut out = vec![("Desktop".into(), whole)];
    for (i, group) in panes
        .iter()
        .filter_map(|id| d.groups.iter().find(|g| g.id == *id))
        .enumerate()
    {
        for tab in &group.tabs {
            let e = Entry::new(
                Target::Tab {
                    desktop: id,
                    tab: tab.id,
                },
                Kind::Tab,
                resource_icon(&tab.resource),
                &tab.title,
                &format!("{} · Pane {}", resource_name(&tab.resource), i + 1),
            );
            out.push(("Tabs".into(), e));
        }
    }
    out
}

/// The rows for what is typed and where, as (group, entry). One thing
/// appears once, in the first group that wants it.
pub(super) fn rows(
    world: &mut World,
    scope: Option<u64>,
    lens: Lens,
    mode: Option<char>,
    filter: &str,
) -> Vec<(String, Entry)> {
    let query = filter.trim().to_lowercase();
    if let Some(id) = scope {
        let rows = desktop(world, id);
        return if query.is_empty() {
            rows
        } else {
            ranked(rows, &query)
        };
    }
    if lens == Lens::Activity && mode.is_none() {
        return activity(world, filter);
    }
    let all = gather(world);
    let lens = match mode {
        Some(ACTIONS) => Lens::Actions,
        Some(CREATE) => Lens::Create,
        _ if !query.is_empty() => {
            let rows = all.into_iter().map(|e| ("All results".into(), e)).collect();
            return ranked(rows, &query);
        }
        _ => lens,
    };
    let mut rows: Vec<(String, Entry)> = vec![];
    let mut take = |group: &str, most: usize, wanted: &dyn Fn(&Entry) -> bool| {
        let found: Vec<_> = all
            .iter()
            .filter(|e| wanted(e) && !rows.iter().any(|(_, r)| r.target == e.target))
            .take(most)
            .cloned()
            .collect();
        rows.extend(found.into_iter().map(|e| (group.to_owned(), e)));
    };
    let kind = |k: Kind| move |e: &Entry| e.kind == k;
    match lens {
        Lens::Overview => {
            // What is waiting on you, then the most common start.
            take("Suggested", 3, &|e| {
                e.badge.as_ref().is_some_and(|b| b.1 == BadgeTone::Warning)
            });
            take("Suggested", 1, &|e| e.target == Target::NewChat);
            for slot in 0..memory::SLOTS {
                take("Pinned", 1, &|e| e.pin == Some(slot));
            }
            take("Continue", 3, &kind(Kind::Chat));
            take("Continue", 2, &kind(Kind::Note));
            take("Continue", 2, &kind(Kind::Work));
            take("Bots", 3, &kind(Kind::Bot));
            take("Go to", usize::MAX, &kind(Kind::Go));
        }
        Lens::Recent => {
            take("Conversations", 8, &kind(Kind::Chat));
            take("Notes", 6, &kind(Kind::Note));
            take("Bots", 3, &kind(Kind::Bot));
            take("Work", 6, &kind(Kind::Work));
        }
        Lens::Create => take("Create", usize::MAX, &kind(Kind::Create)),
        Lens::Actions => {
            take("Actions", usize::MAX, &kind(Kind::Action));
            take("Go to", usize::MAX, &kind(Kind::Go));
        }
        Lens::Activity => {}
    }
    if query.is_empty() {
        rows
    } else {
        ranked(rows, &query)
    }
}

fn ago(at: chrono::DateTime<chrono::Utc>) -> String {
    match (chrono::Utc::now() - at).num_minutes() {
        ..=0 => "Just now".into(),
        n @ 1..=59 => format!("{n} min ago"),
        n @ 60..=719 => format!("{} hr ago", n / 60),
        _ => visual::relative_day(at),
    }
}

/// What Return does to a row of the activity page, if it leads anywhere.
pub(super) fn leads(world: &World, node: &Node) -> bool {
    let open = node.open.as_ref();
    open.is_some_and(|o| workshop_activity::reachable(world, o))
}

/// The activity tree as rows under what each root needs.
fn activity(world: &World, query: &str) -> Vec<(String, Entry)> {
    fn add(
        world: &World,
        node: &Node,
        group: &str,
        depth: u8,
        all: bool,
        out: &mut Vec<(String, Entry)>,
    ) {
        let open = all || workshop_activity::get(world).is_expanded(&node.id);
        let icon = match (node.children.is_empty(), open, node.kind) {
            (false, true, _) => Icon::ChevronDown,
            (false, false, _) => Icon::ChevronRight,
            (.., "Conversation" | "Chat turn") => Icon::MessageCircle,
            (.., "Agent") => Icon::Sparkles,
            (.., "Tool run" | "Run") => Icon::Zap,
            (.., "Schedule" | "Scheduled run") => Icon::Clock,
            (.., "Code run" | "Script run") => Icon::Terminal,
            (.., "Code project" | "Code attempt") => Icon::Code,
            (.., "Note") => Icon::Book,
            _ => Icon::Layers,
        };
        let when = node.at.map(|at| format!(" · {}", ago(at)));
        let mut e = Entry::new(
            Target::Event(node.id.clone()),
            Kind::Event(node.kind),
            icon,
            &node.title,
            &format!("{}{}", node.kind, when.unwrap_or_default()),
        );
        e.verb = match (leads(world, node), node.children.is_empty()) {
            (true, _) => "Open",
            (_, true) => "",
            _ if all => "",
            _ if open => "Collapse",
            _ => "Expand",
        };
        let tone = match node.state {
            State::Running => BadgeTone::Info,
            State::Attention => BadgeTone::Warning,
            _ => BadgeTone::Neutral,
        };
        e.badge = Some((node.status.clone(), tone)).filter(|b| !b.0.is_empty());
        e.indent = depth;
        out.push((group.into(), e));
        for child in node.children.iter().filter(|_| open) {
            add(world, child, group, depth + 1, all, out);
        }
    }
    let s = workshop_activity::get(world);
    let searching = !query.trim().is_empty();
    let mut out = vec![];
    for node in s.matching(query) {
        add(world, &node, node.state.label(), 0, searching, &mut out);
    }
    let online = world
        .resource::<Model>()
        .is_some_and(|m| m.commands.is_some());
    let missing = s.failed.join(", ");
    let news = if s.busy() {
        Some("Working on it…".to_owned())
    } else if s.notice.is_some() {
        s.notice.clone()
    } else if !missing.is_empty() {
        Some(format!("Not refreshed: {missing}"))
    } else if !out.is_empty() {
        None
    } else if !online {
        Some("Not connected to the workshop".into())
    } else if s.waiting() {
        Some("Loading workshop activity…".into())
    } else if searching {
        Some("No matching activity".into())
    } else {
        use super::activity_tree::Filter;
        Some(match s.filter {
            Filter::All => "No recent activity in this workshop".into(),
            Filter::Running => "Nothing is running".into(),
            Filter::Attention => "Nothing needs you".into(),
            Filter::Finished => "Nothing has finished yet".into(),
        })
    };
    if let Some(news) = news {
        let says = Entry::says(Icon::Layers, &news, "");
        out.insert(0, ("Activity".into(), says));
    }
    if !missing.is_empty() {
        let mut e = Entry::new(
            Target::LoadActivity,
            Kind::Action,
            Icon::RefreshCw,
            "Try again",
            "Refresh workshop activity",
        );
        e.verb = "Retry";
        out.push(("Tidy up".into(), e));
    }
    for (tidy, icon, title) in [
        (Tidy::Retry, Icon::RefreshCw, "Retry stuck tasks"),
        (Tidy::Settled, Icon::Check, "Archive settled tasks"),
        (Tidy::Failed, Icon::Trash, "Clear failed tasks"),
        (Tidy::Stopped, Icon::Trash, "Clear stopped tasks"),
    ] {
        let tasks = s.tasks(query, tidy).len();
        if tasks > 0 && online && !s.busy() {
            let about = count(tasks, "task");
            let mut e = Entry::new(Target::Tidy(tidy), Kind::Action, icon, title, &about);
            e.verb = "Continue";
            out.push(("Tidy up".into(), e));
        }
    }
    out
}

/// The rows of a second page, and whether more are on their way.
pub(super) fn step_rows(
    world: &mut World,
    step: &Step,
    typed: &str,
) -> (Vec<(String, Entry)>, bool) {
    let query = typed.trim().to_lowercase();
    match step {
        Step::Prompt(prompt) => {
            let row = match prompt.value(world, typed) {
                Some(value) => {
                    let title = format!("{} “{value}”", prompt.verb());
                    let mut e = Entry::new(
                        Target::Submit,
                        prompt.kind(),
                        prompt.icon(),
                        &title,
                        prompt.place(),
                    );
                    e.verb = prompt.verb();
                    e
                }
                None if query.is_empty() => {
                    Entry::says(prompt.icon(), prompt.title(), "Type, then press Return")
                }
                None => Entry::says(prompt.icon(), prompt.title(), "That name can't be used"),
            };
            (vec![(prompt.wants().into(), row)], false)
        }
        Step::Tidy => {
            let Some((tidy, tasks)) = &workshop_activity::get(world).asking else {
                let says = Entry::says(Icon::Layers, "Nothing to tidy", "");
                return (vec![("Tidy up".into(), says)], false);
            };
            let (verb, about) = match tidy {
                Tidy::Retry => ("Retry", "They start again from the beginning"),
                Tidy::Settled => ("Archive", "Their saved output is deleted for good"),
                _ => ("Clear", "Their saved output is deleted for good"),
            };
            let title = format!("{verb} {}", count(tasks.len(), "task"));
            let icon = if *tidy == Tidy::Retry {
                Icon::RefreshCw
            } else {
                Icon::Trash
            };
            let mut yes = Entry::new(Target::Submit, Kind::Action, icon, &title, about);
            yes.verb = verb;
            let mut rows = vec![("Tidy up".to_owned(), yes)];
            for (id, title) in tasks {
                let target = Target::Event(format!("card:{id}"));
                let mut e = Entry::new(target, Kind::Event("Task"), Icon::Layers, title, "");
                e.enabled = false;
                rows.push(("These tasks".into(), e));
            }
            (rows, false)
        }
        Step::Notes => {
            let notes = gather(world).into_iter().filter(|e| e.kind == Kind::Note);
            let mut rows: Vec<_> = notes.map(|e| ("Notes".to_owned(), e)).collect();
            if query.is_empty() {
                rows.truncate(LIMIT);
                return (rows, crate::notes::listing(world));
            }
            for row in &mut rows {
                row.1.habit = 0.;
            }
            rows = ranked(rows, &query);
            for row in &mut rows {
                row.0 = "Titles".into();
            }
            let found = crate::notes::find(world, typed.trim());
            let waiting = found.is_none();
            for hit in found.unwrap_or_default() {
                let target = Target::Note(hit.note.path.clone());
                if rows.iter().any(|(_, e)| e.target == target) {
                    continue;
                }
                let title = Some(hit.note.title.trim())
                    .filter(|t| !t.is_empty())
                    .unwrap_or(&hit.note.path);
                let snippet = hit.snippet.unwrap_or_default();
                let words = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
                let about = if words.is_empty() {
                    &hit.note.path
                } else {
                    &words
                };
                let e = Entry::new(target, Kind::Note, Icon::Book, title, about);
                rows.push(("In your notes".into(), e));
            }
            (rows, waiting)
        }
        Step::Servers => {
            let one = |e: Entry| vec![("Saved servers".to_owned(), e)];
            match crate::terminal::servers(world) {
                Servers::Unknown | Servers::Loading => (
                    one(Entry::says(Icon::Globe, "Loading saved servers…", "")),
                    true,
                ),
                Servers::Failed(error) => {
                    let mut e = Entry::new(
                        Target::LoadServers,
                        Kind::Action,
                        Icon::RefreshCw,
                        "Try again",
                        &error,
                    );
                    e.verb = "Retry";
                    (one(e), false)
                }
                Servers::Ready(servers) if servers.is_empty() => (
                    one(Entry::says(
                        Icon::Globe,
                        "No saved SSH servers yet",
                        "Servers saved on this workshop appear here",
                    )),
                    false,
                ),
                Servers::Ready(servers) => {
                    let rows = servers.into_iter().map(Entry::server);
                    let rows: Vec<_> = rows.map(|e| ("Saved servers".to_owned(), e)).collect();
                    if query.is_empty() {
                        (rows, false)
                    } else {
                        (ranked(rows, &query), false)
                    }
                }
            }
        }
    }
}

/// Best match first, ties by title. `query` is trimmed and lowercase.
fn ranked(rows: Vec<(String, Entry)>, query: &str) -> Vec<(String, Entry)> {
    let mut scored: Vec<_> = rows
        .into_iter()
        .filter_map(|(_, e)| Some((score(&e, query)?, e)))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    scored.truncate(LIMIT);
    scored
        .into_iter()
        .map(|(_, e)| ("Results".into(), e))
        .collect()
}

fn score(entry: &Entry, query: &str) -> Option<f32> {
    let length = query.chars().count() as f32;
    let title = entry.title.to_lowercase();
    let subtitle = entry.subtitle.to_lowercase();
    let mut score: f32 = if title.starts_with(query) {
        200. + length
    } else if title.contains(query) {
        120. + length
    } else if subtitle.contains(query) || entry.keywords.contains(query) {
        (120. + length) * 0.92
    } else {
        scattered(query, &title)?
    };
    // Verbs prefer things to do over long lists of things to open.
    const VERBS: [&str; 6] = ["new", "create", "run", "toggle", "note", "chat"];
    if matches!(entry.kind, Kind::Action | Kind::Create)
        && VERBS.iter().any(|v| query.starts_with(v))
    {
        score += 40.;
    }
    if entry.pin.is_some() {
        score += 20.;
    }
    Some(score + entry.habit)
}

/// Every letter of `query` in order, runs scoring higher.
fn scattered(query: &str, text: &str) -> Option<f32> {
    let mut wanted = query.chars().peekable();
    let (mut streak, mut score) = (0., 0.);
    for c in text.chars() {
        if wanted.peek() == Some(&c) {
            wanted.next();
            streak += 1.;
            score += 10. + streak;
        } else {
            streak = 0.;
        }
    }
    // Never above a real substring, however long the query.
    wanted.peek().is_none().then_some(f32::min(score, 100.))
}
