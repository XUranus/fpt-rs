//! qcow2/raw image backend using qemu-nbd.
//!
//! One image is allocated per protection and mounted under `<root>/mnt/<id>`.
//! Copies remain ordinary `COPY_*` directories inside that mounted filesystem.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::storage::backend::{PreparedResource, StorageBackend, Usage};
use crate::storage::command::{CommandRunner, SystemCommandRunner};
use crate::storage::dir::{validate_component, DirBackend};
use crate::storage::model::{DataAccess, FsmError, PrepareRequest};
use crate::storage::nfs::{NfsExportConfig, NfsExportSet};
use crate::storage::smb::{SmbShareConfig, SmbShareSet};

#[derive(Debug, Clone)]
pub enum Qcow2Access {
    Local,
    Nfs(NfsExportConfig),
    Smb(SmbShareConfig),
}

#[derive(Debug, Clone)]
pub struct Qcow2Config {
    /// Container format passed to `qemu-img`/`qemu-nbd` (qcow2, raw, ...).
    pub image_format: String,
    /// Virtual size for newly created images.
    pub virtual_size_bytes: u64,
    /// Filesystem type used by `mkfs` and `mount`.
    pub fs_type: String,
    /// Mount options (empty means none).
    pub mount_options: String,
    /// When false, skip image/qemu-nbd/mount management and treat the mount
    /// directory as already provisioned (tests/development).
    pub manage_volumes: bool,
    /// Optional fixed NBD device (tests); `None` allocates a free `/dev/nbdN`.
    pub nbd_device: Option<PathBuf>,
    /// How the mounted volume is exposed to agents.
    pub access: Qcow2Access,
}

impl Default for Qcow2Config {
    fn default() -> Self {
        Self {
            image_format: "qcow2".to_string(),
            virtual_size_bytes: 10 * 1024 * 1024 * 1024,
            fs_type: "xfs".to_string(),
            mount_options: "noatime".to_string(),
            manage_volumes: true,
            nbd_device: None,
            access: Qcow2Access::Local,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuntimeVolume {
    repo_id: String,
    image: PathBuf,
    mount: PathBuf,
    device: Option<PathBuf>,
}

#[derive(Clone)]
struct Volume {
    image: PathBuf,
    mount: PathBuf,
    device: Option<PathBuf>,
    inner: DirBackend,
    access: Option<DataAccess>,
}

pub struct Qcow2Backend {
    root: PathBuf,
    config: Qcow2Config,
    runner: Arc<dyn CommandRunner>,
    nfs: Option<Arc<NfsExportSet>>,
    smb: Option<Arc<SmbShareSet>>,
    volumes: Arc<Mutex<HashMap<String, Volume>>>,
    runtime_state: PathBuf,
    runtime_volumes: Arc<Mutex<HashMap<String, RuntimeVolume>>>,
}

impl Clone for Qcow2Backend {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            config: self.config.clone(),
            runner: Arc::clone(&self.runner),
            nfs: self.nfs.clone(),
            smb: self.smb.clone(),
            volumes: Arc::clone(&self.volumes),
            runtime_state: self.runtime_state.clone(),
            runtime_volumes: Arc::clone(&self.runtime_volumes),
        }
    }
}

impl Qcow2Backend {
    pub fn new(root: impl Into<PathBuf>, config: Qcow2Config) -> Result<Self, FsmError> {
        Self::with_runner(root, config, Arc::new(SystemCommandRunner))
    }

