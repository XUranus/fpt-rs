//! Restore job orchestrator.
//!
//! [`FileRestoreJob`] implements [`BackupRestoreJob`] and drives all phases
//! of a restore in order:
//!
//! 1. **Prerequisite** — verify the backup copy is accessible.
//! 2. **Subtasks** — run each control file through `run_restore_subtask`,
//!    which uses `FileRestoreExecutor` for local, NFS, or SMB targets.
//! 3. **Post-job** — no-op (data is already at the target).
//!
//! M_REPO / C_REPO are always accessed locally (pre-fetched in the prereq
//! phase for remote copies).

use std::path::PathBuf;
use std::thread;
use uuid::Uuid;

use crate::backup::aggregate::AggregateConfig;
use crate::core::io_mode::IoMode;
use crate::core::location::DataLocation;
use crate::core::policy::RestorePolicy;
use crate::core::repo::{RepoLayout, TempRepoConfig};
use crate::core::special_file_policy::SpecialFilePolicy;
use crate::failure::RetryPolicy;
use crate::job::postjob::BackupManifest;
use crate::job::postjob::RestorePostJob;
use crate::job::prereq::RestorePrereqJob;
use crate::job::subtask::{
    find_restore_control_files, run_restore_subtask, SubtaskConfig, SubtaskError,
};
use crate::job::traits::{BackupRestoreJob, JobResult};
use crate::scanner::metadata::{
    generate_control_plan, ControlEntry, ControlFileReader, ControlPlanMode, MetaRepoReader,
};

// ---------------------------------------------------------------------------
// RestoreJobConfig
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct RestoreJobConfig {
    /// Location of the backup copy (local directory or NFS path).
    pub copy_source: DataLocation,
    /// Where to write restored data (local or NFS).
    pub restore_target: DataLocation,
    /// Restore conflict policy.
    pub policy: RestorePolicy,
    /// Rebuild hardlinks from hardlink control files.
    pub restore_hardlinks: bool,
    /// Restore directory modification times.
    pub restore_mtime: bool,
    /// Number of worker threads per restore subtask.
    pub worker_count: usize,
    /// Fsync restored files before reporting success.
    pub sync_writes: bool,
    /// Verify restored content against the copy after restore.
    pub verify: bool,
    /// Temp local storage used when the copy source is remote.
    pub temp_config: TempRepoConfig,
    /// Maximum concurrent restore subtasks.
    pub max_concurrent_subtasks: usize,
    /// Optional fine-grained restore request paths.
    pub fine_grain_paths: Vec<String>,
    /// Cooperative cancellation token.
    pub cancel: crate::cancel::CancelToken,
    /// Local I/O engine preference.
    pub io_mode: IoMode,
    /// Special-file handling policy.
    pub special_file_policy: SpecialFilePolicy,
    /// Optional structured task-event hook.
    pub events: Option<crate::job::progress::TaskEventHook>,
    /// Optional job-level failure list path.
    pub failure_log: Option<crate::failure::FailureLogConfig>,
}

impl Default for RestoreJobConfig {
    fn default() -> Self {
        Self {
            copy_source: DataLocation::Local(PathBuf::new()),
            restore_target: DataLocation::Local(PathBuf::new()),
            policy: RestorePolicy::Replace,
            restore_hardlinks: false,
            restore_mtime: true,
            worker_count: 8,
            sync_writes: false,
            verify: false,
            temp_config: TempRepoConfig::default(),
            max_concurrent_subtasks: 4,
            fine_grain_paths: Vec::new(),
            cancel: crate::cancel::CancelToken::default(),
            io_mode: IoMode::Auto,
            special_file_policy: SpecialFilePolicy::default(),
            events: None,
            failure_log: None,
        }
    }
}

// ---------------------------------------------------------------------------
// RestoreJobError
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum RestoreJobError {
    Prereq(crate::job::prereq::PrereqError),
    Subtask {
        subtask_id: String,
        error: SubtaskError,
    },
    PostJob(crate::job::postjob::PostJobError),
    MissingManifest(PathBuf),
    Io(std::io::Error),
}

impl std::fmt::Display for RestoreJobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestoreJobError::Prereq(e) => write!(f, "prerequisite failed: {e}"),
            RestoreJobError::Subtask { subtask_id, error } => {
                write!(f, "subtask {subtask_id} failed: {error}")
            }
            RestoreJobError::PostJob(e) => write!(f, "post-job failed: {e}"),
            RestoreJobError::MissingManifest(p) => {
                write!(f, "manifest.json not found in {}", p.display())
            }
            RestoreJobError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for RestoreJobError {}

// ---------------------------------------------------------------------------
// FileRestoreJob
// ---------------------------------------------------------------------------

/// Implements the full restore pipeline.
///
/// Construct with [`FileRestoreJob::new`] and run via the [`BackupRestoreJob`]
/// trait's `run` method.
pub struct FileRestoreJob {
    config: RestoreJobConfig,
}

impl FileRestoreJob {
    pub fn new(config: RestoreJobConfig) -> Self {
        Self { config }
    }
}

