use crate::agent::io::{open_log_file, read_json_file, write_json_file, write_status_file};
use crate::agent::AgentClient;
use crate::agent::{
    BackupTaskSpec, IndexTaskSpec, MountTaskSpec, RestoreTaskSpec, ScanTaskSpec, TaskEnvelope,
    TaskKind, TaskRequest, TaskState, TaskStats, TaskStatusSnapshot, UnmountTaskSpec,
};
use crate::storage::{
    AccessMode, CapacityPolicy, DataAccess, FsHandle, ManagedBackend, NfsExportBackend,
    NfsExportConfig, Operation, PrepareRequest, Qcow2Access, Qcow2Backend, Qcow2Config,
    ResourceLease, RestoreReference, SmbShareBackend, SmbShareConfig,
};
use axum::{
    extract::{Path, Request, State},
    middleware::{self, Next},
    response::Response,
    routing::{get, post, put},
    Json, Router,
};
use chrono::Utc;
use clap::Parser;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::RwLock;
use uuid::Uuid;

mod api;
mod cli;
#[cfg(feature = "sqlite")]
mod pm;

use api::ApiError;
use cli::{Cli, FsmBackendArg, ImageAccessArg};

#[derive(Clone)]
struct ManagedTask {
    snapshot: TaskStatusSnapshot,
    status_file: PathBuf,
    log_file: PathBuf,
    lease_id: Option<String>,
    agent: Option<AgentClient>,
}

#[derive(Clone, Default)]
struct AgentTls {
    ca: Option<PathBuf>,
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
}

#[derive(Clone)]
struct ServerConfig {
    runtime_dir: PathBuf,
    agent_bin: PathBuf,
    agent: Option<AgentClient>,
    agent_tls: AgentTls,
    fsm: Option<FsHandle>,
    #[cfg(feature = "sqlite")]
    pm: Option<crate::protect_manager::PmStore>,
    #[cfg(feature = "sqlite")]
    pm_token: Option<String>,
    max_scanners_count: usize,
    max_subtasks_count: usize,
}

