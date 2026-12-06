use crate::scanner::metadata::{DirDiff, FileDiff};
use log::{error, info};
use std::{
    cmp::Ordering,
    collections::BinaryHeap,
    fs, io,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};

use crate::core::control_files::primary_control_file_path;
use crate::scanner::{
    metadata::{
        dir_cache_path, generate_incremental_control_files, ControlFileHeader, ControlFileWriter,
        DirCacheEntry, DirCacheIterator, DirCacheRandomReader, DirCacheWriter, DirControlEntry,
        FileCacheEntry, FileCacheIterator, FileCacheRandomReader, FileCacheWriter,
        FileControlEntry, FixedSize, HardlinkIndex, MetaRepoReader, MetaRepoWriter,
        MtimeControlFileWriter, MtimeDirEntry,
    },
    models::DirBatchScanResult,
    options::ScanOption,
    ScanWorkerContext,
};

pub mod aio;
pub mod common;

const DCACHE_SORT_CHUNK_ENTRIES: usize = 1_000_000;

struct DcacheHeapItem {
    source: usize,
    entry: DirCacheEntry,
}

impl PartialEq for DcacheHeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.entry.id == other.entry.id && self.source == other.source
    }
}
impl Eq for DcacheHeapItem {}
impl PartialOrd for DcacheHeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for DcacheHeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .entry
            .id
            .cmp(&self.entry.id)
            .then_with(|| other.source.cmp(&self.source))
    }
}

struct DcacheExternalSorter {
    dir: PathBuf,
    shard: u32,
    buffer: Vec<DirCacheEntry>,
    chunks: Vec<PathBuf>,
    next_chunk: u32,
    chunk_entries: usize,
}

impl DcacheExternalSorter {
    fn new(dir: PathBuf, shard: u32) -> Self {
        Self {
            dir,
            shard,
            buffer: Vec::new(),
            chunks: Vec::new(),
            next_chunk: 0,
            chunk_entries: std::env::var("FPT_DCACHE_SORT_CHUNK")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(DCACHE_SORT_CHUNK_ENTRIES)
                .max(1),
        }
    }

    fn push(&mut self, entry: DirCacheEntry) -> io::Result<()> {
        self.buffer.push(entry);
        if self.buffer.len() >= self.chunk_entries {
            self.flush_chunk()?;
        }
        Ok(())
    }

    fn flush_chunk(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.buffer.sort_by_key(|entry| entry.id);
        let path = self.dir.join(format!(
            ".dcache_sort_{}_{}.tmp",
            self.shard, self.next_chunk
        ));
        self.next_chunk += 1;
        let mut writer =
            crate::scanner::metadata::BinObjectSeqWriter::<DirCacheEntry>::open(&path)?;
        for entry in &self.buffer {
            writer.write(entry)?;
        }
        writer.flush()?;
        self.buffer.clear();
        self.chunks.push(path);
        Ok(())
    }

    fn finish(mut self) -> io::Result<()> {
        self.flush_chunk()?;
        let final_path = dir_cache_path(&self.dir, self.shard);
        let _ = fs::remove_file(&final_path);

        if self.chunks.is_empty() {
            DirCacheWriter::new(&self.dir, self.shard)?;
            return Ok(());
        }

        let mut iterators = Vec::with_capacity(self.chunks.len());
        let mut heap = BinaryHeap::new();
        for path in &self.chunks {
            let mut iter = DirCacheIterator::from(DirCacheRandomReader::open(path)?);
            if let Some(first) = iter.next() {
                let source = iterators.len();
                heap.push(DcacheHeapItem {
                    source,
                    entry: first,
                });
            }
            iterators.push(iter);
        }

        let mut writer = DirCacheWriter::new(&self.dir, self.shard)?;
        while let Some(item) = heap.pop() {
            writer.write(&item.entry)?;
            if let Some(next) = iterators[item.source].next() {
                heap.push(DcacheHeapItem {
                    source: item.source,
                    entry: next,
                });
            }
        }
        writer.flush()?;
        for path in &self.chunks {
            let _ = fs::remove_file(path);
        }
        Ok(())
    }
}

