//! Local filesystem backup pipeline (BIO — blocking I/O).
//!
//! This module contains the local-to-local backup implementation using
//! OS threads and `std::fs`. It is the BIO counterpart to the AIO pipelines
//! in [`crate::backup::aio`] which handle NFS/SMB transports.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;

use crate::backup::aggregate::AggregateConfig;
use crate::backup::stats::BackupStats;
use crate::backup::SharedState;
use crate::core::phase::PhaseFlags;
use crate::core::special_file_policy::SpecialFilePolicy;
use crate::failure::{FailureRecorder, RetryPolicy};

pub(crate) mod delete;
pub(crate) mod hardlink;
pub(crate) mod local_block;
pub(crate) mod local_copy;
pub(crate) mod local_executor;
pub(crate) mod local_metadata;
pub(crate) mod mtime;
pub(crate) mod phases;
pub(crate) mod phases_impl;
pub(crate) mod restore_ops;

/// Spawn a local-to-local backup pipeline using blocking BIO threads.
pub(crate) fn spawn_local_backup_pipeline(
    control_file: PathBuf,
    source_dir_base: PathBuf,
    target_dir_base: PathBuf,
    meta_dir: PathBuf,
    ctrl_dir: PathBuf,
    worker_count: usize,
    copy_buffer_size: usize,
    sync_writes: bool,
    retry_policy: RetryPolicy,
    failure_recorder: Option<FailureRecorder>,
    aggregate_config: AggregateConfig,
    special_file_policy: SpecialFilePolicy,
    phase_flags: PhaseFlags,
    _shared_state: Arc<SharedState>,
    stats: Arc<BackupStats>,
    terminate_indicator: Arc<AtomicBool>,
    cancel: crate::cancel::CancelToken,
) -> thread::JoinHandle<()> {
    local_copy::spawn_local_common_copy_pipeline(
        control_file,
        source_dir_base,
        target_dir_base,
        meta_dir,
        ctrl_dir,
        worker_count,
        copy_buffer_size,
        sync_writes,
        retry_policy,
        failure_recorder,
        aggregate_config,
        special_file_policy,
        phase_flags,
        stats,
        terminate_indicator,
        cancel,
    )
}
