//! Filesystem and block-space management for ProtectServer.
//!
//! The FSM owns storage resources and leases. It does not execute backup or
//! restore work; it only prepares/retires resources and exposes the access
//! endpoints that ProtectAgent consumers.

mod backend;
pub mod client;
mod command;
mod dir;
pub mod http;
mod handle;
mod managed;
mod manager;
mod model;
mod nfs;
mod qcow2;
mod quota;
mod smb;
mod store;

pub use backend::{PreparedResource, StorageBackend, Usage};
pub use dir::DirBackend;
pub use client::FsClient;
pub use handle::FsHandle;
pub use manager::FsManager;
pub use managed::ManagedBackend;
pub use nfs::{NfsExportBackend, NfsExportConfig, NfsExportSet};
pub use qcow2::{Qcow2Access, Qcow2Backend, Qcow2Config};
pub use quota::ProjectQuota;
pub use smb::{SmbShareBackend, SmbShareConfig, SmbShareSet};
pub use store::{JsonLeaseStore, LeaseRecord, LeaseStore, MemoryLeaseStore};
pub use model::{
    AccessMode, CapacityPolicy, DataAccess, FsmError, GcFailure, GcReport, LeaseState, Operation, PrepareRequest,
    ResourceLease, ResourceLimits, RestoreReference,
};
