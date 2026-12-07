//! Concrete `FileRestore` implementations.
//!
//! [`FileRestoreExecutor`] reads D_REPO data from the local staging directory
//! and writes it to a local, NFS, or SMB target.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use crate::backup::aggregate::AggregateConfig;
use crate::backup::{RestoreOption, RestoreTask};
use crate::core::io_mode::IoMode;
use crate::core::location::DataLocation;
use crate::core::policy::RestorePolicy;
use crate::core::special_file_policy::SpecialFilePolicy;
use crate::job::traits::{FileRestore, TransferStats};

// ---------------------------------------------------------------------------
// RestoreConfig — shared configuration for one restore subtask
// ---------------------------------------------------------------------------

/// Configuration for a single restore subtask execution.
#[derive(Debug, Clone)]
pub struct RestoreConfig {
    /// Local D_REPO staging directory (source of data for restore).
    pub d_repo_dir: PathBuf,
    /// Original source base path recorded in the backup manifest.
    pub source_base_dir: PathBuf,
    /// Local restore target directory (used by local target; ignored by NFS target).
    pub local_target_dir: PathBuf,
    /// Local M_REPO/meta directory (always BIO).
    pub meta_dir: PathBuf,
    /// Local C_REPO/ctrl directory (always BIO).
    pub ctrl_dir: PathBuf,
    /// Control file that describes what to restore.
    pub control_file: PathBuf,
    /// Conflict resolution policy.
    pub policy: RestorePolicy,
    /// Whether to rebuild hardlinks from the hardlink control file.
    pub restore_hardlinks: bool,
    /// Whether to restore directory modification times.
    pub restore_mtime: bool,
    /// Number of worker threads per restore subtask.
    pub worker_count: usize,
    /// Fsync restored files before reporting success.
    pub sync_writes: bool,
    /// Remote copy locations + local staged D_REPO dirs for on-demand restore,
    /// ordered newest-to-oldest.
    pub remote_copy_chain: Vec<(crate::core::location::DataLocation, PathBuf)>,
    /// Aggregation layout/settings from the backup manifest.
    pub aggregate_config: AggregateConfig,
    /// Cooperative cancellation token.
    pub cancel: crate::cancel::CancelToken,
    /// Local I/O engine preference.
    pub io_mode: IoMode,
    /// Special-file handling policy.
    pub special_file_policy: SpecialFilePolicy,
    /// Optional structured task-event hook.
    pub events: Option<crate::job::progress::TaskEventHook>,
    /// Optional shared failure recorder for this restore subtask.
    pub failure_recorder: Option<crate::failure::FailureRecorder>,
}

impl RestoreConfig {
    pub fn new(
        d_repo_dir: impl Into<PathBuf>,
        source_base_dir: impl Into<PathBuf>,
        local_target_dir: impl Into<PathBuf>,
        meta_dir: impl Into<PathBuf>,
        ctrl_dir: impl Into<PathBuf>,
        control_file: impl Into<PathBuf>,
    ) -> Self {
        Self {
            d_repo_dir: d_repo_dir.into(),
            source_base_dir: source_base_dir.into(),
            local_target_dir: local_target_dir.into(),
            meta_dir: meta_dir.into(),
            ctrl_dir: ctrl_dir.into(),
            control_file: control_file.into(),
            policy: RestorePolicy::Replace,
            restore_hardlinks: false,
            restore_mtime: true,
            worker_count: 8,
            sync_writes: false,
            remote_copy_chain: Vec::new(),
            aggregate_config: AggregateConfig::default(),
            cancel: crate::cancel::CancelToken::default(),
            io_mode: IoMode::Auto,
            special_file_policy: SpecialFilePolicy::default(),
            events: None,
            failure_recorder: None,
        }
    }

    pub fn policy(mut self, p: RestorePolicy) -> Self {
        self.policy = p;
        self
    }

    pub fn restore_hardlinks(mut self, enable: bool) -> Self {
        self.restore_hardlinks = enable;
        self
    }

