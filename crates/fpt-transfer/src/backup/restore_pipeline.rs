//! Generic restore-side copy pipeline.
//!
//! Restore is the inverse of backup copy:
//! - control-file entries are mapped back to paths relative to the original source
//! - file data is read from local `D_REPO`
//! - small aggregated files are extracted from shared `.AGGR/shard-*` blobs on demand
//! - the selected target transport writes the restored bytes

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::backup::aio::restore_ops::RestoreOps;
use std::time::{Duration, UNIX_EPOCH};

use log::{debug, error, info, warn};
use tokio::sync::{mpsc, Semaphore};

use crate::backup::aggregate::aggregate_dir_index::{read_dir_index, BINARY_DIR_INDEX_FILE_NAME};
use crate::backup::aggregate::aggregate_index::{AggregateIndex, BINARY_INDEX_FILE_NAME};
use crate::backup::aggregate::aggregate_restore::AggregateRestoreEngine;
use crate::backup::aggregate::{AggregateLayout, AGGREGATE_DIR_NAME, AGGREGATE_ROOT_DIR};
use crate::backup::aio::entry::EntryMapping;
use crate::backup::aio::transport::{SourceReader, TargetWriter};
use crate::backup::copy_block::CopyBlock;
use crate::backup::copy_plan::{produce_copy_plan, CopyPlanEntry, FileCopyPlan};
use crate::backup::RestoreStats;
use crate::core::policy::RestorePolicy;
use crate::core::special_file_policy::SpecialFilePolicy;
use crate::failure::{FailureItemType, FailureRecord, FailureRecorder};
use crate::scanner::metadata::FileMeta;

#[derive(Clone)]
pub struct LocalRepoRestoreSource {
    pub d_repo_base: PathBuf,
    layout: AggregateLayout,
    aggregate: Arc<AggregateRestoreEngine>,
    index_cache: Arc<Mutex<std::collections::HashMap<PathBuf, Arc<AggregateIndex>>>>,
}

impl LocalRepoRestoreSource {
    pub fn new(
        d_repo_base: PathBuf,
        _original_source_base: PathBuf,
        layout: AggregateLayout,
    ) -> Result<Self, String> {
        let aggregate = AggregateRestoreEngine::new(d_repo_base.clone())
            .map_err(|e| format!("init aggregate restore engine: {e}"))?;
        Ok(Self {
            d_repo_base,
            layout,
            aggregate: Arc::new(aggregate),
            index_cache: Arc::new(Mutex::new(std::collections::HashMap::new())),
        })
    }

    fn get_or_open_index(&self, index_path: &Path) -> Result<Arc<AggregateIndex>, String> {
        let mut cache = self.index_cache.lock().unwrap();
        if let Some(index) = cache.get(index_path) {
            return Ok(Arc::clone(index));
        }
        let index = Arc::new(
            AggregateIndex::open(index_path)
                .map_err(|e| format!("open aggregate index {}: {e}", index_path.display()))?,
        );
        cache.insert(index_path.to_path_buf(), Arc::clone(&index));
        Ok(index)
    }
}

