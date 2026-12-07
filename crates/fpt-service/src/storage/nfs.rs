//! Directory-backed repository with managed NFSv3 export.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::storage::backend::{PreparedResource, StorageBackend, Usage};
use crate::storage::command::{CommandRunner, SystemCommandRunner};
use crate::storage::dir::DirBackend;
use crate::storage::model::{DataAccess, FsmError, PrepareRequest};

#[derive(Debug, Clone)]
pub struct NfsExportConfig {
    pub host: String,
    pub clients: String,
    pub options: String,
    pub exports_file: PathBuf,
    pub manage_exports: bool,
}

impl NfsExportConfig {
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            clients: "*".to_string(),
            options: "rw,sync,no_subtree_check,insecure,root_squash".to_string(),
            exports_file: PathBuf::from("/etc/exports.d/fpt-managed.exports"),
            manage_exports: true,
        }
    }
}

/// Multi-volume NFS export set used by the image backend.
#[derive(Clone)]
pub struct NfsExportSet {
    config: NfsExportConfig,
    runner: Arc<dyn CommandRunner>,
    entries: Arc<Mutex<BTreeMap<String, String>>>,
}

impl NfsExportSet {
    pub fn new(config: NfsExportConfig) -> Result<Self, FsmError> {
        Self::with_runner(config, Arc::new(SystemCommandRunner))
    }

    pub fn with_runner(
        config: NfsExportConfig,
        runner: Arc<dyn CommandRunner>,
    ) -> Result<Self, FsmError> {
        validate_line("host", &config.host)?;
        validate_line("clients", &config.clients)?;
        validate_line("options", &config.options)?;
        Ok(Self {
            config,
            runner,
            entries: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    pub fn host(&self) -> &str {
        &self.config.host
    }

    pub fn ensure(&self, id: &str, path: &Path) -> Result<(), FsmError> {
        validate_line("export id", id)?;
        let path = path.to_string_lossy().into_owned();
        validate_line("export path", &path)?;
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entries.get(id).is_some_and(|existing| existing == &path) {
            return Ok(());
        }
        entries.insert(id.to_string(), path);
        if let Err(err) = self.flush(&entries) {
            entries.remove(id);
            return Err(err);
        }
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<(), FsmError> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entries.remove(id).is_some() {
            self.flush(&entries)?;
        }
        Ok(())
    }

    pub fn clear(&self) -> Result<(), FsmError> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entries.is_empty() {
            return Ok(());
        }
        entries.clear();
        self.flush(&entries)
    }

    fn flush(&self, entries: &BTreeMap<String, String>) -> Result<(), FsmError> {
        if !self.config.manage_exports {
            return Ok(());
        }
        if let Some(parent) = self.config.exports_file.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut content = String::new();
        for path in entries.values() {
            content.push_str(&format!(
                "{} {}({})\n",
                path, self.config.clients, self.config.options
            ));
        }
        write_atomic(&self.config.exports_file, content.as_bytes())?;
        self.runner.run("exportfs", &["-ra".to_string()])
    }
}

pub struct NfsExportBackend {
    inner: DirBackend,
    config: NfsExportConfig,
    runner: Arc<dyn CommandRunner>,
    exported: Arc<Mutex<bool>>,
}

impl Clone for NfsExportBackend {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            config: self.config.clone(),
            runner: Arc::clone(&self.runner),
            exported: Arc::clone(&self.exported),
        }
    }
}

impl NfsExportBackend {
    pub fn new(root: impl Into<PathBuf>, config: NfsExportConfig) -> Result<Self, FsmError> {
        Self::with_runner(root, config, Arc::new(SystemCommandRunner))
    }

    pub fn with_runner(
        root: impl Into<PathBuf>,
        config: NfsExportConfig,
        runner: Arc<dyn CommandRunner>,
    ) -> Result<Self, FsmError> {
        validate_line("host", &config.host)?;
        validate_line("clients", &config.clients)?;
        validate_line("options", &config.options)?;
        let inner = DirBackend::new(root)?;
        Ok(Self {
            inner,
            config,
            runner,
            exported: Arc::new(Mutex::new(false)),
        })
    }

    pub fn root(&self) -> &Path {
        self.inner.root()
    }

    fn export_root(&self) -> PathBuf {
        self.inner.root().join("repos")
    }

