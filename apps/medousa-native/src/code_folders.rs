//! Plain-folder commands use the Code view's existing workshop-bound queue.
use super::*;
use medousa_types::folders::*;
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(super) struct State {
    pub origin: Option<Origin>,
    pub current: HashMap<Origin, String>,
    pub close: Option<Key>,
    roots: Vec<FolderRoot>,
    trees: HashMap<(String, String), FolderTreeResponse>,
    expanded: HashSet<(String, String)>,
    browser: Option<Browser>,
    save_as: Option<SaveAs>,
    creating: HashSet<Key>,
    untitled: u64,
    notice: String,
    watched: HashSet<String>,
    invalidated: HashSet<Key>,
    watch_due: HashMap<String, Instant>,
    watch_wake: Option<(Instant, TimerHandle)>,
    compare: Option<Key>,
}
#[derive(Default)]
struct Browser {
    path: String,
    listing: Option<FolderBrowseResponse>,
    field: Option<Entity>,
}
struct SaveAs {
    key: Key,
    root: Option<String>,
    path: String,
    field: Option<Entity>,
}
#[derive(Clone, Debug)]
pub(super) enum Request {
    List,
    Browse(String),
    PickLocal,
    Register(String),
    Tree(String, String),
    Read(Key),
    Watch(String),
    Write(Key, String, String),
    Create {
        draft: Key,
        target: Key,
        text: String,
    },
}
impl Request {
    pub fn tag(&self) -> String {
        match self {
            Self::List => "plain:list".into(),
            Self::Browse(_) => "plain:browse".into(),
            Self::PickLocal | Self::Register(_) => "plain:register".into(),
            Self::Tree(root, path) => format!("plain:tree:{root:?}:{path:?}"),
            Self::Watch(id) => format!("plain:stream:{id:?}"),
            Self::Read(key) => file_tag("load", key),
            Self::Write(key, ..) | Self::Create { draft: key, .. } => file_tag("save", key),
        }
    }
}
#[derive(Clone)]
pub(super) enum Action {
    OpenFolder,
    Select(String),
    BrowseField,
    BrowseTo(String),
    Register(String),
    CloseBrowser,
    Expand(String, String),
    Open(Key),
    New,
    Destination(String),
    Create,
    CancelSaveAs,
    CancelClose,
    Discard(Key),
    Reload(Key),
    Compare(Key),
}

fn folder_id(key: &Key) -> Result<&str, medousa_sdk::SdkError> {
    if let Origin::Folder(id) = &key.0 {
        Ok(id)
    } else {
        Err(medousa_sdk::SdkError::Compatibility(
            "Not a plain folder document".into(),
        ))
    }
}
fn route(op: ops::Operation, id: &str) -> String {
    op.path.replace("{id}", &urlencoding::encode(id))
}

