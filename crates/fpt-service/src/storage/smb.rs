//! Directory-backed repository with a managed Samba share.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::storage::backend::{PreparedResource, StorageBackend, Usage};
use crate::storage::command::{CommandRunner, SystemCommandRunner};
use crate::storage::dir::DirBackend;
use crate::storage::model::{DataAccess, FsmError, PrepareRequest};
use crate::storage::nfs::validate_line;

#[derive(Debug, Clone)]
pub struct SmbShareConfig {
    pub host: String,
    pub share: String,
    pub username: Option<String>,
    /// Optional Samba `force user` for share writes.
    pub force_user: Option<String>,
    /// Secret reference resolved by ProtectServer: `env:NAME`, `file:PATH`, or a
    /// literal value. It is never expected to be a raw password in logs.
    pub password_ref: String,
    pub manage_share: bool,
}

impl SmbShareConfig {
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            share: "fpt".to_string(),
            username: None,
            force_user: None,
            password_ref: "env:FPT_SMB_PASSWORD".to_string(),
            manage_share: true,
        }
    }
}


/// Multi-volume Samba share set used by the image backend.
#[derive(Clone)]
pub struct SmbShareSet {
    config: SmbShareConfig,
    runner: Arc<dyn CommandRunner>,
    entries: Arc<Mutex<BTreeMap<String, (String, String)>>>,
}

impl SmbShareSet {
    pub fn new(config: SmbShareConfig) -> Result<Self, FsmError> {
        Self::with_runner(config, Arc::new(SystemCommandRunner))
    }

    pub fn with_runner(
        config: SmbShareConfig,
        runner: Arc<dyn CommandRunner>,
    ) -> Result<Self, FsmError> {
        validate_line("host", &config.host)?;
        validate_line("share", &config.share)?;
        Ok(Self {
            config,
            runner,
            entries: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    pub fn ensure(&self, id: &str, path: &Path) -> Result<String, FsmError> {
        validate_line("share id", id)?;
        let path = path.to_string_lossy().into_owned();
        validate_line("share path", &path)?;
        let share = format!("{}-{}", self.config.share, id);
        validate_line("share name", &share)?;
        if share.contains(['/', '\\']) {
            return Err(FsmError::InvalidArgument(format!(
                "invalid share name: {share:?}"
            )));
        }
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entries
            .get(id)
            .is_some_and(|(existing_share, existing_path)| {
                existing_share == &share && existing_path == &path
            })
        {
            return Ok(share);
        }
        entries.insert(id.to_string(), (share.clone(), path.clone()));
        if let Err(err) = self.flush(&entries, &share, &path) {
            entries.remove(id);
            return Err(err);
        }
        Ok(share)
    }

    pub fn remove(&self, id: &str) -> Result<(), FsmError> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((share, _)) = entries.remove(id) else {
            return Ok(());
        };
        if self.config.manage_share {
            self.runner.run(
                "net",
                &["conf".to_string(), "delshare".to_string(), share],
            )?;
            self.reload()?;
        }
        Ok(())
    }

    pub fn clear(&self) -> Result<(), FsmError> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let shares: Vec<String> = entries.values().map(|(share, _)| share.clone()).collect();
        entries.clear();
        if self.config.manage_share {
            for share in shares {
                self.runner.run(
                    "net",
                    &["conf".to_string(), "delshare".to_string(), share],
                )?;
            }
            self.reload()?;
        }
        Ok(())
    }

    fn flush(
        &self,
        entries: &BTreeMap<String, (String, String)>,
        share: &str,
        path: &str,
    ) -> Result<(), FsmError> {
        if !self.config.manage_share {
            return Ok(());
        }
        self.net_conf_set(share, "path", path)?;
        self.net_conf_set(share, "read only", "no")?;
        self.net_conf_set(share, "browseable", "no")?;
        if let Some(username) = &self.config.username {
            self.net_conf_set(share, "valid users", username)?;
        }
        if let Some(force_user) = &self.config.force_user {
            self.net_conf_set(share, "force user", force_user)?;
        }
        let _ = entries;
        self.reload()
    }

    fn net_conf_set(&self, share: &str, key: &str, value: &str) -> Result<(), FsmError> {
        self.runner.run(
            "net",
            &[
                "conf".to_string(),
                "setparm".to_string(),
                share.to_string(),
                key.to_string(),
                value.to_string(),
            ],
        )
    }

    fn reload(&self) -> Result<(), FsmError> {
        self.runner.run(
            "smbcontrol",
            &["all".to_string(), "reload-config".to_string()],
        )
    }
}

pub struct SmbShareBackend {
    inner: DirBackend,
    config: SmbShareConfig,
    runner: Arc<dyn CommandRunner>,
    configured: Arc<Mutex<bool>>,
}

impl Clone for SmbShareBackend {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            config: self.config.clone(),
            runner: Arc::clone(&self.runner),
            configured: Arc::clone(&self.configured),
        }
    }
}

impl SmbShareBackend {
    pub fn new(root: impl Into<PathBuf>, config: SmbShareConfig) -> Result<Self, FsmError> {
        Self::with_runner(root, config, Arc::new(SystemCommandRunner))
    }

