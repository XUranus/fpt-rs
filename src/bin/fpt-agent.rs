use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use clap::{Parser, Subcommand};
use fpt::agent::scheduler::Scheduler;
use fpt::agent::spec::{
    BackupTaskSpec, RestoreTaskSpec, ScanTaskSpec, TaskEnvelope, TaskRequest, TaskStatusSnapshot,
};
use fpt::agent::worker::{run_worker, WorkerArgs};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(author, version, about = "Fpt ProtectAgent", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: CommandMode,
}

#[derive(Subcommand, Debug)]
enum CommandMode {
    /// Run the long-lived ProtectAgent daemon with an in-process scheduler.
    Serve(ServeArgs),
    #[command(hide = true)]
    Worker(WorkerArgs),
}

#[derive(Parser, Debug)]
struct ServeArgs {
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    #[arg(long, default_value_t = 3900)]
    port: u16,
    #[arg(long, default_value = "/tmp/fpt-agent")]
    runtime_dir: PathBuf,
    #[arg(long, default_value_t = 1)]
    max_scanners: usize,
    #[arg(long, default_value_t = 4)]
    max_subtasks: usize,
    /// TLS server certificate (PEM). Enables HTTPS when set with --tls-key.
    #[arg(long)]
    tls_cert: Option<PathBuf>,
    /// TLS server private key (PEM).
    #[arg(long)]
    tls_key: Option<PathBuf>,
    /// CA used to require and verify client certificates (mTLS).
    #[arg(long)]
    tls_client_ca: Option<PathBuf>,
    /// Worker executable used by the subprocess task executor.
    #[arg(long)]
    worker_exe: Option<PathBuf>,
}

#[derive(Clone)]
struct AppState {
    scheduler: Arc<Scheduler>,
}

#[derive(Debug, Deserialize)]
struct RpcRequest {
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

#[derive(Debug, Deserialize)]
struct TaskIdParams {
    uuid: String,
}

#[derive(Debug, Deserialize)]
struct FsQuery {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IndexListParams {
    copy_source: String,
    #[serde(default = "default_index_path")]
    path: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn default_index_path() -> String {
    "/".to_string()
}

#[derive(Debug, Deserialize)]
struct IndexStatusParams {
    copy_source: String,
}

#[derive(Debug, Serialize)]
struct FsListing {
    path: String,
    parent: Option<String>,
    entries: Vec<FsEntry>,
}

#[derive(Debug, Serialize)]
struct FsEntry {
    name: String,
    path: String,
    kind: &'static str,
    is_symlink: bool,
    size: Option<u64>,
    modified_unix: Option<u64>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse_from(fpt::config_file::args_with_config(true)?);
    match cli.command {
        CommandMode::Worker(args) => run_worker(args),
        CommandMode::Serve(args) => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(run_serve(args))
        }
    }
}

async fn run_serve(args: ServeArgs) -> Result<(), Box<dyn std::error::Error>> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    fpt::logging::init(0);
    let worker_exe = match args.worker_exe {
        Some(path) => path,
        None => std::env::current_exe()?,
    };
    let scheduler = Arc::new(Scheduler::new_subprocess(
        &args.runtime_dir,
        args.max_scanners,
        args.max_subtasks,
        worker_exe,
    )?);
    scheduler.start();
    let state = AppState { scheduler };

    let app = Router::new()
        .route("/rpc", post(handle_rpc))
        .route("/health", get(get_health))
        .route("/tasks", get(get_tasks))
        .route("/tasks/:uuid", get(get_task))
        .route("/tasks/:uuid/logs", get(get_task_logs))
        .route("/tasks/:uuid/failures", get(get_task_failures))
        .route("/fs/list", get(list_filesystem))
        .with_state(state);

