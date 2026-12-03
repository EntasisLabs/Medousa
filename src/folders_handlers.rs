//! Plain folders on the full workshop daemon. This surface does not create or
//! mutate Forge items, vault roots, or note journals.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode as Status};
use axum::routing::{delete, get, patch, post, put};
use axum::Json;
use medousa_types::folders::*;
use serde::Deserialize;

use crate::daemon::http::{DeclaredApiError, request_id_from};
use crate::daemon::route_policy::{BrowserPolicy, DeclaredRouter, RateLimitClass, RouteGroup, RoutePolicy};
use crate::request_principal::{Capability, PrincipalKind, RequestPrincipal};
use crate::vault::io::{VaultIoClass, vault_io};

use super::folders_fs::{FolderError, Protection, Result};
use super::folders_registry::{MAX_ROOTS, Registry};

const ROOTS: &str = "/v1/folders";
const ROOT: &str = "/v1/folders/{id}";
const BROWSE: &str = "/v1/folders/browse";
const TREE: &str = "/v1/folders/{id}/tree";
const FILE: &str = "/v1/folders/{id}/file";
const SMALL: usize = 64 * 1024;
const TEXT_JSON: usize = 6 * super::folders_text::MAX_BYTES + SMALL;

#[derive(Clone)]
pub struct FolderState(Arc<Inner>);

struct Inner {
    registry: Registry,
    workshop_registry_dirs: Vec<PathBuf>,
    protected_paths: Vec<PathBuf>,
    // Coordinate digest checks, writes, and revocations in this daemon. This
    // cannot provide CAS against another process editing the same directory.
    serial: Mutex<()>,
}

impl FolderState {
    pub fn for_daemon(data: PathBuf, forge: PathBuf) -> Self {
        // The canonical spelling is resolved inside the admitted IO worker.
        let default_data = crate::paths::default_medousa_data_dir();
        let protected_paths = vec![data.clone(), forge, default_data.clone(), crate::paths::medousa_config_dir()];
        Self(Arc::new(Inner {
            registry: Registry::new(data.clone()),
            workshop_registry_dirs: vec![default_data, data],
            protected_paths,
            serial: Mutex::new(()),
        }))
    }

    #[cfg(test)]
    fn new(data: PathBuf, protected_paths: Vec<PathBuf>) -> Self {
        Self(Arc::new(Inner {
            registry: Registry::new(data.clone()), workshop_registry_dirs: vec![data],
            protected_paths, serial: Mutex::new(()),
        }))
    }
}

fn policy(method: Method, path: &'static str, capability: Capability, body_limit: usize) -> RoutePolicy {
    let (group, rate_limit_class) = match capability {
        Capability::AdminRuntime => (RouteGroup::Administration, RateLimitClass::Administration),
        Capability::ContentRead => (RouteGroup::Portal, RateLimitClass::Read),
        _ => (RouteGroup::Portal, RateLimitClass::Mutation),
    };
    RoutePolicy { method, path, group, required_capability: Some(capability), bootstrap_public: false,
        browser_policy: BrowserPolicy::NativeOnly, body_limit, rate_limit_class }
}

pub fn surface() -> DeclaredRouter<FolderState> {
    use Capability::{AdminRuntime, ContentRead, ContentWrite};
    DeclaredRouter::default()
        .methods([
            (policy(Method::GET, ROOTS, ContentRead, 1024), get(roots)),
            (policy(Method::POST, ROOTS, AdminRuntime, SMALL), post(register)),
        ])
        .route(policy(Method::DELETE, ROOT, AdminRuntime, 1024), delete(forget))
        .route(policy(Method::GET, BROWSE, AdminRuntime, 1024), get(browse))
        .route(policy(Method::GET, TREE, ContentRead, 1024), get(tree))
        .methods([
            (policy(Method::GET, FILE, ContentRead, 1024), get(read)),
            (policy(Method::PUT, FILE, ContentWrite, TEXT_JSON), put(write)),
            (policy(Method::POST, FILE, ContentWrite, TEXT_JSON), post(create)),
            (policy(Method::PATCH, FILE, ContentWrite, SMALL), patch(move_entry)),
            (policy(Method::DELETE, FILE, ContentWrite, 1024), delete(trash)),
        ])
}

