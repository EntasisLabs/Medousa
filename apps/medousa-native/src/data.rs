//! Retained owner-bound Data Workbench. Results are view state, not chat or artifacts.
use medousa_sdk::MedousaClient;
use medousa_types::data::*;
use rndr_core::*;
use rndr_ui::{
    controls::{self, ButtonProps, HostIntent},
    *,
};

const BASE: u64 = 0x4442_0000;
const SELECT: u64 = BASE + 100;

pub(crate) enum Command {
    List,
    Register(DataRegisterRequest),
    Revoke(String),
    Run(DataRunRequest),
    Cancel(DataCancelRequest),
}
pub(crate) enum Update {
    Connections(Result<Vec<DataConnection>, String>),
    Registered(Result<Vec<DataConnection>, String>),
    Result {
        id: String,
        objects: bool,
        value: Result<DataResult, String>,
    },
    Cancel(Result<DataChanged, String>),
}

pub(crate) async fn execute(client: &MedousaClient, command: Command) -> Update {
    let api = client.data();
    // The declared API reports sanitized errors. Never display/retain paths or
    // SQL from an underlying transport error (including incompatible servers).
    fn safe(error: medousa_sdk::SdkError) -> String {
        let medousa_sdk::SdkError::Http(error) = error else {
            return "Data Workbench request failed".into();
        };
        for message in [
            "Data Workbench access denied",
            "Query cancelled",
            "Query exceeded its execution deadline",
            "Fixture changed; revoke and register it again",
            "Select a closed, standalone disposable SQLite fixture",
            "Data connection not found",
            "SQLite rejected the statement or exceeded a SQLite limit",
            "Data Workbench is busy or already has a registered fixture",
        ] {
            if error.contains(message) {
                return message.into();
            }
        }
        "Data Workbench request failed".into()
    }
    match command {
        Command::List => {
            Update::Connections(api.connections().await.map(|r| r.connections).map_err(safe))
        }
        Command::Register(request) => {
            Update::Registered(api.register(&request).await.map(|r| vec![r]).map_err(safe))
        }
        Command::Revoke(id) => {
            Update::Connections(api.revoke(&id).await.map(|_| vec![]).map_err(safe))
        }
        Command::Cancel(request) => Update::Cancel(api.cancel(&request).await.map_err(safe)),
        Command::Run(request) => Update::Result {
            id: request.run_id.clone(),
            objects: matches!(request.operation, DataOperation::Objects),
            value: api.run(&request).await.map_err(safe),
        },
    }
}

struct State {
    explorer: Entity,
    result: Entity,
    path: Entity,
    label: Entity,
    sql: Entity,
    status: Entity,
    connection: Option<DataConnection>,
    objects: Vec<(String, String)>,
    selected: Option<usize>,
    pending: bool,
    active: Option<String>,
    cancelling: bool,
}

pub(crate) fn can_rebind(world: &World) -> bool {
    world
        .resource::<State>()
        .is_none_or(|s| !s.pending && s.active.is_none())
}

pub(crate) fn mount(world: &mut World, root: Entity) {
    let content = panel(
        world,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            padding: 12.,
            gap: 10.,
            ..Layout::column()
        },
    );
    let register = row(world, content);
    let path = crate::settings::kit::input(
        world,
        register,
        "Fixture path on workshop",
        "",
        "/absolute/path/to/fixture.sqlite",
        false,
    );
    let label = crate::settings::kit::input(
        world,
        register,
        "Connection label",
        "",
        "Disposable fixture",
        false,
    );
    for (offset, title) in [(0, "Reload"), (1, "Register fixture"), (2, "Revoke")] {
        button(world, register, BASE + offset, title);
    }
    let body = row(world, content);
    world.get_mut::<Layout>(body).unwrap().height = Size::Fill;
    let side = panel(
        world,
        body,
        Layout {
            width: Size::Px(210.),
            height: Size::Fill,
            gap: 4.,
            ..Layout::column()
        },
    );
    let explorer = scroll_column(world, side);
    let main = panel(
        world,
        body,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 8.,
            ..Layout::column()
        },
    );
    let sql = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(92.),
            padding: 8.,
            ..Layout::column()
        },
        Label::new("SELECT * FROM signups"),
        Focusable,
        Prompt {
            submit_on_enter: false,
            max_lines: 5,
            ..Default::default()
        },
        Semantics {
            name: Some("Read-only SQLite query".into()),
            ..Default::default()
        },
    ));
    set_parent(world, sql, main);
    crate::native_style::plane(world, sql, crate::native_style::rail());
    let actions = row(world, main);
    for (offset, title) in [
        (3, "Browse"),
        (4, "Columns"),
        (5, "Preview"),
        (6, "Run SQL"),
        (7, "Cancel"),
    ] {
        button(world, actions, BASE + offset, title);
    }
    let status = label_at(world, main, "Choose a workshop and Reload");
    let result = scroll_column(world, main);
    world.insert_resource(State {
        explorer,
        result,
        path,
        label,
        sql,
        status,
        connection: None,
        objects: vec![],
        selected: None,
        pending: false,
        active: None,
        cancelling: false,
    });
}

