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
use crate::request_principal::{Capability, PrincipalKind, RequestPrincipal, TransportClass};
use crate::vault_handlers::vault_admin_policy;

const CONNECTIONS: &str = "/v1/data/connections";
const CONNECTION: &str = "/v1/data/connections/{id}";
const RUN: &str = "/v1/data/run";
const GRANT: &str = "/v1/data/agent-grant";
const SAVED: &str = "/v1/data/saved-queries";
const RELOAD: &str = "/v1/data/reload-fixture";
const REFRESH: &str = "/v1/data/chart/refresh";
const CHECK: &str = "/v1/data/chart/check";
const CANCEL: &str = "/v1/data/cancel";

/// One service for the single workshop hosted by this daemon process.
pub fn workshop_service() -> Workbench {
    static SERVICE: std::sync::OnceLock<Workbench> = std::sync::OnceLock::new();
    SERVICE.get_or_init(Workbench::default).clone()
}

pub fn surface() -> DeclaredRouter<Workbench> {
    let read = |path| crate::daemon::route_policy::RoutePolicy {
        rate_limit_class: RateLimitClass::Read,
        ..vault_admin_policy(Method::POST, path, 2048)
    };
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
        .route(vault_admin_policy(Method::POST, GRANT, 2048), post(grant))
        .route(read(SAVED), post(saved))
        .route(
            vault_admin_policy(Method::PUT, SAVED, 2048),
            axum::routing::put(save),
        )
        .route(
            vault_admin_policy(Method::POST, RELOAD, 2048),
            post(reload_fixture),
        )
        .route(read(REFRESH), post(refresh))
        .route(read(CHECK), post(check))
}

pub(crate) fn owner(principal: &RequestPrincipal) -> Result<Caller, Error> {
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
            Error::Missing => (StatusCode::NOT_FOUND, "Data connection, saved query or snapshot not found"),
            Error::Busy => (
                StatusCode::CONFLICT,
                "Data Workbench is busy or has reached a connection limit",
            ),
            Error::InvalidFixture => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Select a closed, standalone disposable SQLite fixture",
            ),
            Error::FixtureChanged => (
                StatusCode::CONFLICT,
                "Fixture changed; reload it if updated in place, otherwise revoke and register again",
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
            Error::SqlServerConnect => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "SQL Server connection failed. Check network reachability, the server certificate, and the database login.",
            ),
            Error::SqlServerTls => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "SQL Server TLS handshake failed. Check the certificate and TLS configuration.",
            ),
            Error::SqlServerRejected => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "SQL Server could not return a supported result for a single read-only query",
            ),
            Error::PostgresConnect => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PostgreSQL connection failed. Check network reachability, the server certificate, and the database login.",
            ),
            Error::PostgresRejected => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PostgreSQL could not return a supported result for a single read-only query",
            ),
            Error::Unsupported => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "This operation is unavailable for this connection type",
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
    Json(req): Json<DataRegistration>,
) -> Result<Json<DataConnection>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    let result = match req {
        DataRegistration::Sqlite(req) => s.register(&caller, req).await,
        DataRegistration::SqlServer(req) if p.transport() == TransportClass::Loopback => {
            s.register_sql_server(&caller, req).await
        }
        DataRegistration::Network(DataNetworkRegistration::Postgresql(req))
            if p.transport() == TransportClass::Loopback =>
        {
            s.register_postgres(&caller, req).await
        }
        DataRegistration::SqlServer(_) | DataRegistration::Network(_) => Err(Error::Denied),
    };
    reply(result, &headers)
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
type PrivateReply<T> =
    Result<([(axum::http::header::HeaderName, &'static str); 1], Json<T>), DeclaredApiError>;

fn private_reply<T>(result: Result<T, Error>, headers: &HeaderMap) -> PrivateReply<T> {
    reply(result, headers).map(|json| ([(axum::http::header::CACHE_CONTROL, "no-store")], json))
}

async fn run(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataRunRequest>,
) -> PrivateReply<DataResult> {
    let Json(caller) = reply(owner(&p), &headers)?;
    private_reply(s.run(&caller, req).await, &headers)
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

async fn grant(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataAgentGrant>,
) -> Result<Json<DataChanged>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    reply(s.set_agent_grant(&caller, req), &headers)
}

async fn saved(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataConnectionRequest>,
) -> Result<Json<DataSavedQueries>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    reply(s.saved_queries(&caller, &req.connection_id), &headers)
}

async fn save(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataConnectionRequest>,
) -> Result<Json<DataSavedQuery>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    reply(s.save_weekly(&caller, &req.connection_id).await, &headers)
}

async fn reload_fixture(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataConnectionRequest>,
) -> Result<Json<DataChanged>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    reply(
        s.reload_fixture(&caller, &req.connection_id).await,
        &headers,
    )
}

async fn refresh(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataChartRefresh>,
) -> PrivateReply<DataChart> {
    let Json(caller) = reply(owner(&p), &headers)?;
    private_reply(s.refresh_chart(&caller, req).await, &headers)
}

async fn check(
    State(s): State<Workbench>,
    Extension(p): Extension<RequestPrincipal>,
    headers: HeaderMap,
    Json(req): Json<DataChartCheck>,
) -> Result<Json<DataChanged>, DeclaredApiError> {
    let Json(caller) = reply(owner(&p), &headers)?;
    reply(s.check_chart(&caller, req), &headers)
}

#[cfg(test)]
mod tests {
    use super::*;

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