#[derive(Clone)]
struct AppState {
    config: Arc<ServerConfig>,
    tasks: Arc<RwLock<HashMap<String, ManagedTask>>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RpcRequest {
    #[serde(default)]
    jsonrpc: Option<String>,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<RpcError>,
}

#[derive(Debug, Serialize)]
struct RpcError {
    code: i64,
    message: String,
}

#[derive(Debug, Serialize)]
struct CreateTaskResponse {
    uuid: String,
    pid: Option<u32>,
    kind: TaskKind,
    state: TaskState,
    status_url: String,
    logs_url: String,
}

#[derive(Debug, Deserialize)]
struct CopyListParams {
    #[serde(default)]
    protection_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CopyIndexParams {
    protection_id: String,
    #[serde(default)]
    copy_id: Option<String>,
    #[serde(default)]
    copy_name: Option<String>,
    agent_url: String,
    #[serde(default = "default_index_path_rpc")]
    path: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn default_index_path_rpc() -> String {
    "/".to_string()
}

#[derive(Debug, Deserialize)]
struct CopyDeleteParams {
    lease_id: String,
}

#[derive(Debug, Deserialize)]
struct TaskIdParams {
    uuid: String,
}

/// Run the ProtectServer HTTP/RPC service.
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse_from(crate::config_file::args_with_config(false)?);

    fs::create_dir_all(&cli.runtime_dir)?;
    crate::logging::init(0);

    let agent_bin = match cli
        .agent_bin
        .clone()
        .or_else(|| std::env::var_os("FPT_AGENT_BIN").map(PathBuf::from))
    {
        Some(path) => path,
        None => default_agent_binary()?,
    };
    if cli.agent_cert.is_some() != cli.agent_key.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--agent-cert and --agent-key must be provided together",
        )
        .into());
    }
    let agent_tls = AgentTls {
        ca: cli.agent_ca.clone(),
        cert: cli.agent_cert.clone(),
        key: cli.agent_key.clone(),
    };
    let agent = match cli.agent_url.clone() {
        Some(url) => Some(build_agent_client(&agent_tls, &url)?),
        None => None,
    };

    let fsm = if let Some(url) = cli.fsm_url.clone() {
        let fsm = match (&cli.fsm_ca, &cli.fsm_cert, &cli.fsm_key) {
            (Some(ca), Some(cert), Some(key)) => {
                FsHandle::remote_with_tls(url, cli.fsm_token.clone(), ca, cert, key)?
            }
            (Some(ca), None, None) => FsHandle::remote_with_ca(url, cli.fsm_token.clone(), ca)?,
            (None, None, None) => FsHandle::remote_with_token(url, cli.fsm_token.clone())?,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--fsm-cert and --fsm-key must be provided together",
                )
                .into())
            }
        };
        Some(fsm)
    } else {
        match &cli.fsm_root {
            Some(root) => {
                let backend: ManagedBackend = match cli.fsm_backend {
                    FsmBackendArg::Dir => Arc::new(crate::storage::DirBackend::new(root)?),
                    FsmBackendArg::Nfs => {
                        let host = cli.fsm_nfs_host.clone().ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "--fsm-nfs-host is required for --fsm-backend nfs",
                            )
                        })?;
                        let mut config = NfsExportConfig::new(host);
                        config.clients = cli.fsm_nfs_clients.clone();
                        config.options = cli.fsm_nfs_options.clone();
                        config.exports_file = cli.fsm_exports_file.clone();
                        config.manage_exports = !cli.fsm_nfs_no_manage_exports;
                        Arc::new(NfsExportBackend::new(root, config)?)
                    }
                    FsmBackendArg::Smb => {
                        let host = cli.fsm_smb_host.clone().ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "--fsm-smb-host is required for --fsm-backend smb",
                            )
                        })?;
                        let mut config = SmbShareConfig::new(host);
                        config.share = cli.fsm_smb_share.clone();
                        config.username = cli.fsm_smb_user.clone();
                        config.force_user = cli.fsm_smb_force_user.clone();
                        config.password_ref = cli.fsm_smb_password_ref.clone();
                        config.manage_share = !cli.fsm_smb_no_manage_share;
                        Arc::new(SmbShareBackend::new(root, config)?)
                    }
                    FsmBackendArg::Qcow2 => {
                        let access = match cli.fsm_image_access {
                            ImageAccessArg::Local => Qcow2Access::Local,
                            ImageAccessArg::Nfs => {
                                let host = cli.fsm_nfs_host.clone().ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidInput,
                                        "--fsm-nfs-host is required for --fsm-image-access nfs",
                                    )
                                })?;
                                let mut nfs = NfsExportConfig::new(host);
                                nfs.clients = cli.fsm_nfs_clients.clone();
                                nfs.options = cli.fsm_nfs_options.clone();
                                nfs.exports_file = cli.fsm_exports_file.clone();
                                nfs.manage_exports = !cli.fsm_nfs_no_manage_exports;
                                Qcow2Access::Nfs(nfs)
                            }
                            ImageAccessArg::Smb => {
                                let host = cli.fsm_smb_host.clone().ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidInput,
                                        "--fsm-smb-host is required for --fsm-image-access smb",
                                    )
                                })?;
                                let mut smb = SmbShareConfig::new(host);
                                smb.share = cli.fsm_smb_share.clone();
                                smb.username = cli.fsm_smb_user.clone();
                                smb.force_user = cli.fsm_smb_force_user.clone();
                                smb.password_ref = cli.fsm_smb_password_ref.clone();
                                smb.manage_share = !cli.fsm_smb_no_manage_share;
                                Qcow2Access::Smb(smb)
                            }
                        };
                        let config = Qcow2Config {
                            image_format: cli.fsm_image_format.clone(),
                            virtual_size_bytes: cli
                                .fsm_image_size_gb
                                .max(1)
                                .saturating_mul(1024 * 1024 * 1024),
                            fs_type: cli.fsm_image_fs.clone(),
                            mount_options: cli.fsm_image_mount_options.clone(),
                            manage_volumes: !cli.fsm_image_no_manage,
                            nbd_device: None,
                            access,
                        };
                        Arc::new(Qcow2Backend::new(root, config)?)
                    }
                };
                let state_dir = cli
                    .fsm_state_dir
                    .clone()
                    .unwrap_or_else(|| root.join(".fsm"));
                let gib = 1024_u64 * 1024 * 1024;
                let policy = CapacityPolicy {
                    quota_bytes: (cli.fsm_quota_gb > 0)
                        .then(|| cli.fsm_quota_gb.saturating_mul(gib)),
                    min_free_percent: cli.fsm_auto_grow_threshold_percent,
                    grow_step_bytes: cli.fsm_auto_grow_step_gb.max(1).saturating_mul(gib),
                    max_repo_bytes: (cli.fsm_auto_grow_max_gb > 0)
                        .then(|| cli.fsm_auto_grow_max_gb.saturating_mul(gib)),
                };
                let mut manager = crate::storage::FsManager::persistent(backend, state_dir)?
                    .with_capacity_policy(policy);
                if let Some(mount) = &cli.fsm_project_quota_mount {
                    manager = manager.with_project_quota(crate::storage::ProjectQuota::new(mount));
                }
                Some(FsHandle::Local(manager))
            }
            None => None,
        }
    };

    #[cfg(feature = "sqlite")]
    let pm = match &cli.pm_db {
        Some(path) => Some(crate::protect_manager::PmStore::open(path)?),
        None => None,
    };

    let state = AppState {
        config: Arc::new(ServerConfig {
            runtime_dir: cli.runtime_dir.clone(),
            agent_bin,
            agent,
            agent_tls,
            fsm,
            #[cfg(feature = "sqlite")]
            pm,
            #[cfg(feature = "sqlite")]
            pm_token: cli.pm_token.clone(),
            max_scanners_count: cli.max_scanners_count.max(1),
            max_subtasks_count: cli.max_subtasks_count.max(1),
        }),
        tasks: Arc::new(RwLock::new(HashMap::new())),
    };

    let mut rpc_router = Router::new().route("/rpc", post(handle_rpc));
    if let Some(auth) =
        crate::auth::Auth::from_sources(cli.rpc_token.clone(), cli.rpc_tokens_file.as_deref())?
            .map(Arc::new)
    {
        rpc_router = rpc_router.layer(middleware::from_fn_with_state(
            auth,
            crate::auth::Auth::middleware,
        ));
    }
    if let Some(audit) = cli
        .audit_log
        .as_ref()
        .map(|path| crate::audit::AuditLog::new("protect-server", path))
        .transpose()?
    {
        rpc_router = rpc_router.layer(middleware::from_fn_with_state(
            audit,
            crate::audit::AuditLog::middleware,
        ));
    }

    let mut app = Router::new()
        .merge(rpc_router)
        .route("/health", get(get_health))
        .route("/tasks", get(get_tasks))
        .route("/tasks/:uuid", get(get_task))
        .route("/tasks/:uuid/status", get(get_task_status))
        .route("/tasks/:uuid/logs", get(get_task_logs));

    #[cfg(feature = "sqlite")]
    if state.config.pm.is_some() {
        let mut pm_routes = Router::new()
            .route("/pm/hosts", get(pm::list_hosts).post(pm::create_host))
            .route(
                "/pm/hosts/:id",
                put(pm::update_host).delete(pm::delete_host),
            )
            .route(
                "/pm/protections",
                get(pm::list_protections).post(pm::create_protection),
            )
            .route(
                "/pm/protections/:id",
                put(pm::update_protection).delete(pm::delete_protection),
            )
            .route("/pm/protections/:id/backup", post(pm::trigger_protection))
            .route("/pm/slas", get(pm::list_slas).post(pm::create_sla))
            .route("/pm/slas/:id", put(pm::update_sla).delete(pm::delete_sla))
            .route("/pm/jobs", get(pm::list_jobs))
            .route("/pm/jobs/:id", get(pm::get_job));
        if let Some(token) = state.config.pm_token.clone() {
            pm_routes = pm_routes.layer(middleware::from_fn_with_state(token, require_pm_token));
        }
        app = app.merge(pm_routes);
    }

    if let Some(router) = state.config.fsm.as_ref().and_then(FsHandle::local_router) {
        app = app.nest_service("/fsm", router);
    }

    let app = app.with_state(state.clone());

    #[cfg(feature = "sqlite")]
    if state.config.pm.is_some() && cli.sla_tick_secs > 0 {
        start_sla_scheduler(state.clone(), cli.sla_tick_secs);
    }

    if let Some(fsm) = state.config.fsm.clone() {
        if cli.gc_interval_secs > 0 {
            let interval = std::time::Duration::from_secs(cli.gc_interval_secs);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    let now = Utc::now().timestamp().max(0) as u64;
                    match fsm.gc(now).await {
                        Ok(report)
                            if !report.destroyed.is_empty() || !report.failures.is_empty() =>
                        {
                            log::info!(
                                "FSM GC: destroyed={} failures={} skipped_not_due={}",
                                report.destroyed.len(),
                                report.failures.len(),
                                report.skipped_not_due
                            );
                        }
                        Ok(_) => {}
                        Err(err) => log::warn!("FSM GC failed: {err}"),
                    }
                }
            });
        }
    }

    let bind_addr = format!("{}:{}", cli.host, cli.port);
    match (&cli.tls_cert, &cli.tls_key) {
        (Some(cert), Some(key)) => {
            let config = crate::tls::server_config(cert, key, cli.tls_client_ca.as_deref())?;
            let tls = axum_server::tls_rustls::RustlsConfig::from_config(config);
            crate::tls::spawn_reload_handler(
                tls.clone(),
                cert.clone(),
                key.clone(),
                cli.tls_client_ca.clone(),
            );
            println!("fptserver listening on https://{bind_addr}");
            axum_server::bind_rustls(bind_addr.parse()?, tls)
                .serve(app.into_make_service())
                .await?;
        }
        (None, None) => {
            let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
            println!("fptserver listening on http://{bind_addr}");
            axum::serve(listener, app)
                .with_graceful_shutdown(shutdown_signal())
                .await?;
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--tls-cert and --tls-key must be used together",
            )
            .into())
        }
    }
    if let Some(fsm) = state.config.fsm.as_ref() {
        if let Err(err) = fsm.shutdown().await {
            log::warn!("FSM shutdown failed: {err}");
        }
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
fn record_task_job(state: &AppState, snapshot: &TaskStatusSnapshot) {
    let Some(pm) = state.config.pm.as_ref() else {
        return;
    };
    let (kind, protection_id, source, format, copy_type) = match &snapshot.request {
        TaskRequest::Backup(spec) => (
            "backup",
            spec.protection_id.clone().unwrap_or_default(),
            spec.source.clone(),
            match spec.format {
                crate::agent::BackupFormatArg::Common => "common",
                crate::agent::BackupFormatArg::Aggregated => "aggregated",
            },
            if spec.incremental_base.is_some() {
                "incremental"
            } else {
                "full"
            },
        ),
        TaskRequest::Restore(spec) => (
            "restore",
            spec.protection_id.clone().unwrap_or_default(),
            spec.copy_source.clone(),
            "",
            "",
        ),
        TaskRequest::Mount(spec) => (
            "instant_mount",
            spec.protection_id.clone().unwrap_or_default(),
            spec.mount_point.clone().unwrap_or_default(),
            "",
            "",
        ),
        TaskRequest::Unmount(spec) => (
            "instant_unmount",
            spec.protection_id.clone().unwrap_or_default(),
            spec.mount_point.clone(),
            "",
            "",
        ),
        TaskRequest::Index(spec) => (
            "fileset_index",
            spec.protection_id.clone().unwrap_or_default(),
            spec.copy_name.clone().unwrap_or_default(),
            "",
            "",
        ),
        TaskRequest::Scan(_) => return,
    };
    if let Err(err) = pm.record_job_with_details(
        &snapshot.uuid,
        &protection_id,
        "",
        &source,
        "",
        format,
        copy_type,
        kind,
        task_state_name(snapshot.state),
    ) {
        log::warn!("failed to record PM job {}: {err}", snapshot.uuid);
    }
}

#[cfg(not(feature = "sqlite"))]
fn record_task_job(_state: &AppState, _snapshot: &TaskStatusSnapshot) {}

#[cfg(feature = "sqlite")]
fn update_task_job(state: &AppState, task_id: &str, task_state: TaskState, message: &str) {
    let Some(pm) = state.config.pm.as_ref() else {
        return;
    };
    if let Err(err) = pm.update_job(task_id, task_state_name(task_state), message) {
        log::warn!("failed to update PM job {task_id}: {err}");
    }
}

#[cfg(not(feature = "sqlite"))]
fn update_task_job(_state: &AppState, _task_id: &str, _task_state: TaskState, _message: &str) {}

fn task_state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Created => "created",
        TaskState::Starting => "starting",
        TaskState::Running => "running",
        TaskState::Stopping => "stopping",
        TaskState::Stopped => "stopped",
        TaskState::Completed => "completed",
        TaskState::Failed => "failed",
        TaskState::Killed => "killed",
    }
}

