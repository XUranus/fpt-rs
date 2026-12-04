//! Filesystem and block-space management for ProtectServer.
//!
//! The FSM owns storage resources and leases. It does not execute backup or
//! restore work; it only prepares/retires resources and exposes the access
//! endpoints that ProtectAgent consumers.

mod backend;
mod command;
mod dir;
mod managed;
mod manager;
mod model;
mod nfs;
mod qcow2;
mod smb;
mod store;

pub use backend::{PreparedResource, StorageBackend, Usage};
pub use dir::DirBackend;
pub use manager::FsManager;
pub use managed::ManagedBackend;
pub use nfs::{NfsExportBackend, NfsExportConfig, NfsExportSet};
pub use qcow2::{Qcow2Access, Qcow2Backend, Qcow2Config};
pub use smb::{SmbShareBackend, SmbShareConfig, SmbShareSet};
pub use store::{JsonLeaseStore, LeaseRecord, LeaseStore, MemoryLeaseStore};
pub use model::{
    AccessMode, DataAccess, FsmError, GcFailure, GcReport, LeaseState, Operation, PrepareRequest,
    ResourceLease, ResourceLimits, RestoreReference,
};
