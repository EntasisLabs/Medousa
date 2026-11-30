//! Per-conversation project picker. The daemon owns the saved binding;
//! repository and form selections are temporary and never enter a chat turn.
use super::*;
use crate::composer_project_transport::{
    Action, Binding, CatalogEntry, Creation, Reading, Repository, WorkspaceMode,
};
use std::sync::atomic::{AtomicU64, Ordering};

const TRIGGER: u64 = 0x50_0000;
const ROW: u64 = TRIGGER + 1;
const PAGE: usize = 5;
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct State {
    session: Option<String>,
    waiting_for_chat: bool,
    pending: Option<(u64, Action)>,
    binding: Option<Binding>,
    catalog: Vec<CatalogEntry>,
    repository: Option<Repository>,
    error: Option<String>,
    retry: Option<Action>,
    page: usize,
    creating: bool,
    attached: bool,
    draft: Option<Creation>,
    dirty: bool,
}

impl State {
    pub(super) fn saving(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|(_, action)| action.writes())
    }

    fn accept(&mut self, session: &str, nonce: u64, result: Result<Reading, String>) -> bool {
        if self.session.as_deref() != Some(session)
            || !self
                .pending
                .as_ref()
                .is_some_and(|(expected, _)| *expected == nonce)
        {
            return false;
        }
        let (_, action) = self.pending.take().unwrap();
        self.dirty = true;
        match result {
            Ok(Reading::Binding(binding)) => {
                self.binding = Some(binding);
                if action.writes() {
                    self.repository = None;
                    self.catalog.clear();
                    self.creating = false;
                    self.draft = None;
                }
            }
            Ok(Reading::Catalog(binding, catalog)) => {
                self.binding = Some(binding);
                self.catalog = catalog
                    .into_iter()
                    .filter(|entry| entry.available && !entry.archived)
                    .collect();
            }
            Ok(Reading::Repository(repository)) => self.repository = Some(repository),
            Err(error) => {
                self.error = Some(error);
                if !action.writes() {
                    self.retry = Some(action);
                }
            }
        }
        true
    }
}

#[derive(Clone, Copy)]
pub(super) struct View {
    parent: Entity,
    trigger: Entity,
    pub(super) popup: Entity,
}

#[derive(Clone)]
enum Choice {
    Request(Action),
    Page(usize),
    Configure,
    Create {
        outcome: Entity,
        branch: Entity,
        mode: WorkspaceMode,
    },
    Back,
    Close,
    ConfigureAttached,
}
impl Component for Choice {}

fn trigger(
    world: &mut World,
    parent: Entity,
    title: &str,
    enabled: bool,
) -> controls::ControlHandle {
    let mut props = ButtonProps::new(title, HostIntent::Command(TRIGGER));
    props.name = Some(format!("Project and undertaking. {title}"));
    props.variant = controls::ButtonVariant::Quiet;
    props.enabled = enabled;
    let handle = controls::Button::mount(world, parent, UiId(TRIGGER), props).unwrap();
    world.get_mut::<Label>(handle.label).unwrap().overflow = TextOverflow::Ellipsis;
    world.insert(
        handle.root,
        visual::FitLabel {
            label: handle.label,
            extra: 4.,
            min: 80.,
            max: 195.,
        },
    );
    handle
}

pub(super) fn mount(world: &mut World, parent: Entity) -> View {
    let trigger = trigger(world, parent, "Project  ⌄", true).root;
    let popup = container(
        world,
        None,
        Layout {
            width: Size::Px(390.),
            height: Size::Hug,
            gap: 4.,
            padding: 8.,
            ..Layout::column()
        },
    );
    world.insert(popup, Hidden);
    world.insert(
        popup,
        AnchoredPopup {
            anchor: trigger,
            max_height: 490.,
            closed: |_, _| {},
        },
    );
    world.insert(popup, PopupPlacement::Below);
    visual::plane(world, popup, visual::raised());
    world.insert(popup, Radius(visual::CONTROL_RADIUS));
    world.insert(
        popup,
        Border {
            color: visual::color(world, visual::stroke()),
            width: 1.,
        },
    );
    world.insert(popup, visual::SemanticBorder(visual::stroke()));
    world.insert(
        popup,
        Semantics {
            name: Some("Project and undertaking setup".into()),
            ..Default::default()
        },
    );
    View {
        parent,
        trigger,
        popup,
    }
}