    pub fn with_runner(
        root: impl Into<PathBuf>,
        config: SmbShareConfig,
        runner: Arc<dyn CommandRunner>,
    ) -> Result<Self, FsmError> {
        validate_line("host", &config.host)?;
        validate_line("share", &config.share)?;
        if config.share.contains(['/', '\\']) {
            return Err(FsmError::InvalidArgument(format!(
                "invalid share name: {:?}",
                config.share
            )));
        }
        if let Some(username) = &config.username {
            validate_line("username", username)?;
        }
        if let Some(force_user) = &config.force_user {
            validate_line("force_user", force_user)?;
        }
        let inner = DirBackend::new(root)?;
        Ok(Self {
            inner,
            config,
            runner,
            configured: Arc::new(Mutex::new(false)),
        })
    }

    pub fn root(&self) -> &Path {
        self.inner.root()
    }

    fn share_root(&self) -> PathBuf {
        self.inner.root().join("repos")
    }

    fn ensure_share(&self) -> Result<(), FsmError> {
        if !self.config.manage_share {
            return Ok(());
        }
        let mut configured = self
            .configured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *configured {
            return Ok(());
        }
        self.net_conf_set("path", &self.share_root().to_string_lossy())?;
        self.net_conf_set("read only", "no")?;
        self.net_conf_set("browseable", "no")?;
        if let Some(username) = &self.config.username {
            self.net_conf_set("valid users", username)?;
        }
        if let Some(force_user) = &self.config.force_user {
            self.net_conf_set("force user", force_user)?;
        }
        self.runner.run(
            "smbcontrol",
            &["all".to_string(), "reload-config".to_string()],
        )?;
        *configured = true;
        Ok(())
    }

    fn net_conf_set(&self, key: &str, value: &str) -> Result<(), FsmError> {
        self.runner.run(
            "net",
            &[
                "conf".to_string(),
                "setparm".to_string(),
                self.config.share.clone(),
                key.to_string(),
                value.to_string(),
            ],
        )
    }
}

impl StorageBackend for SmbShareBackend {
    fn prepare(
        &self,
        request: &PrepareRequest,
        copy_id: &str,
        copy_name: &str,
    ) -> Result<PreparedResource, FsmError> {
        validate_line("protection_id", &request.protection_id)?;
        let resource = self.inner.prepare(request, copy_id, copy_name)?;
        if let Err(err) = self.ensure_share() {
            let _ = self.inner.destroy(&resource);
            return Err(err);
        }
        Ok(PreparedResource {
            access: vec![DataAccess::Smb {
                host: self.config.host.clone(),
                share: self.config.share.clone(),
                sub_path: request.protection_id.clone(),
                username: self.config.username.clone().unwrap_or_default(),
                secret_ref: self.config.password_ref.clone(),
            }],
            ..resource
        })
    }

    fn attach(&self, resource: &PreparedResource) -> Result<PreparedResource, FsmError> {
        self.ensure_share()?;
        let mut attached = resource.clone();
        attached.access = vec![DataAccess::Smb {
            host: self.config.host.clone(),
            share: self.config.share.clone(),
            sub_path: format!("{}/{}", resource.repo_id, resource.copy_name),
            username: self.config.username.clone().unwrap_or_default(),
            secret_ref: self.config.password_ref.clone(),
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
        self.ensure_share()?;
        self.inner.reconcile(resource)
    }

    fn usage(&self, resource: Option<&PreparedResource>) -> Result<Usage, FsmError> {
        self.inner.usage(resource)
    }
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
    fn configures_share_and_returns_smb_access() {
        let tmp = tempfile::tempdir().unwrap();
        let runner = Arc::new(RecordingRunner::default());
        let config = SmbShareConfig {
            host: "10.0.0.1".into(),
            share: "fpt".into(),
            username: Some("backup".into()),
            force_user: Some("root".into()),
            password_ref: "env:FPT_SMB_PASSWORD".into(),
            manage_share: true,
        };
        let backend = SmbShareBackend::with_runner(tmp.path(), config, runner.clone()).unwrap();
        let resource = backend
            .prepare(&request("prot-1"), "copy-id", "COPY_COMMON_FULL_copy-id")
            .unwrap();
        match &resource.access[0] {
            DataAccess::Smb {
                host,
                share,
                sub_path,
                username,
                secret_ref,
            } => {
                assert_eq!(host, "10.0.0.1");
                assert_eq!(share, "fpt");
                assert_eq!(sub_path, "prot-1");
                assert_eq!(username, "backup");
                assert_eq!(secret_ref, "env:FPT_SMB_PASSWORD");
            }
            other => panic!("unexpected access: {other:?}"),
        }
        let calls = runner.calls.lock().unwrap();
        assert!(calls.iter().any(|(p, a)| {
            p == "net" && a.first().map(String::as_str) == Some("conf") && a[2] == "fpt"
        }));
        assert!(calls
            .iter()
            .any(|(p, a)| p == "smbcontrol" && a == &["all", "reload-config"]));
    }

    #[test]
    fn rejects_share_path_injection() {
        let tmp = tempfile::tempdir().unwrap();
        let config = SmbShareConfig {
            share: "../escape".into(),
            ..SmbShareConfig::new("host")
        };
        assert!(SmbShareBackend::new(tmp.path(), config).is_err());
    }
}
