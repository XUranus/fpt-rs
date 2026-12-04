//! Plain-directory backend used for tests, development, and server-local repos.
//!
//! This backend does not mount images or create NFS/SMB exports. It is the
//! reference implementation of the FSM lifecycle and runs without privileges.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::storage::backend::{PreparedResource, StorageBackend, Usage};
use crate::storage::model::{DataAccess, FsmError, PrepareRequest, ResourceLimits};

#[derive(Debug, Clone)]
pub struct DirBackend {
    root: PathBuf,
}

impl DirBackend {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, FsmError> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn repo_root(&self, protection_id: &str) -> Result<PathBuf, FsmError> {
        validate_component("protection_id", protection_id)?;
        Ok(self.root.join("repos").join(protection_id))
    }

    pub(crate) fn copy_root(
        &self,
        protection_id: &str,
        copy_name: &str,
    ) -> Result<PathBuf, FsmError> {
        validate_component("copy_name", copy_name)?;
        Ok(self.repo_root(protection_id)?.join(copy_name))
    }

    fn guarded_copy_root(&self, protection_id: &str, copy_name: &str) -> Result<PathBuf, FsmError> {
        let copy_root = self.copy_root(protection_id, copy_name)?;
        let parent = copy_root
            .parent()
            .ok_or_else(|| FsmError::InvalidArgument("copy path has no parent".into()))?;
        let canonical_parent = if parent.exists() {
            parent.canonicalize()?
        } else {
            return Err(FsmError::NotFound(parent.display().to_string()));
        };
        if !canonical_parent.starts_with(&self.root) {
            return Err(FsmError::InvalidArgument(format!(
                "copy path escapes backend root: {}",
                copy_root.display()
            )));
        }
        Ok(copy_root)
    }
}

impl StorageBackend for DirBackend {
    fn prepare(
        &self,
        request: &PrepareRequest,
        copy_id: &str,
        copy_name: &str,
    ) -> Result<PreparedResource, FsmError> {
        validate_component("copy_id", copy_id)?;
        validate_component("format_tag", &request.format_tag)?;
        validate_component("type_tag", &request.type_tag)?;
        let repo_root = self.repo_root(&request.protection_id)?;
        let copy_root = repo_root.join(copy_name);
        if !copy_root.starts_with(&self.root) {
            return Err(FsmError::InvalidArgument(format!(
                "copy path escapes backend root: {}",
                copy_root.display()
            )));
        }

        let mut created = false;
        let result = (|| {
            fs::create_dir_all(&repo_root)?;
            fs::create_dir_all(&copy_root)?;
            created = true;
            fs::create_dir_all(copy_root.join("D_REPO"))?;
            fs::create_dir_all(copy_root.join("M_REPO").join("meta"))?;
            fs::create_dir_all(copy_root.join("C_REPO").join("ctrl"))?;
            fs::create_dir_all(copy_root.join("C_REPO").join("logs"))?;
            fs::create_dir_all(copy_root.join("C_REPO").join("status"))?;
            Ok(PreparedResource {
                repo_id: request.protection_id.clone(),
                copy_id: copy_id.to_string(),
                copy_name: copy_name.to_string(),
                copy_root: copy_root.clone(),
                access: vec![DataAccess::Local {
                    path: copy_root.clone(),
                }],
                limits: ResourceLimits {
                    capacity_bytes: request.capacity_hint,
                    ..ResourceLimits::default()
                },
            })
        })();

        if result.is_err() && created {
            let _ = fs::remove_dir_all(&copy_root);
        }
        result
    }

    fn quota_path(&self, repo_id: &str) -> Result<Option<PathBuf>, FsmError> {
        Ok(Some(self.repo_root(repo_id)?))
    }

    fn detach_repo(&self, _repo_id: &str) -> Result<(), FsmError> {
        Ok(())
    }