pub(super) async fn execute(
    client: &MedousaClient,
    request: &Request,
) -> Result<Value, medousa_sdk::SdkError> {
    let http = client.http();
    match request {
        Request::List => http.get(ops::FOLDERS_GET.path).await,
        Request::Browse(path) => {
            http.get_query(ops::FOLDERS_BROWSE_GET.path, &[("path", path.clone())])
                .await
        }
        Request::PickLocal | Request::Register(_) => {
            let path = match request {
                Request::Register(path) => path.clone(),
                _ => {
                    let Some(handle) = rfd::AsyncFileDialog::new()
                        .set_title("Open Folder")
                        .pick_folder()
                        .await
                    else {
                        return Ok(Value::Null);
                    };
                    handle
                        .path()
                        .to_str()
                        .ok_or_else(|| {
                            medousa_sdk::SdkError::Compatibility("Folder path is not UTF-8".into())
                        })?
                        .into()
                }
            };
            http.post(
                ops::FOLDERS_POST.path,
                &FolderRegisterRequest { path, label: None },
            )
            .await
        }
        Request::Tree(id, path) => {
            http.get_query(
                &route(ops::FOLDERS_BY_ID_TREE_GET, id),
                &[("path", path.clone()), ("depth", "1".into())],
            )
            .await
        }
        Request::Watch(id) => {
            use futures_util::StreamExt as _;
            use medousa_sdk::streaming::{SseLineStream, decode_sse_json};
            let path = route(ops::FOLDERS_BY_ID_STREAM_GET, id);
            let mut stream =
                SseLineStream::new(client.transport().stream_sse(client.base_url(), path));
            tokio::time::timeout(Duration::from_secs(24), async {
                while let Some(frame) = stream.next().await {
                    let batch: FolderChangeBatch = decode_sse_json(&frame?)?;
                    if batch.reset || !batch.changes.is_empty() {
                        return Ok(serde_json::to_value(batch)?);
                    }
                }
                Err(medousa_sdk::SdkError::Transport(
                    "Folder stream closed".into(),
                ))
            })
            .await
            .map_err(|_| medousa_sdk::SdkError::Transport("Folder stream timed out".into()))?
        }
        Request::Read(key) => {
            http.get_query(
                &route(ops::FOLDERS_BY_ID_FILE_GET, folder_id(key)?),
                &[("path", key.1.clone())],
            )
            .await
        }
        Request::Write(key, content, expected_digest) => {
            http.put(
                &route(ops::FOLDERS_BY_ID_FILE_PUT, folder_id(key)?),
                &FolderWriteRequest {
                    path: key.1.clone(),
                    content: content.clone(),
                    expected_digest: expected_digest.clone(),
                },
            )
            .await
        }
        Request::Create { target, text, .. } => {
            http.post(
                &route(ops::FOLDERS_BY_ID_FILE_POST, folder_id(target)?),
                &FolderCreateRequest {
                    path: target.1.clone(),
                    kind: FolderCreateKind::File,
                    content: Some(text.clone()),
                },
            )
            .await
        }
    }
}

fn send(c: &mut Code, request: Request) {
    c.enqueue(Operation::Plain(request));
}
fn pending(c: &Code, request: &Request) -> bool {
    c.pending.contains_key(&request.tag())
}
fn new_buffer(baseline: Source) -> Buffer {
    Buffer {
        content: baseline.content.clone(),
        baseline,
        remote: None,
        uncertain: false,
        error: String::new(),
    }
}
fn select_folder(w: &mut World, c: &mut Code, id: String) {
    c.selected = None;
    c.plain.watched.insert(id.clone());
    c.plain.origin = Some(Origin::Folder(id.clone()));
    c.explorer_picker = None;
    reset_explorer_query(w, c);
    clear_focus(w, c);
    if !c.plain.trees.contains_key(&(id.clone(), String::new())) {
        send(c, Request::Tree(id, String::new()));
    }
}
pub(super) fn open(w: &mut World, c: &mut Code, key: Key) {
    let Origin::Folder(id) = &key.0 else { return };
    if c.plain.creating.contains(&key) {
        return;
    }
    if c.origin().as_ref() != Some(&key.0) {
        select_folder(w, c, id.clone());
    }
    c.open_tab(&key);
    c.select_key(&key);
    clear_focus(w, c);
    if !c.buffers.contains_key(&key) {
        send(c, Request::Read(key));
    }
}

pub(super) fn closed(c: &mut Code, key: &Key) {
    c.plain.invalidated.remove(key);
    if c.plain.compare.as_ref() == Some(key) {
        c.plain.compare = None;
    }
    if c.plain
        .save_as
        .as_ref()
        .is_some_and(|form| &form.key == key)
    {
        c.plain.save_as = None;
    }
}

pub(super) fn save(c: &mut Code, key: Key) {
    if key.0 == Origin::Untitled {
        if c.plain.save_as.as_ref().is_none_or(|form| form.key != key) {
            let root = (c.plain.roots.len() == 1).then(|| c.plain.roots[0].id.clone());
            c.plain.save_as = Some(SaveAs {
                key,
                root,
                path: String::new(),
                field: None,
            });
            c.redraw = true;
        }
    } else if let Some(b) = c.buffers.get(&key).filter(|b| b.saveable()) {
        let request = Request::Write(key, b.content.clone(), b.baseline.digest.clone());
        send(c, request);
    }
}
fn parse<T: serde::de::DeserializeOwned>(result: Result<Value, String>) -> Result<T, String> {
    result.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}
