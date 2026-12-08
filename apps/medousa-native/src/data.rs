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
const CHART_SLOT: u64 = 0x4442_0000_0000_0001;

pub(crate) enum Command {
    List,
    Register(DataRegisterRequest),
    Revoke(String),
    Run(DataRunRequest),
    Cancel(DataCancelRequest),
    Save(DataConnectionRequest),
    Grant(DataAgentGrant),
    ReloadFixture(DataConnectionRequest),
    RefreshChart {
        connection_id: String,
        run_id: String,
        query: Option<DataSavedQuery>,
    },
    MonitorChart {
        run_id: String,
        check: DataChartCheck,
        stop: tokio::sync::oneshot::Receiver<()>,
    },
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
    Saved(Result<DataSavedQuery, String>),
    Grant {
        enabled: bool,
        value: Result<DataChanged, String>,
    },
    Reloaded(Result<DataChanged, String>),
    Chart {
        run_id: String,
        value: Result<DataChart, String>,
    },
    ChartInvalidated(String),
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
            "Fixture changed; reload it if updated in place, otherwise revoke and register again",
            "Select a closed, standalone disposable SQLite fixture",
            "Data connection, saved query or snapshot not found",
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
        Command::Grant(req) => Update::Grant {
            enabled: req.query && req.result_context,
            value: api.set_agent_grant(&req).await.map_err(safe),
        },
        Command::Save(req) => Update::Saved(api.save_weekly(&req).await.map_err(safe)),
        Command::ReloadFixture(req) => {
            Update::Reloaded(api.reload_fixture(&req).await.map_err(safe))
        }
        Command::MonitorChart { .. } => unreachable!("monitor is dispatched separately"),
        Command::RefreshChart {
            connection_id,
            run_id,
            query,
        } => {
            let value = async {
                let query = match query {
                    Some(query) => query,
                    None => api
                        .saved_queries(&DataConnectionRequest { connection_id })
                        .await
                        .map_err(safe)?
                        .queries
                        .into_iter()
                        .next()
                        .ok_or_else(|| "Save Weekly signups first".to_string())?,
                };
                let chart = api
                    .refresh_chart(&DataChartRefresh {
                        query,
                        run_id: run_id.clone(),
                    })
                    .await
                    .map_err(safe)?;
                let check = chart_check(&chart);
                tokio::time::timeout(std::time::Duration::from_secs(1), api.check_chart(&check))
                    .await
                    .map_err(|_| "Chart access check timed out".to_string())?
                    .map_err(safe)?;
                Ok(chart)
            }
            .await;
            Update::Chart { run_id, value }
        }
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
    bot_id: Entity,
    sql: Entity,
    status: Entity,
    connection: Option<DataConnection>,
    objects: Vec<(String, String)>,
    selected: Option<usize>,
    pending: bool,
    active: Option<String>,
    cancelling: bool,
    saved: Option<DataSavedQuery>,
    chart: Option<(String, tokio::sync::oneshot::Sender<()>)>,
}

pub(crate) fn can_rebind(world: &World) -> bool {
    world
        .resource::<State>()
        .is_none_or(|s| !s.pending && s.active.is_none())
}

