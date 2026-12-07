//! Backup job orchestrator.
//!
//! [`FileBackupJob`] implements [`BackupRestoreJob`] and drives all four
//! phases of a backup in order:
//!
//! 1. **Prerequisite** — verify connectivity, create local repo directories.
//! 2. **Scan** — traverse the source via [`ScanJob`] (local or NFS).
//! 3. **Subtasks** — run each control file through `run_backup_subtask`,
//!    which selects the appropriate `FileBackup` impl at runtime.
//! 4. **Post-job** — write manifest; upload M_REPO + C_REPO to NFS if needed.
//!
//! M_REPO and C_REPO are **always** written locally and uploaded to NFS in
//! the post-job when the target is NFS.  D_REPO data is written directly
//! by the AIO pipeline during the subtask phase for both local→NFS and
//! NFS→NFS backups.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use uuid::Uuid;

use crate::backup::aggregate::AggregateConfig;
use crate::core::copy_ref::CopyRef;
use crate::core::io_mode::IoMode;
use crate::core::location::DataLocation;
use crate::core::repo::{RepoLayout, TempRepoConfig};
use crate::core::special_file_policy::SpecialFilePolicy;
use crate::failure::{failure_file_path, FailureLogConfig, FailureLogFormat, RetryPolicy};
use crate::job::postjob::{AggregationManifest, BackupManifest, BackupPostJob, SubtaskRecord};
use crate::job::prereq::BackupPrereqJob;
use crate::job::scan::{ScanConfig, ScanJob};
use crate::job::subtask::{find_restore_control_files, SubtaskConfig};
use crate::job::traits::{BackupRestoreJob, JobResult};

// ---------------------------------------------------------------------------
// BackupJobConfig
// ---------------------------------------------------------------------------

/// Full configuration for a backup job.
#[derive(Debug, Clone)]
pub struct BackupJobConfig {
    // ── Source / Target ──────────────────────────────────────────────────────
    pub source: DataLocation,
    pub target: DataLocation,

    // ── Copy naming ──────────────────────────────────────────────────────────
    /// Short tag for the copy format (e.g. "COMMON", "AGGR").
    pub format_tag: String,
    /// Short tag for the copy type (e.g. "FULL", "INC").
    pub type_tag: String,

    // ── Temp local storage ───────────────────────────────────────────────────
    pub temp_config: TempRepoConfig,

    // ── Scan settings ────────────────────────────────────────────────────────
    pub scan_config: ScanConfig,

    // ── Subtask settings ─────────────────────────────────────────────────────
    pub aggregate_config: AggregateConfig,
    pub enable_hardlink: bool,
    pub enable_delete: bool,
    pub enable_mtime: bool,
    pub max_concurrent_subtasks: usize,
    /// Number of worker threads per subtask.
    pub worker_count: usize,
    /// Fsync copied files before reporting success.
    pub sync_writes: bool,
    /// Verify copied content against the source after the copy phases.
    pub verify: bool,
    /// Resume an existing copy directory instead of creating a new one.
    pub resume_copy: Option<PathBuf>,
    /// FSM-allocated copy folder name under the target (without the base path).
    pub copy_name: Option<String>,
    #[cfg(feature = "smb")]
    pub smb_connection_count: usize,
    #[cfg(feature = "smb")]
    pub smb_copy_task_count: usize,
    pub copy_buffer_size: usize,
    pub failure_log_format: Option<FailureLogFormat>,
    pub retry_policy: RetryPolicy,

    // ── Incremental ──────────────────────────────────────────────────────────
    pub incremental_base: Option<CopyRef>,

    // ── Logging ──────────────────────────────────────────────────────────────
    /// Verbosity level (0=INFO, 1=DEBUG, >=2=TRACE).
    pub verbose: u8,

    /// Cooperative cancellation token.
    pub cancel: crate::cancel::CancelToken,
    /// Local I/O engine preference.
    pub io_mode: IoMode,
    /// Special-file handling policy.
    pub special_file_policy: SpecialFilePolicy,
    /// Optional structured task-event hook.
    pub events: Option<crate::job::progress::TaskEventHook>,
}