    fn ensure_export(&self) -> Result<(), FsmError> {
        if !self.config.manage_exports {
            return Ok(());
        }
        let mut exported = self
            .exported
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *exported {
            return Ok(());
        }
        if let Some(parent) = self.config.exports_file.parent() {
            fs::create_dir_all(parent)?;
        }
        let line = format!(
            "{} {}({})\n",
            self.export_root().display(),
            self.config.clients,
            self.config.options
        );
        write_atomic(&self.config.exports_file, line.as_bytes())?;
        self.runner.run("exportfs", &["-ra".to_string()])?;
        *exported = true;
        Ok(())
    }
}

impl StorageBackend for NfsExportBackend {
    fn prepare(
        &self,
        request: &PrepareRequest,
        copy_id: &str,
        copy_name: &str,
    ) -> Result<PreparedResource, FsmError> {
        validate_line("protection_id", &request.protection_id)?;
        let resource = self.inner.prepare(request, copy_id, copy_name)?;
        if let Err(err) = self.ensure_export() {
            let _ = self.inner.destroy(&resource);
            return Err(err);
        }
        Ok(PreparedResource {
            access: vec![DataAccess::Nfs {
                host: self.config.host.clone(),
                export: self.export_root().to_string_lossy().into_owned(),
                sub_path: request.protection_id.clone(),
                version: 3,
            }],
            ..resource
        })
    }

    fn attach(&self, resource: &PreparedResource) -> Result<PreparedResource, FsmError> {
        self.ensure_export()?;
        let mut attached = resource.clone();
        attached.access = vec![DataAccess::Nfs {
            host: self.config.host.clone(),
            export: self.export_root().to_string_lossy().into_owned(),
            sub_path: format!("{}/{}", resource.repo_id, resource.copy_name),
            version: 3,
        }];
        Ok(attached)
    }

    fn quota_path(&self, repo_id: &str) -> Result<Option<PathBuf>, FsmError> {
        self.inner.quota_path(repo_id)
    }

    fn detach_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        self.inner.detach_repo(repo_id)
    }

    fn destroy_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        self.inner.destroy_repo(repo_id)
    }

    fn release(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        self.inner.release(resource)
    }

    fn destroy(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        self.inner.destroy(resource)
    }

    fn reconcile(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        self.ensure_export()?;
        self.inner.reconcile(resource)
    }

    fn usage(&self, resource: Option<&PreparedResource>) -> Result<Usage, FsmError> {
        self.inner.usage(resource)
    }
}

pub(crate) fn validate_line(name: &str, value: &str) -> Result<(), FsmError> {
    if value.is_empty() || value.contains(['\n', '\r', '\0']) {
        return Err(FsmError::InvalidArgument(format!(
            "invalid {name}: {value:?}"
        )));
    }
    Ok(())
}

pub(crate) fn write_atomic(path: &Path, content: &[u8]) -> Result<(), FsmError> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "fsm-config".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl CommandRunner for RecordingRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<(), FsmError> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), args.to_vec()));
            Ok(())
        }
    }

    fn request(protection: &str) -> PrepareRequest {
        PrepareRequest {
            job_id: "job-1".into(),
            protection_id: protection.into(),
            operation: crate::storage::model::Operation::Backup,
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
    fn prepares_export_and_returns_nfs_access() {
        let tmp = tempfile::tempdir().unwrap();
        let runner = Arc::new(RecordingRunner::default());
        let config = NfsExportConfig {
            host: "10.0.0.1".into(),
            clients: "10.0.0.0/24".into(),
            options: "rw,sync".into(),
            exports_file: tmp.path().join("fpt.exports"),
            manage_exports: true,
        };
        let backend = NfsExportBackend::with_runner(tmp.path(), config, runner.clone()).unwrap();
        let resource = backend
            .prepare(&request("prot-1"), "copy-id", "COPY_COMMON_FULL_copy-id")
            .unwrap();
        match &resource.access[0] {
            DataAccess::Nfs {
                host,
                export,
                sub_path,
                version,
            } => {
                assert_eq!(host, "10.0.0.1");
                assert_eq!(sub_path, "prot-1");
                assert_eq!(*version, 3);
                assert!(export.ends_with("/repos"));
            }
            other => panic!("unexpected access: {other:?}"),
        }
        let config = fs::read_to_string(tmp.path().join("fpt.exports")).unwrap();
        assert!(config.contains("10.0.0.0/24(rw,sync)"), "{config}");
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "exportfs");
        assert_eq!(calls[0].1, vec!["-ra"]);
    }

    #[test]
    fn rejects_newline_injection() {
        let tmp = tempfile::tempdir().unwrap();
        let config = NfsExportConfig {
            host: "host\nbad".into(),
            ..NfsExportConfig::new("unused")
        };
        assert!(NfsExportBackend::new(tmp.path(), config).is_err());
    }
}
