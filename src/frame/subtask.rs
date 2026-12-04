//! Subtask execution phase of the job framework.
//!
//! Each subtask corresponds to one copy control file (`copy_<hash>.control.bin`, …).
//! [`run_backup_subtask`] and [`run_restore_subtask`] select the right
//! [`FileBackup`] / [`FileRestore`] implementation at runtime, delegate to it,
//! and return unified [`SubtaskStats`].
//!
//! ## Pipeline selection
//!
//! | Target | Implementation |
//! |--------|----------------|
//! | Local FS | [`LocalFileBackup`] / [`LocalFileRestore`] (BIO, blocking threads) |
//! | NFS      | [`NfsFileBackup`] / [`NfsFileRestore`] (AIO, Tokio + `nfs3_client`) |
//!
//! In both cases M_REPO and C_REPO are always read/written locally via BIO.

use std::path::PathBuf;

use crate::backup::aggregate::AggregateConfig;
use crate::failure::{FailureLogConfig, RetryPolicy};
use crate::frame::backup_impls::{BackupConfig, LocalFileBackup};
use crate::frame::location::DataLocation;
use crate::frame::repo::RepoLayout;
use crate::frame::restore_impls::{LocalFileRestore, RestoreConfig};
use crate::frame::traits::{FileBackup, FileRestore, TransferStats};
// ---------------------------------------------------------------------------
// SubtaskConfig
// ---------------------------------------------------------------------------

/// Direction-specific configuration for a subtask.
#[derive(Debug, Clone)]
pub enum SubtaskDirection {
    /// Backup subtask: source and target locations.
    Backup {
        source: DataLocation,
        target: DataLocation,
        source_dir: PathBuf,
    },
    /// Restore subtask: restore target and source base.
    Restore {
        restore_target: DataLocation,
        source_base: PathBuf,
        policy: crate::backup::RestorePolicy,
        restore_hardlinks: bool,
        restore_mtime: bool,
        remote_copy_chain: Vec<(DataLocation, PathBuf)>,
    },
}

/// Everything needed to execute one backup or restore subtask.
#[derive(Debug, Clone)]
pub struct SubtaskConfig {
    /// UUID that identifies this subtask.
    #[allow(dead_code)]
    pub subtask_uuid: String,
    /// Path to the control file this subtask should process.
    pub control_file: PathBuf,
    /// Aggregation settings.
    pub aggregate_config: AggregateConfig,
    /// Whether to run the hardlink phase.
    pub enable_hardlink: bool,
    /// Whether to run the delete phase.
    pub enable_delete: bool,
    /// Whether to run the mtime phase.
    pub enable_mtime: bool,
    /// Maximum per-file copy buffer size in bytes.
    pub copy_buffer_size: usize,
    /// Number of worker threads per subtask.
    pub worker_count: usize,
    /// Fsync copied files before reporting success.
    pub sync_writes: bool,
    /// Relative target prefix used by remote phase runners (`COPY_*/D_REPO`).
    #[allow(dead_code)]
    pub target_prefix: String,
    /// Optional failure log file for this subtask.
    pub failure_log: Option<FailureLogConfig>,
    /// Retry policy for copy operations in this subtask.
    pub retry_policy: RetryPolicy,
    /// Cooperative cancellation token.
    pub cancel: crate::cancel::CancelToken,
    /// Direction-specific configuration (backup or restore).
    pub direction: SubtaskDirection,
}

// ---------------------------------------------------------------------------
// SubtaskError
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum SubtaskError {
    /// The backup/restore engine reported a hard failure.
    Engine(String),
    /// Files failed to copy (non-zero `files_failed` counter).
    PartialFailure { files_failed: u64 },
}

impl std::fmt::Display for SubtaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubtaskError::Engine(s) => write!(f, "engine error: {s}"),
            SubtaskError::PartialFailure { files_failed } => {
                write!(f, "{files_failed} file(s) failed to copy")
            }
        }
    }
}

impl std::error::Error for SubtaskError {}

// ---------------------------------------------------------------------------
// SubtaskStats
// ---------------------------------------------------------------------------

/// Statistics returned from a completed subtask.
pub type SubtaskStats = TransferStats;

// ---------------------------------------------------------------------------
// run_backup_subtask
// ---------------------------------------------------------------------------