impl Default for BackupJobConfig {
    fn default() -> Self {
        Self {
            source: DataLocation::Local(PathBuf::new()),
            target: DataLocation::Local(PathBuf::new()),
            format_tag: "COMMON".to_string(),
            type_tag: "FULL".to_string(),
            temp_config: TempRepoConfig::default(),
            scan_config: ScanConfig::default(),
            aggregate_config: AggregateConfig::default(),
            enable_hardlink: false,
            enable_delete: false,
            enable_mtime: false,
            max_concurrent_subtasks: 4,
            worker_count: 8,
            sync_writes: false,
            verify: false,
            resume_copy: None,
            copy_name: None,
            #[cfg(feature = "smb")]
            smb_connection_count: 4,
            #[cfg(feature = "smb")]
            smb_copy_task_count: 0,
            copy_buffer_size: 1024 * 1024,
            failure_log_format: None,
            retry_policy: RetryPolicy::default(),
            incremental_base: None,
            verbose: 0,
            cancel: crate::cancel::CancelToken::default(),
            io_mode: IoMode::Auto,
            special_file_policy: SpecialFilePolicy::default(),
            events: None,
        }
    }
}

// ---------------------------------------------------------------------------
// BackupJobError
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum BackupJobError {
    Prereq(crate::job::prereq::PrereqError),
    Scan(crate::job::scan::ScanError),
    Subtask {
        subtask_id: String,
        error: crate::job::subtask::SubtaskError,
    },
    PostJob(crate::job::postjob::PostJobError),
    Io(std::io::Error),
}

impl std::fmt::Display for BackupJobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BackupJobError::Prereq(e) => write!(f, "prerequisite failed: {e}"),
            BackupJobError::Scan(e) => write!(f, "scan failed: {e}"),
            BackupJobError::Subtask { subtask_id, error } => {
                write!(f, "subtask {subtask_id} failed: {error}")
            }
            BackupJobError::PostJob(e) => write!(f, "post-job failed: {e}"),
            BackupJobError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for BackupJobError {}

// ---------------------------------------------------------------------------
// FileBackupJob
// ---------------------------------------------------------------------------

/// Implements the full four-phase backup pipeline.
///
/// Construct with [`FileBackupJob::new`] and run via the [`BackupRestoreJob`]
/// trait's `run` method.
pub struct FileBackupJob {
    config: BackupJobConfig,
}

impl FileBackupJob {
    pub fn new(config: BackupJobConfig) -> Self {
        Self { config }
    }
}

fn emit_event(cfg: &BackupJobConfig, label: &str, params: serde_json::Value) {
    if let Some(hook) = &cfg.events {
        hook.emit(label, params);
    }
}

impl BackupRestoreJob for FileBackupJob {
    type Error = BackupJobError;