fn usable(world: &World) -> bool {
    let m = world.resource::<Model>().unwrap();
    !m.loading
        && !m.chat.busy()
        && !m.chat.uncertain
        && !runtimes::busy(world)
        && !m.defaults_pending
        && m.requested_session.is_none()
        && collaboration::selected(world).is_none()
        && m.commands.is_some()
        && matches!(runtimes::active(world), runtimes::ActiveRuntime::Native)
}

fn send(world: &mut World, action: Action) {
    let m = world.resource::<Model>().unwrap();
    let Some(session) = m.chat.session().map(str::to_owned) else {
        return;
    };
    let tx = if world.resource::<crate::workshops::Workshops>().is_some() {
        crate::workshops::owner(world, Some(&session))
            .and_then(|owner| crate::workshops::commands(world, &owner))
    } else {
        m.commands.clone()
    };
    let m = world.resource_mut::<Model>().unwrap();
    let state = &mut m.project;
    if state.saving() {
        return;
    }
    let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
    state.dirty = true;
    state.error = None;
    state.retry = None;
    if tx.is_some_and(|tx| {
        tx.send(Request {
            generation: m.generation,
            command: Command::ComposerProject {
                session,
                nonce,
                action: action.clone(),
            },
        })
        .is_ok()
    }) {
        state.pending = Some((nonce, action));
    } else {
        state.pending = None;
        state.error =
            Some("The conversation’s workshop is unavailable. Reconnect and try again.".into());
        if !action.writes() {
            state.retry = Some(action);
        }
    }
}

pub(super) fn receive(
    world: &mut World,
    session: &str,
    nonce: u64,
    result: Result<Reading, String>,
) {
    let m = world.resource_mut::<Model>().unwrap();
    if m.chat.session() == Some(session) {
        m.project.accept(session, nonce, result);
    }
}

pub(super) fn sync(world: &mut World) {
    let view = world.resource::<Ui>().unwrap().project;
    let m = world.resource_mut::<Model>().unwrap();
    let session = m.chat.session().map(str::to_owned);
    let changed = session != m.project.session;
    if changed {
        let waiting = m.project.waiting_for_chat;
        m.project = State {
            session,
            waiting_for_chat: waiting,
            ..Default::default()
        };
    }
    let has_session = m.project.session.is_some();
    let waiting = m.project.waiting_for_chat && !m.loading;
    if waiting {
        m.project.waiting_for_chat = false;
    }
    let can_use = usable(world);
    if !can_use
        && !world.has::<Hidden>(view.popup)
        && !world.resource::<Model>().unwrap().project.saving()
    {
        close_popup(world, view.popup, false);
    }
    if waiting && has_session && can_use {
        open(world, view);
    } else if changed && has_session {
        close_popup(world, view.popup, false);
        send(world, Action::Binding);
    }
    let state = &world.resource::<Model>().unwrap().project;
    let title = if let Some(title) = state
        .binding
        .as_ref()
        .and_then(|binding| binding.title.as_deref())
    {
        format!("Project: {title}  ⌄")
    } else if state
        .binding
        .as_ref()
        .is_some_and(|binding| binding.saved.work_id.is_some())
    {
        "Project bound  ⌄".into()
    } else {
        "Project  ⌄".into()
    };
    let saving = state.saving();
    let dirty = state.dirty;
    let open = !world.has::<Hidden>(view.popup);
    let mounted = trigger(world, view.parent, &title, can_use && !saving);
    world.insert(
        mounted.root,
        SelectionAccess {
            role: AccessRole::Button,
            checked: None,
            expanded: Some(open),
            multiselect: false,
            controls: open.then_some(view.popup),
            labelled_by: None,
            active_descendant: None,
        },
    );
    if open && dirty {
        paint(world, view);
    }
}