#[cfg(feature = "sqlite")]
fn start_sla_scheduler(state: AppState, tick_secs: u64) {
    tokio::spawn(async move {
        let interval = std::time::Duration::from_secs(tick_secs.max(1));
        loop {
            tokio::time::sleep(interval).await;
            let now = Utc::now().timestamp().max(0) as u64;
            let Some(pm) = state.config.pm.as_ref() else {
                return;
            };
            let due = match pm.due_slas(now) {
                Ok(due) => due,
                Err(err) => {
                    log::warn!("failed to query due SLAs: {err}");
                    continue;
                }
            };
            for sla in due {
                if let Err(err) = pm.mark_sla_run(&sla.id, now) {
                    log::warn!("failed to advance SLA {}: {err}", sla.id);
                    continue;
                }
                let protection = match pm.get_protection(&sla.protection_id) {
                    Ok(protection) if protection.enabled => protection,
                    Ok(_) => continue,
                    Err(err) => {
                        log::warn!("SLA {} references missing protection: {err}", sla.id);
                        continue;
                    }
                };
                let agent_url = pm
                    .get_host(&protection.host_id)
                    .ok()
                    .map(|host| host.agent_url);
                let spec = pm::spec_for_protection(&protection, agent_url);
                if let Err((code, message)) =
                    spawn_task(state.clone(), TaskRequest::Backup(spec)).await
                {
                    log::warn!("SLA {} failed to spawn task ({code}): {message}", sla.id);
                }
            }
        }
    });
}