impl SourceReader for LocalRepoRestoreSource {
    fn read_block(
        &self,
        mut block: CopyBlock,
    ) -> futures_util::future::BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        let this = self.clone();
        Box::pin(async move {
            let rel_path = block.src_path.clone();
            let rel_path_string = rel_path.to_string_lossy().replace('\\', "/");
            let aggregate_info = match this.layout {
                AggregateLayout::Shard => {
                    let index_path = this
                        .d_repo_base
                        .join(AGGREGATE_ROOT_DIR)
                        .join(BINARY_INDEX_FILE_NAME);
                    this.get_or_open_index(&index_path).and_then(|index| {
                        index.query_file(&rel_path_string).map_err(|e| {
                            format!("query aggregate index {}: {e}", index_path.display())
                        })
                    })
                }
                AggregateLayout::DirLevel => {
                    let rel_path_obj = PathBuf::from(&rel_path_string);
                    let parent = rel_path_obj.parent().unwrap_or_else(|| Path::new(""));
                    let blob_dir = if parent.as_os_str().is_empty() {
                        PathBuf::from(AGGREGATE_DIR_NAME)
                    } else {
                        parent.join(AGGREGATE_DIR_NAME)
                    };
                    let index_path = this
                        .d_repo_base
                        .join(&blob_dir)
                        .join(BINARY_DIR_INDEX_FILE_NAME);
                    read_dir_index(&index_path, &rel_path_string).map_err(|e| {
                        format!("query dir aggregate index {}: {e}", index_path.display())
                    })
                }
            };

            let data = match aggregate_info {
                Ok(Some(info)) => this
                    .aggregate
                    .read_from_blob(&info.blob_path, info.offset, info.size)
                    .map_err(|e| format!("read aggregated {:?}: {e}", rel_path)),
                Ok(None) => {
                    let full_path = this.d_repo_base.join(&rel_path);
                    let expected_size = block.file_size;
                    let offset = block.src_offset;
                    tokio::task::spawn_blocking(move || {
                        crate::backup::aio::local_fs::read_local_file_chunk(
                            &full_path,
                            offset,
                            expected_size,
                            crate::backup::aio::transport::DEFAULT_COPY_BUFFER_SIZE,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("blocking task panicked: {e}")))
                }
                Err(e) => Err(format!("lookup aggregated {:?}: {e}", rel_path)),
            };

            match data {
                Ok(buf) => {
                    block.src_offset = block.src_offset.saturating_add(buf.len() as u64);
                    block.is_last = block.src_offset >= block.file_size;
                    block.data = buf;
                    Ok(block)
                }
                Err(msg) => Err((block, msg)),
            }
        })
    }
}

/// Restore data source: local staged repo, remote D_REPO, or a chain.
#[derive(Clone)]
pub enum RestoreSource {
    Local(LocalRepoRestoreSource),
    #[cfg(any(feature = "nfs", feature = "smb"))]
    Remote(RemoteRepoRestoreSource),
    #[allow(dead_code)]
    Chain(RestoreChain),
}

impl SourceReader for RestoreSource {
    fn read_block(
        &self,
        block: CopyBlock,
    ) -> futures_util::future::BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        match self {
            RestoreSource::Local(source) => source.read_block(block),
            #[cfg(any(feature = "nfs", feature = "smb"))]
            RestoreSource::Remote(source) => source.read_block(block),
            RestoreSource::Chain(source) => source.read_block(block),
        }
    }
}

#[derive(Clone)]
pub struct RestoreChain {
    sources: Vec<RestoreSource>,
}

impl RestoreChain {
    #[allow(dead_code)]
    pub fn new(sources: Vec<RestoreSource>) -> Self {
        Self { sources }
    }
}

impl SourceReader for RestoreChain {
    fn read_block(
        &self,
        block: CopyBlock,
    ) -> futures_util::future::BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        let sources = self.sources.clone();
        Box::pin(async move {
            let original = block.clone();
            let mut last_error = String::new();
            for source in &sources {
                match source.read_block(original.clone()).await {
                    Ok(done) => return Ok(done),
                    Err((_, error)) => {
                        last_error = error;
                    }
                }
            }
            Err((
                original,
                format!("file not found in any copy of the chain: {last_error}"),
            ))
        })
    }
}

#[cfg(feature = "nfs")]
#[derive(Clone)]
pub enum RemoteData {
    Nfs(NfsRestoreSource),
    #[cfg(feature = "smb")]
    Smb(SmbRestoreSource),
}

#[cfg(not(feature = "nfs"))]
#[cfg(feature = "smb")]
#[derive(Clone)]
pub enum RemoteData {
    Smb(SmbRestoreSource),
}

#[cfg(any(feature = "nfs", feature = "smb"))]
#[derive(Clone)]
pub struct RemoteRepoRestoreSource {
    d_repo_base: PathBuf,
    layout: AggregateLayout,
    data: RemoteData,
    index_cache: Arc<Mutex<std::collections::HashMap<PathBuf, Arc<AggregateIndex>>>>,
}

#[cfg(any(feature = "nfs", feature = "smb"))]
impl RemoteRepoRestoreSource {
    pub fn new(d_repo_base: PathBuf, layout: AggregateLayout, data: RemoteData) -> Self {
        Self {
            d_repo_base,
            layout,
            data,
            index_cache: Arc::new(Mutex::new(std::collections::HashMap::new())),
        }
    }

