use std::path::PathBuf;

use clap::{Parser, ValueEnum};

#[derive(Parser, Debug)]
#[command(author, version, about = "Fpt ProtectServer", long_about = None)]
pub(crate) struct Cli {
    #[arg(long, default_value = "127.0.0.1")]
    pub(crate) host: String,

    #[arg(long, default_value_t = 3000)]
    pub(crate) port: u16,

    #[arg(long, default_value = "/tmp/fptserver")]
    pub(crate) runtime_dir: PathBuf,

    #[arg(long, default_value_t = 1)]
    pub(crate) max_scanners_count: usize,

    #[arg(long, default_value_t = 4)]
    pub(crate) max_subtasks_count: usize,

    /// Long-lived ProtectAgent JSON-RPC URL. When set, tasks are submitted to
    /// the agent daemon instead of spawning a worker process per task.
    #[arg(long)]
    pub(crate) agent_url: Option<String>,

    /// CA used to verify the agent's TLS certificate.
    #[arg(long)]
    pub(crate) agent_ca: Option<PathBuf>,

    /// Client certificate presented to the agent (mTLS).
    #[arg(long)]
    pub(crate) agent_cert: Option<PathBuf>,

    /// Client private key presented to the agent (mTLS).
    #[arg(long)]
    pub(crate) agent_key: Option<PathBuf>,

    /// Path to the ProtectAgent executable (local spawn fallback).
    #[arg(long)]
    pub(crate) agent_bin: Option<PathBuf>,

    /// Admission quota per repository in GiB (0 = unlimited).
    #[arg(long, default_value_t = 0)]
    pub(crate) fsm_quota_gb: u64,

    /// Auto-grow when used percentage reaches this value (0 = disabled).
    #[arg(long, default_value_t = 0)]
    pub(crate) fsm_auto_grow_threshold_percent: u8,

    /// Auto-grow step in GiB.
    #[arg(long, default_value_t = 1)]
    pub(crate) fsm_auto_grow_step_gb: u64,

    /// Auto-grow maximum in GiB (0 = use quota).
    #[arg(long, default_value_t = 0)]
    pub(crate) fsm_auto_grow_max_gb: u64,

    /// XFS filesystem mountpoint for project quota enforcement.
    #[arg(long)]
    pub(crate) fsm_project_quota_mount: Option<PathBuf>,

    /// Use a standalone FSM service (e.g. http://127.0.0.1:3910).
    #[arg(long)]
    pub(crate) fsm_url: Option<String>,

    /// Bearer token for the standalone FSM service.
    #[arg(long)]
    pub(crate) fsm_token: Option<String>,

    /// CA used to verify the standalone FSM TLS certificate.
    #[arg(long)]
    pub(crate) fsm_ca: Option<PathBuf>,

    /// Client certificate for standalone FSM mTLS.
    #[arg(long)]
    pub(crate) fsm_cert: Option<PathBuf>,

    /// Client private key for standalone FSM mTLS.
    #[arg(long)]
    pub(crate) fsm_key: Option<PathBuf>,

    /// TLS certificate for the ProtectServer HTTP server.
    #[arg(long)]
    pub(crate) tls_cert: Option<PathBuf>,

    /// TLS private key for the ProtectServer HTTP server.
    #[arg(long)]
    pub(crate) tls_key: Option<PathBuf>,

    /// CA used to require client certificates on ProtectServer (mTLS).
    #[arg(long)]
    pub(crate) tls_client_ca: Option<PathBuf>,

    /// Bearer token required for the /rpc task API.
    #[arg(long)]
    pub(crate) rpc_token: Option<String>,

    /// Token file with roles for the /rpc task API.
    #[arg(long)]
    pub(crate) rpc_tokens_file: Option<PathBuf>,

    /// JSON-lines audit log for the /rpc task API.
    #[arg(long)]
    pub(crate) audit_log: Option<PathBuf>,

