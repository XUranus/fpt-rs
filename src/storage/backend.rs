//! Storage backend abstraction.

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::storage::model::{DataAccess, FsmError, PrepareRequest, ResourceLimits};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedResource {
    pub repo_id: String,
    pub copy_id: String,
    pub copy_name: String,
    pub copy_root: PathBuf,
    pub access: Vec<DataAccess>,
    pub limits: ResourceLimits,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Usage {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
}

/// Backend boundary for filesystem/volume lifecycle.
///
/// Implementations may manage plain directories, loop-mounted raw images, or
/// qemu-nbd backed qcow2/vmdk/vhdx volumes. The manager only relies on this
/// trait and never manipulates mounts/devices itself.
pub trait StorageBackend: Send + Sync {
    /// Allocate the storage for a new copy and return its access endpoints.
    ///
    /// `copy_id`/`copy_name` are allocated by the manager; the backend must
    /// validate that they stay under its repository root.
    fn prepare(
        &self,
        request: &PrepareRequest,
        copy_id: &str,
        copy_name: &str,
    ) -> Result<PreparedResource, FsmError>;

    /// Re-attach/expose an existing copy for read-only restore and return
    /// copy-specific access endpoints. The default is a no-op for local
    /// directory backends.
    fn attach(&self, resource: &PreparedResource) -> Result<PreparedResource, FsmError> {
        Ok(resource.clone())
    }

    /// Release runtime resources (exports, mounts, leases) without deleting the
    /// copy. Used when a job completes but the copy is still retained.
    fn release(&self, resource: &PreparedResource) -> Result<(), FsmError>;

    /// Delete the copy's data. Only called after retention/resume decisions
    /// have been made by the caller.
    fn destroy(&self, resource: &PreparedResource) -> Result<(), FsmError>;

    /// Validate that a persisted resource still exists. Called during startup
    /// reconciliation after a server restart.
    fn reconcile(&self, _resource: &PreparedResource) -> Result<(), FsmError> {
        Ok(())
    }

    /// Report capacity for the backend or a specific copy.
    fn usage(&self, resource: Option<&PreparedResource>) -> Result<Usage, FsmError>;

    /// Detach a repository's runtime resources (mount/export/share) without
    /// deleting data. The caller must ensure no active leases use the repo.
    fn detach_repo(&self, _repo_id: &str) -> Result<(), FsmError> {
        Ok(())
    }

    /// Destroy a repository and all its copies. The caller must ensure no
    /// active leases use the repo.
    fn destroy_repo(&self, _repo_id: &str) -> Result<(), FsmError> {
        Ok(())
    }

    /// Local path whose XFS project quota should be set for this repository.
    fn quota_path(&self, _repo_id: &str) -> Result<Option<PathBuf>, FsmError> {
        Ok(None)
    }

    /// Report filesystem usage for a repository, when the backend can expose it.
    fn repo_usage(&self, _repo_id: &str) -> Result<Option<Usage>, FsmError> {
        Ok(None)
    }

    /// Grow a repository by `additional_bytes`. Only image backends support
    /// this; directory backends return `Unsupported`.
    fn grow_repo(&self, repo_id: &str, additional_bytes: u64) -> Result<(), FsmError> {
        let _ = (repo_id, additional_bytes);
        Err(FsmError::Unsupported("grow_repo".to_string()))
    }

    /// Reconcile process-wide runtime resources after a restart.
    ///
    /// `active_repos` contains repository IDs that still have live/orphaned
    /// leases. Implementations may unmount/disconnect stale resources and
    /// rebuild export/share state for active repositories.
    fn reconcile_runtime(&self, _active_repos: &HashSet<String>) -> Result<(), FsmError> {
        Ok(())
    }

    /// Release process-wide resources such as mounts and NBD connections.
    /// Persistent data and exports managed externally are left untouched.
    fn shutdown(&self) -> Result<(), FsmError> {
        Ok(())
    }
}