fn emit_event(cfg: &RestoreJobConfig, label: &str, params: serde_json::Value) {
    if let Some(hook) = &cfg.events {
        hook.emit(label, params);
    }
}

fn policy_name(policy: RestorePolicy) -> &'static str {
    match policy {
        RestorePolicy::Replace => "replace",
        RestorePolicy::Skip => "skip",
        RestorePolicy::KeepNewer => "newer",
    }
}

fn summarize_restore_controls(
    controls: &[(PathBuf, &'static str)],
    meta_dir: &std::path::Path,
) -> (u64, u64, u64) {
    let meta = MetaRepoReader::new(meta_dir).ok();
    let mut dirs = 0u64;
    let mut files = 0u64;
    let mut bytes = 0u64;
    for (path, tag) in controls {
        if *tag != "copy" {
            continue;
        }
        let Ok(reader) = ControlFileReader::open(path) else {
            continue;
        };
        dirs += reader.header().dir_count;
        files += reader.header().file_count;
        if let Some(meta) = &meta {
            for entry in reader.flatten() {
                if let ControlEntry::File(file) = entry {
                    if let Ok(meta) = meta.get_fmeta((file.meta_fid, file.meta_offset)) {
                        bytes = bytes.saturating_add(meta.size);
                    }
                }
            }
        }
    }
    (dirs, files, bytes)
}

impl BackupRestoreJob for FileRestoreJob {
    type Error = RestoreJobError;

    fn run(self) -> Result<JobResult, RestoreJobError> {
        let cfg = &self.config;
        let failure_recorder = cfg
            .failure_log
            .as_ref()
            .and_then(|config| crate::failure::FailureRecorder::create(config).ok());

        // ── Determine the local repo layout ──────────────────────────────────
        let mut local_copy_root: PathBuf = match &cfg.copy_source {
            DataLocation::Local(p) => p.clone(),
            #[cfg(feature = "nfs")]
            DataLocation::Nfs(_) => {
                std::fs::create_dir_all(&cfg.temp_config.temp_base).map_err(RestoreJobError::Io)?;
                let staging = cfg
                    .temp_config
                    .temp_base
                    .join(format!("RESTORE_{}", Uuid::new_v4()));
                std::fs::create_dir_all(&staging).map_err(RestoreJobError::Io)?;
                staging
            }
            #[cfg(feature = "smb")]
            DataLocation::Smb(_) => {
                std::fs::create_dir_all(&cfg.temp_config.temp_base).map_err(RestoreJobError::Io)?;
                let staging = cfg
                    .temp_config
                    .temp_base
                    .join(format!("RESTORE_{}", Uuid::new_v4()));
                std::fs::create_dir_all(&staging).map_err(RestoreJobError::Io)?;
                staging
            }
        };

        let mut repo = RepoLayout::from_existing(local_copy_root.clone());

        std::fs::create_dir_all(&repo.logs_dir).map_err(RestoreJobError::Io)?;

        crate::logging::add_route("fpt::nfs", &repo.job_log());
        crate::logging::add_route("fpt::smb", &repo.job_log());
        crate::logging::add_route("sspi", &repo.job_log());
        crate::logging::add_route("smb::", &repo.job_log());
        crate::logging::add_route("smb", &repo.job_log());
        crate::logging::add_route("fpt::job", &repo.job_log());

        // ── Phase 1: Prerequisites ────────────────────────────────────────────
        emit_event(
            cfg,
            "restore_prereq_started",
            serde_json::json!({
                "copy_source": cfg.copy_source.to_string(),
                "target": cfg.restore_target.to_string(),
                "policy": policy_name(cfg.policy),
            }),
        );
        RestorePrereqJob::new(&cfg.copy_source, &cfg.restore_target, &repo)
            .full_staging(cfg.verify)
            .run_sync()
            .map_err(RestoreJobError::Prereq)?;
        emit_event(cfg, "restore_prereq_completed", serde_json::json!({}));

        #[allow(irrefutable_let_patterns)]
        if let DataLocation::Local(_) = &cfg.copy_source {
            if !repo.manifest_path().exists() {
                return Err(RestoreJobError::MissingManifest(repo.manifest_path()));
            }
        }

        // ── Phase 2: Subtasks ─────────────────────────────────────────────────
        let manifest: BackupManifest = serde_json::from_str(
            &std::fs::read_to_string(repo.manifest_path()).map_err(RestoreJobError::Io)?,
        )
        .map_err(|e| {
            RestoreJobError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        })?;

        let on_demand = !cfg.verify && !matches!(cfg.copy_source, DataLocation::Local(_));
        if !matches!(cfg.copy_source, DataLocation::Local(_)) {
            if let Some(new_root) = stage_remote_chain(cfg, &local_copy_root, &manifest, on_demand)?
            {
                local_copy_root = new_root;
                repo = RepoLayout::from_existing(local_copy_root.clone());
            }
        }
        let restore_target_for_subtasks =
            scale_target_connections(&cfg.restore_target, cfg.max_concurrent_subtasks);
        let remote_copy_chain = if on_demand {
            build_remote_copy_chain(cfg, &manifest, &local_copy_root)?
        } else {
            Vec::new()
        };
        let restore_source_base = parse_manifest_source_base(&manifest.source);
        let aggregate_config = manifest
            .aggregation
            .as_ref()
            .map(|agg| {
                AggregateConfig::enabled()
                    .layout(agg.layout)
                    .max_blob_size(agg.max_blob_size)
                    .file_threshold(agg.file_threshold)
                    .shard_count(agg.shard_count)
            })
            .unwrap_or_default();

        let local_restore_target: PathBuf = cfg
            .restore_target
            .local_path()
            .cloned()
            .unwrap_or_else(|| cfg.temp_config.temp_base.join("_restore_placeholder"));

        #[allow(irrefutable_let_patterns)]
        if let DataLocation::Local(_) = &cfg.restore_target {
            std::fs::create_dir_all(&local_restore_target).map_err(RestoreJobError::Io)?;
        }

        // Aggregated copies are restored by replaying each copy's stored
        // CopyControl/DeleteControl along the manifest chain. The target copy's
        // Meta (full scan) supplies metadata/symlink/hardlink information.
        if is_aggregated_format(&manifest.format) && !on_demand {
            {
                let chain = resolve_copy_chain(&local_copy_root, &manifest)?;
                emit_event(
                    cfg,
                    "restore_subtasks_started",
                    serde_json::json!({ "subtasks": chain.len(), "format": "aggregated" }),
                );
                let stats = replay_aggregated_chain(
                    cfg,
                    &chain,
                    &restore_source_base,
                    &local_restore_target,
                    aggregate_config.clone(),
                    &manifest.source,
                    &restore_target_for_subtasks,
                )?;
                if cfg.verify {
                    let repos: Vec<RepoLayout> = chain
                        .iter()
                        .map(|path| RepoLayout::from_existing(path.clone()))
                        .collect();
                    log::info!("Verifying restored aggregated chain...");
                    let verify = crate::backup::verify::verify_restore(
                        &repos,
                        &cfg.restore_target,
                        &local_restore_target,
                        aggregate_config,
                        &manifest.source,
                        crate::backup::aio::transport::DEFAULT_COPY_BUFFER_SIZE,
                        4,
                    )
                    .map_err(|e| {
                        RestoreJobError::Io(std::io::Error::other(format!(
                            "restore verification failed: {e}"
                        )))
                    })?;
                    if verify.failed > 0 {
                        return Err(RestoreJobError::Io(std::io::Error::other(format!(
                            "restore verification failed: {} of {} file(s) mismatch: {}",
                            verify.failed,
                            verify.checked,
                            verify.mismatches.join("; ")
                        ))));
                    }
                    log::info!(
                        "Restore verification passed: {} file(s) checked",
                        verify.checked
                    );
                }
                if stats.1 > 0 {
                    if let Some(hook) = &cfg.events {
                        hook.emit_level(
                            "restore_partial",
                            1,
                            serde_json::json!({
                                "subtasks_ok": stats.0,
                                "subtasks_failed": stats.1,
                                "files": stats.2,
                                "dirs": stats.3,
                            }),
                        );
                    }
                }
                if let Some(hook) = &cfg.events {
                    hook.emit_level(
                        "restore_completed",
                        if stats.1 > 0 { 1 } else { 0 },
                        serde_json::json!({
                            "files": stats.2,
                            "dirs": stats.3,
                            "subtasks_ok": stats.0,
                            "subtasks_failed": stats.1,
                        }),
                    );
                }
                emit_event(cfg, "post_started", serde_json::json!({}));
                RestorePostJob::run().map_err(RestoreJobError::PostJob)?;
                emit_event(cfg, "cleanup_started", serde_json::json!({}));
                if let Some(hook) = &cfg.events {
                    hook.emit_level(
                        "job_completed",
                        if stats.1 > 0 { 1 } else { 0 },
                        serde_json::json!({
                            "files": stats.2,
                            "dirs": stats.3,
                            "subtasks_ok": stats.0,
                            "subtasks_failed": stats.1,
                        }),
                    );
                }
                return Ok(JobResult {
                    copy_uuid: String::new(),
                    copy_root: local_restore_target,
                    subtasks_ok: stats.0,
                    subtasks_failed: stats.1,
                    total_files: stats.2,
                    total_dirs: stats.3,
                    total_bytes: 0,
                });
            }
        }

        let restore_plan_root = cfg
            .temp_config
            .temp_base
            .join(format!("RESTORE_PLAN_{}", Uuid::new_v4()));
        let restore_ctrl_dir = restore_plan_root.join("ctrl");
        emit_event(cfg, "restore_plan_started", serde_json::json!({}));
        let plan_mode = if cfg.fine_grain_paths.is_empty() {
            ControlPlanMode::Full
        } else {
            if is_aggregated_format(&manifest.format) {
                return Err(RestoreJobError::Io(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "fine-grained restore for aggregated copies is not implemented yet",
                )));
            }
            let index_dir = repo
                .meta_dir
                .parent()
                .ok_or_else(|| RestoreJobError::Io(std::io::Error::other("invalid M_REPO path")))?
                .join("index");
            ControlPlanMode::IndexedFineGrain {
                paths: cfg.fine_grain_paths.clone(),
                index_dir,
            }
        };
        generate_control_plan(
            &repo.meta_dir,
            &restore_ctrl_dir,
            &manifest.source,
            plan_mode,
            cfg.max_concurrent_subtasks.max(1),
        )
        .map_err(RestoreJobError::Io)?;

        let ctrl_files = find_restore_control_files(&restore_ctrl_dir);
        let (plan_dirs, plan_files, plan_bytes) =
            summarize_restore_controls(&ctrl_files, &repo.meta_dir);
        emit_event(
            cfg,
            "restore_plan_completed",
            serde_json::json!({
                "dirs": plan_dirs,
                "files": plan_files,
                "bytes": plan_bytes,
                "subtasks": ctrl_files.len(),
            }),
        );
        emit_event(
            cfg,
            "restore_subtasks_started",
            serde_json::json!({ "subtasks": ctrl_files.len() }),
        );
        log::info!("{} restore control file(s) found", ctrl_files.len());

        let mut subtasks_ok = 0usize;
        let mut subtasks_failed = 0usize;
        let mut total_files = 0u64;
        let mut total_dirs = 0u64;
        let mut total_bytes = 0u64;
        let phase_order = ["copy", "delete", "hardlink", "mtime"];

        for phase in phase_order {
            if cfg.cancel.is_cancelled() {
                log::warn!("restore cancelled before phase={phase}");
                break;
            }
            let phase_ctrls: Vec<PathBuf> = ctrl_files
                .iter()
                .filter(|(_, tag)| *tag == phase)
                .map(|(path, _)| path.clone())
                .collect();

            if phase_ctrls.is_empty() {
                continue;
            }

            let mut handles: Vec<(String, thread::JoinHandle<_>)> = Vec::new();
            let phase_ctrls_len = phase_ctrls.len();

            for ctrl_file in phase_ctrls {
                let subtask_uuid = Uuid::new_v4().to_string();

                let subtask_cfg = SubtaskConfig {
                    subtask_uuid: subtask_uuid.clone(),
                    control_file: ctrl_file,
                    aggregate_config,
                    enable_hardlink: false,
                    enable_delete: false,
                    enable_mtime: false,
                    copy_buffer_size: 1024 * 1024,
                    worker_count: restore_subtask_worker_count(
                        &restore_target_for_subtasks,
                        cfg.worker_count,
                        cfg.max_concurrent_subtasks,
                        phase_ctrls_len,
                    ),
                    sync_writes: cfg.sync_writes,
                    target_prefix: String::new(),
                    failure_log: None,
                    retry_policy: RetryPolicy::default(),
                    cancel: cfg.cancel.clone(),
                    io_mode: cfg.io_mode,
                    special_file_policy: cfg.special_file_policy,
                    events: cfg.events.clone(),
                    failure_recorder: failure_recorder.clone(),
                    direction: crate::job::subtask::SubtaskDirection::Restore {
                        restore_target: restore_target_for_subtasks.clone(),
                        source_base: restore_source_base.clone(),
                        policy: cfg.policy,
                        restore_hardlinks: cfg.restore_hardlinks,
                        restore_mtime: cfg.restore_mtime,
                        remote_copy_chain: remote_copy_chain.clone(),
                    },
                };

                let repo_clone = repo.clone();
                let local_target_clone = local_restore_target.clone();
                let restore_ctrl_dir_clone = restore_ctrl_dir.clone();
                let handle = thread::spawn(move || {
                    run_restore_subtask(
                        &subtask_cfg,
                        &repo_clone,
                        &local_target_clone,
                        &restore_ctrl_dir_clone,
                    )
                });
                handles.push((subtask_uuid, handle));
            }

            for (subtask_uuid, handle) in handles {
                let result = handle.join().unwrap_or_else(|_| {
                    Err(SubtaskError::Engine("subtask thread panicked".to_string()))
                });

                match result {
                    Ok(stats) => {
                        subtasks_ok += 1;
                        total_files += stats.files_transferred;
                        total_dirs += stats.dirs_created;
                        total_bytes += stats.bytes_transferred;
                    }
                    Err(e) => {
                        subtasks_failed += 1;
                        if let Some(hook) = &cfg.events {
                            hook.emit_level(
                                "restore_subtask_failed",
                                1,
                                serde_json::json!({
                                    "subtask": subtask_uuid,
                                    "message": e.to_string(),
                                }),
                            );
                        }
                        log::error!("Restore subtask {subtask_uuid} failed: {e}");
                    }
                }
            }
        }

        if subtasks_failed > 0 {
            if let Some(hook) = &cfg.events {
                hook.emit_level(
                    "restore_partial",
                    1,
                    serde_json::json!({
                        "subtasks_ok": subtasks_ok,
                        "subtasks_failed": subtasks_failed,
                        "files": total_files,
                        "dirs": total_dirs,
                        "bytes": total_bytes,
                    }),
                );
            }
        }
        if let Some(hook) = &cfg.events {
            hook.emit_level(
                "restore_completed",
                if subtasks_failed > 0 { 1 } else { 0 },
                serde_json::json!({
                    "files": total_files,
                    "dirs": total_dirs,
                    "bytes": total_bytes,
                    "subtasks_ok": subtasks_ok,
                    "subtasks_failed": subtasks_failed,
                }),
            );
        }

        if cfg.cancel.is_cancelled() {
            return Err(RestoreJobError::Io(std::io::Error::other("task cancelled")));
        }

        if cfg.verify {
            let verify_repos: Vec<RepoLayout> = if manifest.chain.len() > 1 {
                resolve_copy_chain(&local_copy_root, &manifest)?
                    .into_iter()
                    .map(RepoLayout::from_existing)
                    .collect()
            } else {
                vec![repo.clone()]
            };
            log::info!("Verifying restored content against copy...");
            let stats = crate::backup::verify::verify_restore(
                &verify_repos,
                &cfg.restore_target,
                &local_restore_target,
                aggregate_config,
                &manifest.source,
                crate::backup::aio::transport::DEFAULT_COPY_BUFFER_SIZE,
                4,
            )
            .map_err(|e| {
                RestoreJobError::Io(std::io::Error::other(format!(
                    "restore verification failed: {e}"
                )))
            })?;
            if stats.failed > 0 {
                let detail = stats.mismatches.join("; ");
                return Err(RestoreJobError::Io(std::io::Error::other(format!(
                    "restore verification failed: {} of {} file(s) mismatch: {}",
                    stats.failed, stats.checked, detail
                ))));
            }
            log::info!(
                "Restore verification passed: {} file(s) checked",
                stats.checked
            );
        }

        // ── Phase 3: Post-job ─────────────────────────────────────────────────
        emit_event(cfg, "post_started", serde_json::json!({}));
        RestorePostJob::run().map_err(RestoreJobError::PostJob)?;
        emit_event(cfg, "cleanup_started", serde_json::json!({}));
        let _ = std::fs::remove_dir_all(&restore_plan_root);
        cleanup_remote_staging(cfg, &local_copy_root);
        if let Some(hook) = &cfg.events {
            let level = if subtasks_failed > 0 { 1 } else { 0 };
            hook.emit_level(
                "job_completed",
                level,
                serde_json::json!({
                    "files": total_files,
                    "dirs": total_dirs,
                    "bytes": total_bytes,
                    "subtasks_ok": subtasks_ok,
                    "subtasks_failed": subtasks_failed,
                }),
            );
        }

        Ok(JobResult {
            copy_uuid: String::new(), // restore does not produce a new copy UUID
            copy_root: local_restore_target,
            subtasks_ok,
            subtasks_failed,
            total_files,
            total_dirs,
            total_bytes,
        })
    }
}

fn is_aggregated_format(format: &str) -> bool {
    format.eq_ignore_ascii_case("aggr") || format.eq_ignore_ascii_case("aggregated")
}

/// Resolve the ordered list of copy roots from a local copy root + manifest.
fn resolve_copy_chain(
    copy_root: &PathBuf,
    manifest: &BackupManifest,
) -> Result<Vec<PathBuf>, RestoreJobError> {
    if manifest.chain.is_empty() {
        // Backward compatibility: at most one base_copy is known.
        if let Some(base) = &manifest.base_copy {
            let base_root = PathBuf::from(base);
            if base_root.exists() {
                return Ok(vec![base_root, copy_root.clone()]);
            }
        }
        return Ok(vec![copy_root.clone()]);
    }

    let parent = copy_root.parent().ok_or_else(|| {
        RestoreJobError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("copy root has no parent: {}", copy_root.display()),
        ))
    })?;

    let mut roots = Vec::with_capacity(manifest.chain.len());
    for uuid in &manifest.chain {
        if *uuid == manifest.copy_uuid {
            roots.push(copy_root.clone());
            continue;
        }
        let suffix = format!("_{uuid}");
        let found = std::fs::read_dir(parent).ok().and_then(|entries| {
            entries.flatten().find_map(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("COPY_") && name.ends_with(&suffix) {
                    Some(entry.path())
                } else {
                    None
                }
            })
        });
        match found {
            Some(path) => roots.push(path),
            None => {
                return Err(RestoreJobError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!(
                        "copy chain member {uuid} not found under {}",
                        parent.display()
                    ),
                )))
            }
        }
    }
    Ok(roots)
}