pub(crate) fn activate(world: &mut World) {
    action(world, &HostIntent::Command(BASE));
}

pub(crate) fn action(world: &mut World, intent: &HostIntent) {
    let HostIntent::Command(id) = intent else {
        return;
    };
    let Some(s) = world.resource::<State>() else {
        return;
    };
    if !crate::auxiliary::available(world, crate::surfaces::SurfaceId::Data) {
        if (BASE..SELECT + 200).contains(id) {
            status(world, "Workshop disconnected or not selected");
        }
        return;
    }
    if (*id >= SELECT) && (*id < SELECT + s.objects.len() as u64) {
        if !s.pending && s.active.is_none() {
            world.resource_mut::<State>().unwrap().selected = Some((*id - SELECT) as usize);
            redraw_explorer(world);
        }
        return;
    }
    let offset = id.wrapping_sub(BASE);
    if let Some(run_id) = s.active.clone() {
        if offset == 7
            && !s.cancelling
            && let Some(connection) = &s.connection
        {
            let connection_id = connection.id.clone();
            world.resource_mut::<State>().unwrap().cancelling = true;
            crate::auxiliary::send(
                world,
                crate::auxiliary::Command::Data(Command::Cancel(DataCancelRequest {
                    connection_id,
                    run_id,
                })),
            );
        }
        return;
    }
    if s.pending {
        return;
    }
    let command = match offset {
        0 => Command::List,
        1 => {
            let path = edit_value(world, s.path);
            let label = edit_value(world, s.label);
            if path.trim().is_empty() {
                status(world, "Enter an absolute daemon-side fixture path");
                return;
            }
            let field = s.path;
            if let Some(value) = world.get_mut::<Label>(field) {
                *value = Label::new("");
            }
            Command::Register(DataRegisterRequest {
                path,
                label: if label.trim().is_empty() {
                    "Disposable fixture".into()
                } else {
                    label
                },
            })
        }
        2..=6 => {
            let Some(connection_id) = s.connection.as_ref().map(|c| c.id.clone()) else {
                status(world, "Register or reload a fixture first");
                return;
            };
            if offset == 2 {
                Command::Revoke(connection_id)
            } else {
                let operation = match offset {
                    3 => DataOperation::Objects,
                    4 | 5 => {
                        let Some(object) = s
                            .selected
                            .and_then(|i| s.objects.get(i))
                            .map(|(name, _)| name.clone())
                        else {
                            status(world, "Select a table or view first");
                            return;
                        };
                        if offset == 4 {
                            DataOperation::Columns { object }
                        } else {
                            DataOperation::Preview { object }
                        }
                    }
                    _ => DataOperation::Query {
                        sql: edit_value(world, s.sql),
                    },
                };
                let run_id = uuid::Uuid::new_v4().to_string();
                world.resource_mut::<State>().unwrap().active = Some(run_id.clone());
                Command::Run(DataRunRequest {
                    connection_id,
                    run_id,
                    operation,
                })
            }
        }
        _ => return,
    };
    world.resource_mut::<State>().unwrap().pending = true;
    clear_results(world);
    status(world, "Working…");
    crate::auxiliary::send(world, crate::auxiliary::Command::Data(command));
}