    fn destroy_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        let repo_root = self.repo_root(repo_id)?;
        if !repo_root.starts_with(&self.root) {
            return Err(FsmError::InvalidArgument(format!(
                "repo path escapes backend root: {}",
                repo_root.display()
            )));
        }
        if repo_root.exists() {
            fs::remove_dir_all(&repo_root)?;
        }
        Ok(())
    }

    fn release(&self, _resource: &PreparedResource) -> Result<(), FsmError> {
        Ok(())
    }

    fn destroy(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        let copy_root = self.guarded_copy_root(&resource.repo_id, &resource.copy_name)?;
        if copy_root.exists() {
            fs::remove_dir_all(&copy_root)?;
        }
        Ok(())
    }

    fn reconcile(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        let copy_root = self.guarded_copy_root(&resource.repo_id, &resource.copy_name)?;
        if !copy_root.is_dir() {
            return Err(FsmError::Backend(format!(
                "copy directory is missing: {}",
                copy_root.display()
            )));
        }
        Ok(())
    }

    fn usage(&self, resource: Option<&PreparedResource>) -> Result<Usage, FsmError> {
        let path = match resource {
            Some(resource) => resource.copy_root.clone(),
            None => self.root.clone(),
        };
        usage_for(&path)
    }
}

pub(crate) fn validate_component(name: &str, value: &str) -> Result<(), FsmError> {
    if value.is_empty() || value == "." || value == ".." {
        return Err(FsmError::InvalidArgument(format!(
            "invalid {name}: {value:?}"
        )));
    }
    let mut components = Path::new(value).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => {
            return Err(FsmError::InvalidArgument(format!(
                "invalid {name}: {value:?}"
            )))
        }
    }
    if value.contains('/') || value.contains('\\') {
        return Err(FsmError::InvalidArgument(format!(
            "invalid {name}: {value:?}"
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn usage_for(path: &Path) -> Result<Usage, FsmError> {
    use nix::sys::statvfs::statvfs;

    let stat = statvfs(path).map_err(|e| FsmError::Backend(format!("statvfs: {e}")))?;
    let block_size = stat.block_size() as u64;
    if block_size == 0 {
        return Ok(Usage::default());
    }
    let total = stat.blocks() as u64 * block_size;
    let available = stat.blocks_available() as u64 * block_size;
    Ok(Usage {
        total_bytes: total,
        used_bytes: total.saturating_sub(available),
        available_bytes: available,
    })
}

#[cfg(not(unix))]
fn usage_for(_path: &Path) -> Result<Usage, FsmError> {
    Err(FsmError::Backend(
        "usage is not implemented on this platform".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::model::Operation;

    fn request(protection: &str) -> PrepareRequest {
        PrepareRequest {
            job_id: "job-1".into(),
            protection_id: protection.into(),
            operation: Operation::Backup,
            format_tag: "COMMON".into(),
            type_tag: "FULL".into(),
            access: vec![],
            capacity_hint: None,
            read_only: false,
            client: None,
            lease_ttl_secs: None,
            retention_secs: None,
        }
    }

    #[test]
    fn prepare_creates_repo_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = DirBackend::new(tmp.path()).unwrap();
        let resource = backend
            .prepare(&request("prot-1"), "copy-id", "COPY_COMMON_FULL_copy-id")
            .unwrap();
        assert!(resource.copy_root.join("D_REPO").is_dir());
        assert!(resource.copy_root.join("M_REPO/meta").is_dir());
        assert!(resource.copy_root.join("C_REPO/ctrl").is_dir());
        assert!(resource.copy_root.join("C_REPO/logs").is_dir());
        assert!(resource.copy_root.join("C_REPO/status").is_dir());
    }

    #[test]
    fn rejects_path_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = DirBackend::new(tmp.path()).unwrap();
        let err = backend
            .prepare(&request("../escape"), "copy-id", "COPY_COMMON_FULL_copy-id")
            .unwrap_err();
        assert!(matches!(err, FsmError::InvalidArgument(_)));
    }

    #[test]
    fn destroy_is_scoped_to_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = DirBackend::new(tmp.path()).unwrap();
        let resource = backend
            .prepare(&request("prot-1"), "copy-id", "COPY_COMMON_FULL_copy-id")
            .unwrap();
        let keep = resource.copy_root.join("keep.txt");
        fs::write(&keep, b"data").unwrap();
        backend.destroy(&resource).unwrap();
        assert!(!resource.copy_root.exists());
        assert!(resource.copy_root.parent().unwrap().exists());
    }
}
