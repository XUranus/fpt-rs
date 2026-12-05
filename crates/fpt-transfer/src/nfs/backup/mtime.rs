//! NFS mtime phase for the AIO pipeline.

use std::path::Path;
use std::sync::Arc;

use nfs3_client::nfs3_types::nfs3::{
    nfsstat3, nfstime3, sattr3, sattrguard3, set_atime, set_gid3, set_mode3, set_mtime, set_size3,
    set_uid3, Nfs3Result, SETATTR3args,
};

use crate::backup::phase_runner::{run_mtime_phase, MtimeOutcome, MtimePhaseOps};
use crate::nfs::backup::reader::{resolve_path, FileHandleCache};
use crate::nfs::connection::NfsConnectionPool;
use crate::scanner::metadata::MtimeDirEntry;

/// Phase statistics for this transport.
pub type NfsMtimeStats = crate::core::stats::MtimePhaseStats;

/// Run the NFS mtime phase.
pub async fn run_nfs_mtime_phase(
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    pool: Arc<NfsConnectionPool>,
    dir_cache: FileHandleCache,
) -> NfsMtimeStats {
    let ops = NfsMtimeOps {
        root_fh: pool.root_fh(),
        pool: &pool,
        dir_cache: &dir_cache,
    };
    run_mtime_phase("NFS", ctrl_dir, source_dir_base, target_prefix, &ops).await
}

struct NfsMtimeOps<'a> {
    pool: &'a NfsConnectionPool,
    dir_cache: &'a FileHandleCache,
    root_fh: nfs3_client::nfs3_types::nfs3::nfs_fh3,
}

impl MtimePhaseOps for NfsMtimeOps<'_> {
    async fn restore_mtime(&self, path: &str, entry: &MtimeDirEntry) -> MtimeOutcome {
        let dir_fh = match resolve_path(self.pool, self.dir_cache, path, &self.root_fh).await {
            Ok(fh) => fh,
            Err(e) => return MtimeOutcome::Skipped(e.to_string()),
        };

        let new_attrs = sattr3 {
            mode: set_mode3::Some(entry.mode),
            uid: set_uid3::Some(entry.uid),
            gid: set_gid3::Some(entry.gid),
            size: set_size3::None,
            atime: set_atime::SET_TO_CLIENT_TIME(nfstime3 {
                seconds: entry.atime as u32,
                nseconds: 0,
            }),
            mtime: set_mtime::SET_TO_CLIENT_TIME(nfstime3 {
                seconds: entry.mtime as u32,
                nseconds: 0,
            }),
        };

        let res = {
            let mut conn = self.pool.acquire().await;
            conn.setattr(&SETATTR3args {
                object: dir_fh.clone(),
                new_attributes: new_attrs.clone(),
                guard: sattrguard3::None,
            })
            .await
        };

        match res {
            Ok(Nfs3Result::Ok(_)) => MtimeOutcome::Restored,
            Ok(Nfs3Result::Err((nfsstat3::NFS3ERR_PERM, _))) => {
                // SMB sources often report uid/gid 0. An unprivileged NFS
                // target cannot chown to root, but mode and timestamps are
                // still restorable.
                let retry_attrs = sattr3 {
                    uid: set_uid3::None,
                    gid: set_gid3::None,
                    ..new_attrs.clone()
                };
                let retry = {
                    let mut conn = self.pool.acquire().await;
                    conn.setattr(&SETATTR3args {
                        object: dir_fh,
                        new_attributes: retry_attrs,
                        guard: sattrguard3::None,
                    })
                    .await
                };
                match retry {
                    Ok(Nfs3Result::Ok(_)) => MtimeOutcome::Restored,
                    Ok(Nfs3Result::Err((stat, _))) => {
                        MtimeOutcome::Failed(format!("NFS error {stat}"))
                    }
                    Err(e) => MtimeOutcome::Failed(e.to_string()),
                }
            }
            Ok(Nfs3Result::Err((stat, _))) => MtimeOutcome::Failed(format!("NFS error {stat}")),
            Err(e) => MtimeOutcome::Failed(e.to_string()),
        }
    }
}
