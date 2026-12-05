//! Policy for FIFOs, sockets, devices, and other non-regular files.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// How transfer engines handle special files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpecialFilePolicy {
    /// Fail the file/subtask when a special file cannot be preserved.
    Fail,
    /// Skip special files without failing the subtask.
    Skip,
    /// Preserve metadata only. Recreate the node when the target supports it.
    #[default]
    MetadataOnly,
}

impl FromStr for SpecialFilePolicy {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "fail" => Ok(Self::Fail),
            "skip" => Ok(Self::Skip),
            "metadata-only" | "metadata_only" | "metadataonly" => Ok(Self::MetadataOnly),
            other => Err(format!(
                "invalid special-file policy {other:?}; expected fail, skip, or metadata-only"
            )),
        }
    }
}

impl std::fmt::Display for SpecialFilePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Fail => "fail",
            Self::Skip => "skip",
            Self::MetadataOnly => "metadata-only",
        })
    }
}