    fn get_or_open_index(&self, index_path: &Path) -> Result<Arc<AggregateIndex>, String> {
        let mut cache = self.index_cache.lock().unwrap();
        if let Some(index) = cache.get(index_path) {
            return Ok(Arc::clone(index));
        }
        let index = Arc::new(
            AggregateIndex::open(index_path)
                .map_err(|e| format!("open aggregate index {}: {e}", index_path.display()))?,
        );
        cache.insert(index_path.to_path_buf(), Arc::clone(&index));
        Ok(index)
    }

    async fn read_remote(&self, block: CopyBlock) -> Result<CopyBlock, (CopyBlock, String)> {
        match &self.data {
            #[cfg(feature = "nfs")]
            RemoteData::Nfs(data) => data.read_block(block).await,
            #[cfg(feature = "smb")]
            RemoteData::Smb(data) => data.read_block(block).await,
        }
    }
}

#[cfg(any(feature = "nfs", feature = "smb"))]
impl SourceReader for RemoteRepoRestoreSource {
    fn read_block(
        &self,
        block: CopyBlock,
    ) -> futures_util::future::BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        let this = self.clone();
        Box::pin(async move {
            let rel_path = block.src_path.clone();
            let rel_path_string = rel_path.to_string_lossy().replace('\\', "/");
            let aggregate_info = match this.layout {
                AggregateLayout::Shard => {
                    let index_path = this
                        .d_repo_base
                        .join(AGGREGATE_ROOT_DIR)
                        .join(BINARY_INDEX_FILE_NAME);
                    this.get_or_open_index(&index_path).and_then(|index| {
                        index.query_file(&rel_path_string).map_err(|e| {
                            format!("query aggregate index {}: {e}", index_path.display())
                        })
                    })
                }
                AggregateLayout::DirLevel => {
                    let rel_path_obj = PathBuf::from(&rel_path_string);
                    let parent = rel_path_obj.parent().unwrap_or_else(|| Path::new(""));
                    let blob_dir = if parent.as_os_str().is_empty() {
                        PathBuf::from(AGGREGATE_DIR_NAME)
                    } else {
                        parent.join(AGGREGATE_DIR_NAME)
                    };
                    let index_path = this
                        .d_repo_base
                        .join(&blob_dir)
                        .join(BINARY_DIR_INDEX_FILE_NAME);
                    read_dir_index(&index_path, &rel_path_string).map_err(|e| {
                        format!("query dir aggregate index {}: {e}", index_path.display())
                    })
                }
            };

            match aggregate_info {
                Ok(Some(info)) => {
                    let mut blob_block = block.clone();
                    // The NFS source derives its read size from meta.size; make
                    // the block describe the blob slice rather than the file.
                    let mut blob_meta = (*blob_block.meta).clone();
                    blob_meta.size = info.offset + info.size;
                    blob_block.meta = Arc::new(blob_meta);
                    blob_block.src_path = PathBuf::from(&info.blob_path);
                    blob_block.src_offset = info.offset;
                    blob_block.file_size = info.offset + info.size;
                    blob_block.is_last = false;
                    blob_block.data.clear();
                    let mut collected = Vec::with_capacity(info.size as usize);
                    loop {
                        let next = match this.read_remote(blob_block).await {
                            Ok(next) => next,
                            Err((failed, msg)) => {
                                return Err((
                                    failed,
                                    format!("read aggregated {:?}: {msg}", rel_path),
                                ))
                            }
                        };
                        let empty = next.data.is_empty();
                        collected.extend_from_slice(&next.data);
                        if next.src_offset >= next.file_size || empty {
                            break;
                        }
                        blob_block = next;
                        blob_block.data.clear();
                    }
                    collected.truncate(info.size as usize);
                    if collected.len() != info.size as usize {
                        return Err((
                            block,
                            format!(
                                "aggregated blob slice {:?} short read: {} of {} bytes",
                                rel_path,
                                collected.len(),
                                info.size
                            ),
                        ));
                    }
                    let mut done = block;
                    done.data = collected;
                    done.src_offset = done.file_size;
                    done.is_last = true;
                    Ok(done)
                }
                Ok(None) => this.read_remote(block).await,
                Err(e) => Err((block, format!("lookup aggregated {:?}: {e}", rel_path))),
            }
        })
    }
}

