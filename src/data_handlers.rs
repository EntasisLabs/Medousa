//! Workshop Data Workbench, intentionally unavailable to general content readers.
#![allow(clippy::result_large_err)]

use axum::{
    Json,
    extract::{Extension, Path, State},
    http::{HeaderMap, Method, StatusCode},
    routing::{delete, get, post},
};
use medousa_data::{Caller, Error, Workbench};
use medousa_types::data::*;

use crate::daemon::{
    http::{DeclaredApiError, request_id_from},
    route_policy::{DeclaredRouter, RateLimitClass},
};
use crate::request_principal::{Capability, PrincipalKind, RequestPrincipal};
use crate::vault_handlers::vault_admin_policy;

const CONNECTIONS: &str = "/v1/data/connections";
const CONNECTION: &str = "/v1/data/connections/{id}";
const RUN: &str = "/v1/data/run";
const CANCEL: &str = "/v1/data/cancel";

pub fn surface() -> DeclaredRouter<Workbench> {
    DeclaredRouter::default()
        .methods([
            (
                vault_admin_policy(Method::GET, CONNECTIONS, 1024),
                get(list),
            ),
            (
                vault_admin_policy(Method::POST, CONNECTIONS, 24 * 1024),
                post(register),
            ),
        ])
        .route(
            vault_admin_policy(Method::DELETE, CONNECTION, 1024),
            delete(revoke),
        )
        .route(
            crate::daemon::route_policy::RoutePolicy {
                rate_limit_class: RateLimitClass::Read,
                ..vault_admin_policy(Method::POST, RUN, 64 * 1024)
            },
            post(run),
        )
        .route(vault_admin_policy(Method::POST, CANCEL, 1024), post(cancel))
}

fn owner(principal: &RequestPrincipal) -> Result<Caller, Error> {
    // No shared-mode or ambient profile fallback. Only a co-located app, or
    // the existing personal Portal operator identity, can manage fixtures.
    if principal.capabilities().contains(Capability::AdminRuntime)
        && (principal.kind() == PrincipalKind::LocalApp
            || crate::request_principal::personal_portal_workshop_owner(
                principal,
                crate::shared_mode::is_shared_mode(),
            )
            .is_some())
    {
        Ok(Caller::Owner)
    } else {
        Err(Error::Denied)
    }
}

fn reply<T>(result: Result<T, Error>, headers: &HeaderMap) -> Result<Json<T>, DeclaredApiError> {
    result.map(Json).map_err(|err| {
        let (status, message) = match err {
            Error::Denied => (StatusCode::FORBIDDEN, "Data Workbench access denied"),
            Error::Missing => (StatusCode::NOT_FOUND, "Data connection not found"),
            Error::Busy => (
                StatusCode::CONFLICT,
                "Data Workbench is busy or already has a registered fixture",
            ),
            Error::InvalidFixture => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Select a closed, standalone disposable SQLite fixture",
            ),
            Error::FixtureChanged => (
                StatusCode::CONFLICT,
                "Fixture changed; revoke and register it again",
            ),
            Error::InvalidRequest => (StatusCode::BAD_REQUEST, "Invalid Data Workbench request"),
            Error::Cancelled => (StatusCode::CONFLICT, "Query cancelled"),
            Error::Timeout => (
                StatusCode::REQUEST_TIMEOUT,
                "Query exceeded its execution deadline",
            ),
            Error::Rejected => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "SQLite rejected the statement or exceeded a SQLite limit",
            ),
            Error::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Data Workbench unavailable",
            ),
        };
        DeclaredApiError::from_status(status, message, request_id_from(headers))
    })
}

async fn list(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
) -> Result<Json<DataConnections>, DeclaredApiError> {
    reply(owner(&p).and_then(|caller| s.list(&caller)), &headers)
}
async fn register(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataRegisterRequest>,
) -> Result<Json<DataConnection>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    reply(s.register(&caller, req).await, &headers)
}
async fn revoke(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<DataChanged>, DeclaredApiError> {
    reply(
        owner(&p).and_then(|caller| s.revoke(&caller, &id)),
        &headers,
    )
}
async fn run(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataRunRequest>,
) -> Result<Json<DataResult>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    reply(s.run(&caller, req).await, &headers)
}
async fn cancel(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataCancelRequest>,
) -> Result<Json<DataChanged>, DeclaredApiError> {
    reply(
        owner(&p).and_then(|caller| s.cancel(&caller, req)),
        &headers,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request_principal::TransportClass;

    #[test]
    fn owner_boundary_never_inherits_worker_or_member_access() {
        let local = RequestPrincipal::local_app("test-app".into(), TransportClass::Loopback);
        assert_eq!(owner(&local), Ok(Caller::Owner));
        for principal in [
            RequestPrincipal::anonymous(TransportClass::Loopback),
            RequestPrincipal::worker("owner"),
            RequestPrincipal::continuation("owner"),
            RequestPrincipal::portal_for_test(Some("member"), false),
        ] {
            assert_eq!(owner(&principal), Err(Error::Denied));
        }
    }
}
