//! Async SMB directory scanner for Fpt.
//!
//! This scanner walks an SMB share root using `smb-rs`, emitting the same
//! `DirBatchScanResult` batches as the local and NFS scanners so the existing
//! metadata/control-file pipeline can be reused unchanged.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use futures_util::StreamExt;
use smb_client::{
    CreateDisposition, CreateOptions, DirAccessMask, Directory, FileAllInformation, FileCreateArgs,
    FileIdBothDirectoryInformation, Resource, UncPath,
};
use tokio::sync::mpsc;

use crate::failure::{FailureItemType, FailureRecorder, RetryPolicy};
use crate::scanner::filter::logical_path_from_physical;
use crate::scanner::models::DirBatchScanResult;
use crate::scanner::options::ScanOption;
use crate::smb::fstat::{
    share_devno, smb_all_info_to_dir_meta, smb_dir_info_to_file_meta, smb_dir_seed_from_entry,
    smb_seed_to_dir_meta, SmbDirSeed,
};
use crate::smb::SmbLocation;

#[derive(Clone)]
pub struct SmbScanner {
    client: Arc<smb_client::Client>,
    location: SmbLocation,
    devno: u64,
    metrics: Arc<SmbScanMetrics>,
    retry_policy: RetryPolicy,
    failure_recorder: Option<FailureRecorder>,
}

#[derive(Default)]
struct SmbScanMetrics {
    dir_open_calls: AtomicU64,
    dir_open_ns: AtomicU64,
    dir_query_info_calls: AtomicU64,
    dir_query_info_ns: AtomicU64,
    dir_query_calls: AtomicU64,
    dir_query_ns: AtomicU64,
    link_count_calls: AtomicU64,
    link_count_ns: AtomicU64,
    close_calls: AtomicU64,
    close_ns: AtomicU64,
}

impl SmbScanMetrics {
    fn add_dir_open(&self, started: Instant) {
        self.dir_open_calls.fetch_add(1, Ordering::Relaxed);
        self.dir_open_ns.fetch_add(
            started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            Ordering::Relaxed,
        );
    }

    fn add_dir_query_info(&self, started: Instant) {
        self.dir_query_info_calls.fetch_add(1, Ordering::Relaxed);
        self.dir_query_info_ns.fetch_add(
            started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            Ordering::Relaxed,
        );
    }

    fn add_dir_query(&self, started: Instant) {
        self.dir_query_calls.fetch_add(1, Ordering::Relaxed);
        self.dir_query_ns.fetch_add(
            started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            Ordering::Relaxed,
        );
    }

    fn log_summary(&self) {
        fn fmt_ms(total_ns: u64) -> String {
            format!("{:.3} ms", total_ns as f64 / 1_000_000.0)
        }
        fn fmt_avg(total_ns: u64, calls: u64) -> String {
            if calls == 0 {
                "0.000 ms".to_string()
            } else {
                format!("{:.3} ms", total_ns as f64 / calls as f64 / 1_000_000.0)
            }
        }

        let dir_open_calls = self.dir_open_calls.load(Ordering::Relaxed);
        let dir_open_ns = self.dir_open_ns.load(Ordering::Relaxed);
        let dir_query_info_calls = self.dir_query_info_calls.load(Ordering::Relaxed);
        let dir_query_info_ns = self.dir_query_info_ns.load(Ordering::Relaxed);
        let dir_query_calls = self.dir_query_calls.load(Ordering::Relaxed);
        let dir_query_ns = self.dir_query_ns.load(Ordering::Relaxed);
        let link_count_calls = self.link_count_calls.load(Ordering::Relaxed);
        let link_count_ns = self.link_count_ns.load(Ordering::Relaxed);
        let close_calls = self.close_calls.load(Ordering::Relaxed);
        let close_ns = self.close_ns.load(Ordering::Relaxed);

        log::info!(
            "SMB scan timing: dir_open={} total={} avg={}, dir_query_info={} total={} avg={}, dir_query={} total={} avg={}, link_count={} total={} avg={}, close={} total={} avg={}",
            dir_open_calls,
            fmt_ms(dir_open_ns),
            fmt_avg(dir_open_ns, dir_open_calls),
            dir_query_info_calls,
            fmt_ms(dir_query_info_ns),
            fmt_avg(dir_query_info_ns, dir_query_info_calls),
            dir_query_calls,
            fmt_ms(dir_query_ns),
            fmt_avg(dir_query_ns, dir_query_calls),
            link_count_calls,
            fmt_ms(link_count_ns),
            fmt_avg(link_count_ns, link_count_calls),
            close_calls,
            fmt_ms(close_ns),
            fmt_avg(close_ns, close_calls),
        );
    }
}

