use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Extension, Json, Router,
};
use clap::Parser;
use fpt::agent::{
    AgentSystemInfo, BackupFormatArg, BackupTaskSpec, EventCallback, IndexTaskSpec, MountTaskSpec,
    RestorePolicyArg, RestoreTaskSpec, UnmountTaskSpec,
};
use fpt::auth::{required_role, Auth, Role};
use fpt::protect_manager::{
    validate_backup_inputs, validate_backup_paths, CopyIndexRecord, CreateHost, CreateProtection,
    CreateSla, CreateUser, Host, JobEvent, JobRecord, PmError, PmStore, Protection, Sla,
    UpdateHost, UpdateProtection, UpdateSla, UpdateUser, User,
};
use fpt::storage::{DataAccess, LeaseState, Operation, ResourceLease};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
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
    /// Public base URL advertised to Agents for event callbacks.
    #[arg(long)]
    public_url: Option<String>,
    /// Shared token used by Agents when posting job events.
    #[arg(long)]
    event_token: Option<String>,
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
    public_url: String,
    event_token: String,
    pm_db_path: PathBuf,
    listen_host: String,
    listen_port: u16,
    ui_dir: PathBuf,
    sla_tick_secs: u64,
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
    #[serde(default)]
    create_index: bool,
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
    system: Option<AgentSystemInfo>,
}

#[derive(Debug, Serialize)]
struct SystemInfo {
    mode: &'static str,
    version: &'static str,
    protect_server_url: String,
    public_url: String,
    manager_host: String,
    manager_port: u16,
    database_type: &'static str,
    database_path: String,
    database_size_bytes: u64,
    ui_dir: String,
    session_ttl_secs: u64,
    sla_tick_secs: u64,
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
    let public_url = cli
        .public_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", cli.port))
        .trim_end_matches('/')
        .to_string();
    let event_token = cli
        .event_token
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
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
        public_url,
        event_token,
        pm_db_path: cli.pm_db.clone(),
        listen_host: cli.host.clone(),
        listen_port: cli.port,
        ui_dir: cli.ui_dir.clone(),
        sla_tick_secs: cli.sla_tick_secs.max(1),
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
        .route("/protections/:id/copies", get(list_protection_copies))
        .route(
            "/protections/:id/copies/:copy_name",
            delete(delete_protection_copy),
        )
        .route(
            "/protections/:id/copies/:copy_name/restore",
            post(restore_protection_copy),
        )
        .route(
            "/protections/:id/copies/:copy_name/mount",
            post(mount_protection_copy),
        )
        .route(
            "/protections/:id/copies/:copy_name/index",
            get(get_copy_index).post(create_copy_index),
        )
        .route(
            "/protections/:id/copies/:copy_name/tree",
            get(list_copy_tree),
        )
        .route("/protections/:id/mounts", get(list_protection_mounts))
        .route("/mounts/:job_id/unmount", post(unmount_job))
        .route("/backups", post(create_backup_task))
        .route("/slas", get(list_slas).post(create_sla))
        .route("/slas/:id", get(get_sla).put(update_sla).delete(delete_sla))
        .route("/jobs", get(list_jobs))
        .route("/jobs/export", post(export_job_logs))
        .route("/jobs/:id", get(get_job))
        .route("/jobs/:id/logs", get(get_job_logs))
        .route("/jobs/:id/events", get(get_job_events))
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
        .route("/internal/pm/jobs/:id/events", post(ingest_job_events))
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
    apply_host_check(&state, &id, &check).map_err(ApiError::pm)?;
    Ok(Json(check))
}

async fn system_info(State(state): State<AppState>) -> ApiResult<SystemInfo> {
    let hosts = state.store.list_hosts().map_err(ApiError::pm)?;
    let distributed = if hosts.is_empty() {
        !is_loopback_url(&state.protect_server_url)
    } else {
        hosts.iter().any(|host| !is_loopback_url(&host.agent_url))
    };
    let database_size_bytes = std::fs::metadata(&state.pm_db_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    Ok(Json(SystemInfo {
        mode: if distributed {
            "distributed"
        } else {
            "standalone"
        },
        version: env!("CARGO_PKG_VERSION"),
        protect_server_url: state.protect_server_url.clone(),
        public_url: state.public_url.clone(),
        manager_host: state.listen_host.clone(),
        manager_port: state.listen_port,
        database_type: "SQLite (rusqlite bundled)",
        database_path: state.pm_db_path.to_string_lossy().into_owned(),
        database_size_bytes,
        ui_dir: state.ui_dir.to_string_lossy().into_owned(),
        session_ttl_secs: state.session_ttl_secs,
        sla_tick_secs: state.sla_tick_secs,
        hosts_total: hosts.len(),
        hosts_online: hosts.iter().filter(|host| host.status == "online").count(),
    }))
}

async fn update_host_status(state: &AppState, mut host: Host) -> Host {
    let check = probe_agent(state, &host.agent_url).await;
    match apply_host_check(state, &host.id, &check) {
        Ok(updated) => updated,
        Err(err) => {
            log::warn!("failed to persist agent status for {}: {err}", host.id);
            host.status = check.status.clone();
            host
        }
    }
}

fn apply_host_check(state: &AppState, id: &str, check: &AgentCheck) -> Result<Host, PmError> {
    match &check.system {
        Some(system) => state.store.set_host_probe(id, &check.status, system),
        None => state.store.set_host_status(id, &check.status),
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
                system: None,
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
            system: None,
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
                system: None,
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
            system: None,
        };
    }
    let Some(result) = envelope.result else {
        return AgentCheck {
            ok: false,
            status: "unreachable".into(),
            latency_ms: elapsed,
            tasks: None,
            error: Some("agent handshake returned no result".into()),
            system: None,
        };
    };
    let healthy = result.get("status").and_then(Value::as_str) == Some("ok");
    let system = result
        .get("system")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok());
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
        system,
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

