//! ProtectAgent task protocol and execution.

pub mod client;
pub mod events;
pub mod io;
pub mod plugin;
pub mod runtime;
pub mod scheduler;
pub mod spec;
pub mod system;
pub mod worker;

pub use client::AgentClient;
pub use runtime::{parse_data_location, run_backup_task, run_restore_task, run_scan_task};
pub use scheduler::Scheduler;
pub use plugin::{FileBackupPlugin, FileRestorePlugin, FileScanPlugin, Plugin, PluginContext, PluginRegistry};
pub use spec::*;
pub use worker::run_worker;
