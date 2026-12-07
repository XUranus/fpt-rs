//! ProtectManager domain types.

use serde::{Deserialize, Serialize};

use crate::auth::Role;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub address: String,
    pub agent_url: String,
    pub status: String,
    pub hostname: String,
    pub os: String,
    pub os_version: String,
    pub arch: String,
    pub cpu_model: String,
    pub cpu_count: u32,
    pub memory_bytes: u64,
    pub created_at_unix: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateHost {
    pub name: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub agent_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateHost {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub agent_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Protection {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub protection_type: String,
    pub source: String,
    pub target: String,
    pub format: String,
    pub retention_secs: Option<u64>,
    pub enabled: bool,
    #[serde(default)]
    pub auto_index: bool,
    pub created_at_unix: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateProtection {
    pub host_id: String,
    pub name: String,
    #[serde(default = "default_protection_type")]
    pub protection_type: String,
    pub source: String,
    #[serde(default)]
    pub target: String,
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default)]
    pub retention_secs: Option<u64>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_index: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateProtection {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub protection_type: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub retention_secs: Option<Option<u64>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub auto_index: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateSla {
    #[serde(default)]
    pub interval_secs: Option<u64>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sla {
    pub id: String,
    pub protection_id: String,
    pub interval_secs: u64,
    pub enabled: bool,
    pub last_run_unix: Option<u64>,
    pub next_run_unix: u64,
    pub created_at_unix: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateSla {
    pub protection_id: String,
    pub interval_secs: u64,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Start one interval from now (default) or make it immediately due.
    #[serde(default)]
    pub start_immediately: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub protection_id: String,
    pub group_id: String,
    pub source: String,
    pub agent_url: String,
    pub format: String,
    pub copy_type: String,
    pub mount_point: String,
    pub kind: String,
    pub state: String,
    pub message: String,
    #[serde(default)]
    pub index_on_complete: bool,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CopyIndexRecord {
    pub protection_id: String,
    pub copy_id: String,
    pub copy_name: String,
    pub state: String,
    pub index_id: String,
    pub schema: u32,
    pub dirs: u64,
    pub files: u64,
    pub entries: u64,
    pub bytes: u64,
    pub indexed_at_unix: Option<u64>,
    pub error: String,
}

/// A structured, user-facing event reported by an Agent for a job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobEvent {
    pub seq: i64,
    pub at: String,
    pub label: String,
    pub params: serde_json::Value,
    /// 0 = success/info, -1 = failure, 1 = warning.
    pub level: i32,
}

fn default_true() -> bool {
    true
}

fn default_format() -> String {
    "common".to_string()
}

fn default_protection_type() -> String {
    "fileset".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub username: String,
    pub role: Role,
    pub enabled: bool,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateUser {
    pub username: String,
    pub password: String,
    #[serde(default = "default_role")]
    pub role: Role,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateUser {
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub role: Option<Role>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

fn default_role() -> Role {
    Role::Operator
}