#[derive(Debug, Serialize)]
struct CopyRecord {
    lease_id: String,
    copy_id: String,
    copy_name: String,
    protection_id: String,
    job_id: String,
    source_path: String,
    format: String,
    copy_type: String,
    state: LeaseState,
    created_at_unix: u64,
    retention_until_unix: Option<u64>,
    index_state: String,
    index_entries: u64,
    indexed_at_unix: Option<u64>,
    index_error: String,
}

impl CopyRecord {
    fn from_lease(lease: ResourceLease) -> Self {
        let mut parts = lease.copy_name.split('_');
        let _prefix = parts.next();
        let format = match parts
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase()
            .as_str()
        {
            "AGGR" | "AGGREGATED" => "aggregated",
            _ => "common",
        };
        let copy_type = match parts
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase()
            .as_str()
        {
            "INC" | "INCREMENTAL" => "incremental",
            _ => "full",
        };
        Self {
            lease_id: lease.lease_id,
            copy_id: lease.copy_id,
            copy_name: lease.copy_name,
            protection_id: lease.protection_id,
            source_path: lease
                .access
                .iter()
                .find_map(|access| match access {
                    DataAccess::Local { path } => Some(path.to_string_lossy().into_owned()),
                    _ => None,
                })
                .unwrap_or_default(),
            job_id: lease.job_id,
            format: format.to_string(),
            copy_type: copy_type.to_string(),
            state: lease.state,
            created_at_unix: lease.created_at_unix,
            retention_until_unix: lease.retention_until_unix,
            index_state: "missing".to_string(),
            index_entries: 0,
            indexed_at_unix: None,
            index_error: String::new(),
        }
    }
}

async fn list_protection_copies(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<CopyRecord>> {
    state.store.get_protection(&id).map_err(ApiError::pm)?;
    let value = protect_server_rpc(&state, "copy.list", json!({ "protection_id": id }))
        .await
        .map_err(ApiError::bad_gateway)?;
    let leases: Vec<ResourceLease> = serde_json::from_value(value)
        .map_err(|err| ApiError::bad_gateway(format!("invalid copy list: {err}")))?;
    let indexes = state
        .store
        .list_copy_indexes(&id)
        .map_err(ApiError::pm)?
        .into_iter()
        .map(|index| (index.copy_name.clone(), index))
        .collect::<std::collections::HashMap<_, _>>();
    let mut copies: Vec<CopyRecord> = leases
        .into_iter()
        .filter(|lease| lease.operation == Operation::Backup)
        .map(CopyRecord::from_lease)
        .map(|mut copy| {
            if let Some(index) = indexes.get(&copy.copy_name) {
                copy.index_state = index.state.clone();
                copy.index_entries = index.entries;
                copy.indexed_at_unix = index.indexed_at_unix;
                copy.index_error = index.error.clone();
            }
            copy
        })
        .collect();
    copies.sort_by(|left, right| right.created_at_unix.cmp(&left.created_at_unix));
    Ok(Json(copies))
}

async fn find_copy(
    state: &AppState,
    protection_id: &str,
    copy_name: &str,
) -> Result<CopyRecord, ApiError> {
    let value = protect_server_rpc(
        state,
        "copy.list",
        json!({ "protection_id": protection_id }),
    )
    .await
    .map_err(ApiError::bad_gateway)?;
    let leases: Vec<ResourceLease> = serde_json::from_value(value)
        .map_err(|err| ApiError::bad_gateway(format!("invalid copy list: {err}")))?;
    let mut copy = leases
        .into_iter()
        .filter(|lease| lease.operation == Operation::Backup)
        .map(CopyRecord::from_lease)
        .find(|copy| copy.copy_name == copy_name)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "copy not found"))?;
    if let Some(index) = state
        .store
        .get_copy_index(protection_id, copy_name)
        .map_err(ApiError::pm)?
    {
        copy.index_state = index.state;
        copy.index_entries = index.entries;
        copy.indexed_at_unix = index.indexed_at_unix;
        copy.index_error = index.error;
    }
    Ok(copy)
}

