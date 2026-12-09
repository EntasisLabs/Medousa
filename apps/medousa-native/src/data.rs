//! Retained owner-bound Data Workbench. Results are view state, not chat or artifacts.
use medousa_sdk::MedousaClient;
use medousa_types::data::*;
use rndr_core::{editing::SourceDocuments, *};
use rndr_ui::{
    Typography,
    controls::{self, ButtonProps, HostIntent},
    *,
};

const BASE: u64 = 0x4442_0000;
const SELECT: u64 = BASE + 100;
const CONNECTION_SELECT: u64 = BASE + 40;
const GRID_SLOT: u64 = 0x4442_0000_0000_0002;

pub(crate) enum Command {
    List,
    Register(DataRegisterRequest),
    RegisterSqlServer(DataSqlServerRegisterRequest),
    RegisterPostgres(DataPostgresRegisterRequest),
    Revoke(String),
    Run(DataRunRequest),
    Cancel(DataCancelRequest),
    Grant(DataAgentGrant),
    /// Save results to a file the viewer picks on this device.
    Export {
        name: String,
        contents: String,
        csv: bool,
    },
}
pub(crate) enum Update {
    /// The workshop's connections, and its Bot grant if any.
    Connections(Result<DataConnections, String>),
    Registered(Result<DataConnection, String>),
    Revoked(String, Result<DataChanged, String>),
    Result {
        id: String,
        objects: bool,
        value: Result<DataResult, String>,
    },
    Cancel(Result<DataChanged, String>),
    /// The grant asked for, and how the daemon answered.
    Grant {
        grant: DataAgentGrant,
        value: Result<DataChanged, String>,
    },
    /// The saved file's name, or None when the save dialog was dismissed.
    Exported(Result<Option<String>, String>),
}

pub(crate) async fn execute(client: &MedousaClient, command: Command) -> Update {
    let api = client.data();
    // The declared API reports sanitized errors. Never display/retain paths or
    // SQL from an underlying transport error (including incompatible servers).
    fn safe(error: medousa_sdk::SdkError) -> String {
        let error = match error {
            medousa_sdk::SdkError::Http(error) | medousa_sdk::SdkError::Transport(error) => error,
            _ => return "Data Workbench request failed".into(),
        };
        for message in [
            "Data Workbench access denied",
            "Query cancelled",
            "Query exceeded its execution deadline",
            "Enter the absolute path to a SQLite database file the workshop can read. Symbolic links to the file are not accepted.",
            "Data connection not found",
            "SQLite rejected the statement or exceeded a SQLite limit",
            "Data Workbench is busy or has reached a connection limit",
            "Invalid Data Workbench request",
            "SQL Server connection failed. Check network reachability, the server certificate, and the database login.",
            "SQL Server TLS handshake failed. Check the certificate and TLS configuration.",
            "SQL Server could not return a supported result for a single read-only query",
            "This operation is unavailable for this connection type",
            "Add SQL Server from a local workshop connection",
            "Add PostgreSQL from a local workshop connection",
            "PostgreSQL connection failed. Check network reachability, the server certificate, and the database login.",
            "PostgreSQL could not return a supported result for a single read-only query",
        ] {
            if error.contains(message) {
                return message.into();
            }
        }
        "Data Workbench request failed".into()
    }
    match command {
        Command::List => Update::Connections(api.connections().await.map_err(safe)),
        Command::Register(request) => {
            Update::Registered(api.register(&request).await.map_err(safe))
        }
        Command::RegisterSqlServer(request) => {
            Update::Registered(api.register_sql_server(&request).await.map_err(safe))
        }
        Command::RegisterPostgres(request) => {
            Update::Registered(api.register_postgres(request).await.map_err(safe))
        }
        Command::Revoke(id) => {
            let value = api.revoke(&id).await.map_err(safe);
            Update::Revoked(id, value)
        }
        Command::Cancel(request) => Update::Cancel(api.cancel(&request).await.map_err(safe)),
        Command::Grant(grant) => Update::Grant {
            value: api.set_agent_grant(&grant).await.map_err(safe),
            grant,
        },
        Command::Export {
            name,
            contents,
            csv,
        } => Update::Exported(save_export(name, contents, csv).await),
        Command::Run(request) => Update::Result {
            id: request.run_id.clone(),
            objects: matches!(request.operation, DataOperation::Objects),
            value: api.run(&request).await.map_err(safe),
        },
    }
}

/// Results are view state on this device, so they save here, as Artifacts'
/// HTML export does; the daemon's disk is not involved.
async fn save_export(name: String, contents: String, csv: bool) -> Result<Option<String>, String> {
    let (kind, extension) = if csv {
        ("CSV", "csv")
    } else {
        ("JSON", "json")
    };
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title(format!("Save results as {kind}"))
        .set_file_name(format!("{name}.{extension}"))
        .add_filter(kind, &[extension])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_path_buf();
    let shown = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || std::fs::write(path, contents))
        .await
        .map_err(|_| "The device save task failed".to_owned())?
        .map_err(|_| {
            "The selected file could not be written. Choose a writable location.".to_owned()
        })?;
    Ok(Some(shown))
}

const TABLE: u64 = BASE + 0x800;
const COLUMN: u64 = BASE + 0x1000;
/// The leading row-number column; past every result column's id.
const ROW_NUMBER: u64 = COLUMN + 0x100;
/// Results above this many columns show the leading ones: RNDR tables hold
/// 32 columns, and the row numbers take one.
const MAX_COLUMNS: usize = 31;
/// RNDR tables mount at most 256 rows; the daemon returns at most 200.
const MAX_ROWS: usize = 256;
/// The editor's share of the workbench's height, and the sash's id.
const SPLIT_DEFAULT: f64 = 0.28;
const SPLIT: u64 = BASE + 0x710;
const EDITOR: u64 = BASE + 0x700;
/// Explorer column rows: their height, and their text's inset, past the
/// object's chevron.
const COLUMN_ROW: f32 = 24.;
const COLUMN_INSET: f32 = 44.;
const BAND: f32 = 40.;
/// Results and Messages tabs, then the Export menu button.
const TAB: u64 = BASE + 20;
const EXPORT: u64 = BASE + 13;
/// The explorer head's connection menu.
const MORE: u64 = BASE + 27;
/// Offset of the add form's Cancel, which acts as the sidebar's `+` toggle.
const CANCEL_FORM: u64 = 26;
/// Messages keep this many recent entries.
const LOG_LIMIT: usize = 100;

/// One line of the Messages tab: what ran, when, and how it ended.
#[derive(Clone, Debug, PartialEq)]
struct Message {
    /// The run it reports, empty for an export.
    run: String,
    at: String,
    what: String,
    /// None while running.
    outcome: Option<Result<String, String>>,
}

/// A result row tagged with its arrival order, which keys it in the grid.
type Row = (u64, Vec<serde_json::Value>);

struct State {
    /// Sidebar header: connection name and its dialect/object count.
    title: Entity,
    meta: Entity,
    head: Entity,
    explorer: Entity,
    connection_list: Entity,
    toolbar: Entity,
    landing: Entity,
    landing_list: Entity,
    workbench: Entity,
    heading: Entity,
    heading_row: Entity,
    split: rndr_ui::split::SplitSashHandle,
    split_ratio: f64,
    /// Holds the status between the heading and Export.
    status_slot: Entity,
    tabs: Entity,
    /// The Messages pane, shown instead of `result`.
    messages: Entity,
    log: Vec<Message>,
    showing_messages: bool,
    export: Option<Entity>,
    exporting: bool,
    /// Every result column (the grid shows the first MAX_COLUMNS), and the
    /// name an export is offered under.
    all_columns: Vec<String>,
    source: String,
    /// The last result's summary, which a save note extends.
    summary: String,
    result: Entity,
    path: Entity,
    label: Entity,
    sqlite_fields: Entity,
    network_fields: Entity,
    server_host: Entity,
    server_port: Entity,
    server_database: Entity,
    server_username: Entity,
    /// The caption over `server_username`, which names it for the dialect.
    server_username_label: Entity,
    server_password: Entity,
    trust_server_certificate: SwitchHandle,
    form_tabs: Entity,
    register_button: Entity,
    connect_button: Entity,
    /// Leaves the add form for the connection it was opened over.
    cancel_form: Entity,
    form_dialect: DataDialect,
    configuring: bool,
    /// The query editor's input target and the SQL session behind it.
    sql: Entity,
    editor: rndr_ui::editing::EditorSurfaceHandle,
    editor_host: Entity,
    documents: std::collections::HashMap<String, rndr_core::editing::DocumentId>,
    document: rndr_core::editing::DocumentId,
    /// The revision and appearance the SQL colours were last made for.
    highlighted: Option<(rndr_core::editing::Revision, Appearance)>,
    status: Entity,
    connection: Option<DataConnection>,
    connections: Vec<DataConnection>,
    objects: Vec<(String, String)>,
    selected: Option<usize>,
    /// Tables and views opened in the explorer, by name.
    expanded: std::collections::HashSet<String>,
    /// Each opened object's columns as (name, declared type), or why not.
    described: std::collections::HashMap<String, Result<Vec<(String, String)>, String>>,
    /// The background column lookup in flight: (run id, object).
    describing: Option<(String, String)>,
    pending: bool,
    active: Option<String>,
    cancelling: bool,
    /// The workshop's Bot grant: which Bot may query which connection, as the
    /// last list reported it or a grant from this view changed it. The daemon
    /// keeps one, and forgets it when it restarts.
    granted: Option<DataAgentGrant>,
    /// The explorer head's ⋯, which the connection menu opens below.
    more: Option<Entity>,
    /// The shown result: columns and rows tagged with their arrival order.
    data: Option<(Vec<String>, Vec<Row>)>,
    sort: Option<rndr_ui::data::SortState>,
    table: Option<rndr_ui::data::TableHandle>,
    body_height: f32,
    /// Controls whose enabled state or placement follows the state above.
    dirty: bool,
}

pub(crate) fn can_rebind(world: &World) -> bool {
    world
        .resource::<State>()
        .is_none_or(|s| !s.pending && s.active.is_none())
}