    let bind_addr = format!("{}:{}", args.host, args.port);
    match (&args.tls_cert, &args.tls_key) {
        (Some(cert), Some(key)) => {
            let tls = build_tls_config(cert, key, args.tls_client_ca.as_deref())?;
            fpt::tls::spawn_reload_handler(
                tls.clone(),
                cert.clone(),
                key.clone(),
                args.tls_client_ca.clone(),
            );
            let addr = bind_addr.parse()?;
            println!("fpt-agent listening on https://{bind_addr}");
            axum_server::bind_rustls(addr, tls)
                .serve(app.into_make_service())
                .await?;
        }
        (None, None) => {
            let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
            println!("fpt-agent listening on http://{bind_addr}");
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
        }
        _ => return Err("--tls-cert and --tls-key must be used together".into()),
    }
    Ok(())
}

fn build_tls_config(
    cert: &PathBuf,
    key: &PathBuf,
    client_ca: Option<&std::path::Path>,
) -> Result<axum_server::tls_rustls::RustlsConfig, Box<dyn std::error::Error>> {
    let certs = rustls_pemfile::certs(&mut BufReader::new(File::open(cert)?))
        .collect::<Result<Vec<_>, _>>()?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(File::open(key)?))?
        .ok_or("no private key found")?;

    let config = match client_ca {
        Some(ca_path) => {
            let mut roots = rustls::RootCertStore::empty();
            for cert in rustls_pemfile::certs(&mut BufReader::new(File::open(ca_path)?)) {
                roots.add(cert?)?;
            }
            let verifier =
                rustls::server::WebPkiClientVerifier::builder(Arc::new(roots)).build()?;
            rustls::ServerConfig::builder()
                .with_client_cert_verifier(verifier)
                .with_single_cert(certs, key)?
        }
        None => rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certs, key)?,
    };
    Ok(axum_server::tls_rustls::RustlsConfig::from_config(
        Arc::new(config),
    ))
}

async fn handle_rpc(
    State(state): State<AppState>,
    Json(request): Json<RpcRequest>,
) -> Json<RpcResponse> {
    let response = match dispatch_rpc(&state, &request) {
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

fn dispatch_rpc(state: &AppState, request: &RpcRequest) -> Result<Value, (i64, String)> {
    match request.method.as_str() {
        "task.submit" => {
            let envelope: TaskEnvelope = parse_params(&request.params)?;
            let snapshot = state.scheduler.submit(envelope).map_err(rpc_error)?;
            to_value(snapshot)
        }
        "task.create_scan" => {
            let spec: ScanTaskSpec = parse_params(&request.params)?;
            submit(state, TaskRequest::Scan(spec))
        }
        "task.create_backup" => {
            let spec: BackupTaskSpec = parse_params(&request.params)?;
            submit(state, TaskRequest::Backup(spec))
        }
        "task.create_restore" => {
            let spec: RestoreTaskSpec = parse_params(&request.params)?;
            submit(state, TaskRequest::Restore(spec))
        }
        "task.get" => {
            let params: TaskIdParams = parse_params(&request.params)?;
            let snapshot = state
                .scheduler
                .get(&params.uuid)
                .ok_or_else(|| (-32004, format!("task not found: {}", params.uuid)))?;
            to_value(snapshot)
        }
        "task.list" | "task.all" => to_value(state.scheduler.list()),
        "task.logs" => {
            let params: TaskIdParams = parse_params(&request.params)?;
            let logs = state.scheduler.logs(&params.uuid).map_err(rpc_error)?;
            to_value(logs)
        }
        "task.cancel" | "task.stop" => {
            let params: TaskIdParams = parse_params(&request.params)?;
            let snapshot = state.scheduler.cancel(&params.uuid).map_err(rpc_error)?;
            to_value(snapshot)
        }
        "copy.index_list" => {
            let params: IndexListParams = parse_params(&request.params)?;
            let index_dir = PathBuf::from(&params.copy_source)
                .join("M_REPO")
                .join("index");
            let listing = fpt::scanner::metadata::list_fileset_index(
                &index_dir,
                &params.path,
                params.cursor.as_deref(),
                params.limit.unwrap_or(500),
            )
            .map_err(|err| rpc_error(err.to_string()))?;
            to_value(listing)
        }
        "copy.index_status" => {
            let params: IndexStatusParams = parse_params(&request.params)?;
            let index_dir = PathBuf::from(&params.copy_source)
                .join("M_REPO")
                .join("index");
            let status = fpt::scanner::metadata::load_fileset_index_status(&index_dir)
                .map_err(|err| rpc_error(err.to_string()))?;
            to_value(status)
        }
        "agent.health" => Ok(json!({
            "status": "ok",
            "tasks": state.scheduler.list().len(),
            "system": fpt::agent::system::collect(),
        })),
        other => Err((-32601, format!("unknown method: {other}"))),
    }
}

fn submit(state: &AppState, request: TaskRequest) -> Result<Value, (i64, String)> {
    let envelope = TaskEnvelope {
        uuid: Uuid::new_v4().to_string(),
        request,
    };
    let snapshot = state.scheduler.submit(envelope).map_err(rpc_error)?;
    to_value(snapshot)
}

async fn list_filesystem(
    Query(query): Query<FsQuery>,
) -> Result<Json<FsListing>, (StatusCode, String)> {
    let path = query
        .path
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(default_browse_path);
    let root = PathBuf::from(&path);
    if !root.is_absolute() {
        return Err((StatusCode::BAD_REQUEST, "path must be absolute".into()));
    }
    let metadata = std::fs::symlink_metadata(&root).map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            format!("cannot open {path}: {err}"),
        )
    })?;
    if metadata.file_type().is_symlink() {
        return Err((
            StatusCode::BAD_REQUEST,
            "cannot expand a symbolic link".into(),
        ));
    }
    if !metadata.is_dir() {
        return Err((StatusCode::BAD_REQUEST, "path is not a directory".into()));
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&root).map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            format!("cannot list {path}: {err}"),
        )
    })? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let entry_path = entry.path();
        let metadata = match std::fs::symlink_metadata(&entry_path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let file_type = metadata.file_type();
        let is_symlink = file_type.is_symlink();
        let kind = if !is_symlink && file_type.is_dir() {
            "dir"
        } else {
            "file"
        };
        let modified_unix = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs());
        entries.push(FsEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry_path.to_string_lossy().into_owned(),
            kind,
            is_symlink,
            size: if is_symlink || file_type.is_dir() {
                None
            } else {
                Some(metadata.len())
            },
            modified_unix,
        });
    }
    entries.sort_by(|left, right| {
        let left_dir = left.kind == "dir";
        let right_dir = right.kind == "dir";
        right_dir
            .cmp(&left_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    let parent = root
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned());
    Ok(Json(FsListing {
        path: root.to_string_lossy().into_owned(),
        parent,
        entries,
    }))
}

fn default_browse_path() -> String {
    if cfg!(windows) {
        "C:\\".to_string()
    } else {
        "/".to_string()
    }
}

async fn get_health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "tasks": state.scheduler.list().len(),
        "system": fpt::agent::system::collect(),
    }))
}