async fn delete_protection_copy(
    State(state): State<AppState>,
    Path((id, copy_name)): Path<(String, String)>,
) -> ApiResult<Value> {
    let copy = find_copy(&state, &id, &copy_name).await?;
    let value = protect_server_rpc(&state, "copy.delete", json!({ "lease_id": copy.lease_id }))
        .await
        .map_err(ApiError::bad_gateway)?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
struct RestoreCopyRequest {
    #[serde(default = "default_restore_mode")]
    target_mode: String,
    #[serde(default)]
    target: String,
    #[serde(default = "default_restore_policy_name")]
    policy: String,
    #[serde(default)]
    paths: Vec<String>,
}

fn default_restore_mode() -> String {
    "original".to_string()
}

fn default_restore_policy_name() -> String {
    "replace".to_string()
}

fn normalize_fine_paths(paths: &[String]) -> Result<Vec<String>, PmError> {
    let mut normalized = Vec::new();
    for raw in paths {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        if !raw.starts_with('/') {
            return Err(PmError::Invalid(
                "fine-grained restore paths must start with '/'".into(),
            ));
        }
        if raw.split('/').any(|part| part == "..") {
            return Err(PmError::Invalid(
                "fine-grained restore paths must not contain '..'".into(),
            ));
        }
        let path = fpt::path_util::normalize_logical(raw);
        if !normalized.contains(&path) {
            normalized.push(path);
        }
    }
    normalized.sort();
    let mut pruned = Vec::new();
    for path in normalized {
        let covered = pruned.iter().any(|selected: &String| {
            selected == "/"
                || path == *selected
                || path.starts_with(&format!("{}/", selected.trim_end_matches('/')))
        });
        if !covered {
            pruned.push(path);
        }
    }
    Ok(pruned)
}

async fn restore_protection_copy(
    State(state): State<AppState>,
    Path((id, copy_name)): Path<(String, String)>,
    Json(request): Json<RestoreCopyRequest>,
) -> ApiResult<Value> {
    let protection = state.store.get_protection(&id).map_err(ApiError::pm)?;
    let host = state
        .store
        .get_host(&protection.host_id)
        .map_err(ApiError::pm)?;
    let copy = find_copy(&state, &id, &copy_name).await?;
    let target = match request.target_mode.as_str() {
        "original" => protection.source.clone(),
        "new" => {
            let target = request.target.trim().to_string();
            if target.is_empty()
                || (!target.starts_with('/')
                    && !target.starts_with("nfs://")
                    && !target.starts_with("smb://"))
            {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "new restore target must be an absolute path or nfs:// / smb:// URL",
                ));
            }
            target
        }
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "target_mode must be original or new",
            ))
        }
    };
    let policy = match request.policy.as_str() {
        "replace" => RestorePolicyArg::Replace,
        "skip" => RestorePolicyArg::Skip,
        "newer" | "keep_newer" => RestorePolicyArg::KeepNewer,
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "policy must be replace, skip, or newer",
            ))
        }
    };
    let paths = normalize_fine_paths(&request.paths).map_err(ApiError::pm)?;
    if !paths.is_empty() {
        if copy.format != "common" {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "fine-grained restore is not supported for aggregated copies yet",
            ));
        }
        if copy.index_state != "ready" {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "file-set index is not ready for this copy",
            ));
        }
    }
    let spec = RestoreTaskSpec {
        copy_source: String::new(),
        target: target.clone(),
        agent_url: Some(host.agent_url.clone()),
        protection_id: Some(protection.id.clone()),
        copy_name: Some(copy.copy_name.clone()),
        policy,
        paths,
        event_callback: Some(EventCallback {
            url: format!("{}/internal/pm/jobs", state.public_url),
            token: state.event_token.clone(),
        }),
        ..RestoreTaskSpec::default()
    };
    let value = protect_server_rpc(
        &state,
        "task.create_restore",
        serde_json::to_value(&spec)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?,
    )
    .await
    .map_err(ApiError::bad_gateway)?;
    let created: CreatedTask = serde_json::from_value(value.clone())
        .map_err(|err| ApiError::bad_gateway(format!("invalid restore response: {err}")))?;
    state
        .store
        .record_job_with_details(
            &created.uuid,
            &protection.id,
            "",
            &format!("restore {}", copy.copy_name),
            &host.agent_url,
            &copy.format,
            &copy.copy_type,
            "restore",
            "pending",
        )
        .map_err(ApiError::pm)?;
    let state2 = state.clone();
    let task_id = created.uuid.clone();
    tokio::spawn(async move {
        monitor_job(state2, task_id).await;
    });
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
struct MountCopyRequest {
    host_id: String,
    #[serde(default)]
    sudo_password: String,
}

#[derive(Debug, Serialize)]
struct MountRecord {
    job_id: String,
    mount_point: String,
    copy_name: String,
    protection_id: String,
    agent_url: String,
    state: String,
}

