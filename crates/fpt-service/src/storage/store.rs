//! Durable lease storage.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::storage::backend::PreparedResource;
use crate::storage::model::{FsmError, ResourceLease};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaseRecord {
    pub lease: ResourceLease,
    pub resource: PreparedResource,
}

/// Persistence boundary for leases.
pub trait LeaseStore: Send + Sync {
    fn load_all(&self) -> Result<Vec<LeaseRecord>, FsmError>;
    fn save(&self, record: &LeaseRecord) -> Result<(), FsmError>;
    fn remove(&self, lease_id: &str) -> Result<(), FsmError>;
}

#[derive(Default)]
pub struct MemoryLeaseStore {
    records: Mutex<HashMap<String, LeaseRecord>>,
}

impl LeaseStore for MemoryLeaseStore {
    fn load_all(&self) -> Result<Vec<LeaseRecord>, FsmError> {
        let records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(records.values().cloned().collect())
    }

    fn save(&self, record: &LeaseRecord) -> Result<(), FsmError> {
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        records.insert(record.lease.lease_id.clone(), record.clone());
        Ok(())
    }

    fn remove(&self, lease_id: &str) -> Result<(), FsmError> {
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        records.remove(lease_id);
        Ok(())
    }
}

/// JSON-file lease store: one `<lease_id>.json` per lease.
pub struct JsonLeaseStore {
    dir: PathBuf,
}

impl JsonLeaseStore {
    pub fn new(state_dir: impl Into<PathBuf>) -> Result<Self, FsmError> {
        let dir = state_dir.into().join("leases");
        fs::create_dir_all(&dir)?;
        let dir = dir.canonicalize()?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn lease_path(&self, lease_id: &str) -> Result<PathBuf, FsmError> {
        validate_lease_id(lease_id)?;
        Ok(self.dir.join(format!("{lease_id}.json")))
    }
}

impl LeaseStore for JsonLeaseStore {
    fn load_all(&self) -> Result<Vec<LeaseRecord>, FsmError> {
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    log::warn!("skip unreadable FSM lease entry: {err}");
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match read_record(&path) {
                Ok(record) => records.push(record),
                Err(err) => log::warn!("skip invalid FSM lease {}: {err}", path.display()),
            }
        }
        records.sort_by_key(|record| (record.lease.created_at_unix, record.lease.lease_id.clone()));
        Ok(records)
    }

    fn save(&self, record: &LeaseRecord) -> Result<(), FsmError> {
        let path = self.lease_path(&record.lease.lease_id)?;
        write_record(&path, record)
    }

    fn remove(&self, lease_id: &str) -> Result<(), FsmError> {
        let path = self.lease_path(lease_id)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(FsmError::Io(err)),
        }
    }
}

fn read_record(path: &Path) -> Result<LeaseRecord, FsmError> {
    let file = File::open(path)?;
    serde_json::from_reader(file)
        .map_err(|err| FsmError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err)))
}

fn write_record(path: &Path, record: &LeaseRecord) -> Result<(), FsmError> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "lease".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    let mut file = File::create(&tmp)?;
    serde_json::to_writer_pretty(&mut file, record)
        .map_err(|err| FsmError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err)))?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

fn validate_lease_id(lease_id: &str) -> Result<(), FsmError> {
    if lease_id.is_empty()
        || lease_id == "."
        || lease_id == ".."
        || lease_id.contains(['/', '\\'])
    {
        return Err(FsmError::InvalidArgument(format!(
            "invalid lease id: {lease_id:?}"
        )));
    }
    Ok(())
}