struct DirTask {
    unc: UncPath,
    path: String,
    depth: usize,
    seed: Option<SmbDirSeed>,
}

struct DirScanOutput {
    batches: Vec<DirBatchScanResult>,
    children: Vec<DirTask>,
}

impl SmbScanner {
    pub async fn new(
        location: &SmbLocation,
        retry_policy: RetryPolicy,
        failure_recorder: Option<FailureRecorder>,
    ) -> Result<Self, String> {
        let client = crate::smb::connect_client(location).await?;

        Ok(Self {
            client,
            location: location.clone(),
            devno: share_devno(&location.host, &location.share),
            metrics: Arc::new(SmbScanMetrics::default()),
            retry_policy,
            failure_recorder,
        })
    }

    pub async fn scan(
        &self,
        scan_option: &ScanOption,
        tx: mpsc::Sender<DirBatchScanResult>,
    ) -> Result<(), String> {
        let root_unc = self.location.root_unc_path()?;
        let root_path = self
            .location
            .synthetic_root()
            .to_string_lossy()
            .into_owned();
        let mut pending = vec![DirTask {
            unc: root_unc,
            path: root_path,
            depth: 0,
            seed: None,
        }];
        let max_concurrent = scan_option.worker_count.max(1);
        let mut active = tokio::task::JoinSet::<DirScanOutput>::new();
        let scan_option = Arc::new(scan_option.clone());

        while !pending.is_empty() || !active.is_empty() {
            while active.len() < max_concurrent && !pending.is_empty() {
                let task = pending.pop().expect("pending non-empty");
                let scanner = self.clone();
                let scan_option = Arc::clone(&scan_option);
                active.spawn(async move { scanner.scan_one_dir(task, &scan_option).await });
            }

            match active.join_next().await {
                Some(Ok(output)) => {
                    for batch in output.batches {
                        let _ = tx.send(batch).await;
                    }
                    pending.extend(output.children);
                }
                Some(Err(e)) => return Err(format!("SMB scan task panicked: {e}")),
                None => break,
            }
        }

        self.client.close().await.map_err(|e| e.to_string())?;
        self.metrics.log_summary();
        Ok(())
    }