fn open(world: &mut World, view: View) {
    let state = &mut world.resource_mut::<Model>().unwrap().project;
    state.repository = None;
    state.catalog.clear();
    state.page = 0;
    state.creating = false;
    send(world, Action::Catalog);
    paint(world, view);
    if open_popup(world, view.popup) {
        focus_first(world, view);
    }
}

fn focus_first(world: &mut World, view: View) {
    for child in children_of(world, view.popup) {
        if request_focus(world, child) {
            break;
        }
    }
}

fn row(world: &mut World, view: View, title: &str, choice: Choice) {
    let id = ROW + children_of(world, view.popup).len() as u64;
    let mut props = ButtonProps::new(title, HostIntent::Command(id));
    props.variant = controls::ButtonVariant::Quiet;
    let handle = controls::Button::mount(world, view.popup, UiId(id), props).unwrap();
    world.get_mut::<Label>(handle.label).unwrap().overflow = TextOverflow::Ellipsis;
    world.insert(handle.root, choice);
}

fn label(world: &mut World, view: View, text: &str) {
    let entity = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            padding: 4.,
            ..Layout::row()
        },
        Label::new(text),
    ));
    world.insert(
        entity,
        UiStyle {
            typography: Some(Typography::Secondary),
            foreground: Some(visual::secondary().into()),
            ..Default::default()
        },
    );
    set_parent(world, entity, view.popup);
}

fn field(world: &mut World, view: View, name: &str, value: &str) -> Entity {
    let entity = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(30.),
            padding: 6.,
            ..Layout::column()
        },
        Label::new(value),
        TextField,
        Focusable,
        Placeholder::new(name),
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    ));
    visual::plane(world, entity, visual::rail());
    world.insert(entity, Radius(visual::CONTROL_RADIUS));
    set_parent(world, entity, view.popup);
    entity
}

fn paginate(world: &mut World, view: View, page: usize, total: usize) {
    if page > 0 {
        row(world, view, "Previous page", Choice::Page(page - 1));
    }
    if (page + 1) * PAGE < total {
        row(world, view, "Next page", Choice::Page(page + 1));
    }
}

