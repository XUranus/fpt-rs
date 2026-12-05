//! I/O engine selection for transfer endpoints.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Which I/O engine to prefer for local filesystem endpoints.
///
/// NFS and SMB endpoints always use their asynchronous clients. The mode
/// controls whether local VFS operations use the dedicated blocking engine or
/// the async blocking adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IoMode {
    /// Use BIO for local-to-local copies and the default async facade for
    /// mixed local/remote copies.
    #[default]
    Auto,
    /// Use the dedicated blocking VFS thread pool for local endpoints.
    Bio,
    /// Use the async facade for local endpoints, including local-to-local.
    Aio,
}

impl FromStr for IoMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "bio" => Ok(Self::Bio),
            "aio" => Ok(Self::Aio),
            other => Err(format!(
                "invalid io mode {other:?}; expected auto, bio, or aio"
            )),
        }
    }
}

impl std::fmt::Display for IoMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::Bio => "bio",
            Self::Aio => "aio",
        })
    }
}
