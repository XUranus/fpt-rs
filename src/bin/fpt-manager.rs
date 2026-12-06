use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{header, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use clap::Parser;
use fpt::agent::{BackupFormatArg, BackupTaskSpec};
use fpt::auth::{required_role, Auth, Role};
use fpt::protect_manager::{
    validate_backup_inputs, validate_backup_paths, CreateHost, CreateProtection, CreateSla,
    CreateUser, Host, JobRecord, PmError, PmStore, Protection, Sla, UpdateHost, UpdateProtection,
    UpdateSla, UpdateUser, User,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

const DEFAULT_SESSION_TTL_SECS: u64 = 12 * 60 * 60;

#[derive(Parser, Debug)]
#[command(author, version, about = "Fpt ProtectManager service and web UI")]
struct Cli {
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    #[arg(long, default_value_t = 3920)]
    port: u16,
    #[arg(long)]
    pm_db: PathBuf,
    #[arg(long)]
    token: Option<String>,
    #[arg(long)]
    tokens_file: Option<PathBuf>,
    #[arg(long)]
    audit_log: Option<PathBuf>,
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
    #[arg(long)]
    agent_ca: Option<PathBuf>,
    #[arg(long)]
    agent_cert: Option<PathBuf>,
    #[arg(long)]
    agent_key: Option<PathBuf>,
    #[arg(long, default_value_t = 3)]
    agent_check_timeout_secs: u64,
    #[arg(long, default_value_t = 5)]
    sla_tick_secs: u64,
    #[arg(long, default_value = "admin")]
    admin_user: String,
    #[arg(long)]
    admin_password: Option<String>,
    #[arg(long, default_value_t = DEFAULT_SESSION_TTL_SECS)]
    session_ttl_secs: u64,
    #[arg(long, default_value = "web/manager/dist")]
    ui_dir: PathBuf,
    /// Additional browser origins allowed to call the API (e.g. Tauri dev server).
    #[arg(long = "cors-origin")]
    cors_origins: Vec<String>,
}

#[derive(Clone)]
struct AppState {
    store: PmStore,
    auth: Option<Auth>,
    session_ttl_secs: u64,
    protect_server_url: String,
    protect_server_token: Option<String>,
    http: reqwest::Client,
    agent_http: reqwest::Client,
    agent_check_timeout_secs: u64,
}

#[derive(Clone)]
struct Principal {
    role: Role,
    user_id: Option<String>,
    username: String,
}

#[derive(Debug, Serialize)]
struct LoginResponse {
    token: String,
    user: SessionUser,
}

#[derive(Debug, Serialize)]
struct SessionUser {
    id: String,
    username: String,
    role: Role,
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct CreateBackupRequest {
    host_id: String,
    paths: Vec<String>,
    #[serde(default)]
    target: String,
    #[serde(default)]
    format: String,
    #[serde(default)]
    retention_secs: Option<u64>,
    #[serde(default)]
    verify: bool,
    #[serde(default)]
    hardlink: bool,
    #[serde(default)]
    delete: bool,
    #[serde(default)]
    mtime: bool,
    #[serde(default)]
    sync: bool,
}

#[derive(Debug, Deserialize)]
struct ProbeRequest {
    agent_url: String,
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Debug, Serialize)]
struct BackupTaskRef {
    uuid: String,
    source: String,
}

#[derive(Debug, Serialize)]
struct BackupGroupResponse {
    group_id: String,
    tasks: Vec<BackupTaskRef>,
}

#[derive(Debug, Deserialize)]
struct BrowseQuery {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Serialize)]
struct AgentCheck {
    ok: bool,
    status: String,
    latency_ms: u128,
    tasks: Option<u64>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct SystemInfo {
    mode: &'static str,
    version: &'static str,
    protect_server_url: String,
    hosts_total: usize,
    hosts_online: usize,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl ToString) -> Self {
        Self {
            status,
            message: message.to_string(),
        }
    }

    fn pm(err: PmError) -> Self {
        let status = match err {
            PmError::NotFound(_) => StatusCode::NOT_FOUND,
            PmError::Invalid(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self::new(status, err)
    }

    fn bad_gateway(err: impl ToString) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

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
    let cli = Cli::parse_from(fpt::config_file::args_with_config(false)?);
    fpt::logging::init(0);

    let store = PmStore::open(&cli.pm_db)?;
    let bootstrap_password = cli
        .admin_password
        .clone()
        .or_else(|| std::env::var("FPT_PM_ADMIN_PASSWORD").ok());
    match store.bootstrap_admin(&cli.admin_user, bootstrap_password.as_deref()) {
        Ok(Some(password)) => {
            eprintln!(
                "ProtectManager bootstrap user created: username={} password={}",
                cli.admin_user, password
            );
            eprintln!("Store this password now; it is not shown again.");
        }
        Ok(None) => {}
        Err(err) => eprintln!("ProtectManager bootstrap skipped: {err}"),
    }

    let auth = Auth::from_sources(cli.token.clone(), cli.tokens_file.as_deref())?;
    let audit = cli
        .audit_log
        .as_ref()
        .map(|path| fpt::audit::AuditLog::new("protect-manager", path))
        .transpose()?;
    let ui_index = cli.ui_dir.join("index.html");
    let ui_index = ui_index.is_file().then_some(ui_index);
    let state = Arc::new(AppState {
        store,
        auth,
        session_ttl_secs: cli.session_ttl_secs.max(60),
        protect_server_url: cli.protect_server_url.trim_end_matches('/').to_string(),
        protect_server_token: cli.protect_server_token.clone(),
        http: fpt::tls::client_builder(
            cli.protect_server_ca.as_deref(),
            cli.protect_server_cert.as_deref(),
            cli.protect_server_key.as_deref(),
        )?
        .timeout(Duration::from_secs(30))
        .build()?,
        agent_http: fpt::tls::client_builder(
            cli.agent_ca.as_deref(),
            cli.agent_cert.as_deref(),
            cli.agent_key.as_deref(),
        )?
        .timeout(Duration::from_secs(cli.agent_check_timeout_secs.max(1)))
        .build()?,
        agent_check_timeout_secs: cli.agent_check_timeout_secs.max(1),
    });

    let pm = Router::new()
        .route("/system", get(system_info))
        .route("/agent/probe", post(probe_agent_url))
        .route("/hosts", get(list_hosts).post(create_host))
        .route(
            "/hosts/:id",
            get(get_host).put(update_host).delete(delete_host),
        )
        .route("/hosts/:id/check", post(check_host))
        .route("/hosts/:id/browse", get(browse_host))
        .route(
            "/protections",
            get(list_protections).post(create_protection),
        )
        .route(
            "/protections/:id",
            get(get_protection)
                .put(update_protection)
                .delete(delete_protection),
        )
        .route("/protections/:id/backup", post(trigger_protection))
        .route("/backups", post(create_backup_task))
        .route("/slas", get(list_slas).post(create_sla))
        .route("/slas/:id", get(get_sla).put(update_sla).delete(delete_sla))
        .route("/jobs", get(list_jobs))
        .route("/jobs/:id", get(get_job))
        .route("/jobs/:id/logs", get(get_job_logs))
        .route("/jobs/:id/live", get(get_job_live))
        .route("/users", get(list_users).post(create_user))
        .route(
            "/users/:id",
            get(get_user).put(update_user).delete(delete_user),
        );

    let protected = Router::new()
        .nest("/api/pm", pm.clone())
        .nest("/pm", pm)
        .route("/api/auth/me", get(me))
        .route("/api/auth/logout", post(logout))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    let public = Router::new()
        .route("/health", get(health))
        .route("/api/auth/login", post(login));

    let mut app = Router::new()
        .merge(public)
        .merge(protected)
        .with_state((*state).clone());

    if !cli.cors_origins.is_empty() {
        let origins = cli
            .cors_origins
            .iter()
            .filter_map(|origin| origin.parse().ok())
            .collect::<Vec<_>>();
        app = app.layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::list(origins))
                .allow_headers([
                    axum::http::header::AUTHORIZATION,
                    axum::http::header::CONTENT_TYPE,
                ])
                .allow_methods([
                    axum::http::Method::GET,
                    axum::http::Method::POST,
                    axum::http::Method::PUT,
                    axum::http::Method::DELETE,
                ]),
        );
    }

    if let Some(audit) = audit {
        app = app.layer(middleware::from_fn_with_state(
            audit,
            fpt::audit::AuditLog::middleware,
        ));
    }

    if let Some(index) = ui_index {
        let fallback_index = index.clone();
        app = app
            .route_service("/", ServeFile::new(index))
            .nest_service("/assets", ServeDir::new(cli.ui_dir.join("assets")))
            .fallback(move |uri: Uri| {
                let index = fallback_index.clone();
                async move { spa_fallback(index, uri).await }
            });
    } else {
        log::warn!(
            "ProtectManager UI not built at {}; API is available and UI assets are disabled",
            cli.ui_dir.display()
        );
    }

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

    let state = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(600)).await;
            if let Err(err) = state.store.cleanup_sessions() {
                log::warn!("failed to clean up PM sessions: {err}");
            }
        }
    });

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