pub(crate) fn mount(world: &mut World, root: Entity) {
    use crate::native_style as visual;
    // Rebinding despawns the old view before mounting the new one. Remove its
    // registered painter as well; replacing State below stops the old monitor.
    if let Some(registry) = world.resource_mut::<rndr_paint::CanvasRegistry>() {
        registry.remove(GRID_SLOT);
    }
    let previous = world.resource::<State>().map(|s| s.document);
    let split_ratio = world
        .resource::<State>()
        .map_or(SPLIT_DEFAULT, |s| s.split_ratio);
    if let (Some(document), Some(documents)) = (previous, world.resource_mut::<SourceDocuments>()) {
        documents.close(document);
    }
    // Explorer: the connection, its tables and views, then what acts on it.
    let sidebar = panel(
        world,
        root,
        Layout {
            width: Size::Px(crate::workspace::SIDE_DEFAULT),
            height: Size::Fill,
            gap: 4.,
            ..Layout::column()
        },
    );
    visual::navigation_frame(world, sidebar);
    let head = panel(
        world,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Px(BAND + 8.),
            gap: 2.,
            ..Layout::row()
        },
    );
    world.insert(
        head,
        Padding {
            left: 6.,
            bottom: 6.,
            ..Default::default()
        },
    );
    world.insert(
        head,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let identity = panel(
        world,
        head,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            min_width: 0.,
            gap: 1.,
            ..Layout::column()
        },
    );
    let title = caption(world, identity, "No connection", Typography::Emphasis);
    let meta = caption(world, identity, "", Typography::Caption);
    tertiary(world, meta);
    visual::icon_action(
        world,
        head,
        BASE,
        Icon::RefreshCw,
        "Reload connection",
        true,
    );
    let connection_list = panel(
        world,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 1.,
            ..Layout::column()
        },
    );
    let explorer = panel(
        world,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_height: 0.,
            gap: 1.,
            ..Layout::column()
        },
    );
    world.insert(explorer, Scroll::default());
    // Workbench: toolbar, query editor, then the result grid.
    let main = panel(
        world,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            ..Layout::column()
        },
    );
    crate::ui::chrome::frame_body(world, main);
    let landing_host = panel(world, main, fill());
    let landing = visual::landing(
        world,
        landing_host,
        Icon::Table,
        "Add a data connection",
        "Browse tables and run read-only queries from this workshop.",
    );
    // The form rests on a card so it reads as one thing over any backdrop.
    let card = panel(
        world,
        landing.list,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 12.,
            ..Layout::column()
        },
    );
    // Raised, so its fill follows the theme; the fields sit in it as insets.
    visual::surface_filled(world, card, visual::Surface::Card, visual::raised());
    world.insert(card, Padding::symmetric(16., 18.));
    // The dialects sit in an inset track, so the one chosen reads as a
    // segment of it rather than a loose link.
    let form_tabs = visual::inset_well(
        world,
        card,
        Layout {
            gap: 2.,
            padding: 2.,
            ..Layout::row()
        },
        8.,
    );
    let (_, label) = labeled_field(world, card, "Label", "", "Optional", false);
    let fields = Layout {
        width: Size::Fill,
        height: Size::Hug,
        gap: 12.,
        ..Layout::column()
    };
    let sqlite_fields = panel(world, card, fields);
    let (_, path) = labeled_field(
        world,
        sqlite_fields,
        "Database file on the workshop",
        "",
        "/absolute/path/to/app.sqlite",
        false,
    );
    let read_only = caption(
        world,
        sqlite_fields,
        "Read in place and read-only, so queries see the file as it is now.",
        Typography::Caption,
    );
    world.get_mut::<Label>(read_only).unwrap().overflow = TextOverflow::Wrap;
    tertiary(world, read_only);
    let network_fields = panel(world, card, fields);
    // Host and port share a line: the host takes what the port leaves.
    let address = panel(
        world,
        network_fields,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 8.,
            ..Layout::row()
        },
    );
    let (_, server_host) =
        labeled_field(world, address, "Server host", "", "db.example.com", false);
    let (port_column, server_port) = labeled_field(world, address, "Port", "1433", "1433", false);
    world.get_mut::<Layout>(port_column).unwrap().width = Size::Px(96.);
    let (_, server_database) = labeled_field(
        world,
        network_fields,
        "Database",
        "",
        "Database name",
        false,
    );
    let (username_column, server_username) = labeled_field(
        world,
        network_fields,
        "SQL login",
        "",
        "medousa_reader",
        false,
    );
    let server_username_label = children_of(world, username_column)[0];
    let (_, server_password) = labeled_field(world, network_fields, "Password", "", "", true);
    // The setting's name and what it does read as one, with its switch
    // beside them, as in Settings.
    let trust_row = panel(
        world,
        network_fields,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 16.,
            ..Layout::row()
        },
    );
    world.insert(
        trust_row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let trust_text = panel(
        world,
        trust_row,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            min_width: 0.,
            gap: 2.,
            ..Layout::column()
        },
    );
    caption(
        world,
        trust_text,
        "Trust server certificate",
        Typography::Label,
    );
    let trust_server_certificate = Switch::mount(
        world,
        trust_row,
        UiId(BASE + 25),
        "Trust server certificate",
        false,
        true,
    )
    .unwrap();
    let trust_help =
        "Still uses TLS, but skips certificate checks. Only for a development server you control.";
    if let Some(semantics) = world.get_mut::<Semantics>(trust_server_certificate.root) {
        semantics.description = trust_help.into();
    }
    let hint = caption(world, trust_text, trust_help, Typography::Caption);
    world.get_mut::<Label>(hint).unwrap().overflow = TextOverflow::Wrap;
    tertiary(world, hint);
    world.insert(network_fields, Hidden);
    // Actions trail the form: Cancel (when there is a connection to return
    // to), then the dialect's primary action.
    let register = panel(
        world,
        card,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 8.,
            ..Layout::row()
        },
    );
    world.insert(
        register,
        Align {
            items: Items::Center,
            justify: Justify::End,
        },
    );
    // The same centred buttons Settings uses: a quiet tile in a well for
    // Cancel, the filled accent for the action the form is for.
    use crate::settings::kit::command;
    let cancel_button = command(
        world,
        register,
        BASE + CANCEL_FORM,
        controls::ButtonVariant::Secondary,
        "Cancel",
        "Cancel adding a connection".into(),
        true,
    );
    // A secondary button sits in its well: show and hide the well.
    let cancel_form = world.get::<Parent>(cancel_button).unwrap().entity;
    world.insert(cancel_form, Hidden);
    let register_button = command(
        world,
        register,
        BASE + 1,
        controls::ButtonVariant::Primary,
        "Connect",
        "Connect to the SQLite database".into(),
        true,
    );
    let connect_button = command(
        world,
        register,
        BASE + 15,
        controls::ButtonVariant::Primary,
        "Connect",
        "Connect to the server".into(),
        true,
    );
    world.insert(connect_button, Hidden);
    let workbench = panel(world, main, fill());
    world.insert(workbench, Hidden);
    let toolbar = panel(
        world,
        workbench,
        Layout {
            width: Size::Fill,
            height: Size::Px(BAND),
            gap: 4.,
            ..Layout::row()
        },
    );
    world.insert(
        toolbar,
        Padding {
            left: 8.,
            right: 12.,
            ..Default::default()
        },
    );
    world.insert(
        toolbar,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    world.insert(toolbar, WindowDrag);
    visual::rule(world, workbench);
    // The same editor as Code: line numbers, selection, undo, SQL colours.
    if !world.has_resource::<SourceDocuments>() {
        world.insert_resource(SourceDocuments::default());
    }
    let document = world
        .resource_mut::<SourceDocuments>()
        .unwrap()
        .open("SELECT * FROM signups");
    // Editor above, results below, with a sash between them to drag.
    let mut props = rndr_ui::split::SplitSashProps::new("Editor and results");
    props.description =
        "Drag, or use the arrow keys, to share height between the query and its results".into();
    props.axis = Axis::Column;
    (props.min_leading, props.min_trailing) = (72., 160.);
    props.default_ratio = SPLIT_DEFAULT;
    props.leading_fill = rndr_ui::split::PaneFill::Transparent;
    props.trailing_fill = rndr_ui::split::PaneFill::Transparent;
    let split = rndr_ui::split::SplitSash::mount(world, workbench, UiId(SPLIT), props, split_ratio)
        .expect("editor and results split");
    let host = panel(
        world,
        split.leading,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    world.insert(
        host,
        Padding {
            top: 8.,
            bottom: 4.,
            left: 4.,
            right: 0.,
        },
    );
    let editor = mount_query_editor(world, host, document);
    let sql = editor.editor;
    let lower = split.trailing;
    let heading_row = panel(
        world,
        lower,
        Layout {
            width: Size::Fill,
            height: Size::Px(34.),
            gap: 12.,
            ..Layout::row()
        },
    );
    world.insert(
        heading_row,
        Padding {
            left: 14.,
            right: 14.,
            ..Default::default()
        },
    );
    world.insert(
        heading_row,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let tabs = panel(
        world,
        heading_row,
        Layout {
            width: Size::Hug,
            height: Size::Hug,
            gap: 2.,
            ..Layout::row()
        },
    );
    let heading = caption(world, heading_row, "", Typography::Caption);
    world.get_mut::<Layout>(heading).unwrap().width = Size::Hug;
    world.insert(
        heading,
        UiStyle {
            foreground: Some(crate::native_style::secondary().into()),
            ..Default::default()
        },
    );
    world.insert(
        heading,
        visual::FitLabel {
            label: heading,
            extra: 0.,
            min: 0.,
            max: 320.,
        },
    );
    let status_slot = panel(
        world,
        heading_row,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            ..Layout::row()
        },
    );
    let status = caption(world, status_slot, "", Typography::Caption);
    world.get_mut::<Label>(status).unwrap().overflow = TextOverflow::Ellipsis;
    tertiary(world, status);
    let result = panel(
        world,
        lower,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_height: 0.,
            ..Layout::column()
        },
    );
    world.insert(
        result,
        Padding {
            left: 4.,
            right: 4.,
            ..Default::default()
        },
    );
    let messages = panel(
        world,
        lower,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_height: 0.,
            gap: 2.,
            ..Layout::column()
        },
    );
    world.insert(messages, Scroll::default());
    world.insert(
        messages,
        Padding {
            left: 14.,
            right: 14.,
            top: 4.,
            bottom: 8.,
        },
    );
    world.insert(messages, Hidden);
    // Gridlines paint under the result grid, so row hover and selection
    // fills sit above them.
    world.insert(result, SurfaceSlot { id: GRID_SLOT });
    if !world.has_resource::<rndr_paint::CanvasRegistry>() {
        world.insert_resource(rndr_paint::CanvasRegistry::new());
    }
    world
        .resource_mut::<rndr_paint::CanvasRegistry>()
        .unwrap()
        .insert(GRID_SLOT, GridPainter);
    world.insert_resource(State {
        title,
        meta,
        head,
        explorer,
        connection_list,
        toolbar,
        landing: landing_host,
        landing_list: card,
        workbench,
        heading,
        heading_row,
        split,
        split_ratio,
        status_slot,
        tabs,
        messages,
        log: vec![],
        showing_messages: false,
        export: None,
        exporting: false,
        all_columns: vec![],
        source: "results".into(),
        summary: String::new(),
        result,
        path,
        label,
        sqlite_fields,
        network_fields,
        server_host,
        server_port,
        server_database,
        server_username,
        server_username_label,
        server_password,
        trust_server_certificate,
        form_tabs,
        register_button,
        connect_button,
        cancel_form,
        form_dialect: DataDialect::Sqlite,
        configuring: false,
        sql,
        editor,
        editor_host: host,
        documents: Default::default(),
        document,
        highlighted: None,
        status,
        connection: None,
        connections: Vec::new(),
        objects: vec![],
        selected: None,
        expanded: Default::default(),
        described: Default::default(),
        describing: None,
        pending: false,
        active: None,
        cancelling: false,
        granted: None,
        more: None,
        data: None,
        sort: None,
        table: None,
        body_height: 280.,
        dirty: true,
    });
    self::status(world, "");
    apply_dialect_copy(world);
    redraw_explorer(world);
    empty_result(world, "Run a query, or pick a table to preview it.");
    redraw_messages(world);
    sync_controls(world);
    // After the actions, so it trails them at the toolbar's end.
    panel(world, toolbar, fill());
    let shortcut = if Platform::host().primary_is_super() {
        "⌘↩ runs the query"
    } else {
        "Ctrl+Enter runs the query"
    };
    let hint = caption(world, toolbar, shortcut, Typography::Caption);
    world.get_mut::<Layout>(hint).unwrap().width = Size::Hug;
    world.insert(
        hint,
        crate::native_style::FitLabel {
            label: hint,
            extra: 0.,
            min: 0.,
            max: 200.,
        },
    );
    tertiary(world, hint);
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
    // Tabs and saving act on what is already on screen.
    if *id == TAB || *id == TAB + 1 {
        show_messages(world, *id == TAB + 1);
        return;
    }
    if *id == EXPORT {
        open_export_menu(world);
        return;
    }
    if *id == MORE {
        open_connection_menu(world);
        return;
    }
    if !crate::auxiliary::available(world, crate::surfaces::SurfaceId::Data) {
        if (BASE..SELECT + 200).contains(id) {
            status(world, "Workshop disconnected or not selected");
        }
        return;
    }
    if (CONNECTION_SELECT..CONNECTION_SELECT + s.connections.len() as u64).contains(id) {
        if !s.pending && s.active.is_none() {
            let connection = s.connections[(*id - CONNECTION_SELECT) as usize].clone();
            if select_connection(world, Some(connection)) {
                action(world, &HostIntent::Command(BASE + 3));
            }
        }
        return;
    }
    if (*id >= SELECT) && (*id < SELECT + s.objects.len() as u64) {
        if !s.configuring && !s.pending && s.active.is_none() {
            let index = (*id - SELECT) as usize;
            let (name, kind) = s.objects[index].clone();
            let again = s.selected == Some(index);
            let sqlite = s
                .connection
                .as_ref()
                .is_some_and(|c| c.dialect == DataDialect::Sqlite);
            let s = world.resource_mut::<State>().unwrap();
            s.selected = Some(index);
            if matches!(kind.as_str(), "table" | "view") {
                // A new pick opens its columns; picking it again folds them.
                if again && s.expanded.remove(&name) {
                    s.described.remove(&name);
                    redraw_explorer(world);
                    return;
                }
                s.expanded.insert(name.clone());
            }
            redraw_explorer(world);
            // An empty editor takes the table's query, ready to adapt.
            if sql_text(world).trim().is_empty() {
                let quoted = if sqlite {
                    format!("\"{}\"", name.replace('"', "\"\""))
                } else {
                    name.clone()
                };
                set_sql(world, &format!("SELECT * FROM {quoted}"));
            }
            // Choosing a table previews it, as in a database explorer.
            action(world, &HostIntent::Command(BASE + 5));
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
            let s = world.resource_mut::<State>().unwrap();
            s.cancelling = true;
            s.dirty = true;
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
    match offset {
        14 | CANCEL_FORM => {
            if offset == CANCEL_FORM && !(s.configuring && s.connection.is_some()) {
                return;
            }
            let s = world.resource_mut::<State>().unwrap();
            s.configuring = !s.configuring;
            s.dirty = true;
            let trust = s.trust_server_certificate;
            let _ = trust.set_checked(world, false);
            status(world, "");
            return;
        }
        22..=24 => {
            let dialect = match offset {
                22 => DataDialect::Sqlite,
                23 => DataDialect::SqlServer,
                _ => DataDialect::Postgresql,
            };
            let s = world.resource_mut::<State>().unwrap();
            if s.form_dialect != dialect {
                s.form_dialect = dialect;
                s.dirty = true;
                let (port, password, trust) =
                    (s.server_port, s.server_password, s.trust_server_certificate);
                if dialect != DataDialect::Sqlite {
                    set_text(world, port, dialect_copy(dialect).1);
                }
                apply_dialect_copy(world);
                set_text(world, password, "");
                let _ = trust.set_checked(world, false);
                status(world, "");
            }
            return;
        }
        2..=12 if s.configuring => return,
        _ => {}
    }
    let mut heading = None;
    let command = match offset {
        0 => Command::List,
        1 if s.form_dialect == DataDialect::Sqlite => {
            let path = edit_value(world, s.path).trim().to_owned();
            let label = edit_value(world, s.label);
            if path.is_empty() {
                status(
                    world,
                    "Enter the database file's absolute path on the workshop",
                );
                return;
            }
            let field = s.path;
            if let Some(value) = world.get_mut::<Label>(field) {
                *value = Label::new("");
            }
            // Unnamed, a database goes by its file name.
            let label = if label.trim().is_empty() {
                std::path::Path::new(&path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("SQLite database")
                    .into()
            } else {
                label
            };
            Command::Register(DataRegisterRequest { path, label })
        }
        15 if s.form_dialect != DataDialect::Sqlite => {
            let host = edit_value(world, s.server_host).trim().to_owned();
            let database = edit_value(world, s.server_database).trim().to_owned();
            let username = edit_value(world, s.server_username).trim().to_owned();
            let password = edit_value(world, s.server_password);
            let Some(port) = edit_value(world, s.server_port)
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
            else {
                status(world, "Enter a TCP port between 1 and 65535");
                return;
            };
            if host.is_empty() || database.is_empty() || username.is_empty() || password.is_empty()
            {
                let login = if s.form_dialect == DataDialect::Postgresql {
                    "username"
                } else {
                    "login"
                };
                status(
                    world,
                    &format!("Enter the server host, database, {login}, and password"),
                );
                return;
            }
            let label = edit_value(world, s.label);
            let label = if label.trim().is_empty() {
                format!("{database} @ {host}")
            } else {
                label
            };
            let field = s.server_password;
            let dialect = s.form_dialect;
            let trust_server_certificate =
                s.trust_server_certificate.checked(world).unwrap_or(false);
            set_text(world, field, "");
            match dialect {
                DataDialect::Postgresql => Command::RegisterPostgres(DataPostgresRegisterRequest {
                    label,
                    host,
                    port,
                    database,
                    username,
                    password,
                    trust_server_certificate,
                }),
                DataDialect::SqlServer => {
                    Command::RegisterSqlServer(DataSqlServerRegisterRequest {
                        label,
                        host,
                        port,
                        database,
                        username,
                        password,
                        trust_server_certificate,
                    })
                }
                DataDialect::Sqlite => unreachable!("network form"),
            }
        }
        2..=6 => {
            let Some(connection_id) = s.connection.as_ref().map(|c| c.id.clone()) else {
                status(world, "Select a connection first");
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
                        heading = Some(format!(
                            "{} · {}",
                            visible(&object),
                            if offset == 4 { "Columns" } else { "Preview" }
                        ));
                        if offset == 4 {
                            DataOperation::Columns { object }
                        } else {
                            DataOperation::Preview { object }
                        }
                    }
                    _ => {
                        heading = Some("Query".into());
                        DataOperation::Query {
                            sql: query_text(world),
                        }
                    }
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
    let s = world.resource_mut::<State>().unwrap();
    s.pending = true;
    s.dirty = true;
    // Listing objects refreshes the explorer and keeps what is shown.
    if !matches!(
        &command,
        Command::Run(DataRunRequest {
            operation: DataOperation::Objects,
            ..
        }) | Command::Grant(_)
    ) {
        clear_results(world);
    }
    if let Some(heading) = heading {
        let e = world.resource::<State>().unwrap().heading;
        set_text(world, e, &heading);
    }
    // Each run gets a Messages entry, and results an export name.
    let started = match &command {
        Command::Run(DataRunRequest {
            run_id, operation, ..
        }) => match operation {
            DataOperation::Query { sql } => {
                Some((run_id, sql.trim().to_string(), "results".into()))
            }
            DataOperation::Preview { object } => Some((
                run_id,
                format!("Preview {}", visible(object)),
                object.clone(),
            )),
            DataOperation::Columns { object } => Some((
                run_id,
                format!("Columns of {}", visible(object)),
                format!("{object}-columns"),
            )),
            _ => None,
        },
        _ => None,
    };
    if let Some((run, what, source)) = started {
        let run = run.clone();
        world.resource_mut::<State>().unwrap().source = source;
        log(world, run, what, None);
    }
    status(world, "Working…");
    crate::auxiliary::send(world, crate::auxiliary::Command::Data(command));
}

/// Add a Messages entry, or settle the one for `run`.
fn log(world: &mut World, run: String, what: String, outcome: Option<Result<String, String>>) {
    let s = world.resource_mut::<State>().unwrap();
    let open = (!run.is_empty())
        .then(|| s.log.iter_mut().rev().find(|m| m.run == run))
        .flatten();
    match open {
        Some(entry) => entry.outcome = outcome,
        // An outcome for a run Messages never saw start has nothing to say.
        None if what.is_empty() => return,
        None => {
            s.log.push(Message {
                run,
                at: chrono::Local::now().format("%H:%M:%S").to_string(),
                what,
                outcome,
            });
            let excess = s.log.len().saturating_sub(LOG_LIMIT);
            s.log.drain(..excess);
        }
    }
    redraw_messages(world);
}
/// Settle `run`'s entry. A failure opens Messages, as SSMS does; anything
/// else shows the results.
fn settle(world: &mut World, run: &str, outcome: Result<String, String>) {
    let failed = outcome.is_err();
    log(world, run.into(), String::new(), Some(outcome));
    show_messages(world, failed);
}
fn show_messages(world: &mut World, on: bool) {
    let s = world.resource_mut::<State>().unwrap();
    s.showing_messages = on;
    s.dirty = true;
    let (result, messages) = (s.result, s.messages);
    let (shown, hidden) = if on {
        (messages, result)
    } else {
        (result, messages)
    };
    world.remove::<Hidden>(shown);
    world.insert(hidden, Hidden);
}
/// Newest first: the statement, then its time and outcome.
fn redraw_messages(world: &mut World) {
    let s = world.resource::<State>().unwrap();
    let (pane, log) = (s.messages, s.log.clone());
    for e in children_of(world, pane) {
        despawn(world, e);
    }
    if log.is_empty() {
        let e = caption(
            world,
            pane,
            "Each run's statement and outcome appears here.",
            Typography::Secondary,
        );
        world.insert(
            e,
            LabelBox {
                inset_x: 0.,
                inset_y: 10.,
                min_height: 0.,
            },
        );
        tertiary(world, e);
        return;
    }
    for entry in log.iter().rev() {
        let block = panel(
            world,
            pane,
            Layout {
                width: Size::Fill,
                height: Size::Hug,
                gap: 2.,
                ..Layout::column()
            },
        );
        world.insert(
            block,
            Padding {
                top: 6.,
                bottom: 6.,
                ..Default::default()
            },
        );
        let what = caption(world, block, &visible(&entry.what), Typography::Code);
        world.insert(
            what,
            UiStyle {
                foreground: Some(crate::native_style::text().into()),
                ..Default::default()
            },
        );
        let line = panel(
            world,
            block,
            Layout {
                width: Size::Fill,
                height: Size::Hug,
                gap: 8.,
                ..Layout::row()
            },
        );
        let at = caption(world, line, &entry.at, Typography::Caption);
        world.get_mut::<Layout>(at).unwrap().width = Size::Hug;
        tertiary(world, at);
        let (text, color) = match &entry.outcome {
            None => ("Running…".to_string(), rndr_ui::Token::Tertiary),
            Some(Ok(text)) => (text.clone(), crate::native_style::secondary()),
            Some(Err(text)) => (text.clone(), rndr_ui::Token::DangerText),
        };
        let outcome = caption(world, line, &text, Typography::Caption);
        world.insert(
            outcome,
            UiStyle {
                foreground: Some(color.into()),
                ..Default::default()
            },
        );
    }
}
fn open_export_menu(world: &mut World) {
    let Some(s) = world.resource::<State>() else {
        return;
    };
    let (Some(anchor), true, false) = (s.export, s.data.is_some(), s.exporting) else {
        return;
    };
    let menu = crate::menus::Menu::default()
        .item("Save as CSV…", |w| export(w, true))
        .item("Save as JSON…", |w| export(w, false));
    crate::menus::open_below(world, anchor, menu);
}
/// The open connection's menu: which Bot may run read-only queries on it,
/// and removing it.
fn open_connection_menu(world: &mut World) {
    use crate::menus::Menu;
    let Some(s) = world.resource::<State>() else {
        return;
    };
    let (Some(anchor), Some(connection)) = (s.more, s.connection.as_ref()) else {
        return;
    };
    let idle = !s.pending && s.active.is_none();
    let granted = s
        .granted
        .as_ref()
        .filter(|grant| grant.connection_id == connection.id)
        .map(|grant| grant.bot_id.clone());
    let roster: Vec<_> = crate::bots::roster(world)
        .into_iter()
        .filter(|bot| !bot.archived)
        .collect();
    let mut bots = Menu::default().heading("Read-only queries · Rows never enter chat");
    if roster.is_empty() {
        bots = bots.item("No Bots in this workshop", |_| {}).enabled(false);
    }
    for bot in roster {
        let on = granted.as_ref() == Some(&bot.bot_id);
        let id = bot.bot_id;
        bots = bots
            .item(visible(&bot.display_name), move |w| {
                set_bot_access(w, Some(id))
            })
            .checked(on)
            .enabled(idle);
    }
    let menu = Menu::default()
        .submenu(
            "Bot access",
            bots.separator()
                .item("No Bot access", |w| set_bot_access(w, None))
                .checked(granted.is_none())
                .enabled(idle && granted.is_some()),
        )
        .separator()
        .item("Remove connection", |w| {
            action(w, &HostIntent::Command(BASE + 2))
        })
        .danger()
        .enabled(idle);
    crate::menus::open_below(world, anchor, menu);
}

/// Let `bot` run read-only queries on the open connection, or take the
/// access this view granted away. The daemon keeps one Bot grant, so a new
/// one replaces whatever was granted before, here or on another connection.
fn set_bot_access(world: &mut World, bot: Option<medousa_types::BotId>) {
    if !crate::auxiliary::available(world, crate::surfaces::SurfaceId::Data) {
        status(world, "Workshop disconnected or not selected");
        return;
    }
    let Some(s) = world.resource::<State>() else {
        return;
    };
    let Some(connection_id) = s.connection.as_ref().map(|c| c.id.clone()) else {
        return;
    };
    if s.pending || s.active.is_some() {
        return;
    }
    let grant = match bot {
        Some(bot_id) => DataAgentGrant {
            connection_id,
            bot_id,
            query: true,
            result_context: true,
        },
        None => {
            let Some(current) = s
                .granted
                .clone()
                .filter(|grant| grant.connection_id == connection_id)
            else {
                return;
            };
            DataAgentGrant {
                query: false,
                result_context: false,
                ..current
            }
        }
    };
    let s = world.resource_mut::<State>().unwrap();
    s.pending = true;
    s.dirty = true;
    status(world, "Working…");
    crate::auxiliary::send(
        world,
        crate::auxiliary::Command::Data(Command::Grant(grant)),
    );
}

/// A Bot's name for status lines, from this workshop's roster.
fn bot_name(world: &World, id: &medousa_types::BotId) -> String {
    crate::bots::roster(world)
        .into_iter()
        .find(|bot| &bot.bot_id == id)
        .map_or_else(|| "The Bot".into(), |bot| visible(&bot.display_name))
}

fn export(world: &mut World, csv: bool) {
    let s = world.resource::<State>().unwrap();
    let Some((_, rows)) = &s.data else {
        return;
    };
    let contents = if csv {
        csv_text(&s.all_columns, rows)
    } else {
        json_text(&s.all_columns, rows)
    };
    let name = s.source.clone();
    let s = world.resource_mut::<State>().unwrap();
    s.exporting = true;
    s.dirty = true;
    crate::auxiliary::send(
        world,
        crate::auxiliary::Command::Data(Command::Export {
            name,
            contents,
            csv,
        }),
    );
}
/// A cell's full value for a file: text unquoted, NULL empty.
fn raw_text(value: Option<&serde_json::Value>) -> String {
    match value {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}
/// RFC 4180: header line, CRLF rows, fields quoted when they need it.
fn csv_text(columns: &[String], rows: &[Row]) -> String {
    let field = |v: &str| {
        if v.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", v.replace('"', "\"\""))
        } else {
            v.to_string()
        }
    };
    let mut out = columns
        .iter()
        .map(|c| field(c))
        .collect::<Vec<_>>()
        .join(",");
    out.push_str("\r\n");
    for (_, row) in rows {
        let line: Vec<String> = (0..columns.len())
            .map(|i| field(&raw_text(row.get(i))))
            .collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}
/// An array of objects keyed by column, values keeping their JSON types.
fn json_text(columns: &[String], rows: &[Row]) -> String {
    let objects: Vec<serde_json::Value> = rows
        .iter()
        .map(|(_, row)| {
            columns
                .iter()
                .enumerate()
                .map(|(i, c)| (c.clone(), row.get(i).cloned().unwrap_or_default()))
                .collect::<serde_json::Map<_, _>>()
                .into()
        })
        .collect();
    serde_json::to_string_pretty(&objects).unwrap_or_default()
}

pub(crate) fn apply(world: &mut World, update: Update) {
    let Some(s) = world.resource_mut::<State>() else {
        return;
    };
    s.dirty = true;
    match update {
        Update::Grant { grant, value } => {
            s.pending = false;
            match value {
                Ok(_) if grant.query => {
                    let name = bot_name(world, &grant.bot_id);
                    world.resource_mut::<State>().unwrap().granted = Some(grant);
                    status(
                        world,
                        &format!("{name} can run read-only queries here · Rows never enter chat"),
                    );
                }
                Ok(_) => {
                    world.resource_mut::<State>().unwrap().granted = None;
                    status(world, "Bot access removed");
                }
                Err(message) => status(world, &message),
            }
        }
        Update::Exported(value) => {
            s.exporting = false;
            s.dirty = true;
            let rows = s.data.as_ref().map_or(0, |d| d.1.len());
            let summary = s.summary.clone();
            match value {
                Ok(None) => {}
                Ok(Some(name)) => {
                    status(world, &format!("{summary} · saved {name}"));
                    let what = format!(
                        "Save {rows} {} as {name}",
                        if rows == 1 { "row" } else { "rows" }
                    );
                    log(
                        world,
                        String::new(),
                        what,
                        Some(Ok("Saved on this device".into())),
                    );
                }
                Err(message) => {
                    status(world, &message);
                    log(
                        world,
                        String::new(),
                        "Save results".into(),
                        Some(Err(message)),
                    );
                }
            }
        }
        Update::Cancel(value) => {
            if s.active.is_some() {
                s.cancelling = false;
                status(
                    world,
                    match value {
                        Ok(r) if r.changed => "Cancelling query…",
                        Ok(_) => "Run no longer active; waiting for its response",
                        Err(_) => "Cancellation request failed",
                    },
                );
            }
        }
        Update::Connections(value) => {
            s.pending = false;
            match value {
                Ok(DataConnections {
                    connections: profiles,
                    agent_grant,
                }) => {
                    // The daemon's grant wins over what this view last set:
                    // it may have been changed elsewhere, or set before this
                    // view started.
                    s.granted = agent_grant;
                    let selected = s
                        .connection
                        .as_ref()
                        .and_then(|current| {
                            profiles.iter().find(|profile| profile.id == current.id)
                        })
                        .or_else(|| profiles.first())
                        .cloned();
                    s.connections = profiles;
                    select_connection(world, selected);
                    redraw_explorer(world);
                    prune_documents(world);
                    status(world, "");
                    if world.resource::<State>().unwrap().connection.is_some() {
                        action(world, &HostIntent::Command(BASE + 3));
                    }
                }
                Err(message) => status(world, &message),
            }
        }
        Update::Registered(value) => {
            s.pending = false;
            match value {
                Ok(connection) => {
                    s.connections.push(connection.clone());
                    if select_connection(world, Some(connection)) {
                        action(world, &HostIntent::Command(BASE + 3));
                    }
                }
                Err(message) => status(world, &message),
            }
        }
        Update::Revoked(id, value) => {
            s.pending = false;
            match value {
                Ok(_) => {
                    // Removing a connection removes its Bot grant with it.
                    s.granted.take_if(|grant| grant.connection_id == id);
                    s.connections.retain(|profile| profile.id != id);
                    let next = s.connections.first().cloned();
                    select_connection(world, next);
                    prune_documents(world);
                    if world.resource::<State>().unwrap().connection.is_some() {
                        action(world, &HostIntent::Command(BASE + 3));
                    }
                }
                Err(message) => status(world, &message),
            }
        }
        Update::Result { id, objects, value } => {
            if s.active.as_ref() != Some(&id) {
                return;
            }
            s.active = None;
            s.pending = false;
            s.cancelling = false;
            if let Some((_, object)) = s.describing.take_if(|(run, _)| *run == id) {
                let columns = value.map(|result| {
                    result
                        .rows
                        .iter()
                        .map(|row| {
                            let text = |i: usize| {
                                row.get(i)
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_string()
                            };
                            (text(0), text(1))
                        })
                        .collect()
                });
                s.described.insert(object, columns);
                redraw_explorer(world);
                return;
            }
            match value {
                Ok(result) => {
                    if objects {
                        s.selected = None;
                        s.described.clear();
                        s.objects = result
                            .rows
                            .iter()
                            .filter_map(|r| {
                                Some((r.first()?.as_str()?.into(), r.get(1)?.as_str()?.into()))
                            })
                            .collect();
                        let names: std::collections::HashSet<String> =
                            s.objects.iter().map(|(name, _)| name.clone()).collect();
                        s.expanded.retain(|name| names.contains(name));
                        redraw_explorer(world);
                        let n = world.resource::<State>().unwrap().objects.len();
                        status(
                            world,
                            &format!("{n} {}", if n == 1 { "object" } else { "objects" }),
                        );
                        return;
                    }
                    let wide = result.columns.len() > MAX_COLUMNS;
                    let summary = format!(
                        "{} {} · {} ms{}{}",
                        result.rows.len(),
                        if result.rows.len() == 1 {
                            "row"
                        } else {
                            "rows"
                        },
                        result.elapsed_ms,
                        if result.truncated {
                            " · truncated"
                        } else {
                            ""
                        },
                        if wide {
                            format!(" · first {MAX_COLUMNS} columns")
                        } else {
                            String::new()
                        }
                    );
                    status(world, &summary);
                    world.resource_mut::<State>().unwrap().summary = summary.clone();
                    render(world, result);
                    settle(world, &id, Ok(summary));
                }
                Err(message) => {
                    status(world, &message);
                    settle(world, &id, Err(message));
                }
            }
        }
    }
}

fn connection_field(
    world: &mut World,
    parent: Entity,
    name: &str,
    value: &str,
    hint: &str,
    secure: bool,
) -> Entity {
    let field = crate::settings::kit::input(world, parent, name, value, hint, secure);
    let layout = world.get_mut::<Layout>(field).unwrap();
    layout.width = Size::Fill;
    layout.height = Size::Px(34.);
    field
}

/// A connection field with its name above it, so the name stays once text is
/// typed. Returns the column (to size it) and the field.
fn labeled_field(
    world: &mut World,
    parent: Entity,
    name: &str,
    value: &str,
    hint: &str,
    secure: bool,
) -> (Entity, Entity) {
    let column = panel(
        world,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            min_width: 0.,
            gap: 4.,
            ..Layout::column()
        },
    );
    let title = caption(world, column, name, Typography::Caption);
    world.insert(
        title,
        UiStyle {
            foreground: Some(crate::native_style::secondary().into()),
            ..Default::default()
        },
    );
    let field = connection_field(world, column, name, value, hint, secure);
    crate::native_style::plane(world, field, crate::native_style::canvas());
    (column, field)
}

/// What the network form calls its login, and the port it suggests.
fn dialect_copy(dialect: DataDialect) -> (&'static str, &'static str) {
    match dialect {
        DataDialect::Postgresql => ("Username", "5432"),
        _ => ("SQL login", "1433"),
    }
}

/// Say what an unnamed connection is called, and name the login field and
/// hint the port, for the form's dialect.
fn apply_dialect_copy(world: &mut World) {
    let s = world.resource::<State>().unwrap();
    let (name, label, field, port, dialect) = (
        s.label,
        s.server_username_label,
        s.server_username,
        s.server_port,
        s.form_dialect,
    );
    if let Some(placeholder) = world.get_mut::<Placeholder>(name) {
        placeholder.text = match dialect {
            DataDialect::Sqlite => "Optional · defaults to the file name",
            _ => "Optional · defaults to database @ host",
        }
        .into();
    }
    if dialect == DataDialect::Sqlite {
        return;
    }
    let (login, default_port) = dialect_copy(dialect);
    set_text(world, label, login);
    if let Some(semantics) = world.get_mut::<Semantics>(field) {
        semantics.name = Some(login.into());
    }
    if let Some(placeholder) = world.get_mut::<Placeholder>(port) {
        placeholder.text = default_port.into();
    }
}

fn mount_query_editor(
    world: &mut World,
    host: Entity,
    document: rndr_core::editing::DocumentId,
) -> rndr_ui::editing::EditorSurfaceHandle {
    let mut props = rndr_ui::editing::EditorSurfaceProps::new(document, "Read-only SQL query");
    props.description =
        "Primary+Enter runs the query, or only the selected text when there is a selection".into();
    let editor = rndr_ui::editing::EditorSurface::mount(world, host, UiId(EDITOR), props)
        .expect("SQL document");
    crate::code::style_editor(world, editor);
    world.insert(
        editor.root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::row()
        },
    );
    editor
}

fn select_connection(world: &mut World, next: Option<DataConnection>) -> bool {
    let s = world.resource::<State>().unwrap();
    if s.connection.as_ref().map(|c| &c.id) == next.as_ref().map(|c| &c.id) {
        let s = world.resource_mut::<State>().unwrap();
        s.configuring = false;
        s.dirty = true;
        let trust = s.trust_server_certificate;
        let _ = trust.set_checked(world, false);
        return false;
    }
    let (host, editor, previous) = (s.editor_host, s.editor, s.document);
    let previous_id = s.connection.as_ref().map(|c| c.id.clone());
    let existing = next.as_ref().and_then(|c| s.documents.get(&c.id)).copied();
    if editor.destroy(world).is_err() {
        let s = world.resource_mut::<State>().unwrap();
        s.configuring = true;
        s.dirty = true;
        status(world, "Finish editing before switching connections");
        return false;
    }
    let store = world.resource_mut::<SourceDocuments>().unwrap();
    if previous_id.is_none() {
        store.close(previous);
    }
    let document = existing.unwrap_or_else(|| {
        store.open(match next.as_ref().map(|c| c.dialect) {
            Some(DataDialect::Sqlite) => "SELECT * FROM signups",
            Some(DataDialect::SqlServer | DataDialect::Postgresql) => "SELECT 1 AS value",
            None => "",
        })
    });
    let editor = mount_query_editor(world, host, document);
    let s = world.resource_mut::<State>().unwrap();
    if let Some(id) = previous_id {
        s.documents.insert(id, previous);
    }
    if let Some(profile) = &next {
        s.documents.insert(profile.id.clone(), document);
    }
    s.connection = next;
    s.document = document;
    s.editor = editor;
    s.sql = editor.editor;
    s.highlighted = None;
    s.configuring = false;
    s.objects.clear();
    s.expanded.clear();
    s.described.clear();
    s.selected = None;
    s.log.clear();
    let (heading, password, trust) = (s.heading, s.server_password, s.trust_server_certificate);
    let _ = trust.set_checked(world, false);
    set_text(world, heading, "Results");
    set_text(world, password, "");
    clear_results(world);
    empty_result(world, "Run a query, or pick a table to preview it.");
    redraw_messages(world);
    redraw_explorer(world);
    status(world, "");
    true
}

fn prune_documents(world: &mut World) {
    let s = world.resource_mut::<State>().unwrap();
    let mut stale = Vec::new();
    s.documents.retain(|id, document| {
        let keep = *document == s.document || s.connections.iter().any(|c| c.id == *id);
        if !keep {
            stale.push(*document);
        }
        keep
    });
    let store = world.resource_mut::<SourceDocuments>().unwrap();
    for document in stale {
        store.close(document);
    }
}

fn edit_value(world: &World, field: Entity) -> String {
    world
        .get::<Label>(field)
        .map(|label| label.text.to_string())
        .unwrap_or_default()
}
/// Everything in the SQL editor.
fn sql_text(world: &World) -> String {
    let Some(s) = world.resource::<State>() else {
        return String::new();
    };
    world
        .resource::<SourceDocuments>()
        .and_then(|d| d.get(s.document))
        .map(|d| d.text().to_string())
        .unwrap_or_default()
}
/// What Run sends: the selected text when there is a selection, as in SSMS,
/// otherwise the whole editor.
fn query_text(world: &World) -> String {
    let Some(s) = world.resource::<State>() else {
        return String::new();
    };
    let Some(session) = world
        .resource::<SourceDocuments>()
        .and_then(|d| d.get(s.document))
    else {
        return String::new();
    };
    let text = session.text();
    let picked = session.selection();
    let range = picked.anchor.min(picked.head)..picked.anchor.max(picked.head);
    match text.get(range) {
        Some(selected) if !selected.trim().is_empty() => selected.to_string(),
        _ => text.to_string(),
    }
}
/// Replace the editor's text, unless an input method is mid-composition.
fn set_sql(world: &mut World, text: &str) {
    let Some(document) = world.resource::<State>().map(|s| s.document) else {
        return;
    };
    if let Some(session) = world
        .resource_mut::<SourceDocuments>()
        .and_then(|d| d.get_mut(document))
    {
        let revision = session.revision();
        let _ = session.reload(revision, text.to_string());
    }
}
/// Colour the SQL with RNDR's grammar whenever the text or theme changes.
fn highlight_sql(world: &mut World) {
    let Some(s) = world.resource::<State>() else {
        return;
    };
    let (editor, document, last) = (s.sql, s.document, s.highlighted);
    let Some(session) = world
        .resource::<SourceDocuments>()
        .and_then(|d| d.get(document))
    else {
        return;
    };
    let theme = world.resource::<UiTheme>().cloned().unwrap_or_default();
    let now = (session.revision(), theme.appearance);
    if last == Some(now) {
        return;
    }
    let runs = rndr_core::code_spans(
        session.text(),
        Some(rndr_core::CodeLanguage::Sql),
        &theme.markdown_theme().code_palette(),
    );
    world.insert(editor, Spans { runs });
    world.resource_mut::<State>().unwrap().highlighted = Some(now);
}
fn panel(world: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = world.spawn((layout,));
    set_parent(world, e, parent);
    e
}
fn fill() -> Layout {
    Layout {
        width: Size::Fill,
        height: Size::Fill,
        min_width: 0.,
        min_height: 0.,
        ..Layout::column()
    }
}
fn caption(world: &mut World, parent: Entity, value: &str, style: Typography) -> Entity {
    let e = rndr_ui::text(world, parent, value, style).unwrap();
    world.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    world.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    e
}
fn tertiary(world: &mut World, e: Entity) {
    let mut style = world.get::<UiStyle>(e).cloned().unwrap_or_default();
    style.foreground = Some(rndr_ui::Token::Tertiary.into());
    world.insert(e, style);
}
/// A sidebar group heading, inset to the rows' text.
fn section(world: &mut World, parent: Entity, title: &str) -> Entity {
    let e = caption(world, parent, title, Typography::Secondary);
    crate::native_style::section_heading(world, e);
    world.insert(
        e,
        LabelBox {
            inset_x: 6.,
            inset_y: 0.,
            min_height: crate::native_style::SECTION_HEIGHT,
        },
    );
    e
}
fn status(world: &mut World, text: &str) {
    let s = world.resource_mut::<State>().unwrap();
    s.dirty = true;
    let e = s.status;
    set_text(world, e, text);
}
/// Change a label's words, keeping its resolved color and overflow.
fn set_text(world: &mut World, e: Entity, text: &str) {
    if let Some(label) = world.get_mut::<Label>(e)
        && label.text != text
    {
        label.text = text.into();
    }
}
fn clear_results(world: &mut World) {
    let s = world.resource_mut::<State>().unwrap();
    s.data = None;
    s.sort = None;
    s.table = None;
    let root = s.result;
    for e in children_of(world, root) {
        despawn(world, e);
    }
}
/// What the result pane says while it has nothing to show.
fn empty_result(world: &mut World, hint: &str) {
    let root = world.resource::<State>().unwrap().result;
    let e = caption(world, root, hint, Typography::Secondary);
    world.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    world.insert(
        e,
        LabelBox {
            inset_x: 10.,
            inset_y: 10.,
            min_height: 0.,
        },
    );
    tertiary(world, e);
}

/// Enabled state and placement that follow the workbench state.
fn dialect_name(dialect: DataDialect) -> &'static str {
    match dialect {
        DataDialect::Sqlite => "SQLite",
        DataDialect::SqlServer => "SQL Server",
        DataDialect::Postgresql => "PostgreSQL",
    }
}

fn sync_controls(world: &mut World) {
    use crate::native_style as visual;
    let Some(s) = world.resource_mut::<State>() else {
        return;
    };
    if !std::mem::take(&mut s.dirty) {
        return;
    }
    let connected = s.connection.is_some();
    let showing_form = !connected || s.configuring;
    let form_dialect = s.form_dialect;
    let sqlite_form = form_dialect == DataDialect::Sqlite;
    let (form_tabs, sqlite_fields, network_fields, register_button, connect_button) = (
        s.form_tabs,
        s.sqlite_fields,
        s.network_fields,
        s.register_button,
        s.connect_button,
    );
    let cancel_form = s.cancel_form;
    let (connection_list, profiles, selected_id) = (
        s.connection_list,
        s.connections.clone(),
        s.connection.as_ref().map(|c| c.id.clone()),
    );
    let idle = !s.pending && s.active.is_none();
    let trust = s.trust_server_certificate.root;
    let running = s.active.is_some() && !s.cancelling && s.describing.is_none();
    let s_active = s.active.is_some() && s.describing.is_none();
    let (tabs, on_messages, has_data, exporting) =
        (s.tabs, s.showing_messages, s.data.is_some(), s.exporting);
    let picked = s.selected.is_some();
    let (toolbar, landing, workbench, status, list, heading_row) = (
        s.toolbar,
        s.landing,
        s.workbench,
        s.status,
        s.landing_list,
        s.heading_row,
    );
    let (title, meta) = (s.title, s.meta);
    let identity = s
        .connection
        .as_ref()
        .map(|c| (c.label.clone(), c.dialect, s.objects.len()));
    for (e, show) in [
        (landing, showing_form),
        (workbench, !showing_form),
        (sqlite_fields, sqlite_form),
        (network_fields, !sqlite_form),
        (register_button, sqlite_form),
        (connect_button, !sqlite_form),
        (cancel_form, showing_form && connected),
    ] {
        if show {
            world.remove::<Hidden>(e);
        } else {
            world.insert(e, Hidden);
        }
    }
    if let Some(button) = world.get_mut::<Button>(trust) {
        button.enabled = idle;
    }
    // Status speaks next to what it is about: the register form, or results.
    let slot = world.resource::<State>().unwrap().status_slot;
    let home = if showing_form { list } else { slot };
    if world.get::<Parent>(status).map(|p| p.entity) != Some(home) {
        set_parent(world, status, home);
    }
    world.get_mut::<Layout>(status).unwrap().width = Size::Fill;
    // In the form a message wraps under the buttons, and takes no room when
    // there is none; beside results it keeps to one line.
    let empty = world
        .get::<Label>(status)
        .is_some_and(|l| l.text.is_empty());
    world.get_mut::<Label>(status).unwrap().overflow = if showing_form {
        TextOverflow::Wrap
    } else {
        TextOverflow::Ellipsis
    };
    if empty && showing_form {
        world.insert(status, Hidden);
    } else {
        world.remove::<Hidden>(status);
    }
    match identity {
        Some((label, dialect, n)) => {
            set_text(world, title, &visible(&label));
            let engine = dialect_name(dialect);
            let objects = format!(
                "{engine} · {n} {}",
                if n == 1 { "object" } else { "objects" }
            );
            set_text(world, meta, &objects);
        }
        None => {
            set_text(world, title, "No connection");
            set_text(world, meta, "");
        }
    }
    let head = world.resource::<State>().unwrap().head;
    visual::palette_tabs(
        world,
        form_tabs,
        BASE + 22,
        &[
            ("SQLite", sqlite_form),
            ("SQL Server", form_dialect == DataDialect::SqlServer),
            ("PostgreSQL", form_dialect == DataDialect::Postgresql),
        ],
        108.,
    );
    let add = visual::icon_action(
        world,
        head,
        BASE + 14,
        Icon::Plus,
        "Add a data connection",
        idle,
    );
    if connected {
        world.remove::<Hidden>(add.root);
    } else {
        world.insert(add.root, Hidden);
    }
    for child in children_of(world, connection_list) {
        despawn(world, child);
    }
    for (index, profile) in profiles.iter().enumerate() {
        let id = CONNECTION_SELECT + index as u64;
        let mut props = controls::ButtonProps::new(
            format!(
                "{} · {}",
                visible(&profile.label),
                dialect_name(profile.dialect)
            ),
            HostIntent::Command(id),
        );
        props.enabled = idle;
        if selected_id.as_deref() == Some(&profile.id) && !showing_form {
            props.variant = controls::ButtonVariant::Primary;
        }
        let h = controls::Button::mount(world, connection_list, UiId(id), props).unwrap();
        let layout = world.get_mut::<Layout>(h.root).unwrap();
        layout.width = Size::Fill;
        layout.height = Size::Px(28.);
    }
    // Bot access and removal act on the open connection, so they wait in
    // its menu rather than beside the + that adds another.
    let more = visual::icon_action(
        world,
        head,
        MORE,
        Icon::Ellipsis,
        "Connection actions",
        connected && idle && !showing_form,
    );
    if connected {
        world.remove::<Hidden>(more.root);
    } else {
        world.insert(more.root, Hidden);
    }
    world.resource_mut::<State>().unwrap().more = Some(more.root);
    let mut run = ButtonProps::new("Run", HostIntent::Command(BASE + 6));
    run.name = Some("Run SQL".into());
    run.variant = controls::ButtonVariant::Primary;
    run.enabled = idle;
    let h = controls::Button::mount(world, toolbar, UiId(BASE + 6), run).unwrap();
    // Height hugs: the fill belongs to the inner face, which the toolbar centres.
    world.get_mut::<Layout>(h.root).unwrap().height = Size::Hug;
    world.insert(
        h.root,
        visual::FitLabel {
            label: h.label,
            extra: 4.,
            min: 56.,
            max: 120.,
        },
    );
    world.insert(
        h.label,
        LabelBox {
            inset_x: 10.,
            inset_y: 3.,
            min_height: 0.,
        },
    );
    visual::palette_tabs(
        world,
        tabs,
        TAB,
        &[("Results", !on_messages), ("Messages", on_messages)],
        120.,
    );
    let export = visual::document_action(world, heading_row, EXPORT, "Export", !exporting);
    if has_data {
        world.remove::<Hidden>(export.root);
    } else {
        world.insert(export.root, Hidden);
    }
    world.resource_mut::<State>().unwrap().export = Some(export.root);
    // Actions appear when they apply rather than resting as disabled chips.
    for (parent, offset, label, enabled, shown) in [
        (toolbar, 7, "Cancel", running, s_active),
        (toolbar, 5, "Preview", idle, picked),
        (toolbar, 4, "Columns", idle, picked),
    ] {
        let h = visual::document_action(world, parent, BASE + offset, label, enabled);
        if shown {
            world.remove::<Hidden>(h.root);
        } else {
            world.insert(h.root, Hidden);
        }
    }
}

fn redraw_explorer(world: &mut World) {
    let s = world.resource_mut::<State>().unwrap();
    s.dirty = true;
    let (root, connection, objects, selected, expanded, described) = (
        s.explorer,
        s.connection.clone(),
        s.objects.clone(),
        s.selected,
        s.expanded.clone(),
        s.described.clone(),
    );
    let turns = presented_turns(world);
    for e in children_of(world, root) {
        despawn(world, e);
    }
    if connection.is_none() {
        let hint = caption(
            world,
            root,
            "Add a connection to browse its tables.",
            Typography::Caption,
        );
        world.get_mut::<Label>(hint).unwrap().overflow = TextOverflow::Wrap;
        world.insert(
            hint,
            LabelBox {
                inset_x: 6.,
                inset_y: 6.,
                min_height: 0.,
            },
        );
        tertiary(world, hint);
        return;
    }
    for (group, kinds) in [("Tables", &["table"][..]), ("Views", &["view"][..])] {
        let members: Vec<_> = objects
            .iter()
            .enumerate()
            .filter(|(_, (_, kind))| kinds.contains(&kind.as_str()))
            .collect();
        if members.is_empty() {
            continue;
        }
        section(world, root, group);
        for (i, (name, _)) in members {
            let open = expanded.contains(name);
            let row = object_row(world, root, i, name, selected == Some(i));
            chevron(world, row, name, open, &turns);
            if open {
                column_rows(world, root, described.get(name));
            }
        }
    }
    let others: Vec<_> = objects
        .iter()
        .enumerate()
        .filter(|(_, (_, kind))| !matches!(kind.as_str(), "table" | "view"))
        .collect();
    if !others.is_empty() {
        section(world, root, "Other");
        for (i, (name, kind)) in others {
            let title = format!("{} · {kind}", visible(name));
            object_row(world, root, i, &title, selected == Some(i));
        }
    }
}
/// Explorer rows are rebuilt on redraw. A chevron records which object it
/// shows, so the rebuilt chevron starts at the angle on screen.
struct ObjectChevron(String);
impl Component for ObjectChevron {}
fn presented_turns(world: &World) -> std::collections::HashMap<String, f32> {
    world
        .query::<ObjectChevron>()
        .iter()
        .map(|(e, c)| {
            (
                c.0.clone(),
                world.get::<Transform>(*e).map_or(0., |t| t.rotate),
            )
        })
        .collect()
}
/// A right-pointing chevron before the name, turned a quarter when open,
/// as on the Code explorer's folders.
fn chevron(
    world: &mut World,
    row: controls::ControlHandle,
    name: &str,
    open: bool,
    turns: &std::collections::HashMap<String, f32>,
) {
    let Some(face) = world.get::<Parent>(row.label).map(|p| p.entity) else {
        return;
    };
    if let Some(l) = world.get_mut::<Layout>(face) {
        l.axis = Axis::Row;
        l.gap = 0.;
    }
    world.insert(
        face,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let angle = if open {
        std::f32::consts::FRAC_PI_2
    } else {
        0.
    };
    let glyph = world.spawn((
        Layout::column(),
        Label::new(Icon::ChevronRight.scalar().to_string()),
        LabelBox::CONTENT,
        UiStyle {
            typography: Some(Typography::Label),
            foreground: Some(rndr_ui::Token::Tertiary.into()),
            ..Default::default()
        },
        Transform {
            rotate: turns.get(name).copied().unwrap_or(angle),
            ..Default::default()
        },
        ObjectChevron(name.to_string()),
    ));
    set_parent(world, glyph, face);
    if let Some(children) = world.get_mut::<Children>(face) {
        children.list.retain(|e| *e != glyph);
        children.list.insert(0, glyph);
    }
    if let Some(b) = world.get_mut::<LabelBox>(row.label) {
        b.inset_x = 1.;
    }
    crate::native_style::ease(world, glyph, motion::Prop::Rotate, angle);
}
/// An open object's columns: name, then its declared type, indented under
/// the object's name. Read-only, so plain text rather than controls.
fn column_rows(
    world: &mut World,
    parent: Entity,
    columns: Option<&Result<Vec<(String, String)>, String>>,
) {
    let note = |world: &mut World, text: &str| {
        let e = caption(world, parent, text, Typography::Caption);
        world.insert(
            e,
            LabelBox {
                inset_x: COLUMN_INSET,
                inset_y: 0.,
                min_height: COLUMN_ROW,
            },
        );
        tertiary(world, e);
    };
    match columns {
        None => note(world, "Loading columns…"),
        Some(Err(message)) => note(world, message),
        Some(Ok(columns)) if columns.is_empty() => note(world, "No columns"),
        Some(Ok(columns)) => {
            for (name, kind) in columns {
                let line = world.spawn((Layout {
                    width: Size::Fill,
                    height: Size::Px(COLUMN_ROW),
                    gap: 8.,
                    padding: 0.,
                    ..Layout::row()
                },));
                world.insert(
                    line,
                    Align {
                        items: Items::Center,
                        ..Default::default()
                    },
                );
                set_parent(world, line, parent);
                let label = caption(world, line, &visible(name), Typography::Label);
                world.insert(
                    label,
                    LabelBox {
                        inset_x: COLUMN_INSET,
                        inset_y: 0.,
                        min_height: 0.,
                    },
                );
                let kind = if kind.is_empty() { "any" } else { kind };
                // Types line up at the row's end, as in a schema browser.
                let e = caption(
                    world,
                    line,
                    &visible(&kind.to_lowercase()),
                    Typography::Caption,
                );
                world.get_mut::<Layout>(e).unwrap().width = Size::Hug;
                world.insert(
                    e,
                    LabelBox {
                        inset_x: 8.,
                        inset_y: 0.,
                        min_height: 0.,
                    },
                );
                tertiary(world, e);
            }
        }
    }
    let gap = world.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(6.),
        ..Layout::column()
    },));
    set_parent(world, gap, parent);
}
/// Look up the columns of the first opened object that lacks them, while
/// the daemon's one execution slot is free.
fn describe_next(world: &mut World) {
    let Some(s) = world.resource::<State>() else {
        return;
    };
    if s.configuring || s.pending || s.active.is_some() || s.describing.is_some() {
        return;
    }
    let Some(connection_id) = s.connection.as_ref().map(|c| c.id.clone()) else {
        return;
    };
    let Some(object) = s
        .objects
        .iter()
        .map(|(name, _)| name)
        .find(|name| s.expanded.contains(*name) && !s.described.contains_key(*name))
        .cloned()
    else {
        return;
    };
    if !crate::auxiliary::available(world, crate::surfaces::SurfaceId::Data) {
        return;
    }
    let run_id = uuid::Uuid::new_v4().to_string();
    let s = world.resource_mut::<State>().unwrap();
    s.active = Some(run_id.clone());
    s.pending = true;
    s.dirty = true;
    s.describing = Some((run_id.clone(), object.clone()));
    crate::auxiliary::send(
        world,
        crate::auxiliary::Command::Data(Command::Run(DataRunRequest {
            connection_id,
            run_id,
            operation: DataOperation::Columns { object },
        })),
    );
}
fn object_row(
    world: &mut World,
    parent: Entity,
    i: usize,
    name: &str,
    selected: bool,
) -> controls::ControlHandle {
    let id = SELECT + i as u64;
    let h = controls::NavigationRow::mount(
        world,
        parent,
        UiId(id),
        ButtonProps::new(visible(name), HostIntent::Command(id)),
        controls::NavigationMeta {
            selected,
            ..Default::default()
        },
    )
    .unwrap();
    world.insert(
        h.root,
        Layout {
            width: Size::Fill,
            height: Size::Px(crate::native_style::ROW_HEIGHT),
            padding: 0.,
            ..Layout::column()
        },
    );
    world.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    h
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
fn cell_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => visible(s),
        serde_json::Value::Null => "NULL".into(),
        v => visible(&v.to_string()),
    }
}
fn render(world: &mut World, result: DataResult) {
    world.resource_mut::<State>().unwrap().all_columns = result.columns.clone();
    let columns: Vec<String> = result.columns.into_iter().take(MAX_COLUMNS).collect();
    let rows = result
        .rows
        .into_iter()
        .take(MAX_ROWS)
        .enumerate()
        .map(|(i, row)| (i as u64 + 1, row))
        .collect();
    clear_results(world);
    world.resource_mut::<State>().unwrap().data = Some((columns, rows));
    mount_table(world);
}
/// Order rows by one column: numbers by value, then text, NULL last.
fn sort_rows(rows: &mut [Row], sort: rndr_ui::data::SortState) {
    use serde_json::Value;
    let column = (sort.column.0 - COLUMN) as usize;
    rows.sort_by(|(ia, a), (ib, b)| {
        let (a, b) = (a.get(column), b.get(column));
        let null = |v: Option<&Value>| v.is_none_or(Value::is_null);
        let order = match (null(a), null(b)) {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => return std::cmp::Ordering::Greater,
            (false, true) => return std::cmp::Ordering::Less,
            _ => match (a.unwrap().as_f64(), b.unwrap().as_f64()) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                _ => cell_text(a.unwrap()).cmp(&cell_text(b.unwrap())),
            },
        };
        let order = match sort.direction {
            rndr_ui::data::SortDirection::Ascending => order,
            rndr_ui::data::SortDirection::Descending => order.reverse(),
        };
        order.then(ia.cmp(ib))
    });
}
fn mount_table(world: &mut World) {
    use rndr_ui::data::{CellAlignment, Column, ColumnId, DataTable, TableProps};
    let s = world.resource::<State>().unwrap();
    let Some((names, rows)) = s.data.clone() else {
        return;
    };
    let (parent, sort, body_height) = (s.result, s.sort, s.body_height);
    let columns: Vec<Column> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let values = rows.iter().filter_map(|(_, r)| r.get(i));
            let numeric = values.clone().all(|v| v.is_number() || v.is_null())
                && rows
                    .iter()
                    .any(|(_, r)| r.get(i).is_some_and(|v| v.is_number()));
            // Rough 13pt advance; the grid scrolls sideways past the pane.
            let longest = values
                .map(|v| cell_text(v).chars().count())
                .chain([name.chars().count() + 2])
                .max()
                .unwrap_or(4);
            Column {
                id: ColumnId(COLUMN + i as u64),
                label: if name.trim().is_empty() {
                    format!("column {}", i + 1)
                } else {
                    visible(name)
                },
                width: (longest as f32 * 7.4 + 22.).clamp(64., 320.),
                alignment: if numeric {
                    CellAlignment::End
                } else {
                    CellAlignment::Start
                },
                sortable: true,
            }
        })
        .collect();
    if columns.is_empty() {
        clear_results(world);
        empty_result(world, "The statement returned no columns.");
        return;
    }
    // Row numbers count the rows as shown, so they stay 1… after a sort.
    let digits = rows.len().max(1).to_string().len();
    let columns: Vec<Column> = [Column {
        id: ColumnId(ROW_NUMBER),
        label: "#".into(),
        width: (digits as f32 * 7.4 + 22.).max(48.),
        alignment: CellAlignment::End,
        sortable: false,
    }]
    .into_iter()
    .chain(columns)
    .collect();
    let positions: std::collections::HashMap<u64, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (*id, i + 1))
        .collect();
    let items: Vec<_> = rows
        .iter()
        .map(|(id, _)| rndr_ui::collections::Item::new(*id, format!("Row {id}")))
        .collect();
    let values: std::collections::HashMap<u64, Vec<serde_json::Value>> = rows.into_iter().collect();
    let mut props = TableProps::new("Query results");
    props.sort = sort;
    props.body_height = body_height.clamp(80., 2000.);
    props.empty = "No rows".into();
    props.selection = rndr_ui::collections::SelectionMode::Range;
    let Ok(handle) = DataTable::mount(
        world,
        parent,
        UiId(TABLE),
        props,
        &columns,
        &items,
        |w, slot, item, column| {
            for e in children_of(w, slot.content) {
                despawn(w, e);
            }
            if column.id.0 == ROW_NUMBER {
                let n = positions.get(&item.id.0).copied().unwrap_or_default();
                let e = rndr_ui::text(w, slot.content, &n.to_string(), Typography::Label).unwrap();
                tertiary(w, e);
                return;
            }
            let value = values
                .get(&item.id.0)
                .and_then(|r| r.get((column.id.0 - COLUMN) as usize))
                .cloned()
                .unwrap_or_default();
            let e = rndr_ui::text(w, slot.content, &cell_text(&value), Typography::Label).unwrap();
            w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
            if value.is_null() {
                tertiary(w, e);
            }
        },
    ) else {
        clear_results(world);
        empty_result(world, "This result cannot be shown as a table.");
        return;
    };
    world.resource_mut::<State>().unwrap().table = Some(handle);
    style_table(world, handle, &columns, sort, &items);
}