async fn mount_protection_copy(
    State(state): State<AppState>,
    Path((id, copy_name)): Path<(String, String)>,
    Json(request): Json<MountCopyRequest>,
) -> ApiResult<Value> {
    let protection = state.store.get_protection(&id).map_err(ApiError::pm)?;
    let host = state
        .store
        .get_host(&request.host_id)
        .map_err(ApiError::pm)?;
    if host.status != "online" {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "host is not online"));
    }
    if !host.os.eq_ignore_ascii_case("linux") {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "live mount is currently supported only on Linux hosts",
        ));
    }
    if request.sudo_password.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "sudo password is required",
        ));
    }
    let copy = find_copy(&state, &id, &copy_name).await?;
    if copy.source_path.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "copy has no local access path",
        ));
    }
    let spec = MountTaskSpec {
        copy_source: copy.source_path.clone(),
        protection_id: Some(protection.id.clone()),
        copy_name: Some(copy.copy_name.clone()),
        agent_url: Some(host.agent_url.clone()),
        mount_point: None,
        sudo_password: Some(request.sudo_password),
        event_callback: Some(EventCallback {
            url: format!("{}/internal/pm/jobs", state.public_url),
            token: state.event_token.clone(),
        }),
        verbose: 0,
    };
    let value = protect_server_rpc(
        &state,
        "task.create_mount",
        serde_json::to_value(&spec)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?,
    )
    .await
    .map_err(ApiError::bad_gateway)?;
    let created: CreatedTask = serde_json::from_value(value.clone())
        .map_err(|err| ApiError::bad_gateway(format!("invalid mount response: {err}")))?;
    let mount_point = format!("/mnt/fpt/livemnt/{}", created.uuid);
    state
        .store
        .record_job_with_details(
            &created.uuid,
            &protection.id,
            "",
            &copy.copy_name,
            &host.agent_url,
            &copy.format,
            &copy.copy_type,
            "instant_mount",
            "pending",
        )
        .map_err(ApiError::pm)?;
    state
        .store
        .set_job_mount_point(&created.uuid, &mount_point)
        .map_err(ApiError::pm)?;
    let state2 = state.clone();
    let task_id = created.uuid.clone();
    tokio::spawn(async move {
        monitor_job(state2, task_id).await;
    });
    Ok(Json(
        json!({ "uuid": created.uuid, "mount_point": mount_point }),
    ))
}

async fn list_protection_mounts(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<MountRecord>> {
    state.store.get_protection(&id).map_err(ApiError::pm)?;
    let jobs = state.store.list_jobs().map_err(ApiError::pm)?;
    let unmounted: std::collections::HashSet<String> = jobs
        .iter()
        .filter(|job| {
            job.kind == "instant_unmount"
                && matches!(job.state.as_str(), "succeed" | "partial_succeed")
        })
        .map(|job| job.mount_point.clone())
        .collect();
    let mounts = jobs
        .into_iter()
        .filter(|job| job.protection_id == id && job.kind == "instant_mount")
        .filter(|job| matches!(job.state.as_str(), "succeed" | "partial_succeed"))
        .filter(|job| !job.mount_point.is_empty() && !unmounted.contains(&job.mount_point))
        .map(|job| MountRecord {
            job_id: job.id,
            mount_point: job.mount_point,
            copy_name: job.source,
            protection_id: job.protection_id,
            agent_url: job.agent_url,
            state: job.state,
        })
        .collect();
    Ok(Json(mounts))
}

#[derive(Debug, Deserialize)]
struct CopyTreeQuery {
    #[serde(default = "default_tree_path")]
    path: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn default_tree_path() -> String {
    "/".to_string()
}

async fn get_copy_index(
    State(state): State<AppState>,
    Path((id, copy_name)): Path<(String, String)>,
) -> ApiResult<Value> {
    let protection = state.store.get_protection(&id).map_err(ApiError::pm)?;
    let host = state
        .store
        .get_host(&protection.host_id)
        .map_err(ApiError::pm)?;
    find_copy(&state, &id, &copy_name).await?;
    match protect_server_rpc(
        &state,
        "copy.index_status",
        json!({
            "protection_id": id,
            "copy_name": copy_name,
            "agent_url": host.agent_url,
            "path": "/",
        }),
    )
    .await
    {
        Ok(value) if !value.is_null() => Ok(Json(value)),
        Ok(_) | Err(_) => {
            let stored = state
                .store
                .get_copy_index(&id, &copy_name)
                .map_err(ApiError::pm)?;
            Ok(Json(
                serde_json::to_value(stored.unwrap_or_else(|| CopyIndexRecord {
                    protection_id: id,
                    copy_name,
                    state: "missing".to_string(),
                    ..CopyIndexRecord::default()
                }))
                .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?,
            ))
        }
    }
}

async fn create_copy_index(
    State(state): State<AppState>,
    Path((id, copy_name)): Path<(String, String)>,
) -> ApiResult<Value> {
    let protection = state.store.get_protection(&id).map_err(ApiError::pm)?;
    let host = state
        .store
        .get_host(&protection.host_id)
        .map_err(ApiError::pm)?;
    let copy = find_copy(&state, &id, &copy_name).await?;
    let uuid = submit_index_job(
        state.clone(),
        protection.clone(),
        host.clone(),
        copy.copy_id.clone(),
        copy.copy_name.clone(),
        copy.format.clone(),
        copy.copy_type.clone(),
        true,
    )
    .await?;
    let state2 = state.clone();
    let task_id = uuid.clone();
    tokio::spawn(async move {
        monitor_job(state2, task_id).await;
    });
    Ok(Json(json!({ "uuid": uuid })))
}

async fn list_copy_tree(
    State(state): State<AppState>,
    Path((id, copy_name)): Path<(String, String)>,
    Query(query): Query<CopyTreeQuery>,
) -> ApiResult<Value> {
    let protection = state.store.get_protection(&id).map_err(ApiError::pm)?;
    let host = state
        .store
        .get_host(&protection.host_id)
        .map_err(ApiError::pm)?;
    let copy = find_copy(&state, &id, &copy_name).await?;
    if copy.index_state != "ready" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "file-set index is not ready for this copy",
        ));
    }
    let value = protect_server_rpc(
        &state,
        "copy.index_list",
        json!({
            "protection_id": id,
            "copy_name": copy_name,
            "agent_url": host.agent_url,
            "path": query.path,
            "cursor": query.cursor,
            "limit": query.limit,
        }),
    )
    .await
    .map_err(ApiError::bad_gateway)?;
    Ok(Json(value))
}