#[cfg(feature = "sqlite")]
async fn require_pm_token(
    State(token): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, axum::http::StatusCode> {
    let authorized = request
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(|value| value == format!("Bearer {token}"))
        .unwrap_or(false)
        || request
            .headers()
            .get("x-fpt-token")
            .and_then(|value| value.to_str().ok())
            .map(|value| value == token)
            .unwrap_or(false);
    if authorized {
        Ok(next.run(request).await)
    } else {
        Err(axum::http::StatusCode::UNAUTHORIZED)
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            log::warn!("failed to install Ctrl-C handler: {err}");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => log::warn!("failed to install SIGTERM handler: {err}"),
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

/// Locate the ProtectAgent executable, preferring a sibling binary of the
/// running server. `FPT_AGENT_BIN`/`--agent-bin` override this.
fn default_agent_binary() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if let Some(dir) = exe.parent() {
        let name = format!("fpt-agent{}", std::env::consts::EXE_SUFFIX);
        let candidate = dir.join(&name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Ok(PathBuf::from(format!(
        "fpt-agent{}",
        std::env::consts::EXE_SUFFIX
    )))
}

async fn handle_rpc(
    State(state): State<AppState>,
    Json(request): Json<RpcRequest>,
) -> Json<RpcResponse> {
    let response = match dispatch_rpc(state, &request).await {
        Ok(result) => RpcResponse {
            jsonrpc: "2.0",
            id: request.id.clone(),
            result: Some(result),
            error: None,
        },
        Err((code, message)) => RpcResponse {
            jsonrpc: "2.0",
            id: request.id.clone(),
            result: None,
            error: Some(RpcError { code, message }),
        },
    };
    Json(response)
}

async fn dispatch_rpc(state: AppState, request: &RpcRequest) -> Result<Value, (i64, String)> {
    match request.method.as_str() {
        "copy.list" => {
            let params: CopyListParams = parse_rpc_params(&request.params)?;
            let Some(fsm) = state.config.fsm.as_ref() else {
                return Ok(serde_json::to_value(Vec::<ResourceLease>::new()).map_err(json_to_rpc)?);
            };
            let leases = fsm.list().await.map_err(|err| (-32002, err.to_string()))?;
            let copies = leases
                .into_iter()
                .filter(|lease| lease.operation == Operation::Backup)
                .filter(|lease| {
                    params
                        .protection_id
                        .as_deref()
                        .map(|id| lease.protection_id == id)
                        .unwrap_or(true)
                })
                .collect::<Vec<_>>();
            Ok(serde_json::to_value(copies).map_err(json_to_rpc)?)
        }
        "copy.delete" => {
            let params: CopyDeleteParams = parse_rpc_params(&request.params)?;
            let Some(fsm) = state.config.fsm.as_ref() else {
                return Err((-32002, "FSM is not enabled".to_string()));
            };
            fsm.destroy_copy(&params.lease_id)
                .await
                .map_err(|err| (-32002, err.to_string()))?;
            Ok(serde_json::json!({ "deleted": params.lease_id }))
        }
        "copy.index_list" => {
            let params: CopyIndexParams = parse_rpc_params(&request.params)?;
            let (copy_source, agent_url) = resolve_copy_index_access(&state, &params).await?;
            let agent = build_agent_client(&state.config.agent_tls, &agent_url)
                .map_err(|err| (-32003, format!("invalid agent route: {err}")))?;
            let value = agent
                .index_list(&json!({
                    "copy_source": copy_source,
                    "path": params.path,
                    "cursor": params.cursor,
                    "limit": params.limit,
                }))
                .await
                .map_err(|err| (-32002, err))?;
            Ok(value)
        }
        "copy.index_status" => {
            let params: CopyIndexParams = parse_rpc_params(&request.params)?;
            let (copy_source, agent_url) = resolve_copy_index_access(&state, &params).await?;
            let agent = build_agent_client(&state.config.agent_tls, &agent_url)
                .map_err(|err| (-32003, format!("invalid agent route: {err}")))?;
            let value = agent
                .index_status(&json!({ "copy_source": copy_source }))
                .await
                .map_err(|err| (-32002, err))?;
            Ok(value)
        }
        "task.create_scan" => {
            let params: ScanTaskSpec = parse_rpc_params(&request.params)?;
            let snapshot = spawn_task(state, TaskRequest::Scan(params)).await?;
            Ok(serde_json::to_value(create_task_response(&snapshot)).map_err(json_to_rpc)?)
        }
        "task.create_backup" => {
            let params: BackupTaskSpec = parse_rpc_params(&request.params)?;
            let snapshot = spawn_task(state, TaskRequest::Backup(params)).await?;
            Ok(serde_json::to_value(create_task_response(&snapshot)).map_err(json_to_rpc)?)
        }
        "task.create_restore" => {
            let params: RestoreTaskSpec = parse_rpc_params(&request.params)?;
            let snapshot = spawn_task(state, TaskRequest::Restore(params)).await?;
            Ok(serde_json::to_value(create_task_response(&snapshot)).map_err(json_to_rpc)?)
        }
        "task.create_mount" => {
            let params: MountTaskSpec = parse_rpc_params(&request.params)?;
            let snapshot = spawn_task(state, TaskRequest::Mount(params)).await?;
            Ok(serde_json::to_value(create_task_response(&snapshot)).map_err(json_to_rpc)?)
        }
        "task.create_unmount" => {
            let params: UnmountTaskSpec = parse_rpc_params(&request.params)?;
            let snapshot = spawn_task(state, TaskRequest::Unmount(params)).await?;
            Ok(serde_json::to_value(create_task_response(&snapshot)).map_err(json_to_rpc)?)
        }
        "task.create_index" => {
            let params: IndexTaskSpec = parse_rpc_params(&request.params)?;
            let snapshot = spawn_task(state, TaskRequest::Index(params)).await?;
            Ok(serde_json::to_value(create_task_response(&snapshot)).map_err(json_to_rpc)?)
        }
        "task.stop" => {
            let params: TaskIdParams = parse_rpc_params(&request.params)?;
            let snapshot = stop_task(state, &params.uuid).await?;
            Ok(serde_json::to_value(snapshot).map_err(json_to_rpc)?)
        }
        "task.kill" => {
            let params: TaskIdParams = parse_rpc_params(&request.params)?;
            let snapshot = kill_task(state, &params.uuid).await?;
            Ok(serde_json::to_value(snapshot).map_err(json_to_rpc)?)
        }
        "task.get" => {
            let params: TaskIdParams = parse_rpc_params(&request.params)?;
            let snapshot = get_task_snapshot(state, &params.uuid)
                .await
                .map_err(io_to_rpc)?;
            Ok(serde_json::to_value(snapshot).map_err(json_to_rpc)?)
        }
        "task.list" | "task.all" => {
            let snapshots = list_task_snapshots(state).await.map_err(io_to_rpc)?;
            Ok(serde_json::to_value(snapshots).map_err(json_to_rpc)?)
        }
        other => Err((-32601, format!("unknown method: {other}"))),
    }
}

async fn get_health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "runtime_dir": state.config.runtime_dir,
        "agent_bin": state.config.agent_bin,
        "agent_url": state.config.agent.as_ref().map(|agent| agent.base_url()),
        "fsm_enabled": state.config.fsm.is_some(),
        "fsm_local": state.config.fsm.as_ref().map(|fsm| fsm.is_local()),
        "max_scanners_count": state.config.max_scanners_count,
        "max_subtasks_count": state.config.max_subtasks_count,
    }))
}

async fn get_tasks(
    State(state): State<AppState>,
) -> Result<Json<Vec<TaskStatusSnapshot>>, ApiError> {
    Ok(Json(
        list_task_snapshots(state).await.map_err(ApiError::server)?,
    ))
}

async fn get_task(
    State(state): State<AppState>,
    Path(uuid): Path<String>,
) -> Result<Json<TaskStatusSnapshot>, ApiError> {
    Ok(Json(
        get_task_snapshot(state, &uuid)
            .await
            .map_err(ApiError::server)?,
    ))
}

async fn get_task_status(
    State(state): State<AppState>,
    Path(uuid): Path<String>,
) -> Result<Json<TaskStatusSnapshot>, ApiError> {
    Ok(Json(
        get_task_snapshot(state, &uuid)
            .await
            .map_err(ApiError::server)?,
    ))
}

async fn get_task_logs(
    State(state): State<AppState>,
    Path(uuid): Path<String>,
) -> Result<String, ApiError> {
    if let Some(agent) = task_agent(&state, &uuid).await {
        return agent.logs(&uuid).await.map_err(ApiError::server);
    }
    let tasks = state.tasks.read().await;
    let task = tasks
        .get(&uuid)
        .ok_or_else(|| ApiError::server(format!("task not found: {uuid}")))?;
    fs::read_to_string(&task.log_file).map_err(ApiError::server)
}