async fn spa_fallback(index: PathBuf, uri: Uri) -> Response {
    let path = uri.path();
    if path == "/health" || path.starts_with("/api/") || path.starts_with("/pm/") {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response();
    }
    match tokio::fs::read(&index).await {
        Ok(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            Body::from(bytes),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to read UI index: {err}"),
        )
            .into_response(),
    }
}

async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let token = bearer_token(&request);
    let Some(token) = token else {
        return unauthorized("authentication required");
    };

    let principal = if let Some(role) = state.auth.as_ref().and_then(|auth| auth.role_for(&token)) {
        Some(Principal {
            role,
            user_id: None,
            username: "service-token".to_string(),
        })
    } else {
        match state.store.session_user(&token) {
            Ok(Some(user)) => Some(Principal {
                role: user.role,
                user_id: Some(user.id),
                username: user.username,
            }),
            Ok(None) => None,
            Err(err) => {
                log::warn!("failed to validate PM session: {err}");
                None
            }
        }
    };
    let Some(principal) = principal else {
        return unauthorized("invalid or expired session");
    };

    let path = request.uri().path();
    let required = if path.starts_with("/api/pm/users") || path.starts_with("/pm/users") {
        Role::Admin
    } else if path == "/api/auth/logout" || path == "/api/auth/me" {
        Role::Viewer
    } else {
        required_role(request.method())
    };
    if principal.role < required {
        return forbidden("insufficient permissions");
    }

    request.extensions_mut().insert(principal.role);
    request.extensions_mut().insert(principal.clone());
    let mut response = next.run(request).await;
    response.extensions_mut().insert(principal.role);
    response
}