async fn submit_index_job(
    state: AppState,
    protection: Protection,
    host: Host,
    copy_id: String,
    copy_name: String,
    format: String,
    copy_type: String,
    force: bool,
) -> Result<String, ApiError> {
    if !force {
        if let Some(existing) = state
            .store
            .get_copy_index(&protection.id, &copy_name)
            .map_err(ApiError::pm)?
        {
            if matches!(existing.state.as_str(), "ready" | "building") {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "file-set index is already ready or being built",
                ));
            }
        }
    }
    let spec = IndexTaskSpec {
        copy_source: String::new(),
        protection_id: Some(protection.id.clone()),
        copy_id: Some(copy_id.clone()),
        copy_name: Some(copy_name.clone()),
        agent_url: Some(host.agent_url.clone()),
        force,
        temp_dir: PathBuf::from("/tmp/fpt"),
        event_callback: Some(EventCallback {
            url: format!("{}/internal/pm/jobs", state.public_url),
            token: state.event_token.clone(),
        }),
        verbose: 0,
    };
    let value = protect_server_rpc(
        &state,
        "task.create_index",
        serde_json::to_value(&spec)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?,
    )
    .await
    .map_err(ApiError::bad_gateway)?;
    let created: CreatedTask = serde_json::from_value(value)
        .map_err(|err| ApiError::bad_gateway(format!("invalid index response: {err}")))?;
    state
        .store
        .record_job_with_details(
            &created.uuid,
            &protection.id,
            "",
            &copy_name,
            &host.agent_url,
            &format,
            &copy_type,
            "fileset_index",
            "pending",
        )
        .map_err(ApiError::pm)?;
    state
        .store
        .upsert_copy_index(&CopyIndexRecord {
            protection_id: protection.id.clone(),
            copy_id: copy_id.clone(),
            copy_name: copy_name.clone(),
            state: "building".to_string(),
            ..CopyIndexRecord::default()
        })
        .map_err(ApiError::pm)?;
    Ok(created.uuid)
}

async fn maybe_schedule_index(state: &AppState, backup_job_id: &str) -> Option<String> {
    let job = match state.store.get_job(backup_job_id) {
        Ok(job) => job,
        Err(_) => return None,
    };
    if job.kind != "backup" || !job.index_on_complete {
        return None;
    }
    let protection = match state.store.get_protection(&job.protection_id) {
        Ok(protection) => protection,
        Err(err) => {
            log::warn!("cannot schedule index for {backup_job_id}: {err}");
            return None;
        }
    };
    let host = match state.store.get_host(&protection.host_id) {
        Ok(host) => host,
        Err(err) => {
            log::warn!("cannot schedule index for {backup_job_id}: {err}");
            return None;
        }
    };
    let value = match protect_server_rpc(
        state,
        "copy.list",
        json!({ "protection_id": protection.id }),
    )
    .await
    {
        Ok(value) => value,
        Err(err) => {
            log::warn!("cannot list copies for index scheduling: {err}");
            return None;
        }
    };
    let leases: Vec<ResourceLease> = match serde_json::from_value(value) {
        Ok(leases) => leases,
        Err(err) => {
            log::warn!("invalid copy list for index scheduling: {err}");
            return None;
        }
    };
    let Some(copy) = leases
        .into_iter()
        .filter(|lease| lease.operation == Operation::Backup)
        .find(|lease| lease.job_id == backup_job_id)
        .map(CopyRecord::from_lease)
    else {
        log::warn!("no copy found for completed backup {backup_job_id}");
        return None;
    };
    if let Ok(Some(index)) = state.store.get_copy_index(&protection.id, &copy.copy_name) {
        if matches!(index.state.as_str(), "ready" | "building") {
            return None;
        }
    }
    match submit_index_job(
        state.clone(),
        protection.clone(),
        host.clone(),
        copy.copy_id.clone(),
        copy.copy_name.clone(),
        copy.format.clone(),
        copy.copy_type.clone(),
        false,
    )
    .await
    {
        Ok(uuid) => Some(uuid),
        Err(err) => {
            log::warn!(
                "failed to submit file-set index for {}: {}",
                copy.copy_name,
                err.message
            );
            let _ = state.store.upsert_copy_index(&CopyIndexRecord {
                protection_id: protection.id.clone(),
                copy_id: copy.copy_id.clone(),
                copy_name: copy.copy_name.clone(),
                state: "failed".to_string(),
                error: err.message,
                ..CopyIndexRecord::default()
            });
            None
        }
    }
}

