//! Where a chat's tools work: the project they act in and the workshop they
//! run on. Medousa-home keeps both in its status bar; native has none, so they
//! are two quiet pickers on the line under the composer, beside the
//! collaboration summary. The project is the conversation's code binding on
//! the daemon; the workshop is this device's choice for the chat, sent with
//! every turn.
use super::*;
use crate::multiplexer_storage::{Store, load};
use controls::ControlHandle;
use medousa_sdk::MedousaClient;
use medousa_types::{ExecutionTargetRequirements, ExecutionTargetSelection};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

pub(super) const PROJECT: u64 = 0x4358_0001;
pub(super) const WORKSHOP: u64 = 0x4358_0002;
/// Projects shown directly; the rest wait under All projects.
const RECENT: usize = 8;
/// Chats remembered per workshop before the oldest choice is forgotten.
const REMEMBERED: usize = 100;

/// One place a turn's workers can run, as `/v1/execution-targets` lists it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub(crate) struct Target {
    pub runtime_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub user_selectable: bool,
    #[serde(default)]
    pub agent_selectable: bool,
}
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub(crate) struct Inventory {
    pub parent_runtime_id: String,
    #[serde(default)]
    pub default_runtime_id: Option<String>,
    #[serde(default)]
    pub targets: Vec<Target>,
}
impl Inventory {
    fn user(&self) -> impl Iterator<Item = &Target> {
        self.targets.iter().filter(|t| t.user_selectable)
    }
    fn agent(&self) -> bool {
        self.targets.iter().any(|t| t.agent_selectable)
    }
    fn parent(&self) -> Option<&Target> {
        self.user().find(|t| t.runtime_id == self.parent_runtime_id)
    }
    fn label(&self, id: &str) -> String {
        match self.targets.iter().find(|t| t.runtime_id == id) {
            Some(t) if !t.label.trim().is_empty() => t.label.trim().into(),
            _ if id == self.parent_runtime_id => "This workshop".into(),
            _ if id.chars().count() > 24 => {
                let tail: String = id.chars().rev().take(6).collect();
                let tail: String = tail.chars().rev().collect();
                format!("{}…{tail}", id.chars().take(10).collect::<String>())
            }
            _ => id.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Project {
    pub id: String,
    pub title: String,
    pub updated: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Command {
    pub session: String,
    operation: Operation,
}
#[derive(Clone, Debug)]
enum Operation {
    Load,
    Bind {
        work: String,
        runtime: Option<String>,
    },
    Unbind,
}
#[derive(Debug)]
pub(crate) struct Update {
    command: Command,
    result: Result<Payload, String>,
}
#[derive(Debug)]
enum Payload {
    Loaded {
        work: Result<Option<String>, String>,
        inventory: Option<Inventory>,
        projects: Result<Vec<Project>, String>,
    },
    Bound(Option<String>),
}

#[derive(Clone, Copy)]
struct Chips {
    project: ControlHandle,
    dot: Entity,
    workshop: ControlHandle,
}

#[derive(Default)]
struct Context {
    inventory: Option<Inventory>,
    projects: Vec<Project>,
    /// The project each chat is bound to, once read; `None` means none.
    work: HashMap<String, Option<String>>,
    asked: HashSet<String>,
    saving: HashSet<String>,
    /// Chats allowed to have Medousa choose or create their project on the
    /// next turn, by an explicit pick.
    setup: HashSet<String>,
    error: Option<String>,
    queue: Vec<Command>,
    /// This device's workshop choice per chat, per connected workshop.
    picks: BTreeMap<String, BTreeMap<String, ExecutionTargetSelection>>,
    store: Option<Arc<Store>>,
    /// Each chat tab has its own line under its composer, by that line.
    chips: HashMap<Entity, Chips>,
    shown: String,
}

/// Remember workshop choices across launches.
pub(crate) fn install(world: &mut World, path: std::path::PathBuf) -> Option<Arc<Store>> {
    let read = load(&path).and_then(|v| {
        v.map(
            serde_json::from_value::<BTreeMap<String, BTreeMap<String, ExecutionTargetSelection>>>,
        )
        .transpose()
        .map_err(|e| e.to_string())
    });
    let picks = read.unwrap_or_else(|error| {
        eprintln!("Workshop choices were not restored: {error}");
        None
    });
    let store = Arc::new(Store::new(path));
    let context = state(world);
    context.picks = picks.unwrap_or_default();
    context.store = Some(store.clone());
    Some(store)
}
fn state(world: &mut World) -> &mut Context {
    if world.resource::<Context>().is_none() {
        world.insert_resource(Context::default());
    }
    world.resource_mut::<Context>().unwrap()
}
fn workshop(world: &World) -> String {
    crate::workshops::owner(world, None).unwrap_or_default()
}

/// The line under the composer. The collaboration summary takes its trailing
/// end; the pickers lead.
pub(super) fn mount(world: &mut World, parent: Entity) -> Entity {
    let row = container(
        world,
        Some(parent),
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 2.,
            ..Layout::row()
        },
    );
    world.insert(
        row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let chip = |world: &mut World, id: u64, name: &str| {
        let mut props = ButtonProps::new(name, HostIntent::Command(id));
        props.variant = controls::ButtonVariant::Quiet;
        props.name = Some(name.into());
        let h = controls::Button::mount(world, row, UiId(id), props).unwrap();
        quiet_chip(world, h);
        h
    };
    let project = chip(world, PROJECT, "Choose project");
    let dot = text(world, row, "·", Typography::Caption).unwrap();
    world.get_mut::<Layout>(dot).unwrap().width = Size::Hug;
    world.insert(
        dot,
        visual::FitLabel {
            label: dot,
            extra: 0.,
            min: 0.,
            max: 12.,
        },
    );
    world.insert(
        dot,
        UiStyle {
            foreground: Some(Token::Quiet.into()),
            ..Default::default()
        },
    );
    let workshop = chip(world, WORKSHOP, "Choose workshop");
    for e in [project.root, dot, workshop.root] {
        world.insert(e, Hidden);
    }
    state(world).chips.insert(
        row,
        Chips {
            project,
            dot,
            workshop,
        },
    );
    row
}
/// The line under the composer of the chat tab in front.
fn chips(world: &World) -> Option<Chips> {
    let row = world.resource::<Ui>()?.context_line;
    world.resource::<Context>()?.chips.get(&row).copied()
}
/// Caption-sized and secondary, so the line reads as context under the card
/// rather than a second toolbar.
fn quiet_chip(world: &mut World, h: ControlHandle) {
    world.get_mut::<Layout>(h.root).unwrap().height = Size::Px(26.);
    world.insert(
        h.root,
        visual::FitLabel {
            label: h.label,
            extra: 2.,
            min: 24.,
            max: 220.,
        },
    );
    world.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
}
fn tone(world: &mut World, h: ControlHandle, token: Token) {
    world.insert(
        h.label,
        UiStyle {
            foreground: Some(token.into()),
            typography: Some(Typography::Secondary),
            ..Default::default()
        },
    );
}
fn relabel(world: &mut World, h: ControlHandle, id: u64, label: &str, name: &str) {
    let mut props = ButtonProps::new(label, HostIntent::Command(id));
    props.variant = controls::ButtonVariant::Quiet;
    props.name = Some(name.into());
    let parent = world.get::<Parent>(h.root).unwrap().entity;
    controls::Button::mount(world, parent, UiId(id), props).unwrap();
}

/// The session the composer is writing to, when its tools are Medousa's own.
fn current(world: &World) -> Option<String> {
    let m = world.resource::<Model>()?;
    let session = m.chat.session()?;
    (!crate::bots::is_bot_session(world, session)).then(|| session.to_owned())
}
fn coder(world: &World) -> bool {
    world
        .resource::<Model>()
        .and_then(|m| m.mode.as_deref())
        .is_some_and(|mode| mode == "coder")
}

fn selection(c: &Context, owner: &str, session: &str) -> Option<ExecutionTargetSelection> {
    c.picks.get(owner)?.get(session).cloned()
}
fn workshop_label(c: &Context, pick: Option<&ExecutionTargetSelection>) -> String {
    let Some(inventory) = &c.inventory else {
        return "Auto".into();
    };
    match pick {
        None if !inventory.agent() => inventory.label(&inventory.parent_runtime_id),
        Some(ExecutionTargetSelection::SameAsParent) => {
            inventory.label(&inventory.parent_runtime_id)
        }
        Some(ExecutionTargetSelection::Exact { runtime_id }) => inventory.label(runtime_id),
        _ => "Auto".into(),
    }
}
/// A choice this workshop can no longer honour.
fn unavailable(c: &Context, pick: Option<&ExecutionTargetSelection>) -> bool {
    let Some(inventory) = &c.inventory else {
        return false;
    };
    match pick {
        None => !inventory.agent() && inventory.parent().is_none(),
        Some(ExecutionTargetSelection::SameAsParent) => inventory.parent().is_none(),
        Some(ExecutionTargetSelection::Auto { .. }) => !inventory.agent(),
        Some(ExecutionTargetSelection::Exact { runtime_id }) => {
            !inventory.user().any(|t| &t.runtime_id == runtime_id)
        }
    }
}
/// Shown when there is a real choice to make, as in medousa-home.
fn worth_showing(c: &Context, pick: Option<&ExecutionTargetSelection>) -> bool {
    let Some(inventory) = &c.inventory else {
        return false;
    };
    pick.is_some()
        || inventory.user().count() > 1
        || inventory
            .default_runtime_id
            .as_deref()
            .is_some_and(|d| !d.is_empty() && d != inventory.parent_runtime_id)
}

/// Where workers created by this turn should run.
pub(crate) fn turn_target(world: &World, session: &str) -> Option<ExecutionTargetSelection> {
    let c = world.resource::<Context>()?;
    let pick = selection(c, &workshop(world), session).or_else(|| {
        let inventory = c.inventory.as_ref()?;
        if inventory.agent() {
            Some(ExecutionTargetSelection::Auto {
                requirements: Default::default(),
            })
        } else {
            inventory
                .parent()
                .map(|_| ExecutionTargetSelection::SameAsParent)
        }
    })?;
    Some(match pick {
        ExecutionTargetSelection::Auto { requirements } => ExecutionTargetSelection::Auto {
            requirements: ExecutionTargetRequirements {
                selection_key: Some(format!("session:{}", crate::routing::wire_owned(session))),
                ..requirements
            },
        },
        other => other,
    })
}

/// What a send should carry, or `None` to hold it: Coder without a project
/// asks for one first, as medousa-home does.
pub(crate) fn before_send(
    world: &mut World,
    session: &str,
) -> Option<(Option<ExecutionTargetSelection>, bool)> {
    let setup = state(world).setup.remove(session);
    let unbound = world
        .resource::<Context>()
        .and_then(|c| c.work.get(session))
        .is_some_and(Option::is_none);
    if coder(world) && unbound && !setup {
        if let Some(m) = world.resource_mut::<Model>() {
            m.chat.status = "Choose a project for Coder, or let Medousa set one up.".into();
        }
        open_projects(world);
        return None;
    }
    Some((turn_target(world, session), setup))
}

fn push(world: &mut World, session: &str, operation: Operation) {
    state(world).queue.push(Command {
        session: session.into(),
        operation,
    });
}
pub(crate) fn drain_commands(world: &mut World) -> Vec<Command> {
    world
        .resource_mut::<Context>()
        .map(|c| std::mem::take(&mut c.queue))
        .unwrap_or_default()
}

/// Keep the pickers on the composer's chat, and read it once it changes.
pub(super) fn sync(world: &mut World) {
    // A closed chat tab took its line with it.
    let gone: Vec<Entity> = world
        .resource::<Context>()
        .map(|c| {
            c.chips
                .keys()
                .copied()
                .filter(|r| !world.is_alive(*r))
                .collect()
        })
        .unwrap_or_default();
    for row in gone {
        state(world).chips.remove(&row);
    }
    let Some(chips) = chips(world) else {
        return;
    };
    let session = current(world);
    if let Some(s) = &session
        && state(world).asked.insert(s.clone())
    {
        push(world, s, Operation::Load);
    }
    let owner = workshop(world);
    let coder = coder(world);
    let c = world.resource::<Context>().unwrap();
    let work = session.as_ref().and_then(|s| c.work.get(s).cloned());
    let pick = session.as_ref().and_then(|s| selection(c, &owner, s));
    let saving = session.as_ref().is_some_and(|s| c.saving.contains(s));
    let project = match work.as_ref() {
        // Not read yet: say nothing rather than guess.
        None => None,
        Some(Some(id)) => Some(
            c.projects
                .iter()
                .find(|p| &p.id == id)
                .map_or_else(|| "Project".into(), |p| p.title.clone()),
        ),
        Some(None) if coder => Some("Choose project".into()),
        Some(None) => Some("No project".into()),
    };
    let bound = matches!(work, Some(Some(_)));
    let shows_workshop = session.is_some() && worth_showing(c, pick.as_ref());
    let workshop = workshop_label(c, pick.as_ref());
    let lost = unavailable(c, pick.as_ref());
    // Another tab's line was drawn for another chat.
    let shown = format!(
        "{:?}|{project:?}|{saving}|{coder}|{bound}|{shows_workshop}|{workshop}|{lost}",
        chips.project.root
    );
    if c.shown == shown {
        return;
    }
    state(world).shown = shown;
    let project_shown = project.is_some();
    if let Some(label) = project {
        let label = if saving { "Saving…".into() } else { label };
        relabel(
            world,
            chips.project,
            PROJECT,
            &format!("{label}  ⌄"),
            "Choose project",
        );
        let ink = if !bound && coder {
            Token::Accent
        } else if bound {
            Token::Secondary
        } else {
            Token::Tertiary
        };
        tone(world, chips.project, ink);
    }
    relabel(
        world,
        chips.workshop,
        WORKSHOP,
        &format!("{workshop}  ⌄"),
        "Choose workshop",
    );
    tone(
        world,
        chips.workshop,
        if lost {
            Token::WarningText
        } else {
            Token::Secondary
        },
    );
    for (e, on) in [
        (chips.project.root, project_shown),
        (chips.dot, project_shown && shows_workshop),
        (chips.workshop.root, shows_workshop),
    ] {
        if on {
            world.remove::<Hidden>(e);
        } else {
            world.insert(e, Hidden);
        }
    }
}

pub(super) fn action(world: &mut World, intent: &HostIntent) -> bool {
    match intent {
        HostIntent::Command(PROJECT) => open_projects(world),
        HostIntent::Command(WORKSHOP) => open_workshops(world),
        _ => return false,
    }
    true
}

fn open_projects(world: &mut World) {
    let (Some(session), Some(chips)) = (current(world), chips(world)) else {
        return;
    };
    // Read again, so a project made elsewhere shows up.
    push(world, &session, Operation::Load);
    let c = world.resource::<Context>().unwrap();
    let bound = c.work.get(&session).cloned().flatten();
    let mut recent = c.projects.clone();
    recent.sort_by(|a, b| b.updated.cmp(&a.updated));
    let rest = recent.split_off(recent.len().min(RECENT));
    let error = c.error.clone();
    let mut menu = crate::menus::Menu::default();
    if let Some(error) = error {
        menu = menu.heading(error);
    }
    menu = menu.heading("Projects");
    let pick = |menu: crate::menus::Menu, p: Project| {
        let checked = bound.as_deref() == Some(p.id.as_str());
        let s = session.clone();
        menu.item(p.title.clone(), move |w| choose(w, &s, &p.id))
            .checked(checked)
    };
    if recent.is_empty() {
        menu = menu.item("No projects yet", |_| {}).enabled(false);
    }
    for p in recent {
        menu = pick(menu, p);
    }
    if !rest.is_empty() {
        let mut all = crate::menus::Menu::default();
        let mut rest = rest;
        rest.sort_by_key(|p| p.title.to_lowercase());
        for p in rest {
            all = pick(all, p);
        }
        menu = menu.submenu("All projects", all);
    }
    menu = menu.separator();
    if coder(world) && bound.is_none() {
        let s = session.clone();
        menu = menu.item("Let Medousa set one up", move |w| set_up(w, &s));
    }
    let s = session.clone();
    menu = menu
        .item("No project", move |w| choose_none(w, &s))
        .checked(bound.is_none());
    crate::menus::open_below(world, chips.project.root, menu);
}
fn open_workshops(world: &mut World) {
    let (Some(session), Some(chips)) = (current(world), chips(world)) else {
        return;
    };
    let owner = workshop(world);
    let c = world.resource::<Context>().unwrap();
    let Some(inventory) = c.inventory.clone() else {
        return;
    };
    let pick = selection(c, &owner, &session);
    let mut menu = crate::menus::Menu::default().heading("Run tools on");
    let entry = |menu: crate::menus::Menu,
                 label: String,
                 choice: ExecutionTargetSelection,
                 enabled: bool| {
        let checked = pick.as_ref() == Some(&choice);
        let (s, o) = (session.clone(), owner.clone());
        menu.item(label, move |w| remember(w, &o, &s, Some(choice)))
            .checked(checked)
            .enabled(enabled)
    };
    if inventory.agent() {
        menu = entry(
            menu,
            "Auto".into(),
            ExecutionTargetSelection::Auto {
                requirements: Default::default(),
            },
            true,
        );
    }
    menu = entry(
        menu,
        "This workshop".into(),
        ExecutionTargetSelection::SameAsParent,
        inventory.parent().is_some(),
    );
    let others: Vec<_> = inventory
        .user()
        .filter(|t| t.runtime_id != inventory.parent_runtime_id)
        .cloned()
        .collect();
    if !others.is_empty() {
        menu = menu.separator();
    }
    for t in others {
        menu = entry(
            menu,
            inventory.label(&t.runtime_id),
            ExecutionTargetSelection::Exact {
                runtime_id: t.runtime_id,
            },
            true,
        );
    }
    crate::menus::open_below(world, chips.workshop.root, menu);
}

fn remember(world: &mut World, owner: &str, session: &str, pick: Option<ExecutionTargetSelection>) {
    let c = state(world);
    let chats = c.picks.entry(owner.into()).or_default();
    match pick {
        Some(pick) => {
            chats.insert(session.into(), pick);
        }
        None => {
            chats.remove(session);
        }
    }
    // Forget the oldest-keyed chats first; a bounded file beats a perfect one.
    while chats.len() > REMEMBERED {
        let first = chats.keys().next().cloned().unwrap();
        chats.remove(&first);
    }
    if let Some(store) = &c.store
        && let Ok(value) = serde_json::to_value(&c.picks)
    {
        store.queue(value);
    }
    c.shown.clear();
}
fn choose(world: &mut World, session: &str, work: &str) {
    let runtime = world
        .resource::<Context>()
        .and_then(|c| c.inventory.as_ref())
        .map(|i| i.parent_runtime_id.clone())
        .filter(|id| !id.is_empty());
    // A project lives on this workshop: its tools run here too.
    if let Some(runtime) = &runtime {
        let owner = workshop(world);
        remember(
            world,
            &owner,
            session,
            Some(ExecutionTargetSelection::Exact {
                runtime_id: runtime.clone(),
            }),
        );
    }
    state(world).saving.insert(session.into());
    push(
        world,
        session,
        Operation::Bind {
            work: work.into(),
            runtime,
        },
    );
}
fn choose_none(world: &mut World, session: &str) {
    state(world).saving.insert(session.into());
    push(world, session, Operation::Unbind);
}
/// Send what is written, letting Medousa choose or create the project.
fn set_up(world: &mut World, session: &str) {
    state(world).setup.insert(session.into());
    send_native(world);
}

pub(crate) async fn execute(client: &MedousaClient, command: Command) -> Update {
    let wire = crate::routing::wire_owned(&command.session);
    let sessions = client.sessions();
    let result = match &command.operation {
        Operation::Load => {
            let work = sessions
                .code_binding(&wire)
                .await
                .map(|b| b.work_id)
                .map_err(|e| e.to_string());
            // A workshop without delegation has one place to run: no picker.
            let inventory = client
                .http()
                .get::<Inventory>(medousa_sdk::generated::ops::EXECUTION_TARGETS_GET.path)
                .await
                .ok();
            let projects = crate::code::list_projects(client)
                .await
                .map(|v| projects(&v))
                .map_err(|e| e.to_string());
            Ok(Payload::Loaded {
                work,
                inventory,
                projects,
            })
        }
        Operation::Bind { work, runtime } => sessions
            .set_code_binding_authority(&wire, work, runtime.as_deref(), None)
            .await
            .map(|b| Payload::Bound(b.work_id))
            .map_err(|e| e.to_string()),
        Operation::Unbind => sessions
            .clear_code_binding(&wire)
            .await
            .map(|b| Payload::Bound(b.work_id))
            .map_err(|e| e.to_string()),
    };
    Update { command, result }
}
fn projects(value: &serde_json::Value) -> Vec<Project> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(Project {
                id: p["id"].as_str().filter(|s| !s.is_empty())?.into(),
                title: p["title"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Untitled project")
                    .into(),
                updated: p["updated_at"]
                    .as_str()
                    .or_else(|| p["created_at"].as_str())
                    .unwrap_or_default()
                    .into(),
            })
        })
        .collect()
}

/// What the workshop says `session` is bound to, as a test sees it arrive.
#[cfg(test)]
pub(super) fn loaded_for_test(world: &mut World, session: &str, work: Option<&str>) {
    apply(
        world,
        Update {
            command: Command {
                session: session.into(),
                operation: Operation::Load,
            },
            result: Ok(Payload::Loaded {
                work: Ok(work.map(Into::into)),
                inventory: None,
                projects: Ok(vec![Project {
                    id: "w1".into(),
                    title: "medousa".into(),
                    updated: String::new(),
                }]),
            }),
        },
    );
}
pub(crate) fn apply(world: &mut World, update: Update) {
    let c = state(world);
    let session = update.command.session;
    c.shown.clear();
    match update.result {
        Ok(Payload::Loaded {
            work,
            inventory,
            projects,
        }) => {
            c.inventory = inventory;
            c.error = None;
            match projects {
                Ok(p) => c.projects = p,
                Err(e) => c.error = Some(format!("Couldn't list projects: {e}")),
            }
            match work {
                Ok(work) => {
                    // A save in flight outranks an older read.
                    if !c.saving.contains(&session) {
                        c.work.insert(session, work);
                    }
                }
                Err(e) => {
                    c.asked.remove(&session);
                    c.error = Some(format!("Couldn't read this chat's project: {e}"));
                }
            }
        }
        Ok(Payload::Bound(work)) => {
            c.saving.remove(&session);
            c.work.insert(session, work);
        }
        Err(e) => {
            c.saving.remove(&session);
            c.error = Some(format!("Couldn't change the project: {e}"));
            if let Some(m) = world.resource_mut::<Model>() {
                m.chat.status = "Couldn't change this chat's project.".into();
            }
        }
    }
}

#[cfg(test)]
#[path = "chat_context_tests.rs"]
mod tests;