// generate meta data to files
pub fn start_meta_writers(
    context: &ScanWorkerContext,
    writer_count: usize,
    hardlink_index: Option<Arc<Mutex<HardlinkIndex>>>,
) -> Vec<thread::JoinHandle<()>> {
    let mut writer_handles = Vec::with_capacity(writer_count);
    let target_dir = &context.scan_option.target_dir;
    let scan_hardlinks = context.scan_option.meta_option.scan_hardlinks;

    for i in 0..writer_count {
        let output_queue = Arc::clone(&context.output_queue);
        let meta_dir = target_dir.meta_dir.clone();
        let dcache_dir = target_dir.meta_dir.clone();
        let fcache_dir = target_dir.meta_dir.clone();
        let hardlink_index = hardlink_index.clone();
        let cancel = context.scan_option.cancel.clone();

        let handle = std::thread::spawn(move || {
            // writer thread logic here
            let writer_shard = i as u32;
            let mut meta_writer = MetaRepoWriter::new(meta_dir, writer_shard as u16)
                .expect("failed to create meta writer");
            let mut dcache_sorter = DcacheExternalSorter::new(dcache_dir, writer_shard);
            let mut fcache_writer: FileCacheWriter = FileCacheWriter::new(fcache_dir, writer_shard)
                .expect("failed to create file cache writer");
            info!("Writer thread {} started", i);
            loop {
                if cancel.is_cancelled() {
                    break;
                }
                // pop path from output meta queue and process
                if let Some(dir_scan_result) = output_queue.pop() {
                    // process the path, open the directory, read entries, etc.
                    process_scan_result(
                        dir_scan_result,
                        &mut meta_writer,
                        &mut dcache_sorter,
                        &mut fcache_writer,
                        writer_shard,
                        hardlink_index.as_ref(),
                        scan_hardlinks,
                    );
                } else {
                    break;
                }
            }
            if let Err(e) = dcache_sorter.finish() {
                error!("Writer thread {} dcache sort failed: {}", i, e);
            }
            info!("Writer thread {} exit", i);
        });
        writer_handles.push(handle);
    }
    writer_handles
}

pub fn start_stats_consumers(
    context: &ScanWorkerContext,
    consumer_count: usize,
) -> Vec<thread::JoinHandle<()>> {
    let mut consumer_handles = Vec::with_capacity(consumer_count);

    for _ in 0..consumer_count {
        let output_queue = Arc::clone(&context.output_queue);
        let handle = std::thread::spawn(move || while output_queue.pop().is_some() {});
        consumer_handles.push(handle);
    }

    consumer_handles
}

fn process_scan_result(
    dir_scan_result: DirBatchScanResult,
    meta_writer: &mut MetaRepoWriter,
    dcache_sorter: &mut DcacheExternalSorter,
    fcache_writer: &mut FileCacheWriter,
    writer_shard: u32,
    hardlink_index: Option<&Arc<Mutex<HardlinkIndex>>>,
    scan_hardlinks: bool,
) {
    // write the dir_scan_result into meta files
    //debug!("Writing dir scan result: {:#?}", dir_scan_result);

    let dmeta_loc = meta_writer
        .write_dirmeta(&dir_scan_result.dir)
        .expect("failed to write directory metadata");
    //info!("store dir {:#?} => {:#?}", dir_scan_result.dir.common.name, dmeta_loc);

    let mut sorted_fcaches = vec![];
    let files_count = dir_scan_result.files.len();
    let (_, fcache_offset) = fcache_writer.current();
    let fcache_fid = writer_shard;

    for fmeta in dir_scan_result.files {
        let fmeta_loc = meta_writer
            .write_filemeta(&fmeta)
            .expect("failed to write file metadata");

        // Track hardlinks if enabled
        if scan_hardlinks && fmeta.links > 1 {
            if let Some(index) = hardlink_index {
                if let Ok(mut idx) = index.lock() {
                    // Build full path from directory path and file name
                    let full_path = crate::path_util::join_logical(
                        &dir_scan_result.dir.path,
                        &fmeta.common.name,
                    );
                    idx.add_file(
                        fmeta.common.id,    // inode
                        fmeta.common.devno, // device
                        fmeta.links as u32, // link count
                        fmeta_loc.0,        // meta_fid
                        fmeta_loc.1,        // meta_offset
                        full_path,
                    );
                }
            }
        }

        let mut fcache: FileCacheEntry = fmeta.into();
        fcache.meta_loc = fmeta_loc;
        sorted_fcaches.push(fcache);
    }
    sorted_fcaches.sort_by_key(|v| v.id);

    for fcache in sorted_fcaches {
        fcache_writer
            .write(&fcache)
            .expect("failed to write file cache entry");
        //debug!("write fcache {:#?}", fcache)
    }
    let mut dcache: DirCacheEntry = dir_scan_result.dir.into();
    dcache.meta_loc = dmeta_loc;
    dcache.files_count = files_count as u32;
    (dcache.fcache_fid, dcache.fcache_offset) = (fcache_fid, fcache_offset);
    dcache_sorter
        .push(dcache)
        .expect("failed to buffer dir cache entry");

    // TODO:: merge fcache later
}

