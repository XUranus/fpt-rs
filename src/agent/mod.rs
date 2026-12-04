//! ProtectAgent task protocol and execution.

pub mod client;
pub mod io;
pub mod runtime;
pub mod scheduler;
pub mod spec;
pub mod worker;

pub use client::AgentClient;
pub use runtime::{parse_data_location, run_backup_task, run_restore_task, run_scan_task};
pub use spec::*;
pub use scheduler::Scheduler;
pub use worker::run_worker;
