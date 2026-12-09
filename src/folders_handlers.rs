//! Plain folders on the full workshop daemon. This surface does not create or
//! mutate Forge items, vault roots, or note journals.
// Declared API errors carry a whole response, as every route returns them.
#![allow(clippy::result_large_err)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode as Status};
use axum::routing::{delete, get, patch, post, put};
use medousa_types::folders::*;
use serde::Deserialize;

use crate::daemon::http::{DeclaredApiError, request_id_from};
use crate::daemon::route_policy::DeclaredRouter;
use crate::request_principal::{Capability, PrincipalKind, RequestPrincipal};
use crate::vault::io::{VaultIoClass, vault_io};
use crate::vault_handlers::{
    vault_admin_policy as admin_policy, vault_read_policy as read_policy,
    vault_write_policy as write_policy,
};

use super::folders_fs::{FolderError, Protection, Result};
use super::folders_registry::{MAX_ROOTS, Mutation, Outcome, Registry};

const ROOTS: &str = "/v1/folders";
const ROOT: &str = "/v1/folders/{id}";
const BROWSE: &str = "/v1/folders/browse";
const TREE: &str = "/v1/folders/{id}/tree";
const FILE: &str = "/v1/folders/{id}/file";
const INDEX: &str = "/v1/folders/{id}/index";
const SEARCH: &str = "/v1/folders/{id}/search";
const STREAM: &str = "/v1/folders/{id}/stream";
#[path = "folders_stream.rs"]
mod stream;

const SMALL: usize = 64 * 1024;
const TEXT_JSON: usize = 6 * super::folders_text::MAX_BYTES + SMALL;

#[derive(Clone)]
pub struct FolderState(Arc<Inner>);

struct Inner {
    registry: Registry,
    workshop_registry_dirs: Vec<PathBuf>,
    protected_paths: Vec<PathBuf>,
    // Coordinate digest checks, writes, and revocations in this daemon. Reads
    // and scans never take it: registry files are replaced atomically. This
    // cannot provide CAS against another process editing the same directory.
    serial: Mutex<()>,
    stream_slots: Arc<tokio::sync::Semaphore>,
    shared_mode: fn() -> bool,
}

impl FolderState {
    pub fn for_daemon(data: PathBuf, forge: PathBuf) -> Self {
        // The canonical spelling is resolved inside the admitted IO worker.
        let default_data = crate::paths::default_medousa_data_dir();
        let protected_paths = vec![
            data.clone(),
            forge,
            default_data.clone(),
            crate::paths::medousa_config_dir(),
        ];
        Self(Arc::new(Inner {
            registry: Registry::new(data.clone()),
            workshop_registry_dirs: vec![default_data, data],
            protected_paths,
            serial: Mutex::new(()),
            stream_slots: Arc::new(tokio::sync::Semaphore::new(32)),
            shared_mode: crate::shared_mode::is_shared_mode,
        }))
    }

    #[cfg(test)]
    fn new(data: PathBuf, protected_paths: Vec<PathBuf>) -> Self {
        Self(Arc::new(Inner {
            registry: Registry::new(data.clone()),
            workshop_registry_dirs: vec![data],
            protected_paths,
            serial: Mutex::new(()),
            stream_slots: Arc::new(tokio::sync::Semaphore::new(32)),
            shared_mode: || true,
        }))
    }
}

pub fn surface() -> DeclaredRouter<FolderState> {
    DeclaredRouter::default()
        .methods([
            (read_policy(ROOTS), get(roots)),
            (admin_policy(Method::POST, ROOTS, SMALL), post(register)),
        ])
        .route(admin_policy(Method::DELETE, ROOT, 1024), delete(forget))
        .route(admin_policy(Method::GET, BROWSE, 1024), get(browse))
        .route(read_policy(TREE), get(tree))
        .route(read_policy(INDEX), get(index))
        .route(read_policy(SEARCH), get(search))
        .route(
            crate::daemon::route_policy::RoutePolicy {
                rate_limit_class: crate::daemon::route_policy::RateLimitClass::Stream,
                ..read_policy(STREAM)
            },
            get(stream::changes),
        )
        .methods([
            (read_policy(FILE), get(read)),
            (write_policy(Method::PUT, FILE, TEXT_JSON), put(write)),
            (write_policy(Method::POST, FILE, TEXT_JSON), post(create)),
            (write_policy(Method::PATCH, FILE, SMALL), patch(move_entry)),
            (write_policy(Method::DELETE, FILE, 1024), delete(trash)),
        ])
}

