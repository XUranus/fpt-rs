//! ProtectManager REST API.

use crate::agent::{BackupFormatArg, BackupTaskSpec, TaskRequest};
use crate::protect_manager::{
    CreateHost, CreateProtection, CreateSla, Host, JobRecord, Protection, Sla, UpdateHost,
    UpdateProtection, UpdateSla,
};
use axum::{
    extract::{Path, State},
    Json,
};

use super::{spawn_task, ApiError, AppState, CreateTaskResponse};

fn pm(state: &AppState) -> Result<&crate::protect_manager::PmStore, ApiError> {
    state
        .config
        .pm
        .as_ref()
        .ok_or_else(|| ApiError::server("ProtectManager is not enabled"))
}

pub(super) fn spec_for_protection(
    protection: &Protection,
    agent_url: Option<String>,
) -> BackupTaskSpec {
    BackupTaskSpec {
        source: protection.source.clone(),
        target: protection.target.clone(),
        agent_url,
        protection_id: Some(protection.id.clone()),
        retention_secs: protection.retention_secs,
        format: match protection.format.as_str() {
            "aggregated" | "aggr" => BackupFormatArg::Aggregated,
            _ => BackupFormatArg::Common,
        },
        ..BackupTaskSpec::default()
    }
}

pub(super) async fn create_host(
    State(state): State<AppState>,
    Json(request): Json<CreateHost>,
) -> Result<Json<Host>, ApiError> {
    pm(&state)?
        .create_host(request)
        .map(Json)
        .map_err(ApiError::server)
}

pub(super) async fn list_hosts(State(state): State<AppState>) -> Result<Json<Vec<Host>>, ApiError> {
    pm(&state)?.list_hosts().map(Json).map_err(ApiError::server)
}

pub(super) async fn update_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateHost>,
) -> Result<Json<Host>, ApiError> {
    pm(&state)?
        .update_host(&id, request)
        .map(Json)
        .map_err(ApiError::server)
}

pub(super) async fn delete_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    pm(&state)?.delete_host(&id).map_err(ApiError::server)?;
    Ok(Json(serde_json::json!({ "deleted": id })))
}

pub(super) async fn create_protection(
    State(state): State<AppState>,
    Json(request): Json<CreateProtection>,
) -> Result<Json<Protection>, ApiError> {
    pm(&state)?
        .create_protection(request)
        .map(Json)
        .map_err(ApiError::server)
}

pub(super) async fn list_protections(
    State(state): State<AppState>,
) -> Result<Json<Vec<Protection>>, ApiError> {
    pm(&state)?
        .list_protections()
        .map(Json)
        .map_err(ApiError::server)
}

pub(super) async fn update_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateProtection>,
) -> Result<Json<Protection>, ApiError> {
    pm(&state)?
        .update_protection(&id, request)
        .map(Json)
        .map_err(ApiError::server)
}

pub(super) async fn delete_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    pm(&state)?
        .delete_protection(&id)
        .map_err(ApiError::server)?;
    Ok(Json(serde_json::json!({ "deleted": id })))
}

pub(super) async fn update_sla(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateSla>,
) -> Result<Json<Sla>, ApiError> {
    pm(&state)?
        .update_sla(&id, request)
        .map(Json)
        .map_err(ApiError::server)
}

pub(super) async fn delete_sla(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    pm(&state)?.delete_sla(&id).map_err(ApiError::server)?;
    Ok(Json(serde_json::json!({ "deleted": id })))
}

pub(super) async fn create_sla(
    State(state): State<AppState>,
    Json(request): Json<CreateSla>,
) -> Result<Json<Sla>, ApiError> {
    pm(&state)?
        .create_sla(request)
        .map(Json)
        .map_err(ApiError::server)
}

pub(super) async fn list_slas(State(state): State<AppState>) -> Result<Json<Vec<Sla>>, ApiError> {
    pm(&state)?.list_slas().map(Json).map_err(ApiError::server)
}

pub(super) async fn list_jobs(
    State(state): State<AppState>,
) -> Result<Json<Vec<JobRecord>>, ApiError> {
    pm(&state)?.list_jobs().map(Json).map_err(ApiError::server)
}

pub(super) async fn get_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<JobRecord>, ApiError> {
    pm(&state)?.get_job(&id).map(Json).map_err(ApiError::server)
}

pub(super) async fn trigger_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<CreateTaskResponse>, ApiError> {
    let store = pm(&state)?;
    let protection = store.get_protection(&id).map_err(ApiError::server)?;
    if !protection.enabled {
        return Err(ApiError::server("protection is disabled"));
    }
    let host = store
        .get_host(&protection.host_id)
        .map_err(ApiError::server)?;
    let spec = spec_for_protection(&protection, Some(host.agent_url));
    let snapshot = spawn_task(state, TaskRequest::Backup(spec))
        .await
        .map_err(|(code, message)| ApiError::server(format!("{code}: {message}")))?;
    Ok(Json(super::create_task_response(&snapshot)))
}