fn bearer_token(request: &Request) -> Option<String> {
    request
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_string)
        .or_else(|| {
            request
                .headers()
                .get("x-fpt-token")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        })
}

fn unauthorized(message: &str) -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": message }))).into_response()
}

fn forbidden(message: &str) -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": message }))).into_response()
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn login(
    State(state): State<AppState>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, ApiError> {
    let user = state
        .store
        .authenticate(&request.username, &request.password)
        .map_err(ApiError::pm)?
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "invalid username or password"))?;
    let token = state
        .store
        .create_session(&user.id, state.session_ttl_secs)
        .map_err(ApiError::pm)?;
    Ok(Json(LoginResponse {
        token,
        user: SessionUser {
            id: user.id,
            username: user.username,
            role: user.role,
            enabled: user.enabled,
        },
    }))
}

async fn me(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> Result<Json<SessionUser>, ApiError> {
    if let Some(user_id) = principal.user_id {
        let user = state.store.get_user(&user_id).map_err(ApiError::pm)?;
        Ok(Json(SessionUser {
            id: user.id,
            username: user.username,
            role: user.role,
            enabled: user.enabled,
        }))
    } else {
        Ok(Json(SessionUser {
            id: String::new(),
            username: principal.username,
            role: principal.role,
            enabled: true,
        }))
    }
}

async fn logout(State(state): State<AppState>, request: Request) -> Result<Json<Value>, ApiError> {
    if let Some(token) = bearer_token(&request) {
        state.store.delete_session(&token).map_err(ApiError::pm)?;
    }
    Ok(Json(json!({ "ok": true })))
}

async fn create_host(
    State(state): State<AppState>,
    Json(request): Json<CreateHost>,
) -> ApiResult<Host> {
    let host = state.store.create_host(request).map_err(ApiError::pm)?;
    Ok(Json(update_host_status(&state, host).await))
}

async fn list_hosts(State(state): State<AppState>) -> ApiResult<Vec<Host>> {
    state.store.list_hosts().map(Json).map_err(ApiError::pm)
}

async fn get_host(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Host> {
    state.store.get_host(&id).map(Json).map_err(ApiError::pm)
}

async fn update_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateHost>,
) -> ApiResult<Host> {
    let host = state
        .store
        .update_host(&id, request)
        .map_err(ApiError::pm)?;
    Ok(Json(update_host_status(&state, host).await))
}

async fn probe_agent_url(
    State(state): State<AppState>,
    Json(request): Json<ProbeRequest>,
) -> ApiResult<AgentCheck> {
    let agent_url = state
        .store
        .normalize_agent_url(&request.agent_url)
        .map_err(ApiError::pm)?;
    Ok(Json(probe_agent(&state, &agent_url).await))
}

async fn check_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<AgentCheck> {
    let host = state.store.get_host(&id).map_err(ApiError::pm)?;
    let check = probe_agent(&state, &host.agent_url).await;
    let status = if check.ok { "online" } else { "unreachable" };
    state
        .store
        .set_host_status(&id, status)
        .map_err(ApiError::pm)?;
    Ok(Json(check))
}

async fn system_info(State(state): State<AppState>) -> ApiResult<SystemInfo> {
    let hosts = state.store.list_hosts().map_err(ApiError::pm)?;
    let distributed = if hosts.is_empty() {
        !is_loopback_url(&state.protect_server_url)
    } else {
        hosts.iter().any(|host| !is_loopback_url(&host.agent_url))
    };
    Ok(Json(SystemInfo {
        mode: if distributed {
            "distributed"
        } else {
            "standalone"
        },
        version: env!("CARGO_PKG_VERSION"),
        protect_server_url: state.protect_server_url.clone(),
        hosts_total: hosts.len(),
        hosts_online: hosts.iter().filter(|host| host.status == "online").count(),
    }))
}

async fn update_host_status(state: &AppState, mut host: Host) -> Host {
    let check = probe_agent(state, &host.agent_url).await;
    let status = if check.ok { "online" } else { "unreachable" };
    match state.store.set_host_status(&host.id, status) {
        Ok(updated) => {
            host.status = updated.status;
            host
        }
        Err(err) => {
            log::warn!("failed to persist agent status for {}: {err}", host.id);
            host.status = status.to_string();
            host
        }
    }
}

async fn probe_agent(state: &AppState, agent_url: &str) -> AgentCheck {
    let started = Instant::now();
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "agent.health",
        "params": {},
    });
    let response = state
        .agent_http
        .post(format!("{agent_url}/rpc"))
        .timeout(Duration::from_secs(state.agent_check_timeout_secs))
        .json(&body)
        .send()
        .await;
    let elapsed = started.elapsed().as_millis();
    let response = match response {
        Ok(response) => response,
        Err(err) => {
            return AgentCheck {
                ok: false,
                status: "unreachable".into(),
                latency_ms: elapsed,
                tasks: None,
                error: Some(format!("agent connection failed: {err}")),
            }
        }
    };
    if !response.status().is_success() {
        return AgentCheck {
            ok: false,
            status: "unreachable".into(),
            latency_ms: elapsed,
            tasks: None,
            error: Some(format!("agent returned HTTP {}", response.status())),
        };
    }
    let envelope: RpcEnvelope = match response.json().await {
        Ok(envelope) => envelope,
        Err(err) => {
            return AgentCheck {
                ok: false,
                status: "unreachable".into(),
                latency_ms: elapsed,
                tasks: None,
                error: Some(format!("invalid agent handshake response: {err}")),
            }
        }
    };
    if let Some(error) = envelope.error {
        return AgentCheck {
            ok: false,
            status: "unreachable".into(),
            latency_ms: elapsed,
            tasks: None,
            error: Some(format!("agent error {}: {}", error.code, error.message)),
        };
    }
    let Some(result) = envelope.result else {
        return AgentCheck {
            ok: false,
            status: "unreachable".into(),
            latency_ms: elapsed,
            tasks: None,
            error: Some("agent handshake returned no result".into()),
        };
    };
    let healthy = result.get("status").and_then(Value::as_str) == Some("ok");
    AgentCheck {
        ok: healthy,
        status: if healthy { "online" } else { "unreachable" }.into(),
        latency_ms: elapsed,
        tasks: result.get("tasks").and_then(Value::as_u64),
        error: if healthy {
            None
        } else {
            Some("agent health report is not ok".into())
        },
    }
}