pub(crate) fn mount(world: &mut World, root: Entity) {
    // Rebinding despawns the old view before mounting the new one. Remove its
    // registered painter as well; replacing State below stops the old monitor.
    if let Some(registry) = world.resource_mut::<rndr_paint::CanvasRegistry>() {
        registry.remove(CHART_SLOT);
    }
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
    let analytics = row(world, main);
    for (offset, title) in [
        (8, "Save weekly signups"),
        (9, "Refresh chart"),
        (10, "Reload fixture data"),
    ] {
        button(world, analytics, BASE + offset, title);
    }
    let agent = row(world, main);
    let bot_id = crate::settings::kit::input(world, agent, "Bot ID", "", "bot_…", false);
    button(world, agent, BASE + 11, "Grant query + status");
    button(world, agent, BASE + 12, "Clear Bot access");
    let status = label_at(world, main, "Choose a workshop and Reload");
    let result = scroll_column(world, main);
    world.insert_resource(State {
        explorer,
        result,
        path,
        label,
        bot_id,
        sql,
        status,
        connection: None,
        objects: vec![],
        selected: None,
        pending: false,
        active: None,
        cancelling: false,
        saved: None,
        chart: None,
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
        11 | 12 => {
            let Some(connection_id) = s.connection.as_ref().map(|c| c.id.clone()) else {
                status(world, "Register or reload a fixture first");
                return;
            };
            let value = edit_value(world, s.bot_id);
            let Ok(bot_id) = medousa_types::BotId::parse(value.trim()) else {
                status(world, "Enter the Bot ID from this workshop");
                return;
            };
            Command::Grant(DataAgentGrant {
                connection_id,
                bot_id,
                query: offset == 11,
                result_context: offset == 11,
            })
        }
        8..=10 => {
            let Some(connection_id) = s.connection.as_ref().map(|c| c.id.clone()) else {
                status(world, "Register or reload a fixture first");
                return;
            };
            match offset {
                8 => Command::Save(DataConnectionRequest { connection_id }),
                9 => {
                    let query = s.saved.clone();
                    let run_id = uuid::Uuid::new_v4().to_string();
                    world.resource_mut::<State>().unwrap().active = Some(run_id.clone());
                    Command::RefreshChart {
                        connection_id,
                        run_id,
                        query,
                    }
                }
                _ => Command::ReloadFixture(DataConnectionRequest { connection_id }),
            }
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
        Update::Grant { enabled, value } => {
            s.pending = false;
            match value {
                Ok(_) if enabled => status(
                    world,
                    "Bot granted query and status access · No rows enter chat",
                ),
                Ok(r) if r.changed => status(world, "Bot access cleared"),
                Ok(_) => status(world, "That Bot did not have a grant"),
                Err(message) => status(world, &message),
            }
        }
        Update::Saved(value) => {
            s.pending = false;
            match value {
                Ok(query) => {
                    let version = query.version;
                    s.saved = Some(query);
                    status(
                        world,
                        &format!("Weekly signups v{version} saved · Refresh chart to view"),
                    );
                }
                Err(message) => status(world, &message),
            }
        }
        Update::Reloaded(value) => {
            s.pending = false;
            match value {
                Ok(_) => status(world, "Fixture data reloaded · Refresh chart to view"),
                Err(message) => status(world, &message),
            }
        }
        Update::Chart { run_id, value } => {
            if s.active.as_ref() != Some(&run_id) {
                return;
            }
            s.pending = false;
            s.active = None;
            s.cancelling = false;
            if !chart_surface_available(world) {
                return;
            }
            match value {
                Ok(chart) => {
                    let check = chart_check(&chart);
                    let (tx, stop) = tokio::sync::oneshot::channel();
                    let s = world.resource_mut::<State>().unwrap();
                    s.saved = Some(chart.query.clone());
                    s.chart = Some((run_id.clone(), tx));
                    render_chart(world, chart);
                    crate::auxiliary::send(
                        world,
                        crate::auxiliary::Command::Data(Command::MonitorChart {
                            run_id,
                            check,
                            stop,
                        }),
                    );
                }
                Err(message) => status(world, &message),
            }
        }
        Update::ChartInvalidated(id) => {
            if s.chart.as_ref().is_some_and(|(run, _)| *run == id) {
                clear_results(world);
                status(
                    world,
                    "Chart access or snapshot changed · Refresh chart to view",
                );
            }
        }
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
            s.saved = None;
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
    let s = world.resource_mut::<State>().unwrap();
    s.chart = None;
    let root = s.result;
    if let Some(registry) = world.resource_mut::<rndr_paint::CanvasRegistry>() {
        registry.remove(CHART_SLOT);
    }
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

fn chart_check(chart: &DataChart) -> DataChartCheck {
    DataChartCheck {
        query: chart.query.clone(),
        snapshot_id: chart.snapshot_id.clone(),
    }
}

fn chart_surface_available(world: &World) -> bool {
    use crate::surfaces::{self, SurfaceId};
    surfaces::effective(world) == SurfaceId::Data
        && crate::auxiliary::available(world, SurfaceId::Data)
}

pub(crate) fn tick(world: &mut World) {
    if world.resource::<State>().is_some_and(|s| s.chart.is_some())
        && !chart_surface_available(world)
    {
        clear_results(world);
        status(world, "Refresh chart to view");
    }
}

// This is authorization revalidation, not a scheduled refresh: no SQLite work
// or new data is requested. On denial, changed snapshot, disconnect or timeout
// the worker wakes Native to remove the chart. It stops when the view clears.
pub(crate) async fn monitor_chart(
    client: &MedousaClient,
    request: DataChartCheck,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) -> bool {
    use std::time::Duration;
    let api = client.data();
    tokio::select! {
        _ = &mut stop => false,
        _ = async {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if !matches!(tokio::time::timeout(Duration::from_secs(1), api.check_chart(&request)).await, Ok(Ok(_))) {
                    break;
                }
            }
        } => true,
    }
}

fn render_chart(world: &mut World, chart: DataChart) {
    let parent = world.resource::<State>().unwrap().result;
    let refresh = i64::try_from(chart.refreshed_at_unix_ms)
        .ok()
        .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
        .map(|time| time.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_default();
    status(
        world,
        &format!(
            "Weekly signups v{} · Refreshed {refresh}{}",
            chart.query.version,
            if chart.truncated { " · truncated" } else { "" }
        ),
    );
    if chart.points.is_empty() {
        label_at(world, parent, "No dated signups");
        return;
    }
    let model = rndr_chart::Chart::new(rndr_chart::ChartKind::Bar)
        .categories(chart.points.iter().map(|point| point.week.clone()))
        .series(rndr_chart::Series::new(
            "signups",
            "Signups",
            chart
                .points
                .iter()
                .map(|point| point.signups as f64)
                .collect(),
        ));
    // RNDR's general chart validator requires two categories; its bar painter
    // supports one band. Chart points here are typed, nonempty week labels and
    // finite integer counts, so a single observed week needs no synthetic bar.
    let model = if chart.points.len() == 1 {
        model
    } else if let Ok(model) = model.validate() {
        model
    } else {
        label_at(world, parent, "Chart unavailable");
        return;
    };
    let height = model.default_height(400.0);
    let plot = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(height),
            ..Layout::column()
        },
        SurfaceSlot { id: CHART_SLOT },
        AccessMark(AccessRole::Group),
        Semantics {
            name: Some("Weekly signups".into()),
            ..Semantics::default()
        },
        WeeklyPlot(model),
    ));
    set_parent(world, plot, parent);
    if !world.has_resource::<rndr_paint::CanvasRegistry>() {
        world.insert_resource(rndr_paint::CanvasRegistry::new());
    }
    world
        .resource_mut::<rndr_paint::CanvasRegistry>()
        .unwrap()
        .insert(CHART_SLOT, PlotPainter(plot));
}

struct WeeklyPlot(rndr_chart::Chart);
impl Component for WeeklyPlot {}

struct PlotPainter(Entity);
impl rndr_paint::CanvasPainter for PlotPainter {
    fn paint(&self, world: &World, canvas: &mut rndr_paint::Canvas) {
        let (Some(chart), Some(rect)) =
            (world.get::<WeeklyPlot>(self.0), world.get::<Rect>(self.0))
        else {
            return;
        };
        let theme = match world.resource::<UiTheme>().map(|theme| theme.appearance) {
            Some(Appearance::Light) => rndr_chart::ChartTheme::light(),
            _ => rndr_chart::ChartTheme::dark(),
        };
        rndr_chart::ChartPainter::new(chart.0.clone(), theme, *rect).paint(world, canvas);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidated_chart_drops_series_and_stops_monitor() {
        let mut world = World::new();
        let root = world.spawn((Layout::column(),));
        mount(&mut world, root);
        let (stop, mut receiver) = tokio::sync::oneshot::channel();
        let state = world.resource_mut::<State>().unwrap();
        state.chart = Some(("current".into(), stop));
        let parent = state.result;
        render_chart(
            &mut world,
            DataChart {
                query: DataSavedQuery {
                    connection_id: "fixture".into(),
                    query_id: "weekly".into(),
                    version: 1,
                },
                refreshed_at_unix_ms: 0,
                snapshot_id: "snapshot".into(),
                points: vec![DataChartPoint {
                    week: "2026-48".into(),
                    signups: 3,
                }],
                truncated: false,
            },
        );
        let plot = children_of(&world, parent)[0];
        assert_eq!(
            world.get::<WeeklyPlot>(plot).unwrap().0.series[0].values,
            [3.0]
        );
        apply(&mut world, Update::ChartInvalidated("old".into()));
        assert!(world.is_alive(plot));
        apply(&mut world, Update::ChartInvalidated("current".into()));
        assert!(!world.is_alive(plot));
        assert!(children_of(&world, parent).is_empty());
        assert!(matches!(
            receiver.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
    }
}

#[cfg(test)]
#[path = "data_headless_test.rs"]
mod headless_test;