    fn run(self) -> Result<JobResult, BackupJobError> {
        let cfg = &self.config;

        // ── Determine local repo root ─────────────────────────────────────────
        // For a local target the copy directory lives directly under the target.
        // For a remote (NFS) target we stage locally under temp_config.temp_base.
        let repo_base: PathBuf = match &cfg.target {
            DataLocation::Local(p) => p.clone(),
            #[cfg(feature = "nfs")]
            DataLocation::Nfs(_) => {
                std::fs::create_dir_all(&cfg.temp_config.temp_base).map_err(BackupJobError::Io)?;
                cfg.temp_config.temp_base.clone()
            }
            #[cfg(feature = "smb")]
            DataLocation::Smb(_) => {
                std::fs::create_dir_all(&cfg.temp_config.temp_base).map_err(BackupJobError::Io)?;
                cfg.temp_config.temp_base.clone()
            }
        };

        let repo = if let Some(existing) = &cfg.resume_copy {
            RepoLayout::from_existing(existing.clone())
        } else if let Some(copy_name) = &cfg.copy_name {
            RepoLayout::from_name(&repo_base, copy_name).map_err(BackupJobError::Io)?
        } else {
            RepoLayout::new(&repo_base, &cfg.format_tag, &cfg.type_tag)
        };

        // Create the logs/ directory early so we can route library module logs
        // to files immediately — before Phase 1 runs and emits fpt::* logs.
        std::fs::create_dir_all(&repo.logs_dir).map_err(BackupJobError::Io)?;

        crate::logging::init(cfg.verbose);
        crate::logging::add_route("fpt::scanner", &repo.scan_log());
        crate::logging::add_route("fpt::nfs", &repo.scan_log());
        crate::logging::add_route("fpt::smb", &repo.scan_log());
        crate::logging::add_route("exacl", &repo.scan_log());
        crate::logging::add_route("sspi", &repo.scan_log());
        crate::logging::add_route("smb::", &repo.scan_log());
        crate::logging::add_route("smb", &repo.scan_log());
        crate::logging::add_route("fpt::job", &repo.job_log());
        crate::logging::add_route("fpt::backup", &repo.job_log());
        // Per-subtask backup route is swapped below.

        // ── Phase 1: Prerequisites ────────────────────────────────────────────
        log::info!("=== Phase 1: Prerequisites ===");
        emit_event(
            cfg,
            "phase_prereq_started",
            serde_json::json!({
                "source": cfg.source.to_string(),
                "target": cfg.target.to_string(),
                "format": cfg.format_tag.to_lowercase(),
            }),
        );
        BackupPrereqJob::new(&cfg.source, &cfg.target, &repo)
            .run_sync()
            .map_err(BackupJobError::Prereq)?;
        emit_event(cfg, "phase_prereq_completed", serde_json::json!({}));

        log::info!(
            "Backup job started  source={}  target={}  copy_uuid={}",
            cfg.source,
            cfg.target,
            repo.copy_uuid
        );

        // ── Phase 1b: Prepare incremental base ───────────────────────────────
        let prepared_base = match cfg.incremental_base.as_ref() {
            Some(base) => Some(prepare_incremental_base(cfg, base)?),
            None => None,
        };

        // ── Phase 2: Scan ─────────────────────────────────────────────────────
        log::info!("=== Phase 2: Scan ===");
        emit_event(cfg, "scan_started", serde_json::json!({}));
        let scan_done = repo.has_status(&format!("SCAN_{}.DONE", repo.copy_uuid));
        if cfg.resume_copy.is_some() && !scan_done {
            return Err(BackupJobError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cannot resume: scan did not complete in the existing copy",
            )));
        }
        let scan_status = format!("SCAN_{}.RUNNING", repo.copy_uuid);
        if !scan_done {
            if let Err(e) = repo.create_status(&scan_status) {
                log::debug!("Failed to create scan RUNNING status: {e}");
            }
        }
        let scan_config = {
            let mut sc = cfg.scan_config.clone();
            if let Some(base) = &prepared_base {
                let base_repo = RepoLayout::from_existing(base.local_root.clone());
                sc.prev_meta_dir = Some(base_repo.meta_dir.clone());
            }
            sc.failure_log = cfg.failure_log_format.map(|format| {
                FailureLogConfig::new(
                    failure_file_path(
                        &repo.logs_dir,
                        &format!("{}_SCAN_FAILURE", repo.copy_uuid),
                        format,
                    ),
                    format,
                )
            });
            sc.retry_policy = cfg.retry_policy;
            sc
        };

        let scan_stats = if scan_done {
            log::info!("Resuming existing copy; scan already completed");
            crate::job::traits::ScanStats::default()
        } else {
            let stats = ScanJob::new(&cfg.source, &repo, scan_config)
                .run()
                .map_err(BackupJobError::Scan)?;
            if let Err(e) = repo.remove_status(&scan_status) {
                log::debug!("Failed to remove scan RUNNING status: {e}");
            }
            if let Err(e) = repo.create_status(&format!("SCAN_{}.DONE", repo.copy_uuid)) {
                log::debug!("Failed to create scan DONE status: {e}");
            }
            stats
        };
        emit_event(
            cfg,
            "scan_completed",
            serde_json::json!({
                "files": scan_stats.total_files,
                "dirs": scan_stats.total_dirs,
                "bytes": scan_stats.total_size_bytes,
                "failed_files": scan_stats.failed_files,
                "failed_dirs": scan_stats.failed_dirs,
            }),
        );
        log::info!("Scan complete: {} — {}", cfg.source, scan_stats);
        if scan_stats.failed_files > 0 || scan_stats.failed_dirs > 0 {
            return Err(BackupJobError::Io(std::io::Error::new(
                std::io::ErrorKind::Other,
                format!(
                    "scan reported {} failed file(s) and {} failed dir(s)",
                    scan_stats.failed_files, scan_stats.failed_dirs
                ),
            )));
        }

        // ── Permanent incremental: clone the base snapshot first ─────────────
        if !cfg.aggregate_config.enabled {
            if let Some(base) = &prepared_base {
                clone_base_snapshot(&base.local_root, &repo)?;
            }
        }

        // ── Phase 3: Subtasks ─────────────────────────────────────────────────
        let controls = find_restore_control_files(&repo.ctrl_dir);
        emit_event(
            cfg,
            "backup_started",
            serde_json::json!({ "subtasks": controls.len() }),
        );
        log::info!(
            "=== Phase 3: Subtasks ({} control file(s)) ===",
            controls.len()
        );

        let subtask_result = run_backup_phases(cfg, &repo, &controls);
        if let Some(hook) = &cfg.events {
            let level = if subtask_result.failed > 0 { 1 } else { 0 };
            hook.emit_level(
                "backup_completed",
                level,
                serde_json::json!({
                    "files": subtask_result.total_files,
                    "dirs": scan_stats.total_dirs,
                    "bytes": subtask_result.total_bytes,
                    "subtasks_ok": subtask_result.ok,
                    "subtasks_failed": subtask_result.failed,
                }),
            );
        }

        if cfg.verify && cfg.target.is_local() {
            if cfg.aggregate_config.enabled && cfg.incremental_base.is_some() {
                return Err(BackupJobError::Io(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "--verify is not supported for aggregated incremental copies",
                )));
            }
            log::info!("Verifying copied content against source...");
            #[cfg(feature = "smb")]
            let smb_connections = cfg.smb_connection_count;
            #[cfg(not(feature = "smb"))]
            let smb_connections = 0usize;
            let stats = crate::backup::verify::verify_backup(
                &cfg.source,
                &cfg.source.base_path(),
                &repo,
                cfg.aggregate_config,
                cfg.copy_buffer_size,
                smb_connections,
                cfg.source.is_local(),
            )
            .map_err(|e| {
                BackupJobError::Io(std::io::Error::other(format!("verification failed: {e}")))
            })?;
            if stats.failed > 0 {
                let detail = stats.mismatches.join("; ");
                return Err(BackupJobError::Io(std::io::Error::other(format!(
                    "verification failed: {} of {} file(s) mismatch: {}",
                    stats.failed, stats.checked, detail
                ))));
            }
            log::info!("Verification passed: {} file(s) checked", stats.checked);
        }

        // ── Phase 4: Post-job ─────────────────────────────────────────────────
        log::info!("=== Phase 4: Post-job ===");
        emit_event(cfg, "post_started", serde_json::json!({}));
        let (chain, chain_copies) = build_manifest_chain(&repo, prepared_base.as_ref());
        let manifest = BackupManifest {
            version: "1.0".to_string(),
            copy_uuid: repo.copy_uuid.clone(),
            copy_type: cfg.type_tag.to_lowercase(),
            format: cfg.format_tag.to_lowercase(),
            source: cfg.source.to_string(),
            target: cfg.target.to_string(),
            created_at: chrono::Local::now().to_rfc3339(),
            base_copy: cfg.incremental_base.as_ref().map(|base| base.to_string()),
            chain,
            chain_copies,
            aggregation: cfg.aggregate_config.enabled.then_some(AggregationManifest {
                layout: cfg.aggregate_config.layout,
                max_blob_size: cfg.aggregate_config.max_blob_size,
                file_threshold: cfg.aggregate_config.file_threshold,
                shard_count: cfg.aggregate_config.shard_count,
            }),
            subtasks: subtask_result.records,
        };

        BackupPostJob::new(&cfg.target, &repo, &manifest)
            .run()
            .map_err(BackupJobError::PostJob)?;
        emit_event(
            cfg,
            "copy_created",
            serde_json::json!({
                "copy_uuid": repo.copy_uuid,
                "copy_name": repo.copy_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "copy_root": repo.copy_root.to_string_lossy(),
            }),
        );

        #[cfg(any(feature = "nfs", feature = "smb"))]
        if cfg.verify && !cfg.target.is_local() {
            if cfg.aggregate_config.enabled && cfg.incremental_base.is_some() {
                return Err(BackupJobError::Io(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "--verify is not supported for aggregated incremental copies",
                )));
            }
            let staged = stage_remote_copy_for_verify(cfg, &repo)?;
            let staged_repo = RepoLayout::from_existing(staged.clone());
            log::info!("Verifying remote copy content against source...");
            #[cfg(feature = "smb")]
            let smb_connections = cfg.smb_connection_count;
            #[cfg(not(feature = "smb"))]
            let smb_connections = 0usize;
            let stats = crate::backup::verify::verify_backup(
                &cfg.source,
                &cfg.source.base_path(),
                &staged_repo,
                cfg.aggregate_config,
                cfg.copy_buffer_size,
                smb_connections,
                false,
            )
            .map_err(|e| {
                let _ = std::fs::remove_dir_all(&staged);
                BackupJobError::Io(std::io::Error::other(format!("verification failed: {e}")))
            })?;
            let _ = std::fs::remove_dir_all(&staged);
            if stats.failed > 0 {
                return Err(BackupJobError::Io(std::io::Error::other(format!(
                    "verification failed: {} of {} file(s) mismatch: {}",
                    stats.failed,
                    stats.checked,
                    stats.mismatches.join("; ")
                ))));
            }
            log::info!("Verification passed: {} file(s) checked", stats.checked);
        }

        emit_event(cfg, "cleanup_started", serde_json::json!({}));
        if let Some(base) = &prepared_base {
            if let Some(staging) = &base.staging {
                if !std::env::var("FPT_KEEP_TEMP")
                    .map(|v| v == "1")
                    .unwrap_or(false)
                {
                    let _ = std::fs::remove_dir_all(staging);
                }
            }
        }

        #[cfg(any(feature = "nfs", feature = "smb"))]
        if !cfg.target.is_local()
            && !std::env::var("FPT_KEEP_TEMP")
                .map(|v| v == "1")
                .unwrap_or(false)
        {
            let _ = std::fs::remove_dir_all(&repo.copy_root);
        }

        log::info!(
            "Backup job finished  subtasks_ok={}  subtasks_failed={}  \
             total_files={}  total_bytes={}",
            subtask_result.ok,
            subtask_result.failed,
            subtask_result.total_files,
            subtask_result.total_bytes
        );
        if let Some(hook) = &cfg.events {
            let level = if subtask_result.failed > 0 { 1 } else { 0 };
            hook.emit_level(
                "job_completed",
                level,
                serde_json::json!({
                    "copy_uuid": repo.copy_uuid,
                    "files": subtask_result.total_files,
                    "dirs": scan_stats.total_dirs,
                    "bytes": subtask_result.total_bytes,
                    "subtasks_ok": subtask_result.ok,
                    "subtasks_failed": subtask_result.failed,
                }),
            );
        }

        Ok(JobResult {
            copy_uuid: repo.copy_uuid.clone(),
            copy_root: repo.copy_root.clone(),
            subtasks_ok: subtask_result.ok,
            subtasks_failed: subtask_result.failed,
            total_files: subtask_result.total_files,
            total_dirs: scan_stats.total_dirs,
            total_bytes: subtask_result.total_bytes,
        })
    }
}