fn finish_index_job(state: &AppState, job: &JobRecord, result: &Value) {
    let Some(protection) = state.store.get_protection(&job.protection_id).ok() else {
        return;
    };
    let stats = result.get("stats");
    let mut record = CopyIndexRecord {
        protection_id: protection.id.clone(),
        copy_name: job.source.clone(),
        state: if job.state == "succeed" {
            "ready"
        } else {
            "failed"
        }
        .to_string(),
        error: if job.state == "succeed" {
            String::new()
        } else {
            job.message.clone()
        },
        indexed_at_unix: Some(now_unix()),
        dirs: stats
            .and_then(|v| v.get("total_dirs"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        files: stats
            .and_then(|v| v.get("total_files"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        bytes: stats
            .and_then(|v| v.get("total_bytes"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        ..CopyIndexRecord::default()
    };
    record.entries = record.dirs.saturating_add(record.files);
    if let Err(err) = state.store.upsert_copy_index(&record) {
        log::warn!(
            "failed to persist copy index state for {}: {err}",
            job.source
        );
    }
}

#[derive(Debug, Deserialize)]
struct UnmountRequest {
    #[serde(default)]
    sudo_password: String,
}

async fn unmount_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Json(request): Json<UnmountRequest>,
) -> ApiResult<Value> {
    if request.sudo_password.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "sudo password is required",
        ));
    }
    let mount = state.store.get_job(&job_id).map_err(ApiError::pm)?;
    if mount.kind != "instant_mount" || mount.mount_point.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "job is not an active live mount",
        ));
    }
    let spec = UnmountTaskSpec {
        mount_point: mount.mount_point.clone(),
        protection_id: Some(mount.protection_id.clone()),
        copy_name: Some(mount.source.clone()),
        agent_url: Some(mount.agent_url.clone()),
        sudo_password: Some(request.sudo_password),
        event_callback: Some(EventCallback {
            url: format!("{}/internal/pm/jobs", state.public_url),
            token: state.event_token.clone(),
        }),
        verbose: 0,
    };
    let value = protect_server_rpc(
        &state,
        "task.create_unmount",
        serde_json::to_value(&spec)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?,
    )
    .await
    .map_err(ApiError::bad_gateway)?;
    let created: CreatedTask = serde_json::from_value(value.clone())
        .map_err(|err| ApiError::bad_gateway(format!("invalid unmount response: {err}")))?;
    state
        .store
        .record_job_with_details(
            &created.uuid,
            &mount.protection_id,
            "",
            &mount.mount_point,
            &mount.agent_url,
            &mount.format,
            &mount.copy_type,
            "instant_unmount",
            "pending",
        )
        .map_err(ApiError::pm)?;
    state
        .store
        .set_job_mount_point(&created.uuid, &mount.mount_point)
        .map_err(ApiError::pm)?;
    let state2 = state.clone();
    let task_id = created.uuid.clone();
    tokio::spawn(async move {
        monitor_job(state2, task_id).await;
    });
    Ok(Json(value))
}

async fn protect_server_rpc(
    state: &AppState,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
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
    envelope
        .result
        .ok_or_else(|| "ProtectServer response has no result".to_string())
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
        let response = submit_backup_spec(
            &state,
            spec,
            "",
            &group_id,
            &host.agent_url,
            request.create_index,
        )
        .await
        .map_err(ApiError::bad_gateway)?;
        let uuid = response
            .get("uuid")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::bad_gateway("ProtectServer response has no task UUID"))?
            .to_string();
        tasks.push(BackupTaskRef { uuid, source: path });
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
            response
                .text()
                .await
                .unwrap_or_else(|_| "agent browse failed".into()),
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
    fetch_job_logs(&state, &id).await
}

