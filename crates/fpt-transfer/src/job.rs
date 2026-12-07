//! Backup/restore framework (`frame`).
//!
//! The `frame` module provides a structured, four-phase pipeline for backup
//! and restore operations that cleanly separates *where data lives* from
//! *how it is transferred*:
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────────────────┐
//! │ Phase 1 – Prerequisite                                                  │
//! │   Verify connectivity, create local M_REPO / C_REPO / D_REPO dirs.     │
//! │   (Restore: pre-fetch M_REPO + C_REPO from remote copy if needed.)     │
//! ├─────────────────────────────────────────────────────────────────────────┤
//! │ Phase 2 – Scan (backup only)                                            │
//! │   Traverse source (local FS or NFS); write meta_*.dat, copy_*.control.bin … │
//! │   to the LOCAL M_REPO / C_REPO via FileScanner.                        │
//! ├─────────────────────────────────────────────────────────────────────────┤
//! │ Phase 3 – Subtasks                                                      │
//! │   For each control file, dispatch to FileBackup / FileRestore.          │
//! │   Local target → FileBackupExecutor / FileRestoreExecutor (BIO).       │
//! │   Remote target → FileBackupExecutor / FileRestoreExecutor (AIO).      │
//! ├─────────────────────────────────────────────────────────────────────────┤
//! │ Phase 4 – Post-job                                                      │
//! │   Write manifest.json.  For NFS targets, upload M_REPO + C_REPO.       │
//! └─────────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! Key invariant: **M_REPO, C_REPO, and logs are always on the local
//! filesystem during job execution.**  Only D_REPO data files may be written
//! to NFS directly (via the AIO pipeline in phase 3).
//!
//! # Trait hierarchy
//!
//! ```text
//! FileScanner      ← LocalFileScanner  |  NfsFileScanner
//! FileBackup       ← FileBackupExecutor
//! FileRestore      ← FileRestoreExecutor
//! BackupRestoreJob ← FileBackupJob     |  FileRestoreJob
//! ```
//!
//! # Public surface
//!
//! **Traits** (in [`traits`]):
//! - [`traits::FileScanner`] / [`traits::FileBackup`] / [`traits::FileRestore`]
//! - [`traits::BackupRestoreJob`]
//! - [`traits::ScanStats`] / [`traits::TransferStats`] / [`traits::JobResult`]
//!
//! **Implementations**:
//! - [`scanner_impls::LocalFileScanner`] (+ NFS/SMB variants when features enabled)
//! - [`backup_impls::FileBackupExecutor`] (all source/target pairs)
//! - [`restore_impls::FileRestoreExecutor`] (all target types)
//!
//! **Job orchestrators**:
//! - [`backup_job::FileBackupJob`] + [`backup_job::BackupJobConfig`]
//! - [`restore_job::FileRestoreJob`] + [`restore_job::RestoreJobConfig`]
//!
//! **Infrastructure**:
//! - [`DataLocation`] — where the user's data lives (local path or NFS URL).
//! - [`RepoLayout`] / [`TempRepoConfig`] — local staging area description.

pub mod backup_impls;
pub mod backup_job;
pub mod control_files;
pub mod location;
pub(crate) mod postjob;
pub(crate) mod prereq;
pub mod progress;
pub mod repo;
pub mod restore_impls;
pub mod restore_job;
pub mod scan;
pub mod scanner_impls;
pub(crate) mod subtask;
pub mod traits;

pub use progress::TaskEventHook;
pub use traits::{
    BackupRestoreJob, FileBackup, FileRestore, FileScanner, JobResult, ScanStats, TransferStats,
};

// ── Scanner implementations ───────────────────────────────────────────────────
#[cfg(feature = "nfs")]
pub use scanner_impls::NfsFileScanner;
pub use scanner_impls::{LocalFileScanner, ScannerConfig};

// ── Backup implementations ────────────────────────────────────────────────────
pub use backup_impls::{BackupConfig, FileBackupExecutor};

// ── Restore implementations ───────────────────────────────────────────────────
pub use restore_impls::{FileRestoreExecutor, RestoreConfig};

// ── Infrastructure ────────────────────────────────────────────────────────────
pub use location::DataLocation;
pub use repo::{RepoLayout, TempRepoConfig};
pub use scan::{ScanConfig, ScanError, ScanJob};

// ── Job orchestrators (canonical + legacy aliases) ────────────────────────────
pub use backup_job::{BackupJobConfig, BackupJobError, FileBackupJob};
pub use restore_job::{FileRestoreJob, RestoreJobConfig, RestoreJobError};
