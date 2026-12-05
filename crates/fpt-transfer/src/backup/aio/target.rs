//! Backup target transport abstraction.
//!
//! `BackupTarget` is the unified target endpoint for every backup direction.
//! It implements [`TargetWriter`] and dispatches post-copy phases to the
//! selected transport.

#![allow(dead_code)]

use std::path::PathBuf;
#[cfg(any(feature = "nfs", feature = "smb"))]
use std::sync::Arc;

use futures_util::future::BoxFuture;

use crate::backup::aio::transport::{CopyBlock, LocalBioTarget, LocalTarget, TargetWriter};
use crate::core::io_mode::IoMode;
use crate::core::phase::PhaseFlags;
use crate::failure::{FailureRecorder, RetryPolicy};

/// A connected backup target, ready to receive data.
#[derive(Clone)]
pub enum BackupTarget {
    /// Local filesystem target.
    Local { target_dir_base: PathBuf, bio: bool },
    /// NFS target (connected pool + directory cache).
    #[cfg(feature = "nfs")]
    Nfs {
        pool: Arc<crate::nfs::connection::NfsConnectionPool>,
        dir_cache: crate::nfs::backup::writer::DirHandleCache,
        root_fh: nfs3_client::nfs3_types::nfs3::nfs_fh3,
        write_chunk: u32,
        buffer_size: usize,
    },
    /// SMB target (connected pool + location).
    #[cfg(feature = "smb")]
    Smb {
        location: crate::smb::SmbLocation,
        pool: Arc<crate::smb::SmbClientPool>,
        dir_cache: crate::smb::DirCache,
        buffer_size: usize,
    },
}

impl BackupTarget {
    /// Connect to the target from a [`crate::core::location::DataLocation`].
    pub async fn connect(
        target: &crate::core::location::DataLocation,
        #[cfg(feature = "smb")] smb_connection_count: usize,
        buffer_size: usize,
        io_mode: IoMode,
    ) -> Result<Self, String> {
        use crate::core::location::DataLocation;
        let buffer_size = crate::backup::aio::transport::clamp_copy_buffer_size(buffer_size);
        let _ = buffer_size;
        match target {
            DataLocation::Local(p) => Ok(BackupTarget::Local {
                target_dir_base: p.clone(),
                bio: io_mode == IoMode::Bio,
            }),
            #[cfg(feature = "nfs")]
            DataLocation::Nfs(loc) => {
                let pool = crate::nfs::connection::NfsConnectionPool::new(loc)
                    .await
                    .map_err(|e| format!("NFS target connect failed: {e}"))?;
                Ok(BackupTarget::Nfs {
                    root_fh: pool.root_fh(),
                    write_chunk: pool.server_wtmax,
                    dir_cache: crate::nfs::backup::writer::new_dir_handle_cache(),
                    pool,
                    buffer_size,
                })
            }
            #[cfg(feature = "smb")]
            DataLocation::Smb(loc) => {
                let pool = crate::smb::SmbClientPool::connect(loc, smb_connection_count.max(1))
                    .await
                    .map_err(|e| format!("SMB target connect failed: {e}"))?;
                Ok(BackupTarget::Smb {
                    location: loc.clone(),
                    pool,
                    dir_cache: crate::smb::new_dir_cache(),
                    buffer_size,
                })
            }
        }
    }

    /// Maximum useful concurrent file tasks for this target.
    #[cfg(feature = "smb")]
    pub fn concurrency_limit(&self, smb_copy_task_count: usize) -> usize {
        match self {
            BackupTarget::Smb { pool, .. } => {
                crate::smb::backup::smb_copy_task_limit(pool.size(), smb_copy_task_count)
            }
            #[cfg(feature = "nfs")]
            BackupTarget::Nfs { .. } => 16,
            BackupTarget::Local { .. } => usize::MAX,
        }
    }

    #[cfg(not(feature = "smb"))]
    pub fn concurrency_limit(&self, _smb_copy_task_count: usize) -> usize {
        match self {
            #[cfg(feature = "nfs")]
            BackupTarget::Nfs { .. } => 16,
            BackupTarget::Local { .. } => usize::MAX,
        }
    }

