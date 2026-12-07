mod control_codec;
mod control_plan;
mod delete;
mod diff;
mod filecache;
mod filecontrol;
mod filemeta;
mod fileset_index;
pub mod format;
mod hardlink;
mod mtime;
mod sharded_control;

mod cache_storage;
mod meta_storage;

pub use control_codec::ControlFileHeader;
pub use filemeta::{
    is_regular_mode, is_special_mode, DirMeta, FileMeta, FixedDirMeta, FixedFileMeta, MetaCommon,
    XMeta, FILE_TYPE_BLOCK, FILE_TYPE_CHAR, FILE_TYPE_FIFO, FILE_TYPE_MASK, FILE_TYPE_REGULAR,
    FILE_TYPE_SOCKET,
};

pub use meta_storage::{
    decode_meta_file_id, encode_meta_file_id, meta_file_path, MetaEntryLocator, MetaFileReader,
    MetaFileWriter, MetaRepoReader, MetaRepoWriter,
};

pub use filecache::{DirCacheEntry, FileCacheEntry, FixedSize};

pub use cache_storage::{
    dir_cache_path, file_cache_path, BinObjectSeqWriter, BinaryObjectSeqIterator, CacheRepoReader,
    DirCacheIterator, DirCacheRandomReader, DirCacheWriter, FileCacheIterator,
    FileCacheRandomReader, FileCacheWriter,
};

pub use filecontrol::{
    ControlEntry, ControlFileReader, ControlFileWriter, DirControlEntry, DirDiff, FileControlEntry,
    FileDiff,
};

pub use hardlink::{
    HardlinkControlFileReader, HardlinkControlFileWriter, HardlinkEntry, HardlinkFileEntry,
    HardlinkGroup, HardlinkIndex, HardlinkInodeEntry,
};

pub use mtime::{MtimeControlFileReader, MtimeControlFileWriter, MtimeDirEntry};

pub use control_plan::{generate_control_plan, ControlPlanMode, GeneratedControlPlan};
pub use delete::{DeleteControlFileReader, DeleteControlFileWriter, DeleteEntry, DeleteEntryType};
pub use fileset_index::{
    build_fileset_index, list_fileset_index, load_fileset_index_status, read_fileset_index,
    FilesetIndexBuildOptions, FilesetIndexEntry, FilesetIndexEntryKind, FilesetIndexListing,
    FilesetIndexProgress, FilesetIndexRecord, FilesetIndexStatus, FILESET_INDEX_DIR,
};

pub use diff::{
    diff_sorted_inodes, generate_incremental_control_files, DiffStats, DiffType, IncrementalDiff,
};

pub use sharded_control::{
    discover_sharded_controls, BatchInfo, ShardSplitPolicy, ShardedControlFileManager,
    ShardedControlInfo, DEFAULT_MAX_ENTRIES_PER_SHARD_COPY, DEFAULT_MAX_ENTRIES_PER_SHARD_OTHER,
    DEFAULT_MAX_FILES_PER_BATCH, DEFAULT_MAX_SHARD_SIZE_COPY,
};
