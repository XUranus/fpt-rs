//! SMB write operations: directory creation, file writing, and streaming copy.

use std::path::Path;

use smb_client::resource::SetLen;

use crate::path_util::{join_relative, normalize_relative_path};
use crate::smb::connection::{connect_client, DirCache};
use crate::smb::{
    close_resource, relative_unc_path, SmbLocation, SMB_DEFAULT_WRITE_CHUNK,
    SMB_MAX_SAFE_WRITE_CHUNK,
};

/// Ensure a directory exists on the SMB share, creating it (and parents) if needed.
/// Uses a shared cache to skip redundant mkdir calls.
pub async fn ensure_relative_directory(
    client: &smb_client::Client,
    location: &SmbLocation,
    dir_cache: &DirCache,
    relative_dir: &str,
) -> Result<(), String> {
    let relative_dir = normalize_relative_path(relative_dir);
    let base_rel = normalize_relative_path(&location.sub_path);
    let full_rel = join_relative(&base_rel, &relative_dir);
    if full_rel.is_empty() {
        return Ok(());
    }

    {
        let cache = dir_cache.lock().await;
        if cache.contains(&full_rel) {
            return Ok(());
        }
    }

    let mut current_unc = location.share_unc_path()?;
    let mut current_rel = String::new();
    let dir_args = smb_client::FileCreateArgs {
        disposition: smb_client::CreateDisposition::OpenIf,
        attributes: smb_client::FileAttributes::new().with_directory(true),
        options: smb_client::CreateOptions::new().with_directory_file(true),
        desired_access: smb_client::FileAccessMask::new().with_generic_all(true),
    };

    for segment in full_rel.split('/').filter(|s| !s.is_empty()) {
        current_unc = current_unc.with_add_path(segment);
        if current_rel.is_empty() {
            current_rel.push_str(segment);
        } else {
            current_rel.push('/');
            current_rel.push_str(segment);
        }

        let already_known = {
            let cache = dir_cache.lock().await;
            cache.contains(&current_rel)
        };
        if already_known {
            continue;
        }

        let resource = client
            .create_file(&current_unc, &dir_args)
            .await
            .map_err(|e| format!("mkdir {}: {e}", current_unc))?;
        close_resource(resource).await?;

        let mut cache = dir_cache.lock().await;
        cache.insert(current_rel.clone());
    }

    Ok(())
}

/// Write a complete file to the SMB share at the given relative path.
pub async fn write_relative_file(
    client: &smb_client::Client,
    location: &SmbLocation,
    dir_cache: &DirCache,
    relative_path: &str,
    buf: &[u8],
) -> Result<(), String> {
    write_relative_file_chunk(
        client,
        location,
        dir_cache,
        relative_path,
        buf,
        0,
        SMB_MAX_SAFE_WRITE_CHUNK,
    )
    .await
}

pub async fn write_relative_file_chunk(
    client: &smb_client::Client,
    location: &SmbLocation,
    dir_cache: &DirCache,
    relative_path: &str,
    buf: &[u8],
    file_offset: u64,
    buffer_cap: usize,
) -> Result<(), String> {
    let write_chunk = negotiated_write_chunk(client, location)
        .await
        .min(buffer_cap.max(1));
    let relative_path = normalize_relative_path(relative_path);
    if let Some((parent, _)) = relative_path.rsplit_once('/') {
        ensure_relative_directory(client, location, dir_cache, parent).await?;
    }

    let unc = relative_unc_path(location, &relative_path)?;
    let file_args = if file_offset == 0 {
        smb_client::FileCreateArgs {
            disposition: smb_client::CreateDisposition::OpenIf,
            attributes: smb_client::FileAttributes::new(),
            options: smb_client::CreateOptions::new().with_non_directory_file(true),
            desired_access: smb_client::FileAccessMask::new().with_generic_write(true),
        }
    } else {
        smb_client::FileCreateArgs::make_open_existing(
            smb_client::FileAccessMask::new().with_generic_write(true),
        )
    };
    let resource = client
        .create_file(&unc, &file_args)
        .await
        .map_err(|e| format!("create {}: {e}", unc))?;

    let file = match resource {
        smb_client::Resource::File(file) => file,
        other => {
            close_resource(other).await?;
            return Err(format!("{} did not resolve to a file handle", unc));
        }
    };

    if file_offset == 0 {
        file.set_len(0)
            .await
            .map_err(|e| format!("truncate {}: {e}", unc))?;
    }

    let mut offset = 0u64;
    while (offset as usize) < buf.len() {
        let end = ((offset as usize) + write_chunk).min(buf.len());
        let written = file
            .write_block(&buf[offset as usize..end], file_offset + offset, None)
            .await
            .map_err(|e| format!("write {} @{}: {e}", unc, file_offset + offset))?;
        if written == 0 {
            let _ = file.close().await;
            return Err(format!(
                "short write to {} at offset {}",
                unc,
                file_offset + offset
            ));
        }
        offset += written as u64;
    }

    file.close()
        .await
        .map_err(|e| format!("close {}: {e}", unc))?;
    Ok(())
}

