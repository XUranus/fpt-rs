//! Core traits for the backup/restore framework.
//!
//! These traits define the uniform interface that lets the job orchestrators
//! (`FileBackupJob`, `FileRestoreJob`) work identically regardless of whether
//! the underlying data lives on a local filesystem or an NFS server.
//!
//! ## Trait hierarchy
//!
//! ```text
//! FileScanner          ← LocalFileScanner | NfsFileScanner | SmbFileScanner
//! FileBackup           ← FileBackupExecutor
//! FileRestore          ← FileRestoreExecutor
//! BackupRestoreJob     ← FileBackupJob | FileRestoreJob
//! ```
//!
//! ## Design principles
//!
//! * **M_REPO, C_REPO, and logs are always local.** Only the data path
//!   (D_REPO) differs between local and NFS implementations.
//! * Traits carry only the behaviour contract; configuration is passed at
//!   construction time through dedicated `*Config` structs.
//! * All trait methods are synchronous from the caller's perspective.  NFS
//!   implementations spin up their own Tokio runtime internally.

pub use crate::core::stats::{JobResult, ScanStats, TransferStats};

// ---------------------------------------------------------------------------
// FileScanner trait
// ---------------------------------------------------------------------------

/// Uniform interface for filesystem scanning (local or NFS).
///
/// Implementors traverse a source, write metadata files (`meta_*.dat`) and
/// control files (`*_*.control.bin`) into the **local** M_REPO
/// and C_REPO directories, then return aggregate statistics.
///
/// ## Implementations
/// * `super::scanner_impls::LocalFileScanner` — local FS via `std::fs`.
/// * `super::scanner_impls::NfsFileScanner` — NFSv3 via `nfs3_client` RPCs.
pub trait FileScanner {
    type Error: std::error::Error + Send + 'static;

    /// Execute the scan and return statistics.
    ///
    /// This call **blocks** until the scan is complete. NFS implementations
    /// manage their own async runtime internally.
    fn scan(&self) -> Result<ScanStats, Self::Error>;
}

// ---------------------------------------------------------------------------
// FileBackup trait
// ---------------------------------------------------------------------------

/// Uniform interface for executing one backup subtask (one control file).
///
/// Reads source data via BIO (local) or NFS READ RPCs (NFS source — future),
/// and writes data to the target via BIO (local target) or NFS WRITE RPCs
/// (NFS target).  Metadata reads/writes always use BIO to the local repo.
///
/// ## Implementations
/// * `super::backup_impls::FileBackupExecutor` — selects BIO or AIO by location.
pub trait FileBackup {
    type Error: std::error::Error + Send + 'static;

    /// Execute the backup subtask and return statistics.
    fn run(&self) -> Result<TransferStats, Self::Error>;
}

// ---------------------------------------------------------------------------
// FileRestore trait
// ---------------------------------------------------------------------------

/// Uniform interface for executing one restore subtask (one control file).
///
/// Reads data from the local D_REPO staging dir and writes to the restore
/// target via BIO (local) or NFS WRITE RPCs (NFS target).
///
/// ## Implementations
/// * `super::restore_impls::FileRestoreExecutor` — selects BIO or AIO by target.
pub trait FileRestore {
    type Error: std::error::Error + Send + 'static;

    /// Execute the restore subtask and return statistics.
    fn run(&self) -> Result<TransferStats, Self::Error>;
}

// ---------------------------------------------------------------------------
// BackupRestoreJob trait
// ---------------------------------------------------------------------------

/// Uniform lifecycle interface for a complete backup or restore job.
///
/// A job drives the four-phase pipeline (prerequisite → scan → subtasks →
/// post-job) in a single blocking call, returning a summary result.
///
/// ## Implementations
/// * [`super::backup_job::FileBackupJob`] — full backup pipeline.
/// * [`super::restore_job::FileRestoreJob`] — full restore pipeline.
pub trait BackupRestoreJob {
    type Error: std::error::Error + Send + 'static;

    /// Run the complete job pipeline and return a summary result.
    ///
    /// This is a blocking call.  Implementations are free to create internal
    /// thread pools or async runtimes as needed.
    fn run(self) -> Result<JobResult, Self::Error>;
}
