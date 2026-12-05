//! NFS hardlink phase for the AIO pipeline.
//!
//! Reads the same hardlink control file as the BIO hardlink phase and
//! creates NFS hard links for all files in each inode group (except the first,
//! which was already written by the copy phase).
//!
//! The reader iterates `HardlinkEntry` as interleaved `Inode` / `File` variants.
//! We accumulate them into groups and process each group once complete.

use std::path::Path;
use std::sync::Arc;

use log::{debug, error, warn};
use nfs3_client::nfs3_types::nfs3::{
    diropargs3, filename3, nfs_fh3, nfsstat3, LINK3args, Nfs3Result, REMOVE3args,
};

use crate::backup::phase_runner::{run_hardlink_phase, HardlinkPhaseOps};
use crate::core::stats::HardlinkPhaseStats;
use crate::nfs::backup::reader::{resolve_path, FileHandleCache};
use crate::nfs::backup::writer::{get_or_create_dir, DirHandleCache};
use crate::nfs::connection::NfsConnectionPool;

/// Phase statistics for this transport.
pub type NfsHardlinkStats = crate::core::stats::HardlinkPhaseStats;

/// Run the NFS hardlink phase.
///
/// For each inode group in the hardlink control file in `ctrl_dir`, the first file (already
/// written by the copy phase) is the "primary"; all subsequent files in the
/// group are created as hard links via the NFS `link` RPC.
pub async fn run_nfs_hardlink_phase(
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    pool: Arc<NfsConnectionPool>,
    src_cache: FileHandleCache,
    dst_dir_cache: DirHandleCache,
) -> NfsHardlinkStats {
    let ops = NfsHardlinkOps {
        root_fh: pool.root_fh(),
        pool: &pool,
        src_cache: &src_cache,
        dst_dir_cache: &dst_dir_cache,
    };
    run_hardlink_phase("NFS", ctrl_dir, source_dir_base, target_prefix, &ops).await
}

struct NfsHardlinkOps<'a> {
    pool: &'a NfsConnectionPool,
    src_cache: &'a FileHandleCache,
    dst_dir_cache: &'a DirHandleCache,
    root_fh: nfs_fh3,
}

impl HardlinkPhaseOps for NfsHardlinkOps<'_> {
    async fn link_group(
        &self,
        label: &str,
        target_paths: &[String],
        stats: &mut HardlinkPhaseStats,
    ) {
        process_group(
            self.pool,
            self.src_cache,
            self.dst_dir_cache,
            &self.root_fh,
            label,
            target_paths,
            stats,
        )
        .await;
    }
}

/// Process one inode group: resolve the primary file handle then create `link`
/// RPCs for all secondary files in the group.
async fn process_group(
    pool: &NfsConnectionPool,
    src_cache: &FileHandleCache,
    dst_dir_cache: &DirHandleCache,
    root_fh: &nfs_fh3,
    label: &str,
    files: &[String],
    stats: &mut NfsHardlinkStats,
) {
    if files.is_empty() {
        return;
    }

    // The first file is the primary (already backed up in the copy phase).
    let primary_nfs = &files[0];
    let primary_fh = match resolve_path(pool, src_cache, &primary_nfs, root_fh).await {
        Ok(fh) => fh,
        Err(e) => {
            warn!("{label} hardlink: cannot resolve primary {primary_nfs}: {e}");
            stats.hardlinks_failed += (files.len() - 1) as u64;
            stats.files_skipped += 1;
            return;
        }
    };
    stats.files_skipped += 1; // primary is skipped (already exists)

    // Create hard links for secondary files.
    for secondary_path in files.iter().skip(1) {
        let nfs_path = secondary_path;
        let (parent, link_name) = split_path(nfs_path);

        let parent_fh = match get_or_create_dir(pool, dst_dir_cache, &parent, root_fh).await {
            Ok(fh) => fh,
            Err(e) => {
                error!("{label} hardlink: mkdir {parent}: {e}");
                stats.hardlinks_failed += 1;
                continue;
            }
        };

        // The copy phase already created the secondary as a regular file.
        // Remove it before creating the hard link. NFS LINK fails with
        // NFS3ERR_EXIST otherwise.
        let remove_res = {
            let mut conn = pool.acquire().await;
            conn.remove(&REMOVE3args {
                object: diropargs3 {
                    dir: parent_fh.clone(),
                    name: filename3::from(link_name.as_bytes()),
                },
            })
            .await
        };
        match remove_res {
            Ok(Nfs3Result::Ok(_)) => {}
            Ok(Nfs3Result::Err((nfsstat3::NFS3ERR_NOENT, _))) => {}
            Ok(Nfs3Result::Err((stat, _))) => {
                error!("{label} hardlink: remove existing {nfs_path}: NFS error {stat}");
                stats.hardlinks_failed += 1;
                continue;
            }
            Err(e) => {
                error!("{label} hardlink: remove existing {nfs_path}: {e}");
                stats.hardlinks_failed += 1;
                continue;
            }
        }

        let link_res = {
            let mut conn = pool.acquire().await;
            conn.link(&LINK3args {
                file: primary_fh.clone(),
                link: diropargs3 {
                    dir: parent_fh.clone(),
                    name: filename3::from(link_name.as_bytes()),
                },
            })
            .await
        };

        match link_res {
            Ok(Nfs3Result::Ok(_)) => {
                debug!("{label} link {nfs_path} -> {primary_nfs}");
                stats.hardlinks_created += 1;
            }
            Ok(Nfs3Result::Err((stat, _))) => {
                error!("{label} link {nfs_path}: NFS error {stat}");
                stats.hardlinks_failed += 1;
            }
            Err(e) => {
                error!("{label} link {nfs_path}: {e}");
                stats.hardlinks_failed += 1;
            }
        }
    }
}

fn split_path(path: &str) -> (String, String) {
    let p = Path::new(path);
    let parent = p
        .parent()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = p
        .file_name()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    (parent, name)
}