fn paint(world: &mut World, view: View) {
    let state = &mut world.resource_mut::<Model>().unwrap().project;
    state.dirty = false;
    let (pending, binding, catalog, repository, error, retry, page, creating, attached, draft) = (
        state.pending.is_some(),
        state.binding.clone(),
        state.catalog.clone(),
        state.repository.clone(),
        state.error.clone(),
        state.retry.clone(),
        state.page,
        state.creating,
        state.attached,
        state.draft.clone(),
    );
    let had_focus = world
        .resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| crate::surfaces::descendant(world, e, view.popup));
    for child in children_of(world, view.popup) {
        despawn(world, child);
    }
    if pending {
        label(world, view, "Loading project context…");
    } else {
        if let Some(error) = error {
            label(world, view, &error);
        }
        if let Some(action) = retry {
            row(world, view, "Retry", Choice::Request(action));
        }
        if let Some(binding) = binding {
            if let Some(notice) = binding.notice {
                label(world, view, &notice);
            }
            if binding.saved.work_id.is_some() && !creating {
                row(
                    world,
                    view,
                    "Clear this chat’s binding",
                    Choice::Request(Action::Clear),
                );
            }
        }
        match repository {
            Some(repo) if creating => {
                label(
                    world,
                    view,
                    &format!("New undertaking · {}", repo.display_name),
                );
                label(world, view, &repo.state_explanation);
                let mode = if attached {
                    WorkspaceMode::AttachedCheckout
                } else {
                    WorkspaceMode::Isolated
                };
                let outcome = field(
                    world,
                    view,
                    "What should this undertaking accomplish?",
                    draft.as_ref().map_or("", |d| &d.brief),
                );
                let branch = if attached {
                    label(
                        world,
                        view,
                        &format!(
                            "Uses the live checkout on {}. Changes will be visible in that checkout.",
                            repo.current_branch.as_deref().unwrap_or("(no branch)")
                        ),
                    );
                    outcome // attached mode reads the inspected current branch instead
                } else {
                    field(
                        world,
                        view,
                        "Starting branch or ref",
                        draft
                            .as_ref()
                            .filter(|d| d.workspace_mode == mode)
                            .map_or(repo.base_ref(), |d| &d.base_ref),
                    )
                };
                let title = match (attached, repo.existing_projects.is_empty()) {
                    (true, true) => "Create and attach to live checkout",
                    (true, false) => "Create another and attach to live checkout",
                    (false, true) => "Create isolated undertaking",
                    (false, false) => "Create another isolated undertaking",
                };
                row(
                    world,
                    view,
                    title,
                    Choice::Create {
                        outcome,
                        branch,
                        mode,
                    },
                );
                row(world, view, "Back to undertakings", Choice::Back);
            }
            Some(repo) => {
                label(world, view, &repo.display_name);
                if repo.existing_projects.is_empty() {
                    label(world, view, "No open undertakings for this project.");
                }
                for work in repo.existing_projects.iter().skip(page * PAGE).take(PAGE) {
                    row(
                        world,
                        view,
                        &format!("{} · {}", work.title, work.human_phase),
                        Choice::Request(Action::Bind {
                            repository: repo.clone(),
                            work_id: work.id.clone(),
                        }),
                    );
                }
                paginate(world, view, page, repo.existing_projects.len());
                row(world, view, "New isolated undertaking…", Choice::Configure);
                if repo.current_branch.is_some() && repo.has_commits {
                    row(world, view, "Use live checkout…", Choice::ConfigureAttached);
                }
                row(
                    world,
                    view,
                    "Back to projects",
                    Choice::Request(Action::Catalog),
                );
            }
            None => {
                label(world, view, "Projects on this conversation’s workshop");
                if catalog.is_empty() {
                    label(
                        world,
                        view,
                        "No available projects in the workshop catalog. Enter an existing Git repository path on the workshop.",
                    );
                }
                for entry in catalog.iter().skip(page * PAGE).take(PAGE) {
                    let repo = &entry.repository;
                    row(
                        world,
                        view,
                        &format!("{} — {}", repo.display_name, repo.path),
                        Choice::Request(Action::Inspect(repo.path.clone())),
                    );
                }
                paginate(world, view, page, catalog.len());
                let field = field(world, view, "Git repository path on this workshop", "");
                row(
                    world,
                    view,
                    "Inspect workshop repository",
                    Choice::Request(Action::Inspect(String::new())),
                );
                // Read the field from this button's populated panel, not a local chooser.
                world.insert(field, RepositoryPath);
                row(
                    world,
                    view,
                    "Refresh projects",
                    Choice::Request(Action::Catalog),
                );
            }
        }
    }
    row(world, view, "Close", Choice::Close);
    if had_focus {
        focus_first(world, view);
    }
}

struct RepositoryPath;
impl Component for RepositoryPath {}

