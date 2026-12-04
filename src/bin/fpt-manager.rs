use axum::{
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
    routing::{get, post, put},
    Json, Router,
};
use clap::Parser;
use fpt::agent::{BackupFormatArg, BackupTaskSpec};
use fpt::pm::{
    CreateHost, CreateProtection, CreateSla, Host, JobRecord, PmStore, Protection, Sla,
    UpdateHost, UpdateProtection, UpdateSla,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(author, version, about = "Fpt ProtectManager service")]
struct Cli {
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    #[arg(long, default_value_t = 3920)]
    port: u16,
    #[arg(long)]
    pm_db: PathBuf,
    #[arg(long)]
    token: Option<String>,
    #[arg(long, default_value = "http://127.0.0.1:3000")]
    protect_server_url: String,
    #[arg(long)]
    protect_server_token: Option<String>,
    #[arg(long)]
    protect_server_ca: Option<PathBuf>,
    #[arg(long)]
    protect_server_cert: Option<PathBuf>,
    #[arg(long)]
    protect_server_key: Option<PathBuf>,
    #[arg(long, default_value_t = 5)]
    sla_tick_secs: u64,
}

#[derive(Clone)]
struct AppState {
    store: PmStore,
    token: Option<String>,
    protect_server_url: String,
    protect_server_token: Option<String>,
    http: reqwest::Client,
}

type ApiResult<T> = Result<Json<T>, (StatusCode, String)>;

fn api_err(err: impl ToString) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
}

#[derive(Debug, Deserialize)]
struct RpcEnvelope {
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<RpcError>,
}

#[derive(Debug, Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

#[derive(Debug, Deserialize)]
struct CreatedTask {
    uuid: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    fpt::logging::init(0);
    let state = Arc::new(AppState {
        store: PmStore::open(&cli.pm_db)?,
        token: cli.token.clone(),
        protect_server_url: cli.protect_server_url.trim_end_matches('/').to_string(),
        protect_server_token: cli.protect_server_token.clone(),
        http: fpt::tls::client_builder(
            cli.protect_server_ca.as_deref(),
            cli.protect_server_cert.as_deref(),
            cli.protect_server_key.as_deref(),
        )?
        .timeout(Duration::from_secs(30))
        .build()?,
    });

    let mut routes = Router::new()
        .route("/pm/hosts", get(list_hosts).post(create_host))
        .route("/pm/hosts/:id", put(update_host).delete(delete_host))
        .route(
            "/pm/protections",
            get(list_protections).post(create_protection),
        )
        .route(
            "/pm/protections/:id",
            put(update_protection).delete(delete_protection),
        )
        .route("/pm/protections/:id/backup", post(trigger_protection))
        .route("/pm/slas", get(list_slas).post(create_sla))
        .route("/pm/slas/:id", put(update_sla).delete(delete_sla))
        .route("/pm/jobs", get(list_jobs))
        .route("/pm/jobs/:id", get(get_job));
    if let Some(token) = state.token.clone() {
        routes = routes.layer(middleware::from_fn_with_state(token, require_token));
    }
    let app = Router::new()
        .route("/health", get(health))
        .merge(routes)
        .with_state((*state).clone());

    if cli.sla_tick_secs > 0 {
        let state = state.clone();
        tokio::spawn(async move {
            let interval = Duration::from_secs(cli.sla_tick_secs.max(1));
            loop {
                tokio::time::sleep(interval).await;
                let now = chrono::Utc::now().timestamp().max(0) as u64;
                let due = match state.store.due_slas(now) {
                    Ok(due) => due,
                    Err(err) => {
                        log::warn!("failed to query due SLAs: {err}");
                        continue;
                    }
                };
                for sla in due {
                    if let Err(err) = state.store.mark_sla_run(&sla.id, now) {
                        log::warn!("failed to advance SLA {}: {err}", sla.id);
                        continue;
                    }
                    match state.store.get_protection(&sla.protection_id) {
                        Ok(protection) if protection.enabled => {
                            if let Err(err) = submit_backup(&state, &protection).await {
                                log::warn!("SLA {} failed to submit: {err}", sla.id);
                            }
                        }
                        Ok(_) => {}
                        Err(err) => log::warn!("SLA {} protection missing: {err}", sla.id),
                    }
                }
            }
        });
    }

