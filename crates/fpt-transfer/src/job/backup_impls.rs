//! Concrete `FileBackup` implementations.
//!
//! [`FileBackupExecutor`] handles every source/target combination:
//! local→local uses the blocking BIO pipeline; any NFS/SMB pair uses the
//! async pipeline selected by [`crate::backup::BackupTask`].
//!
//! Both types read source data and metadata from local paths.  Only the
//! **data write destination** differs.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use crate::backup::aggregate::AggregateConfig;
use crate::backup::{BackupOption, BackupTask};
use crate::core::io_mode::IoMode;
use crate::core::location::DataLocation;
use crate::core::special_file_policy::SpecialFilePolicy;
use crate::failure::{FailureLogConfig, RetryPolicy};
use crate::job::traits::{FileBackup, TransferStats};

// ---------------------------------------------------------------------------
// BackupConfig — shared configuration for one subtask
// ---------------------------------------------------------------------------

/// Configuration for a single backup subtask execution.
///
/// All [`FileBackupExecutor`] instances accept this struct.
#[derive(Debug, Clone)]
pub struct BackupConfig {
    /// Local source root directory.
    pub source_dir: PathBuf,
    /// Local D_REPO staging directory (used by local target; ignored by NFS target).
    pub local_target_dir: PathBuf,
    /// Local M_REPO/meta directory (always BIO).
    pub meta_dir: PathBuf,
    /// Local C_REPO/ctrl directory (always BIO).
    pub ctrl_dir: PathBuf,
    /// Control file that describes what to copy.
    pub control_file: PathBuf,
    /// Aggregation settings.
    pub aggregate_config: AggregateConfig,
    /// Override relative target prefix used for remote D_REPO writes.
    pub remote_target_prefix: Option<String>,
    /// SMB client connections per SMB endpoint for async backup paths.
    #[cfg(feature = "smb")]
    pub smb_connection_count: usize,
    /// Maximum concurrent SMB file copy tasks. 0 means auto.
    #[cfg(feature = "smb")]
    pub smb_copy_task_count: usize,
    /// Maximum per-file copy buffer size in bytes for local common backup paths.
    pub copy_buffer_size: usize,
    /// Number of worker threads per subtask.
    pub worker_count: usize,
    /// Fsync copied files before reporting success.
    pub sync_writes: bool,
    /// Whether to run the hardlink phase.
    pub enable_hardlink: bool,
    /// Whether to run the delete phase.
    pub enable_delete: bool,
    /// Whether to run the mtime phase.
    pub enable_mtime: bool,
    /// Optional failure log file for this subtask.
    pub failure_log: Option<FailureLogConfig>,
    /// Retry policy for copy operations.
    pub retry_policy: RetryPolicy,
    /// Cooperative cancellation token.
    pub cancel: crate::cancel::CancelToken,
    /// Local I/O engine preference.
    pub io_mode: IoMode,
    /// Special-file handling policy.
    pub special_file_policy: SpecialFilePolicy,
    /// Optional structured task-event hook.
    pub events: Option<crate::job::progress::TaskEventHook>,
}

impl BackupConfig {
    pub fn new(
        source_dir: impl Into<PathBuf>,
        local_target_dir: impl Into<PathBuf>,
        meta_dir: impl Into<PathBuf>,
        ctrl_dir: impl Into<PathBuf>,
        control_file: impl Into<PathBuf>,
    ) -> Self {
        Self {
            source_dir: source_dir.into(),
            local_target_dir: local_target_dir.into(),
            meta_dir: meta_dir.into(),
            ctrl_dir: ctrl_dir.into(),
            control_file: control_file.into(),
            aggregate_config: AggregateConfig::default(),
            remote_target_prefix: None,
            #[cfg(feature = "smb")]
            smb_connection_count: 4,
            #[cfg(feature = "smb")]
            smb_copy_task_count: 0,
            copy_buffer_size: 1024 * 1024,
            worker_count: 8,
            sync_writes: false,
            enable_hardlink: false,
            enable_delete: false,
            enable_mtime: false,
            failure_log: None,
            retry_policy: RetryPolicy::default(),
            cancel: crate::cancel::CancelToken::default(),
            io_mode: IoMode::Auto,
            special_file_policy: SpecialFilePolicy::default(),
            events: None,
        }
    }