fn source(result: Result<Value, String>) -> Result<Source, String> {
    match parse(result)? {
        FolderFileResponse::Text {
            content,
            digest,
            readonly,
            ..
        } if !digest.is_empty() => Ok(Source {
            content,
            digest,
            readonly,
        }),
        FolderFileResponse::Binary { binary: true } => {
            Err("Binary files cannot be edited in Code".into())
        }
        FolderFileResponse::TooLarge { too_large: true } => {
            Err("This file is too large for Code".into())
        }
        _ => Err("Invalid folder file response".into()),
    }
}
fn reconcile(b: &mut Buffer, incoming: Source) {
    if b.dirty() && b.content != incoming.content && b.baseline.digest != incoming.digest {
        b.remote = Some(incoming);
        b.error.clear();
    } else if b.dirty() && b.baseline.digest == incoming.digest {
        b.baseline.readonly = incoming.readonly;
        b.remote = None;
        b.uncertain = false;
        b.error.clear();
    } else {
        b.reconcile(incoming);
    }
}

pub(super) fn apply(w: &mut World, c: &mut Code, request: Request, result: Result<Value, String>) {
    match request {
        Request::List => match parse::<FolderRootsResponse>(result) {
            Ok(list) => c.plain.roots = list.roots,
            Err(e) => c.plain.notice = format!("Could not list folders: {e}"),
        },
        Request::Browse(_) => {
            if let Some(browser) = &mut c.plain.browser {
                match parse::<FolderBrowseResponse>(result) {
                    Ok(list) => {
                        browser.path = list.path.clone();
                        browser.listing = Some(list);
                    }
                    Err(e) => c.plain.notice = format!("Could not browse folders: {e}"),
                }
            }
        }
        Request::Register(_) | Request::PickLocal => {
            if result.as_ref().is_ok_and(Value::is_null) {
                return;
            }
            match parse::<FolderRoot>(result) {
                Ok(root) => {
                    c.plain.browser = None;
                    c.plain.roots.retain(|r| r.id != root.id);
                    select_folder(w, c, root.id.clone());
                    c.plain.roots.insert(0, root);
                    // A concurrent initial list may have been captured before registration.
                    c.pending.remove(&Request::List.tag());
                    send(c, Request::List);
                }
                Err(e) => c.plain.notice = format!("Could not open folder: {e}"),
            }
        }
        Request::Tree(id, path) => match parse(result) {
            Ok(tree) => {
                c.plain.trees.insert((id, path), tree);
            }
            Err(e) => c.plain.notice = format!("Could not load folder: {e}"),
        },
        Request::Watch(id) => {
            let batch = parse::<FolderChangeBatch>(result);
            let delay = if batch.is_ok() { 1 } else { 5 };
            c.plain
                .watch_due
                .insert(id.clone(), Instant::now() + Duration::from_secs(delay));
            let batch = batch.unwrap_or(FolderChangeBatch {
                reset: true,
                changes: Vec::new(),
            });
            let origin = Origin::Folder(id.clone());
            let affects = |path: &str, changed: &str| {
                path == changed
                    || path
                        .strip_prefix(changed)
                        .is_some_and(|rest| rest.starts_with('/'))
            };
            for key in c.open_tabs.iter().filter(|key| key.0 == origin) {
                if batch.reset
                    || batch.changes.iter().any(|change| {
                        affects(&key.1, &change.path)
                            || change
                                .from
                                .as_deref()
                                .is_some_and(|from| affects(&key.1, from))
                    })
                {
                    c.plain.invalidated.insert(key.clone());
                }
            }
            let refresh = c
                .plain
                .trees
                .keys()
                .filter(|(root, dir)| {
                    root == &id
                        && (batch.reset
                            || batch.changes.iter().any(|change| {
                                let parent = |path: &str| {
                                    path.rsplit_once('/')
                                        .map_or("".to_owned(), |(p, _)| p.to_owned())
                                };
                                parent(&change.path) == *dir
                                    || change
                                        .from
                                        .as_deref()
                                        .is_some_and(|from| parent(from) == *dir)
                            }))
                })
                .cloned()
                .collect::<Vec<_>>();
            for (root, dir) in refresh {
                send(c, Request::Tree(root, dir));
            }
        }
        Request::Read(key) => match source(result) {
            Ok(incoming) => {
                if let Some(b) = c.buffers.get_mut(&key) {
                    reconcile(b, incoming);
                } else {
                    c.buffers.insert(key.clone(), new_buffer(incoming));
                }
                ensure_view(w, c, &key);
            }
            Err(e) => {
                if let Some(b) = c.buffers.get_mut(&key) {
                    b.remote = None;
                    b.uncertain = true;
                    b.error = format!("Workshop copy unavailable: {e}. Draft unchanged.");
                } else {
                    c.plain.notice = format!("Read failed: {e}");
                }
            }
        },
        Request::Write(key, sent, _) => {
            if let Some(b) = c.buffers.get_mut(&key) {
                match parse::<FolderWriteResponse>(result) {
                    Ok(saved) if !saved.digest.is_empty() => {
                        b.saved(
                            &sent,
                            Source {
                                content: sent.clone(),
                                digest: saved.digest,
                                readonly: b.baseline.readonly,
                            },
                        );
                    }
                    outcome => {
                        let reason = outcome
                            .err()
                            .unwrap_or_else(|| "Missing save digest".into());
                        b.uncertain = true;
                        let conflict = reason.starts_with("http error: 409")
                            || reason.starts_with("http error: JSON request failed: 409");
                        b.error = if conflict {
                            c.plain.invalidated.insert(key.clone());
                            "File changed on disk. Checking latest; your draft is unchanged.".into()
                        } else {
                            format!(
                                "Save not confirmed: {reason}. Check latest before saving again."
                            )
                        };
                    }
                }
            }
        }
        Request::Create {
            draft,
            target,
            text,
        } => {
            c.plain.creating.remove(&target);
            match parse::<FolderPathResponse>(result) {
                Ok(receipt) if receipt.path == target.1 => {
                    let baseline = Source {
                        digest: format!("sha256:{:x}", Sha256::digest(text.as_bytes())),
                        content: text,
                        readonly: false,
                    };
                    if let Some(mut b) = c.buffers.remove(&draft) {
                        b.baseline = baseline;
                        c.buffers.insert(target.clone(), b);
                    }
                    if let Some(view) = c.views.remove(&draft) {
                        c.views.insert(target.clone(), view);
                    }
                    for key in &mut c.open_tabs {
                        if *key == draft {
                            *key = target.clone();
                        }
                    }
                    if c.find_open.remove(&draft) {
                        c.find_open.insert(target.clone());
                    }
                    if c.workspace_visible.remove(&draft) {
                        c.workspace_visible.insert(target.clone());
                    }
                    if c.key().as_ref() == Some(&draft) {
                        c.clear_key(&draft.0);
                        c.select_key(&target);
                    } else if c.plain.current.get(&draft.0) == Some(&draft.1) {
                        c.clear_key(&draft.0);
                    }
                    c.plain.save_as = None;
                    if let Origin::Folder(id) = &target.0 {
                        let parent = target.1.rsplit_once('/').map_or("", |(p, _)| p);
                        send(c, Request::Tree(id.clone(), parent.into()));
                    }
                    sync_view(w, c, &target);
                }
                outcome => {
                    let e = outcome
                        .err()
                        .unwrap_or_else(|| "File identity mismatch".into());
                    c.plain.notice = format!(
                        "Save As not confirmed: {e}. Draft retained; existing files are never replaced."
                    );
                }
            }
        }
    }
}