/// Replay stored Copy/Delete/Hardlink controls for every copy in the chain,
/// oldest first, then apply the newest Mtime control.
fn replay_aggregated_chain(
    cfg: &RestoreJobConfig,
    chain: &[PathBuf],
    source_base: &PathBuf,
    local_restore_target: &PathBuf,
    aggregate_config: AggregateConfig,
    source_spec: &str,
    restore_target: &DataLocation,
) -> Result<(usize, usize, u64, u64), RestoreJobError> {
    let concurrency = cfg.max_concurrent_subtasks.max(1);
    let mut subtasks_ok = 0usize;
    let mut subtasks_failed = 0usize;
    let mut total_files = 0u64;

    for copy_root in chain {
        let repo = RepoLayout::from_existing(copy_root.clone());
        let controls = find_restore_control_files(&repo.ctrl_dir);

        for phase in ["copy", "delete"] {
            let phase_controls: Vec<PathBuf> = controls
                .iter()
                .filter(|(_, tag)| *tag == phase)
                .map(|(path, _)| path.clone())
                .collect();
            let (ok, failed, files) = run_restore_control_phase(
                cfg,
                &repo,
                phase_controls,
                source_base,
                local_restore_target,
                false,
                false,
                concurrency,
                &aggregate_config,
                restore_target,
            )?;
            subtasks_ok += ok;
            subtasks_failed += failed;
            total_files += files;
        }
    }

    // Hardlink and directory-mtime controls are regenerated from the newest
    // copy's full Meta, which reflects the final view of the chain.
    let Some(newest) = chain.last() else {
        return Ok((subtasks_ok, subtasks_failed, total_files, 0));
    };
    let newest_repo = RepoLayout::from_existing(newest.clone());
    let chain_plan_root = cfg
        .temp_config
        .temp_base
        .join(format!("RESTORE_CHAIN_PLAN_{}", Uuid::new_v4()));
    let chain_ctrl_dir = chain_plan_root.join("ctrl");
    generate_control_plan(
        &newest_repo.meta_dir,
        &chain_ctrl_dir,
        source_spec,
        ControlPlanMode::Full,
        1,
    )
    .map_err(RestoreJobError::Io)?;
    let generated = find_restore_control_files(&chain_ctrl_dir);

    let hardlink_controls: Vec<PathBuf> = generated
        .iter()
        .filter(|(_, tag)| *tag == "hardlink")
        .map(|(path, _)| path.clone())
        .collect();
    let (ok, failed, files) = run_restore_control_phase(
        cfg,
        &newest_repo,
        hardlink_controls,
        source_base,
        local_restore_target,
        true,
        false,
        concurrency,
        &aggregate_config,
        restore_target,
    )?;
    subtasks_ok += ok;
    subtasks_failed += failed;
    total_files += files;

    if cfg.restore_mtime {
        let mtime_controls: Vec<PathBuf> = generated
            .iter()
            .filter(|(_, tag)| *tag == "mtime")
            .map(|(path, _)| path.clone())
            .collect();
        let (ok, failed, files) = run_restore_control_phase(
            cfg,
            &newest_repo,
            mtime_controls,
            source_base,
            local_restore_target,
            false,
            true,
            concurrency,
            &aggregate_config,
            restore_target,
        )?;
        subtasks_ok += ok;
        subtasks_failed += failed;
        total_files += files;
    }

    let _ = std::fs::remove_dir_all(&chain_plan_root);

    Ok((subtasks_ok, subtasks_failed, total_files, 0))
}