    /// Run post-copy phases (hardlink, delete, mtime) for this target.
    ///
    /// Uses the [`PostCopyPhases`] trait to dispatch to the correct
    /// transport-specific phase runner.
    #[allow(unused_variables)]
    pub async fn run_post_copy_phases(
        &self,
        ctrl_dir: &PathBuf,
        source_dir_base: &PathBuf,
        target_prefix: &str,
        phase_flags: PhaseFlags,
        retry_policy: RetryPolicy,
        failure_recorder: Option<&FailureRecorder>,
    ) {
        use crate::backup::aio::phases_trait::PostCopyPhases;

        match self {
            BackupTarget::Local { .. } => {
                let phases = crate::backup::local::phases_impl::LocalPostCopyPhases;
                phases
                    .run_all_phases(
                        ctrl_dir,
                        source_dir_base,
                        target_prefix,
                        phase_flags,
                        retry_policy,
                        failure_recorder,
                    )
                    .await;
            }
            #[cfg(feature = "nfs")]
            BackupTarget::Nfs { pool, .. } => {
                let file_cache = crate::nfs::backup::reader::new_file_handle_cache();
                let dir_cache = crate::nfs::backup::writer::new_dir_handle_cache();
                let phases = crate::nfs::backup::phases_impl::NfsPostCopyPhases {
                    pool: Arc::clone(pool),
                    file_cache,
                    dir_cache,
                };
                phases
                    .run_all_phases(
                        ctrl_dir,
                        source_dir_base,
                        target_prefix,
                        phase_flags,
                        retry_policy,
                        failure_recorder,
                    )
                    .await;
            }
            #[cfg(feature = "smb")]
            BackupTarget::Smb { location, .. } => {
                let phases = crate::smb::backup::phases_impl::SmbPostCopyPhases { location };
                phases
                    .run_all_phases(
                        ctrl_dir,
                        source_dir_base,
                        target_prefix,
                        phase_flags,
                        retry_policy,
                        failure_recorder,
                    )
                    .await;
            }
        }
    }

    /// Returns true if this is a local target.
    pub fn is_local(&self) -> bool {
        matches!(self, BackupTarget::Local { .. })
    }
}

impl TargetWriter for BackupTarget {
    fn create_dir(&self, path: PathBuf) -> BoxFuture<'static, Result<(), String>> {
        match self {
            BackupTarget::Local {
                target_dir_base,
                bio,
            } => {
                if *bio {
                    LocalBioTarget {
                        base: target_dir_base.clone(),
                    }
                    .create_dir(path)
                } else {
                    LocalTarget {
                        base: target_dir_base.clone(),
                    }
                    .create_dir(path)
                }
            }
            #[cfg(feature = "nfs")]
            BackupTarget::Nfs {
                pool,
                dir_cache,
                root_fh,
                write_chunk,
                buffer_size,
            } => crate::nfs::backup::transport::NfsTarget {
                pool: Arc::clone(pool),
                dir_cache: dir_cache.clone(),
                root_fh: root_fh.clone(),
                write_chunk: *write_chunk,
                buffer_size: *buffer_size,
            }
            .create_dir(path),
            #[cfg(feature = "smb")]
            BackupTarget::Smb {
                location,
                pool,
                dir_cache,
                buffer_size,
            } => crate::smb::backup::transport::SmbTarget {
                location: location.clone(),
                pool: Arc::clone(pool),
                dir_cache: dir_cache.clone(),
                buffer_size: *buffer_size,
            }
            .create_dir(path),
        }
    }

    fn write_block(
        &self,
        block: CopyBlock,
    ) -> BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        match self {
            BackupTarget::Local {
                target_dir_base,
                bio,
            } => {
                if *bio {
                    LocalBioTarget {
                        base: target_dir_base.clone(),
                    }
                    .write_block(block)
                } else {
                    LocalTarget {
                        base: target_dir_base.clone(),
                    }
                    .write_block(block)
                }
            }
            #[cfg(feature = "nfs")]
            BackupTarget::Nfs {
                pool,
                dir_cache,
                root_fh,
                write_chunk,
                buffer_size,
            } => crate::nfs::backup::transport::NfsTarget {
                pool: Arc::clone(pool),
                dir_cache: dir_cache.clone(),
                root_fh: root_fh.clone(),
                write_chunk: *write_chunk,
                buffer_size: *buffer_size,
            }
            .write_block(block),
            #[cfg(feature = "smb")]
            BackupTarget::Smb {
                location,
                pool,
                dir_cache,
                buffer_size,
            } => crate::smb::backup::transport::SmbTarget {
                location: location.clone(),
                pool: Arc::clone(pool),
                dir_cache: dir_cache.clone(),
                buffer_size: *buffer_size,
            }
            .write_block(block),
        }
    }

    fn finish(&self) -> BoxFuture<'static, Result<(), String>> {
        match self {
            BackupTarget::Local { .. } => Box::pin(async { Ok(()) }),
            #[cfg(feature = "nfs")]
            BackupTarget::Nfs { .. } => Box::pin(async { Ok(()) }),
            #[cfg(feature = "smb")]
            BackupTarget::Smb { pool, .. } => {
                let pool = Arc::clone(pool);
                Box::pin(async move { pool.close().await })
            }
        }
    }
}