pub(crate) fn apply(world: &mut World, update: Update) {
    let Some(s) = world.resource_mut::<State>() else {
        return;
    };
    match update {
        Update::Cancel(value) => {
            if s.active.is_some() {
                s.cancelling = false;
                status(
                    world,
                    match value {
                        Ok(r) if r.changed => "Cancelling SQLite execution…",
                        Ok(_) => "Run no longer active; waiting for its response",
                        Err(_) => "Cancellation request failed",
                    },
                );
            }
        }
        Update::Connections(value) | Update::Registered(value) => {
            let should_browse = value.as_ref().is_ok_and(|profiles| !profiles.is_empty());
            s.pending = false;
            s.objects.clear();
            s.selected = None;
            s.connection = None;
            let message = match value {
                Ok(profiles) => {
                    s.connection = profiles.into_iter().next();
                    if s.connection.is_some() {
                        "Connected".into()
                    } else {
                        "No fixture registered".into()
                    }
                }
                Err(message) => message,
            };
            redraw_explorer(world);
            status(world, &message);
            if should_browse {
                action(world, &HostIntent::Command(BASE + 3));
            }
        }
        Update::Result { id, objects, value } => {
            if s.active.as_ref() != Some(&id) {
                return;
            }
            s.active = None;
            s.pending = false;
            s.cancelling = false;
            match value {
                Ok(result) => {
                    if objects {
                        s.selected = None;
                        s.objects = result
                            .rows
                            .iter()
                            .filter_map(|r| {
                                Some((r.first()?.as_str()?.into(), r.get(1)?.as_str()?.into()))
                            })
                            .collect();
                        redraw_explorer(world);
                    }
                    status(
                        world,
                        &format!(
                            "{} rows · {} ms{}",
                            result.rows.len(),
                            result.elapsed_ms,
                            if result.truncated {
                                " · truncated"
                            } else {
                                ""
                            }
                        ),
                    );
                    render(world, result);
                }
                Err(message) => status(world, &message),
            }
        }
    }
}

fn edit_value(world: &World, field: Entity) -> String {
    world
        .get::<Label>(field)
        .map(|label| label.text.to_string())
        .unwrap_or_default()
}
fn panel(world: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = world.spawn((layout,));
    set_parent(world, e, parent);
    e
}
fn row(world: &mut World, parent: Entity) -> Entity {
    panel(
        world,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 6.,
            ..Layout::row()
        },
    )
}
fn scroll_column(world: &mut World, parent: Entity) -> Entity {
    let el = panel(
        world,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 4.,
            ..Layout::column()
        },
    );
    world.insert(el, Scroll::default());
    el
}
fn label_at(world: &mut World, parent: Entity, text: &str) -> Entity {
    let e = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            ..Layout::row()
        },
        Label::new(text),
    ));
    set_parent(world, e, parent);
    e
}
fn button(world: &mut World, parent: Entity, id: u64, title: &str) -> Entity {
    controls::Button::mount(
        world,
        parent,
        UiId(id),
        ButtonProps::new(title, HostIntent::Command(id)),
    )
    .unwrap()
    .root
}
fn status(world: &mut World, text: &str) {
    let e = world.resource::<State>().unwrap().status;
    world.insert(e, Label::new(text));
}
fn clear_results(world: &mut World) {
    let root = world.resource::<State>().unwrap().result;
    for e in children_of(world, root) {
        despawn(world, e);
    }
}
fn redraw_explorer(world: &mut World) {
    let s = world.resource::<State>().unwrap();
    let (root, connection, objects, selected) = (
        s.explorer,
        s.connection.clone(),
        s.objects.clone(),
        s.selected,
    );
    for e in children_of(world, root) {
        despawn(world, e);
    }
    if let Some(connection) = connection {
        label_at(world, root, &format!("{} · SQLite", connection.label));
        for (i, (name, kind)) in objects.iter().enumerate() {
            let prefix = if selected == Some(i) { "› " } else { "" };
            let title = format!("{prefix}{} · {kind}", visible(name));
            button(world, root, SELECT + i as u64, &title);
        }
    }
}
fn visible(text: &str) -> String {
    let mut shortened: String = text
        .chars()
        .take(100)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().nth(100).is_some() {
        shortened.push('…');
    }
    shortened
}
fn render(world: &mut World, result: DataResult) {
    let parent = world.resource::<State>().unwrap().result;
    let cells = |world: &mut World, values: Vec<String>| {
        let line = row(world, parent);
        for value in values {
            let cell = label_at(world, line, &visible(&value));
            world.get_mut::<Layout>(cell).unwrap().width = Size::Px(142.);
        }
    };
    cells(world, result.columns);
    for row in result.rows {
        cells(
            world,
            row.into_iter()
                .map(|v| match v {
                    serde_json::Value::String(s) => s,
                    _ => v.to_string(),
                })
                .collect(),
        );
    }
}
