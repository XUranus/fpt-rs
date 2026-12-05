//! Backup source transport abstraction.
//!
//! `BackupSource` is the unified source endpoint for every backup direction.
//! Transport-specific readers implement [`SourceReader`] and the enum forwards
//! to the selected implementation.

#![allow(dead_code)]

use std::path::PathBuf;
#[cfg(any(feature = "nfs", feature = "smb"))]
use std::sync::Arc;

use futures_util::future::BoxFuture;

use crate::backup::aio::transport::{CopyBlock, LocalBioSource, LocalSource, SourceReader};
use crate::core::io_mode::IoMode;

/// A connected backup source, ready to produce data.
#[derive(Clone)]
pub enum BackupSource {
    /// Local filesystem source.
    Local {
        source_dir_base: PathBuf,
        buffer_size: usize,
        bio: bool,
    },
    /// NFS source (connected pool + file handle cache).
    #[cfg(feature = "nfs")]
    Nfs {
        pool: Arc<crate::nfs::connection::NfsConnectionPool>,
        dir_cache: crate::nfs::backup::reader::FileHandleCache,
        root_fh: nfs3_client::nfs3_types::nfs3::nfs_fh3,
        read_chunk: u32,
        buffer_size: usize,
    },
    /// SMB source (connected pool + location).
    #[cfg(feature = "smb")]
    Smb {
        location: crate::smb::SmbLocation,
        pool: Arc<crate::smb::SmbClientPool>,
        buffer_size: usize,
        file_cache: crate::smb::backup::transport::SmbFileCache,
    },
}

impl BackupSource {
    /// Connect to the source from a [`crate::core::location::DataLocation`].
    pub async fn connect(
        source: &crate::core::location::DataLocation,
        #[cfg(feature = "smb")] smb_connection_count: usize,
        buffer_size: usize,
        io_mode: IoMode,
    ) -> Result<Self, String> {
        use crate::core::location::DataLocation;
        let buffer_size = crate::backup::aio::transport::clamp_copy_buffer_size(buffer_size);
        match source {
            DataLocation::Local(p) => Ok(BackupSource::Local {
                source_dir_base: p.clone(),
                buffer_size,
                bio: io_mode == IoMode::Bio,
            }),
            #[cfg(feature = "nfs")]
            DataLocation::Nfs(loc) => {
                let pool = crate::nfs::connection::NfsConnectionPool::new(loc)
                    .await
                    .map_err(|e| format!("NFS source connect failed: {e}"))?;
                Ok(BackupSource::Nfs {
                    root_fh: pool.root_fh(),
                    read_chunk: pool.server_rtmax,
                    dir_cache: crate::nfs::backup::reader::new_file_handle_cache(),
                    pool,
                    buffer_size,
                })
            }
            #[cfg(feature = "smb")]
            DataLocation::Smb(loc) => {
                let pool = crate::smb::SmbClientPool::connect(loc, smb_connection_count.max(1))
                    .await
                    .map_err(|e| format!("SMB source connect failed: {e}"))?;
                Ok(BackupSource::Smb {
                    location: loc.clone(),
                    pool,
                    buffer_size,
                    file_cache: crate::smb::backup::transport::new_file_cache(),
                })
            }
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, BackupSource::Local { .. })
    }

    #[allow(unreachable_patterns)]
    pub fn source_dir_base(&self) -> Option<&PathBuf> {
        match self {
            BackupSource::Local {
                source_dir_base, ..
            } => Some(source_dir_base),
            _ => None,
        }
    }

    /// Maximum useful concurrent file tasks for this source.
    #[cfg(feature = "smb")]
    pub fn concurrency_limit(&self, smb_copy_task_count: usize) -> usize {
        match self {
            BackupSource::Smb { pool, .. } => {
                crate::smb::backup::smb_copy_task_limit(pool.size(), smb_copy_task_count)
            }
            #[cfg(feature = "nfs")]
            BackupSource::Nfs { .. } => 16,
            BackupSource::Local { .. } => usize::MAX,
        }
    }

    #[cfg(not(feature = "smb"))]
    pub fn concurrency_limit(&self, _smb_copy_task_count: usize) -> usize {
        match self {
            #[cfg(feature = "nfs")]
            BackupSource::Nfs { .. } => 16,
            BackupSource::Local { .. } => usize::MAX,
        }
    }
}

impl SourceReader for BackupSource {
    fn read_block(
        &self,
        block: CopyBlock,
    ) -> BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        match self {
            BackupSource::Local {
                buffer_size, bio, ..
            } => {
                if *bio {
                    LocalBioSource {
                        buffer_size: *buffer_size,
                    }
                    .read_block(block)
                } else {
                    LocalSource {
                        buffer_size: *buffer_size,
                    }
                    .read_block(block)
                }
            }
            #[cfg(feature = "nfs")]
            BackupSource::Nfs {
                pool,
                dir_cache,
                root_fh,
                read_chunk,
                buffer_size,
            } => crate::nfs::backup::transport::NfsSource {
                pool: Arc::clone(pool),
                dir_cache: dir_cache.clone(),
                root_fh: root_fh.clone(),
                read_chunk: *read_chunk,
                buffer_size: *buffer_size,
            }
            .read_block(block),
            #[cfg(feature = "smb")]
            BackupSource::Smb {
                location,
                pool,
                buffer_size,
                file_cache,
            } => crate::smb::backup::transport::SmbSource {
                location: location.clone(),
                pool: Arc::clone(pool),
                buffer_size: *buffer_size,
                file_cache: file_cache.clone(),
            }
            .read_block(block),
        }
    }

    fn finish(&self) -> BoxFuture<'static, Result<(), String>> {
        match self {
            BackupSource::Local { .. } => Box::pin(async { Ok(()) }),
            #[cfg(feature = "nfs")]
            BackupSource::Nfs { .. } => Box::pin(async { Ok(()) }),
            #[cfg(feature = "smb")]
            BackupSource::Smb { pool, .. } => {
                let pool = Arc::clone(pool);
                Box::pin(async move { pool.close().await })
            }
        }
    }
}