#[allow(clippy::too_many_arguments)]
fn run_restore_control_phase(
    cfg: &RestoreJobConfig,
    repo: &RepoLayout,
    controls: Vec<PathBuf>,
    source_base: &PathBuf,
    local_restore_target: &PathBuf,
    restore_hardlinks: bool,
    restore_mtime: bool,
    concurrency: usize,
    aggregate_config: &AggregateConfig,
    restore_target: &DataLocation,
) -> Result<(usize, usize, u64), RestoreJobError> {
    let mut subtasks_ok = 0;
    let mut subtasks_failed = 0;
    let mut total_files = 0u64;
    let failure_recorder = cfg
        .failure_log
        .as_ref()
        .and_then(|config| crate::failure::FailureRecorder::create(config).ok());

    for chunk in controls.chunks(concurrency.max(1)) {
        let mut handles = Vec::with_capacity(chunk.len());
        for ctrl_file in chunk {
            let subtask_uuid = Uuid::new_v4().to_string();
            let subtask_cfg = SubtaskConfig {
                subtask_uuid,
                control_file: ctrl_file.clone(),
                aggregate_config: aggregate_config.clone(),
                enable_hardlink: false,
                enable_delete: false,
                enable_mtime: false,
                copy_buffer_size: 1024 * 1024,
                worker_count: restore_subtask_worker_count(
                    restore_target,
                    cfg.worker_count,
                    concurrency,
                    chunk.len(),
                ),
                sync_writes: cfg.sync_writes,
                target_prefix: String::new(),
                failure_log: None,
                retry_policy: RetryPolicy::default(),
                cancel: cfg.cancel.clone(),
                io_mode: cfg.io_mode,
                special_file_policy: cfg.special_file_policy,
                events: cfg.events.clone(),
                failure_recorder: failure_recorder.clone(),
                direction: crate::job::subtask::SubtaskDirection::Restore {
                    restore_target: restore_target.clone(),
                    source_base: source_base.clone(),
                    policy: cfg.policy,
                    restore_hardlinks,
                    restore_mtime,
                    remote_copy_chain: Vec::new(),
                },
            };
            let repo_clone = repo.clone();
            let target = local_restore_target.clone();
            let ctrl_dir = repo.ctrl_dir.clone();
            handles.push(thread::spawn(move || {
                run_restore_subtask(&subtask_cfg, &repo_clone, &target, &ctrl_dir)
            }));
        }
        for handle in handles {
            match handle.join() {
                Ok(Ok(stats)) => {
                    subtasks_ok += 1;
                    total_files += stats.files_transferred;
                }
                Ok(Err(e)) => {
                    subtasks_failed += 1;
                    log::error!("aggregated chain restore subtask failed: {e}");
                }
                Err(_) => {
                    subtasks_failed += 1;
                    log::error!("aggregated chain restore subtask panicked");
                }
            }
        }
    }

    Ok((subtasks_ok, subtasks_failed, total_files))
}

