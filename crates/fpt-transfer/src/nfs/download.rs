//! Download an NFS backup copy into a local staging directory.
//!
//! Restore currently consumes a local copy layout (D_REPO/M_REPO/C_REPO). For
//! remote copies we stage the whole copy locally first. This is intentionally
//! simple and correct; a future optimization can stream metadata only and read
//! data lazily.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nfs3_client::nfs3_types::nfs3::{nfs_fh3, Nfs3Result, READ3args};
use tokio::sync::mpsc;

use crate::failure::RetryPolicy;
use crate::nfs::backup::reader::{new_file_handle_cache, resolve_path, FileHandleCache};
use crate::nfs::connection::NfsConnectionPool;
use crate::nfs::scanner::NfsScanner;
use crate::nfs::{NfsError, NfsLocation};
use crate::scanner::metadata::FileMeta;
use crate::scanner::models::DirBatchScanResult;
use crate::scanner::options::ScanOption;

const DOWNLOAD_CHUNK: u32 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadScope {
    Full,
    /// Download everything except D_REPO data (manifest, M_REPO, C_REPO).
    MetadataOnly,
    /// Metadata + aggregate index files, but no D_REPO file data/blobs.
    MetadataAndIndexes,
}

#[derive(Debug, Default, Clone)]
pub struct DownloadStats {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub bytes: u64,
}

/// Recursively download the NFS location into `dest`.
pub async fn download_tree(location: &NfsLocation, dest: &Path) -> Result<DownloadStats, String> {
    download_tree_with_scope(location, dest, DownloadScope::Full).await
}

/// Download a single file relative to the NFS location root.
pub async fn download_single(
    location: &NfsLocation,
    rel_path: &str,
    dest: &Path,
) -> Result<(), String> {
    let pool = NfsConnectionPool::new(location)
        .await
        .map_err(|e| format!("NFS connect failed: {e}"))?;
    let root_fh = pool.root_fh();
    let cache = new_file_handle_cache();
    let fh = resolve_path(&pool, &cache, rel_path, &root_fh)
        .await
        .map_err(|e| format!("resolve {rel_path}: {e}"))?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut out = std::fs::File::create(dest).map_err(|e| format!("create {:?}: {e}", dest))?;
    let mut offset = 0u64;
    loop {
        let res = {
            let mut conn = pool.acquire().await;
            conn.read(&READ3args {
                file: fh.clone(),
                offset,
                count: DOWNLOAD_CHUNK,
            })
            .await
        };
        match res {
            Ok(Nfs3Result::Ok(ok)) => {
                let data = ok.data.0.as_ref();
                if data.is_empty() {
                    break;
                }
                use std::io::Write;
                out.write_all(data)
                    .map_err(|e| format!("write {:?}: {e}", dest))?;
                offset += data.len() as u64;
                if ok.eof {
                    break;
                }
            }
            Ok(Nfs3Result::Err((stat, _))) => {
                return Err(format!("read {rel_path}: NFS error {stat:?}"))
            }
            Err(e) => return Err(format!("read {rel_path}: {e}")),
        }
    }
    Ok(())
}

pub async fn download_tree_with_scope(
    location: &NfsLocation,
    dest: &Path,
    scope: DownloadScope,
) -> Result<DownloadStats, String> {
    let pool = Arc::new(
        NfsConnectionPool::new(location)
            .await
            .map_err(|e| format!("NFS connect failed: {e}"))?,
    );
    let root_fh = pool.root_fh();
    let root_path = if location.sub_path.is_empty() {
        location.export.clone()
    } else {
        format!(
            "{}/{}",
            location.export.trim_end_matches('/'),
            location.sub_path.trim_start_matches('/')
        )
    };

    // The scanner needs an output option, but we drive it directly and ignore
    // the control/metadata outputs; only the batch stream is used.
    let scratch = dest.join(".download_scan");
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let scan_option = ScanOption::new(scratch.join("ctrl"), scratch.join("meta")).scan_hidden(true);

    let scanner = NfsScanner::with_pool(Arc::clone(&pool), RetryPolicy::default(), None);
    let (tx, mut rx) = mpsc::channel::<DirBatchScanResult>(256);
    let scan_root = root_path.clone();
    let scan_handle = tokio::spawn(async move {
        scanner
            .scan(root_fh.clone(), scan_root, &scan_option, tx)
            .await
    });

    let cache = new_file_handle_cache();
    let mut stats = DownloadStats::default();
    let mut first_error: Option<String> = None;

    while let Some(batch) = rx.recv().await {
        if let Err(e) = download_batch(&pool, &cache, &root_path, dest, batch, &mut stats, scope).await {
            log::warn!("NFS download: {e}");
            first_error.get_or_insert(e);
        }
    }

    match scan_handle.await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            return Err(first_error.unwrap_or_else(|| format!("NFS scan failed: {e}")));
        }
        Err(e) => return Err(format!("NFS scan task failed: {e}")),
    }

    let _ = std::fs::remove_dir_all(&scratch);
    if let Some(e) = first_error {
        return Err(e);
    }
    Ok(stats)
}

