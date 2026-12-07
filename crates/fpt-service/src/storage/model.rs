//! FSM domain types and the lease state machine.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Backup,
    Restore,
}

impl Default for Operation {
    fn default() -> Self {
        Operation::Backup
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessMode {
    Local,
    Nfs,
    Smb,
    KernelMount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DataAccess {
    Local {
        path: PathBuf,
    },
    Nfs {
        host: String,
        export: String,
        sub_path: String,
        version: u8,
    },
    Smb {
        host: String,
        share: String,
        sub_path: String,
        username: String,
        secret_ref: String,
    },
    KernelMount {
        spec: String,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RestoreReference {
    #[serde(default)]
    pub protection_id: Option<String>,
    #[serde(default)]
    pub copy_id: Option<String>,
    #[serde(default)]
    pub copy_name: Option<String>,
    #[serde(default)]
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepareRequest {
    pub job_id: String,
    pub protection_id: String,
    pub operation: Operation,
    pub format_tag: String,
    pub type_tag: String,
    #[serde(default)]
    pub access: Vec<AccessMode>,
    #[serde(default)]
    pub capacity_hint: Option<u64>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub client: Option<String>,
    #[serde(default)]
    pub lease_ttl_secs: Option<u64>,
    /// Retention duration for the copy, measured from prepare time. `None`
    /// keeps the copy indefinitely; `Some(0)` makes it GC-eligible immediately.
    #[serde(default)]
    pub retention_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseState {
    Preparing,
    Ready,
    InUse,
    Finalizing,
    Orphaned,
    Released,
    Failed,
}

impl LeaseState {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            LeaseState::Preparing | LeaseState::Ready | LeaseState::InUse | LeaseState::Finalizing
        )
    }

    pub fn can_transition_to(self, next: LeaseState) -> bool {
        use LeaseState::*;
        matches!(
            (self, next),
            (Preparing, Ready)
                | (Preparing, Failed)
                | (Ready, InUse)
                | (Ready, Finalizing)
                | (Ready, Released)
                | (Ready, Failed)
                | (InUse, Finalizing)
                | (InUse, Released)
                | (InUse, Failed)
                | (Finalizing, Released)
                | (Finalizing, Failed)
                | (Orphaned, Released)
                | (Orphaned, Failed)
                | (Failed, Released)
        )
    }
}

impl fmt::Display for LeaseState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            LeaseState::Preparing => "preparing",
            LeaseState::Ready => "ready",
            LeaseState::InUse => "in_use",
            LeaseState::Finalizing => "finalizing",
            LeaseState::Orphaned => "orphaned",
            LeaseState::Released => "released",
            LeaseState::Failed => "failed",
        };
        f.write_str(value)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CapacityPolicy {
    /// Admission quota per repository. For qcow2 this is also the maximum
    /// virtual volume size used by auto-growth.
    pub quota_bytes: Option<u64>,
    /// Grow when filesystem used percentage reaches this value (0 disables).
    pub min_free_percent: u8,
    /// Growth step in bytes.
    pub grow_step_bytes: u64,
    /// Optional cap for automatic growth.
    pub max_repo_bytes: Option<u64>,
}

impl Default for CapacityPolicy {
    fn default() -> Self {
        Self {
            quota_bytes: None,
            min_free_percent: 0,
            grow_step_bytes: 1024 * 1024 * 1024,
            max_repo_bytes: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceLimits {
    pub capacity_bytes: Option<u64>,
    pub max_connections: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            capacity_bytes: None,
            max_connections: 32,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceLease {
    pub lease_id: String,
    #[serde(default)]
    pub operation: Operation,
    #[serde(default)]
    pub read_only: bool,
    pub job_id: String,
    pub protection_id: String,
    pub repo_id: String,
    pub copy_id: String,
    pub copy_name: String,
    pub state: LeaseState,
    pub access: Vec<DataAccess>,
    pub limits: ResourceLimits,
    pub created_at_unix: u64,
    pub expires_at_unix: u64,
    /// Absolute retention deadline. `None` means retain indefinitely.
    #[serde(default)]
    pub retention_until_unix: Option<u64>,
}

impl ResourceLease {
    pub fn is_expired(&self, now_unix: u64) -> bool {
        now_unix >= self.expires_at_unix
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GcReport {
    pub scanned: usize,
    pub destroyed: Vec<String>,
    pub skipped_active: usize,
    pub skipped_not_due: usize,
    pub failures: Vec<GcFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcFailure {
    pub lease_id: String,
    pub error: String,
}

#[derive(Debug)]
pub enum FsmError {
    Io(io::Error),
    NotFound(String),
    InvalidArgument(String),
    InvalidState {
        lease_id: String,
        state: LeaseState,
        operation: &'static str,
    },
    Backend(String),
    Unsupported(String),
    InsufficientCapacity {
        requested: u64,
        available: u64,
    },
}

impl fmt::Display for FsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FsmError::Io(e) => write!(f, "I/O error: {e}"),
            FsmError::NotFound(id) => write!(f, "lease not found: {id}"),
            FsmError::InvalidArgument(s) => write!(f, "invalid argument: {s}"),
            FsmError::InvalidState {
                lease_id,
                state,
                operation,
            } => write!(f, "cannot {operation} lease {lease_id} in state {state}"),
            FsmError::Backend(s) => write!(f, "storage backend error: {s}"),
            FsmError::Unsupported(s) => write!(f, "unsupported operation: {s}"),
            FsmError::InsufficientCapacity {
                requested,
                available,
            } => write!(
                f,
                "insufficient storage capacity: requested {requested} bytes, available {available}"
            ),
        }
    }
}

impl std::error::Error for FsmError {}

impl From<io::Error> for FsmError {
    fn from(e: io::Error) -> Self {
        FsmError::Io(e)
    }
}

pub(crate) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