/// A dense grid: quiet header cells on a raised strip, 28pt rows. Insets
/// change only vertically, so cells stay under their headers.
fn style_table(
    world: &mut World,
    handle: rndr_ui::data::TableHandle,
    columns: &[rndr_ui::data::Column],
    sort: Option<rndr_ui::data::SortState>,
    items: &[rndr_ui::collections::Item],
) {
    use rndr_ui::data::SortDirection;
    let Some(header) = children_of(world, handle.root).first().copied() else {
        return;
    };
    // Clear planes: the grid painter beneath draws the header band and lines.
    for e in [handle.root, header, handle.rows.root] {
        crate::native_style::transparent_plane(world, e);
    }
    world.insert(
        header,
        Padding {
            left: 10.,
            right: 10.,
            top: 2.,
            bottom: 2.,
        },
    );
    for column in columns {
        let mark = match sort.filter(|s| s.column == column.id).map(|s| s.direction) {
            Some(SortDirection::Ascending) => " ↑",
            Some(SortDirection::Descending) => " ↓",
            None => "",
        };
        let mut props = ButtonProps::new(
            format!("{}{mark}", column.label),
            HostIntent::Command(column.id.0),
        );
        props.variant = controls::ButtonVariant::Quiet;
        props.name = Some(if column.sortable {
            format!(
                "{}, {}",
                column.label,
                match mark {
                    " ↑" => "ascending; activate for descending",
                    " ↓" => "descending; activate for ascending",
                    _ => "not sorted; activate to sort",
                }
            )
        } else {
            "Row number".into()
        });
        let Ok(h) = controls::Button::mount(world, header, UiId(column.id.0), props) else {
            continue;
        };

        world.insert(
            h.label,
            UiStyle {
                foreground: Some(crate::native_style::secondary().into()),
                typography: Some(Typography::Caption),
                ..Default::default()
            },
        );
    }
    for item in items {
        let Some(row) = handle.rows.row(world, item.id) else {
            continue;
        };
        world.insert(
            row.root,
            Padding {
                left: 4.,
                right: 4.,
                top: 1.,
                bottom: 1.,
            },
        );
        world.insert(
            row.content,
            Padding {
                left: 6.,
                right: 6.,
                top: 0.,
                bottom: 0.,
            },
        );
        // Rows touch, so the painted gridlines fall exactly between them;
        // the row keeps its sides for the focus outline.
        world.insert(
            row.root,
            Padding {
                left: 4.,
                right: 4.,
                top: 0.,
                bottom: 0.,
            },
        );
        for (cell, column) in children_of(world, row.content).into_iter().zip(columns) {
            world.insert(
                cell,
                Padding {
                    left: 5.,
                    right: 5.,
                    top: 5.,
                    bottom: 5.,
                },
            );
            let (id, at) = (item.id.0, column_index(column.id.0));
            crate::menus::attach(world, cell, move |w| cell_menu(w, id, at));
        }
    }
}