// ---------------------------------------------------------------------------
// Subtask execution helpers
// ---------------------------------------------------------------------------

struct SubtaskExecResult {
    records: Vec<SubtaskRecord>,
    ok: usize,
    failed: usize,
    total_files: u64,
    total_bytes: u64,
}

struct PreparedIncrementalBase {
    /// Local path to the base copy root (real local path or staged remote copy).
    local_root: PathBuf,
    /// Folder name of the base copy (`COPY_*`), used in manifest chains.
    folder_name: String,
    /// Temporary staging directory for a remote base.
    staging: Option<PathBuf>,
}

fn prepare_incremental_base(
    cfg: &BackupJobConfig,
    base: &CopyRef,
) -> Result<PreparedIncrementalBase, BackupJobError> {
    let _ = cfg;
    let location = base.to_data_location().map_err(|e| {
        BackupJobError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, e))
    })?;
    let folder_name = base.folder_name().ok_or_else(|| {
        BackupJobError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("cannot determine copy folder name from incremental base {base}"),
        ))
    })?;

    match location {
        DataLocation::Local(path) => Ok(PreparedIncrementalBase {
            local_root: path,
            folder_name,
            staging: None,
        }),
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            if !cfg.aggregate_config.enabled && !cfg.target.is_local() {
                return Err(BackupJobError::Io(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "common permanent incremental requires a local target",
                )));
            }
            let staging = cfg
                .temp_config
                .temp_base
                .join(format!("INCREMENTAL_BASE_{}", Uuid::new_v4()));
            std::fs::create_dir_all(&staging).map_err(BackupJobError::Io)?;
            let scope = if cfg.aggregate_config.enabled {
                crate::nfs::download::DownloadScope::MetadataOnly
            } else {
                crate::nfs::download::DownloadScope::Full
            };
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(BackupJobError::Io)?;
            if let Err(e) = rt.block_on(crate::nfs::download::download_tree_with_scope(
                &loc, &staging, scope,
            )) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(BackupJobError::Io(std::io::Error::other(format!(
                    "stage incremental base from NFS: {e}"
                ))));
            }
            Ok(PreparedIncrementalBase {
                local_root: staging.clone(),
                folder_name,
                staging: Some(staging),
            })
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(loc) => {
            if !cfg.aggregate_config.enabled && !cfg.target.is_local() {
                return Err(BackupJobError::Io(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "common permanent incremental requires a local target",
                )));
            }
            let staging = cfg
                .temp_config
                .temp_base
                .join(format!("INCREMENTAL_BASE_{}", Uuid::new_v4()));
            std::fs::create_dir_all(&staging).map_err(BackupJobError::Io)?;
            let scope = if cfg.aggregate_config.enabled {
                crate::smb::download::DownloadScope::MetadataOnly
            } else {
                crate::smb::download::DownloadScope::Full
            };
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(BackupJobError::Io)?;
            if let Err(e) = rt.block_on(crate::smb::download::download_tree_with_scope(
                &loc, &staging, scope,
            )) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(BackupJobError::Io(std::io::Error::other(format!(
                    "stage incremental base from SMB: {e}"
                ))));
            }
            Ok(PreparedIncrementalBase {
                local_root: staging.clone(),
                folder_name,
                staging: Some(staging),
            })
        }
    }
}