fn is_loopback_url(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    matches!(
        url.host_str(),
        Some("localhost") | Some("127.0.0.1") | Some("::1") | Some("[::1]")
    )
}

async fn delete_host(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Value> {
    state.store.delete_host(&id).map_err(ApiError::pm)?;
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
        .map_err(ApiError::pm)
}

async fn list_protections(State(state): State<AppState>) -> ApiResult<Vec<Protection>> {
    state
        .store
        .list_protections()
        .map(Json)
        .map_err(ApiError::pm)
}

async fn get_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Protection> {
    state
        .store
        .get_protection(&id)
        .map(Json)
        .map_err(ApiError::pm)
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
        .map_err(ApiError::pm)
}

async fn delete_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    state.store.delete_protection(&id).map_err(ApiError::pm)?;
    Ok(Json(json!({ "deleted": id })))
}

async fn trigger_protection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    let protection = state.store.get_protection(&id).map_err(ApiError::pm)?;
    if !protection.enabled {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "protection is disabled",
        ));
    }
    let response = submit_backup(&state, &protection)
        .await
        .map_err(ApiError::bad_gateway)?;
    Ok(Json(response))
}

async fn create_backup_task(
    State(state): State<AppState>,
    Json(request): Json<CreateBackupRequest>,
) -> ApiResult<BackupGroupResponse> {
    let host = state
        .store
        .get_host(&request.host_id)
        .map_err(ApiError::pm)?;
    let paths = validate_backup_paths(&request.paths).map_err(ApiError::pm)?;
    let (_, _, target, normalized_format) = validate_backup_inputs(
        &paths[0],
        &request.target,
        &request.format,
        request.retention_secs,
    )
    .map_err(ApiError::pm)?;
    let group_id = uuid::Uuid::new_v4().to_string();
    let mut tasks = Vec::with_capacity(paths.len());
    for path in paths {
        let spec = BackupTaskSpec {
            source: path.clone(),
            target: target.clone(),
            agent_url: Some(host.agent_url.clone()),
            retention_secs: request.retention_secs,
            format: match normalized_format.as_str() {
                "aggregated" => BackupFormatArg::Aggregated,
                _ => BackupFormatArg::Common,
            },
            verify: request.verify,
            hardlink: request.hardlink,
            delete: request.delete,
            mtime: request.mtime,
            sync: request.sync,
            ..BackupTaskSpec::default()
        };
        let response = submit_backup_spec(&state, spec, "", &group_id)
            .await
            .map_err(ApiError::bad_gateway)?;
        let uuid = response
            .get("uuid")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::bad_gateway("ProtectServer response has no task UUID"))?
            .to_string();
        tasks.push(BackupTaskRef {
            uuid,
            source: path,
        });
    }
    Ok(Json(BackupGroupResponse { group_id, tasks }))
}

