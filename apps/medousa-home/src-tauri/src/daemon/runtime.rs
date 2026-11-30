use crate::daemon::types::{
    ContinuationStatusResponse, DaemonStatsResponse, DeliveryHealthResponse,
    RuntimeConfigCommandRequest, RuntimeConfigCommandResponse, RuntimeDefaultsResponse,
    StageRouteCommandRequest, StageRouteCommandResponse,
};
use crate::medousa_paths::TuiDefaultsDto;
use tauri::State;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeWorkerConfigDto {
    pub max_in_flight: usize,
    pub agents: usize,
    pub scheduled: usize,
    pub delivery: usize,
    pub maintenance: usize,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ExecutionTargetInventoryEntryDto {
    pub runtime_id: String,
    pub label: String,
    pub capabilities: std::collections::BTreeSet<String>,
    pub platform: Option<String>,
    pub architecture: Option<String>,
    pub region: Option<String>,
    pub user_selectable: bool,
    pub agent_selectable: bool,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ExecutionTargetInventoryDto {
    pub schema_version: u32,
    pub parent_runtime_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_runtime_id: Option<String>,
    pub targets: Vec<ExecutionTargetInventoryEntryDto>,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
struct RuntimeWorkerConfigWire {
    max_in_flight: usize,
    agents: usize,
    scheduled: usize,
    delivery: usize,
    maintenance: usize,
}

impl From<RuntimeWorkerConfigWire> for RuntimeWorkerConfigDto {
    fn from(value: RuntimeWorkerConfigWire) -> Self {
        Self {
            max_in_flight: value.max_in_flight,
            agents: value.agents,
            scheduled: value.scheduled,
            delivery: value.delivery,
            maintenance: value.maintenance,
        }
    }
}

impl From<RuntimeWorkerConfigDto> for RuntimeWorkerConfigWire {
    fn from(value: RuntimeWorkerConfigDto) -> Self {
        Self {
            max_in_flight: value.max_in_flight,
            agents: value.agents,
            scheduled: value.scheduled,
            delivery: value.delivery,
            maintenance: value.maintenance,
        }
    }
}

use super::sdk::{client_for_request as client, sdk_error};
use super::window_request::WorkshopRequest;
use super::workshop_http;

#[tauri::command]
pub async fn runtime_get_stats(
    state: WorkshopRequest,
    _embedded_state: State<'_, crate::embedded_daemon::EmbeddedDaemonState>,
) -> Result<DaemonStatsResponse, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if let Some(client) = _embedded_state.client_if_active().await? {
        return client
            .runtime_stats()
            .await
            .map_err(|error| format!("embedded runtime stats: {error:#}"));
    }
    workshop_http::get_json(&state, "/v1/stats").await
}

#[tauri::command]
pub async fn runtime_get_execution_targets(
    state: WorkshopRequest,
    _embedded_state: State<'_, crate::embedded_daemon::EmbeddedDaemonState>,
) -> Result<ExecutionTargetInventoryDto, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if let Some(client) = _embedded_state.client_if_active().await? {
        let inventory = client
            .execution_target_inventory()
            .await
            .map_err(|error| format!("embedded execution targets: {error:#}"))?;
        return serde_json::from_value(
            serde_json::to_value(inventory).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string());
    }
    workshop_http::get_json(&state, "/v1/execution-targets").await
}

#[tauri::command]
pub async fn runtime_list_workers(_state: WorkshopRequest) -> Result<serde_json::Value, String> {
    crate::workshop_transport::workshop_get_json(
        &crate::active_workshop::personal_transport_config()?,
        "/v1/workers",
    )
    .await
}

#[tauri::command]
pub async fn runtime_pair_worker(
    _state: WorkshopRequest,
    pairing_url: String,
    worker_url: Option<String>,
    label: Option<String>,
) -> Result<serde_json::Value, String> {
    crate::workshop_transport::workshop_post_json(
        &crate::active_workshop::personal_transport_config()?,
        "/v1/workers/pair",
        &serde_json::json!({
            "pairingUrl": pairing_url,
            "daemonUrl": worker_url,
            "label": label,
        }),
    )
    .await
}

#[tauri::command]
pub async fn runtime_remove_worker(
    _state: WorkshopRequest,
    worker_id: String,
) -> Result<(), String> {
    let _: serde_json::Value = crate::workshop_transport::workshop_delete_json(
        &crate::active_workshop::personal_transport_config()?,
        &format!("/v1/workers/{worker_id}"),
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn runtime_rename_worker(
    _state: WorkshopRequest,
    worker_id: String,
    label: String,
) -> Result<serde_json::Value, String> {
    crate::workshop_transport::workshop_put_json(
        &crate::active_workshop::personal_transport_config()?,
        &format!("/v1/workers/{worker_id}"),
        &serde_json::json!({ "label": label }),
    )
    .await
}

#[tauri::command]
pub async fn runtime_select_worker(
    _state: WorkshopRequest,
    runtime_id: Option<String>,
) -> Result<serde_json::Value, String> {
    crate::workshop_transport::workshop_put_json(
        &crate::active_workshop::personal_transport_config()?,
        "/v1/workers/default",
        &serde_json::json!({ "runtimeId": runtime_id }),
    )
    .await
}

#[tauri::command]
pub async fn runtime_get_tui_defaults(state: WorkshopRequest) -> Result<TuiDefaultsDto, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if matches!(
        state.target().await?,
        crate::active_workshop::ActiveWorkshopTarget::EmbeddedPersonal
    ) {
        return crate::embedded_daemon::normalize_inference_defaults(
            crate::medousa_paths::load_tui_defaults(),
        );
    }
    let value: serde_json::Value =
        workshop_http::get_json(&state, "/v1/runtime/tui-defaults").await?;
    Ok(crate::medousa_paths::tui_defaults_dto_from_value(&value))
}

#[tauri::command]
pub async fn runtime_put_tui_defaults(
    state: WorkshopRequest,
    _embedded_state: State<'_, crate::embedded_daemon::EmbeddedDaemonState>,
    dto: TuiDefaultsDto,
) -> Result<(), String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if matches!(
        state.target().await?,
        crate::active_workshop::ActiveWorkshopTarget::EmbeddedPersonal
    ) {
        _embedded_state.validate_inference_defaults(&dto)?;
        let previous = crate::medousa_paths::load_tui_defaults();
        crate::medousa_paths::persist_tui_defaults(dto.clone())?;
        if let Err(error) = _embedded_state.reconfigure_active(&dto).await {
            let _ = crate::medousa_paths::persist_tui_defaults(previous.clone());
            let _ = _embedded_state.reconfigure_active(&previous).await;
            return Err(error);
        }
        return Ok(());
    }
    state.config().await?;
    let _write = super::preferences::WRITE_GATE.lock().await;
    let body = crate::medousa_paths::tui_defaults_value_from_dto(&dto);
    let _: serde_json::Value =
        workshop_http::put_json(&state, "/v1/runtime/tui-defaults", &body).await?;
    Ok(())
}

#[tauri::command]
pub async fn migrate_global_tui_defaults_to_engine(state: WorkshopRequest) -> Result<bool, String> {
    let crate::active_workshop::ActiveWorkshopTarget::Transport { workshop, .. } =
        state.target().await?
    else {
        return Ok(false);
    };
    if workshop.kind != "local" {
        return Ok(false);
    }
    let legacy = crate::medousa_paths::global_host_tui_defaults_path();
    let marker = crate::medousa_paths::global_host_tui_defaults_migrated_marker();
    if marker.is_file() {
        return Ok(false);
    }
    let raw = match std::fs::read_to_string(&legacy) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(format!("Read legacy defaults: {err}")),
    };
    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|err| format!("legacy defaults invalid: {err}"))?;
    // Ask the daemon that owns the actual data root. It atomically creates only
    // missing defaults, so shared paths, aliases and redirected roots need no
    // client-side path guess. Never move the legacy file (it may be live).
    let imported: bool =
        workshop_http::post_json(&state, "/v1/runtime/tui-defaults/import", &value).await?;
    crate::medousa_paths::mark_host_tui_defaults_migration(&marker)?;
    Ok(imported)
}

