//! SMB hardlink phase for the async backup pipeline.

use std::path::Path;

use log::{debug, error, warn};

use crate::backup::phase_runner::{run_hardlink_phase, HardlinkPhaseOps};
use crate::core::stats::HardlinkPhaseStats;
use crate::smb::SmbLocation;

/// Phase statistics for this transport.
pub type SmbHardlinkStats = crate::core::stats::HardlinkPhaseStats;

pub async fn run_smb_hardlink_phase(
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    location: &SmbLocation,
) -> SmbHardlinkStats {
    let client = match crate::smb::connect_client(location).await {
        Ok(client) => client,
        Err(e) => {
            log::error!("SMB hardlink phase: connect failed: {e}");
            return SmbHardlinkStats::default();
        }
    };

    let ops = SmbHardlinkOps {
        client: &client,
        location,
    };
    let stats = run_hardlink_phase("SMB", ctrl_dir, source_dir_base, target_prefix, &ops).await;

    if let Err(e) = client.close().await {
        warn!("SMB hardlink phase: client close failed: {e}");
    }
    stats
}

struct SmbHardlinkOps<'a> {
    client: &'a smb_client::Client,
    location: &'a SmbLocation,
}

impl HardlinkPhaseOps for SmbHardlinkOps<'_> {
    async fn link_group(
        &self,
        label: &str,
        target_paths: &[String],
        stats: &mut HardlinkPhaseStats,
    ) {
        process_group(self.client, self.location, label, target_paths, stats).await;
    }
}

async fn process_group(
    client: &smb_client::Client,
    location: &SmbLocation,
    label: &str,
    files: &[String],
    stats: &mut HardlinkPhaseStats,
) {
    if files.is_empty() {
        return;
    }

    let primary_rel = &files[0];
    let primary_unc = match crate::smb::relative_unc_path(location, primary_rel) {
        Ok(unc) => unc,
        Err(e) => {
            error!("{label} hardlink: invalid primary path {primary_rel}: {e}");
            stats.hardlinks_failed += files.len().saturating_sub(1) as u64;
            return;
        }
    };
    let primary_share_path = crate::smb::share_relative_path(location, primary_rel);

    let access = smb_client::FileAccessMask::new().with_generic_write(true);
    let open_args = smb_client::FileCreateArgs::make_open_existing(access);
    let primary = match client.create_file(&primary_unc, &open_args).await {
        Ok(resource) => match resource {
            smb_client::Resource::File(file) => file,
            other => {
                let _ = crate::smb::close_resource(other).await;
                warn!("{label} hardlink: primary {primary_unc} is not a file");
                stats.hardlinks_failed += files.len().saturating_sub(1) as u64;
                return;
            }
        },
        Err(e) => {
            warn!("{label} hardlink: cannot open primary {primary_unc}: {e}");
            stats.hardlinks_failed += files.len().saturating_sub(1) as u64;
            return;
        }
    };
    stats.files_skipped += 1;

    for secondary_rel in files.iter().skip(1) {
        let share_path = crate::smb::share_relative_path(location, secondary_rel);
        // Remove the regular file written by the copy phase (or an existing
        // hard link from a previous phase run) before linking.
        let _ =
            crate::smb::backup::delete::mark_delete_pending(client, location, secondary_rel, false)
                .await;
        let link_info = smb_client::FileLinkInformation {
            replace_if_exists: false.into(),
            file_name: share_path.as_str().into(),
        };

        match primary.set_info(link_info).await {
            Ok(()) => {
                debug!("{label} hardlink {share_path} -> {primary_share_path}");
                stats.hardlinks_created += 1;
            }
            Err(e) => {
                error!("{label} hardlink {share_path} -> {primary_share_path}: {e}");
                stats.hardlinks_failed += 1;
            }
        }
    }

    if let Err(e) = primary.close().await {
        warn!("{label} hardlink: close primary {primary_unc} failed: {e}");
    }
}