fn http(error: FolderError, headers: &HeaderMap) -> DeclaredApiError {
    let mut api =
        DeclaredApiError::from_status(error.status, error.message, request_id_from(headers));
    if let Some(digest) = error.current_digest {
        api.envelope.details = serde_json::json!({"current_digest": digest});
    }
    match error.status {
        Status::NOT_IMPLEMENTED => {
            api.envelope.code = medousa_types::ERROR_UNAVAILABLE_FEATURE.into()
        }
        Status::UNSUPPORTED_MEDIA_TYPE => {
            api.envelope.code = medousa_types::ERROR_INVALID_PARAMETER.into()
        }
        _ => {}
    }
    api
}

async fn run<T: Send + 'static>(
    state: FolderState,
    headers: HeaderMap,
    class: VaultIoClass,
    work: impl FnOnce(&Inner) -> Result<T> + Send + 'static,
) -> std::result::Result<T, DeclaredApiError> {
    vault_io()
        .run(class, move || {
            if class != VaultIoClass::Mutation {
                return Ok(work(&state.0));
            }
            Ok(match state.0.serial.lock() {
                Ok(_guard) => work(&state.0),
                Err(_) => Err(FolderError::new(
                    Status::SERVICE_UNAVAILABLE,
                    "folder IO lock unavailable",
                )),
            })
        })
        .await
        .map_err(|_| {
            http(
                FolderError::new(Status::SERVICE_UNAVAILABLE, "folder IO unavailable"),
                &headers,
            )
        })?
        .map_err(|error| http(error, &headers))
}

fn protection(state: &Inner) -> Result<Protection> {
    let mut paths = state.protected_paths.clone();
    for directory in &state.workshop_registry_dirs {
        paths.extend(
            super::folders_registry::other_local_workshop_paths(directory)
                .map_err(FolderError::registry)?,
        );
    }
    Protection::new(paths)
}

fn missing_root() -> FolderError {
    FolderError::new(Status::NOT_FOUND, "folder is not registered")
}

fn with_root<T>(
    state: &Inner,
    id: &str,
    f: impl FnOnce(super::folders_fs::Folder<'_>) -> Result<T>,
) -> Result<T> {
    let grants = state.registry.load().map_err(FolderError::registry)?;
    let grant = grants
        .iter()
        .find(|grant| grant.root.id == id)
        .ok_or_else(missing_root)?;
    f(protection(state)?.open(grant)?)
}

async fn roots(
    State(state): State<FolderState>,
    headers: HeaderMap,
) -> std::result::Result<Json<FolderRootsResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, |s| {
        let roots = s
            .registry
            .load()
            .map_err(FolderError::registry)?
            .into_iter()
            .map(|g| g.root)
            .collect();
        Ok(Json(FolderRootsResponse { roots }))
    })
    .await
}

async fn register(
    State(state): State<FolderState>,
    headers: HeaderMap,
    Json(req): Json<FolderRegisterRequest>,
) -> std::result::Result<Json<FolderRoot>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        let mut grant = protection(s)?.admit(&req.path, req.label.clone())?;
        let mut grants = s.registry.load().map_err(FolderError::registry)?;
        if let Some(i) = grants.iter().position(|g| g.path() == grant.path()) {
            let previous = grants.remove(i);
            grant.root.id = previous.root.id;
            if req.label.is_none() {
                grant.root.label = previous.root.label;
            }
        } else if grants.len() == MAX_ROOTS {
            return Err(FolderError::new(
                Status::CONFLICT,
                "folder registry is full",
            ));
        }
        let root = grant.root.clone();
        grants.insert(0, grant);
        s.registry.save(&grants).map_err(FolderError::registry)?;
        Ok(Json(root))
    })
    .await
}