pub(super) fn tick(w: &mut World, c: &mut Code) {
    let now = Instant::now();
    let ready = c
        .plain
        .invalidated
        .iter()
        .filter(|key| !c.busy("save", key) && !c.busy("load", key))
        .take(4)
        .cloned()
        .collect::<Vec<_>>();
    for key in ready {
        c.plain.invalidated.remove(&key);
        send(c, Request::Read(key));
    }
    let mut roots = c
        .plain
        .watched
        .iter()
        .filter(|id| !pending(c, &Request::Watch((*id).clone())))
        .map(|id| {
            (
                c.plain.watch_due.get(id).copied().unwrap_or(now),
                id.clone(),
            )
        })
        .collect::<Vec<_>>();
    roots.sort_unstable();
    let in_flight = c
        .pending
        .keys()
        .filter(|tag| tag.starts_with("plain:stream:"))
        .count();
    let mut deadline = None;
    for (due, id) in roots.into_iter().take(4usize.saturating_sub(in_flight)) {
        if due <= now {
            send(c, Request::Watch(id));
        } else {
            deadline.get_or_insert(due);
        }
    }
    if c.plain.watch_wake.as_ref().map(|(at, _)| *at) != deadline {
        c.plain.watch_wake = deadline.map(|at| {
            (
                at,
                after(
                    w,
                    at.saturating_duration_since(now)
                        .max(Duration::from_millis(1)),
                    LeaseWake,
                ),
            )
        });
    }
}

