//! Runtime backend selection for ProtectServer.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::storage::backend::{PreparedResource, StorageBackend, Usage};
use crate::storage::model::{FsmError, PrepareRequest};

/// Shared, type-erased storage backend used by the service binaries.
pub type ManagedBackend = Arc<dyn StorageBackend>;

impl StorageBackend for ManagedBackend {
    fn prepare(
        &self,
        request: &PrepareRequest,
        copy_id: &str,
        copy_name: &str,
    ) -> Result<PreparedResource, FsmError> {
        (**self).prepare(request, copy_id, copy_name)
    }

    fn attach(&self, resource: &PreparedResource) -> Result<PreparedResource, FsmError> {
        (**self).attach(resource)
    }

    fn release(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        (**self).release(resource)
    }

    fn destroy(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        (**self).destroy(resource)
    }

    fn reconcile(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        (**self).reconcile(resource)
    }

    fn usage(&self, resource: Option<&PreparedResource>) -> Result<Usage, FsmError> {
        (**self).usage(resource)
    }

    fn detach_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        (**self).detach_repo(repo_id)
    }

    fn destroy_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        (**self).destroy_repo(repo_id)
    }

    fn quota_path(&self, repo_id: &str) -> Result<Option<PathBuf>, FsmError> {
        (**self).quota_path(repo_id)
    }

    fn repo_usage(&self, repo_id: &str) -> Result<Option<Usage>, FsmError> {
        (**self).repo_usage(repo_id)
    }

    fn grow_repo(&self, repo_id: &str, additional_bytes: u64) -> Result<(), FsmError> {
        (**self).grow_repo(repo_id, additional_bytes)
    }

    fn reconcile_runtime(&self, active_repos: &HashSet<String>) -> Result<(), FsmError> {
        (**self).reconcile_runtime(active_repos)
    }

    fn shutdown(&self) -> Result<(), FsmError> {
        (**self).shutdown()
    }
}