async fn fetch_job_logs(state: &AppState, id: &str) -> Result<String, ApiError> {
    let mut errors = Vec::new();

    // Prefer the Agent that executed the task. This keeps the log available
    // even when ProtectServer has restarted or no longer retains the task.
    if let Some(agent_url) = job_agent_url(state, id) {
        match state
            .agent_http
            .get(format!("{agent_url}/tasks/{id}/logs"))
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                return response
                    .text()
                    .await
                    .map_err(|err| ApiError::bad_gateway(format!("invalid agent logs: {err}")));
            }
            Ok(response) => errors.push(format!(
                "agent returned {} for task logs",
                response.status()
            )),
            Err(err) => errors.push(format!("agent logs request failed: {err}")),
        }
    }

    let mut request = state
        .http
        .get(format!("{}/tasks/{id}/logs", state.protect_server_url));
    if let Some(token) = &state.protect_server_token {
        request = request.bearer_auth(token);
    }
    match request.send().await {
        Ok(response) if response.status().is_success() => response
            .text()
            .await
            .map_err(|err| ApiError::bad_gateway(format!("invalid task logs: {err}"))),
        Ok(response) => Err(ApiError::bad_gateway(format!(
            "ProtectServer returned {} for task logs{}",
            response.status(),
            format_errors(&errors)
        ))),
        Err(err) => Err(ApiError::bad_gateway(format!(
            "ProtectServer logs request failed: {err}{}",
            format_errors(&errors)
        ))),
    }
}

#[derive(Debug, Deserialize)]
struct ExportJobsRequest {
    ids: Vec<String>,
}

async fn export_job_logs(
    State(state): State<AppState>,
    Json(request): Json<ExportJobsRequest>,
) -> Result<Response, ApiError> {
    if request.ids.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "no jobs selected"));
    }
    if request.ids.len() > 100 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "select at most 100 jobs",
        ));
    }

    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for id in request.ids {
        let job = state.store.get_job(&id).map_err(ApiError::pm)?;
        let job_json = serde_json::to_vec_pretty(&job)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;
        zip.start_file(format!("{id}/job.json"), options)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;
        zip.write_all(&job_json)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;

        let events = state.store.list_job_events(&id).map_err(ApiError::pm)?;
        let events_json = serde_json::to_vec_pretty(&events)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;
        zip.start_file(format!("{id}/events.json"), options)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;
        zip.write_all(&events_json)
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;

        match fetch_job_logs(&state, &id).await {
            Ok(logs) => {
                zip.start_file(format!("{id}/agent.log"), options)
                    .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;
                zip.write_all(logs.as_bytes())
                    .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?;
            }
            Err(err) => {
                zip.start_file(format!("{id}/log-error.txt"), options)
                    .map_err(|zip_err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, zip_err))?;
                zip.write_all(err.message.as_bytes())
                    .map_err(|zip_err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, zip_err))?;
            }
        }

        if let Some(agent_url) = job_agent_url(&state, &id) {
            if let Ok(response) = state
                .agent_http
                .get(format!("{agent_url}/tasks/{id}/failures"))
                .send()
                .await
            {
                if response.status().is_success() {
                    if let Ok(Value::Array(files)) = response.json::<Value>().await {
                        for file in files {
                            let name = file
                                .get("name")
                                .and_then(Value::as_str)
                                .and_then(|name| std::path::Path::new(name).file_name())
                                .and_then(|name| name.to_str())
                                .unwrap_or("failures.json");
                            let content = file
                                .get("content")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            zip.start_file(format!("{id}/failures/{name}"), options)
                                .map_err(|err| {
                                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err)
                                })?;
                            zip.write_all(content.as_bytes()).map_err(|err| {
                                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err)
                            })?;
                        }
                    }
                }
            }
        }
    }

    let bytes = zip
        .finish()
        .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))?
        .into_inner();
    let filename = format!(
        "fpt-job-logs-{}.zip",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .body(Body::from(bytes))
        .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err))
}

async fn get_job_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<JobEvent>> {
    state
        .store
        .list_job_events(&id)
        .map(Json)
        .map_err(ApiError::pm)
}

#[derive(Debug, Deserialize)]
struct IncomingJobEvent {
    #[serde(default)]
    at: String,
    label: String,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    level: i32,
}

#[derive(Debug, Deserialize)]
struct IncomingJobEvents {
    events: Vec<IncomingJobEvent>,
}

async fn ingest_job_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(batch): Json<IncomingJobEvents>,
) -> ApiResult<Value> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if token != state.event_token {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid event token",
        ));
    }
    if batch.events.len() > 100 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "too many events in one request",
        ));
    }
    let mut accepted = 0usize;
    for event in batch.events {
        let label = event.label.trim();
        if label.is_empty() || label.len() > 128 {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid event label",
            ));
        }
        let at = if event.at.trim().is_empty() {
            chrono::Utc::now().to_rfc3339()
        } else {
            event.at
        };
        state
            .store
            .append_job_event(&id, &at, label, &event.params, event.level)
            .map_err(ApiError::pm)?;
        accepted += 1;
    }
    Ok(Json(json!({ "accepted": accepted })))
}

fn job_agent_url(state: &AppState, id: &str) -> Option<String> {
    let job = state.store.get_job(id).ok()?;
    if !job.agent_url.trim().is_empty() {
        return Some(job.agent_url);
    }
    if job.protection_id.is_empty() {
        return None;
    }
    let protection = state.store.get_protection(&job.protection_id).ok()?;
    let host = state.store.get_host(&protection.host_id).ok()?;
    (!host.agent_url.trim().is_empty()).then_some(host.agent_url)
}

fn format_errors(errors: &[String]) -> String {
    if errors.is_empty() {
        String::new()
    } else {
        format!("; {}", errors.join("; "))
    }
}

