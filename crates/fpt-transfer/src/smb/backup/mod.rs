//! SMB backup pipeline, transport, and I/O primitives.

pub(crate) mod delete;
pub(crate) mod hardlink;
pub(crate) mod mtime;
pub(crate) mod phases_impl;
pub(crate) mod restore_ops;
pub(crate) mod transport;
pub(crate) mod writer;

/// Maximum concurrent SMB file copy tasks.
pub(crate) const SMB_TASKS_PER_CONNECTION: usize = 8;
pub(crate) const SMB_MAX_CONCURRENT_TASKS: usize = 32;

pub(crate) fn smb_copy_task_limit(pool_size: usize, configured_tasks: usize) -> usize {
    if configured_tasks > 0 {
        return configured_tasks.clamp(1, SMB_MAX_CONCURRENT_TASKS);
    }
    pool_size
        .max(1)
        .saturating_mul(SMB_TASKS_PER_CONNECTION)
        .min(SMB_MAX_CONCURRENT_TASKS)
}