pub(super) fn conflict(w: &mut World, parent: Entity, c: &mut Code, key: &Key, remote: &Source) {
    notice(w, parent, "Changed on disk · your draft is unchanged");
    let enabled = !c.busy("save", key) && !c.busy("load", key);
    button(
        w,
        parent,
        c,
        "Reload · discard draft",
        Action::Reload(key.clone()),
        enabled,
    );
    super::button(
        w,
        parent,
        c,
        "Keep mine",
        super::Action::Acknowledge,
        enabled && !remote.readonly,
    );
    let showing = c.plain.compare.as_ref() == Some(key);
    button(
        w,
        parent,
        c,
        if showing {
            "Close comparison"
        } else {
            "Compare"
        },
        Action::Compare(key.clone()),
        true,
    );
    if showing && let Some(buffer) = c.buffers.get(key) {
        let (value, truncated) = comparison(&remote.content, &buffer.content);
        if truncated {
            notice(
                w,
                parent,
                "Comparison preview limited to the first 160 lines or 32 KiB per side.",
            );
        }
        let region = w.spawn((Layout {
            width: Size::Fill,
            height: Size::Px(220.),
            ..Layout::column()
        },));
        set_parent(w, region, parent);
        let _ =
            crate::diff_presentation::mount(w, region, UiId(next()), "Disk → draft".into(), &value);
    }
}

fn comparison(disk: &str, draft: &str) -> (Value, bool) {
    fn side(text: &str) -> (Vec<&str>, bool) {
        let end = text.floor_char_boundary(text.len().min(32 * 1024));
        let mut lines = text[..end].split_inclusive('\n');
        let head = lines.by_ref().take(160).collect();
        (head, end < text.len() || lines.next().is_some())
    }
    let (old, old_cut) = side(disk);
    let (new, new_cut) = side(draft);
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut lines = Vec::new();
    for (i, line) in old[..prefix].iter().enumerate() {
        lines.push(json!({"kind":"context","content":line,"old_line":i+1,"new_line":i+1}));
    }
    for (i, line) in old[prefix..old.len() - suffix].iter().enumerate() {
        lines.push(json!({"kind":"deletion","content":line,"old_line":prefix+i+1}));
    }
    for (i, line) in new[prefix..new.len() - suffix].iter().enumerate() {
        lines.push(json!({"kind":"addition","content":line,"new_line":prefix+i+1}));
    }
    for i in 0..suffix {
        lines.push(json!({"kind":"context","content":old[old.len()-suffix+i],"old_line":old.len()-suffix+i+1,"new_line":new.len()-suffix+i+1}));
    }
    (
        json!({"hunks":[{"old_start":1,"old_count":old.len(),"new_start":1,"new_count":new.len(),"lines":lines}]}),
        old_cut || new_cut,
    )
}

