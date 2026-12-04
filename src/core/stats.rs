//! Statistics types shared across scan, transfer, and job layers.

use std::path::PathBuf;

/// Statistics produced by a completed scan operation.
#[derive(Debug, Clone, Default)]
pub struct ScanStats {
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_size_bytes: u64,
    pub failed_files: u64,
    pub failed_dirs: u64,
}

impl std::fmt::Display for ScanStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = self.total_size_bytes;
        if size == 0 {
            write!(
                f,
                "{} files, {} dirs, {} failed files, {} failed dirs",
                self.total_files, self.total_dirs, self.failed_files, self.failed_dirs
            )
        } else if size < 1024 {
            write!(
                f,
                "{} files, {} dirs, {} bytes, {} failed files, {} failed dirs",
                self.total_files, self.total_dirs, size, self.failed_files, self.failed_dirs
            )
        } else {
            write!(
                f,
                "{} files, {} dirs, {:.2} MB ({} bytes), {} failed files, {} failed dirs",
                self.total_files,
                self.total_dirs,
                size as f64 / (1024.0 * 1024.0),
                size,
                self.failed_files,
                self.failed_dirs,
            )
        }
    }
}

/// Statistics produced by a single backup or restore execution.
#[derive(Debug, Clone, Default)]
pub struct TransferStats {
    pub files_transferred: u64,
    pub bytes_transferred: u64,
    pub dirs_created: u64,
    pub files_failed: u64,
    pub dirs_failed: u64,
}

impl std::fmt::Display for TransferStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} files ({:.2} MB), {} dirs, {} failed files, {} failed dirs",
            self.files_transferred,
            self.bytes_transferred as f64 / (1024.0 * 1024.0),
            self.dirs_created,
            self.files_failed,
            self.dirs_failed,
        )
    }
}

/// Final result of a complete job run (all phases).
#[derive(Debug)]
pub struct JobResult {
    pub copy_uuid: String,
    pub copy_root: PathBuf,
    pub subtasks_ok: usize,
    pub subtasks_failed: usize,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_bytes: u64,
}