pub fn generate_control_files(scan_option: &ScanOption) -> Result<(), io::Error> {
    let target_option = &scan_option.target_dir;
    let meta_dir = target_option.meta_dir.clone();
    let ctrl_dir = target_option.ctrl_dir.clone();
    let dcache_dir = target_option.meta_dir.clone();
    let fcache_dir = target_option.meta_dir.clone();
    let ctrl_header = ControlFileHeader {
        source_kind: scan_option.control_path.source_kind.clone(),
        source_root: scan_option.control_path.source_root.clone(),
        ..ControlFileHeader::default()
    };

    // Ensure ctrl_dir exists
    fs::create_dir_all(&ctrl_dir)?;

    let mtime_file_path = primary_control_file_path(&ctrl_dir, "mtime");

    // Check if incremental backup is requested
    if let Some(ref prev_meta_dir) = target_option.prev_meta_dir {
        // The streaming diff path assumes one dcache record per directory.
        // Chunked directories require external merge grouping; reject instead
        // of silently producing an incomplete incremental copy.
        let prev_chunks = count_directory_chunks(prev_meta_dir)?;
        let curr_chunks = count_directory_chunks(&meta_dir)?;
        if prev_chunks.values().any(|&count| count > 1)
            || curr_chunks.values().any(|&count| count > 1)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "incremental backup from a chunked directory is not supported yet; run a full backup",
            ));
        }
        info!("Generating incremental control files...");
        info!("  Previous metadata: {}", prev_meta_dir.display());
        info!("  Current metadata: {}", meta_dir.display());

        match generate_incremental_control_files(
            Some(prev_meta_dir.as_path()),
            meta_dir.as_path(),
            ctrl_dir.as_path(),
            &scan_option.control_path.source_kind,
            &scan_option.control_path.source_root,
        ) {
            Ok(stats) => {
                info!("Incremental control files generated:");
                info!(
                    "  New dirs: {}, Modified dirs: {}, Deleted dirs: {}",
                    stats.new_dirs, stats.modified_dirs, stats.deleted_dirs
                );
                info!(
                    "  New files: {}, Modified files: {}, Deleted files: {}",
                    stats.new_files, stats.modified_files, stats.deleted_files
                );
            }
            Err(e) => {
                error!("Failed to generate incremental control files: {}", e);
                return Err(e);
            }
        }

        // Still generate the mtime control file for all directories (needed for mtime phase)
        let meta_reader = MetaRepoReader::new(meta_dir).unwrap();
        let mut mtime_writer = MtimeControlFileWriter::new_with_source(
            mtime_file_path,
            &scan_option.control_path.source_kind,
            &scan_option.control_path.source_root,
        )
        .unwrap();

        let dcaches: Vec<PathBuf> = fs::read_dir(dcache_dir.clone())
            .unwrap()
            .filter_map(|f| f.ok())
            .filter(|f| f.file_name().to_string_lossy().starts_with("dcache_"))
            .map(|f| f.path())
            .collect();

        for dcache in dcaches {
            let dcache_iter: DirCacheIterator =
                DirCacheIterator::from(DirCacheRandomReader::open(dcache).unwrap());

            for dcache_entry in dcache_iter {
                let dmeta = meta_reader.get_dmeta(dcache_entry.meta_loc).unwrap();
                let mtime_entry = MtimeDirEntry {
                    path: dmeta.path,
                    mode: dmeta.common.mode,
                    uid: dmeta.common.uid,
                    gid: dmeta.common.gid,
                    atime: dmeta.common.atime as u64,
                    mtime: dmeta.common.mtime as u64,
                };
                mtime_writer.write_dir(&mtime_entry).unwrap();
            }
        }

        mtime_writer.finish().unwrap();
        if scan_option.shard_option.enabled {
            split_copy_control_file(scan_option, &ctrl_header)?;
        }
        return Ok(());
    }

    // Full backup mode - generate copy control files with all entries marked as NN
    let meta_reader = MetaRepoReader::new(meta_dir).unwrap();

    // A chunked directory has multiple dcache entries with the same inode.
    // Count them first so each D record can carry the correct batch marker.
    let dir_chunk_counts = count_directory_chunks(&dcache_dir)?;
    let needs_batching = dir_chunk_counts.values().any(|&count| count > 1);
    let use_sharded = scan_option.shard_option.enabled || needs_batching;
    let num_shards = if scan_option.shard_option.enabled {
        scan_option.shard_option.num_shards.max(1)
    } else {
        1
    };

    let mut copy_writer = if use_sharded {
        None
    } else {
        Some(
            ControlFileWriter::new_with_header(
                primary_control_file_path(&ctrl_dir, "copy"),
                &ctrl_header,
            )
            .unwrap(),
        )
    };
    let mut sharded_copy = if use_sharded {
        Some(
            crate::scanner::metadata::ShardedControlFileManager::with_policy_and_header(
                ctrl_dir.clone(),
                "copy".to_string(),
                num_shards,
                crate::scanner::metadata::ShardSplitPolicy::MaxSize {
                    max_size: scan_option.shard_option.max_size,
                    max_entries: scan_option.shard_option.max_entries_copy,
                },
                ctrl_header.clone(),
            )?,
        )
    } else {
        None
    };
    let mut mtime_writer = MtimeControlFileWriter::new_with_source(
        mtime_file_path,
        &scan_option.control_path.source_kind,
        &scan_option.control_path.source_root,
    )
    .unwrap();

    let dcaches: Vec<PathBuf> = fs::read_dir(dcache_dir.clone())
        .unwrap()
        .filter_map(|f| f.ok())
        .filter(|f| f.file_name().to_string_lossy().starts_with("dcache_"))
        .map(|f| f.path())
        .collect();

    let mut seen_chunks: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();

    for dcache in dcaches {
        let dcache_iter: DirCacheIterator =
            DirCacheIterator::from(DirCacheRandomReader::open(dcache).unwrap());

        for dcache_entry in dcache_iter {
            let (fcache_fid, fcache_offset) = (dcache_entry.fcache_fid, dcache_entry.fcache_offset);
            let files_count = dcache_entry.files_count;
            let dmeta = meta_reader.get_dmeta(dcache_entry.meta_loc).unwrap();

            let total_chunks = dir_chunk_counts
                .get(&dcache_entry.id)
                .copied()
                .unwrap_or(1)
                .max(1);
            let batch_num = *seen_chunks.entry(dcache_entry.id).or_insert(0);
            seen_chunks.insert(dcache_entry.id, batch_num.saturating_add(1));
            let is_continuation = batch_num > 0;
            let is_last = batch_num.saturating_add(1) >= total_chunks;

            let dctrl_entry = DirControlEntry {
                path: dmeta.path.clone(),
                diff: DirDiff::New,
                meta_fid: dcache_entry.meta_loc.0,
                meta_offset: dcache_entry.meta_loc.1,
                files_count,
                batch_num,
                batch_total: total_chunks,
                is_continuation,
                is_last,
            };
            let batch_info = crate::scanner::metadata::BatchInfo {
                batch_num,
                total_batches: total_chunks,
                is_continuation,
                is_last,
            };

            // Directory mtime is identical for every chunk; write it once.
            if batch_num == 0 {
                let mtime_entry = MtimeDirEntry {
                    path: dmeta.path,
                    mode: dmeta.common.mode,
                    uid: dmeta.common.uid,
                    gid: dmeta.common.gid,
                    atime: dmeta.common.atime as u64,
                    mtime: dmeta.common.mtime as u64,
                };
                mtime_writer.write_dir(&mtime_entry).unwrap();
            }

            let mut file_entries = Vec::with_capacity(files_count as usize);
            if files_count > 0 {
                let fcache_path =
                    crate::scanner::metadata::file_cache_path(&fcache_dir, fcache_fid);
                let fcache_iter: FileCacheIterator = FileCacheIterator::from(
                    FileCacheRandomReader::open(fcache_path).unwrap(),
                    files_count,
                    fcache_offset / FileCacheEntry::SIZE as u32,
                );
                for fcache_entry in fcache_iter {
                    let fmeta = meta_reader.get_fmeta(fcache_entry.meta_loc).unwrap();
                    file_entries.push(FileControlEntry {
                        name: fmeta.common.name,
                        diff: FileDiff::New,
                        meta_fid: fcache_entry.meta_loc.0,
                        meta_offset: fcache_entry.meta_loc.1,
                    });
                }
            }

            if let Some(sharded_copy) = sharded_copy.as_mut() {
                sharded_copy.write_batch(
                    &dctrl_entry,
                    &file_entries,
                    batch_info,
                    total_chunks > 1,
                )?;
            } else if let Some(copy_writer) = copy_writer.as_mut() {
                copy_writer.write_dir(&dctrl_entry).unwrap();
                for entry in &file_entries {
                    copy_writer.write_file(entry).unwrap();
                }
            }
        }
    }

    if let Some(copy_writer) = copy_writer {
        copy_writer.finish().unwrap();
    }
    if let Some(sharded_copy) = sharded_copy {
        sharded_copy.finish()?;
    }
    mtime_writer.finish().unwrap();
    Ok(())
}