pub(super) fn action(world: &mut World, entity: Entity, id: u64) -> bool {
    let view = world.resource::<Ui>().unwrap().project;
    if id == TRIGGER && entity == view.trigger {
        if !world.has::<Hidden>(view.popup) {
            close_popup(world, view.popup, true);
        } else if usable(world) && !world.resource::<Model>().unwrap().project.saving() {
            if world.resource::<Model>().unwrap().chat.session().is_some() {
                open(world, view);
            } else {
                world
                    .resource_mut::<Model>()
                    .unwrap()
                    .project
                    .waiting_for_chat = true;
                create_initial_conversation(world, false);
            }
        }
        return true;
    }
    if world.has::<Hidden>(view.popup) || !crate::surfaces::descendant(world, entity, view.popup) {
        return false;
    }
    let Some(choice) = world.get::<Choice>(entity).cloned() else {
        return false;
    };
    if matches!(choice, Choice::Close) {
        close_popup(world, view.popup, true);
        return true;
    }
    if !usable(world) || world.resource::<Model>().unwrap().project.pending.is_some() {
        return true;
    }
    match choice {
        Choice::Request(Action::Inspect(path)) => {
            let path = if path.is_empty() {
                children_of(world, view.popup)
                    .into_iter()
                    .find(|e| world.has::<RepositoryPath>(*e))
                    .and_then(|e| world.get::<Label>(e))
                    .map_or(String::new(), |label| label.text.trim().into())
            } else {
                path
            };
            let state = &mut world.resource_mut::<Model>().unwrap().project;
            state.page = 0;
            state.repository = None;
            state.draft = None;
            if path.is_empty() {
                state.error = Some("Enter a Git repository path on this workshop.".into());
                state.dirty = true;
            } else {
                send(world, Action::Inspect(path));
            }
        }
        Choice::Request(Action::Catalog) => open(world, view),
        Choice::Request(action) => send(world, action),
        Choice::Page(page) => {
            let state = &mut world.resource_mut::<Model>().unwrap().project;
            state.page = page;
            state.dirty = true;
        }
        Choice::Configure | Choice::ConfigureAttached | Choice::Back => {
            let state = &mut world.resource_mut::<Model>().unwrap().project;
            state.creating = !matches!(choice, Choice::Back);
            state.attached = matches!(choice, Choice::ConfigureAttached);
            state.error = None;
            state.dirty = true;
        }
        Choice::Close => unreachable!("handled before gating"),
        Choice::Create {
            outcome,
            branch,
            mode,
        } => {
            let brief = world.get::<Label>(outcome).unwrap().text.trim().to_owned();
            let typed = world.get::<Label>(branch).unwrap().text.trim().to_owned();
            let state = &mut world.resource_mut::<Model>().unwrap().project;
            let Some(repository) = state.repository.clone() else {
                return true;
            };
            let base_ref = if mode == WorkspaceMode::AttachedCheckout {
                repository.current_branch.clone().unwrap_or_default()
            } else {
                typed
            };
            let mut input = Creation {
                title: brief.chars().take(96).collect(),
                brief,
                repo_path: repository.path.clone(),
                base_ref,
                workspace_mode: mode,
                request_key: String::new(),
            };
            if let Some(previous) = &state.draft {
                input.request_key.clone_from(&previous.request_key);
            }
            if state.draft.as_ref() != Some(&input) {
                input.request_key = format!(
                    "native-project-{}-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                );
            }
            state.draft = Some(input.clone());
            if input.brief.is_empty() || input.base_ref.is_empty() {
                state.error = Some("Enter an outcome and a starting branch or ref.".into());
                state.dirty = true;
            } else {
                let acknowledge_existing = !repository.existing_projects.is_empty();
                send(
                    world,
                    Action::Create {
                        repository,
                        input,
                        acknowledge_existing,
                    },
                );
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_project_ignores_stale_session_and_request_replies() {
        let mut state = State {
            session: Some("current-workshop-chat".into()),
            pending: Some((3, Action::Catalog)),
            ..State::default()
        };
        assert!(!state.accept("other-workshop-chat", 3, Err("wrong workshop".into())));
        assert!(!state.accept("current-workshop-chat", 2, Err("superseded".into())));
        assert!(state.error.is_none());
        assert!(state.accept(
            "current-workshop-chat",
            3,
            Err("temporarily unavailable".into())
        ));
        assert!(matches!(state.retry, Some(Action::Catalog)));
    }
}