/// The fill a result row last took, so unchanged rows are left alone.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowFill(Option<rndr_ui::Token>);
impl Component for RowFill {}

/// Result rows are clear at rest so the gridlines beneath show; hover,
/// press and selection keep their usual fills, as in Artifacts' list.
fn row_fills(world: &mut World, table: rndr_ui::data::TableHandle) {
    use rndr_ui::Token;
    let Some((_, rows)) = world.resource::<State>().and_then(|s| s.data.as_ref()) else {
        return;
    };
    let ids: Vec<u64> = rows.iter().map(|(id, _)| *id).collect();
    let selected = table.rows.selection(world);
    let hover = world
        .resource::<Input>()
        .and_then(|i| hit_test(world, i.pointer.position[0], i.pointer.position[1]));
    for id in ids {
        let item = rndr_ui::collections::ItemId(id);
        let Some(row) = table.rows.row(world, item) else {
            continue;
        };
        let fill = if interaction_pressed(world, row.root) {
            Some(Token::ControlPressed)
        } else if hover.is_some_and(|e| crate::surfaces::descendant(world, e, row.root)) {
            Some(Token::ControlHover)
        } else if selected.contains(&item) {
            Some(Token::Selected)
        } else {
            None
        };
        if world.get::<RowFill>(row.root) == Some(&RowFill(fill)) {
            continue;
        }
        world.insert(row.root, RowFill(fill));
        let face = children_of(world, row.root).first().copied();
        for e in [Some(row.root), face].into_iter().flatten() {
            match fill {
                Some(token) => crate::native_style::plane(world, e, token),
                None => crate::native_style::transparent_plane(world, e),
            }
        }
    }
}