fn count_directory_chunks(
    dcache_dir: &std::path::Path,
) -> io::Result<std::collections::HashMap<u64, u32>> {
    let mut counts = std::collections::HashMap::new();
    for entry in fs::read_dir(dcache_dir)? {
        let path = entry?.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("dcache_"))
        {
            continue;
        }
        let iter: DirCacheIterator = DirCacheIterator::from(DirCacheRandomReader::open(path)?);
        for dcache_entry in iter {
            *counts.entry(dcache_entry.id).or_insert(0) += 1;
        }
    }
    Ok(counts)
}

fn split_copy_control_file(
    scan_option: &ScanOption,
    ctrl_header: &ControlFileHeader,
) -> Result<(), io::Error> {
    use crate::scanner::metadata::{
        ControlEntry, ControlFileReader, ShardSplitPolicy, ShardedControlFileManager,
    };

    let copy_path = primary_control_file_path(&scan_option.target_dir.ctrl_dir, "copy");
    if !copy_path.exists() {
        return Ok(());
    }

    let mut sharded_copy = ShardedControlFileManager::with_policy(
        scan_option.target_dir.ctrl_dir.clone(),
        "copy".to_string(),
        scan_option.shard_option.num_shards.max(1),
        ShardSplitPolicy::MaxSize {
            max_size: scan_option.shard_option.max_size,
            max_entries: scan_option.shard_option.max_entries_copy,
        },
    )?
    .max_files_per_batch(u32::MAX);

    let reader = ControlFileReader::open(&copy_path)?;
    let mut current_dir_path = String::new();
    for entry in reader {
        match entry? {
            ControlEntry::Dir(dir) => {
                current_dir_path = dir.path.clone();
                sharded_copy.write_directory(&dir, None)?;
            }
            ControlEntry::File(file) => {
                sharded_copy.write_file(&current_dir_path, &file)?;
            }
        }
    }
    sharded_copy.finish()?;
    std::fs::remove_file(copy_path)?;

    // Recreate an empty headerless marker is unnecessary; sharded copies are now authoritative.
    let _ = ctrl_header;
    Ok(())
}
