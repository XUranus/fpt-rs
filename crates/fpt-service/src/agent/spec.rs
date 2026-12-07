//! Task specifications and wire types shared by ProtectServer and ProtectAgent.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use clap::ValueEnum;
use fpt_transfer::core::copy_ref::CopyRef;
use fpt_transfer::core::io_mode::IoMode;
use fpt_transfer::core::special_file_policy::SpecialFilePolicy;
use serde::{Deserialize, Serialize};

use crate::backup::aggregate::AggregateLayout;
use crate::core::policy::RestorePolicy;
use crate::failure::{FailureLogFormat, RetryPolicy};
use crate::scanner::ScanPathFilterSet;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Scan,
    Backup,
    Restore,
    Mount,
    Unmount,
    Index,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Created,
    Starting,
    Running,
    Stopping,
    Stopped,
    Completed,
    Failed,
    Killed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum FailureLogFormatArg {
    Csv,
    Json,
    Xml,
}

impl From<FailureLogFormatArg> for FailureLogFormat {
    fn from(value: FailureLogFormatArg) -> Self {
        match value {
            FailureLogFormatArg::Csv => FailureLogFormat::Csv,
            FailureLogFormatArg::Json => FailureLogFormat::Json,
            FailureLogFormatArg::Xml => FailureLogFormat::Xml,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum AggregateLayoutArg {
    DirLevel,
    Shard,
}

impl From<AggregateLayoutArg> for AggregateLayout {
    fn from(value: AggregateLayoutArg) -> Self {
        match value {
            AggregateLayoutArg::DirLevel => AggregateLayout::DirLevel,
            AggregateLayoutArg::Shard => AggregateLayout::Shard,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum BackupFormatArg {
    Common,
    Aggregated,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum RestorePolicyArg {
    Skip,
    Replace,
    KeepNewer,
}

impl From<RestorePolicyArg> for RestorePolicy {
    fn from(value: RestorePolicyArg) -> Self {
        match value {
            RestorePolicyArg::Skip => RestorePolicy::Skip,
            RestorePolicyArg::Replace => RestorePolicy::Replace,
            RestorePolicyArg::KeepNewer => RestorePolicy::KeepNewer,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryPolicySpec {
    #[serde(default = "default_operation_retries")]
    pub operation_retries: u32,
    #[serde(default = "default_retry_delay_ms")]
    pub retry_delay_ms: u64,
    #[serde(default = "default_retry_backoff")]
    pub retry_backoff: f64,
    #[serde(default = "default_retry_max_delay_ms")]
    pub retry_max_delay_ms: u64,
    #[serde(default)]
    pub retry_jitter: f64,
}

impl Default for RetryPolicySpec {
    fn default() -> Self {
        Self {
            operation_retries: default_operation_retries(),
            retry_delay_ms: default_retry_delay_ms(),
            retry_backoff: default_retry_backoff(),
            retry_max_delay_ms: default_retry_max_delay_ms(),
            retry_jitter: 0.0,
        }
    }
}

impl RetryPolicySpec {
    pub fn build(&self) -> RetryPolicy {
        RetryPolicy::new(
            self.operation_retries,
            Duration::from_millis(self.retry_delay_ms),
        )
        .with_backoff(
            self.retry_backoff,
            Duration::from_millis(self.retry_max_delay_ms),
        )
        .with_jitter(self.retry_jitter)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanTaskSpec {
    pub source: String,
    /// Optional ProtectAgent URL selected by the control plane for this task.
    #[serde(default)]
    pub agent_url: Option<String>,
    pub ctrl_dir: PathBuf,
    pub meta_dir: PathBuf,
    #[serde(default = "default_scan_temp_dir")]
    pub temp_dir: PathBuf,
    #[serde(default = "default_scan_workers")]
    pub workers: usize,
    #[serde(default = "default_scan_writers")]
    pub writers: usize,
    #[serde(default)]
    pub follow_symlinks: bool,
    #[serde(default)]
    pub scan_hidden: bool,
    #[serde(default)]
    pub max_depth: Option<usize>,
    #[serde(default)]
    pub scan_acl: bool,
    #[serde(default)]
    pub scan_xattrs: bool,
    #[serde(default)]
    pub scan_hardlinks: bool,
    #[serde(default = "default_skip_block_devices")]
    pub skip_block_devices: bool,
    #[serde(default)]
    pub skip: Vec<String>,
    #[serde(default)]
    pub filters: ScanPathFilterSpec,
    #[serde(default)]
    pub prev_meta_dir: Option<PathBuf>,
    #[serde(default)]
    pub shard: bool,
    #[serde(default = "default_shard_num")]
    pub shard_num: usize,
    #[serde(default)]
    pub shard_max_entries_copy: Option<usize>,
    #[serde(default)]
    pub shard_max_entries_other: Option<usize>,
    #[serde(default)]
    pub shard_max_size: Option<u64>,
    #[serde(default = "default_smb_query_buffer_mb")]
    pub smb_query_buffer_mb: u32,
    #[serde(default = "default_nfs_connections")]
    pub nfs_connections: usize,
    #[serde(default)]
    pub nfs_uid: Option<u32>,
    #[serde(default)]
    pub nfs_gid: Option<u32>,
    #[serde(default)]
    pub stats_only: bool,
    #[serde(default)]
    pub failure_log_format: Option<FailureLogFormatArg>,
    #[serde(default)]
    pub retry: RetryPolicySpec,
    #[serde(default)]
    pub event_callback: Option<EventCallback>,
    #[serde(default)]
    pub verbose: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AggregateOptionsSpec {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_aggregate_layout")]
    pub layout: AggregateLayoutArg,
    #[serde(default = "default_blob_size_mb")]
    pub blob_size_mb: u64,
    #[serde(default = "default_threshold_kb")]
    pub threshold_kb: u64,
    #[serde(default = "default_aggregate_shards")]
    pub shard_count: u16,
}

impl Default for AggregateOptionsSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            layout: default_aggregate_layout(),
            blob_size_mb: default_blob_size_mb(),
            threshold_kb: default_threshold_kb(),
            shard_count: default_aggregate_shards(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupTaskSpec {
    pub source: String,
    pub target: String,
    /// Optional ProtectAgent URL selected by the control plane for this task.
    #[serde(default)]
    pub agent_url: Option<String>,
    /// Protection identifier used by ProtectServer/FSM resource allocation.
    #[serde(default)]
    pub protection_id: Option<String>,
    /// FSM-allocated copy folder name (relative to `target`).
    #[serde(default)]
    pub copy_name: Option<String>,
    /// Optional capacity reservation hint in bytes.
    #[serde(default)]
    pub capacity_hint: Option<u64>,
    /// Retention duration for the FSM copy, in seconds.
    #[serde(default)]
    pub retention_secs: Option<u64>,
    #[serde(default = "default_backup_format")]
    pub format: BackupFormatArg,
    #[serde(default)]
    pub incremental_base: Option<CopyRef>,
    #[serde(default = "default_backup_temp_dir")]
    pub temp_dir: PathBuf,
    #[serde(default = "default_scan_workers")]
    pub scan_workers: usize,
    #[serde(default = "default_scan_writers")]
    pub scan_writers: usize,
    #[serde(default = "default_job_count")]
    pub jobs: usize,
    #[serde(default = "default_worker_count")]
    pub workers: usize,
    #[serde(default)]
    pub aggregate: AggregateOptionsSpec,
    #[serde(default)]
    pub hardlink: bool,
    #[serde(default)]
    pub delete: bool,
    #[serde(default)]
    pub mtime: bool,
    #[serde(default)]
    pub sync: bool,
    #[serde(default)]
    pub verify: bool,
    #[serde(default)]
    pub io_mode: IoMode,
    #[serde(default)]
    pub special_file_policy: SpecialFilePolicy,
    #[serde(default)]
    pub resume: Option<PathBuf>,
    #[serde(default)]
    pub scan_filters: ScanPathFilterSpec,
    #[serde(default = "default_nfs_connections")]
    pub nfs_connections: usize,
    #[serde(default)]
    pub nfs_uid: Option<u32>,
    #[serde(default)]
    pub nfs_gid: Option<u32>,
    #[serde(default = "default_smb_connections")]
    pub smb_connections: usize,
    #[serde(default)]
    pub smb_copy_tasks: usize,
    #[serde(default = "default_buffer_size_kb")]
    pub buffer_size_kb: usize,
    #[serde(default)]
    pub failure_log_format: Option<FailureLogFormatArg>,
    #[serde(default)]
    pub retry: RetryPolicySpec,
    #[serde(default)]
    pub event_callback: Option<EventCallback>,
    #[serde(default)]
    pub verbose: u8,
}

impl Default for BackupTaskSpec {
    fn default() -> Self {
        Self {
            source: String::new(),
            target: String::new(),
            agent_url: None,
            protection_id: None,
            copy_name: None,
            capacity_hint: None,
            retention_secs: None,
            format: BackupFormatArg::Common,
            incremental_base: None,
            temp_dir: default_backup_temp_dir(),
            scan_workers: default_scan_workers(),
            scan_writers: default_scan_writers(),
            jobs: default_job_count(),
            workers: default_worker_count(),
            aggregate: AggregateOptionsSpec::default(),
            hardlink: false,
            delete: false,
            mtime: false,
            sync: false,
            verify: false,
            io_mode: IoMode::Auto,
            special_file_policy: SpecialFilePolicy::default(),
            resume: None,
            scan_filters: ScanPathFilterSpec::default(),
            nfs_connections: default_nfs_connections(),
            nfs_uid: None,
            nfs_gid: None,
            smb_connections: default_smb_connections(),
            smb_copy_tasks: 0,
            buffer_size_kb: default_buffer_size_kb(),
            failure_log_format: None,
            retry: RetryPolicySpec::default(),
            event_callback: None,
            verbose: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanPathFilterSpec {
    #[serde(default)]
    pub include_dir_patterns: Vec<String>,
    #[serde(default)]
    pub include_file_patterns: Vec<String>,
    #[serde(default)]
    pub exclude_dir_patterns: Vec<String>,
    #[serde(default)]
    pub exclude_file_patterns: Vec<String>,
}

impl ScanPathFilterSpec {
    pub fn compile(&self) -> Result<Option<ScanPathFilterSet>, io::Error> {
        ScanPathFilterSet::compile(
            self.include_dir_patterns.clone(),
            self.include_file_patterns.clone(),
            self.exclude_dir_patterns.clone(),
            self.exclude_file_patterns.clone(),
        )
        .map_err(io::Error::other)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreTaskSpec {
    pub copy_source: String,
    pub target: String,
    /// Optional ProtectAgent URL selected by the control plane for this task.
    #[serde(default)]
    pub agent_url: Option<String>,
    /// FSM-managed copy selector fields. When `copy_id` or `copy_name` is set,
    /// ProtectServer attaches the existing copy and overrides `copy_source`.
    #[serde(default)]
    pub protection_id: Option<String>,
    #[serde(default)]
    pub copy_id: Option<String>,
    #[serde(default)]
    pub copy_name: Option<String>,
    #[serde(default = "default_restore_policy")]
    pub policy: RestorePolicyArg,
    #[serde(default = "default_backup_temp_dir")]
    pub temp_dir: PathBuf,
    #[serde(default = "default_job_count")]
    pub jobs: usize,
    #[serde(default = "default_worker_count")]
    pub workers: usize,
    #[serde(default)]
    pub hardlinks: bool,
    #[serde(default = "default_true")]
    pub mtime: bool,
    #[serde(default)]
    pub sync: bool,
    #[serde(default)]
    pub verify: bool,
    #[serde(default)]
    pub io_mode: IoMode,
    #[serde(default)]
    pub special_file_policy: SpecialFilePolicy,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default = "default_nfs_connections")]
    pub nfs_connections: usize,
    #[serde(default)]
    pub nfs_uid: Option<u32>,
    #[serde(default)]
    pub nfs_gid: Option<u32>,
    #[serde(default)]
    pub event_callback: Option<EventCallback>,
    /// Optional path for the job-level failure list.
    #[serde(default)]
    pub failure_log_path: Option<std::path::PathBuf>,
    #[serde(default)]
    pub verbose: u8,
}

impl Default for RestoreTaskSpec {
    fn default() -> Self {
        Self {
            copy_source: String::new(),
            target: String::new(),
            agent_url: None,
            protection_id: None,
            copy_id: None,
            copy_name: None,
            policy: default_restore_policy(),
            temp_dir: default_backup_temp_dir(),
            jobs: default_job_count(),
            workers: default_worker_count(),
            hardlinks: false,
            mtime: true,
            sync: false,
            verify: false,
            io_mode: IoMode::Auto,
            special_file_policy: SpecialFilePolicy::default(),
            paths: Vec::new(),
            nfs_connections: default_nfs_connections(),
            nfs_uid: None,
            nfs_gid: None,
            event_callback: None,
            failure_log_path: None,
            verbose: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexTaskSpec {
    /// Copy root (the directory containing D_REPO/M_REPO/C_REPO).
    pub copy_source: String,
    #[serde(default)]
    pub agent_url: Option<String>,
    #[serde(default)]
    pub protection_id: Option<String>,
    #[serde(default)]
    pub copy_id: Option<String>,
    #[serde(default)]
    pub copy_name: Option<String>,
    /// Rebuild even if a ready index already exists.
    #[serde(default)]
    pub force: bool,
    #[serde(default = "default_backup_temp_dir")]
    pub temp_dir: PathBuf,
    #[serde(default)]
    pub event_callback: Option<EventCallback>,
    #[serde(default)]
    pub verbose: u8,
}

impl Default for IndexTaskSpec {
    fn default() -> Self {
        Self {
            copy_source: String::new(),
            agent_url: None,
            protection_id: None,
            copy_id: None,
            copy_name: None,
            force: false,
            temp_dir: default_backup_temp_dir(),
            event_callback: None,
            verbose: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountTaskSpec {
    /// Copy root (the directory containing D_REPO/manifest.json).
    pub copy_source: String,
    #[serde(default)]
    pub protection_id: Option<String>,
    #[serde(default)]
    pub copy_name: Option<String>,
    #[serde(default)]
    pub agent_url: Option<String>,
    /// Filled by ProtectServer with `/mnt/fpt/livemnt/<task-uuid>`.
    #[serde(default)]
    pub mount_point: Option<String>,
    /// Passed to the worker via environment; stripped before request/status persistence.
    #[serde(default)]
    pub sudo_password: Option<String>,
    #[serde(default)]
    pub event_callback: Option<EventCallback>,
    #[serde(default)]
    pub verbose: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnmountTaskSpec {
    pub mount_point: String,
    #[serde(default)]
    pub protection_id: Option<String>,
    #[serde(default)]
    pub copy_name: Option<String>,
    #[serde(default)]
    pub agent_url: Option<String>,
    #[serde(default)]
    pub sudo_password: Option<String>,
    #[serde(default)]
    pub event_callback: Option<EventCallback>,
    #[serde(default)]
    pub verbose: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskRequest {
    Scan(ScanTaskSpec),
    Backup(BackupTaskSpec),
    Restore(RestoreTaskSpec),
    Mount(MountTaskSpec),
    Unmount(UnmountTaskSpec),
    Index(IndexTaskSpec),
}

impl TaskRequest {
    pub fn kind(&self) -> TaskKind {
        match self {
            Self::Scan(_) => TaskKind::Scan,
            Self::Backup(_) => TaskKind::Backup,
            Self::Restore(_) => TaskKind::Restore,
            Self::Mount(_) => TaskKind::Mount,
            Self::Unmount(_) => TaskKind::Unmount,
            Self::Index(_) => TaskKind::Index,
        }
    }

    pub fn verbose(&self) -> u8 {
        match self {
            Self::Scan(spec) => spec.verbose,
            Self::Backup(spec) => spec.verbose,
            Self::Restore(spec) => spec.verbose,
            Self::Mount(spec) => spec.verbose,
            Self::Unmount(spec) => spec.verbose,
            Self::Index(spec) => spec.verbose,
        }
    }

    pub fn event_callback(&self) -> Option<&EventCallback> {
        match self {
            Self::Scan(spec) => spec.event_callback.as_ref(),
            Self::Backup(spec) => spec.event_callback.as_ref(),
            Self::Restore(spec) => spec.event_callback.as_ref(),
            Self::Mount(spec) => spec.event_callback.as_ref(),
            Self::Unmount(spec) => spec.event_callback.as_ref(),
            Self::Index(spec) => spec.event_callback.as_ref(),
        }
    }

    pub fn sudo_password(&self) -> Option<&str> {
        match self {
            Self::Mount(spec) => spec.sudo_password.as_deref(),
            Self::Unmount(spec) => spec.sudo_password.as_deref(),
            _ => None,
        }
    }

    pub fn clear_sudo_password(&mut self) {
        match self {
            Self::Mount(spec) => spec.sudo_password = None,
            Self::Unmount(spec) => spec.sudo_password = None,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEnvelope {
    pub uuid: String,
    pub request: TaskRequest,
}

/// Where an Agent should POST structured job events.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventCallback {
    /// ProtectManager base URL, e.g. `http://127.0.0.1:3920/internal/pm/jobs`.
    pub url: String,
    /// Shared internal token used by ProtectManager to authenticate Agent events.
    pub token: String,
}

/// Hardware and operating-system information reported by an Agent.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentSystemInfo {
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub os_version: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub cpu_model: String,
    #[serde(default)]
    pub cpu_count: u32,
    #[serde(default)]
    pub memory_bytes: u64,
}

/// One structured event emitted by an Agent task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEvent {
    #[serde(default)]
    pub at: String,
    pub label: String,
    #[serde(default)]
    pub params: serde_json::Value,
    /// 0 = success/info, -1 = failure, 1 = warning.
    #[serde(default)]
    pub level: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TaskStats {
    None,
    Scan {
        total_files: u64,
        total_dirs: u64,
        total_size_bytes: u64,
        failed_files: u64,
        failed_dirs: u64,
    },
    Transfer {
        total_files: u64,
        total_dirs: u64,
        total_bytes: u64,
        failed_files: u64,
        failed_dirs: u64,
        subtasks_ok: usize,
        subtasks_failed: usize,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStatusSnapshot {
    pub uuid: String,
    pub kind: TaskKind,
    pub state: TaskState,
    pub pid: Option<u32>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub message: Option<String>,
    pub exit_code: Option<i32>,
    pub stats: TaskStats,
    pub request: TaskRequest,
}

fn default_operation_retries() -> u32 {
    3
}

fn default_retry_delay_ms() -> u64 {
    1000
}

fn default_retry_backoff() -> f64 {
    1.0
}

fn default_retry_max_delay_ms() -> u64 {
    1000
}

fn default_scan_temp_dir() -> PathBuf {
    PathBuf::from("/tmp/fpt/cache")
}

fn default_backup_temp_dir() -> PathBuf {
    PathBuf::from("/tmp/fpt")
}

fn default_scan_workers() -> usize {
    8
}

fn default_scan_writers() -> usize {
    1
}

fn default_skip_block_devices() -> bool {
    true
}

fn default_shard_num() -> usize {
    16
}

fn default_smb_query_buffer_mb() -> u32 {
    8
}

fn default_nfs_connections() -> usize {
    32
}

fn default_smb_connections() -> usize {
    4
}

fn default_job_count() -> usize {
    4
}

fn default_worker_count() -> usize {
    8
}

fn default_true() -> bool {
    true
}

fn default_buffer_size_kb() -> usize {
    1024
}

fn default_blob_size_mb() -> u64 {
    64
}

fn default_threshold_kb() -> u64 {
    1024
}

fn default_aggregate_shards() -> u16 {
    16
}

fn default_aggregate_layout() -> AggregateLayoutArg {
    AggregateLayoutArg::Shard
}

fn default_backup_format() -> BackupFormatArg {
    BackupFormatArg::Common
}

fn default_restore_policy() -> RestorePolicyArg {
    RestorePolicyArg::Replace
}