/// The result column behind a grid column; `None` for row numbers.
fn column_index(id: u64) -> Option<usize> {
    (id != ROW_NUMBER).then(|| (id - COLUMN) as usize)
}

/// Right-click on a cell: that value, its row, the selection or everything.
fn cell_menu(world: &mut World, row: u64, column: Option<usize>) -> crate::menus::Menu {
    let selected = selection(world);
    let mac = Platform::host().primary_is_super();
    let (copy, with) = if mac {
        ("⌘C", "⇧⌘C")
    } else {
        ("Ctrl+C", "Ctrl+Shift+C")
    };
    let mut menu = crate::menus::Menu::default();
    if let Some(column) = column {
        menu = menu.item("Copy value", move |w| {
            copy_rows(w, Some(vec![row]), Some(column), false)
        });
    }
    menu = menu
        .item("Copy row", move |w| {
            copy_rows(w, Some(vec![row]), None, false)
        })
        .item("Copy row with headers", move |w| {
            copy_rows(w, Some(vec![row]), None, true)
        });
    if selected.len() > 1 {
        let (a, b) = (selected.clone(), selected);
        menu = menu
            .separator()
            .item(format!("Copy {} selected rows", a.len()), move |w| {
                copy_rows(w, Some(a), None, false)
            })
            .keys(copy.into())
            .item("Copy selection with headers", move |w| {
                copy_rows(w, Some(b), None, true)
            })
            .keys(with.into());
    }
    menu.separator()
        .item("Copy all", |w| copy_rows(w, None, None, false))
        .item("Copy all with headers", |w| copy_rows(w, None, None, true))
}

