//! Backward-compatible re-export of [`crate::core::location`].
//!
//! New code should import `fpt::core::location::DataLocation` (or the
//! `fpt::job::DataLocation` re-export) rather than depending on this shim.

pub use crate::core::location::*;
