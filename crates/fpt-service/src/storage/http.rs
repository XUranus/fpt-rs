//! HTTP API shared by the embedded FSM and the standalone `fpt-fsm` service.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::storage::model::{FsmError, GcReport, PrepareRequest, ResourceLease, RestoreReference};
use crate::storage::{FsManager, ManagedBackend};

#[derive(Clone)]
pub struct FsHttpState {
    pub fsm: FsManager<ManagedBackend>,
}

pub fn router(fsm: FsManager<ManagedBackend>) -> Router {
    Router::new()
        .route("/leases", get(list_leases).post(prepare))
        .route("/restore", post(prepare_restore))
        .route("/leases/:lease_id", get(get_lease).delete(destroy_copy))
        .route("/leases/:lease_id/activate", post(activate))
        .route("/leases/:lease_id/finalize", post(finalize))
        .route("/leases/:lease_id/release", post(release))
        .route("/leases/:lease_id/abort", post(abort))
        .route("/leases/:lease_id/retention", post(set_retention))
        .route("/gc", post(run_gc))
        .route("/repos/:repo_id/detach", post(detach_repo))
        .route("/repos/:repo_id/grow", post(grow_repo))
        .route("/repos/:repo_id", delete(destroy_repo))
        .with_state(FsHttpState { fsm })
}

type ApiResult<T> = Result<Json<T>, (StatusCode, String)>;

fn api_err(err: FsmError) -> (StatusCode, String) {
    let status = match &err {
        FsmError::NotFound(_) => StatusCode::NOT_FOUND,
        FsmError::InvalidArgument(_) | FsmError::InvalidState { .. } => StatusCode::BAD_REQUEST,
        FsmError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, err.to_string())
}

async fn prepare(
    State(state): State<FsHttpState>,
    Json(request): Json<PrepareRequest>,
) -> ApiResult<ResourceLease> {
    state.fsm.prepare(request).map(Json).map_err(api_err)
}

#[derive(Debug, Deserialize)]
struct RestorePrepareRequest {
    reference: RestoreReference,
    request: PrepareRequest,
}

async fn prepare_restore(
    State(state): State<FsHttpState>,
    Json(body): Json<RestorePrepareRequest>,
) -> ApiResult<ResourceLease> {
    state
        .fsm
        .prepare_restore(body.reference, body.request)
        .map(Json)
        .map_err(api_err)
}

async fn list_leases(State(state): State<FsHttpState>) -> Json<Vec<ResourceLease>> {
    Json(state.fsm.list())
}

async fn get_lease(
    State(state): State<FsHttpState>,
    Path(lease_id): Path<String>,
) -> ApiResult<ResourceLease> {
    state.fsm.get(&lease_id).map(Json).map_err(api_err)
}

async fn destroy_copy(
    State(state): State<FsHttpState>,
    Path(lease_id): Path<String>,
) -> ApiResult<Value> {
    state.fsm.destroy_copy(&lease_id).map_err(api_err)?;
    Ok(Json(json!({ "destroyed": lease_id })))
}

async fn activate(
    State(state): State<FsHttpState>,
    Path(lease_id): Path<String>,
) -> ApiResult<ResourceLease> {
    state.fsm.activate(&lease_id).map(Json).map_err(api_err)
}

async fn finalize(
    State(state): State<FsHttpState>,
    Path(lease_id): Path<String>,
) -> ApiResult<ResourceLease> {
    state.fsm.finalize(&lease_id).map(Json).map_err(api_err)
}

async fn release(
    State(state): State<FsHttpState>,
    Path(lease_id): Path<String>,
) -> ApiResult<ResourceLease> {
    state.fsm.release(&lease_id).map(Json).map_err(api_err)
}

#[derive(Debug, Deserialize)]
struct AbortRequest {
    #[serde(default = "default_true")]
    delete_copy: bool,
}

fn default_true() -> bool {
    true
}

async fn abort(
    State(state): State<FsHttpState>,
    Path(lease_id): Path<String>,
    Json(request): Json<AbortRequest>,
) -> ApiResult<ResourceLease> {
    state
        .fsm
        .abort(&lease_id, request.delete_copy)
        .map(Json)
        .map_err(api_err)
}

#[derive(Debug, Deserialize)]
struct RetentionRequest {
    #[serde(default)]
    retention_until_unix: Option<u64>,
    #[serde(default)]
    retention_secs: Option<u64>,
}

async fn set_retention(
    State(state): State<FsHttpState>,
    Path(lease_id): Path<String>,
    Json(request): Json<RetentionRequest>,
) -> ApiResult<ResourceLease> {
    let until = match request.retention_until_unix {
        Some(until) => Some(until),
        None => request.retention_secs.map(|secs| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            now.saturating_add(secs)
        }),
    };
    state
        .fsm
        .set_retention(&lease_id, until)
        .map(Json)
        .map_err(api_err)
}

async fn run_gc(State(state): State<FsHttpState>) -> ApiResult<GcReport> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    state.fsm.gc(now).map(Json).map_err(api_err)
}

async fn detach_repo(
    State(state): State<FsHttpState>,
    Path(repo_id): Path<String>,
) -> ApiResult<Value> {
    state.fsm.detach_repo(&repo_id).map_err(api_err)?;
    Ok(Json(json!({ "detached": repo_id })))
}

#[derive(Debug, Deserialize)]
struct GrowRequest {
    additional_bytes: u64,
}

async fn grow_repo(
    State(state): State<FsHttpState>,
    Path(repo_id): Path<String>,
    Json(request): Json<GrowRequest>,
) -> ApiResult<Value> {
    state
        .fsm
        .grow_repo(&repo_id, request.additional_bytes)
        .map_err(api_err)?;
    Ok(Json(json!({
        "grown": repo_id,
        "additional_bytes": request.additional_bytes
    })))
}

async fn destroy_repo(
    State(state): State<FsHttpState>,
    Path(repo_id): Path<String>,
) -> ApiResult<Value> {
    let removed = state.fsm.destroy_repo(&repo_id).map_err(api_err)?;
    Ok(Json(json!({ "destroyed": repo_id, "leases": removed })))
}