async fn get_tasks(State(state): State<AppState>) -> Json<Vec<TaskStatusSnapshot>> {
    Json(state.scheduler.list())
}

async fn get_task(
    State(state): State<AppState>,
    Path(uuid): Path<String>,
) -> Result<Json<TaskStatusSnapshot>, (axum::http::StatusCode, String)> {
    state.scheduler.get(&uuid).map(Json).ok_or_else(|| {
        (
            axum::http::StatusCode::NOT_FOUND,
            format!("task not found: {uuid}"),
        )
    })
}

async fn get_task_logs(
    State(state): State<AppState>,
    Path(uuid): Path<String>,
) -> Result<String, (axum::http::StatusCode, String)> {
    state
        .scheduler
        .logs(&uuid)
        .map_err(|err| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, err))
}

async fn get_task_failures(
    State(state): State<AppState>,
    Path(uuid): Path<String>,
) -> Result<Json<Vec<fpt::agent::scheduler::FailureFile>>, (axum::http::StatusCode, String)> {
    state
        .scheduler
        .failure_files(&uuid)
        .map(Json)
        .map_err(|err| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, err))
}

fn parse_params<T: DeserializeOwned>(value: &Value) -> Result<T, (i64, String)> {
    serde_json::from_value(value.clone()).map_err(|e| (-32602, format!("invalid params: {e}")))
}

fn to_value<T: Serialize>(value: T) -> Result<Value, (i64, String)> {
    serde_json::to_value(value).map_err(|e| (-32603, e.to_string()))
}

fn rpc_error(err: String) -> (i64, String) {
    (-32000, err)
}
