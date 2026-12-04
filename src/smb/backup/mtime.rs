//! SMB mtime phase for the async backup pipeline.

use std::path::Path;

use log::warn;

use crate::backup::phase_runner::{run_mtime_phase, MtimeOutcome, MtimePhaseOps};
use crate::scanner::metadata::MtimeDirEntry;
use crate::smb::SmbLocation;

/// Phase statistics for this transport.
pub type SmbMtimeStats = crate::core::stats::MtimePhaseStats;

pub async fn run_smb_mtime_phase(
    ctrl_dir: &Path,
    source_dir_base: &Path,
    target_prefix: &str,
    location: &SmbLocation,
) -> SmbMtimeStats {
    let client = match crate::smb::connect_client(location).await {
        Ok(client) => client,
        Err(e) => {
            log::error!("SMB mtime phase: connect failed: {e}");
            return SmbMtimeStats::default();
        }
    };

    let ops = SmbMtimeOps {
        client: &client,
        location,
    };
    let stats = run_mtime_phase(
        "SMB",
        ctrl_dir,
        source_dir_base,
        target_prefix,
        &ops,
    )
    .await;

    if let Err(e) = client.close().await {
        warn!("SMB mtime phase: client close failed: {e}");
    }
    stats
}

struct SmbMtimeOps<'a> {
    client: &'a smb_client::Client,
    location: &'a SmbLocation,
}

impl MtimePhaseOps for SmbMtimeOps<'_> {
    async fn restore_mtime(&self, path: &str, entry: &MtimeDirEntry) -> MtimeOutcome {
        let unc = match crate::smb::relative_unc_path(self.location, path) {
            Ok(unc) => unc,
            Err(e) => return MtimeOutcome::Skipped(e),
        };

        let open_args = smb_client::FileCreateArgs::make_open_existing(
            smb_client::FileAccessMask::new().with_generic_all(true),
        );
        let resource = match self.client.create_file(&unc, &open_args).await {
            Ok(resource) => resource,
            Err(e) => return MtimeOutcome::Skipped(format!("open {unc}: {e}")),
        };

        let dir = match resource {
            smb_client::Resource::Directory(dir) => dir,
            other => {
                let _ = crate::smb::close_resource(other).await;
                return MtimeOutcome::Skipped(format!("{unc} is not a directory"));
            }
        };

        let current = match dir.query_info::<smb_client::FileBasicInformation>().await {
            Ok(info) => info,
            Err(e) => {
                let _ = dir.close().await;
                return MtimeOutcome::Failed(format!("query {unc}: {e}"));
            }
        };

        let updated = smb_client::FileBasicInformation {
            creation_time: current.creation_time,
            last_access_time: unix_secs_to_filetime(entry.atime),
            last_write_time: unix_secs_to_filetime(entry.mtime),
            change_time: current.change_time,
            file_attributes: current.file_attributes,
        };

        let outcome = match dir.set_info(updated).await {
            Ok(()) => MtimeOutcome::Restored,
            Err(e) => MtimeOutcome::Failed(format!("set {unc}: {e}")),
        };
        if let Err(e) = dir.close().await {
            warn!("SMB mtime: close {unc} failed: {e}");
        }
        outcome
    }
}

fn unix_secs_to_filetime(secs: u64) -> smb_client::binrw_util::prelude::FileTime {
    const FILETIME_EPOCH_OFFSET_SECS: u64 = 11_644_473_600;
    const TICKS_PER_SEC: u64 = 10_000_000;
    smb_client::binrw_util::prelude::FileTime::from(
        (secs + FILETIME_EPOCH_OFFSET_SECS) * TICKS_PER_SEC,
    )
}