/// Clone the base snapshot's D_REPO into the new copy before applying the
/// permanent-incremental delta. The new copy must start as a complete snapshot.
fn clone_base_snapshot(base: &std::path::Path, repo: &RepoLayout) -> Result<(), BackupJobError> {
    let base_repo = RepoLayout::from_existing(base.to_path_buf());
    if !base_repo.d_repo.is_dir() {
        return Err(BackupJobError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("base D_REPO not found: {}", base_repo.d_repo.display()),
        )));
    }
    if !repo.d_repo.is_dir() {
        std::fs::create_dir_all(&repo.d_repo).map_err(BackupJobError::Io)?;
    }
    log::info!(
        "Cloning base snapshot {} -> {}",
        base_repo.d_repo.display(),
        repo.d_repo.display()
    );
    let stats = repoclone::clone_tree(
        &base_repo.d_repo,
        &repo.d_repo,
        repoclone::CloneMode::Reflink,
    )
    .map_err(BackupJobError::Io)?;
    log::info!(
        "Base snapshot cloned: {} dirs, {} files, {} symlinks, {} bytes ({} reflinked)",
        stats.dirs,
        stats.files,
        stats.symlinks,
        stats.bytes,
        stats.reflinked
    );
    Ok(())
}

#[cfg(any(feature = "nfs", feature = "smb"))]
fn stage_remote_copy_for_verify(
    cfg: &BackupJobConfig,
    repo: &RepoLayout,
) -> Result<PathBuf, BackupJobError> {
    let folder = repo
        .copy_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("COPY_UNKNOWN")
        .to_string();
    let staging = cfg
        .temp_config
        .temp_base
        .join(format!("VERIFY_{}", Uuid::new_v4()));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(BackupJobError::Io)?;
    match &cfg.target {
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            let mut loc = loc.clone();
            loc.sub_path = append_sub_path(&loc.sub_path, &folder);
            rt.block_on(crate::nfs::download::download_tree(&loc, &staging))
                .map_err(|e| BackupJobError::Io(std::io::Error::other(e)))?;
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(loc) => {
            let mut loc = loc.clone();
            loc.sub_path = append_sub_path(&loc.sub_path, &folder);
            rt.block_on(crate::smb::download::download_tree(&loc, &staging))
                .map_err(|e| BackupJobError::Io(std::io::Error::other(e)))?;
        }
        DataLocation::Local(_) => unreachable!(),
    }
    Ok(staging)
}

