//! JSON/status file helpers shared by the server and agent.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use serde::{de::DeserializeOwned, Serialize};

use crate::agent::spec::TaskStatusSnapshot;

pub fn open_log_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

pub fn write_status_file(path: &Path, snapshot: &TaskStatusSnapshot) -> io::Result<()> {
    write_json_file(path, snapshot)
}

pub fn write_json_file<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Write atomically so readers never observe a partially written status file.
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "status".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    let mut file = File::create(&tmp)?;
    serde_json::to_writer_pretty(&mut file, value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

pub fn read_json_file<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    let file = File::open(path)?;
    serde_json::from_reader(file).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::spec::{TaskKind, TaskRequest, TaskState, TaskStats};
    use std::path::PathBuf;

    fn snapshot() -> TaskStatusSnapshot {
        TaskStatusSnapshot {
            uuid: "test".into(),
            kind: TaskKind::Scan,
            state: TaskState::Completed,
            pid: Some(1),
            created_at: "now".into(),
            started_at: None,
            finished_at: None,
            message: None,
            exit_code: Some(0),
            stats: TaskStats::None,
            request: TaskRequest::Scan(crate::agent::spec::ScanTaskSpec {
                source: "/".into(),
                agent_url: None,
                ctrl_dir: PathBuf::from("/tmp/c"),
                meta_dir: PathBuf::from("/tmp/m"),
                temp_dir: PathBuf::from("/tmp"),
                workers: 8,
                writers: 1,
                follow_symlinks: false,
                scan_hidden: false,
                max_depth: None,
                scan_acl: false,
                scan_xattrs: false,
                scan_hardlinks: false,
                skip_block_devices: true,
                skip: Vec::new(),
                filters: Default::default(),
                prev_meta_dir: None,
                shard: false,
                shard_num: 16,
                shard_max_entries_copy: None,
                shard_max_entries_other: None,
                shard_max_size: None,
                smb_query_buffer_mb: 8,
                nfs_connections: 32,
                nfs_uid: None,
                nfs_gid: None,
                stats_only: false,
                failure_log_format: None,
                retry: Default::default(),
                event_callback: None,
                verbose: 0,
            }),
        }
    }

    #[test]
    fn status_write_is_atomic_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        write_status_file(&path, &snapshot()).unwrap();
        let read: TaskStatusSnapshot = read_json_file(&path).unwrap();
        assert_eq!(read.uuid, "test");
        assert_eq!(read.state, TaskState::Completed);
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());
    }
}