fn normalize_agent_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("agent URL is empty".to_string());
    }
    let mut url = reqwest::Url::parse(raw)
        .map_err(|_| "agent URL must be a valid http:// or https:// URL".to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("agent URL must use http:// or https://".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("agent URL must not contain credentials".to_string());
    }
    if url.host_str().is_none() {
        return Err("agent URL must include a host".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("agent URL must not contain a query or fragment".to_string());
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err("agent URL must not contain a path".to_string());
    }
    url.set_path("");
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn build_agent_client(tls: &AgentTls, raw_url: &str) -> Result<AgentClient, String> {
    let url = normalize_agent_url(raw_url)?;
    match (&tls.ca, &tls.cert, &tls.key) {
        (Some(ca), Some(cert), Some(key)) => AgentClient::with_tls(url, ca, cert, key),
        (Some(ca), None, None) => AgentClient::with_ca(url, ca),
        (None, None, None) => AgentClient::new(url),
        _ => Err("agent client certificate and key must be provided together".to_string()),
    }
}

async fn spawn_task(
    state: AppState,
    mut request: TaskRequest,
) -> Result<TaskStatusSnapshot, (i64, String)> {
    enforce_limits(&state, request.kind())
        .await
        .map_err(|e| (-32001, e))?;

    let task_id = Uuid::new_v4().to_string();
    if let TaskRequest::Mount(spec) = &mut request {
        if spec.mount_point.is_none() {
            spec.mount_point = Some(format!("/mnt/fpt/livemnt/{task_id}"));
        }
    }
    let task_dir = state.config.runtime_dir.join(&task_id);
    fs::create_dir_all(&task_dir).map_err(io_to_rpc)?;

    let request_file = task_dir.join("request.json");
    let status_file = task_dir.join("status.json");
    let log_file = task_dir.join("worker.log");

    let routed_agent = match &request {
        TaskRequest::Scan(spec) => spec.agent_url.as_deref(),
        TaskRequest::Backup(spec) => spec.agent_url.as_deref(),
        TaskRequest::Restore(spec) => spec.agent_url.as_deref(),
        TaskRequest::Mount(spec) => spec.agent_url.as_deref(),
        TaskRequest::Unmount(spec) => spec.agent_url.as_deref(),
        TaskRequest::Index(spec) => spec.agent_url.as_deref(),
    };
    let task_agent = match routed_agent {
        Some(url) => Some(
            build_agent_client(&state.config.agent_tls, url)
                .map_err(|err| (-32003, format!("invalid agent route: {err}")))?,
        ),
        None => state.config.agent.clone(),
    };

    // FSM-managed tasks receive resource access from the server. The guard
    // aborts/deletes newly allocated backup copies if the worker cannot spawn;
    // restore leases only release the read-only attachment.
    let mut lease_guard: Option<LeaseGuard> = None;
    if let Some(fsm) = state.config.fsm.clone() {
        match &mut request {
            TaskRequest::Backup(spec) if spec.copy_name.is_none() && spec.resume.is_none() => {
                let lease = prepare_backup_lease(&fsm, &task_id, spec)
                    .await
                    .map_err(|e| (-32002, e))?;
                let guard = LeaseGuard {
                    fsm: fsm.clone(),
                    lease_id: lease.lease_id.clone(),
                    armed: true,
                    delete_on_abort: true,
                };
                let target = access_target(&lease).map_err(|e| (-32002, e))?;
                spec.target = target;
                spec.copy_name = Some(lease.copy_name.clone());
                lease_guard = Some(guard);
            }
            TaskRequest::Restore(spec) if spec.copy_id.is_some() || spec.copy_name.is_some() => {
                let reference = RestoreReference {
                    protection_id: spec.protection_id.clone(),
                    copy_id: spec.copy_id.clone(),
                    copy_name: spec.copy_name.clone(),
                    path: None,
                };
                let lease = prepare_restore_lease(&fsm, &task_id, spec, reference)
                    .await
                    .map_err(|e| (-32002, e))?;
                let guard = LeaseGuard {
                    fsm: fsm.clone(),
                    lease_id: lease.lease_id.clone(),
                    armed: true,
                    delete_on_abort: false,
                };
                spec.copy_source = restore_access_target(&lease).map_err(|e| (-32002, e))?;
                lease_guard = Some(guard);
            }
            TaskRequest::Index(spec) if spec.copy_id.is_some() || spec.copy_name.is_some() => {
                let reference = RestoreReference {
                    protection_id: spec.protection_id.clone(),
                    copy_id: spec.copy_id.clone(),
                    copy_name: spec.copy_name.clone(),
                    path: None,
                };
                let lease = prepare_index_lease(&fsm, &task_id, spec, reference)
                    .await
                    .map_err(|e| (-32002, e))?;
                let guard = LeaseGuard {
                    fsm: fsm.clone(),
                    lease_id: lease.lease_id.clone(),
                    armed: true,
                    delete_on_abort: false,
                };
                spec.copy_source = restore_access_target(&lease).map_err(|e| (-32002, e))?;
                lease_guard = Some(guard);
            }
            _ => {}
        }
    }

    let envelope = TaskEnvelope {
        uuid: task_id.clone(),
        request: request.clone(),
    };
    let mut persisted_request = request.clone();
    persisted_request.clear_sudo_password();
    let persisted_envelope = TaskEnvelope {
        uuid: task_id.clone(),
        request: persisted_request.clone(),
    };
    write_json_file(&request_file, &persisted_envelope).map_err(io_to_rpc)?;

    let mut snapshot = TaskStatusSnapshot {
        uuid: task_id.clone(),
        kind: request.kind(),
        state: TaskState::Created,
        pid: None,
        created_at: Utc::now().to_rfc3339(),
        started_at: None,
        finished_at: None,
        message: Some("task created".to_string()),
        exit_code: None,
        stats: TaskStats::None,
        request: persisted_request,
    };
    write_status_file(&status_file, &snapshot).map_err(io_to_rpc)?;

    if let Some(agent) = task_agent {
        let submitted = agent.submit(&envelope).await.map_err(|e| (-32003, e))?;
        let lease_id = lease_guard.as_mut().map(|guard| guard.disarm());
        if let (Some(fsm), Some(id)) = (state.config.fsm.as_ref(), lease_id.as_deref()) {
            if let Err(err) = fsm.activate(id).await {
                log::warn!("failed to activate lease {id}: {err}");
            }
        }
        snapshot = submitted;
        write_status_file(&status_file, &snapshot).map_err(io_to_rpc)?;
        let managed = ManagedTask {
            snapshot: snapshot.clone(),
            status_file,
            log_file,
            lease_id,
            agent: Some(agent.clone()),
        };
        {
            let mut tasks = state.tasks.write().await;
            tasks.insert(task_id.clone(), managed);
        }
        record_task_job(&state, &snapshot);
        let monitor_state = state.clone();
        tokio::spawn(async move {
            monitor_remote_task(monitor_state, agent, task_id).await;
        });
        return Ok(snapshot);
    }

    let stdout = open_log_file(&log_file).map_err(io_to_rpc)?;
    let stderr = stdout.try_clone().map_err(io_to_rpc)?;

    let mut child = Command::new(&state.config.agent_bin)
        .arg("worker")
        .arg("--task-file")
        .arg(&request_file)
        .arg("--status-file")
        .arg(&status_file)
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(io_to_rpc)?;

    let lease_id = lease_guard.as_mut().map(|guard| guard.disarm());
    if let (Some(fsm), Some(id)) = (state.config.fsm.as_ref(), lease_id.as_deref()) {
        if let Err(err) = fsm.activate(id).await {
            log::warn!("failed to activate lease {id}: {err}");
        }
    }

    snapshot.pid = child.id();
    snapshot.state = TaskState::Starting;
    snapshot.started_at = Some(Utc::now().to_rfc3339());
    snapshot.message = Some("worker spawned".to_string());
    write_status_file(&status_file, &snapshot).map_err(io_to_rpc)?;

    let managed = ManagedTask {
        snapshot: snapshot.clone(),
        status_file: status_file.clone(),
        log_file,
        lease_id,
        agent: None,
    };

    {
        let mut tasks = state.tasks.write().await;
        tasks.insert(task_id.clone(), managed);
    }
    record_task_job(&state, &snapshot);

    let state_for_wait = state.clone();
    tokio::spawn(async move {
        let exit = child.wait().await;
        if let Err(err) = reconcile_task_exit(state_for_wait, &task_id, exit).await {
            log::error!("failed to reconcile task {task_id} exit: {err}");
        }
    });

    Ok(snapshot)
}

struct LeaseGuard {
    fsm: FsHandle,
    lease_id: String,
    armed: bool,
    delete_on_abort: bool,
}

impl LeaseGuard {
    fn disarm(&mut self) -> String {
        self.armed = false;
        self.lease_id.clone()
    }
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        if self.armed {
            let fsm = self.fsm.clone();
            let lease_id = self.lease_id.clone();
            let delete_copy = self.delete_on_abort;
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    if let Err(err) = fsm.abort(&lease_id, delete_copy).await {
                        log::warn!("failed to abort lease {lease_id}: {err}");
                    }
                });
            } else {
                log::warn!("cannot abort lease {lease_id}: no async runtime");
            }
        }
    }
}

