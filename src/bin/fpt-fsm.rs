use axum::{middleware, routing::get, Json, Router};
use clap::{Parser, ValueEnum};
use fpt::fsm::{
    CapacityPolicy, DirBackend, FsManager, ManagedBackend, NfsExportBackend, NfsExportConfig,
    Qcow2Access, Qcow2Backend, Qcow2Config, SmbShareBackend, SmbShareConfig,
};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(author, version, about = "Fpt standalone Filesystem Manager")]
struct Cli {
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    #[arg(long, default_value_t = 3910)]
    port: u16,
    #[arg(long)]
    root: PathBuf,
    /// Bearer token required for all /fsm endpoints.
    #[arg(long)]
    token: Option<String>,
    #[arg(long)]
    tokens_file: Option<PathBuf>,
    #[arg(long)]
    audit_log: Option<PathBuf>,
    #[arg(long)]
    tls_cert: Option<PathBuf>,
    #[arg(long)]
    tls_key: Option<PathBuf>,
    /// CA used to require client certificates (mTLS).
    #[arg(long)]
    tls_client_ca: Option<PathBuf>,
    #[arg(long)]
    state_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 3600)]
    gc_interval_secs: u64,
    #[arg(long, value_enum, default_value_t = BackendArg::Dir)]
    backend: BackendArg,
    #[arg(long)]
    nfs_host: Option<String>,
    #[arg(long, default_value = "*")]
    nfs_clients: String,
    #[arg(long, default_value = "rw,sync,no_subtree_check,insecure,root_squash")]
    nfs_options: String,
    #[arg(long, default_value = "/etc/exports.d/fpt-managed.exports")]
    exports_file: PathBuf,
    #[arg(long)]
    nfs_no_manage_exports: bool,
    #[arg(long)]
    smb_host: Option<String>,
    #[arg(long, default_value = "fpt")]
    smb_share: String,
    #[arg(long)]
    smb_user: Option<String>,
    #[arg(long)]
    smb_force_user: Option<String>,
    #[arg(long, default_value = "env:FPT_SMB_PASSWORD")]
    smb_password_ref: String,
    #[arg(long)]
    smb_no_manage_share: bool,
    #[arg(long, default_value_t = 10)]
    image_size_gb: u64,
    #[arg(long, default_value = "xfs")]
    image_fs: String,
    #[arg(long, default_value = "qcow2")]
    image_format: String,
    #[arg(long, default_value = "noatime")]
    image_mount_options: String,
    #[arg(long)]
    image_no_manage: bool,
    #[arg(long, value_enum, default_value_t = ImageAccessArg::Local)]
    image_access: ImageAccessArg,
    /// Admission quota per repository in GiB (0 = unlimited).
    #[arg(long, default_value_t = 0)]
    quota_gb: u64,
    /// Auto-grow when used percentage reaches this value (0 = disabled).
    #[arg(long, default_value_t = 0)]
    auto_grow_threshold_percent: u8,
    /// Auto-grow step in GiB.
    #[arg(long, default_value_t = 1)]
    auto_grow_step_gb: u64,
    /// Auto-grow maximum in GiB (0 = use quota).
    #[arg(long, default_value_t = 0)]
    auto_grow_max_gb: u64,
    /// XFS filesystem mountpoint for project quota enforcement.
    #[arg(long)]
    project_quota_mount: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum BackendArg {
    Dir,
    Nfs,
    Smb,
    Qcow2,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ImageAccessArg {
    Local,
    Nfs,
    Smb,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse_from(fpt::config_file::args_with_config(false)?);
    fpt::logging::init(0);
    let backend = build_backend(&cli)?;
    let state_dir = cli
        .state_dir
        .clone()
        .unwrap_or_else(|| cli.root.join(".fsm"));
    let mut fsm = FsManager::persistent(backend, state_dir)?
        .with_capacity_policy(capacity_policy(&cli));
    if let Some(mount) = &cli.project_quota_mount {
        fsm = fsm.with_project_quota(fpt::fsm::ProjectQuota::new(mount));
    }

    if cli.gc_interval_secs > 0 {
        let fsm = fsm.clone();
        let interval = std::time::Duration::from_secs(cli.gc_interval_secs);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let now = chrono::Utc::now().timestamp().max(0) as u64;
                match fsm.gc(now) {
                    Ok(report) if !report.destroyed.is_empty() || !report.failures.is_empty() => {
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

    let mut fsm_routes = fpt::fsm::http::router(fsm.clone());
    if let Some(auth) = fpt::auth::Auth::from_sources(
        cli.token.clone(),
        cli.tokens_file.as_deref(),
    )?
    .map(std::sync::Arc::new)
    {
        fsm_routes = fsm_routes.layer(middleware::from_fn_with_state(
            auth,
            fpt::auth::Auth::middleware,
        ));
    }
    if let Some(audit) = cli
        .audit_log
        .as_ref()
        .map(|path| fpt::audit::AuditLog::new("fpt-fsm", path))
        .transpose()?
    {
        fsm_routes = fsm_routes.layer(middleware::from_fn_with_state(
            audit,
            fpt::audit::AuditLog::middleware,
        ));
    }
    let app = Router::new()
        .route("/health", get(health))
        .nest_service("/fsm", fsm_routes);
    let addr = format!("{}:{}", cli.host, cli.port);
    match (&cli.tls_cert, &cli.tls_key) {
        (Some(cert), Some(key)) => {
            let config = fpt::tls::server_config(cert, key, cli.tls_client_ca.as_deref())?;
            let tls = axum_server::tls_rustls::RustlsConfig::from_config(config);
            fpt::tls::spawn_reload_handler(
                tls.clone(),
                cert.clone(),
                key.clone(),
                cli.tls_client_ca.clone(),
            );
            println!("fpt-fsm listening on https://{addr}");
            axum_server::bind_rustls(addr.parse()?, tls)
                .serve(app.into_make_service())
                .await?;
        }
        (None, None) => {
            let listener = tokio::net::TcpListener::bind(&addr).await?;
            println!("fpt-fsm listening on http://{addr}");
            axum::serve(listener, app)
                .with_graceful_shutdown(shutdown_signal())
                .await?;
        }
        _ => return Err("--tls-cert and --tls-key must be used together".into()),
    }
    if let Err(err) = fsm.shutdown() {
        log::warn!("FSM shutdown failed: {err}");
    }
    Ok(())
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

fn capacity_policy(cli: &Cli) -> CapacityPolicy {
    let gib = 1024_u64 * 1024 * 1024;
    CapacityPolicy {
        quota_bytes: (cli.quota_gb > 0).then(|| cli.quota_gb.saturating_mul(gib)),
        min_free_percent: cli.auto_grow_threshold_percent,
        grow_step_bytes: cli.auto_grow_step_gb.max(1).saturating_mul(gib),
        max_repo_bytes: (cli.auto_grow_max_gb > 0)
            .then(|| cli.auto_grow_max_gb.saturating_mul(gib)),
    }
}

fn build_backend(cli: &Cli) -> Result<ManagedBackend, Box<dyn std::error::Error>> {
    let root = &cli.root;
    Ok(match cli.backend {
        BackendArg::Dir => ManagedBackend::Dir(DirBackend::new(root)?),
        BackendArg::Nfs => {
            let host = cli
                .nfs_host
                .clone()
                .ok_or("--nfs-host is required for the NFS backend")?;
            let mut config = NfsExportConfig::new(host);
            config.clients = cli.nfs_clients.clone();
            config.options = cli.nfs_options.clone();
            config.exports_file = cli.exports_file.clone();
            config.manage_exports = !cli.nfs_no_manage_exports;
            ManagedBackend::Nfs(NfsExportBackend::new(root, config)?)
        }
        BackendArg::Smb => {
            let host = cli
                .smb_host
                .clone()
                .ok_or("--smb-host is required for the SMB backend")?;
            let mut config = SmbShareConfig::new(host);
            config.share = cli.smb_share.clone();
            config.username = cli.smb_user.clone();
            config.force_user = cli.smb_force_user.clone();
            config.password_ref = cli.smb_password_ref.clone();
            config.manage_share = !cli.smb_no_manage_share;
            ManagedBackend::Smb(SmbShareBackend::new(root, config)?)
        }
        BackendArg::Qcow2 => {
            let access = match cli.image_access {
                ImageAccessArg::Local => Qcow2Access::Local,
                ImageAccessArg::Nfs => {
                    let host = cli
                        .nfs_host
                        .clone()
                        .ok_or("--nfs-host is required for --image-access nfs")?;
                    let mut config = NfsExportConfig::new(host);
                    config.clients = cli.nfs_clients.clone();
                    config.options = cli.nfs_options.clone();
                    config.exports_file = cli.exports_file.clone();
                    config.manage_exports = !cli.nfs_no_manage_exports;
                    Qcow2Access::Nfs(config)
                }
                ImageAccessArg::Smb => {
                    let host = cli
                        .smb_host
                        .clone()
                        .ok_or("--smb-host is required for --image-access smb")?;
                    let mut config = SmbShareConfig::new(host);
                    config.share = cli.smb_share.clone();
                    config.username = cli.smb_user.clone();
                    config.force_user = cli.smb_force_user.clone();
                    config.password_ref = cli.smb_password_ref.clone();
                    config.manage_share = !cli.smb_no_manage_share;
                    Qcow2Access::Smb(config)
                }
            };
            let config = Qcow2Config {
                image_format: cli.image_format.clone(),
                virtual_size_bytes: cli
                    .image_size_gb
                    .max(1)
                    .saturating_mul(1024 * 1024 * 1024),
                fs_type: cli.image_fs.clone(),
                mount_options: cli.image_mount_options.clone(),
                manage_volumes: !cli.image_no_manage,
                nbd_device: None,
                access,
            };
            ManagedBackend::Qcow2(Qcow2Backend::new(root, config)?)
        }
    })
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
