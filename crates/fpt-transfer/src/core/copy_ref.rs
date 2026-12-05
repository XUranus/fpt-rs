//! Reference to an existing backup copy (local path or remote URL).

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::core::location::DataLocation;

/// A reference to a backup copy used as an incremental base.
///
/// The value is stored as the user supplied string (`/backup/COPY_...`,
/// `nfs://...`, or `smb://...`) so it remains JSON/CLI compatible with the
/// previous `PathBuf` field.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CopyRef(String);

impl CopyRef {
    pub fn new(spec: impl Into<String>) -> Self {
        Self(spec.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_remote(&self) -> bool {
        self.0.starts_with("nfs://")
            || self.0.starts_with(r"smb:\\")
            || self.0.starts_with("smb://")
    }

    pub fn local_path(&self) -> Option<PathBuf> {
        if self.is_remote() {
            None
        } else {
            Some(PathBuf::from(&self.0))
        }
    }

    pub fn to_data_location(&self) -> Result<DataLocation, String> {
        if self.0.starts_with("nfs://") {
            DataLocation::from_nfs_url(&self.0)
        } else if self.0.starts_with("smb://") || self.0.starts_with(r"smb:\\") {
            DataLocation::from_smb_url(&self.0)
        } else {
            Ok(DataLocation::Local(PathBuf::from(&self.0)))
        }
    }

    /// Folder name of the copy root (`COPY_AGGR_FULL_<uuid>` etc.).
    pub fn folder_name(&self) -> Option<String> {
        match self.to_data_location().ok()? {
            DataLocation::Local(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()),
            #[cfg(feature = "nfs")]
            DataLocation::Nfs(loc) => Path::new(&loc.sub_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned()),
            #[cfg(feature = "smb")]
            DataLocation::Smb(loc) => Path::new(&loc.sub_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned()),
        }
    }
}

impl FromStr for CopyRef {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.trim().is_empty() {
            return Err("incremental base must not be empty".to_string());
        }
        Ok(Self::new(s))
    }
}

impl From<PathBuf> for CopyRef {
    fn from(path: PathBuf) -> Self {
        Self::new(path.to_string_lossy().into_owned())
    }
}

impl From<&Path> for CopyRef {
    fn from(path: &Path) -> Self {
        Self::new(path.to_string_lossy().into_owned())
    }
}

impl fmt::Display for CopyRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