async fn browse_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Value> {
    let host = state.store.get_host(&id).map_err(ApiError::pm)?;
    let path = query.path.unwrap_or_else(default_browse_path);
    let response = state
        .agent_http
        .get(format!("{}/fs/list", host.agent_url))
        .query(&[("path", path)])
        .send()
        .await
        .map_err(|err| ApiError::bad_gateway(format!("agent browse failed: {err}")))?;
    if !response.status().is_success() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            response.text().await.unwrap_or_else(|_| "agent browse failed".into()),
        ));
    }
    let value = response
        .json::<Value>()
        .await
        .map_err(|err| ApiError::bad_gateway(format!("invalid agent browse response: {err}")))?;
    Ok(Json(value))
}

fn default_browse_path() -> String {
    if cfg!(windows) {
        "C:\\".to_string()
    } else {
        "/".to_string()
    }
}

async fn get_job_logs(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<String, ApiError> {
    let mut request = state
        .http
        .get(format!("{}/tasks/{id}/logs", state.protect_server_url));
    if let Some(token) = &state.protect_server_token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|err| ApiError::bad_gateway(format!("ProtectServer logs request failed: {err}")))?;
    if !response.status().is_success() {
        return Err(ApiError::bad_gateway(format!(
            "ProtectServer returned {} for task logs",
            response.status()
        )));
    }
    response
        .text()
        .await
        .map_err(|err| ApiError::bad_gateway(format!("invalid task logs: {err}")))
}