    async fn scan_one_dir(&self, task: DirTask, scan_option: &ScanOption) -> DirScanOutput {
        let path_filters = scan_option.meta_option.path_filters.as_ref();
        let current_logical_path = path_filters
            .map(|_| logical_path_from_physical(&scan_option.control_path, task.path.as_ref()));
        if let (Some(filters), Some(logical_path)) = (path_filters, current_logical_path.as_deref())
        {
            if !filters.should_descend_dir(logical_path) {
                return DirScanOutput {
                    batches: Vec::new(),
                    children: Vec::new(),
                };
            }
        }

        let dir_access = if task.seed.is_some() {
            DirAccessMask::new().with_list_directory(true)
        } else {
            DirAccessMask::new()
                .with_list_directory(true)
                .with_read_attributes(true)
        };
        let open_args = FileCreateArgs {
            disposition: CreateDisposition::Open,
            attributes: smb_client::FileAttributes::new().with_directory(true),
            options: CreateOptions::new().with_directory_file(true),
            desired_access: dir_access.into(),
        };

        let open_started = Instant::now();
        let resource = match crate::scanner::engine::common::retry_async(self.retry_policy, || {
            self.client.create_file(&task.unc, &open_args)
        })
        .await
        .map_err(|e| e.to_string())
        {
            Ok(r) => r,
            Err(e) => {
                self.metrics.add_dir_open(open_started);
                log::error!("SMB open dir {} failed: {}", task.path, e);
                crate::scanner::engine::common::record_scan_failure(
                    self.failure_recorder.as_ref(),
                    "open_dir",
                    FailureItemType::Directory,
                    &task.path,
                    e,
                    self.retry_policy.max_retries + 1,
                );
                if let Some(seed) = task.seed {
                    return DirScanOutput {
                        batches: vec![DirBatchScanResult {
                            dir: smb_seed_to_dir_meta(&seed, &task.path, self.devno),
                            files: Vec::new(),
                            partial: false,
                            complete: true,
                            batch_num: 0,
                            batch_total: 1,
                            is_continuation: false,
                            is_last: true,
                        }],
                        children: Vec::new(),
                    };
                }
                return DirScanOutput {
                    batches: Vec::new(),
                    children: Vec::new(),
                };
            }
        };
        self.metrics.add_dir_open(open_started);

        let dir = match resource {
            Resource::Directory(dir) => dir,
            other => {
                log::warn!("SMB path {} did not resolve to a directory", task.path);
                let _ = crate::smb::close_resource(other).await;
                return DirScanOutput {
                    batches: Vec::new(),
                    children: Vec::new(),
                };
            }
        };

        let batch_dir = if let Some(seed) = &task.seed {
            smb_seed_to_dir_meta(seed, &task.path, self.devno)
        } else {
            let query_info_started = Instant::now();
            match crate::scanner::engine::common::retry_async(self.retry_policy, || {
                dir.query_info::<FileAllInformation>()
            })
            .await
            .map_err(|e| e.to_string())
            {
                Ok(info) => {
                    self.metrics.add_dir_query_info(query_info_started);
                    smb_all_info_to_dir_meta(&info, &task.path, self.devno)
                }
                Err(e) => {
                    self.metrics.add_dir_query_info(query_info_started);
                    log::warn!(
                        "SMB query_info failed for {} (continuing with defaults): {}",
                        task.path,
                        e
                    );
                    // Fallback: create a minimal DirMeta from the path.
                    // query_info can fail on some SMB servers (e.g. Windows local shares)
                    // due to deserialization issues, but directory enumeration still works.
                    use std::path::Path;
                    let dir_name = Path::new(&task.path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    crate::scanner::metadata::DirMeta {
                        common: crate::scanner::metadata::MetaCommon {
                            name: dir_name,
                            ..Default::default()
                        },
                        path: task.path.clone(),
                        xmeta: None,
                    }
                }
            }
        };
        let batch_size = if scan_option.target_dir.prev_meta_dir.is_some()
            || scan_option.scan_batch_files == 0
        {
            usize::MAX
        } else {
            scan_option.scan_batch_files
        };
        let mut batches = Vec::new();
        let mut batch_num: u32 = 0;
        let mut batch = DirBatchScanResult {
            dir: batch_dir,
            files: Vec::new(),
            partial: false,
            complete: true,
            batch_num: 0,
            batch_total: 1,
            is_continuation: false,
            is_last: true,
        };
        let mut children = Vec::new();

        let dir = Arc::new(dir);
        {
            let query_started = Instant::now();
            let query_result =
                crate::scanner::engine::common::retry_async(self.retry_policy, || {
                    Directory::query_with_options::<FileIdBothDirectoryInformation>(
                        &dir,
                        "*",
                        scan_option.smb_query_buffer_size,
                    )
                })
                .await
                .map_err(|e| e.to_string());
            self.metrics.add_dir_query(query_started);
            let mut stream = match query_result {
                Ok(stream) => stream,
                Err(e) => {
                    log::error!("SMB query dir failed for {}: {}", task.path, e);
                    crate::scanner::engine::common::record_scan_failure(
                        self.failure_recorder.as_ref(),
                        "query_directory",
                        FailureItemType::Directory,
                        &task.path,
                        e,
                        self.retry_policy.max_retries + 1,
                    );
                    return DirScanOutput {
                        batches: vec![batch],
                        children: Vec::new(),
                    };
                }
            };

            while let Some(entry_result) = stream.next().await {
                let entry = match entry_result {
                    Ok(entry) => entry,
                    Err(e) => {
                        log::warn!("SMB dir entry read failed in {}: {}", task.path, e);
                        crate::scanner::engine::common::record_scan_failure(
                            self.failure_recorder.as_ref(),
                            "read_dir_entry",
                            FailureItemType::Unknown,
                            &task.path,
                            e.to_string(),
                            1,
                        );
                        continue;
                    }
                };

                let name = entry.file_name.to_string();
                if name == "." || name == ".." {
                    continue;
                }

                if should_skip(&name, &entry, scan_option) {
                    continue;
                }

                let child_path = format!("{}/{}", task.path, name);
                let child_unc = task.unc.clone().with_add_path(&name);
                let child_logical = path_filters.map(|_| {
                    logical_path_from_physical(&scan_option.control_path, child_path.as_ref())
                });

                if entry.file_attributes.directory() && !entry.file_attributes.reparse_point() {
                    if let (Some(filters), Some(logical)) = (path_filters, child_logical.as_deref())
                    {
                        if !filters.should_descend_dir(logical) {
                            continue;
                        }
                    }
                    if scan_option.max_depth.is_some_and(|max| task.depth >= max) {
                        continue;
                    }
                    children.push(DirTask {
                        unc: child_unc,
                        path: child_path,
                        depth: task.depth + 1,
                        seed: Some(smb_dir_seed_from_entry(&entry)),
                    });
                    continue;
                }

                if let (Some(filters), Some(logical)) = (path_filters, child_logical.as_deref()) {
                    if !filters.should_emit_file(logical) {
                        continue;
                    }
                }

                // Directory enumeration does not expose the NTFS link count, and
                // probing each file with open+query+close costs ~3 SMB round trips
                // per file (minutes for a 50k-file tree). SMB file IDs are shared
                // by hardlinks, so mark every entry as a hardlink candidate and
                // let HardlinkIndex group entries by (devno, id). Single-member
                // groups are discarded by the control planner.
                let links = if scan_option.meta_option.scan_hardlinks {
                    2
                } else {
                    1
                };

                batch
                    .files
                    .push(smb_dir_info_to_file_meta(&entry, self.devno, None, links));

                if batch.files.len() >= batch_size {
                    let dir_meta = batch.dir.clone();
                    let mut chunk = std::mem::take(&mut batch);
                    chunk.batch_num = batch_num;
                    chunk.batch_total = 0;
                    chunk.partial = true;
                    chunk.complete = false;
                    chunk.is_continuation = batch_num > 0;
                    chunk.is_last = false;
                    batches.push(chunk);
                    batch = DirBatchScanResult {
                        dir: dir_meta,
                        ..DirBatchScanResult::default()
                    };
                    batch_num += 1;
                }
            }
        }

        drop(dir);
        if let (Some(filters), Some(logical_path)) = (path_filters, current_logical_path.as_deref())
        {
            if !filters.should_emit_dir(logical_path) && batch_num == 0 && batch.files.is_empty() {
                return DirScanOutput {
                    batches: Vec::new(),
                    children,
                };
            }
        }
        batch.batch_num = batch_num;
        batch.batch_total = batch_num.saturating_add(1);
        batch.partial = false;
        batch.complete = true;
        batch.is_continuation = batch_num > 0;
        batch.is_last = true;
        batches.push(batch);
        DirScanOutput { batches, children }
    }
}

fn should_skip(
    name: &str,
    entry: &FileIdBothDirectoryInformation,
    scan_option: &ScanOption,
) -> bool {
    if !scan_option.meta_option.scan_hidden
        && (name.starts_with('.') || entry.file_attributes.hidden())
    {
        return true;
    }

    scan_option
        .meta_option
        .skip_entries
        .contains(&name.to_string())
}

// ---------------------------------------------------------------------------
// AsyncDirScanner adapter + run_smb_scan entry point
// ---------------------------------------------------------------------------

use std::future::Future;
use std::pin::Pin;

use crate::scanner::engine::aio::{run_aio_scan, AsyncDirScanner};

/// Wrapper for [`SmbScanner`] implementing [`AsyncDirScanner`].
pub(crate) struct SmbScanAdapter {
    pub scanner: SmbScanner,
}

impl AsyncDirScanner for SmbScanAdapter {
    type Error = String;

    fn scan(
        self,
        scan_option: Arc<ScanOption>,
        tx: tokio::sync::mpsc::Sender<DirBatchScanResult>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Self::Error>> + Send>> {
        Box::pin(async move { self.scanner.scan(&scan_option, tx).await })
    }
}

/// Run a full SMB scan and write metadata/control files to disk.
pub async fn run_smb_scan(
    location: &SmbLocation,
    scan_option: ScanOption,
) -> Result<(u64, u64, u64, u64, u64), String> {
    let failure_recorder = scan_option
        .failure_log
        .as_ref()
        .and_then(|cfg| FailureRecorder::create(cfg).ok());

    let smb_scanner = SmbScanner::new(location, scan_option.retry_policy, failure_recorder).await?;

    let adapter = SmbScanAdapter {
        scanner: smb_scanner,
    };

    let result = run_aio_scan(adapter, scan_option).await?;
    Ok((
        result.total_files,
        result.total_dirs,
        result.total_size,
        result.failed_files,
        result.failed_dirs,
    ))
}