async fn prepare_backup_lease(
    fsm: &FsHandle,
    job_id: &str,
    spec: &BackupTaskSpec,
) -> Result<ResourceLease, String> {
    let format_tag = match spec.format {
        crate::agent::BackupFormatArg::Common => "COMMON",
        crate::agent::BackupFormatArg::Aggregated => "AGGR",
    };
    let type_tag = if spec.incremental_base.is_some() {
        "INC"
    } else {
        "FULL"
    };
    let protection_id = spec
        .protection_id
        .clone()
        .unwrap_or_else(|| "default".to_string());
    fsm.prepare(PrepareRequest {
        job_id: job_id.to_string(),
        protection_id,
        operation: Operation::Backup,
        format_tag: format_tag.to_string(),
        type_tag: type_tag.to_string(),
        access: vec![AccessMode::Local],
        capacity_hint: spec.capacity_hint,
        read_only: false,
        client: None,
        lease_ttl_secs: None,
        retention_secs: spec.retention_secs,
    })
    .await
    .map_err(|err| err.to_string())
}

async fn prepare_restore_lease(
    fsm: &FsHandle,
    job_id: &str,
    spec: &RestoreTaskSpec,
    reference: RestoreReference,
) -> Result<ResourceLease, String> {
    fsm.prepare_restore(
        reference,
        PrepareRequest {
            job_id: job_id.to_string(),
            protection_id: spec
                .protection_id
                .clone()
                .unwrap_or_else(|| "restore".to_string()),
            operation: Operation::Restore,
            format_tag: "RESTORE".to_string(),
            type_tag: "RO".to_string(),
            access: Vec::new(),
            capacity_hint: None,
            read_only: true,
            client: None,
            lease_ttl_secs: None,
            retention_secs: None,
        },
    )
    .await
    .map_err(|err| err.to_string())
}

async fn resolve_copy_index_access(
    state: &AppState,
    params: &CopyIndexParams,
) -> Result<(String, String), (i64, String)> {
    let Some(fsm) = state.config.fsm.as_ref() else {
        return Err((-32002, "FSM is not enabled".to_string()));
    };
    let leases = fsm.list().await.map_err(|err| (-32002, err.to_string()))?;
    let lease = leases
        .into_iter()
        .filter(|lease| lease.operation == Operation::Backup)
        .filter(|lease| lease.protection_id == params.protection_id)
        .find(|lease| {
            params
                .copy_name
                .as_deref()
                .map(|name| lease.copy_name == name)
                .unwrap_or(true)
                && params
                    .copy_id
                    .as_deref()
                    .map(|id| lease.copy_id == id)
                    .unwrap_or(true)
        })
        .ok_or_else(|| (-32004, "copy not found".to_string()))?;
    let copy_source = restore_access_target(&lease).map_err(|err| (-32002, err))?;
    Ok((copy_source, params.agent_url.clone()))
}

async fn prepare_index_lease(
    fsm: &FsHandle,
    job_id: &str,
    spec: &IndexTaskSpec,
    reference: RestoreReference,
) -> Result<ResourceLease, String> {
    fsm.prepare_restore(
        reference,
        PrepareRequest {
            job_id: job_id.to_string(),
            protection_id: spec
                .protection_id
                .clone()
                .unwrap_or_else(|| "index".to_string()),
            operation: Operation::Restore,
            format_tag: "INDEX".to_string(),
            type_tag: "RO".to_string(),
            access: Vec::new(),
            capacity_hint: None,
            read_only: false,
            client: None,
            lease_ttl_secs: None,
            retention_secs: None,
        },
    )
    .await
    .map_err(|err| err.to_string())
}

fn access_target(lease: &ResourceLease) -> Result<String, String> {
    access_target_inner(lease, false)
}

fn restore_access_target(lease: &ResourceLease) -> Result<String, String> {
    access_target_inner(lease, true)
}

fn access_target_inner(lease: &ResourceLease, local_is_copy: bool) -> Result<String, String> {
    let access = lease
        .access
        .first()
        .ok_or_else(|| "FSM lease has no access endpoint".to_string())?;
    match access {
        DataAccess::Local { path } => {
            if local_is_copy {
                return Ok(path.to_string_lossy().into_owned());
            }
            let target = path
                .parent()
                .ok_or_else(|| "FSM copy path has no parent".to_string())?;
            Ok(target.to_string_lossy().into_owned())
        }
        DataAccess::Nfs {
            host,
            export,
            sub_path,
            ..
        } => {
            let sub_path = sub_path.trim_start_matches('/');
            if sub_path.is_empty() {
                Ok(format!("nfs://{host}{export}"))
            } else {
                Ok(format!("nfs://{host}{export}?sub={sub_path}"))
            }
        }
        DataAccess::Smb {
            host,
            share,
            sub_path,
            username,
            secret_ref,
        } => {
            let mut url = format!("smb://{host}/{share}");
            let sub_path = sub_path.trim_start_matches('/');
            if !sub_path.is_empty() {
                url.push('/');
                url.push_str(sub_path);
            }
            let mut query = Vec::new();
            if !username.is_empty() {
                query.push(format!("username={username}"));
                let password = resolve_secret(secret_ref)?;
                if !password.is_empty() {
                    query.push(format!("password={password}"));
                }
            }
            if !query.is_empty() {
                url.push('?');
                url.push_str(&query.join("&"));
            }
            Ok(url)
        }
        DataAccess::KernelMount { .. } => {
            Err("kernel mount access is not supported by the server yet".to_string())
        }
    }
}