async fn get_job_live(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "task.get",
        "params": { "uuid": id },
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
        .map_err(|err| ApiError::bad_gateway(format!("ProtectServer task request failed: {err}")))?;
    if !response.status().is_success() {
        return Err(ApiError::bad_gateway(format!(
            "ProtectServer returned {} for task",
            response.status()
        )));
    }
    let envelope: RpcEnvelope = response
        .json()
        .await
        .map_err(|err| ApiError::bad_gateway(format!("invalid ProtectServer response: {err}")))?;
    if let Some(error) = envelope.error {
        return Err(ApiError::bad_gateway(format!(
            "ProtectServer error {}: {}",
            error.code, error.message
        )));
    }
    envelope
        .result
        .map(Json)
        .ok_or_else(|| ApiError::bad_gateway("ProtectServer response has no result"))
}

async fn create_sla(
    State(state): State<AppState>,
    Json(request): Json<CreateSla>,
) -> ApiResult<Sla> {
    state
        .store
        .create_sla(request)
        .map(Json)
        .map_err(ApiError::pm)
}

async fn list_slas(State(state): State<AppState>) -> ApiResult<Vec<Sla>> {
    state.store.list_slas().map(Json).map_err(ApiError::pm)
}

async fn get_sla(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Sla> {
    state.store.get_sla(&id).map(Json).map_err(ApiError::pm)
}

async fn update_sla(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateSla>,
) -> ApiResult<Sla> {
    state
        .store
        .update_sla(&id, request)
        .map(Json)
        .map_err(ApiError::pm)
}

async fn delete_sla(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Value> {
    state.store.delete_sla(&id).map_err(ApiError::pm)?;
    Ok(Json(json!({ "deleted": id })))
}

async fn list_jobs(State(state): State<AppState>) -> ApiResult<Vec<JobRecord>> {
    state.store.list_jobs().map(Json).map_err(ApiError::pm)
}

async fn get_job(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<JobRecord> {
    state.store.get_job(&id).map(Json).map_err(ApiError::pm)
}

async fn list_users(State(state): State<AppState>) -> ApiResult<Vec<User>> {
    state.store.list_users().map(Json).map_err(ApiError::pm)
}

async fn get_user(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<User> {
    state.store.get_user(&id).map(Json).map_err(ApiError::pm)
}

async fn create_user(
    State(state): State<AppState>,
    Json(request): Json<CreateUser>,
) -> ApiResult<User> {
    state
        .store
        .create_user(request)
        .map(Json)
        .map_err(ApiError::pm)
}

async fn update_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateUser>,
) -> ApiResult<User> {
    state
        .store
        .update_user(&id, request)
        .map(Json)
        .map_err(ApiError::pm)
}

async fn delete_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<Value> {
    if principal.user_id.as_deref() == Some(id.as_str()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "cannot delete the current user",
        ));
    }
    state.store.delete_user(&id).map_err(ApiError::pm)?;
    Ok(Json(json!({ "deleted": id })))
}

async fn submit_backup(state: &AppState, protection: &Protection) -> Result<Value, String> {
    let host = state
        .store
        .get_host(&protection.host_id)
        .map_err(|err| err.to_string())?;
    let spec = BackupTaskSpec {
        source: protection.source.clone(),
        target: protection.target.clone(),
        agent_url: Some(host.agent_url),
        protection_id: Some(protection.id.clone()),
        retention_secs: protection.retention_secs,
        format: match protection.format.as_str() {
            "aggregated" | "aggr" => BackupFormatArg::Aggregated,
            _ => BackupFormatArg::Common,
        },
        ..BackupTaskSpec::default()
    };
    submit_backup_spec(state, spec, &protection.id, "").await
}

async fn submit_backup_spec(
    state: &AppState,
    spec: BackupTaskSpec,
    protection_id: &str,
    group_id: &str,
) -> Result<Value, String> {
    let source = spec.source.clone();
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
        .record_job_with_meta(
            &created.uuid,
            protection_id,
            group_id,
            &source,
            "backup",
            "starting",
        )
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
