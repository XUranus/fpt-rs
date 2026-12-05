//! Domain types used by the transfer layer.

pub use fpt_core::{control_files, phase, policy, repo, stats};

pub mod location;

pub mod copy_ref;
pub use copy_ref::CopyRef;

pub mod io_mode;
pub use io_mode::IoMode;

pub mod special_file_policy;
pub use special_file_policy::SpecialFilePolicy;
