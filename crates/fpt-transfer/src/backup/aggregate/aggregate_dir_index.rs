//! Directory-level aggregate index.
//!
//! The on-disk format is the same immutable binary format used by the shard
//! layout. SQLite is intentionally not used here: it requires local file
//! locking and cannot safely live on NFS/SMB.

use std::path::Path;

use crate::backup::aggregate::aggregate_index::{encode_blobs, AggregateIndex};
use crate::backup::aggregate::{AggregateBlobMeta, AggregateRestoreInfo};

pub const BINARY_DIR_INDEX_FILE_NAME: &str = "AGGREGATE_INDEX.bidx";

pub fn write_dir_index(path: &Path, blobs: &[AggregateBlobMeta]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = encode_blobs(blobs).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn read_dir_index(
    path: &Path,
    relative_path: &str,
) -> Result<Option<AggregateRestoreInfo>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let index = AggregateIndex::open(path).map_err(|e| e.to_string())?;
    index.query_file(relative_path).map_err(|e| e.to_string())
}
