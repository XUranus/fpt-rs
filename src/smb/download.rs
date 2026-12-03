//! Download an SMB backup copy into a local staging directory.
//!
//! Mirrors the NFS downloader: enumerate with `SmbScanner`, then read each
//! regular file through the SMB client. Restore consumes the local staging
//! copy layout.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::failure::RetryPolicy;
use crate::scanner::metadata::FileMeta;
use crate::scanner::models::DirBatchScanResult;
use crate::scanner::options::ScanOption;
use crate::smb::scanner::SmbScanner;
use crate::smb::SmbLocation;

const DOWNLOAD_CHUNK: usize = 1024 * 1024;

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

/// Recursively download the SMB location into `dest`.
pub async fn download_tree(location: &SmbLocation, dest: &Path) -> Result<DownloadStats, String> {
    download_tree_with_scope(location, dest, DownloadScope::Full).await
}

/// Download a single file relative to the SMB location root.
pub async fn download_single(
    location: &SmbLocation,
    rel_path: &str,
    dest: &Path,
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let client = crate::smb::connect_client(location).await?;
    let unc = crate::smb::relative_unc_path(location, rel_path)?;
    let args = smb_client::FileCreateArgs::make_open_existing(
        smb_client::FileAccessMask::new().with_generic_read(true),
    );
    let resource = client
        .create_file(&unc, &args)
        .await
        .map_err(|e| format!("open {unc}: {e}"))?;
    let file = match resource {
        smb_client::Resource::File(file) => file,
        other => {
            let _ = crate::smb::close_resource(other).await;
            return Err(format!("open {unc}: not a file"));
        }
    };
    let result = async {
        let mut out = std::fs::File::create(dest).map_err(|e| format!("create {:?}: {e}", dest))?;
        let mut offset = 0u64;
        loop {
            let mut chunk = vec![0u8; DOWNLOAD_CHUNK];
            let read = file
                .read_block(&mut chunk, offset, None, false)
                .await
                .map_err(|e| format!("read {rel_path} at {offset}: {e}"))?;
            if read == 0 {
                break;
            }
            use std::io::Write;
            out.write_all(&chunk[..read])
                .map_err(|e| format!("write {:?}: {e}", dest))?;
            offset += read as u64;
        }
        Ok::<(), String>(())
    }
    .await;
    let close = file.close().await.map_err(|e| e.to_string());
    let close_client = client.close().await.map_err(|e| e.to_string());
    result.and(close).and(close_client)
}

pub async fn download_tree_with_scope(
    location: &SmbLocation,
    dest: &Path,
    scope: DownloadScope,
) -> Result<DownloadStats, String> {
    let root = location.synthetic_root().to_string_lossy().into_owned();

    let scratch = dest.join(".download_scan");
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let scan_option = ScanOption::new(scratch.join("ctrl"), scratch.join("meta")).scan_hidden(true);

    let scanner = SmbScanner::new(location, RetryPolicy::default(), None).await?;
    let (tx, mut rx) = mpsc::channel::<DirBatchScanResult>(256);
    let scan_handle = tokio::spawn(async move { scanner.scan(&scan_option, tx).await });

    let client = crate::smb::connect_client(location).await?;
    let mut stats = DownloadStats::default();
    let mut first_error: Option<String> = None;

    while let Some(batch) = rx.recv().await {
        if let Err(e) =
            download_batch(&client, location, &root, dest, batch, &mut stats, scope).await
        {
            log::warn!("SMB download: {e}");
            first_error.get_or_insert(e);
        }
    }

    match scan_handle.await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = client.close().await;
            return Err(first_error.unwrap_or(e));
        }
        Err(e) => {
            let _ = client.close().await;
            return Err(format!("SMB scan task failed: {e}"));
        }
    }

    let _ = client.close().await;
    let _ = std::fs::remove_dir_all(&scratch);
    if let Some(e) = first_error {
        return Err(e);
    }
    Ok(stats)
}

async fn download_batch(
    client: &smb_client::Client,
    location: &SmbLocation,
    root: &str,
    dest: &Path,
    batch: DirBatchScanResult,
    stats: &mut DownloadStats,
    scope: DownloadScope,
) -> Result<(), String> {
    let rel_dir = relative_path(root, &batch.dir.path)?;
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
            log::debug!("SMB download: skipping special file {:?}", rel_file);
            continue;
        }
        download_file(client, location, &rel_file, &file, &local_file).await?;
        stats.files += 1;
        stats.bytes += file.size;
    }
    Ok(())
}

async fn download_file(
    client: &smb_client::Client,
    location: &SmbLocation,
    rel_path: &Path,
    meta: &FileMeta,
    local_file: &Path,
) -> Result<(), String> {
    let rel = rel_path.to_string_lossy().replace('\\', "/");
    let unc = crate::smb::relative_unc_path(location, &rel)?;
    let args = smb_client::FileCreateArgs::make_open_existing(
        smb_client::FileAccessMask::new().with_generic_read(true),
    );
    let resource = client
        .create_file(&unc, &args)
        .await
        .map_err(|e| format!("open {unc}: {e}"))?;
    let file = match resource {
        smb_client::Resource::File(file) => file,
        other => {
            let _ = crate::smb::close_resource(other).await;
            return Err(format!("open {unc}: not a file"));
        }
    };

    let result = async {
        let mut offset = 0u64;
        let mut out = std::fs::File::create(local_file)
            .map_err(|e| format!("create {:?}: {e}", local_file))?;
        while offset < meta.size {
            let len = ((meta.size - offset) as usize).min(DOWNLOAD_CHUNK);
            let mut chunk = vec![0u8; len];
            let read = file
                .read_block(&mut chunk, offset, None, false)
                .await
                .map_err(|e| format!("read {rel} at {offset}: {e}"))?;
            if read == 0 {
                break;
            }
            use std::io::Write;
            out.write_all(&chunk[..read])
                .map_err(|e| format!("write {:?}: {e}", local_file))?;
            offset += read as u64;
        }
        set_local_metadata(local_file, meta);
        Ok::<(), String>(())
    }
    .await;

    let close_result = file.close().await.map_err(|e| e.to_string());
    result.and(close_result)
}

fn relative_path(root: &str, path: &str) -> Result<PathBuf, String> {
    let root = Path::new(root);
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

/// Kept for symmetry with the NFS downloader.
pub fn _unused(_: Arc<()>) {}


fn is_aggregate_index_name(name: &str) -> bool {
    name == "AGGREGATE_INDEX.bidx" || name == "AGGREGATE_IDX.sqlite"
}
