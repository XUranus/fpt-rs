//! SMB delete phase for the async backup pipeline.

use std::path::Path;

use log::warn;

use crate::backup::phase_runner::{run_delete_phase, DeletePhaseOps};
use crate::smb::SmbLocation;

/// Phase statistics for this transport.
pub type SmbDeleteStats = crate::core::stats::DeletePhaseStats;

/// Run the SMB delete phase.
pub async fn run_smb_delete_phase(
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    location: &SmbLocation,
) -> SmbDeleteStats {
    let client = match crate::smb::connect_client(location).await {
        Ok(client) => client,
        Err(e) => {
            log::error!("SMB delete phase: connect failed: {e}");
            return SmbDeleteStats::default();
        }
    };

    let ops = SmbDeleteOps { client: &client, location };
    let stats = run_delete_phase(
        "SMB",
        ctrl_dir,
        source_dir_base,
        target_prefix,
        &ops,
    )
    .await;

    if let Err(e) = client.close().await {
        warn!("SMB delete phase: client close failed: {e}");
    }
    stats
}

struct SmbDeleteOps<'a> {
    client: &'a smb_client::Client,
    location: &'a SmbLocation,
}

impl DeletePhaseOps for SmbDeleteOps<'_> {
    async fn delete_file(&self, path: &str) -> Result<bool, String> {
        mark_delete_pending(self.client, self.location, path, false).await
    }

    async fn delete_dir(&self, path: &str) -> Result<bool, String> {
        mark_delete_pending(self.client, self.location, path, true).await
    }
}

pub(crate) async fn mark_delete_pending(
    client: &smb_client::Client,
    location: &SmbLocation,
    relative_path: &str,
    expect_dir: bool,
) -> Result<bool, String> {
    let unc = crate::smb::relative_unc_path(location, relative_path)?;
    let open_args = smb_client::FileCreateArgs::make_open_existing(
        smb_client::FileAccessMask::new().with_generic_all(true),
    );

    let resource = match client.create_file(&unc, &open_args).await {
        Ok(r) => r,
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("Object Name Not Found") || msg.contains("Object Path Not Found") {
                return Ok(false);
            }
            return Err(format!("open {}: {}", unc, msg));
        }
    };

    let delete_info = smb_client::FileDispositionInformation::default();
    match resource {
        smb_client::Resource::File(file) => {
            if expect_dir {
                let _ = file.close().await;
                return Ok(false);
            }
            file.set_info(delete_info)
                .await
                .map_err(|e| format!("set delete {}: {e}", unc))?;
            file.close()
                .await
                .map_err(|e| format!("close {}: {e}", unc))?;
        }
        smb_client::Resource::Directory(dir) => {
            if !expect_dir {
                let _ = dir.close().await;
                return Ok(false);
            }
            dir.set_info(delete_info)
                .await
                .map_err(|e| format!("set delete {}: {e}", unc))?;
            dir.close()
                .await
                .map_err(|e| format!("close {}: {e}", unc))?;
        }
        other => {
            crate::smb::close_resource(other).await?;
            return Ok(false);
        }
    }

    Ok(true)
}