fn resolve_secret(reference: &str) -> Result<String, String> {
    if let Some(name) = reference.strip_prefix("env:") {
        return std::env::var(name)
            .map_err(|_| format!("SMB secret environment variable is not set: {name}"));
    }
    if let Some(path) = reference.strip_prefix("file:") {
        return std::fs::read_to_string(path)
            .map(|value| value.trim_end_matches(['\n', '\r']).to_string())
            .map_err(|err| format!("failed to read SMB secret file {path}: {err}"));
    }
    Ok(reference.to_string())
}

async fn release_lease_after_task(state: &AppState, lease_id: &Option<String>, success: bool) {
    let (Some(fsm), Some(lease_id)) = (state.config.fsm.as_ref(), lease_id.as_deref()) else {
        return;
    };
    if success {
        if let Err(err) = fsm.finalize(lease_id).await {
            log::warn!("failed to finalize lease {lease_id}: {err}");
        }
    }
    if let Err(err) = fsm.release(lease_id).await {
        log::warn!("failed to release lease {lease_id}: {err}");
    } else {
        log::info!("released FSM lease {lease_id} (copy retained)");
    }
}

async fn monitor_remote_task(state: AppState, agent: AgentClient, task_id: String) {
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(200));
    let mut errors = 0u32;
    loop {
        interval.tick().await;
        match agent.get(&task_id).await {
            Ok(snapshot) => {
                errors = 0;
                let terminal = matches!(
                    snapshot.state,
                    TaskState::Completed
                        | TaskState::Failed
                        | TaskState::Killed
                        | TaskState::Stopped
                );
                let success = snapshot.state == TaskState::Completed;
                let lease_id = {
                    let mut tasks = state.tasks.write().await;
                    let Some(task) = tasks.get_mut(&task_id) else {
                        return;
                    };
                    task.snapshot = snapshot.clone();
                    let _ = write_status_file(&task.status_file, &snapshot);
                    task.lease_id.clone()
                };
                if terminal {
                    update_task_job(
                        &state,
                        &task_id,
                        snapshot.state,
                        snapshot.message.as_deref().unwrap_or(""),
                    );
                    release_lease_after_task(&state, &lease_id, success).await;
                    return;
                }
            }
            Err(err) => {
                errors += 1;
                if errors == 1 || errors % 50 == 0 {
                    log::warn!("failed to poll agent task {task_id}: {err}");
                }
                if errors >= 300 {
                    let message = format!("agent unreachable: {err}");
                    let lease_id = {
                        let mut tasks = state.tasks.write().await;
                        let Some(task) = tasks.get_mut(&task_id) else {
                            return;
                        };
                        task.snapshot.state = TaskState::Failed;
                        task.snapshot.finished_at = Some(Utc::now().to_rfc3339());
                        task.snapshot.message = Some(message.clone());
                        let _ = write_status_file(&task.status_file, &task.snapshot);
                        task.lease_id.clone()
                    };
                    update_task_job(&state, &task_id, TaskState::Failed, &message);
                    release_lease_after_task(&state, &lease_id, false).await;
                    return;
                }
            }
        }
    }
}

async fn cancel_remote_task(
    state: AppState,
    agent: AgentClient,
    task_id: &str,
) -> Result<TaskStatusSnapshot, (i64, String)> {
    let snapshot = agent.cancel(task_id).await.map_err(|e| (-32003, e))?;
    {
        let mut tasks = state.tasks.write().await;
        if let Some(task) = tasks.get_mut(task_id) {
            task.snapshot = snapshot.clone();
            let _ = write_status_file(&task.status_file, &snapshot);
        }
    }
    Ok(snapshot)
}

async fn enforce_limits(state: &AppState, kind: TaskKind) -> Result<(), String> {
    let snapshots = list_task_snapshots(state.clone())
        .await
        .map_err(|e| e.to_string())?;
    let running_scanners = snapshots
        .iter()
        .filter(|task| task.kind == TaskKind::Scan && is_active_state(task.state))
        .count();
    let running_subtasks = snapshots
        .iter()
        .filter(|task| {
            matches!(
                task.kind,
                TaskKind::Backup | TaskKind::Restore | TaskKind::Mount | TaskKind::Unmount
            ) && is_active_state(task.state)
        })
        .count();

    match kind {
        TaskKind::Scan if running_scanners >= state.config.max_scanners_count => Err(format!(
            "scanner limit reached: {running_scanners}/{}",
            state.config.max_scanners_count
        )),
        TaskKind::Backup | TaskKind::Restore | TaskKind::Mount | TaskKind::Unmount
            if running_subtasks >= state.config.max_subtasks_count =>
        {
            Err(format!(
                "subtask limit reached: {running_subtasks}/{}",
                state.config.max_subtasks_count
            ))
        }
        _ => Ok(()),
    }
}

async fn reconcile_task_exit(
    state: AppState,
    task_id: &str,
    exit: io::Result<std::process::ExitStatus>,
) -> io::Result<()> {
    let mut tasks = state.tasks.write().await;
    let Some(task) = tasks.get_mut(task_id) else {
        return Ok(());
    };
    if let Ok(latest) = read_json_file::<TaskStatusSnapshot>(&task.status_file) {
        task.snapshot = latest;
    }

    let mut terminal = matches!(
        task.snapshot.state,
        TaskState::Completed | TaskState::Failed | TaskState::Killed | TaskState::Stopped
    );
    let mut success = task.snapshot.state == TaskState::Completed;

    if !terminal {
        match exit {
            Ok(status) => {
                task.snapshot.finished_at = Some(Utc::now().to_rfc3339());
                task.snapshot.exit_code = status.code();
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    if let Some(signal) = status.signal() {
                        task.snapshot.state = if signal == libc::SIGKILL {
                            TaskState::Killed
                        } else {
                            TaskState::Stopped
                        };
                        task.snapshot.message = Some(format!("worker exited by signal {signal}"));
                        terminal = true;
                        success = false;
                    }
                }
                if !terminal {
                    if status.success() {
                        task.snapshot.state = TaskState::Completed;
                        task.snapshot.message = Some("worker exited successfully".to_string());
                    } else {
                        task.snapshot.state = TaskState::Failed;
                        task.snapshot.message = Some(format!("worker exited with status {status}"));
                    }
                    terminal = true;
                    success = status.success();
                }
            }
            Err(err) => {
                task.snapshot.finished_at = Some(Utc::now().to_rfc3339());
                task.snapshot.state = TaskState::Failed;
                task.snapshot.message = Some(format!("failed waiting for worker: {err}"));
                terminal = true;
                success = false;
            }
        }
        write_status_file(&task.status_file, &task.snapshot)?;
    }

    let lease_id = task.lease_id.clone();
    let terminal_state = task.snapshot.state;
    let terminal_message = task.snapshot.message.clone().unwrap_or_default();
    drop(tasks);
    if terminal {
        update_task_job(&state, task_id, terminal_state, &terminal_message);
        release_lease_after_task(&state, &lease_id, success).await;
    }
    Ok(())
}