/// Copy a file between two SMB locations using streaming read/write.
///
/// Attempts server-side copy (`srv_copy`) first; falls back to client-side
/// read-then-write if the server doesn't support it.
/// Upload a local directory tree to an SMB share.
pub async fn upload_local_dir_to_smb(
    local_dir: &Path,
    location: &SmbLocation,
    target_prefix: &str,
) -> Result<(), String> {
    if !local_dir.exists() {
        return Ok(());
    }

    let client = connect_client(location).await?;
    let dir_cache = crate::smb::new_dir_cache();
    ensure_relative_directory(&client, location, &dir_cache, target_prefix).await?;

    let mut stack = vec![(
        local_dir.to_path_buf(),
        normalize_relative_path(target_prefix),
    )];
    while let Some((local_path, remote_path)) = stack.pop() {
        ensure_relative_directory(&client, location, &dir_cache, &remote_path).await?;

        for entry in std::fs::read_dir(&local_path)
            .map_err(|e| format!("read_dir {}: {e}", local_path.display()))?
        {
            let entry =
                entry.map_err(|e| format!("read_dir entry {}: {e}", local_path.display()))?;
            let child_name = entry.file_name().to_string_lossy().into_owned();
            let child_remote = join_relative(&remote_path, &child_name);
            let child_path = entry.path();

            if entry
                .file_type()
                .map_err(|e| format!("file_type {}: {e}", child_path.display()))?
                .is_dir()
            {
                stack.push((child_path, child_remote));
            } else {
                let data = std::fs::read(&child_path)
                    .map_err(|e| format!("read {}: {e}", child_path.display()))?;
                write_relative_file(&client, location, &dir_cache, &child_remote, &data).await?;
            }
        }
    }

    client.close().await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Upload a single local file to an SMB share.
pub async fn upload_local_file_to_smb(
    local_file: &Path,
    location: &SmbLocation,
    remote_path: &str,
) -> Result<(), String> {
    let data =
        std::fs::read(local_file).map_err(|e| format!("read {}: {e}", local_file.display()))?;
    let client = connect_client(location).await?;
    let dir_cache = crate::smb::new_dir_cache();
    write_relative_file(&client, location, &dir_cache, remote_path, &data).await?;
    client.close().await.map_err(|e| e.to_string())?;
    Ok(())
}

async fn negotiated_write_chunk(client: &smb_client::Client, location: &SmbLocation) -> usize {
    negotiated_io_chunk(
        client,
        &location.host,
        SMB_DEFAULT_WRITE_CHUNK,
        SMB_MAX_SAFE_WRITE_CHUNK,
        |info| info.negotiation.max_write_size as usize,
    )
    .await
}

async fn negotiated_io_chunk<F>(
    client: &smb_client::Client,
    server: &str,
    fallback: usize,
    safe_cap: usize,
    select: F,
) -> usize
where
    F: Fn(&smb_client::connection::connection_info::ConnectionInfo) -> usize,
{
    let negotiated = client
        .get_connection(server)
        .await
        .ok()
        .and_then(|conn| conn.conn_info().map(|info| select(info.as_ref())));

    negotiated.unwrap_or(fallback).max(1).min(safe_cap.max(1))
}
