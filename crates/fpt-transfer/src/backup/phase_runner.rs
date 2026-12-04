//! Shared control-file driven async phase runner.
//!
//! Transports implement the small operation traits; the runner owns control
//! file discovery, ordering, statistics, and logging.

use std::path::Path;

use log::{debug, error, info, warn};

use crate::core::control_files::find_primary_control_file;
use crate::core::stats::DeletePhaseStats;
use crate::scanner::metadata::{DeleteControlFileReader, DeleteEntryType};

/// File/directory deletion operations for a remote transport.
#[allow(async_fn_in_trait)]
pub trait DeletePhaseOps {
    async fn delete_file(&self, path: &str) -> Result<bool, String>;
    async fn delete_dir(&self, path: &str) -> Result<bool, String>;
}

/// Run a delete phase, invoking `ops` for entries from the delete control file.
pub async fn run_delete_phase<O: DeletePhaseOps>(
    label: &str,
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    ops: &O,
) -> DeletePhaseStats {
    let mut stats = DeletePhaseStats::default();
    let Some(ctrl_path) = find_primary_control_file(ctrl_dir, "delete") else {
        info!("{label} delete phase: no delete control file found, skipping");
        return stats;
    };

    info!("{label} delete phase: processing {:?}", ctrl_path);

    let reader = match DeleteControlFileReader::open(&ctrl_path) {
        Ok(reader) => reader,
        Err(e) => {
            error!("{label} delete phase: cannot open delete control file: {e}");
            return stats;
        }
    };

    let mut file_paths = Vec::new();
    let mut dir_paths = Vec::new();
    for entry_result in reader {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(e) => {
                warn!("{label} delete phase: read error: {e}");
                stats.entries_failed += 1;
                continue;
            }
        };
        stats.entries_processed += 1;
        match entry.entry_type {
            DeleteEntryType::File => file_paths.push(entry.path),
            DeleteEntryType::Dir => dir_paths.push(entry.path),
        }
    }

    for path in &file_paths {
        let target_path = crate::path_util::target_relative_path(
            source_dir_base,
            target_prefix,
            path,
        );
        match ops.delete_file(&target_path).await {
            Ok(true) => {
                debug!("{label} deleted file {target_path}");
                stats.files_deleted += 1;
            }
            Ok(false) => stats.entries_skipped += 1,
            Err(e) => {
                error!("{label} delete file {target_path}: {e}");
                stats.entries_failed += 1;
            }
        }
    }

    dir_paths.sort_by(|a, b| b.cmp(a));
    for path in &dir_paths {
        let target_path = crate::path_util::target_relative_path(
            source_dir_base,
            target_prefix,
            path,
        );
        match ops.delete_dir(&target_path).await {
            Ok(true) => {
                debug!("{label} deleted dir {target_path}");
                stats.dirs_deleted += 1;
            }
            Ok(false) => stats.entries_skipped += 1,
            Err(e) => {
                error!("{label} delete dir {target_path}: {e}");
                stats.entries_failed += 1;
            }
        }
    }

    info!(
        "{label} delete phase complete: {} files, {} dirs deleted, {} failed, {} skipped",
        stats.files_deleted, stats.dirs_deleted, stats.entries_failed, stats.entries_skipped
    );
    stats
}

use crate::core::stats::MtimePhaseStats;
use crate::scanner::metadata::{MtimeControlFileReader, MtimeDirEntry};

/// Result of restoring timestamps for one directory.
pub enum MtimeOutcome {
    Restored,
    Skipped(String),
    Failed(String),
}

/// Mtime operations for a remote transport.
#[allow(async_fn_in_trait)]
pub trait MtimePhaseOps {
    async fn restore_mtime(&self, path: &str, entry: &MtimeDirEntry) -> MtimeOutcome;
}

/// Run an mtime phase, invoking `ops` for entries from the mtime control file.
pub async fn run_mtime_phase<O: MtimePhaseOps>(
    label: &str,
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    ops: &O,
) -> MtimePhaseStats {
    let mut stats = MtimePhaseStats::default();
    let Some(ctrl_path) = find_primary_control_file(ctrl_dir, "mtime") else {
        info!("{label} mtime phase: no mtime control file found, skipping");
        return stats;
    };

    info!("{label} mtime phase: processing {:?}", ctrl_path);
    let reader = match MtimeControlFileReader::open(&ctrl_path) {
        Ok(reader) => reader,
        Err(e) => {
            error!("{label} mtime phase: cannot open mtime control file: {e}");
            return stats;
        }
    };

    for entry_result in reader {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(e) => {
                warn!("{label} mtime phase: read error: {e}");
                stats.dirs_failed += 1;
                continue;
            }
        };
        stats.dirs_processed += 1;
        let target_path =
            crate::path_util::target_relative_path(source_dir_base, target_prefix, &entry.path);
        match ops.restore_mtime(&target_path, &entry).await {
            MtimeOutcome::Restored => {
                debug!("{label} mtime restored: {target_path}");
                stats.dirs_restored += 1;
            }
            MtimeOutcome::Skipped(reason) => {
                warn!("{label} mtime {target_path}: {reason}");
                stats.dirs_skipped += 1;
            }
            MtimeOutcome::Failed(reason) => {
                error!("{label} mtime {target_path}: {reason}");
                stats.dirs_failed += 1;
            }
        }
    }

    info!(
        "{label} mtime phase complete: {} restored, {} failed, {} skipped",
        stats.dirs_restored, stats.dirs_failed, stats.dirs_skipped
    );
    stats
}

use crate::core::stats::HardlinkPhaseStats;
use crate::scanner::metadata::{HardlinkControlFileReader, HardlinkEntry};

/// Hardlink operations for a remote transport.
#[allow(async_fn_in_trait)]
pub trait HardlinkPhaseOps {
    async fn link_group(
        &self,
        label: &str,
        target_paths: &[String],
        stats: &mut HardlinkPhaseStats,
    );
}

/// Run a hardlink phase, grouping entries from the hardlink control file.
pub async fn run_hardlink_phase<O: HardlinkPhaseOps>(
    label: &str,
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    ops: &O,
) -> HardlinkPhaseStats {
    let mut stats = HardlinkPhaseStats::default();
    let Some(ctrl_path) = find_primary_control_file(ctrl_dir, "hardlink") else {
        info!("{label} hardlink phase: no hardlink control file found, skipping");
        return stats;
    };

    info!("{label} hardlink phase: processing {:?}", ctrl_path);
    let reader = match HardlinkControlFileReader::open(&ctrl_path) {
        Ok(reader) => reader,
        Err(e) => {
            error!("{label} hardlink phase: cannot open hardlink control file: {e}");
            return stats;
        }
    };

    let mut current_files: Vec<String> = Vec::new();
    for entry_result in reader {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(e) => {
                warn!("{label} hardlink phase: read error: {e}");
                continue;
            }
        };

        match entry {
            HardlinkEntry::Inode(_) => {
                if !current_files.is_empty() {
                    ops.link_group(label, &current_files, &mut stats).await;
                    current_files.clear();
                }
                stats.groups_processed += 1;
            }
            HardlinkEntry::File(file) => current_files.push(
                crate::path_util::target_relative_path(
                    source_dir_base,
                    target_prefix,
                    &file.path,
                ),
            ),
        }
    }

    if !current_files.is_empty() {
        ops.link_group(label, &current_files, &mut stats).await;
    }

    info!(
        "{label} hardlink phase complete: {} created, {} failed, {} skipped",
        stats.hardlinks_created, stats.hardlinks_failed, stats.files_skipped
    );
    stats
}
