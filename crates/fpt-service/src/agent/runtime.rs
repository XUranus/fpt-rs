//! Task execution for the ProtectAgent.

use std::path::PathBuf;
use std::time::Duration;

use crate::agent::spec::{
    BackupFormatArg, BackupTaskSpec, RestoreTaskSpec, ScanTaskSpec, TaskRequest, TaskStats,
};
use crate::backup::aggregate::AggregateConfig;
use crate::cancel::CancelToken;
use crate::failure::{failure_file_path, FailureLogConfig, FailureLogFormat};
use crate::job::{
    BackupJobConfig, BackupRestoreJob, DataLocation, FileBackupJob, FileRestoreJob,
    RestoreJobConfig, ScanConfig, TaskEventHook, TempRepoConfig,
};
use crate::local::Scanner;
use crate::scanner::ScanOption;

pub fn run_request(
    request: &TaskRequest,
    cancel: &CancelToken,
    events: Option<&TaskEventHook>,
) -> Result<TaskStats, Box<dyn std::error::Error>> {
    crate::agent::plugin::PluginRegistry::with_builtins().run(request, cancel, events)
}

pub fn run_scan_task(
    spec: &ScanTaskSpec,
    cancel: &CancelToken,
    events: Option<&TaskEventHook>,
) -> Result<TaskStats, Box<dyn std::error::Error>> {
    let location = parse_data_location(
        &spec.source,
        spec.nfs_connections,
        spec.nfs_uid,
        spec.nfs_gid,
    )?;
    let retry_policy = spec.retry.build();
    let mut scan_option = ScanOption::new(spec.ctrl_dir.clone(), spec.meta_dir.clone())
        .worker_count(spec.workers)
        .writer_count(spec.writers)
        .temp_dir(spec.temp_dir.clone())
        .follow_symlinks(spec.follow_symlinks)
        .scan_hidden(spec.scan_hidden)
        .max_depth(spec.max_depth)
        .scan_acl(spec.scan_acl)
        .scan_xattrs(spec.scan_xattrs)
        .scan_hardlinks(spec.scan_hardlinks)
        .skip_block_devices(spec.skip_block_devices)
        .skip_entries(spec.skip.clone())
        .prev_meta_dir(spec.prev_meta_dir.clone())
        .enable_sharding(spec.shard)
        .shard_num(spec.shard_num)
        .control_path(
            location.control_path_base(),
            location.logical_source_root(),
            location.kind_name().to_string(),
        )
        .path_filters(spec.filters.compile()?)
        .retry_policy(retry_policy)
        .cancel(cancel.clone())
        .stats_only(spec.stats_only);
    if let Some(max_entries) = spec.shard_max_entries_copy {
        scan_option = scan_option.shard_max_entries_copy(max_entries);
    }
    if let Some(max_entries) = spec.shard_max_entries_other {
        scan_option = scan_option.shard_max_entries_other(max_entries);
    }
    if let Some(max_size) = spec.shard_max_size {
        scan_option = scan_option.shard_max_size(max_size);
    }
    if let Some(format) = spec.failure_log_format {
        let format: FailureLogFormat = format.into();
        let path = failure_file_path(&spec.ctrl_dir, "SCAN_FAILURE", format);
        scan_option = scan_option.failure_log(Some(FailureLogConfig::new(path, format)));
    }

    match location {
        DataLocation::Local(path) => {
            if !path.exists() {
                return Err(format!("source path does not exist: {}", path.display()).into());
            }
            if !path.is_dir() {
                return Err(format!("source path is not a directory: {}", path.display()).into());
            }
            let mut scanner = Scanner::new(scan_option);
            scanner.enqueue_path(path)?;
            let running = scanner.start()?;
            let mut last_emit = std::time::Instant::now();
            while !running.complete() {
                if let Some(hook) = events {
                    if last_emit.elapsed() >= Duration::from_secs(2) {
                        let progress = running.stats();
                        hook.emit(
                            "scan_progress",
                            serde_json::json!({
                                "files": progress.tot_files,
                                "dirs": progress.tot_dirs,
                                "bytes": progress.tot_size,
                            }),
                        );
                        last_emit = std::time::Instant::now();
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            let snap = running.stats();
            running.wait();
            if cancel.is_cancelled() {
                return Err("task cancelled".into());
            }
            if let Some(hook) = events {
                hook.emit(
                    "scan_completed",
                    serde_json::json!({
                        "files": snap.tot_files,
                        "dirs": snap.tot_dirs,
                        "bytes": snap.tot_size,
                        "failed_files": snap.failed_files,
                        "failed_dirs": snap.failed_dirs,
                    }),
                );
            }
            Ok(TaskStats::Scan {
                total_files: snap.tot_files,
                total_dirs: snap.tot_dirs,
                total_size_bytes: snap.tot_size,
                failed_files: snap.failed_files,
                failed_dirs: snap.failed_dirs,
            })
        }
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("fpt-fptserver-scan-nfs")
                .build()?;
            let (total_files, total_dirs, total_size_bytes, failed_files, failed_dirs) =
                rt.block_on(crate::nfs::scanner::run_nfs_scan(&loc, scan_option))?;
            Ok(TaskStats::Scan {
                total_files,
                total_dirs,
                total_size_bytes,
                failed_files,
                failed_dirs,
            })
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(loc) => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("fpt-fptserver-scan-smb")
                .build()?;
            let (total_files, total_dirs, total_size_bytes, failed_files, failed_dirs) =
                rt.block_on(crate::smb::scanner::run_smb_scan(&loc, scan_option))?;
            Ok(TaskStats::Scan {
                total_files,
                total_dirs,
                total_size_bytes,
                failed_files,
                failed_dirs,
            })
        }
    }
}

pub fn run_backup_task(
    spec: &BackupTaskSpec,
    _cancel: &CancelToken,
    events: Option<&TaskEventHook>,
) -> Result<TaskStats, Box<dyn std::error::Error>> {
    let source = parse_data_location(
        &spec.source,
        spec.nfs_connections,
        spec.nfs_uid,
        spec.nfs_gid,
    )?;
    let target = parse_data_location(
        &spec.target,
        spec.nfs_connections,
        spec.nfs_uid,
        spec.nfs_gid,
    )?;
    let retry_policy = spec.retry.build();
    let aggregate_enabled =
        matches!(spec.format, BackupFormatArg::Aggregated) || spec.aggregate.enabled;
    let permanent_incremental = spec.incremental_base.is_some() && !aggregate_enabled;
    if permanent_incremental && !target.is_local() {
        return Err(
            "permanent incremental backups currently require a local target (repoclone)".into(),
        );
    }
    let aggregate_config = if aggregate_enabled {
        AggregateConfig::enabled()
            .layout(spec.aggregate.layout.into())
            .max_blob_size(spec.aggregate.blob_size_mb * 1024 * 1024)
            .file_threshold(spec.aggregate.threshold_kb * 1024)
            .shard_count(spec.aggregate.shard_count)
    } else {
        AggregateConfig::default()
    };
    let scan_config = ScanConfig {
        worker_count: spec.scan_workers,
        writer_count: spec.scan_writers,
        prev_meta_dir: None,
        enable_aggregation: aggregate_enabled,
        scan_hidden: false,
        follow_symlinks: false,
        scan_acl: true,
        scan_xattrs: true,
        scan_hardlinks: !aggregate_enabled,
        skip_block_devices: true,
        skip_entries: Vec::new(),
        max_aggregate_blob_size: spec.aggregate.blob_size_mb * 1024 * 1024,
        aggregate_file_threshold: spec.aggregate.threshold_kb * 1024,
        failure_log: None,
        retry_policy,
        path_filters: spec.scan_filters.compile()?,
        cancel: _cancel.clone(),
        events: events.cloned(),
    };
    let config = BackupJobConfig {
        source,
        target,
        format_tag: match spec.format {
            BackupFormatArg::Common => "COMMON".to_string(),
            BackupFormatArg::Aggregated => "AGGR".to_string(),
        },
        type_tag: if spec.incremental_base.is_some() {
            "INC".to_string()
        } else {
            "FULL".to_string()
        },
        temp_config: TempRepoConfig::new(spec.temp_dir.clone()),
        scan_config,
        aggregate_config,
        enable_hardlink: (spec.hardlink || permanent_incremental) && !aggregate_enabled,
        enable_delete: (spec.delete || permanent_incremental) && !aggregate_enabled,
        enable_mtime: (spec.mtime || permanent_incremental) && !aggregate_enabled,
        max_concurrent_subtasks: spec.jobs,
        worker_count: spec.workers,
        sync_writes: spec.sync,
        verify: spec.verify,
        resume_copy: spec.resume.clone(),
        copy_name: spec.copy_name.clone(),
        #[cfg(feature = "smb")]
        smb_connection_count: spec.smb_connections.max(1),
        #[cfg(feature = "smb")]
        smb_copy_task_count: spec.smb_copy_tasks,
        copy_buffer_size: (spec.buffer_size_kb * 1024).clamp(256 * 1024, 4 * 1024 * 1024),
        failure_log_format: spec.failure_log_format.map(Into::into),
        retry_policy,
        incremental_base: spec.incremental_base.clone(),
        verbose: spec.verbose,
        cancel: _cancel.clone(),
        io_mode: spec.io_mode,
        special_file_policy: spec.special_file_policy,
        events: events.cloned(),
    };
    let result = FileBackupJob::new(config).run()?;
    Ok(TaskStats::Transfer {
        total_files: result.total_files,
        total_dirs: result.total_dirs,
        total_bytes: result.total_bytes,
        failed_files: 0,
        failed_dirs: 0,
        subtasks_ok: result.subtasks_ok,
        subtasks_failed: result.subtasks_failed,
    })
}

pub fn run_restore_task(
    spec: &RestoreTaskSpec,
    _cancel: &CancelToken,
) -> Result<TaskStats, Box<dyn std::error::Error>> {
    let copy_source = parse_data_location(
        &spec.copy_source,
        spec.nfs_connections,
        spec.nfs_uid,
        spec.nfs_gid,
    )?;
    let restore_target = parse_data_location(
        &spec.target,
        spec.nfs_connections,
        spec.nfs_uid,
        spec.nfs_gid,
    )?;
    let config = RestoreJobConfig {
        copy_source,
        restore_target,
        policy: spec.policy.into(),
        restore_hardlinks: spec.hardlinks,
        restore_mtime: spec.mtime,
        sync_writes: spec.sync,
        verify: spec.verify,
        worker_count: spec.workers,
        temp_config: TempRepoConfig::new(spec.temp_dir.clone()),
        max_concurrent_subtasks: spec.jobs,
        fine_grain_paths: spec.paths.clone(),
        cancel: _cancel.clone(),
        io_mode: spec.io_mode,
        special_file_policy: spec.special_file_policy,
    };
    let result = FileRestoreJob::new(config).run()?;
    Ok(TaskStats::Transfer {
        total_files: result.total_files,
        total_dirs: result.total_dirs,
        total_bytes: result.total_bytes,
        failed_files: 0,
        failed_dirs: 0,
        subtasks_ok: result.subtasks_ok,
        subtasks_failed: result.subtasks_failed,
    })
}

pub fn parse_data_location(
    spec: &str,
    connections: usize,
    uid: Option<u32>,
    gid: Option<u32>,
) -> Result<DataLocation, Box<dyn std::error::Error>> {
    if spec.starts_with("nfs://") {
        #[cfg(feature = "nfs")]
        {
            let mut loc = crate::nfs::NfsLocation::from_url(spec)?.connection_count(connections);
            let default_uid = if loc.uid == 0 {
                #[cfg(unix)]
                {
                    unsafe { libc::geteuid() as u32 }
                }
                #[cfg(not(unix))]
                {
                    0u32
                }
            } else {
                loc.uid
            };
            let default_gid = if loc.gid == 0 {
                #[cfg(unix)]
                {
                    unsafe { libc::getegid() as u32 }
                }
                #[cfg(not(unix))]
                {
                    0u32
                }
            } else {
                loc.gid
            };
            loc = loc.credentials(uid.unwrap_or(default_uid), gid.unwrap_or(default_gid));
            Ok(DataLocation::nfs(loc))
        }
        #[cfg(not(feature = "nfs"))]
        {
            let _ = (connections, uid, gid);
            Err("NFS support not compiled in. Rebuild with --features nfs".into())
        }
    } else if spec.starts_with("smb://") || spec.starts_with(r"smb:\\") {
        #[cfg(feature = "smb")]
        {
            let _ = (connections, uid, gid);
            Ok(DataLocation::smb(crate::smb::SmbLocation::from_url(spec)?))
        }
        #[cfg(not(feature = "smb"))]
        {
            let _ = (connections, uid, gid);
            Err("SMB support not compiled in. Rebuild with --features smb".into())
        }
    } else {
        let _ = (connections, uid, gid);
        Ok(DataLocation::local(PathBuf::from(spec)))
    }
}