/// Selected rows in the order shown, else the focused one.
fn selection(world: &World) -> Vec<u64> {
    let Some(s) = world.resource::<State>() else {
        return vec![];
    };
    let (Some(table), Some((_, rows))) = (s.table, s.data.as_ref()) else {
        return vec![];
    };
    let mut chosen: std::collections::BTreeSet<u64> = table
        .rows
        .selection(world)
        .into_iter()
        .map(|i| i.0)
        .collect();
    if chosen.is_empty() {
        chosen.extend(table.rows.focused(world).map(|i| i.0));
    }
    rows.iter()
        .map(|(id, _)| *id)
        .filter(|id| chosen.contains(id))
        .collect()
}

/// One value as copied text: exact, unabridged, and kept to one line so
/// pasted rows stay a grid.
fn copy_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.replace(['\t', '\r', '\n'], " "),
        serde_json::Value::Null => "NULL".into(),
        v => v.to_string(),
    }
}
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Put `rows` (all when `None`) on the clipboard, in the order shown: tab
/// separated text for editors and an HTML table for spreadsheets.
fn copy_rows(world: &mut World, rows: Option<Vec<u64>>, column: Option<usize>, headers: bool) {
    let Some((names, data)) = world.resource::<State>().and_then(|s| s.data.clone()) else {
        return;
    };
    let picked: Vec<&Vec<serde_json::Value>> = data
        .iter()
        .filter(|(id, _)| rows.as_ref().is_none_or(|r| r.contains(id)))
        .map(|(_, values)| values)
        .collect();
    if picked.is_empty() {
        return;
    }
    let columns: Vec<usize> = match column {
        Some(c) => vec![c],
        None => (0..names.len()).collect(),
    };
    let mut lines: Vec<Vec<String>> = vec![];
    if headers {
        lines.push(columns.iter().map(|&c| names[c].clone()).collect());
    }
    for values in &picked {
        lines.push(
            columns
                .iter()
                .map(|&c| values.get(c).map(copy_text).unwrap_or_default())
                .collect(),
        );
    }
    let text = lines
        .iter()
        .map(|line| line.join("\t"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut html = String::from("<table>");
    for (i, line) in lines.iter().enumerate() {
        let tag = if headers && i == 0 { "th" } else { "td" };
        html.push_str("<tr>");
        for cell in line {
            html.push_str(&format!("<{tag}>{}</{tag}>", escape_html(cell)));
        }
        html.push_str("</tr>");
    }
    html.push_str("</table>");
    if world.resource::<Clipboard>().is_none() {
        world.insert_resource(Clipboard::default());
    }
    let clip = world.resource_mut::<Clipboard>().unwrap();
    clip.html_text = text.clone();
    clip.text = text;
    clip.html = html;
    clip.dirty = true;
}

/// Fit the grid to its pane, sort on header requests and run on Primary+Enter.
fn sync_results(world: &mut World) {
    let Some(s) = world.resource::<State>() else {
        return;
    };
    let (result, table, sash) = (s.result, s.table, s.split.sash);
    if let Some(change) = events::<rndr_ui::split::SplitSashChange>(world)
        .iter()
        .rev()
        .find(|c| c.sash == sash)
        .copied()
    {
        world.resource_mut::<State>().unwrap().split_ratio = change.ratio;
    }
    if let Some(table) = table {
        // Primary+C copies the selected rows while the grid has focus;
        // Shift adds the header line.
        let inside = world
            .resource::<Focus>()
            .and_then(|f| f.entity)
            .is_some_and(|e| crate::surfaces::descendant(world, e, table.root));
        let platform = Platform::host();
        let copy = world.resource::<Input>().and_then(|input| {
            input.keys.iter().find_map(|k| {
                (inside
                    && !k.released
                    && !k.repeat
                    && k.logical == LogicalKey::Character('c')
                    && k.modifiers.primary(platform))
                .then_some(k.modifiers.shift)
            })
        });
        if let Some(headers) = copy {
            let rows = selection(world);
            if !rows.is_empty() {
                copy_rows(world, Some(rows), None, headers);
            }
        }
        row_fills(world, table);
        for event in rndr_core::events::<rndr_ui::data::SortRequested>(world).to_vec() {
            if event.table != table.root {
                continue;
            }
            let s = world.resource_mut::<State>().unwrap();
            s.sort = Some(event.sort);
            if let Some((_, rows)) = s.data.as_mut() {
                sort_rows(rows, event.sort);
            }
            mount_table(world);
        }
        // A drag remounts the grid once, when the sash is let go.
        let dragging = world.resource::<Drag>().and_then(|d| d.entity) == Some(sash);
        if let Some(height) = world.get::<Rect>(result).map(|r| r.h)
            && height > 0.
            && !world.has::<Hidden>(result)
            && !dragging
        {
            // The table's header band takes 60pt of its declared height.
            let body = (height - 64.).clamp(80., 2000.);
            let s = world.resource_mut::<State>().unwrap();
            if (s.body_height - body).abs() > 0.5 {
                s.body_height = body;
                mount_table(world);
            }
        }
    }
    let run = crate::surfaces::effective(world) == crate::surfaces::SurfaceId::Data
        && world
            .resource::<KeymapFired>()
            .is_some_and(|k| k.actions.iter().any(|a| a == "data.run"));
    if run {
        action(world, &HostIntent::Command(BASE + 6));
    }
}

pub(crate) fn tick(world: &mut World) {
    highlight_sql(world);
    describe_next(world);
    sync_results(world);
    sync_controls(world);
}

/// Escape leaves the add form for the connection it was opened over, while
/// focus is in the form or the explorer head that opened it. Runs at the front
/// of input, before a focused field takes the key.
pub(crate) fn take_escape(world: &mut World) {
    let Some(s) = world.resource::<State>() else {
        return;
    };
    if !s.configuring || s.connection.is_none() {
        return;
    }
    let (landing, head) = (s.landing, s.head);
    let inside = world
        .resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| {
            crate::surfaces::descendant(world, e, landing)
                || crate::surfaces::descendant(world, e, head)
        });
    let escape = world.resource::<Input>().is_some_and(|i| {
        i.keys.iter().any(|k| {
            !k.released && !k.synthetic && k.logical == LogicalKey::Named(NamedKey::Escape)
        })
    });
    if !(inside && escape) {
        return;
    }
    if let Some(input) = world.resource_mut::<Input>() {
        input
            .keys
            .retain(|k| k.logical != LogicalKey::Named(NamedKey::Escape));
        input.key = None;
    }
    action(world, &HostIntent::Command(BASE + CANCEL_FORM));
}

/// One-point gridlines at the laid-out row and column edges of the visible
/// result grid, header included.
struct GridPainter;
impl rndr_paint::CanvasPainter for GridPainter {
    fn paint(&self, world: &World, canvas: &mut rndr_paint::Canvas) {
        let Some(s) = world.resource::<State>() else {
            return;
        };
        let (Some(table), Some((_, rows))) = (s.table, s.data.as_ref()) else {
            return;
        };
        let rect = |e: Entity| world.get::<Rect>(e).copied();
        let (Some(port), Some(body)) = (rect(table.root), rect(table.rows.root)) else {
            return;
        };
        let Some(header) = children_of(world, table.root)
            .first()
            .and_then(|e| rect(*e))
        else {
            return;
        };
        let line = crate::native_style::color(world, crate::native_style::stroke());
        let band = crate::native_style::color(world, rndr_ui::Token::Raised);
        let visible = |r: &Rect| r.y + r.h > body.y && r.y < body.y + body.h;
        let mut edges: Vec<f32> = vec![];
        let mut ys = vec![header.y + header.h];
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for (id, _) in rows {
            let Some(row) = table.rows.row(world, rndr_ui::collections::ItemId(*id)) else {
                continue;
            };
            let Some(r) = rect(row.root).filter(visible) else {
                continue;
            };
            ys.push(r.y + r.h);
            if edges.is_empty() {
                for cell in children_of(world, row.content) {
                    if let Some(c) = rect(cell) {
                        left = left.min(c.x);
                        right = right.max(c.x + c.w);
                        edges.push(c.x + c.w);
                    }
                }
            }
        }
        if edges.is_empty() {
            return;
        }
        edges.pop();
        let bottom = ys
            .iter()
            .copied()
            .fold(f32::MIN, f32::max)
            .min(body.y + body.h);
        let clip = Rect {
            x: port.x,
            y: header.y,
            w: port.w,
            h: (body.y + body.h - header.y).max(0.),
        };
        let bar =
            |x: f32, y: f32, w: f32, h: f32| rndr_paint::Path::round_rect(Rect { x, y, w, h }, 0.);
        canvas.push_layer(rndr_paint::SceneLayer::scissor(clip));
        canvas.fill(
            bar(left, header.y, right - left, header.h),
            band,
            rndr_paint::FillRule::NonZero,
        );
        for y in ys {
            canvas.fill(
                bar(left, y - 1., right - left, 1.),
                line,
                rndr_paint::FillRule::NonZero,
            );
        }
        for x in edges {
            canvas.fill(
                bar(x - 1., header.y, 1., bottom - header.y),
                line,
                rndr_paint::FillRule::NonZero,
            );
        }
        canvas.pop_layer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_database_preserves_each_query_document() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let sqlite = DataConnection {
            id: "fixture".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        };
        let sql_server = DataConnection {
            id: "server".into(),
            label: "Reporting".into(),
            dialect: DataDialect::SqlServer,
        };
        let postgres = DataConnection {
            id: "postgres".into(),
            label: "Analytics".into(),
            dialect: DataDialect::Postgresql,
        };
        apply(w, Update::Registered(Ok(sqlite.clone())));
        set_sql(w, "SELECT 'sqlite draft'");
        let sqlite_document = w.resource::<State>().unwrap().document;
        let trust = w.resource::<State>().unwrap().trust_server_certificate;
        assert!(!trust.checked(w).unwrap());
        trust.set_checked(w, true).unwrap();
        apply(
            w,
            Update::Registered(Err("SQL Server TLS handshake failed".into())),
        );
        assert!(trust.checked(w).unwrap());
        apply(w, Update::Registered(Ok(sql_server.clone())));
        assert!(!trust.checked(w).unwrap());
        assert_eq!(sql_text(w), "SELECT 1 AS value");
        set_sql(w, "SELECT TOP (1) * FROM [sales].[orders]");
        let server_document = w.resource::<State>().unwrap().document;
        assert_ne!(sqlite_document, server_document);
        assert!(select_connection(w, Some(sqlite)));
        assert_eq!(sql_text(w), "SELECT 'sqlite draft'");
        assert!(select_connection(w, Some(sql_server.clone())));
        assert_eq!(query_text(w), "SELECT TOP (1) * FROM [sales].[orders]");
        apply(w, Update::Registered(Ok(postgres.clone())));
        set_sql(w, "SELECT * FROM sales.orders LIMIT 1");
        assert!(select_connection(w, Some(sql_server)));
        assert_eq!(query_text(w), "SELECT TOP (1) * FROM [sales].[orders]");
        assert!(select_connection(w, Some(postgres)));
        assert_eq!(query_text(w), "SELECT * FROM sales.orders LIMIT 1");
        assert_eq!(w.resource::<State>().unwrap().connections.len(), 3);
    }

    #[test]
    fn sorting_orders_numbers_by_value_and_keeps_null_last() {
        use rndr_ui::data::{ColumnId, SortDirection, SortState};
        let mut rows: Vec<Row> = [
            serde_json::json!(10),
            serde_json::Value::Null,
            serde_json::json!(9),
            serde_json::json!(100),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, v)| (i as u64 + 1, vec![v]))
        .collect();
        let order = |rows: &[Row]| -> Vec<u64> { rows.iter().map(|(id, _)| *id).collect() };
        for (direction, expected) in [
            (SortDirection::Ascending, [3, 1, 4, 2]),
            (SortDirection::Descending, [4, 1, 3, 2]),
        ] {
            sort_rows(
                &mut rows,
                SortState {
                    column: ColumnId(COLUMN),
                    direction,
                },
            );
            assert_eq!(order(&rows), expected);
        }
    }

    #[test]
    fn results_mount_as_a_bounded_table_and_state_drives_the_toolbar() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        let (landing, workbench) = (s.landing, s.workbench);
        assert!(w.has::<Hidden>(workbench) && !w.has::<Hidden>(landing));
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        s.active = Some("r".into());
        s.dirty = true;
        let columns = (0..40).map(|i| format!("c{i}")).collect();
        apply(
            w,
            Update::Result {
                id: "r".into(),
                objects: false,
                value: Ok(DataResult {
                    columns,
                    rows: vec![vec![serde_json::json!(1); 40]],
                    truncated: false,
                    elapsed_ms: 2,
                }),
            },
        );
        for _ in 0..3 {
            app.update();
        }
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert!(!w.has::<Hidden>(s.workbench) && w.has::<Hidden>(s.landing));
        assert!(s.table.is_some(), "result did not mount as a table");
        assert_eq!(s.data.as_ref().unwrap().0.len(), MAX_COLUMNS);
        assert_eq!(
            edit_value(w, s.status),
            format!("1 row · 2 ms · first {MAX_COLUMNS} columns")
        );
        // Idle with nothing picked: Cancel, Preview and Columns step aside.
        for name in ["Cancel", "Preview", "Columns"] {
            assert!(w.has::<Hidden>(find(w, s.toolbar, name)), "{name} shown");
        }
        assert!(!w.has::<Hidden>(find(w, s.toolbar, "Run SQL")));
    }

    fn frame(app: &mut App) {
        rndr_paint::frame(app);
        let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
        p.pressed = false;
        p.released = false;
        p.press_at = None;
    }

    fn click(app: &mut App, entity: Entity) {
        let r = *app.world().get::<Rect>(entity).expect("laid out");
        let at = [r.x + r.w / 2., r.y + r.h / 2.];
        let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
        p.position = at;
        p.press_at = Some(at);
        p.button = PointerButton::Left;
        p.down = true;
        p.pressed = true;
        frame(app);
        let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
        p.down = false;
        p.released = true;
        frame(app);
    }

    #[test]
    fn header_click_sorts_renumbers_and_copy_follows_the_grid() {
        use rndr_ui::{collections::ItemId, data::ColumnId};
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        s.active = Some("r".into());
        apply(
            w,
            Update::Result {
                id: "r".into(),
                objects: false,
                value: Ok(DataResult {
                    columns: vec!["id".into(), "name".into()],
                    rows: vec![
                        vec![serde_json::json!(3), serde_json::json!("c")],
                        vec![serde_json::json!(1), serde_json::json!("a\tb")],
                        vec![serde_json::json!(2), serde_json::Value::Null],
                    ],
                    truncated: false,
                    elapsed_ms: 1,
                }),
            },
        );
        for _ in 0..3 {
            frame(&mut app);
        }
        let table = app.world().resource::<State>().unwrap().table.unwrap();
        let header = table.header(app.world(), ColumnId(COLUMN)).unwrap();
        click(&mut app, header);
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert_eq!(s.sort.map(|s| s.column), Some(ColumnId(COLUMN)));
        let order: Vec<u64> = s
            .data
            .as_ref()
            .unwrap()
            .1
            .iter()
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(order, [2, 3, 1], "rows did not sort by id");
        // Row numbers count displayed rows: the original second row is now first.
        let first = table.cell(w, ItemId(2), ColumnId(ROW_NUMBER)).unwrap();
        assert_eq!(edit_value(w, children_of(w, first.content)[0]), "1");
        let world = app.world_mut();
        copy_rows(world, None, None, true);
        assert_eq!(
            world.resource::<Clipboard>().unwrap().text,
            "id\tname\n1\ta b\n2\tNULL\n3\tc"
        );
        copy_rows(world, Some(vec![2]), Some(1), false);
        let clip = world.resource::<Clipboard>().unwrap();
        assert_eq!(clip.text, "a b");
        assert_eq!(clip.html, "<table><tr><td>a b</td></tr></table>");
        // Clicking a row selects it and gives it the selection fill;
        // Primary+C then copies it, Shift adding the header line.
        let row = table.rows.row(world, ItemId(3)).unwrap().root;
        click(&mut app, row);
        let w = app.world();
        assert_eq!(selection(w), [3]);
        assert_eq!(
            w.get::<RowFill>(table.rows.row(w, ItemId(1)).unwrap().root),
            Some(&RowFill(None))
        );
        let mac = Platform::host().primary_is_super();
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.keys = vec![KeyEvent::character(
            'c',
            Modifiers {
                ctrl: !mac,
                super_key: mac,
                shift: true,
                ..Modifiers::default()
            },
        )];
        frame(&mut app);
        let world = app.world_mut();
        assert_eq!(
            world.resource::<Clipboard>().unwrap().text,
            "id\tname\n2\tNULL"
        );
    }

    #[test]
    fn primary_enter_in_the_sql_editor_runs_instead_of_breaking_the_line() {
        use rndr_core::editing::SourceSelection;
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        s.dirty = true;
        frame(&mut app);
        let editor = app.world().resource::<State>().unwrap().sql;
        click(&mut app, editor);
        assert_eq!(
            app.world().resource::<Focus>().unwrap().entity,
            Some(editor)
        );
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert!(w.get::<Spans>(s.sql).is_some_and(|s| !s.runs.is_empty()));
        let mac = Platform::host().primary_is_super();
        app.world_mut().resource_mut::<Input>().unwrap().keys = vec![KeyEvent::named(
            NamedKey::Enter,
            Modifiers {
                ctrl: !mac,
                super_key: mac,
                ..Modifiers::default()
            },
        )];
        frame(&mut app);
        let w = app.world();
        assert_eq!(
            sql_text(w),
            "SELECT * FROM signups",
            "Enter reached the editor"
        );
        let s = w.resource::<State>().unwrap();
        assert!(s.pending, "Primary+Enter did not start a run");
        assert_eq!(edit_value(w, s.status), "Working…");
        // With a selection, Run takes only the selected statement.
        let w = app.world_mut();
        set_sql(w, "SELECT 1;\nSELECT 2;");
        let document = w.resource::<State>().unwrap().document;
        let session = w
            .resource_mut::<SourceDocuments>()
            .unwrap()
            .get_mut(document);
        let session = session.unwrap();
        session
            .set_selection(SourceSelection {
                anchor: 19,
                head: 10,
            })
            .unwrap();
        assert_eq!(query_text(w), "SELECT 2;");
        let session = w
            .resource_mut::<SourceDocuments>()
            .unwrap()
            .get_mut(document);
        let session = session.unwrap();
        session
            .set_selection(SourceSelection { anchor: 3, head: 3 })
            .unwrap();
        assert_eq!(query_text(w), "SELECT 1;\nSELECT 2;");
    }

    #[test]
    fn the_add_form_names_fields_for_its_dialect_and_escape_returns_to_the_connection() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        (s.pending, s.active) = (false, None);
        // Cancel does nothing until the form is open over a connection.
        action(w, &HostIntent::Command(BASE + CANCEL_FORM));
        assert!(!w.resource::<State>().unwrap().configuring);
        action(w, &HostIntent::Command(BASE + 14));
        assert!(w.resource::<State>().unwrap().configuring);
        let name = |w: &World| {
            let s = w.resource::<State>().unwrap();
            let label = w
                .get::<Label>(s.server_username_label)
                .unwrap()
                .text
                .clone();
            let hint = w.get::<Placeholder>(s.server_port).unwrap().text.clone();
            (label, hint, edit_value(w, s.server_port))
        };
        action(w, &HostIntent::Command(BASE + 24));
        assert_eq!(name(w), ("Username".into(), "5432".into(), "5432".into()));
        action(w, &HostIntent::Command(BASE + 23));
        assert_eq!(name(w), ("SQL login".into(), "1433".into(), "1433".into()));
        // Escape, with focus in the form, leaves it for the connection.
        frame(&mut app);
        let field = app.world().resource::<State>().unwrap().server_host;
        click(&mut app, field);
        assert_eq!(app.world().resource::<Focus>().unwrap().entity, Some(field));
        app.world_mut().resource_mut::<Input>().unwrap().keys =
            vec![KeyEvent::named(NamedKey::Escape, Modifiers::default())];
        frame(&mut app);
        let s = app.world().resource::<State>().unwrap();
        assert!(!s.configuring, "Escape did not close the add form");
        assert!(app.world().has::<Hidden>(s.landing));
    }

    #[test]
    fn bot_access_follows_the_grant_and_goes_with_its_connection() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "app.sqlite".into(),
            dialect: DataDialect::Sqlite,
        });
        s.connections = vec![s.connection.clone().unwrap()];
        (s.pending, s.active) = (false, None);
        // Nothing to take away until this view has granted access.
        set_bot_access(w, None);
        assert!(!w.resource::<State>().unwrap().pending);
        let bot = medousa_types::BotId::parse(format!("bot_{}", "a".repeat(32))).unwrap();
        set_bot_access(w, Some(bot.clone()));
        assert!(w.resource::<State>().unwrap().pending);
        let grant = DataAgentGrant {
            connection_id: "f".into(),
            bot_id: bot.clone(),
            query: true,
            result_context: true,
        };
        apply(
            w,
            Update::Grant {
                grant: grant.clone(),
                value: Ok(DataChanged { changed: true }),
            },
        );
        let s = w.resource::<State>().unwrap();
        assert!(!s.pending);
        assert_eq!(s.granted.as_ref().map(|g| g.bot_id.clone()), Some(bot));
        assert!(edit_value(w, s.status).contains("read-only queries"));
        // A fresh list reports the daemon's grant, so a restarted view
        // still knows which Bot has access.
        w.resource_mut::<State>().unwrap().granted = None;
        apply(
            w,
            Update::Connections(Ok(DataConnections {
                connections: vec![DataConnection {
                    id: "f".into(),
                    label: "app.sqlite".into(),
                    dialect: DataDialect::Sqlite,
                }],
                agent_grant: Some(grant.clone()),
            })),
        );
        assert_eq!(w.resource::<State>().unwrap().granted, Some(grant));
        // Removing the connection removes the grant this view knew of.
        apply(
            w,
            Update::Revoked("f".into(), Ok(DataChanged { changed: true })),
        );
        assert!(w.resource::<State>().unwrap().granted.is_none());
    }

    #[test]
    fn picking_a_table_opens_its_columns_and_picking_it_again_folds_them() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        s.objects = vec![("signups".into(), "table".into())];
        // Opening Data lists connections; that request is not under test.
        (s.pending, s.active) = (false, None);
        redraw_explorer(w);
        action(w, &HostIntent::Command(SELECT));
        let s = w.resource::<State>().unwrap();
        assert!(s.expanded.contains("signups"));
        let preview = s.active.clone().expect("picking previews");
        assert!(s.describing.is_none(), "lookup waits for the free slot");
        // The preview finishes; the next tick looks the columns up.
        apply(
            w,
            Update::Result {
                id: preview,
                objects: false,
                value: Ok(DataResult {
                    columns: vec!["id".into()],
                    rows: vec![vec![serde_json::json!(1)]],
                    truncated: false,
                    elapsed_ms: 1,
                }),
            },
        );
        frame(&mut app);
        let w = app.world_mut();
        let s = w.resource::<State>().unwrap();
        let (run, object) = s.describing.clone().expect("columns lookup");
        assert_eq!(object, "signups");
        let status = edit_value(w, s.status);
        apply(
            w,
            Update::Result {
                id: run,
                objects: false,
                value: Ok(DataResult {
                    columns: vec!["name".into(), "declared_type".into()],
                    rows: vec![
                        vec![serde_json::json!("id"), serde_json::json!("INTEGER")],
                        vec![serde_json::json!("v"), serde_json::Value::Null],
                    ],
                    truncated: false,
                    elapsed_ms: 1,
                }),
            },
        );
        let s = w.resource::<State>().unwrap();
        // The grid and status still show the preview, not the lookup.
        assert_eq!(edit_value(w, s.status), status);
        assert_eq!(
            s.data.as_ref().map(|d| d.0.clone()),
            Some(vec!["id".into()])
        );
        let explorer = s.explorer;
        let mut texts = vec![];
        let mut stack = vec![explorer];
        while let Some(e) = stack.pop() {
            if let Some(label) = w.get::<Label>(e) {
                texts.push(label.text.to_string());
            }
            stack.extend(children_of(w, e));
        }
        for want in ["id", "integer", "v", "any"] {
            assert!(texts.iter().any(|t| t == want), "no {want} in {texts:?}");
        }
        // Picking it again folds it and forgets the lookup.
        action(w, &HostIntent::Command(SELECT));
        let s = w.resource::<State>().unwrap();
        assert!(!s.expanded.contains("signups") && s.described.is_empty());
        assert!(s.active.is_none(), "folding does not preview");
    }

    #[test]
    fn exports_keep_every_column_full_values_and_types() {
        let columns = ["id", "note", "score", "extra"].map(String::from).to_vec();
        let long = "x".repeat(150);
        let rows: Vec<Row> = vec![
            (
                2,
                vec![
                    serde_json::json!(2),
                    serde_json::json!("say \"hi\", then\nleave"),
                    serde_json::Value::Null,
                    serde_json::json!(long),
                ],
            ),
            (
                1,
                vec![
                    serde_json::json!(1),
                    serde_json::json!("plain"),
                    serde_json::json!(1.5),
                ],
            ),
        ];
        assert_eq!(
            csv_text(&columns, &rows),
            format!(
                "id,note,score,extra\r\n2,\"say \"\"hi\"\", then\nleave\",,{long}\r\n1,plain,1.5,\r\n"
            )
        );
        let json: serde_json::Value = serde_json::from_str(&json_text(&columns, &rows)).unwrap();
        assert_eq!(json[0]["score"], serde_json::Value::Null);
        assert_eq!(json[0]["extra"], serde_json::json!(long));
        assert_eq!(json[1]["id"], serde_json::json!(1));
        assert_eq!(json[1]["score"], serde_json::json!(1.5));
    }

    #[test]
    fn a_failed_run_opens_messages_and_the_next_result_returns_to_the_grid() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        (s.pending, s.active) = (false, None);
        set_sql(w, "SELECT nope");
        action(w, &HostIntent::Command(BASE + 6));
        let s = w.resource::<State>().unwrap();
        let run = s.active.clone().expect("run started");
        assert_eq!(s.log.len(), 1);
        assert!(s.log[0].outcome.is_none() && s.log[0].what == "SELECT nope");
        let message = "SQLite rejected the statement or exceeded a SQLite limit";
        apply(
            w,
            Update::Result {
                id: run,
                objects: false,
                value: Err(message.into()),
            },
        );
        frame(&mut app);
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert!(s.showing_messages, "a failure did not open Messages");
        assert!(w.has::<Hidden>(s.result) && !w.has::<Hidden>(s.messages));
        assert_eq!(s.log[0].outcome, Some(Err(message.into())));
        let export = s.export.unwrap();
        assert!(w.has::<Hidden>(export), "Export shown without results");
        let w = app.world_mut();
        set_sql(w, "SELECT 1 AS one");
        action(w, &HostIntent::Command(BASE + 6));
        let run = w.resource::<State>().unwrap().active.clone().unwrap();
        apply(
            w,
            Update::Result {
                id: run,
                objects: false,
                value: Ok(DataResult {
                    columns: vec!["one".into()],
                    rows: vec![vec![serde_json::json!(1)]],
                    truncated: false,
                    elapsed_ms: 1,
                }),
            },
        );
        frame(&mut app);
        let w = app.world();
        let s = w.resource::<State>().unwrap();
        assert!(!s.showing_messages && !w.has::<Hidden>(s.result));
        assert_eq!(s.log.len(), 2);
        assert_eq!(s.log[1].outcome, Some(Ok("1 row · 1 ms".into())));
        assert!(!w.has::<Hidden>(export), "Export hidden with results");
        assert_eq!(s.source, "results");
        click(&mut app, export);
        let w = app.world();
        assert_eq!(
            crate::menus::tests::labels(w),
            ["Save as CSV…", "Save as JSON…"]
        );
        assert!(crate::menus::tests::fits(w));
        // The Messages tab can be picked by hand, too.
        let w = app.world_mut();
        action(w, &HostIntent::Command(TAB + 1));
        assert!(w.resource::<State>().unwrap().showing_messages);
    }

    #[test]
    fn the_sash_shares_height_between_editor_and_results() {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1280., 860.));
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "f".into(),
            label: "Fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        (s.pending, s.active) = (false, Some("r".into()));
        s.dirty = true;
        apply(
            w,
            Update::Result {
                id: "r".into(),
                objects: false,
                value: Ok(DataResult {
                    columns: vec!["n".into()],
                    rows: (0..40).map(|i| vec![serde_json::json!(i)]).collect(),
                    truncated: false,
                    elapsed_ms: 1,
                }),
            },
        );
        for _ in 0..3 {
            frame(&mut app);
        }
        let height = |app: &App, e| app.world().get::<Rect>(e).unwrap().h;
        let s = app.world().resource::<State>().unwrap();
        let (split, body) = (s.split, s.body_height);
        let editor = height(&app, split.leading);
        assert!(
            (s.split_ratio - SPLIT_DEFAULT).abs() < 0.02,
            "ratio {}",
            s.split_ratio
        );
        // Arrow keys move a focused sash, as a drag does.
        app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(split.sash);
        for _ in 0..2 {
            app.world_mut().resource_mut::<Input>().unwrap().keys =
                vec![KeyEvent::named(NamedKey::ArrowDown, Modifiers::default())];
            frame(&mut app);
        }
        frame(&mut app);
        let s = app.world().resource::<State>().unwrap();
        assert!(
            s.split_ratio > SPLIT_DEFAULT + 0.05,
            "ratio {}",
            s.split_ratio
        );
        assert!(height(&app, split.leading) > editor + 40.);
        assert!(
            s.body_height < body - 40.,
            "grid kept {} of {body}",
            s.body_height
        );
    }

    fn find(w: &World, parent: Entity, name: &str) -> Entity {
        children_of(w, parent)
            .into_iter()
            .find(|e| w.get::<Semantics>(*e).and_then(|s| s.name.as_deref()) == Some(name))
            .unwrap_or_else(|| panic!("no {name}"))
    }
}