/// Execute a single backup subtask using the appropriate [`FileBackup`] impl.
///
/// Dispatch table:
/// | Source  | Target  | Implementation                  |
/// |---------|---------|---------------------------------|
/// | Local   | Local   | [`LocalFileBackup`] (BIO) |
/// | Local   | NFS     | [`NfsFileBackup`] (AIO, local read → NFS write) |
/// | Local   | SMB     | [`SmbFileBackup`] (AIO, local read → SMB write) |
/// | NFS     | Local   | [`NfsSourceFileBackup`] (AIO, NFS read → local write) |
/// | NFS     | NFS     | [`NfsSourceTargetFileBackup`] (AIO, direct NFS→NFS copy) |
pub fn run_backup_subtask(
    config: &SubtaskConfig,
    repo: &RepoLayout,
) -> Result<SubtaskStats, SubtaskError> {
    let SubtaskDirection::Backup {
        source,
        target,
        source_dir,
        ..
    } = &config.direction
    else {
        return Err(SubtaskError::Engine(
            "run_backup_subtask called with Restore direction".to_string(),
        ));
    };

    let backup_cfg = BackupConfig::new(
        source_dir.clone(),
        repo.d_repo.clone(),
        repo.meta_dir.clone(),
        repo.ctrl_dir.clone(),
        config.control_file.clone(),
    )
    .aggregate_config(config.aggregate_config.clone())
    .enable_hardlink(config.enable_hardlink)
    .enable_delete(config.enable_delete)
    .enable_mtime(config.enable_mtime)
    .copy_buffer_size(config.copy_buffer_size)
    .worker_count(config.worker_count)
    .sync_writes(config.sync_writes)
    .failure_log(config.failure_log.clone())
    .retry_policy(config.retry_policy)
    .cancel(config.cancel.clone());

    match (source, target) {
        (DataLocation::Local(_), DataLocation::Local(_)) => LocalFileBackup::new(backup_cfg)
            .run()
            .map_err(map_backup_err),
        #[cfg(feature = "nfs")]
        (DataLocation::Local(_), DataLocation::Nfs(nfs_target)) => {
            use crate::frame::backup_impls::NfsFileBackup;
            NfsFileBackup::new(backup_cfg, nfs_target.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(feature = "nfs")]
        (DataLocation::Nfs(nfs_source), DataLocation::Local(_)) => {
            use crate::frame::backup_impls::NfsSourceFileBackup;
            NfsSourceFileBackup::new(backup_cfg, nfs_source.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(feature = "nfs")]
        (DataLocation::Nfs(nfs_source), DataLocation::Nfs(nfs_target)) => {
            // NFS→NFS: direct copy via dual-pool AIO pipeline.
            use crate::frame::backup_impls::NfsSourceTargetFileBackup;
            NfsSourceTargetFileBackup::new(backup_cfg, nfs_source.clone(), nfs_target.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(all(feature = "nfs", feature = "smb"))]
        (DataLocation::Nfs(nfs_source), DataLocation::Smb(smb_target)) => {
            use crate::frame::backup_impls::NfsSourceSmbTargetFileBackup;
            NfsSourceSmbTargetFileBackup::new(backup_cfg, nfs_source.clone(), smb_target.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(feature = "smb")]
        (DataLocation::Local(_), DataLocation::Smb(smb_target)) => {
            use crate::frame::backup_impls::SmbFileBackup;
            SmbFileBackup::new(backup_cfg, smb_target.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(all(feature = "nfs", feature = "smb"))]
        (DataLocation::Smb(smb_source), DataLocation::Nfs(nfs_target)) => {
            use crate::frame::backup_impls::SmbSourceNfsTargetFileBackup;
            SmbSourceNfsTargetFileBackup::new(backup_cfg, smb_source.clone(), nfs_target.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(feature = "smb")]
        (DataLocation::Smb(smb_source), DataLocation::Local(_)) => {
            use crate::frame::backup_impls::SmbSourceFileBackup;
            SmbSourceFileBackup::new(backup_cfg, smb_source.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(feature = "smb")]
        (DataLocation::Smb(smb_source), DataLocation::Smb(smb_target)) => {
            use crate::frame::backup_impls::SmbSourceTargetFileBackup;
            SmbSourceTargetFileBackup::new(backup_cfg, smb_source.clone(), smb_target.clone())
                .run()
                .map_err(map_backup_err)
        }
        #[cfg(all(feature = "smb", not(feature = "nfs")))]
        #[allow(unreachable_patterns)]
        _ if source.is_smb() || target.is_smb() => Err(SubtaskError::Engine(
            "this SMB backup direction is not implemented yet".to_string(),
        )),
        #[cfg(any(
            all(not(feature = "nfs"), not(feature = "smb")),
            all(feature = "nfs", not(feature = "smb"))
        ))]
        #[allow(unreachable_patterns)]
        _ => Err(SubtaskError::Engine(
            "this backup direction is not compiled in".to_string(),
        )),
    }
}

// ---------------------------------------------------------------------------
// Phase-oriented backup subtasks
// ---------------------------------------------------------------------------

/// Backup phase represented by a control file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupPhase {
    Copy,
    Delete,
    Hardlink,
    Mtime,
}

impl BackupPhase {
    pub fn tag(self) -> &'static str {
        match self {
            BackupPhase::Copy => "copy",
            BackupPhase::Delete => "delete",
            BackupPhase::Hardlink => "hardlink",
            BackupPhase::Mtime => "mtime",
        }
    }
}

/// Execute one phase-specific backup subtask.
///
/// Copy uses the regular file-copy engine. Delete/Hardlink/Mtime call the
/// transport-specific phase runners directly so phases are no longer executed
/// implicitly inside every copy subtask.
pub fn run_backup_phase_subtask(
    config: &SubtaskConfig,
    repo: &RepoLayout,
    phase: BackupPhase,
) -> Result<SubtaskStats, SubtaskError> {
    if phase == BackupPhase::Copy {
        return run_backup_subtask(config, repo);
    }

    let SubtaskDirection::Backup {
        source: _source,
        target,
        source_dir,
    } = &config.direction
    else {
        return Err(SubtaskError::Engine(
            "run_backup_phase_subtask called with Restore direction".to_string(),
        ));
    };

    match target {
        DataLocation::Local(_) => run_local_phase(config, repo, phase, source_dir),
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(nfs_target) => {
            run_nfs_phase(config, repo, phase, source_dir, nfs_target.clone())
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(smb_target) => run_smb_phase(config, repo, phase, source_dir, smb_target),
    }
}

fn run_local_phase(
    config: &SubtaskConfig,
    repo: &RepoLayout,
    phase: BackupPhase,
    source_dir: &PathBuf,
) -> Result<SubtaskStats, SubtaskError> {
    let ctrl = &config.control_file;
    let target = &repo.d_repo;
    match phase {
        BackupPhase::Delete => {
            let stats = crate::native::backup::delete::process_deletes(
                ctrl,
                source_dir,
                target,
                config.retry_policy,
                None,
            )
            .map_err(|e| SubtaskError::Engine(e.to_string()))?;
            let failed = stats.entries_failed;
            finish_phase_stats(0, 0, failed, 0, failed)
        }
        BackupPhase::Hardlink => {
            let stats = crate::native::backup::hardlink::process_hardlinks(
                ctrl,
                &repo.meta_dir,
                source_dir,
                target,
                config.retry_policy,
                None,
            )
            .map_err(|e| SubtaskError::Engine(e.to_string()))?;
            finish_phase_stats(0, 0, stats.hardlinks_failed, 0, stats.hardlinks_failed)
        }
        BackupPhase::Mtime => {
            let stats = crate::native::backup::mtime::process_mtime(
                ctrl,
                source_dir,
                target,
                config.retry_policy,
                None,
            )
            .map_err(|e| SubtaskError::Engine(e.to_string()))?;
            finish_phase_stats(0, 0, 0, stats.dirs_failed, stats.dirs_failed)
        }
        BackupPhase::Copy => unreachable!(),
    }
}

#[cfg(feature = "nfs")]
fn run_nfs_phase(
    config: &SubtaskConfig,
    repo: &RepoLayout,
    phase: BackupPhase,
    source_dir: &PathBuf,
    location: crate::nfs::NfsLocation,
) -> Result<SubtaskStats, SubtaskError> {
    let ctrl_dir = make_single_control_dir(&config.subtask_uuid, &config.control_file)?;
    let ctrl_dir_for_task = ctrl_dir.clone();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| SubtaskError::Engine(e.to_string()))?;
    let result = rt.block_on(async move {
        let ctrl_dir = ctrl_dir_for_task;
        let pool = crate::nfs::NfsConnectionPool::new(&location)
            .await
            .map_err(|e| SubtaskError::Engine(e.to_string()))?;
        match phase {
            BackupPhase::Delete => {
                let stats = crate::nfs::backup::delete::run_nfs_delete_phase(
                    &ctrl_dir,
                    source_dir,
                    &config.target_prefix,
                    pool,
                    crate::nfs::backup::reader::new_file_handle_cache(),
                )
                .await;
                Ok::<_, SubtaskError>((0, 0, stats.entries_failed, 0, stats.entries_failed))
            }
            BackupPhase::Hardlink => {
                let stats = crate::nfs::backup::hardlink::run_nfs_hardlink_phase(
                    &ctrl_dir,
                    source_dir,
                    &config.target_prefix,
                    pool,
                    crate::nfs::backup::reader::new_file_handle_cache(),
                    crate::nfs::backup::writer::new_dir_handle_cache(),
                )
                .await;
                Ok((0, 0, stats.hardlinks_failed, 0, stats.hardlinks_failed))
            }
            BackupPhase::Mtime => {
                let stats = crate::nfs::backup::mtime::run_nfs_mtime_phase(
                    &ctrl_dir,
                    source_dir,
                    &config.target_prefix,
                    pool,
                    crate::nfs::backup::reader::new_file_handle_cache(),
                )
                .await;
                Ok((0, 0, 0, stats.dirs_failed, stats.dirs_failed))
            }
            BackupPhase::Copy => unreachable!(),
        }
    });
    let _ = std::fs::remove_dir_all(&ctrl_dir);
    let (files, bytes, files_failed, dirs_failed, failed) = result?;
    let _ = repo;
    finish_phase_stats(files, bytes, files_failed, dirs_failed, failed)
}

#[cfg(feature = "smb")]
fn run_smb_phase(
    config: &SubtaskConfig,
    repo: &RepoLayout,
    phase: BackupPhase,
    source_dir: &PathBuf,
    location: &crate::smb::SmbLocation,
) -> Result<SubtaskStats, SubtaskError> {
    let ctrl_dir = make_single_control_dir(&config.subtask_uuid, &config.control_file)?;
    let ctrl_dir_for_task = ctrl_dir.clone();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| SubtaskError::Engine(e.to_string()))?;
    let result = rt.block_on(async {
        let ctrl_dir = ctrl_dir_for_task;
        match phase {
            BackupPhase::Delete => {
                let stats = crate::smb::backup::delete::run_smb_delete_phase(
                    &ctrl_dir,
                    source_dir,
                    &config.target_prefix,
                    location,
                )
                .await;
                Ok::<_, SubtaskError>((0, 0, stats.entries_failed, 0, stats.entries_failed))
            }
            BackupPhase::Hardlink => {
                let stats = crate::smb::backup::hardlink::run_smb_hardlink_phase(
                    &ctrl_dir,
                    source_dir,
                    &config.target_prefix,
                    location,
                )
                .await;
                Ok((0, 0, stats.hardlinks_failed, 0, stats.hardlinks_failed))
            }
            BackupPhase::Mtime => {
                let stats = crate::smb::backup::mtime::run_smb_mtime_phase(
                    &ctrl_dir,
                    source_dir,
                    &config.target_prefix,
                    location,
                )
                .await;
                Ok((0, 0, 0, stats.dirs_failed, stats.dirs_failed))
            }
            BackupPhase::Copy => unreachable!(),
        }
    });
    let _ = std::fs::remove_dir_all(&ctrl_dir);
    let (files, bytes, files_failed, dirs_failed, failed) = result?;
    let _ = repo;
    finish_phase_stats(files, bytes, files_failed, dirs_failed, failed)
}

fn finish_phase_stats(
    files: u64,
    bytes: u64,
    files_failed: u64,
    dirs_failed: u64,
    failed: u64,
) -> Result<SubtaskStats, SubtaskError> {
    if failed > 0 {
        return Err(SubtaskError::PartialFailure {
            files_failed: failed,
        });
    }
    Ok(TransferStats {
        files_transferred: files,
        bytes_transferred: bytes,
        dirs_created: 0,
        files_failed,
        dirs_failed,
    })
}

#[allow(dead_code)]
fn make_single_control_dir(
    subtask_uuid: &str,
    control_file: &PathBuf,
) -> Result<PathBuf, SubtaskError> {
    let dir = std::env::temp_dir().join(format!("fpt_phase_{subtask_uuid}"));
    std::fs::create_dir_all(&dir).map_err(|e| SubtaskError::Engine(e.to_string()))?;
    let file_name = control_file
        .file_name()
        .ok_or_else(|| SubtaskError::Engine("control file has no file name".to_string()))?;
    let dest = dir.join(file_name);
    std::fs::copy(control_file, &dest).map_err(|e| SubtaskError::Engine(e.to_string()))?;
    Ok(dir)
}

/// Execute a single restore subtask using the appropriate [`FileRestore`] impl.
pub fn run_restore_subtask(
    config: &SubtaskConfig,
    repo: &RepoLayout,
    local_restore_target: &PathBuf,
    restore_ctrl_dir: &PathBuf,
) -> Result<SubtaskStats, SubtaskError> {
    let SubtaskDirection::Restore {
        restore_target,
        source_base,
        policy,
        restore_hardlinks,
        restore_mtime,
        remote_copy_chain,
    } = &config.direction
    else {
        return Err(SubtaskError::Engine(
            "run_restore_subtask called with Backup direction".to_string(),
        ));
    };

    let restore_cfg = RestoreConfig::new(
        repo.d_repo.clone(),
        source_base.clone(),
        local_restore_target.clone(),
        repo.meta_dir.clone(),
        restore_ctrl_dir.clone(),
        config.control_file.clone(),
    )
    .policy(*policy)
    .restore_hardlinks(*restore_hardlinks)
    .restore_mtime(*restore_mtime)
    .worker_count(config.worker_count)
    .sync_writes(config.sync_writes)
    .remote_copy_chain(remote_copy_chain.clone())
    .aggregate_config(config.aggregate_config)
    .cancel(config.cancel.clone());

    match restore_target {
        DataLocation::Local(_) => LocalFileRestore::new(restore_cfg)
            .run()
            .map_err(map_restore_err),
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(nfs_loc) => {
            use crate::frame::restore_impls::NfsFileRestore;
            NfsFileRestore::new(restore_cfg, nfs_loc.clone())
                .run()
                .map_err(map_restore_err)
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(smb_loc) => {
            use crate::frame::restore_impls::SmbFileRestore;
            SmbFileRestore::new(restore_cfg, smb_loc.clone())
                .run()
                .map_err(map_restore_err)
        }
    }
}

// ---------------------------------------------------------------------------
// Control file discovery helpers
// ---------------------------------------------------------------------------

/// Collect backup copy control files from `ctrl_dir`.
#[allow(dead_code)]
pub fn find_backup_control_files(ctrl_dir: &PathBuf) -> Vec<PathBuf> {
    discover_control_files(ctrl_dir, "copy")
}

/// Collect all restore control files (copy, hardlink, delete, mtime) from `ctrl_dir`.
pub fn find_restore_control_files(ctrl_dir: &PathBuf) -> Vec<(PathBuf, &'static str)> {
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(ctrl_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let tag = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(classify_control_file_name);
            if let Some(tag) = tag {
                files.push((path, tag));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

// ---------------------------------------------------------------------------
// Error mapping helpers
// ---------------------------------------------------------------------------

fn map_backup_err(e: crate::frame::backup_impls::BackupTaskError) -> SubtaskError {
    use crate::frame::backup_impls::BackupTaskError;
    match e {
        BackupTaskError::Engine(s) => SubtaskError::Engine(s),
        BackupTaskError::PartialFailure { files_failed } => {
            SubtaskError::PartialFailure { files_failed }
        }
    }
}

fn map_restore_err(e: crate::frame::restore_impls::RestoreTaskError) -> SubtaskError {
    use crate::frame::restore_impls::RestoreTaskError;
    match e {
        RestoreTaskError::Engine(s) => SubtaskError::Engine(s),
        RestoreTaskError::PartialFailure { files_failed } => {
            SubtaskError::PartialFailure { files_failed }
        }
    }
}
use crate::frame::control_files::{classify_control_file_name, discover_control_files};