#[tauri::command]
pub async fn runtime_get_defaults(
    state: WorkshopRequest,
) -> Result<RuntimeDefaultsResponse, String> {
    workshop_http::get_json(&state, "/v1/runtime/defaults").await
}

#[tauri::command]
pub async fn runtime_get_worker_config(
    state: WorkshopRequest,
) -> Result<RuntimeWorkerConfigDto, String> {
    let config: RuntimeWorkerConfigWire =
        workshop_http::get_json(&state, "/v1/runtime/workers").await?;
    Ok(config.into())
}

#[tauri::command]
pub async fn runtime_put_worker_config(
    state: WorkshopRequest,
    config: RuntimeWorkerConfigDto,
) -> Result<RuntimeWorkerConfigDto, String> {
    let body: RuntimeWorkerConfigWire = config.into();
    let saved: RuntimeWorkerConfigWire =
        workshop_http::put_json(&state, "/v1/runtime/workers", &body).await?;
    Ok(saved.into())
}

#[tauri::command]
pub async fn runtime_get_delivery_status(
    state: WorkshopRequest,
    _embedded_state: State<'_, crate::embedded_daemon::EmbeddedDaemonState>,
) -> Result<DeliveryHealthResponse, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if let Some(client) = _embedded_state.client_if_active().await? {
        return client
            .runtime_delivery_status()
            .await
            .map_err(|error| format!("embedded delivery stats: {error:#}"));
    }
    workshop_http::get_json(&state, "/v1/delivery/status").await
}

