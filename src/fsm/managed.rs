//! Runtime backend selection for ProtectServer.

use std::path::PathBuf;

use crate::fsm::backend::{PreparedResource, StorageBackend, Usage};
use crate::fsm::dir::DirBackend;
use crate::fsm::model::{FsmError, PrepareRequest};
use crate::fsm::nfs::NfsExportBackend;
use crate::fsm::qcow2::Qcow2Backend;
use crate::fsm::smb::SmbShareBackend;

#[derive(Clone)]
pub enum ManagedBackend {
    Dir(DirBackend),
    Nfs(NfsExportBackend),
    Smb(SmbShareBackend),
    Qcow2(Qcow2Backend),
}

impl StorageBackend for ManagedBackend {
    fn prepare(
        &self,
        request: &PrepareRequest,
        copy_id: &str,
        copy_name: &str,
    ) -> Result<PreparedResource, FsmError> {
        match self {
            Self::Dir(backend) => backend.prepare(request, copy_id, copy_name),
            Self::Nfs(backend) => backend.prepare(request, copy_id, copy_name),
            Self::Smb(backend) => backend.prepare(request, copy_id, copy_name),
            Self::Qcow2(backend) => backend.prepare(request, copy_id, copy_name),
        }
    }

    fn attach(&self, resource: &PreparedResource) -> Result<PreparedResource, FsmError> {
        match self {
            Self::Dir(backend) => backend.attach(resource),
            Self::Nfs(backend) => backend.attach(resource),
            Self::Smb(backend) => backend.attach(resource),
            Self::Qcow2(backend) => backend.attach(resource),
        }
    }

    fn release(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.release(resource),
            Self::Nfs(backend) => backend.release(resource),
            Self::Smb(backend) => backend.release(resource),
            Self::Qcow2(backend) => backend.release(resource),
        }
    }

    fn destroy(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.destroy(resource),
            Self::Nfs(backend) => backend.destroy(resource),
            Self::Smb(backend) => backend.destroy(resource),
            Self::Qcow2(backend) => backend.destroy(resource),
        }
    }

    fn reconcile(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.reconcile(resource),
            Self::Nfs(backend) => backend.reconcile(resource),
            Self::Smb(backend) => backend.reconcile(resource),
            Self::Qcow2(backend) => backend.reconcile(resource),
        }
    }

    fn usage(&self, resource: Option<&PreparedResource>) -> Result<Usage, FsmError> {
        match self {
            Self::Dir(backend) => backend.usage(resource),
            Self::Nfs(backend) => backend.usage(resource),
            Self::Smb(backend) => backend.usage(resource),
            Self::Qcow2(backend) => backend.usage(resource),
        }
    }

    fn detach_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.detach_repo(repo_id),
            Self::Nfs(backend) => backend.detach_repo(repo_id),
            Self::Smb(backend) => backend.detach_repo(repo_id),
            Self::Qcow2(backend) => backend.detach_repo(repo_id),
        }
    }

    fn destroy_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.destroy_repo(repo_id),
            Self::Nfs(backend) => backend.destroy_repo(repo_id),
            Self::Smb(backend) => backend.destroy_repo(repo_id),
            Self::Qcow2(backend) => backend.destroy_repo(repo_id),
        }
    }

    fn quota_path(&self, repo_id: &str) -> Result<Option<PathBuf>, FsmError> {
        match self {
            Self::Dir(backend) => backend.quota_path(repo_id),
            Self::Nfs(backend) => backend.quota_path(repo_id),
            Self::Smb(backend) => backend.quota_path(repo_id),
            Self::Qcow2(backend) => backend.quota_path(repo_id),
        }
    }

    fn repo_usage(&self, repo_id: &str) -> Result<Option<Usage>, FsmError> {
        match self {
            Self::Dir(backend) => backend.repo_usage(repo_id),
            Self::Nfs(backend) => backend.repo_usage(repo_id),
            Self::Smb(backend) => backend.repo_usage(repo_id),
            Self::Qcow2(backend) => backend.repo_usage(repo_id),
        }
    }

    fn grow_repo(&self, repo_id: &str, additional_bytes: u64) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.grow_repo(repo_id, additional_bytes),
            Self::Nfs(backend) => backend.grow_repo(repo_id, additional_bytes),
            Self::Smb(backend) => backend.grow_repo(repo_id, additional_bytes),
            Self::Qcow2(backend) => backend.grow_repo(repo_id, additional_bytes),
        }
    }

    fn reconcile_runtime(
        &self,
        active_repos: &std::collections::HashSet<String>,
    ) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.reconcile_runtime(active_repos),
            Self::Nfs(backend) => backend.reconcile_runtime(active_repos),
            Self::Smb(backend) => backend.reconcile_runtime(active_repos),
            Self::Qcow2(backend) => backend.reconcile_runtime(active_repos),
        }
    }

    fn shutdown(&self) -> Result<(), FsmError> {
        match self {
            Self::Dir(backend) => backend.shutdown(),
            Self::Nfs(backend) => backend.shutdown(),
            Self::Smb(backend) => backend.shutdown(),
            Self::Qcow2(backend) => backend.shutdown(),
        }
    }
}