    /// Enable embedded FSM-managed local repositories rooted at this directory.
    #[arg(long)]
    pub(crate) fsm_root: Option<PathBuf>,

    /// Directory for durable FSM lease state (default: `<fsm-root>/.fsm`).
    #[arg(long)]
    pub(crate) fsm_state_dir: Option<PathBuf>,

    /// Periodic FSM GC interval in seconds (0 disables; default 3600).
    #[arg(long, default_value_t = 3600)]
    pub(crate) gc_interval_secs: u64,

    /// FSM storage backend.
    #[arg(long, value_enum, default_value_t = FsmBackendArg::Dir)]
    pub(crate) fsm_backend: FsmBackendArg,

    /// Advertised NFS server host for the NFS backend.
    #[arg(long)]
    pub(crate) fsm_nfs_host: Option<String>,

    /// NFS client restriction, e.g. `10.0.0.0/24` or `*`.
    #[arg(long, default_value = "*")]
    pub(crate) fsm_nfs_clients: String,

    /// NFS export options.
    #[arg(long, default_value = "rw,sync,no_subtree_check,insecure,root_squash")]
    pub(crate) fsm_nfs_options: String,

    /// Managed NFS exports file.
    #[arg(long, default_value = "/etc/exports.d/fpt-managed.exports")]
    pub(crate) fsm_exports_file: PathBuf,

    /// Skip writing /etc/exports.d and running exportfs.
    #[arg(long)]
    pub(crate) fsm_nfs_no_manage_exports: bool,

    /// Advertised SMB server host for the SMB backend.
    #[arg(long)]
    pub(crate) fsm_smb_host: Option<String>,

    /// SMB share name managed by the SMB backend.
    #[arg(long, default_value = "fpt")]
    pub(crate) fsm_smb_share: String,

    /// SMB username used by agents.
    #[arg(long)]
    pub(crate) fsm_smb_user: Option<String>,

    /// Optional Samba `force user` for share writes.
    #[arg(long)]
    pub(crate) fsm_smb_force_user: Option<String>,

    /// Secret reference for the SMB password: `env:NAME`, `file:PATH`, or literal.
    #[arg(long, default_value = "env:FPT_SMB_PASSWORD")]
    pub(crate) fsm_smb_password_ref: String,

    /// Skip `net conf`/`smbcontrol` share management.
    #[arg(long)]
    pub(crate) fsm_smb_no_manage_share: bool,

    /// Virtual size for new qcow2 volumes, in GiB.
    #[arg(long, default_value_t = 10)]
    pub(crate) fsm_image_size_gb: u64,

    /// Filesystem used for qcow2 volumes (xfs or ext4).
    #[arg(long, default_value = "xfs")]
    pub(crate) fsm_image_fs: String,

    /// Image container format passed to qemu-img/qemu-nbd.
    #[arg(long, default_value = "qcow2")]
    pub(crate) fsm_image_format: String,

    /// Mount options for qcow2 volumes (empty disables -o).
    #[arg(long, default_value = "noatime")]
    pub(crate) fsm_image_mount_options: String,

    /// Treat image mount directories as pre-provisioned (skip qemu-nbd/mount).
    #[arg(long)]
    pub(crate) fsm_image_no_manage: bool,

    /// Access method for qcow2 volumes: local, nfs, or smb.
    #[arg(long, value_enum, default_value_t = ImageAccessArg::Local)]
    pub(crate) fsm_image_access: ImageAccessArg,

    /// Enable ProtectManager with a SQLite database at this path.
    #[arg(long)]
    pub(crate) pm_db: Option<PathBuf>,

    /// SLA scheduler tick in seconds (default 5).
    #[arg(long, default_value_t = 5)]
    pub(crate) sla_tick_secs: u64,

    /// Optional bearer token required for all /pm endpoints.
    #[arg(long)]
    pub(crate) pm_token: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum FsmBackendArg {
    Dir,
    Nfs,
    Smb,
    Qcow2,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ImageAccessArg {
    Local,
    Nfs,
    Smb,
}