fn build_remote_copy_chain(
    cfg: &RestoreJobConfig,
    manifest: &BackupManifest,
    local_copy_root: &PathBuf,
) -> Result<Vec<(DataLocation, PathBuf)>, RestoreJobError> {
    let local_roots = if manifest.chain.len() > 1 {
        resolve_copy_chain(local_copy_root, manifest)?
    } else {
        vec![local_copy_root.clone()]
    };
    let remote_locations = if manifest.chain.len() <= 1 {
        vec![cfg.copy_source.clone()]
    } else {
        if manifest.chain_copies.len() != manifest.chain.len() {
            return Err(RestoreJobError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "manifest copy chain lacks folder names (chain_copies)",
            )));
        }
        let current_folder = manifest.chain_copies.last().cloned().unwrap_or_default();
        let mut locations = Vec::with_capacity(manifest.chain_copies.len());
        for folder in &manifest.chain_copies {
            let location = if folder == &current_folder {
                cfg.copy_source.clone()
            } else {
                remote_sibling_location(&cfg.copy_source, folder)?
            };
            locations.push(location);
        }
        locations
    };
    if local_roots.len() != remote_locations.len() {
        return Err(RestoreJobError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "copy chain length mismatch between local and remote roots",
        )));
    }
    let divisor = cfg.max_concurrent_subtasks.max(1) * local_roots.len().max(1);
    let mut pairs: Vec<(DataLocation, PathBuf)> = local_roots
        .into_iter()
        .zip(remote_locations)
        .map(|(local, remote)| (scale_connections_by(&remote, divisor), local.join("D_REPO")))
        .collect();
    pairs.reverse(); // newest first
    Ok(pairs)
}

