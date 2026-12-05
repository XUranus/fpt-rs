//! Trait for transport-specific restore operations.
//!
//! The restore pipeline needs to perform transport-specific operations
//! (symlink creation, metadata restoration) that differ between local,
//! NFS, and SMB targets.

use std::path::Path;

use crate::scanner::metadata::MetaCommon;

/// Transport-specific operations needed during restore.
///
/// The default implementations are no-ops, so transports only override
/// what they support.
#[allow(async_fn_in_trait)]
pub trait RestoreOps: Send + Sync {
    /// Create a symlink at `link_path` pointing to `target`.
    ///
    /// Only meaningful for local targets; remote targets should no-op.
    fn create_symlink(&self, _link_path: &Path, _target: &str) -> Result<(), String> {
        Ok(())
    }

    /// Restore common metadata (permissions, timestamps, xattrs, ACLs) on a file.
    ///
    /// Only meaningful for local targets; remote targets handle metadata
    /// through their own transport-specific mechanisms.
    fn restore_metadata(&self, _path: &Path, _meta: &MetaCommon) {}
}

/// Restore operations for transports that do not support local-style
/// symlink/metadata restoration. All operations are no-ops.
#[derive(Clone)]
#[allow(dead_code)]
pub struct NoopRestoreOps;

impl RestoreOps for NoopRestoreOps {}

/// Unified restore operations selected from a connected [`BackupTarget`].
#[derive(Clone)]
pub enum AnyRestoreOps {
    Local(crate::backup::local::restore_ops::LocalRestoreOps),
    #[cfg(feature = "nfs")]
    Nfs(crate::nfs::backup::restore_ops::NfsRestoreOps),
    #[cfg(feature = "smb")]
    Smb(crate::smb::backup::restore_ops::SmbRestoreOps),
}

impl AnyRestoreOps {
    pub fn for_target(target: &crate::backup::aio::target::BackupTarget) -> Result<Self, String> {
        match target {
            crate::backup::aio::target::BackupTarget::Local { .. } => Ok(AnyRestoreOps::Local(
                crate::backup::local::restore_ops::LocalRestoreOps,
            )),
            #[cfg(feature = "nfs")]
            crate::backup::aio::target::BackupTarget::Nfs {
                pool,
                dir_cache,
                root_fh,
                ..
            } => Ok(AnyRestoreOps::Nfs(
                crate::nfs::backup::restore_ops::NfsRestoreOps {
                    pool: std::sync::Arc::clone(pool),
                    root_fh: root_fh.clone(),
                    dir_cache: dir_cache.clone(),
                },
            )),
            #[cfg(feature = "smb")]
            crate::backup::aio::target::BackupTarget::Smb { location, pool, .. } => Ok(
                AnyRestoreOps::Smb(crate::smb::backup::restore_ops::SmbRestoreOps {
                    location: location.clone(),
                    pool: std::sync::Arc::clone(pool),
                }),
            ),
        }
    }
}

impl RestoreOps for AnyRestoreOps {
    fn create_symlink(&self, link_path: &Path, target: &str) -> Result<(), String> {
        match self {
            AnyRestoreOps::Local(ops) => ops.create_symlink(link_path, target),
            #[cfg(feature = "nfs")]
            AnyRestoreOps::Nfs(ops) => ops.create_symlink(link_path, target),
            #[cfg(feature = "smb")]
            AnyRestoreOps::Smb(ops) => ops.create_symlink(link_path, target),
        }
    }

    fn restore_metadata(&self, path: &Path, meta: &MetaCommon) {
        match self {
            AnyRestoreOps::Local(ops) => ops.restore_metadata(path, meta),
            #[cfg(feature = "nfs")]
            AnyRestoreOps::Nfs(ops) => ops.restore_metadata(path, meta),
            #[cfg(feature = "smb")]
            AnyRestoreOps::Smb(ops) => ops.restore_metadata(path, meta),
        }
    }
}