async fn get_job_live(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Value> {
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
    let server_result = async {
        let response = request.send().await.map_err(|err| {
            ApiError::bad_gateway(format!("ProtectServer task request failed: {err}"))
        })?;
        if !response.status().is_success() {
            return Err(ApiError::bad_gateway(format!(
                "ProtectServer returned {} for task",
                response.status()
            )));
        }
        let envelope: RpcEnvelope = response.json().await.map_err(|err| {
            ApiError::bad_gateway(format!("invalid ProtectServer response: {err}"))
        })?;
        if let Some(error) = envelope.error {
            return Err(ApiError::bad_gateway(format!(
                "ProtectServer error {}: {}",
                error.code, error.message
            )));
        }
        envelope
            .result
            .ok_or_else(|| ApiError::bad_gateway("ProtectServer response has no result"))
    }
    .await;
    if server_result.is_ok() {
        return server_result.map(Json);
    }

    if let Some(agent_url) = job_agent_url(&state, &id) {
        let response = state
            .agent_http
            .get(format!("{agent_url}/tasks/{id}"))
            .send()
            .await
            .map_err(|err| ApiError::bad_gateway(format!("agent task request failed: {err}")))?;
        if response.status().is_success() {
            let value = response.json::<Value>().await.map_err(|err| {
                ApiError::bad_gateway(format!("invalid agent task response: {err}"))
            })?;
            return Ok(Json(value));
        }
    }
    server_result.map(Json)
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
        agent_url: Some(host.agent_url.clone()),
        protection_id: Some(protection.id.clone()),
        retention_secs: protection.retention_secs,
        format: match protection.format.as_str() {
            "aggregated" | "aggr" => BackupFormatArg::Aggregated,
            _ => BackupFormatArg::Common,
        },
        ..BackupTaskSpec::default()
    };
    submit_backup_spec(
        state,
        spec,
        &protection.id,
        "",
        &host.agent_url,
        protection.auto_index,
    )
    .await
}

async fn submit_backup_spec(
    state: &AppState,
    mut spec: BackupTaskSpec,
    protection_id: &str,
    group_id: &str,
    agent_url: &str,
    index_on_complete: bool,
) -> Result<Value, String> {
    let source = spec.source.clone();
    let format = match spec.format {
        BackupFormatArg::Common => "common",
        BackupFormatArg::Aggregated => "aggregated",
    };
    let copy_type = if spec.incremental_base.is_some() {
        "incremental"
    } else {
        "full"
    };
    spec.event_callback = Some(EventCallback {
        url: format!("{}/internal/pm/jobs", state.public_url),
        token: state.event_token.clone(),
    });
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
        .record_job_with_details(
            &created.uuid,
            protection_id,
            group_id,
            &source,
            agent_url,
            format,
            copy_type,
            "backup",
            "pending",
        )
        .map_err(|err| err.to_string())?;
    state
        .store
        .set_job_index_on_complete(&created.uuid, index_on_complete)
        .map_err(|err| err.to_string())?;
    let state2 = state.clone();
    let task_id = created.uuid.clone();
    tokio::spawn(async move {
        monitor_job(state2, task_id).await;
    });
    Ok(result)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn pm_job_state(status: &str, result: &Value) -> &'static str {
    match status {
        "created" | "starting" => "pending",
        "running" | "stopping" => "running",
        "completed" => {
            let stats = result.get("stats");
            let partial = stats
                .and_then(|stats| stats.get("subtasks_failed"))
                .and_then(Value::as_u64)
                .unwrap_or(0)
                > 0
                || stats
                    .and_then(|stats| stats.get("failed_files"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    > 0
                || stats
                    .and_then(|stats| stats.get("failed_dirs"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    > 0;
            if partial {
                "partial_succeed"
            } else {
                "succeed"
            }
        }
        "failed" | "killed" | "stopped" => "failed",
        _ => "pending",
    }
}

async fn monitor_job(state: AppState, task_id: String) {
    let mut last_state = String::new();
    let mut last_message = String::new();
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
        let pm_state = pm_job_state(status, &result);
        let message = result
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if pm_state != last_state || message != last_message {
            if let Err(err) = state.store.update_job(&task_id, pm_state, message) {
                log::warn!("failed to update PM job {task_id}: {err}");
            }
            last_state = pm_state.to_string();
            last_message = message.to_string();
        }
        if matches!(status, "completed" | "failed" | "killed" | "stopped") {
            if let Ok(job) = state.store.get_job(&task_id) {
                if job.kind == "fileset_index" {
                    finish_index_job(&state, &job, &result);
                } else if job.kind == "backup" && pm_state == "succeed" {
                    let state2 = state.clone();
                    let backup_id = task_id.clone();
                    std::thread::spawn(move || {
                        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        else {
                            return;
                        };
                        let index_task = rt.block_on(maybe_schedule_index(&state2, &backup_id));
                        if let Some(index_task) = index_task {
                            rt.block_on(monitor_job(state2, index_task));
                        }
                    });
                }
            }
            return;
        }
    }
}