fn scale_connections_by(target: &DataLocation, divisor: usize) -> DataLocation {
    let _ = divisor;
    match target {
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            let mut clone = loc.clone();
            clone.connection_count = (clone.connection_count / divisor.max(1)).max(1);
            DataLocation::Nfs(clone)
        }
        other => other.clone(),
    }
}

/// Remove local staging created for a remote copy source.
fn cleanup_remote_staging(cfg: &RestoreJobConfig, local_copy_root: &PathBuf) {
    if matches!(cfg.copy_source, DataLocation::Local(_)) {
        return;
    }
    if std::env::var("FPT_KEEP_TEMP")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        return;
    }
    let name = local_copy_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.starts_with("COPY_") {
        if let Some(parent) = local_copy_root.parent() {
            let parent_name = parent
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if parent_name.starts_with("CHAIN_") {
                let _ = std::fs::remove_dir_all(parent);
            }
        }
    } else if name.starts_with("RESTORE_") {
        let _ = std::fs::remove_dir_all(local_copy_root);
    }
}

/// Keep total remote restore concurrency stable across subtask counts.
///
/// A restore phase may produce one control file (aggregated copies) or many
/// (common copies). Each subtask builds its own target pool from
/// `worker_count`; if we keep that value fixed, a single-subtask restore gets
/// only 1x parallelism while an 8-subtask restore gets 8x. Scale the
/// per-subtask count so the phase still reaches `worker_count * concurrency`
/// total file tasks/connections.
fn restore_subtask_worker_count(
    target: &DataLocation,
    worker_count: usize,
    concurrency: usize,
    subtasks: usize,
) -> usize {
    if target.is_local() {
        return worker_count.max(1);
    }
    let desired_total = worker_count.saturating_mul(concurrency.max(1));
    (desired_total / subtasks.max(1)).clamp(1, 64)
}

