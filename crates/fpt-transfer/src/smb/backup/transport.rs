//! SMB transport implementations for the generic async backup pipeline.

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::future::BoxFuture;

use crate::backup::aio::transport::{clamp_copy_buffer_size, CopyBlock, TargetWriter};

#[derive(Clone)]
pub struct SmbTarget {
    pub location: crate::smb::SmbLocation,
    pub pool: Arc<crate::smb::SmbClientPool>,
    pub dir_cache: crate::smb::DirCache,
    pub buffer_size: usize,
}

impl TargetWriter for SmbTarget {
    fn create_dir(&self, path: PathBuf) -> BoxFuture<'static, Result<(), String>> {
        let this = self.clone();
        Box::pin(async move {
            let client = this.pool.client();
            crate::smb::backup::writer::ensure_relative_directory(
                &client,
                &this.location,
                &this.dir_cache,
                &path.to_string_lossy().replace('\\', "/"),
            )
            .await
        })
    }

    fn write_block(
        &self,
        mut block: CopyBlock,
    ) -> BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        let this = self.clone();
        Box::pin(async move {
            let rel_path = block.dst_path.to_string_lossy().replace('\\', "/");
            let client = this.pool.client();
            match crate::smb::backup::writer::write_relative_file_chunk(
                &client,
                &this.location,
                &this.dir_cache,
                &rel_path,
                &block.data,
                block.dst_offset,
                clamp_copy_buffer_size(this.buffer_size),
            )
            .await
            {
                Ok(()) => {
                    block.dst_offset = block.dst_offset.saturating_add(block.data.len() as u64);
                    Ok(block)
                }
                Err(msg) => Err((block, msg)),
            }
        })
    }

    fn finish(&self) -> BoxFuture<'static, Result<(), String>> {
        let this = self.clone();
        Box::pin(async move { this.pool.close().await })
    }
}

/// Cached SMB file handle slot for one source file.
pub type SmbFileSlot = Arc<tokio::sync::Mutex<Option<smb_client::File>>>;

/// Shared, per-file SMB handle cache.
pub type SmbFileCache = Arc<tokio::sync::Mutex<std::collections::HashMap<PathBuf, SmbFileSlot>>>;

/// Create a new SMB source handle cache.
pub fn new_file_cache() -> SmbFileCache {
    Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Generic SMB source used by the unified copy pipeline.
///
/// Paths in [`CopyBlock::src_path`] are relative to the configured SMB root.
/// A per-file handle cache keeps each file open across sequential block reads
/// and closes it at EOF or on error.
pub struct SmbSource {
    pub location: crate::smb::SmbLocation,
    pub pool: Arc<crate::smb::SmbClientPool>,
    pub buffer_size: usize,
    pub file_cache: SmbFileCache,
}

impl Clone for SmbSource {
    fn clone(&self) -> Self {
        // The copy pipeline clones the source once per file task. Give each
        // task a private handle cache so short files do not contend on one
        // global HashMap mutex for every block.
        Self {
            location: self.location.clone(),
            pool: Arc::clone(&self.pool),
            buffer_size: self.buffer_size,
            file_cache: new_file_cache(),
        }
    }
}

impl SmbSource {
    async fn slot_for(&self, path: &std::path::Path) -> SmbFileSlot {
        let mut cache = self.file_cache.lock().await;
        cache
            .entry(path.to_path_buf())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None)))
            .clone()
    }

    async fn evict(&self, path: &std::path::Path) {
        self.file_cache.lock().await.remove(path);
    }
}

impl crate::backup::aio::transport::SourceReader for SmbSource {
    fn read_block(
        &self,
        mut block: crate::backup::aio::transport::CopyBlock,
    ) -> BoxFuture<
        'static,
        Result<
            crate::backup::aio::transport::CopyBlock,
            (crate::backup::aio::transport::CopyBlock, String),
        >,
    > {
        let this = self.clone();
        Box::pin(async move {
            if block.file_size == 0 {
                block.is_last = true;
                return Ok(block);
            }
            let rel = block.src_path.to_string_lossy().replace('\\', "/");
            let unc = match crate::smb::relative_unc_path(&this.location, &rel) {
                Ok(unc) => unc,
                Err(e) => return Err((block, e)),
            };
            let remaining = block.file_size.saturating_sub(block.src_offset) as usize;
            let len = remaining.min(clamp_copy_buffer_size(this.buffer_size));
            let will_be_last = block.src_offset.saturating_add(len as u64) >= block.file_size;
            if block.src_offset == 0 && will_be_last && len > 0 {
                let args = smb_client::FileCreateArgs::make_open_existing(
                    smb_client::FileAccessMask::new().with_generic_read(true),
                );
                match this
                    .pool
                    .client()
                    .read_file_compound(&unc, &args, len as u32, 0)
                    .await
                {
                    Ok((data, _file_id)) => {
                        block.src_offset = data.len() as u64;
                        block.is_last = true;
                        block.data = data;
                        return Ok(block);
                    }
                    Err(e) => {
                        log::debug!("SMB compound read failed for {unc}, falling back: {e}");
                    }
                }
            }

            let slot = this.slot_for(&block.src_path).await;
            let mut guard = slot.lock().await;

            if guard.is_none() {
                let args = smb_client::FileCreateArgs::make_open_existing(
                    smb_client::FileAccessMask::new().with_generic_read(true),
                );
                let resource = match this.pool.client().create_file(&unc, &args).await {
                    Ok(resource) => resource,
                    Err(e) => {
                        drop(guard);
                        this.evict(&block.src_path).await;
                        return Err((block, format!("open {unc}: {e}")));
                    }
                };
                match resource {
                    smb_client::Resource::File(file) => *guard = Some(file),
                    other => {
                        let _ = crate::smb::close_resource(other).await;
                        drop(guard);
                        this.evict(&block.src_path).await;
                        return Err((block, format!("open {unc}: not a file")));
                    }
                }
            }

            let remaining = block.file_size.saturating_sub(block.src_offset) as usize;
            let len = remaining.min(clamp_copy_buffer_size(this.buffer_size));
            let mut chunk = vec![0u8; len];
            let read = guard
                .as_mut()
                .expect("cached SMB handle missing")
                .read_block(&mut chunk, block.src_offset, None, false)
                .await;

            match read {
                Ok(n) => {
                    chunk.truncate(n);
                    block.data = chunk;
                    block.src_offset = block.src_offset.saturating_add(n as u64);
                    block.is_last = block.src_offset >= block.file_size || n == 0;
                    if block.is_last {
                        let file = guard.take();
                        drop(guard);
                        this.evict(&block.src_path).await;
                        if let Some(file) = file {
                            let _ = file.close().await;
                        }
                    }
                    Ok(block)
                }
                Err(e) => {
                    let file = guard.take();
                    drop(guard);
                    this.evict(&block.src_path).await;
                    if let Some(file) = file {
                        let _ = file.close().await;
                    }
                    Err((block, format!("read {rel}: {e}")))
                }
            }
        })
    }

    fn finish(&self) -> BoxFuture<'static, Result<(), String>> {
        let this = self.clone();
        Box::pin(async move {
            let slots: Vec<SmbFileSlot> = {
                let mut cache = this.file_cache.lock().await;
                cache.drain().map(|(_, slot)| slot).collect()
            };
            for slot in slots {
                let mut guard = slot.lock().await;
                if let Some(file) = guard.take() {
                    let _ = file.close().await;
                }
            }
            this.pool.close().await
        })
    }
}