#[cfg(feature = "nfs")]
#[derive(Clone)]
pub struct NfsRestoreSource {
    source: crate::nfs::backup::transport::NfsSource,
}

#[cfg(feature = "nfs")]
impl NfsRestoreSource {
    pub fn new(
        pool: std::sync::Arc<crate::nfs::connection::NfsConnectionPool>,
        buffer_size: usize,
    ) -> Self {
        let root_fh = pool.root_fh();
        let read_chunk = pool.server_rtmax;
        Self {
            source: crate::nfs::backup::transport::NfsSource {
                pool,
                dir_cache: crate::nfs::backup::reader::new_file_handle_cache(),
                root_fh,
                read_chunk,
                buffer_size,
            },
        }
    }
}

#[cfg(feature = "nfs")]
fn with_d_repo_prefix(mut path: PathBuf) -> PathBuf {
    if !path.starts_with("D_REPO") {
        path = PathBuf::from("D_REPO").join(path);
    }
    path
}

#[cfg(feature = "nfs")]
impl SourceReader for NfsRestoreSource {
    fn read_block(
        &self,
        mut block: CopyBlock,
    ) -> futures_util::future::BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        block.src_path = with_d_repo_prefix(block.src_path);
        self.source.read_block(block)
    }
}

#[cfg(feature = "smb")]
#[derive(Clone)]
pub struct SmbRestoreSource {
    location: crate::smb::SmbLocation,
    pool: std::sync::Arc<crate::smb::SmbClientPool>,
    buffer_size: usize,
}

#[cfg(feature = "smb")]
impl SmbRestoreSource {
    pub fn new(
        location: crate::smb::SmbLocation,
        pool: std::sync::Arc<crate::smb::SmbClientPool>,
        buffer_size: usize,
    ) -> Self {
        Self {
            location,
            pool,
            buffer_size,
        }
    }
}

#[cfg(feature = "smb")]
impl SourceReader for SmbRestoreSource {
    fn read_block(
        &self,
        mut block: CopyBlock,
    ) -> futures_util::future::BoxFuture<'static, Result<CopyBlock, (CopyBlock, String)>> {
        let this = self.clone();
        Box::pin(async move {
            let rel = format!(
                "D_REPO/{}",
                block.src_path.to_string_lossy().replace('\\', "/")
            );
            let unc = match crate::smb::relative_unc_path(&this.location, &rel) {
                Ok(unc) => unc,
                Err(e) => return Err((block, e)),
            };
            let args = smb_client::FileCreateArgs::make_open_existing(
                smb_client::FileAccessMask::new().with_generic_read(true),
            );
            let resource = match this.pool.client().create_file(&unc, &args).await {
                Ok(resource) => resource,
                Err(e) => return Err((block, format!("open {unc}: {e}"))),
            };
            let file = match resource {
                smb_client::Resource::File(file) => file,
                other => {
                    let _ = crate::smb::close_resource(other).await;
                    return Err((block, format!("open {unc}: not a file")));
                }
            };
            let remaining = block.file_size.saturating_sub(block.src_offset) as usize;
            let len = remaining.min(this.buffer_size.max(1));
            let mut chunk = vec![0u8; len];
            let read = file
                .read_block(&mut chunk, block.src_offset, None, false)
                .await;
            let close = file.close().await;
            match read {
                Ok(n) => {
                    chunk.truncate(n);
                    block.data = chunk;
                    block.src_offset = block.src_offset.saturating_add(n as u64);
                    block.is_last = block.src_offset >= block.file_size || n == 0;
                    let _ = close;
                    Ok(block)
                }
                Err(e) => {
                    let _ = close;
                    Err((block, format!("read {rel}: {e}")))
                }
            }
        })
    }
}