async fn forget(
    State(state): State<FolderState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> std::result::Result<Status, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        let mut grants = s.registry.load().map_err(FolderError::registry)?;
        let index = grants
            .iter()
            .position(|g| g.root.id == id)
            .ok_or_else(missing_root)?;
        grants.remove(index);
        s.registry.save(&grants).map_err(FolderError::registry)?;
        Ok(Status::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowseQuery {
    path: Option<String>,
}

async fn browse(
    State(state): State<FolderState>,
    Query(query): Query<BrowseQuery>,
    headers: HeaderMap,
) -> std::result::Result<Json<FolderBrowseResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, move |s| {
        let path = match query.path.filter(|p| !p.is_empty()) {
            Some(path) => path,
            None => dirs::home_dir()
                .and_then(|p| p.into_os_string().into_string().ok())
                .ok_or_else(|| {
                    FolderError::new(Status::NOT_FOUND, "daemon home directory unavailable")
                })?,
        };
        protection(s)?.browse(&path).map(Json)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TreeQuery {
    path: Option<String>,
    depth: Option<usize>,
}

async fn tree(
    State(state): State<FolderState>,
    Path(id): Path<String>,
    Query(query): Query<TreeQuery>,
    headers: HeaderMap,
) -> std::result::Result<Json<FolderTreeResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, move |s| {
        with_root(s, &id, |f| {
            f.list(
                query.path.as_deref().unwrap_or(""),
                query.depth.unwrap_or(1),
                false,
            )
        })
        .map(Json)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    path: String,
}

async fn read(
    State(state): State<FolderState>,
    Extension(principal): Extension<RequestPrincipal>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
    headers: HeaderMap,
) -> std::result::Result<Json<FolderFileResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, move |s| {
        let can_write = principal.capabilities().contains(Capability::ContentWrite)
            && writer(&principal, (s.shared_mode)()).is_ok();
        with_root(s, &id, |f| f.read(&query.path, can_write)).map(Json)
    })
    .await
}

fn writer(principal: &RequestPrincipal, shared_mode: bool) -> Result<String> {
    if let Some(profile) = principal.profile_id().filter(|p| !p.trim().is_empty()) {
        return Ok(profile.to_owned());
    }
    if principal.kind() == PrincipalKind::LocalApp {
        return Ok(crate::user_profiles::resolve_workshop_active_profile_id());
    }
    crate::request_principal::personal_portal_workshop_owner(principal, shared_mode).ok_or_else(
        || {
            FolderError::new(
                Status::FORBIDDEN,
                "folder mutations require a bound profile",
            )
        },
    )
}

fn mutate<T>(
    state: &Inner,
    principal: &RequestPrincipal,
    id: &str,
    operation: &str,
    path: &str,
    destination: Option<&str>,
    work: impl FnOnce(super::folders_fs::Folder<'_>) -> Result<T>,
) -> Result<T> {
    let profile_id = writer(principal, (state.shared_mode)())?;
    super::folders_fs::validate_file_path(path)?;
    if let Some(destination) = destination {
        super::folders_fs::validate_file_path(destination)?;
    }
    with_root(state, id, |folder| {
        // Persist the authenticated attribution before external filesystem IO.
        // A crash, lost acknowledgment or post-publish IO failure is not proof
        // of rollback; pending/unconfirmed records must never imply success.
        let events = state
            .registry
            .begin(Mutation {
                profile_id,
                folder_id: id.to_owned(),
                operation: operation.to_owned(),
                path: path.to_owned(),
                destination: destination.map(str::to_owned),
                started_at: chrono::Utc::now(),
                outcome: Outcome::Pending,
            })
            .map_err(FolderError::registry)?;
        let result = work(folder);
        let confirmation = state.registry.finish(
            events,
            if result.is_ok() {
                Outcome::Completed
            } else {
                Outcome::Unconfirmed
            },
        );
        if let Err(error) = confirmation {
            let error = FolderError::registry(error);
            if result.is_ok() {
                return Err(FolderError::new(
                    error.status,
                    "folder operation applied but attribution confirmation failed; re-read before retrying",
                ));
            }
        }
        result
    })
}

async fn write(
    State(state): State<FolderState>,
    Extension(principal): Extension<RequestPrincipal>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FolderWriteRequest>,
) -> std::result::Result<Json<FolderWriteResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(s, &principal, &id, "write", &req.path.clone(), None, |f| {
            f.write(req)
        })
        .map(Json)
    })
    .await
}

