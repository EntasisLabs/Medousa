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
    indexes: HashMap<String, FolderIndexResponse>,
    searches: HashMap<String, FolderSearchResponse>,
    finder: Option<bool>,
    query: String,
    query_field: Option<Entity>,
    first_hit: Option<(Key, usize)>,
    metadata: HashMap<Key, (String, String)>,
    autosaves: HashMap<Key, Instant>,
    autosave_wake: Option<(Instant, TimerHandle)>,
    focused: Option<Key>,
    // Files left under "When focus leaves" that still need their save.
    leaving: HashSet<Key>,
    // Quick Open lists to rebuild, and the earliest time to do it.
    stale: HashSet<String>,
    index_due: HashMap<String, Instant>,
    // Text fields outlive redraws, which keeps their focus and caret.
    fields: HashMap<String, Entity>,
    parked: Option<Entity>,
    naming: Option<Naming>,
    trash: Option<Key>,
    language: Option<LanguageNote>,
    undertaking_confirm: Option<String>,
    // Only newly created isolated undertakings have a folder bridge.
    transfer_sources: HashMap<String, String>,
}
#[cfg(test)]
impl State {
    pub fn left(&mut self, key: &Key) {
        self.leaving.insert(key.clone());
    }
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
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Name {
    File,
    Folder,
    Rename,
}
impl Name {
    /// The field's placeholder and the button that confirms it.
    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Name::File => ("File name", "Create file"),
            Name::Folder => ("Folder name", "Create folder"),
            Name::Rename => ("New name", "Rename"),
        }
    }
}
struct Naming {
    kind: Name,
    /// The folder to create in, or the entry to rename.
    key: Key,
    name: String,
    field: Option<Entity>,
}
#[derive(Clone)]
pub(super) struct DraftCopy {
    base: String,
    content: String,
}
impl std::fmt::Debug for DraftCopy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftCopy").finish_non_exhaustive()
    }
}
#[derive(Clone, Debug)]
pub(super) enum Request {
    List,
    Browse(String),
    PickLocal,
    Register(String),
    /// Register a recent folder again: it may be on a remounted disk.
    Reopen(FolderRoot),
    Make(Key, FolderCreateKind),
    Rename(Key, String),
    Trash(Key, Option<String>),
    Tree(String, String),
    Read(Key),
    Watch(String),
    Language(Key, LanguageAction, usize, usize, DraftQuery),
    Index(String),
    Undertake(FolderRoot),
    Search(String, String),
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
            Self::Reopen(root) => format!("plain:reopen:{:?}", root.id),
            Self::Make(key, _) | Self::Rename(key, _) | Self::Trash(key, _) => {
                format!("plain:manage:{key:?}")
            }
            Self::Tree(root, path) => format!("plain:tree:{root:?}:{path:?}"),
            Self::Undertake(root) => format!("plain:undertake:{:?}", root.id),
            Self::Index(id) => format!("plain:index:{id:?}"),
            Self::Search(id, q) => format!("plain:search:{id:?}:{q:?}"),
            Self::Language(k, action, _, _, _) => format!("plain:language:{k:?}:{action:?}"),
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
    Finder(bool),
    Terminal(String),
    Undertake(String, bool),
    CancelUndertake,
    CopyDrafts,
    Reference(Key),
    Language(LanguageAction),
    CloseLanguage,
    Jump(Key, usize, usize),
    Search,
    CloseFinder,
    Hit(Key, usize),
    StartName(Name, Key),
    FinishName,
    CancelName,
    Trash(Key, bool),
    CancelTrash,
    CopyPath(Key),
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
        Request::Make(key, kind) => {
            http.post(
                &route(ops::FOLDERS_BY_ID_FILE_POST, folder_id(key)?),
                &FolderCreateRequest {
                    path: key.1.clone(),
                    kind: *kind,
                    content: None,
                },
            )
            .await
        }
        Request::Rename(key, destination) => {
            http.patch(
                &route(ops::FOLDERS_BY_ID_FILE_PATCH, folder_id(key)?),
                &FolderMoveRequest {
                    path: key.1.clone(),
                    destination: destination.clone(),
                },
            )
            .await
        }
        Request::Trash(key, digest) => {
            let mut path = format!(
                "{}?path={}",
                route(ops::FOLDERS_BY_ID_FILE_DELETE, folder_id(key)?),
                urlencoding::encode(&key.1)
            );
            if let Some(digest) = digest {
                path += &format!("&expected_digest={}", urlencoding::encode(digest));
            }
            http.delete(&path).await
        }
        Request::PickLocal | Request::Register(_) | Request::Reopen(_) => {
            let path = match request {
                Request::Register(path) => path.clone(),
                Request::Reopen(root) => root.path.clone(),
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
        Request::Undertake(root) => {
            let inspected: Value = http
                .post(
                    ops::FORGE_REPOSITORIES_INSPECT_POST.path,
                    &json!({"path":root.path}),
                )
                .await?;
            let repo = inspected["path"].as_str().ok_or_else(|| {
                medousa_sdk::SdkError::Serde("Repository identity missing".into())
            })?;
            if std::path::Path::new(repo) != std::path::Path::new(&root.path) {
                return Err(medousa_sdk::SdkError::Compatibility(
                    "Start an undertaking from the repository root.".into(),
                ));
            }
            let base = inspected["suggested_base_ref"].as_str().unwrap_or("HEAD");
            http.post(ops::FORGE_ITEMS_POST.path, &json!({"repo_path":repo,"base_ref":base,"title":root.label,"brief":"Work in a governed checkout. Plain-folder drafts are not included.","workspace_mode":"isolated"})).await
        }
        Request::Index(id) => http.get(&route(ops::FOLDERS_BY_ID_INDEX_GET, id)).await,
        Request::Search(id, q) => {
            http.get_query(
                &route(ops::FOLDERS_BY_ID_SEARCH_GET, id),
                &[("q", q.clone())],
            )
            .await
        }
        Request::Language((Origin::Folder(id), path), action, line, character, draft) => {
            http.post(
                ops::CODE_REQUEST_POST.path,
                &json!({"folder_id":id,"path":path,
                "action":action,"line":line,"character":character,"text":draft.0}),
            )
            .await
        }
        Request::Language(..) => unreachable!("folder language request without a folder"),
        Request::Watch(_) => unreachable!("folder changes are streamed"),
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

/// Deliver change batches while the stream stays open. `Ok(())` is its normal
/// end; the next stream opens with a reset, so nothing is missed in between.
pub(super) async fn watch(
    client: &MedousaClient,
    id: &str,
    mut deliver: impl FnMut(Value) -> bool,
) -> Result<(), medousa_sdk::SdkError> {
    use futures_util::StreamExt as _;
    use medousa_sdk::streaming::{SseLineStream, decode_sse_json};
    let path = route(ops::FOLDERS_BY_ID_STREAM_GET, id);
    let mut stream = SseLineStream::new(client.transport().stream_sse(client.base_url(), path));
    // The daemon ends a stream after five minutes. Past that it is a dead link.
    let end = tokio::time::Instant::now() + Duration::from_secs(330);
    while let Ok(Some(frame)) = tokio::time::timeout_at(end, stream.next()).await {
        let batch: FolderChangeBatch = decode_sse_json(&frame?)?;
        if (batch.reset || !batch.changes.is_empty()) && !deliver(serde_json::to_value(batch)?) {
            break;
        }
    }
    Ok(())
}

fn send(c: &mut Code, request: Request) {
    if let Request::Index(id) = &request {
        c.plain.stale.remove(id);
        c.plain
            .index_due
            .insert(id.clone(), Instant::now() + Duration::from_secs(10));
    }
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
    c.plain.leaving.remove(key);
    c.plain.invalidated.remove(key);
    c.plain.autosaves.remove(key);
    c.plain.metadata.remove(key);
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
        let request = Request::Write(key.clone(), b.content.clone(), b.baseline.digest.clone());
        // A read that started first may answer with the older file. Read again
        // after the save instead; the digest still guards the write.
        if c.pending
            .remove(&Request::Read(key.clone()).tag())
            .is_some()
        {
            c.plain.invalidated.insert(key);
        }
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
        Request::Reopen(old) => {
            // Without permission to register, the existing grant still works.
            if let Ok(root) = parse::<FolderRoot>(result) {
                c.plain.roots.retain(|r| r.id != root.id);
                let tree = (root.id.clone(), String::new());
                if !c.plain.trees.contains_key(&tree) {
                    c.plain.notice.clear();
                    c.pending
                        .remove(&Request::Tree(tree.0.clone(), tree.1.clone()).tag());
                    send(c, Request::Tree(tree.0, tree.1));
                }
                c.plain.watch_due.remove(&old.id);
                c.plain.roots.insert(0, root);
            }
        }
        Request::Make(key, kind) => match result {
            Ok(_) => {
                refresh_parent(c, &key);
                if kind == FolderCreateKind::File {
                    open(w, c, key);
                }
            }
            Err(e) => c.plain.notice = manage_error("create", &key.1, &e),
        },
        Request::Rename(from, to) => match result {
            Ok(_) => {
                let target = (from.0.clone(), to);
                let moved = affected(c, &from);
                for key in moved {
                    let path = format!("{}{}", target.1, &key.1[from.1.len()..]);
                    rekey(w, c, &key, &(key.0.clone(), path));
                }
                forget_tree(c, &from);
                refresh_parent(c, &from);
                refresh_parent(c, &target);
            }
            Err(e) => c.plain.notice = manage_error("rename", &from.1, &e),
        },
        Request::Trash(key, _) => match result {
            Ok(_) => {
                for open in affected(c, &key) {
                    // Typing can resume while the request runs; keep that draft.
                    if c.buffers.get(&open).is_some_and(|b| !b.dirty()) {
                        c.pending.remove(&file_tag("load", &open));
                        close_tab(w, c, &open, true);
                    }
                }
                forget_tree(c, &key);
                refresh_parent(c, &key);
            }
            Err(e) => c.plain.notice = manage_error("delete", &key.1, &e),
        },
        Request::Tree(id, path) => match parse(result) {
            Ok(tree) => {
                c.plain.trees.insert((id, path), tree);
            }
            Err(e) => c.plain.notice = format!("Could not load folder: {e}"),
        },
        Request::Language(key, action, _, _, draft) => {
            if c.key().as_ref() == Some(&key)
                && c.buffers
                    .get(&key)
                    .is_some_and(|buffer| buffer.content == draft.0)
                && c.views
                    .get(&key)
                    .and_then(|view| w.resource::<SourceDocuments>()?.get(view.document))
                    .is_none_or(|doc| !doc.is_composing() && doc.text() == draft.0)
            {
                match result {
                    Ok(value) => show_language(w, c, key, action, value),
                    Err(error) => say(c, key, error),
                }
            } else if c
                .plain
                .language
                .as_ref()
                .is_some_and(|note| note.key == key && matches!(note.answer, Answer::Status(_)))
            {
                // The text changed while it was being read, so ask again.
                c.plain.language = None;
            }
        }
        Request::Undertake(root) => match result {
            Ok(project) if project["id"].as_str().is_some() => {
                let work = project["id"].as_str().unwrap().to_owned();
                c.plain.transfer_sources.insert(work.clone(), root.id);
                c.selected = Some(work.clone());
                c.enqueue(Operation::Projects);
                c.enqueue(Operation::Tree(work));
                reset_explorer_query(w, c);
                clear_focus(w, c);
                c.status = format!(
                    "Undertaking opened separately. Unsaved work stays in {} under Folders. Begin editing to enable copying drafts.",
                    root.label
                );
            }
            Ok(_) => c.plain.notice = "Workshop returned no undertaking identity.".into(),
            Err(error) => c.plain.notice = error,
        },
        Request::Index(id) => match parse::<FolderIndexResponse>(result) {
            Ok(index) => {
                c.plain.indexes.insert(id, index);
            }
            Err(err) => c.plain.notice = err,
        },
        Request::Search(id, q) => {
            if c.plain.finder == Some(true) && c.plain.query == q {
                match parse::<FolderSearchResponse>(result) {
                    Ok(results) => {
                        c.plain.searches.insert(id, results);
                    }
                    Err(err) => c.plain.notice = err,
                }
            }
        }
        Request::Watch(id) => {
            let ended = result.as_ref().is_ok_and(Value::is_null);
            let Ok(batch) = parse::<FolderChangeBatch>(result) else {
                let delay = Duration::from_secs(if ended { 1 } else { 5 });
                c.plain.watch_due.insert(id, Instant::now() + delay);
                return;
            };
            // The list on screen stays usable until its replacement arrives.
            if batch.reset {
                let index = Request::Index(id.clone());
                // The old listing may predate a missed or coalesced event.
                c.pending.remove(&index.tag());
                c.plain.stale.insert(id.clone());
                if c.plain.finder == Some(false) {
                    send(c, index);
                }
            } else if batch
                .changes
                .iter()
                .any(|change| change.kind != FolderChangeKind::Changed)
            {
                c.plain.stale.insert(id.clone());
            }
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
        Request::Read(key) => {
            if let Ok(v) = &result
                && let (Some(encoding), Some(ending)) =
                    (v["encoding"].as_str(), v["line_ending"].as_str())
            {
                c.plain
                    .metadata
                    .insert(key.clone(), (encoding.to_owned(), ending.to_owned()));
            }
            match source(result) {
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
            }
        }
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
                        recheck(c, &key);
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
                    if let Some(b) = c.buffers.get_mut(&draft) {
                        b.baseline = baseline;
                    }
                    rekey(w, c, &draft, &target);
                    c.plain.save_as = None;
                    refresh_parent(c, &target);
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

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}
fn refresh_parent(c: &mut Code, key: &Key) {
    if let Origin::Folder(id) = &key.0 {
        let request = Request::Tree(id.clone(), parent_of(&key.1).into());
        // A listing already under way may predate the change.
        c.pending.remove(&request.tag());
        send(c, request);
        c.plain.stale.insert(id.clone());
    }
}
/// `key` itself or anything inside it.
fn within(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
fn affected(c: &Code, key: &Key) -> Vec<Key> {
    c.buffers
        .keys()
        .filter(|open| open.0 == key.0 && within(&open.1, &key.1))
        .cloned()
        .collect()
}
fn forget_tree(c: &mut Code, key: &Key) {
    let Origin::Folder(id) = &key.0 else { return };
    let gone = |(root, path): &(String, String)| root == id && within(path, &key.1);
    c.plain.trees.retain(|scope, _| !gone(scope));
    c.plain.expanded.retain(|scope| !gone(scope));
}
fn manage_error(verb: &str, path: &str, error: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    if error.contains("409") {
        format!("Could not {verb} {name}: that name is taken, or the file changed on disk.")
    } else {
        format!("Could not {verb} {name}: {error}")
    }
}
/// Keep an open file's draft, undo history and tab under its new name.
fn rekey(w: &mut World, c: &mut Code, from: &Key, to: &Key) {
    if c.pending.remove(&file_tag("load", from)).is_some() || c.plain.invalidated.remove(from) {
        c.plain.invalidated.insert(to.clone());
    }
    if let Some(buffer) = c.buffers.remove(from) {
        c.buffers.insert(to.clone(), buffer);
    }
    if let Some(view) = c.views.remove(from) {
        c.views.insert(to.clone(), view);
    }
    if let Some(metadata) = c.plain.metadata.remove(from) {
        c.plain.metadata.insert(to.clone(), metadata);
    }
    if let Some(due) = c.plain.autosaves.remove(from) {
        c.plain.autosaves.insert(to.clone(), due);
    }
    for key in &mut c.open_tabs {
        if key == from {
            *key = to.clone();
        }
    }
    if c.find_open.remove(from) {
        c.find_open.insert(to.clone());
    }
    if c.workspace_visible.remove(from) {
        c.workspace_visible.insert(to.clone());
    }
    if c.key().as_ref() == Some(from) {
        c.clear_key(&from.0);
        c.select_key(to);
    } else if c.plain.current.get(&from.0) == Some(&from.1) {
        c.clear_key(&from.0);
        if from.0 == to.0 {
            c.plain.current.insert(to.0.clone(), to.1.clone());
        }
    }
    if c.views.contains_key(to) {
        sync_view(w, c, to);
    }
}

pub(super) fn tick(w: &mut World, c: &mut Code) {
    autosave(w, c);
    let now = Instant::now();
    let mut deadline = None;
    if c.plain.finder == Some(false) {
        for id in c.plain.stale.clone() {
            let due = c.plain.index_due.get(&id).copied().unwrap_or(now);
            if due > now {
                deadline = Some(deadline.map_or(due, |at: Instant| at.min(due)));
            } else if !pending(c, &Request::Index(id.clone())) {
                send(c, Request::Index(id));
            }
        }
    }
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
    for (due, id) in roots.into_iter().take(16usize.saturating_sub(in_flight)) {
        if due <= now {
            send(c, Request::Watch(id));
        } else {
            deadline = Some(deadline.map_or(due, |at: Instant| at.min(due)));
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
/// Set fields aside while a redraw rebuilds everything around them.
pub(super) fn park_fields(w: &mut World, c: &mut Code) {
    let parked = *c
        .plain
        .parked
        .get_or_insert_with(|| w.spawn((Layout::row(),)));
    w.insert(parked, Hidden);
    if let Some(form) = &mut c.plain.naming {
        form.field = None;
    }
    for field in c.plain.fields.values() {
        set_parent(w, *field, parked);
    }
}
/// Drop the fields the redraw no longer shows.
pub(super) fn drop_unused_fields(w: &mut World, c: &mut Code) {
    for unused in c.plain.parked.map_or(Vec::new(), |p| children_of(w, p)) {
        c.plain.fields.retain(|_, field| *field != unused);
        despawn(w, unused);
    }
}
fn focus(w: &mut World, e: Entity) {
    if let Some(focus) = w.resource_mut::<Focus>() {
        focus.entity = Some(e);
    }
}
/// The field called `name`, kept from the last redraw unless its text was set
/// to something else. `grab` focuses a field the first time it appears.
fn field(w: &mut World, p: Entity, c: &mut Code, name: &str, value: &str, grab: bool) -> Entity {
    let old = c.plain.fields.get(name).copied();
    if let Some(e) = old
        && w.get::<Label>(e).is_some_and(|label| label.text == value)
    {
        set_parent(w, e, p);
        return e;
    }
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
    let focused = w.resource::<Focus>().and_then(|f| f.entity);
    if old.map_or(grab, |old| focused == Some(old)) {
        focus(w, e);
    }
    c.plain.fields.insert(name.into(), e);
    e
}
pub(super) fn capture_fields(w: &World, c: &mut Code) {
    if let Some(label) = c.plain.query_field.and_then(|e| w.get::<Label>(e))
        && label.text != c.plain.query
    {
        c.plain.query = label.text.clone();
        c.plain.searches.clear();
        c.plain.first_hit = None;
        c.redraw = true;
    }
    if let Some(form) = &mut c.plain.naming
        && let Some(label) = form.field.and_then(|e| w.get::<Label>(e))
    {
        form.name.clone_from(&label.text);
    }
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
/// The name of the folder the Explorer shows.
pub(super) fn current_label(c: &Code) -> Option<String> {
    root_label(c, &(c.plain.origin.clone()?, String::new()))
}
pub(super) fn create_commands(c: &Code) -> Vec<super::Command> {
    let Some(origin @ Origin::Folder(_)) = c.plain.origin.clone() else {
        return Vec::new();
    };
    let named = |kind| Action::StartName(kind, (origin.clone(), String::new()));
    [
        ("New File…", named(Name::File)),
        ("New Folder…", named(Name::Folder)),
        ("Open Folder…", Action::OpenFolder),
    ]
    .into_iter()
    .map(|(label, action)| (label, super::Action::Plain(action), true))
    .collect()
}
pub(super) fn collapse(c: &mut Code) {
    if let Some(Origin::Folder(id)) = &c.plain.origin {
        c.plain.expanded.retain(|(root, _)| root != id);
    }
}
/// Folders to open or go back to, and files not saved anywhere yet.
pub(super) fn switcher(w: &mut World, p: Entity, c: &mut Code) {
    let query = c.explorer_query.trim().to_lowercase();
    let shown = |text: &str| text.to_lowercase().contains(&query);
    if query.is_empty() {
        for (icon, label, action) in [
            (Icon::FolderOpen, "Open Folder…", Action::OpenFolder),
            (Icon::File, "New File", Action::New),
        ] {
            let label = format!("{} {label}", icon.scalar());
            tree_row(w, p, c, &label, super::Action::Plain(action), false);
        }
    }
    let drafts: Vec<_> = c
        .open_tabs
        .iter()
        .filter(|k| k.0 == Origin::Untitled && shown(&k.1))
        .cloned()
        .collect();
    let roots: Vec<_> = c
        .plain
        .roots
        .iter()
        .filter(|root| shown(&root.label) || shown(&root.path))
        .take(20)
        .cloned()
        .collect();
    if !drafts.is_empty() || !roots.is_empty() {
        visual::landing_section(w, p, "Folders");
    }
    for key in drafts {
        let label = key.1.clone();
        let id = next();
        visual::landing_row(w, p, id, &label, Some("Not saved yet".into()));
        c.actions
            .insert(id, super::Action::Plain(Action::Open(key)));
    }
    for root in roots {
        let id = next();
        // The path only needs the room when the name alone is ambiguous.
        let twin = |r: &&FolderRoot| r.label == root.label;
        let path = (c.plain.roots.iter().filter(twin).count() > 1).then(|| root.path.clone());
        let row = visual::landing_row(w, p, id, &root.label, path);
        rndr_ui::inputs::Tooltip::attach(w, row.root, &root.path).unwrap();
        c.actions
            .insert(id, super::Action::Plain(Action::Select(root.id)));
    }
}
pub(super) fn index_for_filter(c: &mut Code) {
    let Some(Origin::Folder(id)) = c.origin() else {
        return;
    };
    if c.explorer_query.trim().is_empty()
        || c.explorer_picker.is_some()
        || (c.plain.indexes.contains_key(&id) && !c.plain.stale.contains(&id))
        || pending(c, &Request::Index(id.clone()))
    {
        return;
    }
    send(c, Request::Index(id));
}
pub(super) fn explorer(w: &mut World, p: Entity, c: &mut Code, turns: &HashMap<String, f32>) {
    let Some(Origin::Folder(id)) = c.plain.origin.clone() else {
        return;
    };
    let query = c.explorer_query.trim().to_lowercase();
    if query.is_empty() {
        tree(w, p, c, &id, "", 0, &mut 500, turns);
        return;
    }
    let Some(index) = c.plain.indexes.get(&id) else {
        caption(w, p, "Looking for files…");
        return;
    };
    let mut found: Vec<_> = index
        .paths
        .iter()
        .filter(|path| path.to_lowercase().contains(&query))
        .take(201)
        .cloned()
        .collect();
    let more = found.len() > 200;
    found.truncate(200);
    if found.is_empty() {
        caption(w, p, "No matching files.");
    }
    for path in found {
        let key = (Origin::Folder(id.clone()), path.clone());
        let name = path.rsplit('/').next().unwrap_or(&path);
        let selected = c.key().as_ref() == Some(&key);
        let label = format!("{} {name}", Icon::FileCode.scalar());
        let row = tree_row(
            w,
            p,
            c,
            &label,
            super::Action::Plain(Action::Open(key)),
            selected,
        );
        rndr_ui::inputs::Tooltip::attach(w, row.root, &path).unwrap();
    }
    if more {
        caption(w, p, "Showing the first 200 matches.");
    }
}
#[allow(clippy::too_many_arguments)]
fn tree(
    w: &mut World,
    p: Entity,
    c: &mut Code,
    id: &str,
    path: &str,
    depth: usize,
    budget: &mut usize,
    turns: &HashMap<String, f32>,
) {
    let naming = c
        .plain
        .naming
        .as_ref()
        .filter(|form| matches!(&form.key.0, Origin::Folder(root) if root == id))
        .map(|form| (form.kind, form.key.1.clone()));
    if let Some((kind, parent)) = &naming
        && *kind != Name::Rename
        && parent == path
    {
        name_row(w, p, c, depth);
    }
    let scope = (id.into(), path.into());
    let Some(list) = c.plain.trees.get(&scope).cloned() else {
        if pending(c, &Request::Tree(id.into(), path.into())) {
            caption(w, p, "Loading folder…");
        }
        return;
    };
    if list.entries.is_empty() && depth == 0 {
        caption(w, p, "This folder is empty.");
    }
    for entry in list.entries {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        if naming == Some((Name::Rename, entry.path.clone())) {
            name_row(w, p, c, depth);
            continue;
        }
        let label = match entry.kind {
            FolderEntryKind::Directory => {
                let expanded = c.plain.expanded.contains(&(id.into(), entry.path.clone()));
                let action = Action::Expand(id.into(), entry.path.clone());
                let folder = Folder {
                    work: id,
                    path: &entry.path,
                    name: &entry.name,
                    depth,
                    expanded,
                    action: super::Action::Plain(action),
                };
                folder_row(w, p, c, folder, turns)
            }
            FolderEntryKind::File => {
                let key = (Origin::Folder(id.into()), entry.path.clone());
                let dirty = c.buffers.get(&key).is_some_and(Buffer::dirty);
                let label = format!(
                    "{}{} {}{}",
                    INDENT.repeat(depth),
                    Icon::FileCode.scalar(),
                    entry.name,
                    if dirty { " •" } else { "" },
                );
                let selected = c.key().as_ref() == Some(&key);
                tree_row(
                    w,
                    p,
                    c,
                    &label,
                    super::Action::Plain(Action::Open(key)),
                    selected,
                )
                .label
            }
            _ => continue,
        };
        if entry.ignored {
            w.insert(
                label,
                UiStyle {
                    foreground: Some(rndr_ui::Token::Tertiary.into()),
                    ..Default::default()
                },
            );
        }
        if entry.kind == FolderEntryKind::Directory
            && depth < 63
            && c.plain.expanded.contains(&(id.into(), entry.path.clone()))
        {
            tree(w, p, c, id, &entry.path, depth + 1, budget, turns);
        }
    }
    if list.truncated || *budget == 0 {
        caption(w, p, "Not every file is listed. Filter to find the rest.");
    }
}
/// Type a new name where the file or folder will be.
fn name_row(w: &mut World, p: Entity, c: &mut Code, depth: usize) {
    let Some(form) = &c.plain.naming else { return };
    let (hint, _) = form.kind.labels();
    let name = form.name.clone();
    let row = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(32.),
            ..Layout::row()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
        Padding {
            left: 8. + 14. * depth as f32,
            ..Default::default()
        },
    ));
    set_parent(w, row, p);
    let input = field(w, row, c, hint, &name, true);
    w.get_mut::<Layout>(input).unwrap().padding = 6.;
    w.insert(
        input,
        UiStyle {
            typography: Some(Typography::Label),
            ..Default::default()
        },
    );
    w.insert(input, visual::SemanticBorder(visual::stroke()));
    w.insert(input, Radius(visual::CONTROL_RADIUS));
    let color = visual::color(w, visual::stroke());
    w.insert(input, Border { color, width: 1. });
    c.plain.naming.as_mut().unwrap().field = Some(input);
    let id = next();
    visual::icon_action(w, row, id, Icon::X, "Cancel", true);
    c.actions
        .insert(id, super::Action::Plain(Action::CancelName));
}
/// The opened folder's name, which leads the location of its files.
pub(super) fn root_label(c: &Code, key: &Key) -> Option<String> {
    let Origin::Folder(id) = &key.0 else {
        return None;
    };
    let root = c.plain.roots.iter().find(|root| &root.id == id)?;
    Some(root.label.clone())
}
/// Header commands for a plain folder; the header decides which become icons.
pub(super) fn commands(w: &World, c: &Code) -> Vec<super::Command> {
    let Some(origin) = c.origin() else {
        return Vec::new();
    };
    let root = match &origin {
        Origin::Folder(id) => c.plain.roots.iter().find(|root| &root.id == id),
        _ => None,
    };
    let key = c.key().filter(|key| matches!(key.0, Origin::Folder(_)));
    let mut out = Vec::new();
    // A folder terminal is this machine's own shell.
    if let Some(root) = root
        && crate::workshops::colocated(w, crate::surfaces::SurfaceId::Code)
    {
        out.push(("Terminal", Action::Terminal(root.id.clone()), true));
    }
    out.push(("Open file", Action::Finder(false), has_open(c)));
    out.push(("Search", Action::Finder(true), has_open(c)));
    if let Some(key) = &key {
        for (label, action) in [
            ("Problems", LanguageAction::Diagnostics),
            ("Outline", LanguageAction::Symbols),
            ("Hover", LanguageAction::Hover),
            ("Definition", LanguageAction::Definition),
        ] {
            out.push((label, Action::Language(action), true));
        }
        out.push((
            "Reference saved file in Chat",
            Action::Reference(key.clone()),
            c.buffers.contains_key(key),
        ));
    }
    if let Some(root) = root.filter(|root| root.git) {
        out.push((
            "Start undertaking here…",
            Action::Undertake(root.id.clone(), false),
            !pending(c, &Request::Undertake(root.clone())),
        ));
    }
    out.into_iter()
        .map(|(label, action, enabled)| (label, super::Action::Plain(action), enabled))
        .collect()
}
/// Questions that belong under the header.
pub(super) fn notes(w: &mut World, p: Entity, c: &mut Code) {
    if let Some(Origin::Folder(id)) = c.origin()
        && c.plain.undertaking_confirm.as_ref() == Some(&id)
        && let Some(root) = c.plain.roots.iter().find(|root| root.id == id).cloned()
    {
        notice(
            w,
            p,
            "Create a separate governed checkout from Git? Unsaved drafts stay here. After beginning an editing session, you can copy them into the undertaking editor without saving.",
        );
        let idle = !pending(c, &Request::Undertake(root));
        button(
            w,
            p,
            c,
            "Create separate undertaking",
            Action::Undertake(id, true),
            idle,
        );
        button(w, p, c, "Cancel", Action::CancelUndertake, true);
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
        let input = field(w, p, c, "Workshop folder path", &path, true);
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
    naming_form(w, p, c);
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
        let input = field(w, p, c, "Relative path (e.g. src/file.txt)", &path, true);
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
fn naming_form(w: &mut World, p: Entity, c: &mut Code) {
    // Usually typed in the Explorer; here when its row isn't listed.
    if let Some(form) = c.plain.naming.as_ref().filter(|form| form.field.is_none()) {
        let name = form.name.clone();
        let (hint, confirm) = form.kind.labels();
        caption(w, p, &format!("{hint} · {}", form.key.1));
        let input = field(w, p, c, hint, &name, true);
        c.plain.naming.as_mut().unwrap().field = Some(input);
        button(w, p, c, confirm, Action::FinishName, true);
        button(w, p, c, "Cancel", Action::CancelName, true);
    }
    if let Some(key) = c.plain.trash.clone() {
        caption(w, p, &format!("Move {} to the Trash?", key.1));
        button(w, p, c, "Move to Trash", Action::Trash(key, true), true);
        button(w, p, c, "Cancel", Action::CancelTrash, true);
    }
}
/// Explorer menu for one file or folder.
pub(super) fn menu(c: &Code, key: &Key) -> Vec<(&'static str, super::Action, bool)> {
    let Origin::Folder(id) = &key.0 else {
        return Vec::new();
    };
    let directory = c
        .plain
        .trees
        .get(&(id.clone(), parent_of(&key.1).to_owned()))
        .is_some_and(|tree| {
            tree.entries
                .iter()
                .any(|e| e.path == key.1 && e.kind == FolderEntryKind::Directory)
        });
    let named = |kind| Action::StartName(kind, key.clone());
    let mut rows = if directory {
        vec![
            ("New File…", named(Name::File)),
            ("New Folder…", named(Name::Folder)),
        ]
    } else {
        vec![("Open", Action::Open(key.clone()))]
    };
    rows.extend([
        ("Rename…", named(Name::Rename)),
        ("Copy Relative Path", Action::CopyPath(key.clone())),
        ("Delete…", Action::Trash(key.clone(), false)),
    ]);
    rows.into_iter()
        .map(|(label, action)| (label, super::Action::Plain(action), true))
        .collect()
}
fn finish_name(c: &mut Code) {
    let Some(form) = &c.plain.naming else { return };
    let name = form.name.trim().to_owned();
    if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\\', '\0']) {
        c.plain.notice = "Enter a name without slashes.".into();
        return;
    }
    let (kind, key) = (form.kind, form.key.clone());
    let folder = match kind {
        Name::Rename => parent_of(&key.1),
        _ => &key.1,
    };
    let path = if folder.is_empty() {
        name
    } else {
        format!("{folder}/{name}")
    };
    let request = match kind {
        Name::File => Request::Make((key.0, path), FolderCreateKind::File),
        Name::Folder => Request::Make((key.0, path), FolderCreateKind::Directory),
        Name::Rename if path == key.1 => {
            c.plain.naming = None;
            return;
        }
        Name::Rename if affected(c, &key).iter().any(|k| c.busy("save", k)) => {
            c.plain.notice = "Wait for the save to finish, then rename.".into();
            return;
        }
        Name::Rename => Request::Rename(key, path),
    };
    c.plain.naming = None;
    send(c, request);
}

pub(super) fn action(w: &mut World, c: &mut Code, action: Action) {
    capture_fields(w, c);
    if composing(w, c) {
        return;
    }
    c.plain.notice.clear();
    match action {
        Action::Language(action) => {
            if let Some(key) = c.key().filter(|k| matches!(k.0, Origin::Folder(_)))
                && let Some(b) = c.buffers.get(&key)
            {
                let head = c
                    .views
                    .get(&key)
                    .and_then(|v| {
                        w.resource::<SourceDocuments>()?.get(v.document).map(|d| {
                            d.view_selection(v.handle.editor)
                                .unwrap_or_else(|| d.selection())
                                .head
                        })
                    })
                    .unwrap_or(0);
                let (line, character) = workbench::position(&b.content, head);
                if b.content.len() > 512 * 1024 {
                    say(c, key, "Language queries work on files up to 512 KiB.");
                    return;
                }
                let draft = DraftQuery(b.content.clone());
                say(c, key.clone(), "Querying language server…");
                send(c, Request::Language(key, action, line, character, draft));
            }
        }
        Action::Terminal(id) => {
            if let Some(root) = c.plain.roots.iter().find(|root| root.id == id) {
                let owner = crate::workshops::binding(w, crate::surfaces::SurfaceId::Code);
                if owner.is_none_or(|b| {
                    crate::workshops::navigate_binding(
                        w,
                        crate::surfaces::SurfaceId::Terminal,
                        &b.authority,
                    )
                }) {
                    crate::surfaces::select(w, crate::surfaces::SurfaceId::Terminal);
                    if crate::surfaces::active(w) == crate::surfaces::SurfaceId::Terminal {
                        crate::terminal::open_folder(w, root.path.clone());
                    }
                }
            }
        }
        Action::Undertake(id, confirmed) => {
            if confirmed && c.plain.undertaking_confirm.as_ref() == Some(&id) {
                c.plain.undertaking_confirm = None;
                if let Some(root) = c
                    .plain
                    .roots
                    .iter()
                    .find(|root| root.id == id && root.git)
                    .cloned()
                {
                    send(c, Request::Undertake(root));
                }
            } else {
                c.plain.undertaking_confirm = Some(id);
            }
        }
        Action::CancelUndertake => c.plain.undertaking_confirm = None,
        Action::CloseLanguage => c.plain.language = None,
        Action::Jump(key, line, character) => workbench::jump_to(w, c, key, line, character),
        Action::CopyDrafts => copy_drafts(w, c),
        Action::Reference(key) => {
            if let Origin::Folder(id) = &key.0
                && c.buffers.get(&key).is_some_and(|b| !b.uncertain)
            {
                // Snapshot the saved copy. No path outside the folder or write authority is attached.
                let owner = crate::workshops::binding(w, crate::surfaces::SurfaceId::Code);
                if owner.is_none_or(|b| {
                    crate::workshops::navigate_binding(
                        w,
                        crate::surfaces::SurfaceId::Chat,
                        &b.authority,
                    )
                }) {
                    if crate::ui::append_folder_reference(w, id, &key.1) {
                        crate::surfaces::select(w, crate::surfaces::SurfaceId::Chat);
                    }
                }
            }
        }
        Action::Finder(search) => {
            c.plain.finder = Some(search);
            c.plain.first_hit = None;
            c.plain.query_field = None;
            c.plain.query.clear();
            c.plain.searches.clear();
            let ids = c
                .plain
                .watched
                .iter()
                .filter(|id| !c.plain.indexes.contains_key(*id) || c.plain.stale.contains(*id))
                .cloned()
                .collect::<Vec<_>>();
            if !search {
                for id in ids {
                    send(c, Request::Index(id));
                }
            }
        }
        Action::CloseFinder => {
            c.plain.finder = None;
            c.plain.query_field = None;
        }
        Action::Search => submit(c),
        Action::Hit(key, line) => {
            c.plain.finder = None;
            c.plain.query_field = None;
            open(w, c, key.clone());
            workbench::queue_jump(c, key, line);
            workbench::apply_jump(w, c);
        }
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
        Action::Select(id) => {
            select_folder(w, c, id.clone());
            if let Some(root) = c.plain.roots.iter().find(|root| root.id == id).cloned() {
                send(c, Request::Reopen(root));
            }
        }
        Action::StartName(kind, key) => {
            let name = match kind {
                Name::Rename => key.1.rsplit('/').next().unwrap_or("").to_owned(),
                _ => String::new(),
            };
            c.plain.trash = None;
            c.explorer_picker = None;
            reset_explorer_query(w, c);
            if let (Origin::Folder(id), true) = (&key.0, kind != Name::Rename) {
                let scope = (id.clone(), key.1.clone());
                if !c.plain.trees.contains_key(&scope) {
                    send(c, Request::Tree(scope.0.clone(), scope.1.clone()));
                }
                c.plain.expanded.insert(scope);
            }
            c.plain.naming = Some(Naming {
                kind,
                key,
                name,
                field: None,
            });
        }
        Action::FinishName => finish_name(c),
        Action::CancelName => c.plain.naming = None,
        Action::Trash(key, confirmed) => {
            c.plain.naming = None;
            c.plain.trash = None;
            let open = affected(c, &key);
            if open
                .iter()
                .any(|k| c.buffers[k].dirty() || c.busy("save", k))
            {
                c.plain.notice = format!("Save or close the unsaved files in {} first.", key.1);
            } else if confirmed {
                let digest = c.buffers.get(&key).map(|b| b.baseline.digest.clone());
                send(c, Request::Trash(key, digest));
            } else {
                c.plain.trash = Some(key);
            }
        }
        Action::CancelTrash => c.plain.trash = None,
        Action::CopyPath(key) => {
            if let Some(clipboard) = w.resource_mut::<Clipboard>() {
                clipboard.text = key.1;
                clipboard.html.clear();
            }
        }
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

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Autosave {
    #[default]
    Off,
    Delay,
    Focus,
}

pub(super) fn edited(c: &mut Code, key: &Key) {
    if matches!(key.0, Origin::Folder(_)) {
        c.plain
            .autosaves
            .insert(key.clone(), Instant::now() + Duration::from_secs(1));
    }
}

fn autosave(w: &mut World, c: &mut Code) {
    let mode = crate::shell_appearance::folder_autosave(w);
    let now = Instant::now();
    let focused = if rndr_core::window::is_focused(w)
        && crate::surfaces::effective(w) == crate::surfaces::SurfaceId::Code
    {
        let entity = w.resource::<Focus>().and_then(|focus| focus.entity);
        c.key().filter(|key| {
            matches!(key.0, Origin::Folder(_))
                && c.views
                    .get(key)
                    .is_some_and(|v| Some(v.handle.editor) == entity)
        })
    } else {
        None
    };
    let previous = std::mem::replace(&mut c.plain.focused, focused.clone());
    let mut next = None;
    if mode == Autosave::Delay {
        let ready = c
            .plain
            .autosaves
            .iter()
            .filter(|(key, _)| {
                c.buffers.get(*key).is_some_and(Buffer::saveable) && !c.busy("save", key)
            })
            .filter_map(|(key, at)| {
                if *at <= now {
                    Some(key.clone())
                } else {
                    next = Some(next.map_or(*at, |old: Instant| old.min(*at)));
                    None
                }
            })
            .collect::<Vec<_>>();
        if !composing(w, c) {
            for key in ready {
                c.plain.autosaves.remove(&key);
                save(c, key);
            }
        }
    } else if mode == Autosave::Focus {
        if previous != focused {
            c.plain.leaving.extend(previous);
        }
        if !composing(w, c) {
            // A save already under way is followed by one for the newer text.
            for key in std::mem::take(&mut c.plain.leaving) {
                if c.busy("save", &key) {
                    c.plain.leaving.insert(key);
                } else {
                    save(c, key);
                }
            }
        }
    } else {
        c.plain.leaving.clear();
    }
    if c.plain.autosave_wake.as_ref().map(|(at, _)| *at) != next {
        c.plain.autosave_wake = next.map(|at| {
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

pub(super) fn has_open(c: &Code) -> bool {
    !c.plain.watched.is_empty()
}
pub(super) fn status(c: &Code, key: &Key) -> Option<String> {
    let mut parts = Vec::new();
    if let Some((encoding, ending)) = c.plain.metadata.get(key) {
        parts.push(ending.to_uppercase());
        parts.push(encoding.to_uppercase());
    }
    if let Some(note) = &c.plain.language
        && let Answer::Status(text) = &note.answer
        && &note.key == key
    {
        parts.push(text.clone());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn submit(c: &mut Code) {
    let q = c.plain.query.trim().to_owned();
    if q.is_empty() || q.len() > 1024 {
        return;
    }
    c.plain.query = q.clone();
    c.plain.searches.clear();
    for id in c.plain.watched.iter().cloned().collect::<Vec<_>>() {
        send(c, Request::Search(id, q.clone()));
    }
}

fn matches_path(path: &str, needle: &str) -> bool {
    let mut path = path.chars().flat_map(char::to_lowercase);
    needle
        .chars()
        .flat_map(char::to_lowercase)
        .all(|wanted| path.any(|ch| ch == wanted))
}

fn group_search_hits(
    results: &FolderSearchResponse,
) -> Vec<&medousa_types::folders::FolderSearchMatch> {
    let mut rows = results.matches.iter().collect::<Vec<_>>();
    rows.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    rows.truncate(30);
    rows
}

pub(super) fn finder(w: &mut World, p: Entity, c: &mut Code) {
    let Some(search) = c.plain.finder else { return };
    c.plain.first_hit = None;
    let name = if search {
        "Find in files"
    } else {
        "Quick Open"
    };
    let query = c.plain.query.clone();
    let input = field(w, p, c, name, &query, true);
    if c.plain.query_field.is_none() {
        focus(w, input);
    }
    c.plain.query_field = Some(input);
    if search {
        button(w, p, c, "Search", Action::Search, true);
    }
    button(w, p, c, "Close", Action::CloseFinder, true);
    let mut hits = Vec::new();
    let mut ids = c.plain.watched.iter().cloned().collect::<Vec<_>>();
    ids.sort();
    for id in ids {
        let label = c
            .plain
            .roots
            .iter()
            .find(|root| root.id == id)
            .map_or(id.clone(), |root| root.label.clone());
        if search {
            if let Some(results) = c.plain.searches.get(&id) {
                if results.truncated {
                    notice(w, p, &format!("Search results limited in {label}"));
                }
                hits.extend(group_search_hits(results).into_iter().map(|r| {
                    (
                        (Origin::Folder(id.clone()), r.path.clone()),
                        r.line,
                        format!("{} · {}", r.line, r.preview),
                    )
                }));
                if results.matches.len() > 30 {
                    caption(
                        w,
                        p,
                        &format!("Showing 30 matches in {label}; narrow the query for more."),
                    );
                }
            }
        } else if let Some(index) = c.plain.indexes.get(&id) {
            if index.truncated {
                notice(
                    w,
                    p,
                    &format!("Showing the first {} files in {label}", index.paths.len()),
                );
            }
            hits.extend(
                index
                    .paths
                    .iter()
                    .filter(|path| matches_path(path, &c.plain.query))
                    .take(30)
                    .map(|path| {
                        (
                            (Origin::Folder(id.clone()), path.clone()),
                            1,
                            format!("{label}/{path}"),
                        )
                    }),
            );
        }
    }
    c.plain.first_hit = hits.first().map(|(key, line, _)| (key.clone(), *line));
    let mut previous = None;
    for (key, line, label) in hits.into_iter().take(60) {
        if search && previous.as_ref() != Some(&key) {
            if let Origin::Folder(id) = &key.0 {
                let root = c.plain.roots.iter().find(|root| root.id == *id);
                caption(
                    w,
                    p,
                    &format!(
                        "{}/{}",
                        root.map_or(id.as_str(), |r| r.label.as_str()),
                        key.1
                    ),
                );
            }
            previous = Some(key.clone());
        }
        button(w, p, c, &label, Action::Hit(key, line), true);
    }
}

/// Enter confirms and Escape cancels the form being typed in, or the finder.
pub(super) fn finder_key(w: &World, c: &Code, enter: bool) -> Option<super::Action> {
    let focused = w.resource::<Focus>().and_then(|focus| focus.entity);
    let typing = |field: Option<Entity>| field.is_some() && field == focused;
    let form = if typing(c.plain.naming.as_ref().and_then(|f| f.field)) {
        Some((Action::FinishName, Action::CancelName))
    } else if typing(c.plain.save_as.as_ref().and_then(|f| f.field)) {
        Some((Action::Create, Action::CancelSaveAs))
    } else {
        None
    };
    if let Some((confirm, cancel)) = form {
        return Some(super::Action::Plain(if enter { confirm } else { cancel }));
    }
    let search = c.plain.finder?;
    if !enter {
        return Some(super::Action::Plain(Action::CloseFinder));
    }
    if w.resource::<Focus>().and_then(|focus| focus.entity) != c.plain.query_field {
        return None;
    }
    if let Some((key, line)) = &c.plain.first_hit {
        return Some(super::Action::Plain(Action::Hit(key.clone(), *line)));
    }
    search.then_some(super::Action::Plain(Action::Search))
}

#[derive(Clone)]
pub(super) struct DraftQuery(String);
impl std::fmt::Debug for DraftQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftQuery").finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LanguageAction {
    Hover,
    Definition,
    Symbols,
    Diagnostics,
}

/// What the language server last said, shown only with the file it was asked about.
struct LanguageNote {
    key: Key,
    answer: Answer,
}
enum Answer {
    /// Progress and one-line outcomes, for the status line.
    Status(String),
    Text(String),
    Problems(Vec<Spot>),
    Outline(Vec<Spot>),
}
/// A place in the file worth going to. Positions are zero-based.
struct Spot {
    icon: Option<Icon>,
    text: String,
    depth: usize,
    line: usize,
    character: usize,
}
fn note(c: &mut Code, key: Key, answer: Answer) {
    c.plain.language = Some(LanguageNote { key, answer });
}
fn say(c: &mut Code, key: Key, text: impl Into<String>) {
    note(c, key, Answer::Status(text.into()));
}
/// Language servers list symbols nested or flat, and diagnostics flat.
fn spots(rows: &Value, depth: usize, out: &mut Vec<(u64, Spot)>) {
    for row in rows.as_array().into_iter().flatten() {
        let Some(text) = row["message"].as_str().or_else(|| row["name"].as_str()) else {
            continue;
        };
        let start = ["/selectionRange", "/location/range", "/range"]
            .iter()
            .find_map(|range| row.pointer(range))
            .map_or(&Value::Null, |range| &range["start"]);
        let severity = row["severity"].as_u64().unwrap_or(1);
        out.push((
            severity,
            Spot {
                icon: row.get("message").map(|_| match severity {
                    1 => Icon::CircleX,
                    2 => Icon::CircleAlert,
                    _ => Icon::Info,
                }),
                text: text.into(),
                depth,
                line: start["line"].as_u64().unwrap_or(0) as usize,
                character: start["character"].as_u64().unwrap_or(0) as usize,
            },
        ));
        if depth < 12 {
            spots(&row["children"], depth + 1, out);
        }
    }
}
/// Open problems follow the file: look again after each save.
fn recheck(c: &mut Code, key: &Key) {
    let open = c
        .plain
        .language
        .as_ref()
        .is_some_and(|note| &note.key == key && matches!(note.answer, Answer::Problems(_)));
    if let Some(b) = c.buffers.get(key).filter(|_| open) {
        let draft = DraftQuery(b.content.clone());
        let action = LanguageAction::Diagnostics;
        send(c, Request::Language(key.clone(), action, 0, 0, draft));
    }
}
/// The panel above the status line.
pub(super) fn results(w: &mut World, c: &mut Code) {
    const SHOWN: usize = 200;
    const ROW: f32 = 28.;
    let Some((panel, heading, list)) = c.results else {
        return;
    };
    for part in [heading, list] {
        for child in children_of(w, part) {
            despawn(w, child);
        }
    }
    // Taken while its rows are built, and put back either way.
    let found = match c.plain.language.take() {
        Some(note)
            if !matches!(note.answer, Answer::Status(_)) && c.key().as_ref() == Some(&note.key) =>
        {
            note
        }
        other => {
            c.plain.language = other;
            w.insert(panel, Hidden);
            return;
        }
    };
    w.remove::<Hidden>(panel);
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let (title, rows): (String, &[Spot]) = match &found.answer {
        Answer::Problems(rows) => (count(rows.len(), "problem"), rows),
        Answer::Outline(rows) => ("Outline".into(), rows),
        Answer::Text(_) | Answer::Status(_) => ("Hover".into(), &[]),
    };
    let bar = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(32.),
            ..Layout::row()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
    ));
    set_parent(w, bar, heading);
    let title = text(w, bar, &title, Typography::Caption).unwrap();
    w.get_mut::<Layout>(title).unwrap().width = Size::Fill;
    w.insert(
        title,
        LabelBox {
            inset_x: 12.,
            ..LabelBox::CONTENT
        },
    );
    let id = next();
    visual::icon_action(w, bar, id, Icon::X, "Close", true);
    c.actions
        .insert(id, super::Action::Plain(Action::CloseLanguage));
    for spot in rows.iter().take(SHOWN) {
        let id = next();
        let first = spot.text.lines().next().unwrap_or("");
        let icon = spot
            .icon
            .map_or(String::new(), |i| format!("{} ", i.scalar()));
        let label = format!("{}{icon}{first}", INDENT.repeat(spot.depth));
        let row = controls::NavigationRow::mount(
            w,
            list,
            UiId(id),
            ButtonProps::new(&label, HostIntent::Command(id)),
            controls::NavigationMeta {
                secondary: Some(format!("Ln {}", spot.line + 1)),
                ..Default::default()
            },
        )
        .expect("language row");
        compact(w, row, Size::Fill);
        visual::trailing_meta(w, row);
        if spot.icon.is_some() {
            rndr_ui::inputs::Tooltip::attach(w, row.root, &spot.text).unwrap();
        }
        c.actions.insert(
            id,
            super::Action::Plain(Action::Jump(found.key.clone(), spot.line, spot.character)),
        );
    }
    if rows.len() > SHOWN {
        caption(w, list, &format!("Showing the first {SHOWN}."));
    }
    let height = if let Answer::Text(text) = &found.answer {
        // Servers answer in Markdown; the fences around a signature say nothing here.
        let plain: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("```"))
            .collect();
        notice(w, list, plain.join("\n").trim());
        ROW * 5.
    } else {
        ROW * rows.len().min(7) as f32
    };
    w.get_mut::<Layout>(list).unwrap().height = Size::Px(height);
    c.plain.language = Some(found);
}

fn show_language(w: &mut World, c: &mut Code, key: Key, action: LanguageAction, value: Value) {
    let rows = value
        .get("result")
        .or_else(|| value.get("diagnostics"))
        .unwrap_or(&value);
    match action {
        LanguageAction::Definition => {
            let row = rows
                .as_array()
                .and_then(|rows| rows.first())
                .unwrap_or(rows);
            if let Some(path) = row["path"].as_str().map(str::to_owned) {
                let line = row["line"].as_u64().unwrap_or(0) as usize;
                c.plain.language = None;
                let target = (key.0, path);
                open(w, c, target.clone());
                workbench::queue_jump(c, target, line + 1);
                workbench::apply_jump(w, c);
            } else {
                say(c, key, "No definition within this folder.");
            }
        }
        LanguageAction::Hover => {
            let contents = &rows["contents"];
            match contents["value"].as_str().or_else(|| contents.as_str()) {
                Some(text) if !text.trim().is_empty() => {
                    let text = text.chars().take(4000).collect();
                    note(c, key, Answer::Text(text));
                }
                _ => say(c, key, "Nothing to show here"),
            }
        }
        LanguageAction::Symbols | LanguageAction::Diagnostics => {
            let problems = matches!(action, LanguageAction::Diagnostics);
            let mut found = Vec::new();
            spots(rows, 0, &mut found);
            if problems {
                found.sort_by_key(|(severity, spot)| (*severity, spot.line));
            }
            let found: Vec<_> = found.into_iter().map(|(_, spot)| spot).collect();
            match (found.is_empty(), problems) {
                (true, true) => say(c, key, "No problems"),
                (true, false) => say(c, key, "No symbols"),
                (false, true) => note(c, key, Answer::Problems(found)),
                (false, false) => note(c, key, Answer::Outline(found)),
            }
        }
    }
}

fn current_lease<'a>(c: &'a Code, work: &str) -> Option<&'a Lease> {
    c.sessions
        .get(work)
        .filter(|s| s.checked.elapsed() < Duration::from_secs(45))
        .map(|s| &s.lease)
}

pub(super) fn transfer_toolbar(w: &mut World, parent: Entity, c: &mut Code) {
    if let Some(work) = &c.selected
        && let Some(id) = c.plain.transfer_sources.get(work)
        && c.open_tabs.iter().any(|key| {
            matches!(&key.0, Origin::Folder(root) if root == id)
                && c.buffers.get(key).is_some_and(Buffer::saveable)
        })
    {
        let enabled = current_lease(c, work).is_some();
        button(
            w,
            parent,
            c,
            "Copy unsaved folder drafts into editor",
            Action::CopyDrafts,
            enabled,
        );
    }
}

fn copy_drafts(w: &World, c: &mut Code) {
    if composing(w, c) {
        return;
    }
    let Some(work) = c.selected.clone() else {
        return;
    };
    let Some(id) = c.plain.transfer_sources.get(&work) else {
        return;
    };
    let Some(lease) = current_lease(c, &work).cloned() else {
        return;
    };
    let mut total = 0usize;
    let mut drafts = Vec::new();
    for from in &c.open_tabs {
        if !matches!(&from.0, Origin::Folder(root) if root == id) {
            continue;
        }
        let key = undertaking(&work, &from.1);
        let Some(buffer) = c.buffers.get(from).filter(|b| b.saveable()) else {
            continue;
        };
        if c.buffers
            .get(&key)
            .is_some_and(|b| b.dirty() || b.uncertain || b.remote.is_some())
            || c.busy("load", &key)
            || c.busy("save", &key)
        {
            continue;
        }
        total = total
            .saturating_add(buffer.baseline.content.len())
            .saturating_add(buffer.content.len());
        if drafts.len() == 32 || total > 16 * 1024 * 1024 {
            c.status = "Draft transfer is limited to 32 files and 16 MiB. Close other drafts after saving or copy smaller drafts first.".into();
            return;
        }
        drafts.push((
            key,
            DraftCopy {
                base: buffer.baseline.content.clone(),
                content: buffer.content.clone(),
            },
        ));
    }
    if drafts.is_empty() {
        c.status =
            "No eligible drafts to copy. Resolve conflicts and wait for pending reads or saves."
                .into();
        return;
    }
    for (key, draft) in drafts {
        c.enqueue(Operation::CopyFolderDraft {
            key,
            draft,
            lease: lease.clone(),
        });
    }
}

pub(super) fn apply_copy(
    w: &mut World,
    c: &mut Code,
    key: Key,
    draft: DraftCopy,
    lease: Lease,
    result: Result<Value, String>,
) {
    let Some(work) = key.0.work() else {
        return;
    };
    if current_lease(c, work) != Some(&lease) {
        c.status = "Editing ownership changed. Folder drafts remain unchanged.".into();
        return;
    }
    if c.buffers
        .get(&key)
        .is_some_and(|b| b.dirty() || b.uncertain || b.remote.is_some())
    {
        c.status = format!(
            "{} already has a draft in the undertaking; neither draft was changed.",
            key.1
        );
        return;
    }
    let source = match result.and_then(|value| super::source(&value, &key)) {
        Ok(source) if !source.readonly && source.content == draft.base => source,
        _ => {
            c.status = format!(
                "Could not copy {}: the undertaking must have a writable file matching the folder draft's base. Folder draft retained.",
                key.1
            );
            return;
        }
    };
    let mut target = new_buffer(source);
    target.content = draft.content;
    c.buffers.insert(key.clone(), target);
    c.open_tab(&key);
    if c.selected.as_deref() == Some(work) && c.key().is_none() {
        c.select_key(&key);
    }
    ensure_view(w, c, &key);
    c.status = format!(
        "Copied {} into the undertaking editor. Nothing was saved.",
        key.1
    );
}