pub async fn run_restore_copy_pipeline<T, R>(
    control_file: PathBuf,
    meta_dir: PathBuf,
    original_source_base: PathBuf,
    source: RestoreSource,
    target: T,
    restore_ops: R,
    target_local_base: Option<PathBuf>,
    policy: RestorePolicy,
    special_file_policy: SpecialFilePolicy,
    sync_writes: bool,
    stats: Arc<Mutex<RestoreStats>>,
    log_prefix: &'static str,
    max_concurrent_tasks: usize,
    cancel: crate::cancel::CancelToken,
    failure_recorder: Option<FailureRecorder>,
) where
    T: TargetWriter,
    R: RestoreOps + Clone + Send + Sync + 'static,
{
    if target_local_base.is_none() && policy != RestorePolicy::Replace {
        warn!("{log_prefix}: restore policy {policy:?} is only enforced for local targets; remote target will use Replace semantics");
    }

    if crate::scanner::metadata::ControlFileReader::open(&control_file).is_err()
        || !meta_dir.exists()
    {
        error!(
            "{log_prefix}: cannot open control file or meta dir (ctrl={:?}, meta={:?})",
            control_file, meta_dir
        );
        stats.lock().unwrap().files_failed += 1;
        if let Some(recorder) = &failure_recorder {
            recorder.record(FailureRecord::from_detail(
                "restore",
                "open_control",
                FailureItemType::Unknown,
                control_file.to_string_lossy(),
                "cannot open control file or metadata directory",
                1,
            ));
        }
        return;
    }

    let task_sem = Arc::new(Semaphore::new(max_concurrent_tasks.max(1)));
    let (entry_tx, mut entry_rx) = mpsc::channel::<CopyPlanEntry>(256);

    let producer_handle = {
        let entry_tx = entry_tx.clone();
        let _ = original_source_base;
        let mapping = EntryMapping::remote_to_local();
        let producer_cancel = cancel.clone();
        tokio::task::spawn_blocking(move || {
            produce_copy_plan(
                control_file,
                meta_dir,
                mapping,
                log_prefix,
                |_| false,
                |entry| !producer_cancel.is_cancelled() && entry_tx.blocking_send(entry).is_ok(),
            );
        })
    };
    drop(entry_tx);

    let mut task_handles = Vec::new();

    while let Some(item) = entry_rx.recv().await {
        if cancel.is_cancelled() {
            break;
        }
        match item {
            CopyPlanEntry::Directory {
                dst_path,
                is_continuation,
                ..
            } => {
                let target2 = target.clone();
                let stats2 = Arc::clone(&stats);
                let task_sem2 = Arc::clone(&task_sem);
                let recorder2 = failure_recorder.clone();
                let path = dst_path;
                let permit = task_sem2.acquire_owned().await.unwrap();
                let h = tokio::spawn(async move {
                    let _permit = permit;
                    match target2.create_dir(path.clone()).await {
                        Ok(()) => {
                            if !is_continuation {
                                stats2.lock().unwrap().dirs_created += 1;
                            }
                        }
                        Err(e) => {
                            error!("{log_prefix}: mkdir {:?}: {e}", path);
                            if let Some(recorder) = &recorder2 {
                                recorder.record(FailureRecord::from_detail(
                                    "restore",
                                    "create_dir",
                                    FailureItemType::Directory,
                                    path.to_string_lossy(),
                                    e,
                                    1,
                                ));
                            }
                        }
                    }
                });
                task_handles.push(h);
            }
            CopyPlanEntry::File(FileCopyPlan::Direct {
                meta,
                src_path,
                dst_path,
            }) => {
                if let Some(ref symlink_target) = meta.common.symlink_target_path {
                    // Create symlink instead of copying file content
                    let symlink_full_path = target_local_base
                        .as_ref()
                        .map(|base| base.join(&dst_path))
                        .unwrap_or_else(|| dst_path.clone());
                    debug!(
                        "{log_prefix}: restoring symlink {:?} -> {:?}",
                        symlink_full_path, symlink_target
                    );
                    if let Some(parent) = symlink_full_path.parent() {
                        if let Err(e) = tokio::fs::create_dir_all(parent).await {
                            log::warn!(
                                "{log_prefix}: failed to create symlink parent dir {:?}: {e}",
                                parent
                            );
                        }
                    }
                    match restore_ops.create_symlink(&symlink_full_path, symlink_target) {
                        Ok(()) => {
                            restore_ops.restore_metadata(&symlink_full_path, &meta.common);
                            stats.lock().unwrap().files_restored += 1;
                        }
                        Err(e) => {
                            error!("{log_prefix}: symlink {:?}: {e}", symlink_full_path);
                            stats.lock().unwrap().files_failed += 1;
                            if let Some(recorder) = &failure_recorder {
                                recorder.record(FailureRecord::from_detail(
                                    "restore",
                                    "create_symlink",
                                    FailureItemType::Symlink,
                                    symlink_full_path.to_string_lossy(),
                                    e,
                                    1,
                                ));
                            }
                        }
                    }
                    continue;
                }

                if crate::scanner::metadata::is_special_mode(meta.common.mode) {
                    match (special_file_policy, target_local_base.as_ref()) {
                        (SpecialFilePolicy::Skip, _) => {
                            debug!("{log_prefix}: skipping special file {:?}", dst_path);
                        }
                        (_, Some(base)) => {
                            let full = base.join(&dst_path);
                            if let Some(parent) = full.parent() {
                                let _ = tokio::fs::create_dir_all(parent).await;
                            }
                            match crate::backup::local::local_metadata::create_special_node(
                                &full, &meta,
                            ) {
                                Ok(()) => {
                                    restore_ops.restore_metadata(&full, &meta.common);
                                    stats.lock().unwrap().files_restored += 1;
                                }
                                Err(e) => {
                                    error!("{log_prefix}: special {:?}: {e}", full);
                                    stats.lock().unwrap().files_failed += 1;
                                    if let Some(recorder) = &failure_recorder {
                                        recorder.record(FailureRecord::from_detail(
                                            "restore",
                                            "create_special",
                                            FailureItemType::Special,
                                            full.to_string_lossy(),
                                            e.to_string(),
                                            1,
                                        ));
                                    }
                                }
                            }
                        }
                        (SpecialFilePolicy::Fail, None) => {
                            error!(
                                "{log_prefix}: remote target cannot recreate special file {:?}",
                                dst_path
                            );
                            stats.lock().unwrap().files_failed += 1;
                        }
                        (SpecialFilePolicy::MetadataOnly, None) => {
                            debug!(
                                "{log_prefix}: metadata-only special file skipped on remote target: {:?}",
                                dst_path
                            );
                        }
                    }
                    continue;
                }

                let target2 = target.clone();
                let source2 = source.clone();
                let stats2 = Arc::clone(&stats);
                let task_sem2 = Arc::clone(&task_sem);
                let local_target_base2 = target_local_base.clone();
                let restore_ops2 = restore_ops.clone();
                let cancel2 = cancel.clone();
                let recorder2 = failure_recorder.clone();

                let permit = task_sem2.acquire_owned().await.unwrap();
                let h = tokio::spawn(async move {
                    let _permit = permit;

                    if should_skip_restore(&meta, &dst_path, local_target_base2.as_ref(), policy)
                        .await
                    {
                        let mut guard = stats2.lock().unwrap();
                        guard.files_skipped += 1;
                        guard.bytes_skipped += meta.size;
                        return;
                    }

                    let restore_rel = dst_path.clone();
                    let restore_full_path = local_target_base2
                        .as_ref()
                        .map(|base| base.join(&restore_rel))
                        .unwrap_or_else(|| restore_rel.clone());
                    let file_size = meta.size;
                    let mut block = CopyBlock {
                        meta: Arc::new(meta),
                        src_path,
                        dst_path,
                        src_offset: 0,
                        dst_offset: 0,
                        file_size,
                        data: Vec::new(),
                        is_last: file_size == 0,
                    };
                    loop {
                        if cancel2.is_cancelled() {
                            return;
                        }
                        block = match source2.read_block(block).await {
                            Ok(block) => block,
                            Err((failed_block, msg)) => {
                                error!("{log_prefix}: read {:?}: {msg}", failed_block.src_path);
                                stats2.lock().unwrap().files_failed += 1;
                                if let Some(recorder) = &recorder2 {
                                    recorder.record(FailureRecord::from_detail(
                                        "restore",
                                        "read",
                                        FailureItemType::File,
                                        failed_block.src_path.to_string_lossy(),
                                        msg,
                                        1,
                                    ));
                                }
                                return;
                            }
                        };

                        if block.data_len() == 0 && !block.read_complete() {
                            error!(
                                "{log_prefix}: read {:?}: zero-length chunk before EOF",
                                block.src_path
                            );
                            stats2.lock().unwrap().files_failed += 1;
                            if let Some(recorder) = &recorder2 {
                                recorder.record(FailureRecord::from_detail(
                                    "restore",
                                    "read",
                                    FailureItemType::File,
                                    block.src_path.to_string_lossy(),
                                    "zero-length chunk before EOF",
                                    1,
                                ));
                            }
                            return;
                        }

                        block = match target2.write_block(block).await {
                            Ok(block) => block,
                            Err((failed_block, msg)) => {
                                error!("{log_prefix}: write {:?}: {msg}", failed_block.dst_path);
                                stats2.lock().unwrap().files_failed += 1;
                                if let Some(recorder) = &recorder2 {
                                    recorder.record(FailureRecord::from_detail(
                                        "restore",
                                        "write",
                                        FailureItemType::File,
                                        failed_block.dst_path.to_string_lossy(),
                                        msg,
                                        1,
                                    ));
                                }
                                return;
                            }
                        };

                        if block.read_complete() && block.write_complete() {
                            debug!(
                                "{log_prefix}: restored {:?} (attr=0x{:x})",
                                restore_rel, block.meta.common.attr
                            );
                            if sync_writes && local_target_base2.is_some() {
                                if let Ok(file) = tokio::fs::OpenOptions::new()
                                    .write(true)
                                    .open(&restore_full_path)
                                    .await
                                {
                                    let _ = file.sync_all().await;
                                }
                            }
                            // Restore metadata (attributes, xattrs, ACLs)
                            restore_ops2.restore_metadata(&restore_full_path, &block.meta.common);
                            let mut guard = stats2.lock().unwrap();
                            guard.files_restored += 1;
                            guard.bytes_restored += block.file_size;
                            break;
                        }

                        block.clear_data();
                    }
                });
                task_handles.push(h);
            }
            CopyPlanEntry::File(FileCopyPlan::Aggregate { src_path, .. }) => {
                error!(
                    "{log_prefix}: unexpected aggregate restore plan for {:?}",
                    src_path
                );
                stats.lock().unwrap().files_failed += 1;
                if let Some(recorder) = &failure_recorder {
                    recorder.record(FailureRecord::from_detail(
                        "restore",
                        "read",
                        FailureItemType::File,
                        src_path.to_string_lossy(),
                        "unexpected aggregate restore plan",
                        1,
                    ));
                }
            }
        }
    }

    if let Err(e) = producer_handle.await {
        error!("{log_prefix}: entry producer panicked: {e}");
    }

    for h in task_handles {
        if let Err(e) = h.await {
            error!("{log_prefix}: task panicked: {e}");
        }
    }

    if let Err(e) = source.finish().await {
        error!("{log_prefix}: source finalization failed: {e}");
    }
    if let Err(e) = target.finish().await {
        error!("{log_prefix}: target finalization failed: {e}");
    }

    let snapshot = stats.lock().unwrap().clone();
    info!(
        "{log_prefix}: complete: {} restored, {} skipped, {} bytes, {} failed",
        snapshot.files_restored,
        snapshot.files_skipped,
        snapshot.bytes_restored,
        snapshot.files_failed,
    );
}

#[cfg(all(test, feature = "nfs"))]
mod tests {
    use super::with_d_repo_prefix;
    use std::path::PathBuf;

    #[test]
    fn d_repo_prefix_is_idempotent() {
        let once = with_d_repo_prefix(PathBuf::from("dir/file.bin"));
        assert_eq!(once, PathBuf::from("D_REPO/dir/file.bin"));
        let twice = with_d_repo_prefix(once.clone());
        assert_eq!(twice, once);
    }
}

async fn should_skip_restore(
    meta: &FileMeta,
    dst_path: &Path,
    target_local_base: Option<&PathBuf>,
    policy: RestorePolicy,
) -> bool {
    let Some(base) = target_local_base else {
        return false;
    };
    let target_path = base.join(dst_path);
    let source_mtime = Some(UNIX_EPOCH + Duration::from_secs(meta.common.mtime as u64));
    let target_path2 = target_path.clone();
    tokio::task::spawn_blocking(move || {
        let metadata = std::fs::metadata(&target_path2).ok();
        let target_exists = metadata.is_some();
        let target_mtime = metadata.and_then(|m| m.modified().ok());
        !policy.should_restore(source_mtime, target_exists, target_mtime)
    })
    .await
    .unwrap_or(false)
}