fn http(error: FolderError, headers: &HeaderMap) -> DeclaredApiError {
    let mut api = DeclaredApiError::from_status(error.status, error.message, request_id_from(headers));
    if let Some(digest) = error.current_digest {
        api.envelope.details = serde_json::json!({"current_digest": digest});
    }
    match error.status {
        Status::NOT_IMPLEMENTED => api.envelope.code = medousa_types::ERROR_UNAVAILABLE_FEATURE.into(),
        Status::UNSUPPORTED_MEDIA_TYPE => api.envelope.code = medousa_types::ERROR_INVALID_PARAMETER.into(),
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
    vault_io().run(class, move || {
        let result = match state.0.serial.lock() {
            Ok(_guard) => work(&state.0),
            Err(_) => Err(FolderError::new(Status::SERVICE_UNAVAILABLE, "folder IO lock unavailable")),
        };
        Ok(result)
    }).await.map_err(|_| http(FolderError::new(Status::SERVICE_UNAVAILABLE, "folder IO unavailable"), &headers))?
        .map_err(|error| http(error, &headers))
}

fn protection(state: &Inner) -> Result<Protection> {
    let mut paths = state.protected_paths.clone();
    for directory in &state.workshop_registry_dirs {
        paths.extend(super::folders_registry::other_local_workshop_paths(directory).map_err(FolderError::registry)?);
    }
    Protection::new(paths)
}

fn missing_root() -> FolderError {
    FolderError::new(Status::NOT_FOUND, "folder is not registered")
}

fn with_root<T>(state: &Inner, id: &str, f: impl FnOnce(super::folders_fs::Folder<'_>) -> Result<T>) -> Result<T> {
    let grants = state.registry.load().map_err(FolderError::registry)?;
    let grant = grants.iter().find(|grant| grant.root.id == id).ok_or_else(missing_root)?;
    f(protection(state)?.open(grant)?)
}

async fn roots(State(state): State<FolderState>, headers: HeaderMap) -> std::result::Result<Json<FolderRootsResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, |s| {
        let roots = s.registry.load().map_err(FolderError::registry)?.into_iter().map(|g| g.root).collect();
        Ok(Json(FolderRootsResponse { roots }))
    }).await
}

async fn register(State(state): State<FolderState>, headers: HeaderMap, Json(req): Json<FolderRegisterRequest>) -> std::result::Result<Json<FolderRoot>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        let mut grant = protection(s)?.admit(&req.path, req.label.clone())?;
        let mut grants = s.registry.load().map_err(FolderError::registry)?;
        if let Some(i) = grants.iter().position(|g| g.path() == grant.path()) {
            let previous = grants.remove(i);
            grant.root.id = previous.root.id;
            if req.label.is_none() { grant.root.label = previous.root.label; }
        } else if grants.len() == MAX_ROOTS {
            return Err(FolderError::new(Status::CONFLICT, "folder registry is full"));
        }
        let root = grant.root.clone();
        grants.insert(0, grant);
        s.registry.save(&grants).map_err(FolderError::registry)?;
        Ok(Json(root))
    }).await
}

async fn forget(State(state): State<FolderState>, Path(id): Path<String>, headers: HeaderMap) -> std::result::Result<Status, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        let mut grants = s.registry.load().map_err(FolderError::registry)?;
        let index = grants.iter().position(|g| g.root.id == id).ok_or_else(missing_root)?;
        grants.remove(index);
        s.registry.save(&grants).map_err(FolderError::registry)?;
        Ok(Status::NO_CONTENT)
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowseQuery { path: Option<String> }