    pub fn aggregate_config(mut self, cfg: AggregateConfig) -> Self {
        self.aggregate_config = cfg;
        self
    }
    pub fn remote_target_prefix(mut self, prefix: Option<String>) -> Self {
        self.remote_target_prefix = prefix;
        self
    }
    #[cfg(feature = "smb")]
    pub fn smb_connection_count(mut self, count: usize) -> Self {
        self.smb_connection_count = count.max(1);
        self
    }
    #[cfg(feature = "smb")]
    pub fn smb_copy_task_count(mut self, count: usize) -> Self {
        self.smb_copy_task_count = count;
        self
    }
    pub fn copy_buffer_size(mut self, size: usize) -> Self {
        self.copy_buffer_size = size.clamp(256 * 1024, 4 * 1024 * 1024);
        self
    }
    pub fn worker_count(mut self, count: usize) -> Self {
        self.worker_count = count.max(1);
        self
    }
    pub fn sync_writes(mut self, enabled: bool) -> Self {
        self.sync_writes = enabled;
        self
    }
    pub fn enable_hardlink(mut self, v: bool) -> Self {
        self.enable_hardlink = v;
        self
    }
    pub fn enable_delete(mut self, v: bool) -> Self {
        self.enable_delete = v;
        self
    }
    pub fn enable_mtime(mut self, v: bool) -> Self {
        self.enable_mtime = v;
        self
    }
    pub fn failure_log(mut self, config: Option<FailureLogConfig>) -> Self {
        self.failure_log = config;
        self
    }
    pub fn retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    pub fn cancel(mut self, token: crate::cancel::CancelToken) -> Self {
        self.cancel = token;
        self
    }

    pub fn io_mode(mut self, mode: IoMode) -> Self {
        self.io_mode = mode;
        self
    }

    pub fn special_file_policy(mut self, policy: SpecialFilePolicy) -> Self {
        self.special_file_policy = policy;
        self
    }

    pub fn events(mut self, events: Option<crate::job::progress::TaskEventHook>) -> Self {
        self.events = events;
        self
    }
}

// ---------------------------------------------------------------------------
// BackupTaskError — shared error type
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum BackupTaskError {
    Engine(String),
    PartialFailure { files_failed: u64 },
}

impl fmt::Display for BackupTaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupTaskError::Engine(s) => write!(f, "backup engine error: {s}"),
            BackupTaskError::PartialFailure { files_failed } => {
                write!(f, "{files_failed} file(s) failed to back up")
            }
        }
    }
}

impl std::error::Error for BackupTaskError {}

// ---------------------------------------------------------------------------
// FileBackupExecutor
// ---------------------------------------------------------------------------

/// Executes one backup subtask for an arbitrary source/target pair.
///
/// Local→local uses the blocking BIO pipeline; any pair involving NFS or SMB
/// uses the async pipeline selected inside [`crate::backup::BackupTask`].
pub struct FileBackupExecutor {
    pub config: BackupConfig,
    pub source: DataLocation,
    pub target: DataLocation,
}

impl FileBackupExecutor {
    pub fn new(config: BackupConfig, source: DataLocation, target: DataLocation) -> Self {
        Self {
            config,
            source,
            target,
        }
    }
}

impl FileBackup for FileBackupExecutor {
    type Error = BackupTaskError;

