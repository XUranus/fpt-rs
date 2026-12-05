//! Generic backup orchestrator that composes source and target transports.
//!
//! This replaces the 9 per-direction files with a single generic pipeline:
//! 1. Connect source
//! 2. Connect target
//! 3. Run copy pipeline (source → target)
//! 4. Run target post-copy phases

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use log::info;

use crate::backup::aggregate::AggregateConfig;
use crate::backup::aio::entry::EntryMapping;
use crate::backup::aio::source::BackupSource;
use crate::backup::aio::target::BackupTarget;
use crate::backup::stats::BackupStats;
use crate::core::io_mode::IoMode;
use crate::core::location::DataLocation;
use crate::core::phase::PhaseFlags;
use crate::core::special_file_policy::SpecialFilePolicy;
use crate::failure::{FailureRecorder, RetryPolicy};

/// Common parameters shared by all backup directions.
pub struct BackupPipelineParams {
    pub control_file: PathBuf,
    pub meta_dir: PathBuf,
    pub ctrl_dir: PathBuf,
    pub source_dir_base: PathBuf,
    pub target_prefix: String,
    pub aggregate_config: AggregateConfig,
    pub copy_buffer_size: usize,
    pub retry_policy: RetryPolicy,
    pub failure_recorder: Option<FailureRecorder>,
    pub stats: Arc<BackupStats>,
    pub phase_flags: PhaseFlags,
    pub cancel: crate::cancel::CancelToken,
    pub io_mode: IoMode,
    pub special_file_policy: SpecialFilePolicy,
    #[cfg(feature = "smb")]
    pub smb_connection_count: usize,
    #[cfg(feature = "smb")]
    pub smb_copy_task_count: usize,
}

/// Spawn a backup thread that connects source and target, runs the copy
/// pipeline, then runs post-copy phases.
///
/// This replaces the 9 per-direction `spawn()` functions with a single
/// generic entry point.
pub fn spawn_backup(
    source_location: DataLocation,
    target_location: DataLocation,
    params: BackupPipelineParams,
    terminate_indicator: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let _terminate_guard = crate::cancel::TerminateGuard(Arc::clone(&terminate_indicator));
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("fpt-backup")
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("backup: failed to build async runtime: {e}");
                terminate_indicator.store(true, Ordering::Relaxed);
                return;
            }
        };

        let stats = std::sync::Arc::clone(&params.stats);
        rt.block_on(async {
            if let Err(e) = run_backup(source_location, target_location, params).await {
                eprintln!("backup failed: {e}");
                stats.inc_files_failed();
            }
        });

        terminate_indicator.store(true, Ordering::Relaxed);
    })
}

/// Run a full backup pipeline: connect → copy → post-copy phases.
async fn run_backup(
    source_location: DataLocation,
    target_location: DataLocation,
    params: BackupPipelineParams,
) -> Result<(), String> {
    // 1. Connect source
    let source = BackupSource::connect(
        &source_location,
        #[cfg(feature = "smb")]
        params.smb_connection_count,
        params.copy_buffer_size,
        params.io_mode,
    )
    .await?;

    // 2. Connect target
    let target = BackupTarget::connect(
        &target_location,
        #[cfg(feature = "smb")]
        params.smb_connection_count,
        params.copy_buffer_size,
        params.io_mode,
    )
    .await?;
    let phase_target = target.clone();

    info!(
        "backup: {} → {}",
        source_location.display_string(),
        target_location.display_string()
    );

    if params.cancel.is_cancelled() {
        return Err("task cancelled".to_string());
    }

    let target_local = target_location.is_local();
    let target_prefix = if target_local {
        PathBuf::new()
    } else {
        PathBuf::from(&params.target_prefix)
    };
    let mapping = if source_location.is_local() {
        EntryMapping::local_to_prefixed_target(
            params.source_dir_base.clone(),
            target_prefix.clone(),
        )
    } else if target_local {
        EntryMapping::remote_to_local()
    } else {
        EntryMapping::remote_to_prefixed_target(target_prefix.clone())
    };

    let max_concurrent_tasks = source
        .concurrency_limit(
            #[cfg(feature = "smb")]
            params.smb_copy_task_count,
            #[cfg(not(feature = "smb"))]
            0,
        )
        .min(target.concurrency_limit(
            #[cfg(feature = "smb")]
            params.smb_copy_task_count,
            #[cfg(not(feature = "smb"))]
            0,
        ))
        .min(32)
        .max(1);

    // 3. Run the shared copy pipeline. Aggregation is a target decorator, so
    // every source/target pair follows exactly the same path.
    let target = crate::backup::aio::aggregation::AggregatingTarget::with_repo_prefix(
        target,
        params.aggregate_config.clone(),
        target_prefix,
    );
    crate::backup::aio::pipeline::run_copy_pipeline(
        params.control_file.clone(),
        params.meta_dir.clone(),
        mapping,
        source,
        target,
        Arc::clone(&params.stats),
        "backup",
        max_concurrent_tasks,
        params.retry_policy,
        params.failure_recorder.clone(),
        params.special_file_policy,
    )
    .await;

    if params.cancel.is_cancelled() {
        return Err("task cancelled".to_string());
    }

    // 4. Run post-copy phases
    phase_target
        .run_post_copy_phases(
            &params.ctrl_dir,
            &params.source_dir_base,
            &params.target_prefix,
            params.phase_flags,
            params.retry_policy,
            params.failure_recorder.as_ref(),
        )
        .await;

    info!("backup: complete");
    Ok(())
}