    pub fn with_runner(
        root: impl Into<PathBuf>,
        config: Qcow2Config,
        runner: Arc<dyn CommandRunner>,
    ) -> Result<Self, FsmError> {
        validate_config(&config)?;
        let nfs = match &config.access {
            Qcow2Access::Nfs(nfs_config) => Some(Arc::new(NfsExportSet::with_runner(
                nfs_config.clone(),
                runner.clone(),
            )?)),
            _ => None,
        };
        let smb = match &config.access {
            Qcow2Access::Smb(smb_config) => Some(Arc::new(SmbShareSet::with_runner(
                smb_config.clone(),
                runner.clone(),
            )?)),
            _ => None,
        };
        let root = root.into();
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        let runtime_state = root.join(".fsm-runtime").join("qcow2.json");
        let runtime_volumes = Arc::new(Mutex::new(load_runtime_state(&runtime_state)));
        Ok(Self {
            root,
            config,
            runner,
            nfs,
            smb,
            volumes: Arc::new(Mutex::new(HashMap::new())),
            runtime_state,
            runtime_volumes,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn volume_for(&self, protection_id: &str) -> Result<Volume, FsmError> {
        validate_component("protection_id", protection_id)?;
        let mut volumes = self
            .volumes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(volume) = volumes.get(protection_id) {
            return Ok(volume.clone());
        }

        let images_dir = self.root.join("images");
        let mounts_dir = self.root.join("mnt");
        fs::create_dir_all(&images_dir)?;
        fs::create_dir_all(&mounts_dir)?;
        let image = images_dir.join(format!("{protection_id}.{}", self.config.image_format));
        let mount = mounts_dir.join(protection_id);
        fs::create_dir_all(&mount)?;

        let mut new_image = false;
        let mut device = None;
        if self.config.manage_volumes {
            if is_mount_point(&mount) {
                device = self
                    .runtime_volumes
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(protection_id)
                    .and_then(|runtime| runtime.device.clone());
            } else {
                if !image.exists() {
                    self.runner.run(
                        "qemu-img",
                        &[
                            "create".to_string(),
                            "-f".to_string(),
                            self.config.image_format.clone(),
                            image.to_string_lossy().into_owned(),
                            self.config.virtual_size_bytes.to_string(),
                        ],
                    )?;
                    new_image = true;
                }
                let nbd = match &self.config.nbd_device {
                    Some(device) => device.to_string_lossy().into_owned(),
                    None => allocate_nbd()?,
                };
                self.runner.run(
                    "qemu-nbd",
                    &[
                        "--fork".to_string(),
                        format!("--connect={nbd}"),
                        format!("--format={}", self.config.image_format),
                        image.to_string_lossy().into_owned(),
                    ],
                )?;
                device = Some(PathBuf::from(&nbd));

                let setup = (|| {
                    if new_image {
                        self.mkfs(&nbd)?;
                    }
                    self.mount(&nbd, &mount)
                })();
                if let Err(err) = setup {
                    let _ = self.runner.run(
                        "qemu-nbd",
                        &[format!("--disconnect={}", nbd)],
                    );
                    if new_image {
                        let _ = fs::remove_file(&image);
                    }
                    return Err(err);
                }
            }
        }

        let export_root = mount.join("repos");
        fs::create_dir_all(&export_root)?;
        let access = match &self.config.access {
            Qcow2Access::Local => None,
            Qcow2Access::Nfs(nfs_config) => {
                self.nfs
                    .as_ref()
                    .ok_or_else(|| FsmError::Backend("NFS export set not initialized".into()))?
                    .ensure(protection_id, &export_root)?;
                Some(DataAccess::Nfs {
                    host: nfs_config.host.clone(),
                    export: export_root.to_string_lossy().into_owned(),
                    sub_path: protection_id.to_string(),
                    version: 3,
                })
            }
            Qcow2Access::Smb(smb_config) => {
                let share = self
                    .smb
                    .as_ref()
                    .ok_or_else(|| FsmError::Backend("SMB share set not initialized".into()))?
                    .ensure(protection_id, &export_root)?;
                Some(DataAccess::Smb {
                    host: smb_config.host.clone(),
                    share,
                    sub_path: protection_id.to_string(),
                    username: smb_config.username.clone().unwrap_or_default(),
                    secret_ref: smb_config.password_ref.clone(),
                })
            }
        };
        let inner = DirBackend::new(&mount)?;
        let volume = Volume {
            image,
            mount,
            device,
            inner,
            access,
        };
        volumes.insert(protection_id.to_string(), volume.clone());
        if self.config.manage_volumes {
            self.remember_volume(&volume);
        }
        Ok(volume)
    }

    fn remember_volume(&self, volume: &Volume) {
        let runtime = RuntimeVolume {
            repo_id: volume
                .mount
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            image: volume.image.clone(),
            mount: volume.mount.clone(),
            device: volume.device.clone(),
        };
        let mut volumes = self
            .runtime_volumes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        volumes.insert(runtime.repo_id.clone(), runtime);
        if let Err(err) = save_runtime_state(&self.runtime_state, &volumes) {
            log::warn!("failed to persist qcow2 runtime state: {err}");
        }
    }

    fn mkfs(&self, device: &str) -> Result<(), FsmError> {
        match self.config.fs_type.as_str() {
            "xfs" => self
                .runner
                .run("mkfs.xfs", &["-f".to_string(), device.to_string()]),
            "ext4" => self
                .runner
                .run("mkfs.ext4", &["-F".to_string(), device.to_string()]),
            other => Err(FsmError::InvalidArgument(format!(
                "unsupported filesystem type: {other}"
            ))),
        }
    }

    fn mount(&self, device: &str, mount: &Path) -> Result<(), FsmError> {
        let mut args = vec![
            "-t".to_string(),
            self.config.fs_type.clone(),
        ];
        if !self.config.mount_options.is_empty() {
            args.push("-o".to_string());
            args.push(self.config.mount_options.clone());
        }
        args.push(device.to_string());
        args.push(mount.to_string_lossy().into_owned());
        self.runner.run("mount", &args)
    }
}

impl StorageBackend for Qcow2Backend {
    fn prepare(
        &self,
        request: &PrepareRequest,
        copy_id: &str,
        copy_name: &str,
    ) -> Result<PreparedResource, FsmError> {
        let volume = self.volume_for(&request.protection_id)?;
        let mut resource = volume.inner.prepare(request, copy_id, copy_name)?;
        if let Some(access) = &volume.access {
            resource.access = vec![access.clone()];
        }
        Ok(resource)
    }

    fn attach(&self, resource: &PreparedResource) -> Result<PreparedResource, FsmError> {
        let volume = self.volume_for(&resource.repo_id)?;
        let mut attached = resource.clone();
        if let Some(access) = &volume.access {
            let mut access = access.clone();
            match &mut access {
                DataAccess::Nfs { sub_path, .. } | DataAccess::Smb { sub_path, .. } => {
                    *sub_path = format!("{}/{}", resource.repo_id, resource.copy_name);
                }
                _ => {}
            }
            attached.access = vec![access];
        }
        Ok(attached)
    }

    fn release(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        let volume = self.volume_for(&resource.repo_id)?;
        volume.inner.release(resource)
    }

    fn destroy(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        let volume = self.volume_for(&resource.repo_id)?;
        volume.inner.destroy(resource)
    }

    fn reconcile(&self, resource: &PreparedResource) -> Result<(), FsmError> {
        let volume = self.volume_for(&resource.repo_id)?;
        volume.inner.reconcile(resource)
    }

    fn usage(&self, resource: Option<&PreparedResource>) -> Result<Usage, FsmError> {
        match resource {
            Some(resource) => {
                let volume = self.volume_for(&resource.repo_id)?;
                volume.inner.usage(Some(resource))
            }
            None => usage_for(&self.root),
        }
    }

    fn repo_usage(&self, repo_id: &str) -> Result<Option<Usage>, FsmError> {
        let volume = self.volume_for(repo_id)?;
        Ok(Some(volume.inner.usage(None)?))
    }

    fn grow_repo(&self, repo_id: &str, additional_bytes: u64) -> Result<(), FsmError> {
        validate_component("repo_id", repo_id)?;
        if additional_bytes == 0 {
            return Err(FsmError::InvalidArgument(
                "growth amount must be greater than zero".into(),
            ));
        }
        if !self.config.manage_volumes {
            return Err(FsmError::Unsupported(
                "grow_repo requires manage_volumes".into(),
            ));
        }
        let image = self
            .root
            .join("images")
            .join(format!("{repo_id}.{}", self.config.image_format));
        if !image.exists() {
            return Err(FsmError::NotFound(image.display().to_string()));
        }
        self.detach_repo(repo_id)?;
        self.runner.run(
            "qemu-img",
            &[
                "resize".to_string(),
                image.to_string_lossy().into_owned(),
                format!("+{additional_bytes}"),
            ],
        )?;
        let volume = self.volume_for(repo_id)?;
        match self.config.fs_type.as_str() {
            "xfs" => self.runner.run(
                "xfs_growfs",
                &[volume.mount.to_string_lossy().into_owned()],
            ),
            "ext4" => {
                let device = volume
                    .device
                    .as_ref()
                    .ok_or_else(|| FsmError::Backend("volume has no NBD device".into()))?;
                self.runner.run(
                    "resize2fs",
                    &[device.to_string_lossy().into_owned()],
                )
            }
            other => Err(FsmError::InvalidArgument(format!(
                "unsupported filesystem type: {other}"
            ))),
        }
    }

    fn detach_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        validate_component("repo_id", repo_id)?;
        let volume = self
            .volumes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(repo_id);
        let runtime = self
            .runtime_volumes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(repo_id);
        if let Some(nfs) = &self.nfs {
            nfs.remove(repo_id)?;
        }
        if let Some(smb) = &self.smb {
            smb.remove(repo_id)?;
        }
        let (mount, device) = match volume {
            Some(volume) => (Some(volume.mount), volume.device),
            None => (
                runtime.as_ref().map(|runtime| runtime.mount.clone()),
                runtime.and_then(|runtime| runtime.device),
            ),
        };
        if self.config.manage_volumes {
            if let Some(mount) = mount {
                self.runner
                    .run("umount", &[mount.to_string_lossy().into_owned()])?;
            }
            if let Some(device) = device {
                self.runner.run(
                    "qemu-nbd",
                    &[
                        "--disconnect".to_string(),
                        device.to_string_lossy().into_owned(),
                    ],
                )?;
            }
        }
        let runtime = self
            .runtime_volumes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        save_runtime_state(&self.runtime_state, &runtime)?;
        Ok(())
    }

    fn destroy_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        validate_component("repo_id", repo_id)?;
        let image = self
            .root
            .join("images")
            .join(format!("{repo_id}.{}", self.config.image_format));
        self.detach_repo(repo_id)?;
        if image.exists() {
            fs::remove_file(image)?;
        }
        Ok(())
    }

    fn reconcile_runtime(
        &self,
        active_repos: &std::collections::HashSet<String>,
    ) -> Result<(), FsmError> {
        if !self.config.manage_volumes {
            return Ok(());
        }

        // Ensure active volumes are mounted/exported.
        for repo_id in active_repos {
            if let Err(err) = self.volume_for(repo_id) {
                log::warn!("failed to reattach FSM volume {repo_id}: {err}");
            }
        }

        // Rebuild export/share state to contain only active volumes.
        if let Some(nfs) = &self.nfs {
            nfs.clear()?;
            let volumes = self
                .volumes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (repo_id, volume) in volumes.iter() {
                if active_repos.contains(repo_id) {
                    nfs.ensure(repo_id, &volume.mount.join("repos"))?;
                }
            }
        }
        if let Some(smb) = &self.smb {
            smb.clear()?;
            let volumes = self
                .volumes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (repo_id, volume) in volumes.iter() {
                if active_repos.contains(repo_id) {
                    smb.ensure(repo_id, &volume.mount.join("repos"))?;
                }
            }
        }

        // Clean up runtime state entries that no longer have active leases.
        let stale: Vec<RuntimeVolume> = {
            let runtime = self
                .runtime_volumes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            runtime
                .values()
                .filter(|entry| !active_repos.contains(&entry.repo_id))
                .cloned()
                .collect()
        };
        for entry in stale {
            if let Some(nfs) = &self.nfs {
                let _ = nfs.remove(&entry.repo_id);
            }
            if let Some(smb) = &self.smb {
                let _ = smb.remove(&entry.repo_id);
            }
            let mount = entry.mount.to_string_lossy().into_owned();
            if let Err(err) = self.runner.run("umount", &[mount.clone()]) {
                log::warn!("failed to unmount stale qcow2 volume {mount}: {err}");
                let _ = self.runner.run("umount", &["-l".to_string(), mount]);
            }
            if let Some(device) = entry.device {
                if let Err(err) = self.runner.run(
                    "qemu-nbd",
                    &[
                        "--disconnect".to_string(),
                        device.to_string_lossy().into_owned(),
                    ],
                ) {
                    log::warn!("failed to disconnect stale qcow2 device: {err}");
                }
            }
            self.runtime_volumes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&entry.repo_id);
            self.volumes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&entry.repo_id);
        }
        let runtime = self
            .runtime_volumes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        save_runtime_state(&self.runtime_state, &runtime)?;
        Ok(())
    }

