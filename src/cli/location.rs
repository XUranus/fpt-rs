//! Parse CLI path arguments into [`DataLocation`] values.

use std::path::PathBuf;

use crate::core::location::DataLocation;

/// Options applied while parsing an NFS/SMB/local location.
#[derive(Debug, Clone, Copy)]
pub struct LocationParseOptions {
    /// Number of NFS connections to request.
    pub nfs_connections: usize,
    /// CLI override for the NFS uid.
    pub nfs_uid: Option<u32>,
    /// CLI override for the NFS gid.
    pub nfs_gid: Option<u32>,
    /// When the URL does not specify uid/gid, fill them from the current
    /// process user. Used by the scanner, which needs stable ownership for
    /// metadata written to a shared repository.
    pub default_current_user: bool,
}

impl LocationParseOptions {
    pub fn new(nfs_connections: usize) -> Self {
        Self {
            nfs_connections,
            nfs_uid: None,
            nfs_gid: None,
            default_current_user: false,
        }
    }
}

/// Parse a local path, `nfs://` URL, or `smb://`/`smb:\\` URL.
pub fn parse_data_location(
    spec: &str,
    options: &LocationParseOptions,
) -> Result<DataLocation, String> {
    if spec.starts_with("nfs://") {
        parse_nfs_location(spec, options)
    } else if spec.starts_with("smb://") || spec.starts_with(r"smb:\\") {
        parse_smb_location(spec)
    } else {
        Ok(DataLocation::local(PathBuf::from(spec)))
    }
}

#[cfg(feature = "nfs")]
fn parse_nfs_location(url: &str, options: &LocationParseOptions) -> Result<DataLocation, String> {
    let mut loc = crate::nfs::NfsLocation::from_url(url)?.connection_count(options.nfs_connections);

    let (default_uid, default_gid) = if options.default_current_user {
        (current_uid(), current_gid())
    } else {
        (loc.uid, loc.gid)
    };
    let uid = options.nfs_uid.unwrap_or(default_uid);
    let gid = options.nfs_gid.unwrap_or(default_gid);
    loc = loc.credentials(uid, gid);
    Ok(DataLocation::nfs(loc))
}

#[cfg(not(feature = "nfs"))]
fn parse_nfs_location(_url: &str, _options: &LocationParseOptions) -> Result<DataLocation, String> {
    Err("NFS support not compiled in. Rebuild with --features nfs".to_string())
}

#[cfg(feature = "smb")]
fn parse_smb_location(url: &str) -> Result<DataLocation, String> {
    Ok(DataLocation::smb(crate::smb::SmbLocation::from_url(url)?))
}

#[cfg(not(feature = "smb"))]
fn parse_smb_location(_url: &str) -> Result<DataLocation, String> {
    Err("SMB support not compiled in. Rebuild with --features smb".to_string())
}

#[cfg(all(unix, feature = "nfs"))]
fn current_uid() -> u32 {
    unsafe { libc::geteuid() as u32 }
}

#[cfg(all(not(unix), feature = "nfs"))]
fn current_uid() -> u32 {
    0
}

#[cfg(all(unix, feature = "nfs"))]
fn current_gid() -> u32 {
    unsafe { libc::getegid() as u32 }
}

#[cfg(all(not(unix), feature = "nfs"))]
fn current_gid() -> u32 {
    0
}