async fn download_batch(
    pool: &Arc<NfsConnectionPool>,
    cache: &FileHandleCache,
    root_path: &str,
    dest: &Path,
    batch: DirBatchScanResult,
    stats: &mut DownloadStats,
    scope: DownloadScope,
) -> Result<(), String> {
    let rel_dir = relative_path(root_path, &batch.dir.path)?;
    let under_d_repo =
        rel_dir.components().next().map(|c| c.as_os_str()) == Some(std::ffi::OsStr::new("D_REPO"));
    if scope == DownloadScope::MetadataOnly && under_d_repo {
        return Ok(());
    }
    if scope == DownloadScope::Full || !under_d_repo {
        let local_dir = dest.join(&rel_dir);
        std::fs::create_dir_all(&local_dir).map_err(|e| format!("create {:?}: {e}", local_dir))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if (batch.dir.common.mode & 0o7777) != 0 {
                let _ = std::fs::set_permissions(
                    &local_dir,
                    std::fs::Permissions::from_mode(batch.dir.common.mode & 0o7777),
                );
            }
        }
        stats.dirs += 1;
    }

    for file in batch.files {
        let rel_file = rel_dir.join(&file.common.name);
        if scope == DownloadScope::MetadataAndIndexes
            && under_d_repo
            && !is_aggregate_index_name(&file.common.name)
        {
            continue;
        }
        let local_file = dest.join(&rel_file);
        if let Some(parent) = local_file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create {:?}: {e}", parent))?;
        }
        if let Some(target) = &file.common.symlink_target_path {
            create_local_symlink(&local_file, target)?;
            stats.symlinks += 1;
            continue;
        }
        if !crate::scanner::metadata::is_regular_mode(file.common.mode) {
            log::debug!("NFS download: skipping special file {:?}", rel_file);
            continue;
        }
        download_file(pool, cache, &rel_file, &file, &local_file).await?;
        stats.files += 1;
        stats.bytes += file.size;
    }
    Ok(())
}

async fn download_file(
    pool: &Arc<NfsConnectionPool>,
    cache: &FileHandleCache,
    rel_path: &Path,
    meta: &FileMeta,
    local_file: &Path,
) -> Result<(), String> {
    let rel = rel_path.to_string_lossy().replace('\\', "/");
    let fh = resolve_path(pool, cache, &rel, &pool.root_fh())
        .await
        .map_err(|e| format!("resolve {rel}: {e}"))?;
    let mut out =
        std::fs::File::create(local_file).map_err(|e| format!("create {:?}: {e}", local_file))?;
    let mut offset = 0u64;
    while offset < meta.size {
        let count = ((meta.size - offset).min(DOWNLOAD_CHUNK as u64)) as u32;
        let res = {
            let mut conn = pool.acquire().await;
            conn.read(&READ3args {
                file: fh.clone(),
                offset,
                count,
            })
            .await
        };
        match res {
            Ok(Nfs3Result::Ok(ok)) => {
                let data = ok.data.0.as_ref();
                if data.is_empty() {
                    break;
                }
                use std::io::Write;
                out.write_all(data)
                    .map_err(|e| format!("write {:?}: {e}", local_file))?;
                offset += data.len() as u64;
                if ok.eof {
                    break;
                }
            }
            Ok(Nfs3Result::Err((stat, _))) => {
                return Err(format!("read {rel} at {offset}: NFS error {stat:?}"));
            }
            Err(e) => return Err(format!("read {rel} at {offset}: {e}")),
        }
    }
    set_local_metadata(local_file, meta);
    Ok(())
}

fn relative_path(root_path: &str, path: &str) -> Result<PathBuf, String> {
    let root = Path::new(root_path);
    let full = Path::new(path);
    let rel = full
        .strip_prefix(root)
        .map_err(|_| format!("path {:?} is not under download root {:?}", full, root))?;
    for component in rel.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(format!("refusing path traversal in {:?}", rel));
        }
    }
    Ok(rel.to_path_buf())
}

fn create_local_symlink(path: &Path, target: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(path);
        std::os::unix::fs::symlink(target, path).map_err(|e| format!("symlink {:?}: {e}", path))
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, target).map_err(|e| format!("symlink fallback {:?}: {e}", path))
    }
}

fn set_local_metadata(path: &Path, meta: &FileMeta) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (meta.common.mode & 0o7777) != 0 {
            let _ = std::fs::set_permissions(
                path,
                std::fs::Permissions::from_mode(meta.common.mode & 0o7777),
            );
        }
    }
}

/// Kept for callers that need a typed error.
pub fn map_err(err: NfsError) -> String {
    err.to_string()
}

pub fn root_fh_of(pool: &NfsConnectionPool) -> nfs_fh3 {
    pool.root_fh()
}


fn is_aggregate_index_name(name: &str) -> bool {
    name == "AGGREGATE_INDEX.bidx" || name == "AGGREGATE_IDX.sqlite"
}