#[cfg(test)]
#[path = "data_headless_test.rs"]
mod headless_test;

#[cfg(test)]
mod visual {
    use super::*;

    /// Data Workbench with a connection, schema, a selected table and a result.
    fn populated(app: &mut App) {
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        app.update();
        let w = app.world_mut();
        let s = w.resource_mut::<State>().unwrap();
        s.connection = Some(DataConnection {
            id: "fixture".into(),
            label: "Signups fixture".into(),
            dialect: DataDialect::Sqlite,
        });
        s.objects = vec![
            ("accounts".into(), "table".into()),
            ("events".into(), "table".into()),
            ("signups".into(), "table".into()),
            ("weekly_signups".into(), "view".into()),
        ];
        s.selected = Some(2);
        s.active = Some("run".into());
        let entry = |run: &str, at: &str, what: &str, outcome: Result<&str, &str>| Message {
            run: run.into(),
            at: at.into(),
            what: what.into(),
            outcome: Some(outcome.map(Into::into).map_err(Into::into)),
        };
        s.log = vec![
            entry(
                "a",
                "09:41:02",
                "SELECT source, count(*) FROM signups GROUP BY source",
                Ok("3 rows · 2 ms"),
            ),
            entry(
                "b",
                "09:41:37",
                "SELECT * FROM signup",
                Err("SQLite rejected the statement or exceeded a SQLite limit"),
            ),
            entry("run", "09:42:10", "Preview signups", Ok("24 rows · 3 ms")),
        ];
        s.expanded.insert("signups".into());
        s.described.insert(
            "signups".into(),
            Ok([
                ("id", "INTEGER"),
                ("email", "TEXT"),
                ("source", "TEXT"),
                ("created_at", "TEXT"),
                ("score", "INTEGER"),
            ]
            .map(|(n, t)| (n.into(), t.into()))
            .to_vec()),
        );
        redraw_explorer(w);
        let rows = (1..=24)
            .map(|i| {
                vec![
                    serde_json::json!(i),
                    serde_json::json!(format!("user{i}@example.com")),
                    serde_json::json!(["web", "ios", "referral"][i % 3]),
                    serde_json::json!(format!("2026-11-{:02} 09:{:02}:00", i, i * 2)),
                    if i % 5 == 0 {
                        serde_json::Value::Null
                    } else {
                        serde_json::json!(i * 7 % 40)
                    },
                ]
            })
            .collect();
        apply(
            w,
            Update::Result {
                id: "run".into(),
                objects: false,
                value: Ok(DataResult {
                    columns: ["id", "email", "source", "created_at", "score"]
                        .map(String::from)
                        .to_vec(),
                    rows,
                    truncated: false,
                    elapsed_ms: 3,
                }),
            },
        );
    }