    fn shutdown(&self) -> Result<(), FsmError> {
        let mut volumes = self
            .volumes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut first_error = None;
        for (id, volume) in volumes.drain() {
            if let Some(nfs) = &self.nfs {
                if let Err(err) = nfs.remove(&id) {
                    first_error.get_or_insert(err);
                }
            }
            if let Some(smb) = &self.smb {
                if let Err(err) = smb.remove(&id) {
                    first_error.get_or_insert(err);
                }
            }
            if self.config.manage_volumes {
                if let Err(err) = self.runner.run(
                    "umount",
                    &[volume.mount.to_string_lossy().into_owned()],
                ) {
                    first_error.get_or_insert(err);
                }
                if let Some(device) = volume.device {
                    if let Err(err) = self.runner.run(
                        "qemu-nbd",
                        &["--disconnect".to_string(), device.to_string_lossy().into_owned()],
                    ) {
                        first_error.get_or_insert(err);
                    }
                }
                let _ = volume.image;
            }
        }
        if let Some(nfs) = &self.nfs {
            if let Err(err) = nfs.clear() {
                first_error.get_or_insert(err);
            }
        }
        if let Some(smb) = &self.smb {
            if let Err(err) = smb.clear() {
                first_error.get_or_insert(err);
            }
        }
        let _ = fs::remove_file(&self.runtime_state);
        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

fn load_runtime_state(path: &Path) -> HashMap<String, RuntimeVolume> {
    match fs::read_to_string(path) {
        Ok(content) => match serde_json::from_str(&content) {
            Ok(volumes) => volumes,
            Err(err) => {
                log::warn!("ignoring invalid qcow2 runtime state {}: {err}", path.display());
                HashMap::new()
            }
        },
        Err(_) => HashMap::new(),
    }
}

fn save_runtime_state(
    path: &Path,
    volumes: &HashMap<String, RuntimeVolume>,
) -> Result<(), FsmError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let content = serde_json::to_vec_pretty(volumes)
        .map_err(|err| FsmError::Backend(format!("serialize runtime state: {err}")))?;
    crate::storage::nfs::write_atomic(path, &content)
}

fn validate_config(config: &Qcow2Config) -> Result<(), FsmError> {
    if config.image_format.is_empty()
        || config.image_format.contains(['/', '\\', '\n', '\r', '\0'])
    {
        return Err(FsmError::InvalidArgument(format!(
            "invalid image format: {:?}",
            config.image_format
        )));
    }
    if config.virtual_size_bytes == 0 {
        return Err(FsmError::InvalidArgument(
            "image virtual size must be greater than zero".into(),
        ));
    }
    if !matches!(config.fs_type.as_str(), "xfs" | "ext4") {
        return Err(FsmError::InvalidArgument(format!(
            "unsupported filesystem type: {}",
            config.fs_type
        )));
    }
    if config.mount_options.contains(['\n', '\r', '\0']) {
        return Err(FsmError::InvalidArgument(
            "invalid mount options".into(),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn is_mount_point(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(parent_meta) = fs::metadata(parent) else {
        return false;
    };
    meta.dev() != parent_meta.dev()
}

#[cfg(not(unix))]
fn is_mount_point(_path: &Path) -> bool {
    false
}

fn allocate_nbd() -> Result<String, FsmError> {
    for index in 0..=15 {
        let device = PathBuf::from(format!("/dev/nbd{index}"));
        if !device.exists() {
            continue;
        }
        let pid_file = PathBuf::from(format!("/sys/block/nbd{index}/pid"));
        let free = match fs::read_to_string(&pid_file) {
            Ok(pid) => pid.trim() == "0" || pid.trim().is_empty(),
            Err(_) => true,
        };
        if free {
            return Ok(device.to_string_lossy().into_owned());
        }
    }
    Err(FsmError::Backend(
        "no free /dev/nbdN device found (load the nbd module?)".into(),
    ))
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
    use std::sync::Mutex;

    #[derive(Default)]
    struct SetupRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl CommandRunner for SetupRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<(), FsmError> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), args.to_vec()));
            match program {
                "qemu-img" => {
                    if let Some(image) = args.iter().find(|arg| arg.ends_with(".qcow2")) {
                        fs::write(image, b"image")?;
                    }
                }
                "mount" => {
                    if let Some(mount) = args.last() {
                        fs::create_dir_all(mount)?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
    }

    fn request(job: &str, protection: &str) -> PrepareRequest {
        PrepareRequest {
            job_id: job.into(),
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
    fn shares_one_volume_per_protection() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Qcow2Config {
            manage_volumes: false,
            ..Qcow2Config::default()
        };
        let backend = Qcow2Backend::new(tmp.path(), config).unwrap();
        let first = backend
            .prepare(&request("job-1", "prot-1"), "c1", "COPY_COMMON_FULL_c1")
            .unwrap();
        let second = backend
            .prepare(&request("job-2", "prot-1"), "c2", "COPY_COMMON_FULL_c2")
            .unwrap();
        assert!(first.copy_root.starts_with(tmp.path().join("mnt/prot-1")));
        assert!(second.copy_root.starts_with(tmp.path().join("mnt/prot-1")));
        assert!(first.copy_root.exists());
        assert!(second.copy_root.exists());
    }

    #[test]
    fn managed_volume_runs_setup_commands_once() {
        let tmp = tempfile::tempdir().unwrap();
        let runner = Arc::new(SetupRunner::default());
        let backend = Qcow2Backend::with_runner(
            tmp.path(),
            Qcow2Config {
                nbd_device: Some(PathBuf::from("/dev/fake-nbd")),
                ..Qcow2Config::default()
            },
            runner.clone(),
        )
        .unwrap();
        backend
            .prepare(&request("job-1", "prot-1"), "c1", "COPY_COMMON_FULL_c1")
            .unwrap();
        backend
            .prepare(&request("job-2", "prot-1"), "c2", "COPY_COMMON_FULL_c2")
            .unwrap();
        let calls = runner.calls.lock().unwrap();
        let programs: Vec<_> = calls.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(programs.iter().filter(|p| **p == "qemu-img").count(), 1);
        assert_eq!(programs.iter().filter(|p| **p == "qemu-nbd").count(), 1);
        assert_eq!(programs.iter().filter(|p| **p == "mkfs.xfs").count(), 1);
        assert_eq!(programs.iter().filter(|p| **p == "mount").count(), 1);
    }

    #[test]
    fn grows_volume_and_filesystem() {
        let tmp = tempfile::tempdir().unwrap();
        let runner = Arc::new(SetupRunner::default());
        let config = Qcow2Config {
            nbd_device: Some(PathBuf::from("/dev/fake-nbd")),
            ..Qcow2Config::default()
        };
        let backend = Qcow2Backend::with_runner(tmp.path(), config, runner.clone()).unwrap();
        backend
            .prepare(&request("job-1", "prot-1"), "c1", "COPY_COMMON_FULL_c1")
            .unwrap();
        backend.grow_repo("prot-1", 1024 * 1024).unwrap();
        let calls = runner.calls.lock().unwrap();
        assert!(calls.iter().any(|(program, args)| {
            program == "qemu-img"
                && args.first().map(String::as_str) == Some("resize")
                && args.last().map(String::as_str) == Some("+1048576")
        }));
        assert!(calls.iter().any(|(program, _)| program == "xfs_growfs"));
    }

    #[test]
    fn runtime_reconciliation_cleans_stale_volumes() {
        use std::collections::HashSet;

        let tmp = tempfile::tempdir().unwrap();
        let runner = Arc::new(SetupRunner::default());
        let config = Qcow2Config {
            nbd_device: Some(PathBuf::from("/dev/fake-nbd")),
            ..Qcow2Config::default()
        };
        {
            let backend = Qcow2Backend::with_runner(tmp.path(), config.clone(), runner.clone())
                .unwrap();
            backend
                .prepare(&request("job-1", "prot-1"), "c1", "COPY_COMMON_FULL_c1")
                .unwrap();
        }

        let backend =
            Qcow2Backend::with_runner(tmp.path(), config, runner.clone()).unwrap();
        backend.reconcile_runtime(&HashSet::new()).unwrap();

        let calls = runner.calls.lock().unwrap();
        assert!(calls.iter().any(|(program, _)| program == "umount"));
        assert!(calls.iter().any(|(program, _)| program == "qemu-nbd"));
    }

    #[test]
    fn rejects_invalid_config() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Qcow2Config {
            fs_type: "btrfs".into(),
            ..Qcow2Config::default()
        };
        assert!(Qcow2Backend::new(tmp.path(), config).is_err());
    }
}