/// Scale per-subtask NFS connection pools so that `jobs` concurrent restore
/// subtasks do not open `jobs * nfs_connections` connections in total.
fn scale_target_connections(target: &DataLocation, jobs: usize) -> DataLocation {
    let _ = jobs;
    match target {
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            let mut clone = loc.clone();
            clone.connection_count = (clone.connection_count / jobs.max(1)).max(1);
            DataLocation::Nfs(clone)
        }
        other => other.clone(),
    }
}

/// Stage all ancestors of a remote aggregated copy next to the already-staged
/// current copy, so chain resolution can work on local paths.
fn stage_remote_chain(
    cfg: &RestoreJobConfig,
    current_staging: &PathBuf,
    manifest: &BackupManifest,
    on_demand: bool,
) -> Result<Option<PathBuf>, RestoreJobError> {
    if manifest.chain.len() <= 1 {
        return Ok(None);
    }
    if manifest.chain_copies.len() != manifest.chain.len() {
        return Err(RestoreJobError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "manifest copy chain lacks folder names (chain_copies); recreate the incremental backup",
        )));
    }
    let chain_base = cfg
        .temp_config
        .temp_base
        .join(format!("CHAIN_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&chain_base).map_err(RestoreJobError::Io)?;

    let current_folder = manifest.chain_copies.last().cloned().ok_or_else(|| {
        RestoreJobError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "empty chain_copies",
        ))
    })?;
    let current_dest = chain_base.join(&current_folder);
    std::fs::rename(current_staging, &current_dest).map_err(RestoreJobError::Io)?;

    for folder in &manifest.chain_copies[..manifest.chain_copies.len() - 1] {
        if folder == &current_folder {
            continue;
        }
        let location = remote_sibling_location(&cfg.copy_source, folder)?;
        let dest = chain_base.join(folder);
        download_remote_copy(&location, &dest, on_demand)?;
    }

    Ok(Some(current_dest))
}