#[tauri::command]
pub async fn runtime_get_continuation_status(
    state: WorkshopRequest,
    _embedded_state: State<'_, crate::embedded_daemon::EmbeddedDaemonState>,
) -> Result<ContinuationStatusResponse, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if let Some(client) = _embedded_state.client_if_active().await? {
        return client
            .runtime_continuation_status()
            .map_err(|error| format!("embedded continuation stats: {error:#}"));
    }
    workshop_http::get_json(&state, "/v1/continuations/status").await
}

#[tauri::command]
pub async fn runtime_config_command(
    state: WorkshopRequest,
    _embedded_state: State<'_, crate::embedded_daemon::EmbeddedDaemonState>,
    request: RuntimeConfigCommandRequest,
) -> Result<RuntimeConfigCommandResponse, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if matches!(
        state.target().await?,
        crate::active_workshop::ActiveWorkshopTarget::EmbeddedPersonal
    ) {
        let response =
            medousa::runtime_config_command_runtime::execute_runtime_config_command(request)
                .map_err(|error| format!("embedded runtime config command: {error:#}"))?;
        if response.should_apply_settings {
            let mut defaults = crate::medousa_paths::load_tui_defaults();
            defaults.provider = Some(response.next_draft_provider.clone());
            defaults.model = Some(response.next_draft_model.clone());
            _embedded_state.validate_inference_defaults(&defaults)?;
        }
        return Ok(response);
    }
    client(&state)
        .await?
        .runtime()
        .config_command(&request)
        .await
        .map_err(sdk_error)
}

#[tauri::command]
pub async fn runtime_stage_route_command(
    state: WorkshopRequest,
    request: StageRouteCommandRequest,
) -> Result<StageRouteCommandResponse, String> {
    client(&state)
        .await?
        .runtime()
        .stage_route_command(&request)
        .await
        .map_err(sdk_error)
}