async fn create(
    State(state): State<FolderState>,
    Extension(principal): Extension<RequestPrincipal>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FolderCreateRequest>,
) -> std::result::Result<(Status, Json<FolderPathResponse>), DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(s, &principal, &id, "create", &req.path.clone(), None, |f| {
            f.create(req)
        })
        .map(|r| (Status::CREATED, Json(r)))
    })
    .await
}

async fn move_entry(
    State(state): State<FolderState>,
    Extension(principal): Extension<RequestPrincipal>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FolderMoveRequest>,
) -> std::result::Result<Json<FolderPathResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(
            s,
            &principal,
            &id,
            "move",
            &req.path.clone(),
            Some(&req.destination.clone()),
            |f| f.move_entry(req),
        )
        .map(Json)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrashQuery {
    path: String,
    // Optional: folders and binary files have no digest a client could hold.
    expected_digest: Option<String>,
}

async fn trash(
    State(state): State<FolderState>,
    Extension(principal): Extension<RequestPrincipal>,
    Path(id): Path<String>,
    Query(query): Query<TrashQuery>,
    headers: HeaderMap,
) -> std::result::Result<Status, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(s, &principal, &id, "trash", &query.path, None, |f| {
            f.trash(&query.path, query.expected_digest.as_deref())
        })?;
        Ok(Status::NO_CONTENT)
    })
    .await
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;

async fn index(
    State(state): State<FolderState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> std::result::Result<Json<FolderIndexResponse>, DeclaredApiError> {
    // Whole-folder walks use their own workers so they cannot hold up reads.
    run(state, headers, VaultIoClass::SearchRebuild, move |s| {
        with_root(s, &id, |folder| folder.index())
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct FindQuery {
    q: String,
    glob: Option<String>,
    #[serde(default)]
    case: bool,
    #[serde(default)]
    regex: bool,
}

async fn search(
    State(state): State<FolderState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<FindQuery>,
) -> std::result::Result<Json<FolderSearchResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::SearchRebuild, move |s| {
        with_root(s, &id, |folder| {
            folder.find_text(&query.q, query.glob.as_deref(), query.case, query.regex)
        })
    })
    .await
    .map(Json)
}

/// Resolve only an existing regular document under a current folder grant.
pub(crate) async fn language_document(
    id: String,
    path: String,
) -> std::result::Result<(PathBuf, PathBuf), DeclaredApiError> {
    let state = FolderState::for_daemon(
        crate::paths::medousa_data_dir(),
        crate::daemon::forge_host::forge_root(),
    );
    run(state, HeaderMap::new(), VaultIoClass::Scan, move |s| {
        with_root(s, &id, |f| f.language_document(&path))
    })
    .await
}

pub(crate) fn valid_reference_path(path: &str) -> bool {
    crate::folders_fs::validate_file_path(path).is_ok()
}

pub(crate) async fn read_reference(
    id: String,
    path: String,
) -> std::result::Result<String, DeclaredApiError> {
    let state = FolderState::for_daemon(
        crate::paths::medousa_data_dir(),
        crate::daemon::forge_host::forge_root(),
    );
    run(state, HeaderMap::new(), VaultIoClass::Scan, move |s| {
        with_root(s, &id, |f| match f.read(&path, false)? {
            FolderFileResponse::Text { content, .. } => Ok(content),
            _ => Err(FolderError::new(
                axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Folder reference is not bounded text",
            )),
        })
    })
    .await
}