    let addr = format!("{}:{}", cli.host, cli.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("fpt-manager listening on http://{addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn require_token(
    State(token): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let header = request
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v == format!("Bearer {token}"))
        .unwrap_or(false)
        || request
            .headers()
            .get("x-fpt-token")
            .and_then(|v| v.to_str().ok())
            .map(|v| v == token)
            .unwrap_or(false);
    if header {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

async fn create_host(
    State(state): State<AppState>,
    Json(request): Json<CreateHost>,
) -> ApiResult<Host> {
    state.store.create_host(request).map(Json).map_err(api_err)
}

async fn list_hosts(State(state): State<AppState>) -> ApiResult<Vec<Host>> {
    state.store.list_hosts().map(Json).map_err(api_err)
}

async fn update_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateHost>,
) -> ApiResult<Host> {
    state
        .store
        .update_host(&id, request)
        .map(Json)
        .map_err(api_err)
}

async fn delete_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    state.store.delete_host(&id).map_err(api_err)?;
    Ok(Json(json!({ "deleted": id })))
}

async fn create_protection(
    State(state): State<AppState>,
    Json(request): Json<CreateProtection>,
) -> ApiResult<Protection> {
    state
        .store
        .create_protection(request)
        .map(Json)
        .map_err(api_err)
}

async fn list_protections(State(state): State<AppState>) -> ApiResult<Vec<Protection>> {
    state.store.list_protections().map(Json).map_err(api_err)
}

async fn update_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateProtection>,
) -> ApiResult<Protection> {
    state
        .store
        .update_protection(&id, request)
        .map(Json)
        .map_err(api_err)
}

async fn delete_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    state.store.delete_protection(&id).map_err(api_err)?;
    Ok(Json(json!({ "deleted": id })))
}

async fn trigger_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    let protection = state.store.get_protection(&id).map_err(api_err)?;
    if !protection.enabled {
        return Err((StatusCode::BAD_REQUEST, "protection is disabled".into()));
    }
    let response = submit_backup(&state, &protection)
        .await
        .map_err(|err| (StatusCode::BAD_GATEWAY, err))?;
    Ok(Json(response))
}

async fn create_sla(
    State(state): State<AppState>,
    Json(request): Json<CreateSla>,
) -> ApiResult<Sla> {
    state.store.create_sla(request).map(Json).map_err(api_err)
}

async fn list_slas(State(state): State<AppState>) -> ApiResult<Vec<Sla>> {
    state.store.list_slas().map(Json).map_err(api_err)
}

async fn update_sla(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateSla>,
) -> ApiResult<Sla> {
    state.store.update_sla(&id, request).map(Json).map_err(api_err)
}

async fn delete_sla(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    state.store.delete_sla(&id).map_err(api_err)?;
    Ok(Json(json!({ "deleted": id })))
}

async fn list_jobs(State(state): State<AppState>) -> ApiResult<Vec<JobRecord>> {
    state.store.list_jobs().map(Json).map_err(api_err)
}

async fn get_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<JobRecord> {
    state.store.get_job(&id).map(Json).map_err(api_err)
}

async fn submit_backup(state: &AppState, protection: &Protection) -> Result<Value, String> {
    let spec = BackupTaskSpec {
        source: protection.source.clone(),
        target: protection.target.clone(),
        protection_id: Some(protection.id.clone()),
        retention_secs: protection.retention_secs,
        format: match protection.format.as_str() {
            "aggregated" | "aggr" => BackupFormatArg::Aggregated,
            _ => BackupFormatArg::Common,
        },
        ..BackupTaskSpec::default()
    };
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "task.create_backup",
        "params": spec,
    });
    let mut request = state
        .http
        .post(format!("{}/rpc", state.protect_server_url))
        .json(&body);
    if let Some(token) = &state.protect_server_token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|err| format!("ProtectServer request failed: {err}"))?;
    if !response.status().is_success() {
        return Err(format!("ProtectServer returned {}", response.status()));
    }
    let envelope: RpcEnvelope = response
        .json()
        .await
        .map_err(|err| format!("invalid ProtectServer response: {err}"))?;
    if let Some(error) = envelope.error {
        return Err(format!(
            "ProtectServer error {}: {}",
            error.code, error.message
        ));
    }
    let result = envelope
        .result
        .ok_or_else(|| "ProtectServer response has no result".to_string())?;
    let created: CreatedTask =
        serde_json::from_value(result.clone()).map_err(|err| err.to_string())?;
    state
        .store
        .record_job(&created.uuid, &protection.id, "backup", "starting")
        .map_err(|err| err.to_string())?;
    let state2 = state.clone();
    let task_id = created.uuid.clone();
    tokio::spawn(async move {
        monitor_job(state2, task_id).await;
    });
    Ok(result)
}

async fn monitor_job(state: AppState, task_id: String) {
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "task.get",
            "params": { "uuid": task_id },
        });
        let mut request = state
            .http
            .post(format!("{}/rpc", state.protect_server_url))
            .json(&body);
        if let Some(token) = &state.protect_server_token {
            request = request.bearer_auth(token);
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(err) => {
                log::warn!("failed to poll ProtectServer job {task_id}: {err}");
                continue;
            }
        };
        let envelope: RpcEnvelope = match response.json().await {
            Ok(envelope) => envelope,
            Err(err) => {
                log::warn!("invalid ProtectServer job response: {err}");
                continue;
            }
        };
        let Some(result) = envelope.result else {
            continue;
        };
        let status = result.get("state").and_then(Value::as_str).unwrap_or("");
        if !matches!(status, "completed" | "failed" | "killed" | "stopped") {
            continue;
        }
        let message = result
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Err(err) = state.store.update_job(&task_id, status, message) {
            log::warn!("failed to update PM job {task_id}: {err}");
        }
        return;
    }
}