#[allow(dead_code)]
fn sibling_sub_path(sub_path: &str, folder: &str) -> String {
    let path = std::path::Path::new(sub_path);
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            parent.join(folder).to_string_lossy().replace('\\', "/")
        }
        _ => folder.to_string(),
    }
}

fn remote_sibling_location(
    location: &DataLocation,
    folder: &str,
) -> Result<DataLocation, RestoreJobError> {
    match location {
        DataLocation::Local(path) => Ok(DataLocation::Local(path.join(folder))),
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            let mut clone = loc.clone();
            clone.sub_path = sibling_sub_path(&loc.sub_path, folder);
            Ok(DataLocation::Nfs(clone))
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(loc) => {
            let mut clone = loc.clone();
            clone.sub_path = sibling_sub_path(&loc.sub_path, folder);
            Ok(DataLocation::Smb(clone))
        }
    }
}

fn download_remote_copy(
    location: &DataLocation,
    dest: &PathBuf,
    on_demand: bool,
) -> Result<(), RestoreJobError> {
    let _ = on_demand;
    let _rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(RestoreJobError::Io)?;
    match location {
        DataLocation::Local(path) => {
            let _ = (path, dest);
            Err(RestoreJobError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "download_remote_copy called with local location",
            )))
        }
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            let scope = if on_demand {
                crate::nfs::download::DownloadScope::MetadataAndIndexes
            } else {
                crate::nfs::download::DownloadScope::Full
            };
            _rt.block_on(crate::nfs::download::download_tree_with_scope(
                loc, dest, scope,
            ))
            .map(|_| ())
            .map_err(|e| RestoreJobError::Io(std::io::Error::other(e)))
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(loc) => {
            let scope = if on_demand {
                crate::smb::download::DownloadScope::MetadataAndIndexes
            } else {
                crate::smb::download::DownloadScope::Full
            };
            _rt.block_on(crate::smb::download::download_tree_with_scope(
                loc, dest, scope,
            ))
            .map(|_| ())
            .map_err(|e| RestoreJobError::Io(std::io::Error::other(e)))
        }
    }
}

fn parse_manifest_source_base(spec: &str) -> PathBuf {
    if spec.starts_with("nfs://") {
        return DataLocation::from_nfs_url(spec)
            .map(|loc| loc.base_path())
            .unwrap_or_else(|_| PathBuf::from(spec));
    }
    if spec.starts_with("smb://") || spec.starts_with("smb:\\\\") {
        return DataLocation::from_smb_url(spec)
            .map(|loc| loc.base_path())
            .unwrap_or_else(|_| PathBuf::from(spec));
    }
    PathBuf::from(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_restore_keeps_per_subtask_workers() {
        let target = DataLocation::Local(PathBuf::from("/tmp/restore"));
        assert_eq!(restore_subtask_worker_count(&target, 8, 8, 1), 8);
        assert_eq!(restore_subtask_worker_count(&target, 8, 8, 8), 8);
    }

    #[cfg(feature = "smb")]
    #[test]
    fn remote_restore_worker_budget_is_stable() {
        let target = DataLocation::Smb(crate::smb::SmbLocation::new("host", "share"));
        assert_eq!(restore_subtask_worker_count(&target, 8, 8, 1), 64);
        assert_eq!(restore_subtask_worker_count(&target, 8, 8, 2), 32);
        assert_eq!(restore_subtask_worker_count(&target, 8, 8, 8), 8);
    }
}