#[cfg(any(feature = "nfs", feature = "smb"))]
fn append_sub_path(sub_path: &str, folder: &str) -> String {
    if sub_path.is_empty() {
        folder.to_string()
    } else {
        format!("{}/{}", sub_path.trim_end_matches('/'), folder)
    }
}

/// Build the ordered copy UUID chain for this copy./// Build the ordered copy UUID chain for this copy.
///
/// The chain is oldest-first and always ends with the current copy UUID. Base
/// manifests written by older versions may not have a chain; in that case the
/// base copy UUID is derived from its directory name.
fn build_manifest_chain(
    repo: &RepoLayout,
    prepared_base: Option<&PreparedIncrementalBase>,
) -> (Vec<String>, Vec<String>) {
    let mut chain = Vec::new();
    let mut chain_copies = Vec::new();
    if let Some(base) = prepared_base {
        let base_repo = RepoLayout::from_existing(base.local_root.clone());
        let base_folder = base.folder_name.clone();
        match std::fs::read_to_string(base_repo.manifest_path())
            .ok()
            .and_then(|text| serde_json::from_str::<BackupManifest>(&text).ok())
        {
            Some(manifest) if !manifest.chain.is_empty() => {
                chain = manifest.chain;
                chain_copies = if manifest.chain_copies.len() == chain.len() {
                    manifest.chain_copies
                } else {
                    Vec::new()
                };
            }
            Some(manifest) => {
                chain.push(manifest.copy_uuid);
                chain_copies.push(base_folder);
            }
            None => {
                if let Some(uuid) = copy_uuid_from_folder(&base.local_root) {
                    chain.push(uuid);
                    chain_copies.push(base_folder);
                }
            }
        }
    }
    chain.push(repo.copy_uuid.clone());
    let current_folder = repo
        .copy_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    chain_copies.push(current_folder);
    (chain, chain_copies)
}

