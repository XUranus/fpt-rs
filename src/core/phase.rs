//! Phase flags shared by backup and restore pipelines.

/// Named flags for post-copy phases.
///
/// This avoids passing several adjacent booleans through backup code.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhaseFlags {
    pub hardlink: bool,
    pub delete: bool,
    pub mtime: bool,
}
