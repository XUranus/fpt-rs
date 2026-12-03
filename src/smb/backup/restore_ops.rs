//! SMB-specific restore operations.
//!
//! Symlinks on SMB are represented as reparse points. We create an empty file
//! and attach an `IO_REPARSE_TAG_SYMLINK` reparse point.

use std::path::Path;
use std::sync::Arc;

use crate::backup::aio::restore_ops::RestoreOps;
use crate::scanner::metadata::MetaCommon;
use crate::smb::{relative_unc_path, SmbClientPool, SmbLocation};

const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
const SYMLINK_FLAG_RELATIVE: u32 = 0x0000_0001;

#[derive(Clone)]
pub struct SmbRestoreOps {
    pub location: SmbLocation,
    pub pool: Arc<SmbClientPool>,
}

impl RestoreOps for SmbRestoreOps {
    fn create_symlink(&self, link_path: &Path, target: &str) -> Result<(), String> {
        let location = self.location.clone();
        let pool = Arc::clone(&self.pool);
        let rel = crate::smb::normalize_relative_path(&link_path.to_string_lossy());
        let target = target.to_string();

        let fut = async move {
            let client = pool.client();
            let dir_cache = crate::smb::new_dir_cache();
            if let Some((parent, _)) = rel.rsplit_once('/') {
                crate::smb::backup::writer::ensure_relative_directory(
                    &client,
                    &location,
                    &dir_cache,
                    parent,
                )
                .await?;
            }
            let _ = crate::smb::backup::delete::mark_delete_pending(
                &client, &location, &rel, false,
            )
            .await;

            let unc = relative_unc_path(&location, &rel)?;
            let args = smb_client::FileCreateArgs::make_overwrite(
                smb_client::FileAttributes::new(),
                smb_client::CreateOptions::new()
                    .with_non_directory_file(true)
                    .with_open_reparse_point(true),
            );
            let resource = client
                .create_file(&unc, &args)
                .await
                .map_err(|e| format!("create symlink container {unc}: {e}"))?;
            let file = match resource {
                smb_client::Resource::File(file) => file,
                other => {
                    let _ = crate::smb::close_resource(other).await;
                    return Err(format!("create symlink container {unc}: not a file"));
                }
            };

            let request = smb_client::SetReparsePointRequest {
                reparse_tag: IO_REPARSE_TAG_SYMLINK,
                reparse_guid: None,
                reparse_data: reparse_data(&target),
            };
            let result = file
                .fsctl(request)
                .await
                .map_err(|e| format!("set reparse point {rel}: {e}"));
            let close = file.close().await.map_err(|e| e.to_string());
            result.and(close)
        };

        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
    }

    fn restore_metadata(&self, _path: &Path, _meta: &MetaCommon) {
        // SMB has no POSIX mode/owner; attributes are handled by the transport.
    }
}

fn reparse_data(target: &str) -> Vec<u8> {
    // IMPORTANT: this is the symlink-specific payload only. The tag and
    // ReparseDataLength fields are supplied by SetReparsePointRequest.
    let absolute = is_absolute_symlink_target(target);
    let windows_absolute = is_windows_absolute_target(target);
    let (substitute_target, print_target) = if windows_absolute {
        let normalized = target.replace('/', "\\");
        let substitute = if normalized.starts_with("\\\\") {
            normalized.clone()
        } else {
            format!("\\??\\{normalized}")
        };
        (substitute, normalized)
    } else {
        (target.to_string(), target.to_string())
    };

    let substitute_bytes: Vec<u8> = substitute_target
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let print_bytes: Vec<u8> = print_target
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();

    let flags = if absolute { 0 } else { SYMLINK_FLAG_RELATIVE };

    let mut data = Vec::with_capacity(12 + substitute_bytes.len() + print_bytes.len());
    data.extend_from_slice(&0u16.to_le_bytes()); // SubstituteNameOffset
    data.extend_from_slice(&(substitute_bytes.len() as u16).to_le_bytes()); // SubstituteNameLength
    data.extend_from_slice(&(substitute_bytes.len() as u16).to_le_bytes()); // PrintNameOffset
    data.extend_from_slice(&(print_bytes.len() as u16).to_le_bytes()); // PrintNameLength
    data.extend_from_slice(&flags.to_le_bytes());
    data.extend_from_slice(&substitute_bytes);
    data.extend_from_slice(&print_bytes);
    data
}

fn is_absolute_symlink_target(target: &str) -> bool {
    target.starts_with('/')
        || target.starts_with('\\')
        || target.as_bytes().get(1) == Some(&b':')
}

fn is_windows_absolute_target(target: &str) -> bool {
    let bytes = target.as_bytes();
    (bytes.len() >= 3
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || target.starts_with("\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reparse_data_has_valid_offsets() {
        let target = "../link/target";
        let data = reparse_data(target);
        let sub_off = u16::from_le_bytes([data[0], data[1]]) as usize;
        let sub_len = u16::from_le_bytes([data[2], data[3]]) as usize;
        let print_off = u16::from_le_bytes([data[4], data[5]]) as usize;
        let print_len = u16::from_le_bytes([data[6], data[7]]) as usize;
        let flags = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
        assert_eq!(sub_off, 0);
        assert_eq!(print_off, sub_len);
        assert_eq!(data.len(), 12 + sub_len + print_len);
        assert_eq!(flags, SYMLINK_FLAG_RELATIVE);
    }

    #[test]
    fn absolute_windows_target_uses_nt_prefix() {
        let data = reparse_data("C:\\data\\link");
        let sub_off = u16::from_le_bytes([data[0], data[1]]) as usize;
        let sub_len = u16::from_le_bytes([data[2], data[3]]) as usize;
        let print_off = u16::from_le_bytes([data[4], data[5]]) as usize;
        let print_len = u16::from_le_bytes([data[6], data[7]]) as usize;
        let flags = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
        let sub = String::from_utf16_lossy(
            &data[12 + sub_off..12 + sub_off + sub_len]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect::<Vec<_>>(),
        );
        let print = String::from_utf16_lossy(
            &data[12 + print_off..12 + print_off + print_len]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect::<Vec<_>>(),
        );
        assert_eq!(flags, 0);
        assert_eq!(sub, "\\??\\C:\\data\\link");
        assert_eq!(print, "C:\\data\\link");
    }
}