    pub fn restore_mtime(mut self, enable: bool) -> Self {
        self.restore_mtime = enable;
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

    pub fn remote_copy_chain(
        mut self,
        chain: Vec<(crate::core::location::DataLocation, PathBuf)>,
    ) -> Self {
        self.remote_copy_chain = chain;
        self
    }

    pub fn aggregate_config(mut self, cfg: AggregateConfig) -> Self {
        self.aggregate_config = cfg;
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

    pub fn failure_recorder(mut self, recorder: Option<crate::failure::FailureRecorder>) -> Self {
        self.failure_recorder = recorder;
        self
    }
}

// ---------------------------------------------------------------------------
// RestoreTaskError — shared error type
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum RestoreTaskError {
    Engine(String),
    PartialFailure { files_failed: u64 },
}

impl fmt::Display for RestoreTaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RestoreTaskError::Engine(s) => write!(f, "restore engine error: {s}"),
            RestoreTaskError::PartialFailure { files_failed } => {
                write!(f, "{files_failed} file(s) failed to restore")
            }
        }
    }
}

impl std::error::Error for RestoreTaskError {}

// ---------------------------------------------------------------------------
// FileRestoreExecutor
// ---------------------------------------------------------------------------

/// Restores data to a local, NFS, or SMB target.
pub struct FileRestoreExecutor {
    pub config: RestoreConfig,
    pub target: DataLocation,
}

impl FileRestoreExecutor {
    pub fn new(config: RestoreConfig, target: DataLocation) -> Self {
        Self { config, target }
    }
}

impl FileRestore for FileRestoreExecutor {
    type Error = RestoreTaskError;

    fn run(&self) -> Result<TransferStats, RestoreTaskError> {
        let cfg = &self.config;
        let effective_target = if self.target.is_local() {
            DataLocation::local(cfg.local_target_dir.clone())
        } else {
            self.target.clone()
        };
        let option = RestoreOption::new(
            cfg.d_repo_dir.clone(),
            cfg.source_base_dir.clone(),
            effective_target,
            cfg.meta_dir.clone(),
            cfg.ctrl_dir.clone(),
            cfg.control_file.clone(),
        )
        .policy(cfg.policy)
        .restore_hardlinks(cfg.restore_hardlinks)
        .restore_mtime(cfg.restore_mtime)
        .worker_count(cfg.worker_count)
        .sync_writes(cfg.sync_writes)
        .remote_copy_chain(cfg.remote_copy_chain.clone())
        .aggregate_config(cfg.aggregate_config)
        .cancel(cfg.cancel.clone())
        .io_mode(cfg.io_mode)
        .special_file_policy(cfg.special_file_policy)
        .failure_recorder(cfg.failure_recorder.clone());

        run_restore_task(option, cfg.events.as_ref())
    }
}

// ---------------------------------------------------------------------------
// Shared helper
// ---------------------------------------------------------------------------

/// Start a `RestoreTask`, poll until complete, return `TransferStats`.
fn run_restore_task(
    option: RestoreOption,
    events: Option<&crate::job::progress::TaskEventHook>,
) -> Result<TransferStats, RestoreTaskError> {
    let task = RestoreTask::new(option);
    let running = task
        .start()
        .map_err(|e| RestoreTaskError::Engine(e.to_string()))?;

    let mut last_emit = std::time::Instant::now();
    loop {
        if running.complete() {
            break;
        }
        if let Some(hook) = events {
            if last_emit.elapsed() >= Duration::from_secs(60) {
                let progress = running.stats();
                hook.emit(
                    "restore_progress",
                    serde_json::json!({
                        "files": progress.files_restored,
                        "dirs": progress.dirs_created,
                        "bytes": progress.bytes_restored,
                        "failed_files": progress.files_failed,
                        "skipped_files": progress.files_skipped,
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
        .map_err(|e| RestoreTaskError::Engine(e.to_string()))?;

    if snap.files_failed > 0 {
        return Err(RestoreTaskError::PartialFailure {
            files_failed: snap.files_failed,
        });
    }

    Ok(TransferStats {
        files_transferred: snap.files_restored,
        bytes_transferred: snap.bytes_restored,
        dirs_created: snap.dirs_created,
        files_failed: snap.files_failed,
        dirs_failed: 0,
    })
}