async fn task_agent(state: &AppState, task_id: &str) -> Option<AgentClient> {
    state
        .tasks
        .read()
        .await
        .get(task_id)
        .and_then(|task| task.agent.clone())
        .or_else(|| state.config.agent.clone())
}

async fn stop_task(state: AppState, task_id: &str) -> Result<TaskStatusSnapshot, (i64, String)> {
    if let Some(agent) = task_agent(&state, task_id).await {
        return cancel_remote_task(state, agent, task_id).await;
    }
    signal_task(
        state,
        task_id,
        libc::SIGTERM,
        TaskState::Stopping,
        "stop requested",
    )
    .await
}

async fn kill_task(state: AppState, task_id: &str) -> Result<TaskStatusSnapshot, (i64, String)> {
    if let Some(agent) = task_agent(&state, task_id).await {
        return cancel_remote_task(state, agent, task_id).await;
    }
    #[cfg(unix)]
    {
        signal_task(
            state,
            task_id,
            libc::SIGKILL,
            TaskState::Killed,
            "kill requested",
        )
        .await
    }
    #[cfg(not(unix))]
    {
        let _ = (state, task_id);
        Err((
            -32001,
            "task.kill is not supported on this platform".to_string(),
        ))
    }
}

#[allow(unused_variables)]
async fn signal_task(
    state: AppState,
    task_id: &str,
    signal: i32,
    next_state: TaskState,
    message: &str,
) -> Result<TaskStatusSnapshot, (i64, String)> {
    let mut tasks = state.tasks.write().await;
    let task = tasks
        .get_mut(task_id)
        .ok_or_else(|| (-32004, format!("task not found: {task_id}")))?;
    if let Ok(latest) = read_json_file::<TaskStatusSnapshot>(&task.status_file) {
        task.snapshot = latest;
    }
    let pid = task
        .snapshot
        .pid
        .ok_or_else(|| (-32005, format!("task {task_id} does not have a live pid")))?;

    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as i32, signal) };
        if rc != 0 {
            return Err((
                -32007,
                format!(
                    "failed to signal task {task_id}: {}",
                    io::Error::last_os_error()
                ),
            ));
        }
    }

    task.snapshot.state = next_state;
    task.snapshot.message = Some(message.to_string());
    if next_state == TaskState::Killed {
        task.snapshot.finished_at = Some(Utc::now().to_rfc3339());
    }
    write_status_file(&task.status_file, &task.snapshot).map_err(io_to_rpc)?;
    Ok(task.snapshot.clone())
}

async fn get_task_snapshot(
    state: AppState,
    task_id: &str,
) -> Result<TaskStatusSnapshot, io::Error> {
    refresh_task_snapshot(&state, task_id).await?;
    let tasks = state.tasks.read().await;
    tasks
        .get(task_id)
        .map(|task| task.snapshot.clone())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("task not found: {task_id}"),
            )
        })
}

async fn list_task_snapshots(state: AppState) -> Result<Vec<TaskStatusSnapshot>, io::Error> {
    let ids: Vec<String> = {
        let tasks = state.tasks.read().await;
        tasks.keys().cloned().collect()
    };
    for id in ids {
        refresh_task_snapshot(&state, &id).await?;
    }
    let tasks = state.tasks.read().await;
    let mut list: Vec<TaskStatusSnapshot> =
        tasks.values().map(|task| task.snapshot.clone()).collect();
    list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Ok(list)
}

async fn refresh_task_snapshot(state: &AppState, task_id: &str) -> Result<(), io::Error> {
    let mut tasks = state.tasks.write().await;
    let Some(task) = tasks.get_mut(task_id) else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("task not found: {task_id}"),
        ));
    };
    if task.status_file.exists() {
        task.snapshot = read_json_file(&task.status_file)?;
    }
    Ok(())
}

fn create_task_response(snapshot: &TaskStatusSnapshot) -> CreateTaskResponse {
    CreateTaskResponse {
        uuid: snapshot.uuid.clone(),
        pid: snapshot.pid,
        kind: snapshot.kind,
        state: snapshot.state,
        status_url: format!("/tasks/{}/status", snapshot.uuid),
        logs_url: format!("/tasks/{}/logs", snapshot.uuid),
    }
}

fn parse_rpc_params<T: DeserializeOwned>(value: &Value) -> Result<T, (i64, String)> {
    serde_json::from_value(value.clone()).map_err(|e| (-32602, format!("invalid params: {e}")))
}

fn io_to_rpc(err: io::Error) -> (i64, String) {
    (-32000, err.to_string())
}

fn json_to_rpc(err: serde_json::Error) -> (i64, String) {
    (-32603, err.to_string())
}

fn is_active_state(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Created | TaskState::Starting | TaskState::Running | TaskState::Stopping
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::LeaseState;

    fn lease(access: DataAccess) -> ResourceLease {
        ResourceLease {
            lease_id: "lease".into(),
            operation: crate::storage::Operation::Backup,
            read_only: false,
            job_id: "job".into(),
            protection_id: "prot".into(),
            repo_id: "prot".into(),
            copy_id: "copy".into(),
            copy_name: "COPY_COMMON_FULL_copy".into(),
            state: LeaseState::Ready,
            access: vec![access],
            limits: Default::default(),
            created_at_unix: 0,
            expires_at_unix: 0,
            retention_until_unix: None,
        }
    }

    #[test]
    fn local_access_target_is_copy_parent() {
        let lease = lease(DataAccess::Local {
            path: PathBuf::from("/srv/fpt/repos/prot/COPY_COMMON_FULL_copy"),
        });
        assert_eq!(access_target(&lease).unwrap(), "/srv/fpt/repos/prot");
    }

    #[test]
    fn restore_local_access_target_is_the_copy_root() {
        let lease = lease(DataAccess::Local {
            path: PathBuf::from("/srv/fpt/repos/prot/COPY_COMMON_FULL_copy"),
        });
        assert_eq!(
            restore_access_target(&lease).unwrap(),
            "/srv/fpt/repos/prot/COPY_COMMON_FULL_copy"
        );
    }

    #[test]
    fn nfs_access_target_includes_sub_path() {
        let lease = lease(DataAccess::Nfs {
            host: "10.0.0.1".into(),
            export: "/srv/fpt".into(),
            sub_path: "repos/prot".into(),
            version: 3,
        });
        assert_eq!(
            access_target(&lease).unwrap(),
            "nfs://10.0.0.1/srv/fpt?sub=repos/prot"
        );
    }

    #[test]
    fn smb_access_target_includes_credentials() {
        let lease = lease(DataAccess::Smb {
            host: "10.0.0.1".into(),
            share: "fpt".into(),
            sub_path: "repos/prot".into(),
            username: "backup".into(),
            secret_ref: "literal-password".into(),
        });
        assert_eq!(
            access_target(&lease).unwrap(),
            "smb://10.0.0.1/fpt/repos/prot?username=backup&password=literal-password"
        );
    }
}