    /// Let resting chrome, such as the editor's idle scrollbar, finish fading.
    fn settle(app: &mut App) {
        for _ in 0..3 {
            app.update();
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
        app.update();
    }

    #[test]
    #[ignore = "Data Workbench GPU acceptance"]
    fn data_workbench_visual_acceptance() {
        for (dark, wide, suffix) in [
            (true, true, "dark-wide"),
            (false, true, "light-wide"),
            (true, false, "dark-narrow"),
        ] {
            let mut app = crate::ui::app();
            populated(&mut app);
            settle(&mut app);
            let (w, h) = if wide { (1280, 860) } else { (900, 700) };
            crate::ui::visual_tests::render_sized_as(
                &mut app,
                &format!("native-data-{suffix}"),
                w,
                h,
                dark,
            );
        }
        let mut app = crate::ui::app();
        populated(&mut app);
        let w = app.world_mut();
        redraw_messages(w);
        show_messages(w, true);
        crate::ui::visual_tests::render_sized_as(&mut app, "native-data-messages", 1280, 860, true);
        let export = app.world().resource::<State>().unwrap().export.unwrap();
        let at = crate::menus::tests::middle(app.world(), export);
        let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
        (p.position, p.press_at, p.button) = (at, Some(at), PointerButton::Left);
        (p.down, p.pressed) = (true, true);
        app.update();
        let p = &mut app.world_mut().resource_mut::<Input>().unwrap().pointer;
        (p.down, p.pressed, p.released, p.press_at) = (false, false, true, None);
        app.update();
        app.world_mut()
            .resource_mut::<Input>()
            .unwrap()
            .pointer
            .released = false;
        std::thread::sleep(std::time::Duration::from_millis(400));
        crate::ui::visual_tests::render_sized_as(&mut app, "native-data-export", 1280, 860, true);
        let mut app = crate::ui::app();
        app.update();
        crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Data);
        crate::ui::visual_tests::render_sized_as(&mut app, "native-data-empty", 1280, 860, true);
        let mut app = crate::ui::app();
        populated(&mut app);
        settle(&mut app);
        open_connection_menu(app.world_mut());
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(400));
        crate::ui::visual_tests::render_sized_as(
            &mut app,
            "native-data-connection-menu",
            1280,
            860,
            true,
        );
        // The add form over an open connection: PostgreSQL wording, and a
        // Cancel back to the connection.
        let mut app = crate::ui::app();
        populated(&mut app);
        let w = app.world_mut();
        action(w, &HostIntent::Command(BASE + 14));
        action(w, &HostIntent::Command(BASE + 24));
        settle(&mut app);
        crate::ui::visual_tests::render_sized_as(
            &mut app,
            "native-data-form-postgres",
            1280,
            860,
            true,
        );
    }
}
