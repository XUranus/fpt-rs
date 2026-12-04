//! Restore policy shared by the engine and job layers.

/// Policy for handling existing files during restore operations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RestorePolicy {
    /// Replace existing files with restored versions.
    Replace,
    /// Skip existing files.
    Skip,
    /// Keep newer files.
    KeepNewer,
}

impl Default for RestorePolicy {
    fn default() -> Self {
        RestorePolicy::Replace
    }
}

impl RestorePolicy {
    /// Whether a file should be restored based on the policy and timestamps.
    pub fn should_restore(
        &self,
        source_mtime: Option<std::time::SystemTime>,
        target_exists: bool,
        target_mtime: Option<std::time::SystemTime>,
    ) -> bool {
        match self {
            RestorePolicy::Replace => true,
            RestorePolicy::Skip => !target_exists,
            RestorePolicy::KeepNewer => {
                if !target_exists {
                    return true;
                }
                match (source_mtime, target_mtime) {
                    (Some(src), Some(tgt)) => src > tgt,
                    (Some(_), None) => true,
                    (None, Some(_)) => false,
                    (None, None) => true,
                }
            }
        }
    }
}
