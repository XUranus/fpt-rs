//! NFS-specific restore operations.

use std::path::Path;
use std::sync::Arc;

use nfs3_client::nfs3_types::nfs3::{
    diropargs3, filename3, nfs_fh3, nfspath3, sattr3, set_atime, set_gid3, set_mode3, set_mtime,
    set_size3, set_uid3, symlinkdata3, Nfs3Result, SYMLINK3args,
};

use crate::backup::aio::restore_ops::RestoreOps;
use crate::nfs::backup::writer::{get_or_create_dir, DirHandleCache};
use crate::nfs::connection::NfsConnectionPool;
use crate::scanner::metadata::MetaCommon;

#[derive(Clone)]
pub struct NfsRestoreOps {
    pub pool: Arc<NfsConnectionPool>,
    pub root_fh: nfs_fh3,
    pub dir_cache: DirHandleCache,
}

impl RestoreOps for NfsRestoreOps {
    fn create_symlink(&self, link_path: &Path, target: &str) -> Result<(), String> {
        let pool = Arc::clone(&self.pool);
        let root_fh = self.root_fh.clone();
        let dir_cache = Arc::clone(&self.dir_cache);
        let rel = link_path.to_string_lossy().replace('\\', "/");
        let rel = rel.trim_start_matches('/').to_string();
        let (parent, name) = match rel.rsplit_once('/') {
            Some((parent, name)) => (parent.to_string(), name.to_string()),
            None => (String::new(), rel.clone()),
        };
        if name.is_empty() {
            return Err(format!("invalid symlink path {:?}", link_path));
        }

        let fut = async move {
            let dir_fh = get_or_create_dir(&pool, &dir_cache, &parent, &root_fh)
                .await
                .map_err(|e| e.to_string())?;
            let attrs = sattr3 {
                mode: set_mode3::Some(0o777),
                uid: set_uid3::None,
                gid: set_gid3::None,
                size: set_size3::None,
                atime: set_atime::SET_TO_SERVER_TIME,
                mtime: set_mtime::SET_TO_SERVER_TIME,
            };
            let args = SYMLINK3args {
                where_: diropargs3 {
                    dir: dir_fh,
                    name: filename3::from(name.as_bytes()),
                },
                symlink: symlinkdata3 {
                    symlink_attributes: attrs,
                    symlink_data: nfspath3::from(target.as_bytes()),
                },
            };
            let mut conn = pool.acquire().await;
            match conn.symlink(&args).await {
                Ok(Nfs3Result::Ok(_)) => Ok(()),
                Ok(Nfs3Result::Err((stat, _))) => Err(format!("NFS symlink {rel}: {stat:?}")),
                Err(e) => Err(format!("NFS symlink {rel}: {e}")),
            }
        };

        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
    }

    fn restore_metadata(&self, _path: &Path, _meta: &MetaCommon) {
        // File metadata is applied by the NFS writer (sattr3); directory
        // metadata is applied by the Mtime phase.
    }
}