async fn browse(State(state): State<FolderState>, Query(query): Query<BrowseQuery>, headers: HeaderMap) -> std::result::Result<Json<FolderBrowseResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, move |s| {
        let path = match query.path.filter(|p| !p.is_empty()) {
            Some(path) => path,
            None => dirs::home_dir().and_then(|p| p.into_os_string().into_string().ok()).ok_or_else(|| FolderError::new(Status::NOT_FOUND, "daemon home directory unavailable"))?,
        };
        protection(s)?.browse(&path).map(Json)
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TreeQuery { path: Option<String>, depth: Option<usize> }

async fn tree(State(state): State<FolderState>, Path(id): Path<String>, Query(query): Query<TreeQuery>, headers: HeaderMap) -> std::result::Result<Json<FolderTreeResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, move |s| {
        with_root(s, &id, |f| f.list(query.path.as_deref().unwrap_or(""), query.depth.unwrap_or(1), false)).map(Json)
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery { path: String }

async fn read(State(state): State<FolderState>, Extension(principal): Extension<RequestPrincipal>, Path(id): Path<String>, Query(query): Query<FileQuery>, headers: HeaderMap) -> std::result::Result<Json<FolderFileResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Scan, move |s| {
        let can_write = principal.capabilities().contains(Capability::ContentWrite);
        with_root(s, &id, |f| f.read(&query.path, can_write)).map(Json)
    }).await
}

fn writer(principal: &RequestPrincipal) -> Result<String> {
    if let Some(profile) = principal.profile_id().filter(|p| !p.trim().is_empty()) {
        return Ok(profile.to_owned());
    }
    if matches!(principal.kind(), PrincipalKind::LocalApp | PrincipalKind::Root) {
        return Ok(crate::user_profiles::resolve_workshop_active_profile_id());
    }
    crate::request_principal::personal_portal_workshop_owner(principal, crate::shared_mode::is_shared_mode())
        .ok_or_else(|| FolderError::new(Status::FORBIDDEN, "folder mutations require a bound profile"))
}

fn mutate<T>(state: &Inner, principal: &RequestPrincipal, id: &str, operation: &str, path: &str, work: impl FnOnce(super::folders_fs::Folder<'_>) -> Result<T>) -> Result<T> {
    let profile_id = writer(principal)?;
    let value = with_root(state, id, work)?;
    // Attributed by the authenticated profile, never by caller-supplied
    // headers or editable file metadata. Do not stamp source or call the vault.
    tracing::info!(%profile_id, folder_id = id, operation, path, "plain-folder file mutation");
    Ok(value)
}

async fn write(State(state): State<FolderState>, Extension(principal): Extension<RequestPrincipal>, Path(id): Path<String>, headers: HeaderMap, Json(req): Json<FolderWriteRequest>) -> std::result::Result<Json<FolderWriteResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(s, &principal, &id, "write", &req.path.clone(), |f| f.write(req)).map(Json)
    }).await
}

async fn create(State(state): State<FolderState>, Extension(principal): Extension<RequestPrincipal>, Path(id): Path<String>, headers: HeaderMap, Json(req): Json<FolderCreateRequest>) -> std::result::Result<(Status, Json<FolderPathResponse>), DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(s, &principal, &id, "create", &req.path.clone(), |f| f.create(req)).map(|r| (Status::CREATED, Json(r)))
    }).await
}

async fn move_entry(State(state): State<FolderState>, Extension(principal): Extension<RequestPrincipal>, Path(id): Path<String>, headers: HeaderMap, Json(req): Json<FolderMoveRequest>) -> std::result::Result<Json<FolderPathResponse>, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(s, &principal, &id, "move", &req.path.clone(), |f| f.move_entry(req)).map(Json)
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrashQuery { path: String, expected_digest: String }

async fn trash(State(state): State<FolderState>, Extension(principal): Extension<RequestPrincipal>, Path(id): Path<String>, Query(query): Query<TrashQuery>, headers: HeaderMap) -> std::result::Result<Status, DeclaredApiError> {
    run(state, headers, VaultIoClass::Mutation, move |s| {
        mutate(s, &principal, &id, "trash", &query.path, |f| f.trash(&query.path, &query.expected_digest))?;
        Ok(Status::NO_CONTENT)
    }).await
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