    fn run(&self) -> Result<TransferStats, BackupTaskError> {
        let cfg = &self.config;
        let effective_target = if self.target.is_local() {
            DataLocation::local(cfg.local_target_dir.clone())
        } else {
            self.target.clone()
        };
        let mut option = BackupOption::new(
            self.source.clone(),
            effective_target,
            cfg.meta_dir.clone(),
            cfg.ctrl_dir.clone(),
            cfg.control_file.clone(),
        )
        .enable_hardlink_phase(cfg.enable_hardlink)
        .enable_delete_phase(cfg.enable_delete)
        .enable_mtime_phase(cfg.enable_mtime)
        .aggregate_config(cfg.aggregate_config.clone())
        .copy_buffer_size(cfg.copy_buffer_size)
        .worker_count(cfg.worker_count)
        .sync_writes(cfg.sync_writes)
        .failure_log(cfg.failure_log.clone())
        .retry_policy(cfg.retry_policy)
        .cancel(cfg.cancel.clone())
        .io_mode(cfg.io_mode)
        .special_file_policy(cfg.special_file_policy);

        if !self.target.is_local() {
            option = option.target_prefix(
                cfg.remote_target_prefix
                    .clone()
                    .unwrap_or_else(|| extract_repo_relative_path(&cfg.local_target_dir)),
            );
        }

        #[cfg(feature = "smb")]
        {
            option = option
                .smb_connection_count(cfg.smb_connection_count)
                .smb_copy_task_count(cfg.smb_copy_task_count);
        }

        run_backup_task(option, cfg.events.as_ref())
    }
}

// ---------------------------------------------------------------------------
// Shared helper
// ---------------------------------------------------------------------------

/// Extract the D_REPO relative path from a local target directory.
///
/// Given a path like `/tmp/work/COPY_COMMON_FULL_xxx/D_REPO`, returns
/// `COPY_COMMON_FULL_xxx/D_REPO`.
#[allow(dead_code)]
fn extract_repo_relative_path(local_target_dir: &PathBuf) -> String {
    // Walk up from the path to find the COPY_.../D_REPO portion.
    // The structure is: <base>/COPY_{format}_{type}_{uuid}/D_REPO
    // We want: COPY_{format}_{type}_{uuid}/D_REPO
    let mut components: Vec<&str> = Vec::new();
    let mut current: &std::path::Path = local_target_dir;

    // Collect at most 2 components (D_REPO and COPY_...)
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name().and_then(|n| n.to_str()) {
            components.push(name);
            if components.len() >= 2 {
                break;
            }
        }
        current = parent;
    }

    // Reverse to get COPY_.../D_REPO order
    components.reverse();
    components.join("/")
}

/// Start a `BackupTask`, poll until complete, return `TransferStats`.
fn run_backup_task(
    option: BackupOption,
    events: Option<&crate::job::progress::TaskEventHook>,
) -> Result<TransferStats, BackupTaskError> {
    let task = BackupTask::from(option);
    let running = task
        .start()
        .map_err(|e| BackupTaskError::Engine(e.to_string()))?;

    let mut last_emit = std::time::Instant::now();
    loop {
        if running.complete() {
            break;
        }
        if let Some(hook) = events {
            if last_emit.elapsed() >= Duration::from_secs(2) {
                let progress = running.stats();
                hook.emit(
                    "backup_progress",
                    serde_json::json!({
                        "files": progress.files_copied,
                        "dirs": progress.dirs_created,
                        "bytes": progress.bytes_copied,
                        "failed_files": progress.files_failed,
                        "failed_dirs": progress.dirs_failed,
                    }),
                );
                last_emit = std::time::Instant::now();
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    let snap = running.stats();
    running
        .wait()
        .map_err(|e| BackupTaskError::Engine(e.to_string()))?;

    if snap.files_failed + snap.dirs_failed > 0 {
        return Err(BackupTaskError::PartialFailure {
            files_failed: snap.files_failed + snap.dirs_failed,
        });
    }

    Ok(TransferStats {
        files_transferred: snap.files_copied,
        bytes_transferred: snap.bytes_copied,
        dirs_created: snap.dirs_created,
        files_failed: snap.files_failed,
        dirs_failed: snap.dirs_failed,
    })
}