fn button(w: &mut World, p: Entity, c: &mut Code, label: &str, action: Action, enabled: bool) {
    super::button(w, p, c, label, super::Action::Plain(action), enabled);
}
fn field(w: &mut World, p: Entity, name: &str, value: &str) -> Entity {
    let e = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(32.),
            ..Layout::row()
        },
        Label::new(value),
        Focusable,
        Prompt {
            submit_on_enter: false,
            ..Prompt::new()
        },
        Placeholder::new(name),
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    ));
    set_parent(w, e, p);
    e
}
pub(super) fn capture_fields(w: &World, c: &mut Code) {
    if let Some(browser) = &mut c.plain.browser
        && let Some(label) = browser.field.and_then(|e| w.get::<Label>(e))
    {
        browser.path.clone_from(&label.text);
    }
    if let Some(form) = &mut c.plain.save_as
        && let Some(label) = form.field.and_then(|e| w.get::<Label>(e))
    {
        form.path.clone_from(&label.text);
    }
}
pub(super) fn recent(w: &mut World, p: Entity, c: &mut Code) {
    if !c.plain.roots.is_empty() {
        visual::landing_section(w, p, "Recent folders");
    }
    for root in c.plain.roots.clone().into_iter().take(8) {
        let id = next();
        visual::landing_row(w, p, id, &root.label, Some(root.path));
        c.actions
            .insert(id, super::Action::Plain(Action::Select(root.id)));
    }
}
pub(super) fn explorer(w: &mut World, p: Entity, c: &mut Code) {
    button(
        w,
        p,
        c,
        "Open Folder…",
        Action::OpenFolder,
        !c.pending.contains_key("plain:register"),
    );
    button(w, p, c, "New File", Action::New, true);
    let root = match &c.plain.origin {
        Some(Origin::Folder(id)) if c.selected.is_none() => Some(id.clone()),
        _ => None,
    };
    if let Some(id) = root {
        let label = c
            .plain
            .roots
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.label.clone())
            .unwrap_or_else(|| "Folder".into());
        caption(w, p, &label);
        tree(w, p, c, &id, "", 0, &mut 500);
    }
    if c.selected.is_none() {
        let drafts: Vec<_> = c
            .open_tabs
            .iter()
            .filter(|k| k.0 == Origin::Untitled)
            .cloned()
            .collect();
        for key in drafts {
            button(w, p, c, &key.1.clone(), Action::Open(key), true);
        }
    }
    recent(w, p, c);
}
fn tree(
    w: &mut World,
    p: Entity,
    c: &mut Code,
    id: &str,
    path: &str,
    depth: usize,
    budget: &mut usize,
) {
    let scope = (id.into(), path.into());
    if pending(c, &Request::Tree(id.into(), path.into())) {
        caption(w, p, "Loading folder…");
    }
    let Some(list) = c.plain.trees.get(&scope).cloned() else {
        return;
    };
    for entry in list.entries {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let expanded = c.plain.expanded.contains(&(id.into(), entry.path.clone()));
        let key = (Origin::Folder(id.into()), entry.path.clone());
        let dirty = c.buffers.get(&key).is_some_and(Buffer::dirty);
        let (icon, action) = match entry.kind {
            FolderEntryKind::Directory => (
                if expanded {
                    Icon::FolderOpen
                } else {
                    Icon::ChevronRight
                },
                Action::Expand(id.into(), entry.path.clone()),
            ),
            FolderEntryKind::File => (Icon::FileCode, Action::Open(key.clone())),
            _ => continue,
        };
        let label = format!(
            "{}{} {}{}{}",
            INDENT.repeat(depth),
            icon.scalar(),
            entry.name,
            if dirty { " •" } else { "" },
            if entry.ignored { " · ignored" } else { "" }
        );
        tree_row(
            w,
            p,
            c,
            &label,
            super::Action::Plain(action),
            c.key().as_ref() == Some(&key),
        );
        if entry.kind == FolderEntryKind::Directory && expanded && depth < 63 {
            tree(w, p, c, id, &entry.path, depth + 1, budget);
        }
    }
    if list.truncated || *budget == 0 {
        caption(w, p, "Bounded folder listing · not all entries are shown.");
    }
}
pub(super) fn toolbar(w: &mut World, header: Entity, p: Entity, c: &mut Code) {
    if let Some(key) = c.key()
        && let Some(b) = c.buffers.get(&key)
    {
        let busy = c.busy("save", &key) || c.busy("load", &key);
        let untitled = key.0 == Origin::Untitled;
        let id = next();
        visual::icon_action(
            w,
            header,
            id,
            Icon::Save,
            if untitled { "Save As…" } else { "Save" },
            !busy && (untitled || b.saveable()),
        );
        c.actions.insert(id, super::Action::Save);
        if !untitled {
            super::button(w, p, c, "Check latest", super::Action::Check, !busy);
        }
    }
}
pub(super) fn forms(w: &mut World, p: Entity, c: &mut Code) {
    if !c.plain.notice.is_empty() {
        notice(w, p, &c.plain.notice);
    }
    if let Some(browser) = &c.plain.browser {
        let path = browser.path.clone();
        let listing = browser.listing.clone();
        let busy =
            c.pending.contains_key("plain:browse") || c.pending.contains_key("plain:register");
        caption(w, p, "Open a folder on this workshop");
        let input = field(w, p, "Workshop folder path", &path);
        c.plain.browser.as_mut().unwrap().field = Some(input);
        button(w, p, c, "Go to path", Action::BrowseField, !busy);
        button(
            w,
            p,
            c,
            "Cancel",
            Action::CloseBrowser,
            !c.pending.contains_key("plain:register"),
        );
        if let Some(list) = listing {
            caption(w, p, &list.path);
            if let Some(parent) = list.parent {
                button(w, p, c, "Parent folder", Action::BrowseTo(parent), !busy);
            }
            button(
                w,
                p,
                c,
                "Open this folder",
                Action::Register(list.path),
                !busy,
            );
            for entry in list
                .entries
                .into_iter()
                .filter(|e| e.kind == FolderEntryKind::Directory)
            {
                button(w, p, c, &entry.name, Action::BrowseTo(entry.path), !busy);
            }
            if list.truncated {
                caption(w, p, "Listing is bounded. Enter a path to browse further.");
            }
        }
    }
    if let Some(form) = &mut c.plain.save_as {
        form.field = None;
    }
    if let Some(form) = &c.plain.save_as
        && c.key().as_ref() == Some(&form.key)
    {
        let path = form.path.clone();
        let root = form.root.clone();
        let busy = c.busy("save", &form.key);
        caption(w, p, "Save As · choose an open folder");
        for folder in c.plain.roots.clone() {
            let label = format!(
                "{}{} · {}",
                if Some(&folder.id) == root.as_ref() {
                    "✓ "
                } else {
                    ""
                },
                folder.label,
                folder.path
            );
            button(w, p, c, &label, Action::Destination(folder.id), !busy);
        }
        let input = field(w, p, "Relative path (e.g. src/file.txt)", &path);
        c.plain.save_as.as_mut().unwrap().field = Some(input);
        button(
            w,
            p,
            c,
            "Create file",
            Action::Create,
            !busy && root.is_some(),
        );
        button(w, p, c, "Cancel Save As", Action::CancelSaveAs, !busy);
    }
    if let Some(key) = c.plain.close.clone() {
        caption(w, p, &format!("Discard the unsaved changes in {}?", key.1));
        button(w, p, c, "Keep editing", Action::CancelClose, true);
        button(
            w,
            p,
            c,
            "Discard draft",
            Action::Discard(key.clone()),
            !c.busy("save", &key) && !c.busy("load", &key),
        );
    }
}
pub(super) fn action(w: &mut World, c: &mut Code, action: Action) {
    capture_fields(w, c);
    if composing(w, c) {
        return;
    }
    c.plain.notice.clear();
    match action {
        Action::Reload(key) => {
            if !c.busy("save", &key)
                && !c.busy("load", &key)
                && let Some(b) = c.buffers.get_mut(&key)
                && let Some(latest) = b.remote.take()
            {
                *b = new_buffer(latest);
                c.plain.compare = None;
                sync_view(w, c, &key);
            }
        }
        Action::Compare(key) => {
            c.plain.compare = (c.plain.compare.as_ref() != Some(&key)).then_some(key);
        }
        Action::OpenFolder => {
            if c.pending.contains_key("plain:register") || c.pending.contains_key("plain:browse") {
                return;
            }
            if crate::workshops::colocated(w, crate::surfaces::SurfaceId::Code) {
                send(c, Request::PickLocal);
            } else {
                c.plain.browser = Some(Browser::default());
                send(c, Request::Browse(String::new()));
            }
        }
        Action::Select(id) => select_folder(w, c, id),
        Action::BrowseField => {
            if let Some(b) = &c.plain.browser {
                send(c, Request::Browse(b.path.clone()));
            }
        }
        Action::BrowseTo(path) => send(c, Request::Browse(path)),
        Action::Register(path) => send(c, Request::Register(path)),
        Action::CloseBrowser => {
            c.plain.browser = None;
        }
        Action::Expand(id, path) => {
            let scope = (id.clone(), path.clone());
            if !c.plain.expanded.remove(&scope) {
                c.plain.expanded.insert(scope.clone());
                if !c.plain.trees.contains_key(&scope) {
                    send(c, Request::Tree(id, path));
                }
            }
        }
        Action::Open(key) if key.0 == Origin::Untitled => {
            c.select_key(&key);
            clear_focus(w, c);
        }
        Action::Open(key) => open(w, c, key),
        Action::New => {
            c.plain.untitled += 1;
            let key = (Origin::Untitled, format!("Untitled-{}", c.plain.untitled));
            c.buffers.insert(
                key.clone(),
                new_buffer(Source {
                    content: String::new(),
                    digest: String::new(),
                    readonly: false,
                }),
            );
            c.open_tab(&key);
            c.select_key(&key);
            c.explorer_picker = None;
            ensure_view(w, c, &key);
            if let Some(f) = w.resource_mut::<Focus>() {
                f.entity = Some(c.views[&key].handle.editor);
            }
        }
        Action::Destination(id) => {
            if let Some(form) = &mut c.plain.save_as {
                form.root = Some(id);
            }
        }
        Action::Create => {
            let Some(form) = &c.plain.save_as else { return };
            let Some(id) = &form.root else { return };
            if !c.plain.roots.iter().any(|r| r.id == *id) || c.key().as_ref() != Some(&form.key) {
                return;
            }
            let path = form.path.trim();
            if path.contains('\\')
                || path.contains('\0')
                || !path.split('/').all(|p| !matches!(p, "" | "." | ".."))
            {
                c.plain.notice = "Enter a file path relative to the selected folder.".into();
                return;
            }
            let target = (Origin::Folder(id.clone()), path.into());
            let Some(b) = c.buffers.get(&form.key) else {
                return;
            };
            if c.buffers.contains_key(&target) || c.busy("load", &target) {
                c.plain.notice = "That destination is already open.".into();
                return;
            }
            if !c.plain.creating.insert(target.clone()) {
                return;
            }
            send(
                c,
                Request::Create {
                    draft: form.key.clone(),
                    target,
                    text: b.content.clone(),
                },
            );
        }
        Action::CancelSaveAs => {
            c.plain.save_as = None;
        }
        Action::CancelClose => {
            c.plain.close = None;
        }
        Action::Discard(key) => {
            if c.plain.close.as_ref() == Some(&key)
                && !c.busy("save", &key)
                && !c.busy("load", &key)
            {
                c.plain.close = None;
                close_tab(w, c, &key, true);
            }
        }
    }
}