fn copy_uuid_from_folder(path: &std::path::Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit('_').next())
        .filter(|uuid| !uuid.is_empty())
        .map(|uuid| uuid.to_string())
}

fn run_backup_phases(
    cfg: &BackupJobConfig,
    repo: &RepoLayout,
    controls: &[(std::path::PathBuf, &'static str)],
) -> SubtaskExecResult {
    let progress_totals: Arc<Mutex<HashMap<String, (u64, u64, u64)>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let mut subtask_records: Vec<SubtaskRecord> = Vec::new();
    let mut ok = 0usize;
    let mut failed = 0usize;
    let mut total_files = 0u64;
    let mut total_bytes = 0u64;

    let target_prefix = repo
        .copy_root
        .file_name()
        .map(|name| format!("{}/D_REPO", name.to_string_lossy()))
        .unwrap_or_default();

    let mut phases = vec![crate::job::subtask::BackupPhase::Copy];
    if !cfg.aggregate_config.enabled {
        if cfg.enable_delete {
            phases.push(crate::job::subtask::BackupPhase::Delete);
        }
        if cfg.enable_hardlink {
            phases.push(crate::job::subtask::BackupPhase::Hardlink);
        }
        if cfg.enable_mtime {
            phases.push(crate::job::subtask::BackupPhase::Mtime);
        }
    }

    let concurrency = cfg.max_concurrent_subtasks.max(1);

    for phase in &phases {
        if cfg.cancel.is_cancelled() {
            log::warn!("backup cancelled before phase={}", phase.tag());
            break;
        }
        let phase_controls: Vec<&std::path::PathBuf> = controls
            .iter()
            .filter(|(_, tag)| *tag == phase.tag())
            .map(|(path, _)| path)
            .collect();
        if phase_controls.is_empty() {
            continue;
        }

        for chunk in phase_controls.chunks(concurrency) {
            let record_start = subtask_records.len();
            let mut handles: Vec<(String, String, thread::JoinHandle<_>)> = Vec::new();

            for ctrl_file in chunk {
                let subtask_uuid = Uuid::new_v4().to_string();
                let ctrl_name = ctrl_file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let resume_key = format!(
                    "CTRL_{}_{}.DONE",
                    phase.tag(),
                    ctrl_name.replace(['/', '\\'], "_")
                );
                if cfg.resume_copy.is_some() && repo.has_status(&resume_key) {
                    log::info!(
                        "Resuming: skipping completed phase={} ctrl_file={ctrl_name}",
                        phase.tag()
                    );
                    subtask_records.push(SubtaskRecord {
                        id: format!("resume-{ctrl_name}"),
                        control_file: format!("C_REPO/ctrl/{ctrl_name}"),
                        log_file: String::new(),
                        succeeded: true,
                    });
                    ok += 1;
                    continue;
                }

                log::info!(
                    "Subtask {subtask_uuid} starting  phase={} ctrl_file={ctrl_name}",
                    phase.tag()
                );
                let log_path = repo.subtask_log(&subtask_uuid);
                for module in &[
                    "fpt::backup",
                    "fpt::nfs::aio",
                    "fpt::smb::aio",
                    "exacl",
                    "sspi",
                    "smb::",
                    "smb",
                ] {
                    crate::logging::remove_route(module);
                    crate::logging::add_route(module, &log_path);
                }

                let subtask_events = cfg.events.as_ref().map(|outer| {
                    let outer = outer.clone();
                    let totals = Arc::clone(&progress_totals);
                    let id = subtask_uuid.clone();
                    crate::job::progress::TaskEventHook::new(move |label, level, params| {
                        if label == "backup_progress" {
                            let files = params
                                .get("files")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0);
                            let dirs = params
                                .get("dirs")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0);
                            let bytes = params
                                .get("bytes")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0);
                            let (total_files, total_dirs, total_bytes) = {
                                let mut guard = totals.lock().unwrap_or_else(|p| p.into_inner());
                                guard.insert(id.clone(), (files, dirs, bytes));
                                guard.values().fold((0, 0, 0), |acc, item| {
                                    (acc.0 + item.0, acc.1 + item.1, acc.2 + item.2)
                                })
                            };
                            outer.emit_level(
                                "backup_progress",
                                0,
                                serde_json::json!({
                                    "files": total_files,
                                    "dirs": total_dirs,
                                    "bytes": total_bytes,
                                }),
                            );
                        } else {
                            outer.emit_level(label, level, params);
                        }
                    })
                });
                let subtask_cfg = SubtaskConfig {
                    subtask_uuid: subtask_uuid.clone(),
                    control_file: (*ctrl_file).clone(),
                    aggregate_config: cfg.aggregate_config.clone(),
                    enable_hardlink: false,
                    enable_delete: false,
                    enable_mtime: false,
                    copy_buffer_size: cfg.copy_buffer_size,
                    worker_count: cfg.worker_count,
                    sync_writes: cfg.sync_writes,
                    target_prefix: target_prefix.clone(),
                    failure_log: cfg.failure_log_format.map(|format| {
                        FailureLogConfig::new(
                            failure_file_path(
                                &repo.logs_dir,
                                &format!("SUBTASK_{}_FAILURE", subtask_uuid),
                                format,
                            ),
                            format,
                        )
                    }),
                    retry_policy: cfg.retry_policy,
                    cancel: cfg.cancel.clone(),
                    io_mode: cfg.io_mode,
                    special_file_policy: cfg.special_file_policy,
                    events: subtask_events,
                    failure_recorder: None,
                    direction: crate::job::subtask::SubtaskDirection::Backup {
                        source: cfg.source.clone(),
                        target: cfg.target.clone(),
                        source_dir: cfg.source.base_path(),
                    },
                };

                let repo_clone = repo.clone();
                if let Err(e) = repo.create_status(&format!("SUBTASK_{subtask_uuid}.RUNNING")) {
                    log::debug!("Failed to create RUNNING status for subtask {subtask_uuid}: {e}");
                }

                let phase = *phase;
                let handle = thread::spawn(move || {
                    crate::job::subtask::run_backup_phase_subtask(&subtask_cfg, &repo_clone, phase)
                });
                subtask_records.push(SubtaskRecord {
                    id: subtask_uuid.clone(),
                    control_file: format!("C_REPO/ctrl/{ctrl_name}"),
                    log_file: format!("C_REPO/logs/{subtask_uuid}.log"),
                    succeeded: false,
                });
                handles.push((subtask_uuid, resume_key, handle));
            }

            for (i, (subtask_uuid, resume_key, handle)) in handles.into_iter().enumerate() {
                let result = handle.join().unwrap_or_else(|_| {
                    Err(crate::job::subtask::SubtaskError::Engine(
                        "subtask thread panicked".to_string(),
                    ))
                });

                match result {
                    Ok(stats) => {
                        ok += 1;
                        total_files += stats.files_transferred;
                        total_bytes += stats.bytes_transferred;
                        if let Err(e) =
                            repo.remove_status(&format!("SUBTASK_{subtask_uuid}.RUNNING"))
                        {
                            log::debug!("Failed to remove RUNNING status: {e}");
                        }
                        if let Err(e) = repo.create_status(&format!("SUBTASK_{subtask_uuid}.DONE"))
                        {
                            log::debug!("Failed to create DONE status: {e}");
                        }
                        if let Err(e) = repo.create_status(&resume_key) {
                            log::debug!("Failed to create resume status: {e}");
                        }
                        if let Some(r) = subtask_records.get_mut(record_start + i) {
                            r.succeeded = true;
                        }
                        log::info!(
                            "Subtask {subtask_uuid} OK  files={}  bytes={}",
                            stats.files_transferred,
                            stats.bytes_transferred
                        );
                    }
                    Err(e) => {
                        failed += 1;
                        if let Some(hook) = &cfg.events {
                            hook.emit_level(
                                "backup_subtask_failed",
                                1,
                                serde_json::json!({
                                    "subtask": subtask_uuid,
                                    "message": e.to_string(),
                                }),
                            );
                        }
                        log::error!("Subtask {subtask_uuid} FAILED: {e}");
                        if let Err(e) =
                            repo.remove_status(&format!("SUBTASK_{subtask_uuid}.RUNNING"))
                        {
                            log::debug!("Failed to remove RUNNING status: {e}");
                        }
                        if let Err(e) =
                            repo.create_status(&format!("SUBTASK_{subtask_uuid}.FAILED"))
                        {
                            log::debug!("Failed to create FAILED status: {e}");
                        }
                    }
                }
            }
        }
    }

    if failed > 0 {
        if let Some(hook) = &cfg.events {
            hook.emit_level(
                "backup_partial",
                1,
                serde_json::json!({
                    "subtasks_ok": ok,
                    "subtasks_failed": failed,
                    "files": total_files,
                    "bytes": total_bytes,
                }),
            );
        }
    }

    SubtaskExecResult {
        records: subtask_records,
        ok,
        failed,
        total_files,
        total_bytes,
    }
}
